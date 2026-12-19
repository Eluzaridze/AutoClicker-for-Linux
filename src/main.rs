mod clicker;
mod config;
mod hotkeys;
mod i18n;
mod ui;

use adw::gtk::glib;
use libadwaita as adw;
use libadwaita::prelude::*;

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id("io.github.eluzaridze.autoclicker")
        .build();
    app.connect_activate(ui::build_ui);
    app.run()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use crate::clicker::{self, ClickParams, Command};
    use crate::config::{BindingKind, DelayMode, Hotkey, Modifier, MouseButton};
    use crate::hotkeys::{self, Bindings, CaptureResult, CaptureState, HotkeyShared};
    use evdev::uinput::VirtualDevice;
    use evdev::{AttributeSet, EventType, InputEvent, KeyCode};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex, RwLock};
    use std::thread;
    use std::time::Duration;

    fn create_virtual_keyboard() -> VirtualDevice {
        let mut keys = AttributeSet::<KeyCode>::new();
        for key in [
            KeyCode::KEY_A,
            KeyCode::KEY_ENTER,
            KeyCode::KEY_F1,
            KeyCode::KEY_F6,
            KeyCode::KEY_F7,
            KeyCode::KEY_F8,
            KeyCode::KEY_F9,
            KeyCode::KEY_LEFTCTRL,
            KeyCode::KEY_ESC,
        ] {
            keys.insert(key);
        }
        VirtualDevice::builder()
            .unwrap()
            .name("autoclicker-selftest-keyboard")
            .with_keys(&keys)
            .unwrap()
            .build()
            .unwrap()
    }

    fn tap(device: &mut VirtualDevice, code: KeyCode, mods: &[KeyCode]) {
        for modifier in mods {
            device
                .emit(&[InputEvent::new(EventType::KEY.0, modifier.0, 1)])
                .unwrap();
        }
        device
            .emit(&[InputEvent::new(EventType::KEY.0, code.0, 1)])
            .unwrap();
        device
            .emit(&[InputEvent::new(EventType::KEY.0, code.0, 0)])
            .unwrap();
        for modifier in mods.iter().rev() {
            device
                .emit(&[InputEvent::new(EventType::KEY.0, modifier.0, 0)])
                .unwrap();
        }
    }

    #[test]
    #[ignore = "требует доступ к /dev/input (группа input)"]
    fn end_to_end_clicks_and_hotkeys() {
        let device = clicker::create_device().expect("uinput mouse");
        let params = Arc::new(RwLock::new(ClickParams {
            mode: DelayMode::Fixed,
            base_ms: 40,
            jitter_ms: 0,
            min_ms: 40,
            max_ms: 40,
            button: MouseButton::Left,
        }));
        let clicker = clicker::spawn(Some(device), params);
        let shared = Arc::new(HotkeyShared {
            bindings: RwLock::new(Bindings {
                start: Some(Hotkey::new(vec![], "KEY_F6")),
                stop: Some(Hotkey::new(vec![], "KEY_F7")),
                toggle: Some(Hotkey::new(vec![], "KEY_F8")),
            }),
            capture: Mutex::new(CaptureState::default()),
        });
        hotkeys::spawn(shared.clone(), clicker.tx.clone());

        let mut keyboard = create_virtual_keyboard();
        thread::sleep(Duration::from_millis(1400));

        tap(&mut keyboard, KeyCode::KEY_F6, &[]);
        thread::sleep(Duration::from_millis(120));
        assert!(
            clicker.running.load(Ordering::SeqCst),
            "F6 should start clicking"
        );
        thread::sleep(Duration::from_millis(300));
        let count_running = clicker.clicks.load(Ordering::SeqCst);
        assert!(
            count_running >= 3,
            "expected several clicks, got {count_running}"
        );

        tap(&mut keyboard, KeyCode::KEY_F7, &[]);
        thread::sleep(Duration::from_millis(150));
        assert!(
            !clicker.running.load(Ordering::SeqCst),
            "F7 should stop clicking"
        );
        let count_stopped = clicker.clicks.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(
            clicker.clicks.load(Ordering::SeqCst),
            count_stopped,
            "no clicks after stop"
        );

        tap(&mut keyboard, KeyCode::KEY_F8, &[]);
        thread::sleep(Duration::from_millis(150));
        assert!(
            clicker.running.load(Ordering::SeqCst),
            "F8 should toggle on"
        );
        tap(&mut keyboard, KeyCode::KEY_F8, &[]);
        thread::sleep(Duration::from_millis(150));
        assert!(
            !clicker.running.load(Ordering::SeqCst),
            "F8 should toggle off"
        );

        shared.capture.lock().unwrap().target = Some(BindingKind::Start);
        tap(&mut keyboard, KeyCode::KEY_F9, &[KeyCode::KEY_LEFTCTRL]);
        thread::sleep(Duration::from_millis(150));
        let result = shared.capture.lock().unwrap().result.take();
        match result {
            Some((BindingKind::Start, CaptureResult::Captured(hotkey))) => {
                assert_eq!(hotkey, Hotkey::new(vec![Modifier::Ctrl], "KEY_F9"));
            }
            other => panic!("unexpected capture result: {other:?}"),
        }

        let _ = clicker.tx.send(Command::Shutdown);
        thread::sleep(Duration::from_millis(100));
        assert!(!clicker.running.load(Ordering::SeqCst));
        println!("count_running={count_running}, count_stopped={count_stopped}");
    }
}
