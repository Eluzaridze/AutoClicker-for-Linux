use adw::gtk;
use adw::prelude::*;
use gtk::glib;
use gtk::{Align, Orientation};
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::process::{Command as ProcessCommand, Stdio};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use crate::clicker::{self, ClickerError, ClickParams, Command};
use crate::config::{self, BindingKind, Config, DelayMode, Language, MouseButton, Theme};
use crate::hotkeys::{self, Bindings, CaptureResult, CaptureState, HotkeyShared, InputStatus};
use crate::i18n::{self, Strings};

#[derive(Clone)]
enum BannerKind {
    Startup(String),
    NoPermission,
    NoKeyboards,
    ComboInUse,
    ClickerError(ClickerError),
}

fn banner_text(kind: &BannerKind, tr: &Strings) -> String {
    match kind {
        BannerKind::Startup(err) => format!("{}: {err}", tr.clicks_unavailable),
        BannerKind::NoPermission => tr.no_keyboard_access.to_string(),
        BannerKind::NoKeyboards => tr.no_keyboard_found.to_string(),
        BannerKind::ComboInUse => tr.combo_in_use.to_string(),
        BannerKind::ClickerError(err) => tr.clicker_error(err),
    }
}

fn apply_theme(theme: Theme) {
    let scheme = match theme {
        Theme::System => adw::ColorScheme::Default,
        Theme::Dark => adw::ColorScheme::ForceDark,
        Theme::Light => adw::ColorScheme::ForceLight,
    };
    adw::StyleManager::default().set_color_scheme(scheme);
}

fn set_banner(
    state: &Rc<RefCell<Option<BannerKind>>>,
    banner: &adw::Banner,
    tr: &Strings,
    kind: Option<BannerKind>,
) {
    *state.borrow_mut() = kind;
    let (text, button_label) = {
        let current = state.borrow();
        let label = match current.as_ref() {
            Some(BannerKind::NoPermission) => tr.enter_password,
            _ => tr.hide,
        };
        (
            current.as_ref().map(|kind| banner_text(kind, tr)),
            label,
        )
    };
    banner.set_button_label(Some(button_label));
    match text {
        Some(text) => {
            banner.set_title(&text);
            banner.set_revealed(true);
        }
        None => banner.set_revealed(false),
    }
}

fn set_combo_items(
    row: &adw::ComboRow,
    items: &[&str],
    selected: u32,
    updating: &Rc<Cell<bool>>,
) {
    updating.set(true);
    row.set_model(Some(&gtk::StringList::new(items)));
    row.set_selected(selected);
    updating.set(false);
}

fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

fn current_username() -> Option<String> {
    if let Ok(user) = std::env::var("USER") {
        if valid_username(&user) {
            return Some(user);
        }
    }
    let output = ProcessCommand::new("id").arg("-un").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let user = String::from_utf8_lossy(&output.stdout).trim().to_string();
    valid_username(&user).then_some(user)
}

fn run_sudo_grant(password: &str, username: &str) -> Result<(), String> {
    const SCRIPT: &str = r#"setfacl -m "u:$1":r /dev/input/event* 2>/dev/null || chmod a+r /dev/input/event*"#;
    let mut child = ProcessCommand::new("sudo")
        .args(["-S", "-p", "", "sh", "-c", SCRIPT, "sh", username])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("sudo: {err}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(password.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .map_err(|err| format!("sudo: {err}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|err| format!("sudo: {err}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let details = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if details.is_empty() {
            Err(format!("sudo: exit status {}", output.status))
        } else {
            Err(details)
        }
    }
}

fn spawn_sudo_grant(password: String, username: String, tx: Sender<Result<(), String>>) {
    let tx_for_error = tx.clone();
    let spawned = thread::Builder::new()
        .name("sudo-grant".to_string())
        .spawn(move || {
            let result = run_sudo_grant(&password, &username);
            let _ = tx.send(result);
        });
    if let Err(err) = spawned {
        let _ = tx_for_error.send(Err(format!("thread: {err}")));
    }
}

