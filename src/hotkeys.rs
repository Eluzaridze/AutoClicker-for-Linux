use crate::clicker::Command;
use crate::config::{BindingKind, Config, Hotkey, Modifier};
use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};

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

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputStatus {
    Ok,
    NoPermission,
    NoKeyboards,
}

pub fn spawn(shared: Arc<HotkeyShared>, tx: Sender<Command>) {
    #[cfg(target_os = "linux")]
    linux::spawn(shared, tx);
    #[cfg(target_os = "windows")]
    windows::spawn(shared, tx);
}

pub fn input_status() -> InputStatus {
    #[cfg(target_os = "linux")]
    {
        linux::input_status()
    }
    #[cfg(target_os = "windows")]
    {
        InputStatus::Ok
    }
}

fn process_key_event(
    shared: &HotkeyShared,
    tx: &Sender<Command>,
    code: u32,
    pressed: bool,
    held_modifier_codes: &mut HashSet<u32>,
    held_keys: &mut HashSet<u32>,
    modifier_for: fn(u32) -> Option<Modifier>,
    key_name: fn(u32) -> String,
) {
    if pressed {
        if modifier_for(code).is_some() {
            held_modifier_codes.insert(code);
            return;
        }
        if !held_keys.insert(code) {
            return;
        }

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
            let result = if current.key == "KEY_ESC" && current.mods.is_empty() {
                CaptureResult::Cancelled
            } else {
                CaptureResult::Captured(current)
            };
            let mut capture = shared.capture.lock().unwrap();
            capture.result = Some((kind, result));
            return;
        }

        let bindings = shared.bindings.read().unwrap();
        if bindings.start.as_ref() == Some(&current) {
            let _ = tx.send(Command::Start);
        } else if bindings.stop.as_ref() == Some(&current) {
            let _ = tx.send(Command::Stop);
        } else if bindings.toggle.as_ref() == Some(&current) {
            let _ = tx.send(Command::Toggle);
        }
    } else if modifier_for(code).is_some() {
        held_modifier_codes.remove(&code);
    } else {
        held_keys.remove(&code);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::clicker::VIRTUAL_DEVICE_NAME;
    use evdev::{Device, EventType, KeyCode};
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::thread;
    use std::time::Duration;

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

    fn modifier_for(code: u32) -> Option<Modifier> {
        let code = code as u16;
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

    fn key_name(code: u32) -> String {
        format!("{:?}", KeyCode::new(code as u16))
    }

    fn reader_loop(mut device: Device, shared: Arc<HotkeyShared>, tx: Sender<Command>) {
        let mut held_modifier_codes: HashSet<u32> = HashSet::new();
        let mut held_keys: HashSet<u32> = HashSet::new();

        loop {
            let events = match device.fetch_events() {
                Ok(events) => events,
                Err(_) => break,
            };

            for event in events {
                if event.event_type() != EventType::KEY {
                    continue;
                }
                let code = u32::from(event.code());
                match event.value() {
                    1 => process_key_event(
                        &shared,
                        &tx,
                        code,
                        true,
                        &mut held_modifier_codes,
                        &mut held_keys,
                        modifier_for,
                        key_name,
                    ),
                    0 => process_key_event(
                        &shared,
                        &tx,
                        code,
                        false,
                        &mut held_modifier_codes,
                        &mut held_keys,
                        modifier_for,
                        key_name,
                    ),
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
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::cell::RefCell;
    use std::thread;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    struct HookState {
        shared: Arc<HotkeyShared>,
        tx: Sender<Command>,
        held_modifier_codes: HashSet<u32>,
        held_keys: HashSet<u32>,
    }

    thread_local! {
        static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
    }

    pub fn spawn(shared: Arc<HotkeyShared>, tx: Sender<Command>) {
        let result = thread::Builder::new()
            .name("hotkeys-hook".to_string())
            .spawn(move || hook_loop(shared, tx));
        if let Err(err) = result {
            eprintln!("autoclicker: failed to start hotkey thread: {err}");
        }
    }

    fn hook_loop(shared: Arc<HotkeyShared>, tx: Sender<Command>) {
        HOOK_STATE.with(|cell| {
            *cell.borrow_mut() = Some(HookState {
                shared,
                tx,
                held_modifier_codes: HashSet::new(),
                held_keys: HashSet::new(),
            });
        });

        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
            if hook.is_null() {
                eprintln!("autoclicker: failed to install low-level keyboard hook");
                HOOK_STATE.with(|cell| *cell.borrow_mut() = None);
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
        }

        HOOK_STATE.with(|cell| *cell.borrow_mut() = None);
    }

    unsafe extern "system" fn keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 {
            let pressed = match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
                WM_KEYUP | WM_SYSKEYUP => Some(false),
                _ => None,
            };
            if let Some(pressed) = pressed {
                let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
                let vk = info.vkCode;
                HOOK_STATE.with(|cell| {
                    if let Some(state) = cell.borrow_mut().as_mut() {
                        process_key_event(
                            &state.shared,
                            &state.tx,
                            vk,
                            pressed,
                            &mut state.held_modifier_codes,
                            &mut state.held_keys,
                            modifier_for,
                            key_name,
                        );
                    }
                });
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    fn modifier_for(vk: u32) -> Option<Modifier> {
        let vk = vk as u16;
        if vk == VK_LCONTROL || vk == VK_RCONTROL || vk == VK_CONTROL {
            Some(Modifier::Ctrl)
        } else if vk == VK_LMENU || vk == VK_RMENU || vk == VK_MENU {
            Some(Modifier::Alt)
        } else if vk == VK_LSHIFT || vk == VK_RSHIFT || vk == VK_SHIFT {
            Some(Modifier::Shift)
        } else if vk == VK_LWIN || vk == VK_RWIN {
            Some(Modifier::Super)
        } else {
            None
        }
    }

    fn key_name(vk: u32) -> String {
        let vk = vk as u16;
        match vk {
            VK_A..=VK_Z => format!("KEY_{}", (b'A' as u16 + (vk - VK_A)) as u8 as char),
            VK_0..=VK_9 => format!("KEY_{}", (b'0' as u16 + (vk - VK_0)) as u8 as char),
            VK_F1..=VK_F24 => format!("KEY_F{}", vk - VK_F1 + 1),
            VK_BACK => "KEY_BACKSPACE".into(),
            VK_TAB => "KEY_TAB".into(),
            VK_RETURN => "KEY_ENTER".into(),
            VK_ESCAPE => "KEY_ESC".into(),
            VK_SPACE => "KEY_SPACE".into(),
            VK_PRIOR => "KEY_PAGEUP".into(),
            VK_NEXT => "KEY_PAGEDOWN".into(),
            VK_END => "KEY_END".into(),
            VK_HOME => "KEY_HOME".into(),
            VK_LEFT => "KEY_LEFT".into(),
            VK_UP => "KEY_UP".into(),
            VK_RIGHT => "KEY_RIGHT".into(),
            VK_DOWN => "KEY_DOWN".into(),
            VK_INSERT => "KEY_INSERT".into(),
            VK_DELETE => "KEY_DELETE".into(),
            VK_CAPITAL => "KEY_CAPSLOCK".into(),
            VK_NUMLOCK => "KEY_NUMLOCK".into(),
            VK_SCROLL => "KEY_SCROLLLOCK".into(),
            VK_PAUSE => "KEY_PAUSE".into(),
            VK_SNAPSHOT => "KEY_SYSRQ".into(),
            VK_APPS => "KEY_MENU".into(),
            VK_MULTIPLY => "KEY_KPASTERISK".into(),
            VK_ADD => "KEY_KPPLUS".into(),
            VK_SUBTRACT => "KEY_KPMINUS".into(),
            VK_DECIMAL => "KEY_KPDOT".into(),
            VK_DIVIDE => "KEY_KPSLASH".into(),
            VK_NUMPAD0 => "KEY_KP0".into(),
            VK_NUMPAD1 => "KEY_KP1".into(),
            VK_NUMPAD2 => "KEY_KP2".into(),
            VK_NUMPAD3 => "KEY_KP3".into(),
            VK_NUMPAD4 => "KEY_KP4".into(),
            VK_NUMPAD5 => "KEY_KP5".into(),
            VK_NUMPAD6 => "KEY_KP6".into(),
            VK_NUMPAD7 => "KEY_KP7".into(),
            VK_NUMPAD8 => "KEY_KP8".into(),
            VK_NUMPAD9 => "KEY_KP9".into(),
            VK_OEM_MINUS => "KEY_MINUS".into(),
            VK_OEM_PLUS => "KEY_EQUAL".into(),
            VK_OEM_COMMA => "KEY_COMMA".into(),
            VK_OEM_PERIOD => "KEY_DOT".into(),
            VK_OEM_1 => "KEY_SEMICOLON".into(),
            VK_OEM_2 => "KEY_SLASH".into(),
            VK_OEM_3 => "KEY_GRAVE".into(),
            VK_OEM_4 => "KEY_LEFTBRACE".into(),
            VK_OEM_5 => "KEY_BACKSLASH".into(),
            VK_OEM_6 => "KEY_RIGHTBRACE".into(),
            VK_OEM_7 => "KEY_APOSTROPHE".into(),
            VK_OEM_102 => "KEY_102ND".into(),
            _ => format!("KEY_VK{vk:02X}"),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn key_names_match_canonical_config_names() {
            assert_eq!(key_name(u32::from(VK_F6)), "KEY_F6");
            assert_eq!(key_name(u32::from(VK_A)), "KEY_A");
            assert_eq!(key_name(u32::from(VK_1)), "KEY_1");
            assert_eq!(key_name(u32::from(VK_ESCAPE)), "KEY_ESC");
            assert_eq!(key_name(u32::from(VK_SPACE)), "KEY_SPACE");
            assert_eq!(key_name(u32::from(VK_LEFT)), "KEY_LEFT");
        }
    }
}
