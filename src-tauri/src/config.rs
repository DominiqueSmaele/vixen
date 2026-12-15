use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_SMTP_PORT: u16 = 2525;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceConfig {
    pub port: u16,
    pub autostart: bool,
}

/// Everything the user can change, persisted as `config.json` in the app data folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    #[serde(default)]
    pub services: HashMap<String, ServiceConfig>,
    #[serde(default)]
    pub preferences: Preferences,
    #[serde(skip)]
    path: PathBuf,
}

fn default_smtp_port() -> u16 {
    DEFAULT_SMTP_PORT
}

impl Config {
    pub fn load(path: &Path) -> Self {
        let mut config = std::fs::read_to_string(path)
            .ok()
            .and_then(|json| serde_json::from_str::<Config>(&json).ok())
            .unwrap_or(Config {
                smtp_port: DEFAULT_SMTP_PORT,
                services: HashMap::new(),
                preferences: Preferences::default(),
                path: PathBuf::new(),
            });
        config.path = path.to_path_buf();
        config
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&self.path, json);
        }
    }

    pub fn service(&self, id: &str, default_port: u16) -> ServiceConfig {
        self.services.get(id).cloned().unwrap_or(ServiceConfig {
            port: default_port,
            autostart: false,
        })
    }
}

pub const APPEARANCES: &[&str] = &["system", "light", "dark"];
/// An empty model means Claude Code's own default.
pub const MODELS: &[&str] = &["", "opus", "sonnet", "haiku"];
pub const PERMISSION_MODES: &[&str] = &["auto", "acceptEdits", "default"];
pub const EDITORS: &[&str] = &["Visual Studio Code", "Cursor", "PhpStorm", "Zed", "Sublime Text"];
pub const TERMINALS: &[&str] = &["Terminal", "iTerm", "Warp", "Ghostty"];
/// The macOS system sounds; an empty sound means silence.
pub const SOUNDS: &[&str] = &[
    "", "Basso", "Blow", "Bottle", "Frog", "Funk", "Glass", "Hero", "Morse", "Ping", "Pop", "Purr", "Sosumi", "Submarine", "Tink",
];

/// The choices on the Settings page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub appearance: String,
    pub model: String,
    pub permission_mode: String,
    /// Added to every agent's system prompt.
    pub instructions: String,
    pub editor: String,
    pub terminal: String,
    pub sound: String,
    /// Show a macOS banner when an agent needs you and Vixen is in the background.
    pub banners: bool,
    /// Also notify when a mail is caught.
    pub mail_notifications: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: "system".into(),
            model: String::new(),
            permission_mode: "auto".into(),
            instructions: String::new(),
            editor: "Visual Studio Code".into(),
            terminal: "Terminal".into(),
            sound: "Glass".into(),
            banners: true,
            mail_notifications: false,
        }
    }
}

impl Preferences {
    /// Reject anything the Settings page can't offer, so a bad value never reaches a command line.
    pub fn validate(&self) -> Result<(), String> {
        let check = |value: &str, allowed: &[&str], what: &str| {
            if allowed.contains(&value) {
                Ok(())
            } else {
                Err(format!("Unknown {what}: {value}"))
            }
        };
        check(&self.appearance, APPEARANCES, "appearance")?;
        check(&self.model, MODELS, "model")?;
        check(&self.permission_mode, PERMISSION_MODES, "permission mode")?;
        check(&self.editor, EDITORS, "editor")?;
        check(&self.terminal, TERMINALS, "terminal")?;
        check(&self.sound, SOUNDS, "sound")?;
        if self.instructions.len() > 10_000 {
            return Err("Keep the instructions under 10,000 characters.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-config-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.json")
    }

    #[test]
    fn an_old_config_without_preferences_gets_the_defaults() {
        let path = temp_path("old");
        std::fs::write(&path, r#"{"smtp_port": 2626, "services": {}}"#).unwrap();
        let config = Config::load(&path);
        assert_eq!(config.smtp_port, 2626);
        assert_eq!(config.preferences, Preferences::default());
    }

    #[test]
    fn preferences_survive_a_save_and_load() {
        let path = temp_path("roundtrip");
        let mut config = Config::load(&path);
        config.preferences.model = "haiku".into();
        config.preferences.instructions = "Run Pint.".into();
        config.preferences.banners = false;
        config.save();
        assert_eq!(Config::load(&path).preferences, config.preferences);
    }

    #[test]
    fn missing_preference_fields_fall_back_to_their_defaults() {
        let path = temp_path("partial");
        std::fs::write(&path, r#"{"preferences": {"model": "opus"}}"#).unwrap();
        let preferences = Config::load(&path).preferences;
        assert_eq!(preferences.model, "opus");
        assert_eq!(preferences.permission_mode, "auto");
        assert_eq!(preferences.sound, "Glass");
    }

    #[test]
    fn the_defaults_are_valid() {
        assert!(Preferences::default().validate().is_ok());
    }

    #[test]
    fn values_the_settings_page_doesnt_offer_are_rejected() {
        let cases: Vec<(&str, Box<dyn Fn(&mut Preferences)>)> = vec![
            ("appearance", Box::new(|p| p.appearance = "neon".into())),
            ("model", Box::new(|p| p.model = "--dangerously".into())),
            ("permission mode", Box::new(|p| p.permission_mode = "bypassPermissions".into())),
            ("editor", Box::new(|p| p.editor = "/bin/sh".into())),
            ("terminal", Box::new(|p| p.terminal = "Hyper".into())),
            ("sound", Box::new(|p| p.sound = "../../etc/passwd".into())),
        ];
        for (what, change) in cases {
            let mut preferences = Preferences::default();
            change(&mut preferences);
            let error = preferences.validate().unwrap_err();
            assert!(error.contains(what), "{what}: {error}");
        }
    }

    #[test]
    fn very_long_instructions_are_rejected() {
        let preferences = Preferences { instructions: "x".repeat(10_001), ..Preferences::default() };
        assert!(preferences.validate().is_err());
    }
}
