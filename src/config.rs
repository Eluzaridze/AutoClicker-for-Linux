use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DelayMode {
    #[default]
    Fixed,
    Jitter,
    Range,
}

impl DelayMode {
    pub fn index(self) -> u32 {
        match self {
            DelayMode::Fixed => 0,
            DelayMode::Jitter => 1,
            DelayMode::Range => 2,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            1 => DelayMode::Jitter,
            2 => DelayMode::Range,
            _ => DelayMode::Fixed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Ru,
    En,
}

impl Default for Language {
    fn default() -> Self {
        Self::detect_system()
    }
}

impl Language {
    pub fn detect_system() -> Self {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(var) {
                if !value.is_empty() {
                    return if value.to_lowercase().starts_with("ru") {
                        Language::Ru
                    } else {
                        Language::En
                    };
                }
            }
        }
        Language::En
    }

    pub fn index(self) -> u32 {
        match self {
            Language::Ru => 0,
            Language::En => 1,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            0 => Language::Ru,
            _ => Language::En,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    #[default]
    Dark,
    Light,
}

impl Theme {
    pub fn index(self) -> u32 {
        match self {
            Theme::System => 0,
            Theme::Dark => 1,
            Theme::Light => 2,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            0 => Theme::System,
            2 => Theme::Light,
            _ => Theme::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub fn index(self) -> u32 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
        }
    }

    pub fn from_index(index: u32) -> Self {
        match index {
            1 => MouseButton::Right,
            2 => MouseButton::Middle,
            _ => MouseButton::Left,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Super,
}

impl Modifier {
    pub fn label(self) -> &'static str {
        match self {
            Modifier::Ctrl => "Ctrl",
            Modifier::Alt => "Alt",
            Modifier::Shift => "Shift",
            Modifier::Super => "Super",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub mods: Vec<Modifier>,
    pub key: String,
}

impl Hotkey {
    pub fn new(mods: Vec<Modifier>, key: impl Into<String>) -> Self {
        let mut mods = mods;
        mods.sort();
        mods.dedup();
        Self {
            mods,
            key: key.into(),
        }
    }

    pub fn label(&self) -> String {
        let mut parts: Vec<String> = self
            .mods
            .iter()
            .map(|modifier| modifier.label().to_string())
            .collect();
        parts.push(key_label(&self.key));
        parts.join("+")
    }
}

pub fn key_label(key: &str) -> String {
    let name = key.strip_prefix("KEY_").unwrap_or(key);
    match name {
        "SPACE" => "Space".to_string(),
        "ESC" => "Esc".to_string(),
        "ENTER" => "Enter".to_string(),
        "TAB" => "Tab".to_string(),
        "BACKSPACE" => "Backspace".to_string(),
        "DELETE" => "Delete".to_string(),
        "INSERT" => "Insert".to_string(),
        "HOME" => "Home".to_string(),
        "END" => "End".to_string(),
        "PAGEUP" => "PageUp".to_string(),
        "PAGEDOWN" => "PageDown".to_string(),
        "UP" => "↑".to_string(),
        "DOWN" => "↓".to_string(),
        "LEFT" => "←".to_string(),
        "RIGHT" => "→".to_string(),
        _ if name.chars().count() == 1 => name.to_uppercase(),
        _ => name
            .split('_')
            .map(|word| {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) => {
                        first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
                    }
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingKind {
    Start,
    Stop,
    Toggle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub base_ms: u64,
    pub mode: DelayMode,
    pub jitter_ms: u64,
    pub min_ms: u64,
    pub max_ms: u64,
    pub button: MouseButton,
    pub start_hotkey: Option<Hotkey>,
    pub stop_hotkey: Option<Hotkey>,
    pub toggle_hotkey: Option<Hotkey>,
    pub language: Language,
    pub theme: Theme,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_ms: 100,
            mode: DelayMode::Fixed,
            jitter_ms: 20,
            min_ms: 80,
            max_ms: 150,
            button: MouseButton::Left,
            start_hotkey: Some(Hotkey::new(vec![], "KEY_F6")),
            stop_hotkey: Some(Hotkey::new(vec![], "KEY_F7")),
            toggle_hotkey: Some(Hotkey::new(vec![], "KEY_F8")),
            language: Language::detect_system(),
            theme: Theme::Dark,
        }
    }
}

impl Config {
    pub fn hotkey(&self, kind: BindingKind) -> Option<Hotkey> {
        match kind {
            BindingKind::Start => self.start_hotkey.clone(),
            BindingKind::Stop => self.stop_hotkey.clone(),
            BindingKind::Toggle => self.toggle_hotkey.clone(),
        }
    }

    pub fn set_hotkey(&mut self, kind: BindingKind, hotkey: Option<Hotkey>) {
        match kind {
            BindingKind::Start => self.start_hotkey = hotkey,
            BindingKind::Stop => self.stop_hotkey = hotkey,
            BindingKind::Toggle => self.toggle_hotkey = hotkey,
        }
    }

    pub fn sanitize(&mut self) {
        self.base_ms = self.base_ms.clamp(1, 600_000);
        self.jitter_ms = self.jitter_ms.min(600_000);
        self.min_ms = self.min_ms.clamp(1, 600_000);
        self.max_ms = self.max_ms.clamp(1, 600_000);
        if self.max_ms < self.min_ms {
            self.max_ms = self.min_ms;
        }
        self.start_hotkey = self
            .start_hotkey
            .take()
            .map(|h| Hotkey::new(h.mods, h.key));
        self.stop_hotkey = self.stop_hotkey.take().map(|h| Hotkey::new(h.mods, h.key));
        self.toggle_hotkey = self
            .toggle_hotkey
            .take()
            .map(|h| Hotkey::new(h.mods, h.key));
    }
}

#[cfg(not(target_os = "windows"))]
pub fn config_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("autoclicker").join("config.json"));
        }
    }
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("autoclicker")
            .join("config.json")
    })
}

#[cfg(target_os = "windows")]
pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .map(|dir| dir.join("autoclicker").join("config.json"))
}

