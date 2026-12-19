use crate::config::{Config, DelayMode, MouseButton};
use anyhow::Result;
#[cfg(target_os = "linux")]
use anyhow::Context;
#[cfg(target_os = "linux")]
use evdev::uinput::VirtualDevice;
#[cfg(target_os = "linux")]
use evdev::{AttributeSet, EventType, InputEvent, KeyCode, RelativeAxisCode};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
pub const VIRTUAL_DEVICE_NAME: &str = "autoclicker-virtual-mouse";

#[cfg(target_os = "linux")]
pub type PlatformDevice = VirtualDevice;

#[cfg(target_os = "windows")]
#[derive(Debug)]
pub struct PlatformDevice;

#[derive(Debug, Clone, Copy)]
pub struct ClickParams {
    pub mode: DelayMode,
    pub base_ms: u64,
    pub jitter_ms: u64,
    pub min_ms: u64,
    pub max_ms: u64,
    pub button: MouseButton,
}

impl Default for ClickParams {
    fn default() -> Self {
        Self::from_config(&Config::default())
    }
}

impl ClickParams {
    pub fn from_config(config: &Config) -> Self {
        Self {
            mode: config.mode,
            base_ms: config.base_ms,
            jitter_ms: config.jitter_ms,
            min_ms: config.min_ms,
            max_ms: config.max_ms,
            button: config.button,
        }
    }

    pub fn sample_ms(&self) -> u64 {
        match self.mode {
            DelayMode::Fixed => self.base_ms.max(1),
            DelayMode::Jitter => {
                let base = self.base_ms.max(1);
                let low = base.saturating_sub(self.jitter_ms).max(1);
                let high = base.saturating_add(self.jitter_ms);
                fastrand::u64(low..=high)
            }
            DelayMode::Range => {
                let low = self.min_ms.max(1);
                let high = self.max_ms.max(low);
                fastrand::u64(low..=high)
            }
        }
    }

    pub fn sample_duration(&self) -> Duration {
        Duration::from_millis(self.sample_ms())
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Command {
    Start,
    Stop,
    Toggle,
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum ClickerError {
    DeviceUnavailable,
    ThreadSpawnFailed(String),
    PressFailed(String),
    ReleaseFailed(String),
}

pub struct ClickerHandle {
    pub tx: Sender<Command>,
    pub running: Arc<AtomicBool>,
    pub clicks: Arc<AtomicU64>,
    pub error: Arc<Mutex<Option<ClickerError>>>,
}

#[cfg(target_os = "linux")]
pub fn create_device() -> Result<PlatformDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    keys.insert(KeyCode::BTN_LEFT);
    keys.insert(KeyCode::BTN_RIGHT);
    keys.insert(KeyCode::BTN_MIDDLE);

    let mut axes = AttributeSet::<RelativeAxisCode>::new();
    axes.insert(RelativeAxisCode::REL_X);
    axes.insert(RelativeAxisCode::REL_Y);

    let device = VirtualDevice::builder()
        .context("не удалось открыть /dev/uinput")?
        .name(VIRTUAL_DEVICE_NAME)
        .with_keys(&keys)
        .context("не удалось задать кнопки виртуальной мыши")?
        .with_relative_axes(&axes)
        .context("не удалось задать оси виртуальной мыши")?
        .build()
        .context("не удалось создать виртуальную мышь")?;

    Ok(device)
}

#[cfg(target_os = "windows")]
pub fn create_device() -> Result<PlatformDevice> {
    Ok(PlatformDevice)
}

pub fn spawn(device: Option<PlatformDevice>, params: Arc<RwLock<ClickParams>>) -> ClickerHandle {
    let (tx, rx) = mpsc::channel();
    let running = Arc::new(AtomicBool::new(false));
    let clicks = Arc::new(AtomicU64::new(0));
    let error: Arc<Mutex<Option<ClickerError>>> = Arc::new(Mutex::new(None));

    let thread_running = running.clone();
    let thread_clicks = clicks.clone();
    let thread_error = error.clone();

    let spawned = thread::Builder::new()
        .name("clicker".to_string())
        .spawn(move || {
            clicker_loop(
                device,
                params,
                rx,
                thread_running,
                thread_clicks,
                thread_error,
            );
        });

    if let Err(err) = spawned {
        *error.lock().unwrap() = Some(ClickerError::ThreadSpawnFailed(err.to_string()));
    }

    ClickerHandle {
        tx,
        running,
        clicks,
        error,
    }
}

#[cfg(target_os = "linux")]
fn button_code(button: MouseButton) -> KeyCode {
    match button {
        MouseButton::Left => KeyCode::BTN_LEFT,
        MouseButton::Right => KeyCode::BTN_RIGHT,
        MouseButton::Middle => KeyCode::BTN_MIDDLE,
    }
}

#[cfg(target_os = "linux")]
fn emit_button(
    device: &mut PlatformDevice,
    button: MouseButton,
    pressed: bool,
) -> std::io::Result<()> {
    let code = button_code(button);
    let event = InputEvent::new(EventType::KEY.0, code.0, i32::from(pressed));
    device.emit(&[event])
}

#[cfg(target_os = "windows")]
fn mouse_flags(button: MouseButton, pressed: bool) -> u32 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    };
    match (button, pressed) {
        (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    }
}

#[cfg(target_os = "windows")]
fn emit_button(
    _device: &mut PlatformDevice,
    button: MouseButton,
    pressed: bool,
) -> std::io::Result<()> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: mouse_flags(button, pressed),
                ..Default::default()
            },
        },
    };
    let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
    if sent == 1 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