fn sudo_error_text(message: &str, tr: &Strings) -> String {
    let lower = message.to_lowercase();
    if lower.contains("incorrect password")
        || lower.contains("sorry")
        || lower.contains("try again")
        || lower.contains("неверный пароль")
    {
        tr.wrong_password.to_string()
    } else {
        format!("{}: {message}", tr.sudo_failed)
    }
}

fn show_sudo_dialog(
    parent: &adw::ApplicationWindow,
    tr: &Strings,
    error: Option<&str>,
    username: &str,
    tx: &Sender<Result<(), String>>,
) {
    let body = match error {
        Some(error) => format!("{}\n\n{}", tr.sudo_body, error),
        None => tr.sudo_body.to_string(),
    };
    let dialog = adw::AlertDialog::new(Some(tr.sudo_title), Some(&body));
    let entry = gtk::PasswordEntry::new();
    entry.set_placeholder_text(Some(tr.sudo_placeholder));
    entry.set_show_peek_icon(true);
    entry.set_activates_default(true);
    dialog.set_extra_child(Some(&entry));
    dialog.add_response("cancel", tr.cancel);
    dialog.add_response("ok", tr.ok);
    dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("cancel");

    let parent_for_dialog = parent.clone();
    let parent_for_retry = parent.clone();
    let username = username.to_string();
    let tx = tx.clone();
    let tr = *tr;
    let entry_for_callback = entry.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "ok" {
            return;
        }
        let password = entry_for_callback.text().to_string();
        if password.is_empty() {
            show_sudo_dialog(
                &parent_for_retry,
                &tr,
                Some(tr.sudo_empty),
                &username,
                &tx,
            );
        } else {
            spawn_sudo_grant(password, username.clone(), tx.clone());
        }
    });
    dialog.present(Some(&parent_for_dialog));
}

struct HotkeyRow {
    kind: BindingKind,
    row: adw::ActionRow,
    button: gtk::Button,
}

