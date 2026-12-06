//! Which install the app uses (SPEC §3): the folder the user named with
//! `--game-dir` or `game_dir` in `settings.toml`, else the one discovery finds.
//! Every command and the dashboard ask here, so they all use the same one.

use std::path::PathBuf;
use std::sync::Mutex;

use sc_cockpit_core::discovery::{self, Install};
use sc_cockpit_core::settings::Settings;

/// The user's choices for this run: the saved settings with the command-line
/// options laid over them.
static CHOICE: Mutex<Option<Settings>> = Mutex::new(None);

pub fn settings_path() -> Option<PathBuf> {
    discovery::config_home().map(|c| Settings::path(&c))
}

/// Read the saved settings and lay the command-line options over them.
pub fn init(game_dir: Option<PathBuf>) {
    let mut s = match settings_path().map(|p| Settings::load(&p)) {
        Some(Ok(s)) => s,
        Some(Err(e)) => {
            eprintln!("settings: {e}; using the defaults");
            Settings::default()
        }
        None => Settings::default(),
    };
    if game_dir.is_some() {
        s.game_dir = game_dir;
    }
    *CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(s);
}

/// The current choices (the saved settings if `init` was not called).
pub fn choice() -> Settings {
    if let Some(s) = CHOICE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return s;
    }
    settings_path().and_then(|p| Settings::load(&p).ok()).unwrap_or_default()
}

/// The install to use.
pub fn install() -> Result<Install, String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    discovery::locate(choice().game_dir.as_deref(), discovery::config_home().as_deref(), home.as_deref())
}