enum WaitOutcome {
    Elapsed,
    Stop,
    Shutdown,
}

fn wait_interruptible(rx: &Receiver<Command>, duration: Duration) -> WaitOutcome {
    let deadline = Instant::now() + duration;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return WaitOutcome::Elapsed;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(Command::Stop) | Ok(Command::Toggle) => return WaitOutcome::Stop,
            Ok(Command::Shutdown) => return WaitOutcome::Shutdown,
            Ok(Command::Start) => continue,
            Err(RecvTimeoutError::Timeout) => return WaitOutcome::Elapsed,
            Err(RecvTimeoutError::Disconnected) => return WaitOutcome::Shutdown,
        }
    }
}

fn set_error(error: &Mutex<Option<ClickerError>>, value: ClickerError) {
    *error.lock().unwrap() = Some(value);
}

fn clicker_loop(
    mut device: Option<PlatformDevice>,
    params: Arc<RwLock<ClickParams>>,
    rx: Receiver<Command>,
    running: Arc<AtomicBool>,
    clicks: Arc<AtomicU64>,
    error: Arc<Mutex<Option<ClickerError>>>,
) {
    loop {
        match rx.recv() {
            Ok(Command::Start) | Ok(Command::Toggle) => {
                if device.is_none() {
                    set_error(&error, ClickerError::DeviceUnavailable);
                    continue;
                }
                clicks.store(0, Ordering::Relaxed);
                running.store(true, Ordering::SeqCst);

                'active: loop {
                    let snapshot = *params.read().unwrap();
                    let cycle = snapshot.sample_duration();
                    let hold_ms = (cycle.as_millis() as u64 / 2).min(5);
                    let hold = Duration::from_millis(hold_ms);

                    let dev = device.as_mut().unwrap();
                    if let Err(err) = emit_button(dev, snapshot.button, true) {
                        set_error(&error, ClickerError::PressFailed(err.to_string()));
                        running.store(false, Ordering::SeqCst);
                        break 'active;
                    }

                    match wait_interruptible(&rx, hold) {
                        WaitOutcome::Elapsed => {}
                        WaitOutcome::Stop => {
                            let _ = emit_button(dev, snapshot.button, false);
                            running.store(false, Ordering::SeqCst);
                            break 'active;
                        }
                        WaitOutcome::Shutdown => {
                            let _ = emit_button(dev, snapshot.button, false);
                            running.store(false, Ordering::SeqCst);
                            return;
                        }
                    }

                    if let Err(err) = emit_button(dev, snapshot.button, false) {
                        let _ = emit_button(dev, snapshot.button, false);
                        set_error(&error, ClickerError::ReleaseFailed(err.to_string()));
                        running.store(false, Ordering::SeqCst);
                        break 'active;
                    }
                    clicks.fetch_add(1, Ordering::Relaxed);

                    let remaining = cycle.saturating_sub(hold);
                    match wait_interruptible(&rx, remaining) {
                        WaitOutcome::Elapsed => continue 'active,
                        WaitOutcome::Stop => {
                            running.store(false, Ordering::SeqCst);
                            break 'active;
                        }
                        WaitOutcome::Shutdown => {
                            running.store(false, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            }
            Ok(Command::Stop) => {}
            Ok(Command::Shutdown) | Err(_) => break,
        }
    }
    running.store(false, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(mode: DelayMode) -> ClickParams {
        ClickParams {
            mode,
            base_ms: 100,
            jitter_ms: 20,
            min_ms: 80,
            max_ms: 150,
            button: MouseButton::Left,
        }
    }

    #[test]
    fn fixed_interval_is_exact() {
        let p = ClickParams {
            base_ms: 137,
            ..params(DelayMode::Fixed)
        };
        assert_eq!(p.sample_ms(), 137);
    }

    #[test]
    fn fixed_interval_has_minimum_one_ms() {
        let p = ClickParams {
            base_ms: 0,
            ..params(DelayMode::Fixed)
        };
        assert_eq!(p.sample_ms(), 1);
    }

    #[test]
    fn jitter_stays_within_bounds() {
        let p = params(DelayMode::Jitter);
        let mut saw_low = false;
        let mut saw_high = false;
        for _ in 0..2000 {
            let value = p.sample_ms();
            assert!((80..=120).contains(&value), "value {value} out of bounds");
            saw_low |= value == 80;
            saw_high |= value == 120;
        }
        assert!(saw_low && saw_high, "jitter should cover the whole range");
    }

    #[test]
    fn jitter_clamps_lower_bound_to_one() {
        let p = ClickParams {
            base_ms: 2,
            jitter_ms: 100,
            ..params(DelayMode::Jitter)
        };
        for _ in 0..1000 {
            let value = p.sample_ms();
            assert!((1..=102).contains(&value));
        }
    }

    #[test]
    fn range_stays_within_bounds() {
        let p = params(DelayMode::Range);
        for _ in 0..2000 {
            let value = p.sample_ms();
            assert!((80..=150).contains(&value), "value {value} out of bounds");
        }
    }

    #[test]
    fn range_with_swapped_bounds_uses_min() {
        let p = ClickParams {
            min_ms: 150,
            max_ms: 50,
            ..params(DelayMode::Range)
        };
        for _ in 0..100 {
            assert_eq!(p.sample_ms(), 150);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mouse_buttons_map_to_evdev_codes() {
        assert_eq!(button_code(MouseButton::Left), KeyCode::BTN_LEFT);
        assert_eq!(button_code(MouseButton::Right), KeyCode::BTN_RIGHT);
        assert_eq!(button_code(MouseButton::Middle), KeyCode::BTN_MIDDLE);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn mouse_buttons_map_to_windows_flags() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
            MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        };
        assert_eq!(mouse_flags(MouseButton::Left, true), MOUSEEVENTF_LEFTDOWN);
        assert_eq!(mouse_flags(MouseButton::Left, false), MOUSEEVENTF_LEFTUP);
        assert_eq!(mouse_flags(MouseButton::Right, true), MOUSEEVENTF_RIGHTDOWN);
        assert_eq!(mouse_flags(MouseButton::Right, false), MOUSEEVENTF_RIGHTUP);
        assert_eq!(mouse_flags(MouseButton::Middle, true), MOUSEEVENTF_MIDDLEDOWN);
        assert_eq!(mouse_flags(MouseButton::Middle, false), MOUSEEVENTF_MIDDLEUP);
    }
}