pub fn load() -> Config {
    let Some(path) = config_path() else {
        return Config::default();
    };
    match fs::read_to_string(&path)
        .ok()
        .and_then(|contents| serde_json::from_str::<Config>(&contents).ok())
    {
        Some(mut config) => {
            config.sanitize();
            config
        }
        None => Config::default(),
    }
}

pub fn save(config: &Config) -> Result<()> {
    let path = config_path().context("не удалось определить путь к конфигурации")?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(config)?;
    fs::write(&path, json)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_label_is_pretty() {
        let hotkey = Hotkey::new(vec![Modifier::Shift, Modifier::Ctrl], "KEY_F6");
        assert_eq!(hotkey.mods, vec![Modifier::Ctrl, Modifier::Shift]);
        assert_eq!(hotkey.label(), "Ctrl+Shift+F6");
        assert_eq!(Hotkey::new(vec![], "KEY_ESC").label(), "Esc");
        assert_eq!(Hotkey::new(vec![], "KEY_1").label(), "1");
        assert_eq!(Hotkey::new(vec![Modifier::Alt], "KEY_SPACE").label(), "Alt+Space");
    }

    #[test]
    fn config_round_trip() {
        let mut config = Config::default();
        config.base_ms = 42;
        config.mode = DelayMode::Range;
        config.button = MouseButton::Right;
        config.set_hotkey(
            BindingKind::Toggle,
            Some(Hotkey::new(vec![Modifier::Super], "KEY_A")),
        );
        let json = serde_json::to_string(&config).unwrap();
        let parsed: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.base_ms, 42);
        assert_eq!(parsed.mode, DelayMode::Range);
        assert_eq!(parsed.button, MouseButton::Right);
        assert_eq!(parsed.toggle_hotkey.unwrap().label(), "Super+A");
    }

    #[test]
    fn old_config_gets_new_defaults() {
        let parsed: Config = serde_json::from_str(r#"{"base_ms": 50}"#).unwrap();
        assert_eq!(parsed.base_ms, 50);
        assert_eq!(parsed.theme, Theme::Dark);
        assert_eq!(parsed.language, Language::default());
    }

    #[test]
    fn language_and_theme_indices_round_trip() {
        for language in [Language::Ru, Language::En] {
            assert_eq!(Language::from_index(language.index()), language);
        }
        for theme in [Theme::System, Theme::Dark, Theme::Light] {
            assert_eq!(Theme::from_index(theme.index()), theme);
        }
        assert_eq!(Theme::default(), Theme::Dark);
    }

    #[test]
    fn sanitize_clamps_values() {
        let mut config = Config {
            base_ms: 0,
            jitter_ms: u64::MAX,
            min_ms: 500,
            max_ms: 10,
            ..Config::default()
        };
        config.sanitize();
        assert_eq!(config.base_ms, 1);
        assert_eq!(config.jitter_ms, 600_000);
        assert_eq!(config.max_ms, 500);
    }
}
