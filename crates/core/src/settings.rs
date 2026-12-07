//! The dashboard's own settings that are not layout: which game folder and
//! channel to use when the user chose them, and whether to look for an update
//! on start (SPEC §9). Stored as TOML in
//! `$XDG_CONFIG_HOME/sc-cockpit/settings.toml`; a missing file means "find the
//! install automatically" (SPEC §3) and "check for updates on start".

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// A game folder the user named by hand: the `StarCitizen` folder that
    /// holds the channels, or one channel folder. Used instead of discovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_dir: Option<PathBuf>,
    /// The channel (`LIVE`, `PTU`, ...) the user chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// Look for a new release on start (SPEC §9). On by default; the check
    /// tells the release host the user's IP address and app version.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub update_check: bool,
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

impl Default for Settings {
    fn default() -> Self {
        Settings { game_dir: None, channel: None, update_check: true }
    }
}

impl Settings {
    pub fn path(config_home: &Path) -> PathBuf {
        config_home.join("sc-cockpit").join("settings.toml")
    }

    /// A missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Settings, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes atomically; the defaults are stored by removing the file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if *self == Settings::default() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
                _ => Ok(()),
            };
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic(path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let t = tempfile::tempdir().unwrap();
        let p = Settings::path(t.path());
        assert_eq!(Settings::load(&p).unwrap(), Settings::default());
        let s = Settings { game_dir: Some("/games/StarCitizen".into()), channel: Some("PTU".into()), update_check: true };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).unwrap(), s);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("game_dir = \"/games/StarCitizen\""), "{text}");
        Settings::default().save(&p).unwrap();
        assert!(!p.exists());
        std::fs::write(&p, "channel = \"LIVE\"\n").unwrap();
        assert_eq!(Settings::load(&p).unwrap(), Settings { channel: Some("LIVE".into()), ..Settings::default() });
        std::fs::write(&p, "channel = 3\n").unwrap();
        assert!(Settings::load(&p).is_err());
    }

    #[test]
    fn update_check_defaults_on_and_is_saved_only_when_off() {
        let t = tempfile::tempdir().unwrap();
        let p = Settings::path(t.path());
        assert!(Settings::default().update_check);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "channel = \"LIVE\"\n").unwrap();
        assert!(Settings::load(&p).unwrap().update_check, "a file without the key means on");
        let off = Settings { update_check: false, ..Settings::default() };
        off.save(&p).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "update_check = false\n");
        assert_eq!(Settings::load(&p).unwrap(), off);
        Settings::default().save(&p).unwrap();
        assert!(!p.exists());
        std::fs::write(&p, "update_check = \"no\"\n").unwrap();
        assert!(Settings::load(&p).is_err());
    }
}