pub fn build_ui(app: &adw::Application) {
    let cfg = Rc::new(RefCell::new(config::load()));
    let initial = cfg.borrow().clone();
    let tr = i18n::strings(initial.language);

    apply_theme(initial.theme);

    let params = Arc::new(RwLock::new(ClickParams::from_config(&initial)));

    let mut initial_banner: Option<BannerKind> = None;
    let device = match clicker::create_virtual_device() {
        Ok(device) => Some(device),
        Err(err) => {
            initial_banner = Some(BannerKind::Startup(format!("{err:#}")));
            None
        }
    };
    let clicker = clicker::spawn(device, params.clone());

    let shared = Arc::new(HotkeyShared {
        bindings: RwLock::new(Bindings::from_config(&initial)),
        capture: Mutex::new(CaptureState::default()),
    });
    hotkeys::spawn(shared.clone(), clicker.tx.clone());

    let input_status = hotkeys::input_status();
    let needs_sudo = input_status == InputStatus::NoPermission;
    if initial_banner.is_none() {
        initial_banner = match input_status {
            InputStatus::Ok => None,
            InputStatus::NoPermission => Some(BannerKind::NoPermission),
            InputStatus::NoKeyboards => Some(BannerKind::NoKeyboards),
        };
    }
    let username = current_username();
    let (sudo_tx, sudo_rx) = mpsc::channel::<Result<(), String>>();

    let updating = Rc::new(Cell::new(false));
    let banner_state: Rc<RefCell<Option<BannerKind>>> = Rc::new(RefCell::new(None));

    let window = adw::ApplicationWindow::new(app);
    window.set_title(Some(tr.window_title));
    window.set_default_width(600);
    window.set_default_height(820);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&adw::HeaderBar::new());

    let content = gtk::Box::new(Orientation::Vertical, 18);
    content.set_margin_top(18);
    content.set_margin_bottom(24);
    content.set_margin_start(18);
    content.set_margin_end(18);

    let banner = adw::Banner::new("");
    banner.set_button_label(Some(tr.hide));
    banner.set_revealed(false);
    set_banner(&banner_state, &banner, tr, initial_banner);
    {
        let banner_for_button = banner.clone();
        let banner_state = banner_state.clone();
        let window_for_dialog = window.clone();
        let cfg_for_dialog = cfg.clone();
        let username_for_dialog = username.clone();
        let sudo_tx_for_dialog = sudo_tx.clone();
        banner.connect_button_clicked(move |_| {
            let needs_password = matches!(
                banner_state.borrow().as_ref(),
                Some(BannerKind::NoPermission)
            );
            if needs_password {
                if let Some(name) = username_for_dialog.as_deref() {
                    let tr = i18n::strings(cfg_for_dialog.borrow().language);
                    show_sudo_dialog(
                        &window_for_dialog,
                        tr,
                        None,
                        name,
                        &sudo_tx_for_dialog,
                    );
                }
            } else {
                banner_state.borrow_mut().take();
                banner_for_button.set_revealed(false);
            }
        });
    }
    content.append(&banner);

    let clicks_group = adw::PreferencesGroup::new();
    clicks_group.set_title(tr.clicks_group);

    let base_row = adw::SpinRow::with_range(1.0, 600_000.0, 1.0);
    base_row.set_title(tr.interval);
    base_row.set_value(initial.base_ms as f64);

    let mode_row = adw::ComboRow::new();
    mode_row.set_title(tr.delay_mode);
    mode_row.set_model(Some(&gtk::StringList::new(&tr.delay_modes)));
    mode_row.set_selected(initial.mode.index());

    let jitter_row = adw::SpinRow::with_range(0.0, 600_000.0, 1.0);
    jitter_row.set_title(tr.jitter);
    jitter_row.set_value(initial.jitter_ms as f64);

    let min_row = adw::SpinRow::with_range(1.0, 600_000.0, 1.0);
    min_row.set_title(tr.min_ms);
    min_row.set_value(initial.min_ms as f64);

    let max_row = adw::SpinRow::with_range(1.0, 600_000.0, 1.0);
    max_row.set_title(tr.max_ms);
    max_row.set_value(initial.max_ms as f64);

    let button_row = adw::ComboRow::new();
    button_row.set_title(tr.mouse_button);
    button_row.set_model(Some(&gtk::StringList::new(&tr.mouse_buttons)));
    button_row.set_selected(initial.button.index());

    clicks_group.add(&base_row);
    clicks_group.add(&mode_row);
    clicks_group.add(&jitter_row);
    clicks_group.add(&min_row);
    clicks_group.add(&max_row);
    clicks_group.add(&button_row);
    content.append(&clicks_group);

    let update_sensitivity = {
        let base_row = base_row.clone();
        let jitter_row = jitter_row.clone();
        let min_row = min_row.clone();
        let max_row = max_row.clone();
        move |mode: DelayMode| {
            base_row.set_sensitive(mode != DelayMode::Range);
            jitter_row.set_sensitive(mode == DelayMode::Jitter);
            min_row.set_sensitive(mode == DelayMode::Range);
            max_row.set_sensitive(mode == DelayMode::Range);
        }
    };
    update_sensitivity(initial.mode);

    let apply_cfg = {
        let params = params.clone();
        let shared = shared.clone();
        Rc::new(move |cfg: &Config| {
            *params.write().unwrap() = ClickParams::from_config(cfg);
            *shared.bindings.write().unwrap() = Bindings::from_config(cfg);
            if let Err(err) = config::save(cfg) {
                eprintln!("autoclicker: failed to save settings: {err:#}");
            }
        })
    };

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        base_row.connect_value_notify(move |row| {
            let value = row.value().round().clamp(1.0, 600_000.0) as u64;
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.base_ms != value {
                    config.base_ms = value;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        let update_sensitivity = update_sensitivity.clone();
        let updating = updating.clone();
        mode_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let mode = DelayMode::from_index(row.selected());
            update_sensitivity(mode);
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.mode != mode {
                    config.mode = mode;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        jitter_row.connect_value_notify(move |row| {
            let value = row.value().round().clamp(0.0, 600_000.0) as u64;
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.jitter_ms != value {
                    config.jitter_ms = value;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        let max_row = max_row.clone();
        min_row.connect_value_notify(move |row| {
            let value = row.value().round().clamp(1.0, 600_000.0) as u64;
            if value > max_row.value().round() as u64 {
                max_row.set_value(value as f64);
            }
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.min_ms != value {
                    config.min_ms = value;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        let min_row = min_row.clone();
        max_row.connect_value_notify(move |row| {
            let value = row.value().round().clamp(1.0, 600_000.0) as u64;
            let min_current = min_row.value().round().clamp(1.0, 600_000.0) as u64;
            let value = value.max(min_current);
            if (row.value().round() as u64) < value {
                row.set_value(value as f64);
            }
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.max_ms != value {
                    config.max_ms = value;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        let updating = updating.clone();
        button_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let button = MouseButton::from_index(row.selected());
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.button != button {
                    config.button = button;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    let control_group = adw::PreferencesGroup::new();
    control_group.set_title(tr.control_group);

    let status_row = adw::ActionRow::new();
    status_row.set_title(tr.status);
    status_row.set_subtitle(&format!("{} • {}: 0", tr.stopped, tr.clicks_word));
    control_group.add(&status_row);
    content.append(&control_group);

    let buttons_box = gtk::Box::new(Orientation::Horizontal, 12);
    buttons_box.set_homogeneous(true);

    let start_btn = gtk::Button::with_label(tr.start);
    start_btn.add_css_class("suggested-action");
    start_btn.add_css_class("pill");

    let stop_btn = gtk::Button::with_label(tr.stop);
    stop_btn.add_css_class("destructive-action");
    stop_btn.add_css_class("pill");
    stop_btn.set_sensitive(false);

    buttons_box.append(&start_btn);
    buttons_box.append(&stop_btn);
    content.append(&buttons_box);

    {
        let tx = clicker.tx.clone();
        start_btn.connect_clicked(move |_| {
            let _ = tx.send(Command::Start);
        });
    }
    {
        let tx = clicker.tx.clone();
        stop_btn.connect_clicked(move |_| {
            let _ = tx.send(Command::Stop);
        });
    }

    let hotkeys_group = adw::PreferencesGroup::new();
    hotkeys_group.set_title(tr.hotkeys_group);
    hotkeys_group.set_description(Some(tr.hotkeys_description));

    let recording: Rc<RefCell<Option<BindingKind>>> = Rc::new(RefCell::new(None));
    let mut hotkey_rows: Vec<HotkeyRow> = Vec::new();

    for kind in [
        BindingKind::Start,
        BindingKind::Stop,
        BindingKind::Toggle,
    ] {
        let row = adw::ActionRow::new();
        row.set_title(tr.binding_title(kind));
        let label = cfg
            .borrow()
            .hotkey(kind)
            .map(|hotkey| hotkey.label())
            .unwrap_or_else(|| tr.not_set.to_string());
        row.set_subtitle(&label);

        let button = gtk::Button::with_label(tr.record);
        button.add_css_class("flat");
        button.set_valign(Align::Center);
        row.add_suffix(&button);

        {
            let recording = recording.clone();
            let shared = shared.clone();
            button.connect_clicked(move |_| {
                let mut current = recording.borrow_mut();
                if *current == Some(kind) {
                    *current = None;
                    let mut capture = shared.capture.lock().unwrap();
                    capture.target = None;
                    capture.result = None;
                } else {
                    *current = Some(kind);
                    let mut capture = shared.capture.lock().unwrap();
                    capture.target = Some(kind);
                    capture.result = None;
                }
            });
        }

        hotkeys_group.add(&row);
        hotkey_rows.push(HotkeyRow { kind, row, button });
    }
    let hotkey_rows = Rc::new(hotkey_rows);
    content.append(&hotkeys_group);

    let interface_group = adw::PreferencesGroup::new();
    interface_group.set_title(tr.interface_group);

    let language_row = adw::ComboRow::new();
    language_row.set_title(tr.language);
    language_row.set_model(Some(&gtk::StringList::new(&["Русский", "English"])));
    language_row.set_selected(initial.language.index());

    let theme_row = adw::ComboRow::new();
    theme_row.set_title(tr.theme);
    theme_row.set_model(Some(&gtk::StringList::new(&tr.themes)));
    theme_row.set_selected(initial.theme.index());

    interface_group.add(&language_row);
    interface_group.add(&theme_row);
    content.append(&interface_group);

    let hint = gtk::Label::new(Some(tr.hint));
    hint.set_wrap(true);
    hint.set_xalign(0.0);
    hint.add_css_class("dim-label");
    content.append(&hint);

    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(620);
    clamp.set_child(Some(&content));

    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_vexpand(true);
    scrolled.set_child(Some(&clamp));

    toolbar_view.set_content(Some(&scrolled));
    window.set_content(Some(&toolbar_view));

    let retranslate = {
        let cfg = cfg.clone();
        let updating = updating.clone();
        let window = window.clone();
        let banner = banner.clone();
        let banner_state = banner_state.clone();
        let clicks_group = clicks_group.clone();
        let base_row = base_row.clone();
        let mode_row = mode_row.clone();
        let jitter_row = jitter_row.clone();
        let min_row = min_row.clone();
        let max_row = max_row.clone();
        let button_row = button_row.clone();
        let interface_group = interface_group.clone();
        let language_row = language_row.clone();
        let theme_row = theme_row.clone();
        let control_group = control_group.clone();
        let status_row = status_row.clone();
        let start_btn = start_btn.clone();
        let stop_btn = stop_btn.clone();
        let hotkeys_group = hotkeys_group.clone();
        let hotkey_rows = hotkey_rows.clone();
        let hint = hint.clone();
        Rc::new(move || {
            let config = cfg.borrow();
            let tr = i18n::strings(config.language);
            window.set_title(Some(tr.window_title));
            banner.set_button_label(Some(tr.hide));
            clicks_group.set_title(tr.clicks_group);
            base_row.set_title(tr.interval);
            mode_row.set_title(tr.delay_mode);
            set_combo_items(&mode_row, &tr.delay_modes, config.mode.index(), &updating);
            jitter_row.set_title(tr.jitter);
            min_row.set_title(tr.min_ms);
            max_row.set_title(tr.max_ms);
            button_row.set_title(tr.mouse_button);
            set_combo_items(&button_row, &tr.mouse_buttons, config.button.index(), &updating);
            interface_group.set_title(tr.interface_group);
            language_row.set_title(tr.language);
            theme_row.set_title(tr.theme);
            set_combo_items(&theme_row, &tr.themes, config.theme.index(), &updating);
            control_group.set_title(tr.control_group);
            status_row.set_title(tr.status);
            start_btn.set_label(tr.start);
            stop_btn.set_label(tr.stop);
            hotkeys_group.set_title(tr.hotkeys_group);
            hotkeys_group.set_description(Some(tr.hotkeys_description));
            for item in hotkey_rows.iter() {
                item.row.set_title(tr.binding_title(item.kind));
            }
            hint.set_label(tr.hint);
            let current_banner = banner_state.borrow();
            if let Some(kind) = current_banner.as_ref() {
                banner.set_title(&banner_text(kind, tr));
                banner.set_button_label(Some(match kind {
                    BannerKind::NoPermission => tr.enter_password,
                    _ => tr.hide,
                }));
                banner.set_revealed(true);
            } else {
                banner.set_button_label(Some(tr.hide));
            }
        })
    };

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        let updating = updating.clone();
        let retranslate = retranslate.clone();
        language_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let language = Language::from_index(row.selected());
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.language != language {
                    config.language = language;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
                retranslate();
            }
        });
    }

    {
        let cfg = cfg.clone();
        let apply_cfg = apply_cfg.clone();
        let updating = updating.clone();
        theme_row.connect_selected_notify(move |row| {
            if updating.get() {
                return;
            }
            let theme = Theme::from_index(row.selected());
            apply_theme(theme);
            let changed = {
                let mut config = cfg.borrow_mut();
                if config.theme != theme {
                    config.theme = theme;
                    true
                } else {
                    false
                }
            };
            if changed {
                apply_cfg(&cfg.borrow());
            }
        });
    }

    {
        let tx = clicker.tx.clone();
        let cfg = cfg.clone();
        window.connect_close_request(move |_| {
            let _ = tx.send(Command::Shutdown);
            if let Err(err) = config::save(&cfg.borrow()) {
                eprintln!("autoclicker: failed to save settings: {err:#}");
            }
            glib::Propagation::Proceed
        });
    }

    let running_flag = clicker.running.clone();
    let clicks = clicker.clicks.clone();
    let error = clicker.error.clone();
    let capture_shared = shared.clone();
    let window_for_timer = window.clone();
    let username_for_timer = username.clone();
    let sudo_tx_for_timer = sudo_tx.clone();
    let cfg_for_timer = cfg.clone();

    glib::timeout_add_local(Duration::from_millis(50), move || {
        let cfg = &cfg_for_timer;
        let tr = {
            let config = cfg.borrow();
            i18n::strings(config.language)
        };

        while let Ok(result) = sudo_rx.try_recv() {
            match result {
                Ok(()) => {
                    if hotkeys::input_status() == InputStatus::Ok
                        && matches!(
                            banner_state.borrow().as_ref(),
                            Some(BannerKind::NoPermission)
                        )
                    {
                        set_banner(&banner_state, &banner, tr, None);
                    }
                }
                Err(message) => {
                    if let Some(name) = username_for_timer.as_deref() {
                        let error = sudo_error_text(&message, tr);
                        show_sudo_dialog(
                            &window_for_timer,
                            tr,
                            Some(&error),
                            name,
                            &sudo_tx_for_timer,
                        );
                    }
                }
            }
        }

        let is_running = running_flag.load(Ordering::Relaxed);
        let click_count = clicks.load(Ordering::Relaxed);
        status_row.set_subtitle(&format!(
            "{} • {}: {}",
            if is_running { tr.running } else { tr.stopped },
            tr.clicks_word,
            click_count
        ));
        start_btn.set_sensitive(!is_running);
        stop_btn.set_sensitive(is_running);

        if let Some(err) = error.lock().unwrap().take() {
            set_banner(
                &banner_state,
                &banner,
                tr,
                Some(BannerKind::ClickerError(err)),
            );
        }

        let capture_result = { capture_shared.capture.lock().unwrap().result.take() };
        if let Some((kind, result)) = capture_result {
            {
                let mut current = recording.borrow_mut();
                if *current == Some(kind) {
                    *current = None;
                }
            }
            match result {
                CaptureResult::Captured(hotkey) => {
                    let conflict = [
                        BindingKind::Start,
                        BindingKind::Stop,
                        BindingKind::Toggle,
                    ]
                    .into_iter()
                    .any(|other| {
                        other != kind && cfg.borrow().hotkey(other).as_ref() == Some(&hotkey)
                    });
                    if conflict {
                        set_banner(&banner_state, &banner, tr, Some(BannerKind::ComboInUse));
                    } else {
                        {
                            let mut config = cfg.borrow_mut();
                            config.set_hotkey(kind, Some(hotkey));
                        }
                        apply_cfg(&cfg.borrow());
                    }
                }
                CaptureResult::Cancelled => {}
            }
        }

        let recording_now = *recording.borrow();
        let config = cfg.borrow();
        for item in hotkey_rows.iter() {
            if recording_now == Some(item.kind) {
                item.row.set_subtitle(tr.recording_prompt);
                item.button.set_label(tr.cancel);
            } else {
                let label = config
                    .hotkey(item.kind)
                    .map(|hotkey| hotkey.label())
                    .unwrap_or_else(|| tr.not_set.to_string());
                item.row.set_subtitle(&label);
                item.button.set_label(tr.record);
            }
        }

        glib::ControlFlow::Continue
    });

    window.present();

    if needs_sudo {
        if let Some(name) = username.as_deref() {
            let tr = i18n::strings(cfg.borrow().language);
            show_sudo_dialog(&window, tr, None, name, &sudo_tx);
        }
    }
}
