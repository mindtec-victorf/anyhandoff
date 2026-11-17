//! The tray's own settings: the user's colour and whether the "pin the dot" hint was seen.
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings { pub hue: f32, pub pinned_hint_seen: bool, pub host_relay: bool }

impl Default for Settings { fn default() -> Self { Settings { hue: 211.0, pinned_hint_seen: false, host_relay: false } } }

impl Settings {
    /// Missing or broken file: the defaults (blue, hint not seen), never an error.
    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    /// Best effort: a settings file that can't be written costs only the next start's colour.
    pub fn save(&self, path: &Path) {
        if let Some(d) = path.parent() { let _ = std::fs::create_dir_all(d); }
        let _ = std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("trayui-settings-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test] fn broken_settings_fall_back_to_blue() {
        let d = tempdir(); std::fs::write(d.join("settings.json"), "{not json").unwrap();
        assert_eq!(Settings::load(&d.join("settings.json")).hue, 211.0);
        assert_eq!(Settings::load(&d.join("missing.json")).hue, 211.0);
        assert!(!Settings::load(&d.join("missing.json")).pinned_hint_seen);
    }
    #[test] fn the_colour_survives_a_restart() {
        let d = tempdir(); let p = d.join("settings.json");
        Settings { hue: 265.0, pinned_hint_seen: true, host_relay: true }.save(&p);
        assert_eq!(Settings::load(&p), Settings { hue: 265.0, pinned_hint_seen: true, host_relay: true });
    }
}
