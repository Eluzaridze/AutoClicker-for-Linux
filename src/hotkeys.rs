use crate::clicker::{Command, VIRTUAL_DEVICE_NAME};
use crate::config::{BindingKind, Config, Hotkey, Modifier};
use evdev::{Device, EventType, KeyCode};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct Bindings {
    pub start: Option<Hotkey>,
    pub stop: Option<Hotkey>,
    pub toggle: Option<Hotkey>,
}

impl Bindings {
    pub fn from_config(config: &Config) -> Self {
        Self {
            start: config.start_hotkey.clone(),
            stop: config.stop_hotkey.clone(),
            toggle: config.toggle_hotkey.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum CaptureResult {
    Captured(Hotkey),
    Cancelled,
}

#[derive(Debug, Default)]
pub struct CaptureState {
    pub target: Option<BindingKind>,
    pub result: Option<(BindingKind, CaptureResult)>,
}

pub struct HotkeyShared {
    pub bindings: RwLock<Bindings>,
    pub capture: Mutex<CaptureState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputStatus {
    Ok,
    NoPermission,
    NoKeyboards,
}

pub fn spawn(shared: Arc<HotkeyShared>, tx: Sender<Command>) {
    let result = thread::Builder::new()
        .name("hotkeys-manager".to_string())
        .spawn(move || manager_loop(shared, tx));
    if let Err(err) = result {
        eprintln!("autoclicker: не удалось запустить поток горячих клавиш: {err}");
    }
}

fn manager_loop(shared: Arc<HotkeyShared>, tx: Sender<Command>) {
    let mut workers: HashMap<PathBuf, thread::JoinHandle<()>> = HashMap::new();

    loop {
        workers.retain(|_, handle| !handle.is_finished());

        for (path, device) in evdev::enumerate() {
            if workers.contains_key(&path) {
                continue;
            }
            if device.name() == Some(VIRTUAL_DEVICE_NAME) {
                continue;
            }
            if !is_keyboard(&device) {
                continue;
            }

            let thread_shared = shared.clone();
            let thread_tx = tx.clone();
            let thread_name = format!("hotkey-{}", path.display());
            match thread::Builder::new()
                .name(thread_name)
                .spawn(move || reader_loop(device, thread_shared, thread_tx))
            {
                Ok(handle) => {
                    workers.insert(path, handle);
                }
                Err(err) => {
                    eprintln!("autoclicker: не удалось запустить поток устройства: {err}");
                }
            }
        }

        thread::sleep(Duration::from_millis(750));
    }
}

fn is_keyboard(device: &Device) -> bool {
    match device.supported_keys() {
        Some(keys) => {
            keys.contains(KeyCode::KEY_A)
                || keys.contains(KeyCode::KEY_ENTER)
                || keys.contains(KeyCode::KEY_F1)
        }
        None => false,
    }
}

fn modifier_for(code: u16) -> Option<Modifier> {
    if code == KeyCode::KEY_LEFTCTRL.0 || code == KeyCode::KEY_RIGHTCTRL.0 {
        Some(Modifier::Ctrl)
    } else if code == KeyCode::KEY_LEFTALT.0 || code == KeyCode::KEY_RIGHTALT.0 {
        Some(Modifier::Alt)
    } else if code == KeyCode::KEY_LEFTSHIFT.0 || code == KeyCode::KEY_RIGHTSHIFT.0 {
        Some(Modifier::Shift)
    } else if code == KeyCode::KEY_LEFTMETA.0 || code == KeyCode::KEY_RIGHTMETA.0 {
        Some(Modifier::Super)
    } else {
        None
    }
}

fn key_name(code: u16) -> String {
    format!("{:?}", KeyCode::new(code))
}

fn reader_loop(mut device: Device, shared: Arc<HotkeyShared>, tx: Sender<Command>) {
    let mut held_modifier_codes: HashSet<u16> = HashSet::new();
    let mut held_keys: HashSet<u16> = HashSet::new();

    loop {
        let events = match device.fetch_events() {
            Ok(events) => events,
            Err(_) => break,
        };

        for event in events {
            if event.event_type() != EventType::KEY {
                continue;
            }
            let code = event.code();
            let value = event.value();

            match value {
                1 => {
                    if modifier_for(code).is_some() {
                        held_modifier_codes.insert(code);
                        continue;
                    }
                    if held_keys.contains(&code) {
                        continue;
                    }
                    held_keys.insert(code);

                    let mods: Vec<Modifier> = held_modifier_codes
                        .iter()
                        .filter_map(|held| modifier_for(*held))
                        .collect();
                    let current = Hotkey::new(mods, key_name(code));

                    let capture_target = {
                        let mut capture = shared.capture.lock().unwrap();
                        capture.target.take()
                    };

                    if let Some(kind) = capture_target {
                        let result = if code == KeyCode::KEY_ESC.0 && current.mods.is_empty() {
                            CaptureResult::Cancelled
                        } else {
                            CaptureResult::Captured(current)
                        };
                        let mut capture = shared.capture.lock().unwrap();
                        capture.result = Some((kind, result));
                        continue;
                    }

                    let bindings = shared.bindings.read().unwrap();
                    if bindings.start.as_ref() == Some(&current) {
                        let _ = tx.send(Command::Start);
                    } else if bindings.stop.as_ref() == Some(&current) {
                        let _ = tx.send(Command::Stop);
                    } else if bindings.toggle.as_ref() == Some(&current) {
                        let _ = tx.send(Command::Toggle);
                    }
                }
                0 => {
                    if modifier_for(code).is_some() {
                        held_modifier_codes.remove(&code);
                    } else {
                        held_keys.remove(&code);
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn input_status() -> InputStatus {
    let mut event_nodes = 0usize;
    let mut opened = 0usize;

    if let Ok(entries) = fs::read_dir("/dev/input") {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with("event") {
                event_nodes += 1;
                if fs::File::open(entry.path()).is_ok() {
                    opened += 1;
                }
            }
        }
    }

    if event_nodes > 0 && opened == 0 {
        return InputStatus::NoPermission;
    }
    if event_nodes == 0 {
        return InputStatus::NoKeyboards;
    }

    let has_keyboard = evdev::enumerate().any(|(_, device)| {
        device.name() != Some(VIRTUAL_DEVICE_NAME) && is_keyboard(&device)
    });

    if has_keyboard {
        InputStatus::Ok
    } else {
        InputStatus::NoKeyboards
    }
}
