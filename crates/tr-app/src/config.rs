//! Settings kept between runs: last host, escape shortcut, capture switch.
//! Stored as JSON in the platform's config directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::keys::Hotkey;

const DEFAULT_GAME_SHORTCUT: &str = "Ctrl+Option+Shift+G";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// URL of the last host connected to, e.g. `https://main.x.ts.net:7443`.
    pub last_host: Option<String>,
    /// Display id last used on each host, keyed by host URL.
    pub displays: BTreeMap<String, String>,
    /// Escape shortcut, e.g. `Ctrl+Option+Shift+Q`.
    pub release_shortcut: String,
    /// Shortcut that switches the game mouse on and off.
    pub game_shortcut: String,
    /// Show frames per second and ping over the picture.
    pub show_stats: bool,
    /// Capture system shortcuts (Cmd+Tab...) while the window has focus.
    pub capture_system_keys: bool,
    /// Stable id sent with offers; the host uses it to tell viewers apart.
    pub client_id: String,
    /// Play the host's audio.
    pub audio: bool,
    /// 30 fps and 3 Mbps instead of the best the host can do.
    pub data_saver: bool,
    /// Keep the session toolbar on screen instead of hiding it.
    pub toolbar_pinned: bool,
    /// Send controllers to `tr-pad` on the host.
    pub gamepad: bool,
    /// UDP port `tr-pad` listens on.
    pub gamepad_port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            last_host: None,
            displays: BTreeMap::new(),
            release_shortcut: Hotkey::default().to_string(),
            game_shortcut: DEFAULT_GAME_SHORTCUT.into(),
            show_stats: false,
            capture_system_keys: true,
            client_id: String::new(),
            audio: true,
            data_saver: false,
            toolbar_pinned: false,
            gamepad: true,
            gamepad_port: tr_core::pad::DEFAULT_PORT,
        }
    }
}

impl Config {
    /// Read the file; a missing or broken file gives defaults (with a log
    /// line for the broken case) rather than keeping the app from starting.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                log::warn!("could not read {}: {e}", path.display());
                return Self::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            log::warn!("ignoring broken config {}: {e}", path.display());
            Self::default()
        })
    }

    /// Write atomically (temp file plus rename) so a crash mid write never
    /// leaves a half file behind.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// The escape shortcut, falling back to the default when the stored one
    /// does not parse.
    pub fn hotkey(&self) -> Hotkey {
        self.release_shortcut.parse().unwrap_or_else(|e| {
            log::warn!("{e}; using {}", Hotkey::default());
            Hotkey::default()
        })
    }

    /// The game mouse shortcut, falling back like [`Config::hotkey`].
    pub fn game_hotkey(&self) -> Hotkey {
        self.game_shortcut.parse().unwrap_or_else(|e| {
            log::warn!("{e}; using {DEFAULT_GAME_SHORTCUT}");
            DEFAULT_GAME_SHORTCUT.parse().expect("the default parses")
        })
    }

    /// Make sure there is a client id, generating one from the clock and pid
    /// the first time. Returns true when it changed (worth saving).
    pub fn ensure_client_id(&mut self) -> bool {
        if !self.client_id.is_empty() {
            return false;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        self.client_id = format!("tailremote-{:x}{:x}", nanos, std::process::id());
        true
    }
}

/// `<config dir>/tailremote/config.json`, or `None` without a home.
pub fn default_path() -> Option<PathBuf> {
    crate::platform::config_dir().map(|d| d.join("tailremote").join("config.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tr-app-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn missing_file_gives_defaults() {
        let d = temp_dir("missing");
        let c = Config::load(&d.join("nope.json"));
        assert_eq!(c, Config::default());
        assert_eq!(c.hotkey(), Hotkey::default());
    }

    #[test]
    fn save_then_load_round_trips_and_creates_dirs() {
        let d = temp_dir("roundtrip");
        let p = d.join("a/b/config.json");
        let mut c = Config {
            last_host: Some("https://main.x.ts.net:7443".into()),
            ..Config::default()
        };
        c.displays
            .insert("https://main.x.ts.net:7443".into(), "DP-2".into());
        assert!(c.ensure_client_id());
        assert!(!c.ensure_client_id(), "second call keeps the id");
        c.save(&p).unwrap();
        assert_eq!(Config::load(&p), c);
        assert!(!p.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn broken_or_partial_file_falls_back_field_by_field() {
        let d = temp_dir("broken");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("config.json");
        std::fs::write(&p, "{not json").unwrap();
        assert_eq!(Config::load(&p), Config::default());
        // Unknown fields ignored, missing ones defaulted.
        std::fs::write(&p, r#"{"last_host":"https://h:7443","future":1}"#).unwrap();
        let c = Config::load(&p);
        assert_eq!(c.last_host.as_deref(), Some("https://h:7443"));
        assert!(c.capture_system_keys);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bad_shortcut_falls_back_to_default() {
        let c = Config {
            release_shortcut: "Q".into(),
            game_shortcut: "nonsense+".into(),
            ..Config::default()
        };
        assert_eq!(c.hotkey(), Hotkey::default());
        assert_eq!(c.game_hotkey().to_string(), DEFAULT_GAME_SHORTCUT);
    }
}
