use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::atomic_write_json;

pub const CONFIG_FILE_NAME: &str = "config.json";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";
pub const ALT_GEMINI_MODEL: &str = "gemini-3.8-flash";
pub const DEFAULT_OLLAMA_ENDPOINT: &str = "http://localhost:11434/v1/chat/completions";
pub const DEFAULT_OLLAMA_MODEL: &str = "gemma3:4b";
pub const DEFAULT_FONT_FAMILY: &str = "Hitmarker Text";
pub const DEFAULT_LINK_PORT: u16 = 52841;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub schema_version: u32,
    pub general: GeneralConfig,
    pub hotkeys: HotkeysConfig,
    pub gaming: GamingConfig,
    pub pomodoro: PomodoroConfig,
    pub currency: CurrencyConfig,
    pub ai: AiConfig,
    pub updates: UpdatesConfig,
    pub lyrics: LyricsConfig,
    pub link: LinkConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            general: GeneralConfig::default(),
            hotkeys: HotkeysConfig::default(),
            gaming: GamingConfig::default(),
            pomodoro: PomodoroConfig::default(),
            currency: CurrencyConfig::default(),
            ai: AiConfig::default(),
            updates: UpdatesConfig::default(),
            lyrics: LyricsConfig::default(),
            link: LinkConfig::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GeneralConfig {
    pub idle_style: String,
    pub idle_timeout_secs: u32,
    pub oled_pixel_shift: bool,
    pub hide_in_fullscreen: bool,
    pub autostart_enabled: bool,
    pub show_pomodoro_minutes_collapsed: bool,
    pub font_family: String,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            idle_style: "compact".to_string(),
            idle_timeout_secs: 15,
            oled_pixel_shift: true,
            hide_in_fullscreen: true,
            autostart_enabled: false,
            show_pomodoro_minutes_collapsed: false,
            font_family: DEFAULT_FONT_FAMILY.to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HotkeysConfig {
    pub toggle_expand: String,
    pub toggle_sleep: String,
    pub quick_ask: String,
    pub toggle_gaming: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            toggle_expand: "Ctrl+Alt+Space".to_string(),
            toggle_sleep: "Ctrl+Alt+Shift+R".to_string(),
            quick_ask: "Ctrl+Alt+Q".to_string(),
            toggle_gaming: "Ctrl+Alt+G".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GamingConfig {
    pub enabled: bool,
    pub hud_position: String,
    pub notify_peek_enabled: bool,
    pub notify_app_allowlist: Vec<String>,
}

impl Default for GamingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hud_position: "top_center".to_string(),
            notify_peek_enabled: true,
            notify_app_allowlist: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PomodoroConfig {
    pub focus_minutes: u32,
    pub short_break_minutes: u32,
    pub long_break_minutes: u32,
    pub sound_enabled: bool,
}

impl Default for PomodoroConfig {
    fn default() -> Self {
        Self {
            focus_minutes: 25,
            short_break_minutes: 5,
            long_break_minutes: 15,
            sound_enabled: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CurrencyConfig {
    pub base: String,
    pub quote: String,
    pub pinned_quotes: Vec<String>,
    pub cache_ttl_minutes: u64,
}

impl Default for CurrencyConfig {
    fn default() -> Self {
        Self {
            base: "USD".to_string(),
            quote: "IDR".to_string(),
            pinned_quotes: vec!["IDR".to_string(), "EUR".to_string(), "JPY".to_string()],
            cache_ttl_minutes: 60,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AiConfig {
    pub provider: String,
    pub gemini_model: String,
    pub encrypted_gemini_key_b64: String,
    pub ollama_endpoint: String,
    pub ollama_model: String,
    pub translate_target_lang: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            provider: "gemini".to_string(),
            gemini_model: DEFAULT_GEMINI_MODEL.to_string(),
            encrypted_gemini_key_b64: String::new(),
            ollama_endpoint: DEFAULT_OLLAMA_ENDPOINT.to_string(),
            ollama_model: DEFAULT_OLLAMA_MODEL.to_string(),
            translate_target_lang: "English".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdatesConfig {
    pub check_enabled: bool,
    pub last_checked_unix: u64,
    pub dismissed_version: String,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check_enabled: true,
            last_checked_unix: 0,
            dismissed_version: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LyricsConfig {
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LinkConfig {
    pub enabled: bool,
    pub port: u16,
    pub bind_ip_override: String,
    pub auto_push_clipboard: bool,
    pub encrypted_psk_b64: String,
    pub paired_device_name: String,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_LINK_PORT,
            bind_ip_override: String::new(),
            auto_push_clipboard: false,
            encrypted_psk_b64: String::new(),
            paired_device_name: String::new(),
        }
    }
}

pub fn config_path(dir: &Path) -> PathBuf {
    dir.join(CONFIG_FILE_NAME)
}

/// Read-only on startup: returns defaults without creating directories or writing files.
pub fn load_or_default(dir: &Path) -> AppConfig {
    let path = config_path(dir);
    let Ok(bytes) = fs::read(&path) else {
        return AppConfig::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save(dir: &Path, cfg: &AppConfig) -> Result<(), String> {
    atomic_write_json(&config_path(dir), cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{resolve_storage_dir, PORTABLE_MARKER};

    #[test]
    fn config_round_trips_with_defaults() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.ai.gemini_model, DEFAULT_GEMINI_MODEL);
        assert_eq!(cfg.currency.base, "USD");
        assert_eq!(cfg.currency.quote, "IDR");
        assert_eq!(cfg.currency.cache_ttl_minutes, 60);
        assert_eq!(cfg.hotkeys.toggle_gaming, "Ctrl+Alt+G");
        assert!(!cfg.gaming.enabled);
        assert_eq!(cfg.gaming.hud_position, "top_center");
        assert!(cfg.gaming.notify_peek_enabled);
        assert!(cfg.gaming.notify_app_allowlist.is_empty());
        assert!(cfg.updates.check_enabled);
        assert_eq!(cfg.updates.last_checked_unix, 0);
        assert!(cfg.updates.dismissed_version.is_empty());
        assert!(!cfg.lyrics.enabled);
        assert_eq!(cfg.general.font_family, DEFAULT_FONT_FAMILY);

        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, cfg);

        // Missing fields fall back to defaults (including legacy configs without gaming/updates/lyrics).
        let partial: AppConfig = serde_json::from_str(
            r#"{"schema_version":1,"hotkeys":{"toggle_expand":"Ctrl+Alt+Space"}}"#,
        )
        .unwrap();
        assert_eq!(partial.ai.provider, "gemini");
        assert_eq!(partial.currency.pinned_quotes, vec!["IDR", "EUR", "JPY"]);
        assert_eq!(partial.hotkeys.toggle_gaming, "Ctrl+Alt+G");
        assert!(!partial.gaming.enabled);
        assert_eq!(partial.gaming.hud_position, "top_center");
        assert!(partial.updates.check_enabled);
        assert_eq!(partial.updates.last_checked_unix, 0);
        assert!(partial.updates.dismissed_version.is_empty());
        assert!(!partial.lyrics.enabled);
        assert_eq!(partial.general.font_family, DEFAULT_FONT_FAMILY);
    }

    #[test]
    fn link_config_defaults_disabled_and_backward_compatible() {
        let partial: AppConfig = serde_json::from_str(r#"{"schema_version":1}"#).unwrap();
        assert!(!partial.link.enabled);
        assert_eq!(partial.link.port, DEFAULT_LINK_PORT);
        assert!(partial.link.bind_ip_override.is_empty());
        assert!(!partial.link.auto_push_clipboard);
        assert!(partial.link.encrypted_psk_b64.is_empty());
        assert!(partial.link.paired_device_name.is_empty());
    }

    #[test]
    fn resolves_portable_vs_appdata_storage() {
        let tmp = std::env::temp_dir().join("robi_storage_test_portable");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let appdata = PathBuf::from(r"C:\Users\Test\AppData\Roaming");

        // Without marker -> %APPDATA%\Robi
        assert_eq!(
            resolve_storage_dir(&tmp, Some(&appdata)),
            appdata.join("Robi")
        );

        // With marker -> <exe_dir>\data
        fs::write(tmp.join(PORTABLE_MARKER), b"").unwrap();
        assert_eq!(resolve_storage_dir(&tmp, Some(&appdata)), tmp.join("data"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn config_serialization_stores_only_encrypted_key() {
        let tmp = std::env::temp_dir().join("robi_config_dpapi_test");
        let _ = fs::remove_dir_all(&tmp);
        let dummy = b"AQ.DUMMY_TEST_KEY_NOT_REAL";
        let encrypted = crate::win32::dpapi::protect_secret_b64(dummy).unwrap();

        let mut cfg = AppConfig::default();
        cfg.ai.encrypted_gemini_key_b64 = encrypted;
        save(&tmp, &cfg).unwrap();

        let raw_json = fs::read_to_string(config_path(&tmp)).unwrap();
        assert!(!raw_json.contains("AQ.DUMMY_TEST_KEY_NOT_REAL"));
        assert!(!raw_json.contains("DUMMY_TEST_KEY"));

        let val: serde_json::Value = serde_json::from_str(&raw_json).unwrap();
        let stored = val["ai"]["encrypted_gemini_key_b64"]
            .as_str()
            .unwrap_or_default();
        assert!(!stored.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
