//! Which install and channel the app uses (SPEC §3): the folder the user named
//! with `--game-dir` or `game_dir` in `settings.toml`, else the one discovery
//! finds; the channel the user chose (`--channel`, `channel` in
//! `settings.toml`, or the dashboard's CHANNEL button), else the running
//! game's, else the only one, else LIVE. Every command and the dashboard ask
//! here, so they all use the same one.

use std::path::PathBuf;
use std::sync::Mutex;

use sc_cockpit_core::discovery::{self, Channel, Install};
use sc_cockpit_core::settings::Settings;

/// The user's choices for this run: the saved settings with the command-line
/// options laid over them.
static CHOICE: Mutex<Option<Settings>> = Mutex::new(None);

pub fn settings_path() -> Option<PathBuf> {
    discovery::config_home().map(|c| Settings::path(&c))
}

/// Read the saved settings and lay the command-line options over them.
pub fn init(game_dir: Option<PathBuf>, channel: Option<String>) {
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
    if channel.is_some() {
        s.channel = channel;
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

/// Use `name` from now on and save it as the setting (only the channel is
/// written, not options given for this run).
pub fn set_channel(name: &str) -> Result<(), String> {
    {
        let mut g = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = g.clone().unwrap_or_default();
        s.channel = Some(name.to_owned());
        *g = Some(s);
    }
    let Some(path) = settings_path() else { return Err("no config folder (HOME and XDG_CONFIG_HOME are unset)".into()) };
    let mut saved = Settings::load(&path)?;
    saved.channel = Some(name.to_owned());
    saved.save(&path)
}

/// Turn the update check on start on or off and save it (SPEC §9).
pub fn set_update_check(on: bool) -> Result<(), String> {
    {
        let mut g = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = g.clone().unwrap_or_default();
        s.update_check = on;
        *g = Some(s);
    }
    let Some(path) = settings_path() else { return Err("no config folder (HOME and XDG_CONFIG_HOME are unset)".into()) };
    let mut saved = Settings::load(&path)?;
    saved.update_check = on;
    saved.save(&path)
}

/// The channel in use and what to tell the user about the pick.
#[derive(Debug, Clone)]
pub struct InUse {
    pub channel: Channel,
    pub note: Option<String>,
}

/// The channel to use, looking up the running game.
pub fn in_use() -> Result<InUse, String> {
    let running = discovery::running_games(std::path::Path::new("/proc")).into_iter().find_map(|g| g.channel);
    let channels = install()?.channels();
    let (channel, picked) = discovery::pick_channel(&channels, choice().channel.as_deref(), running.as_deref())?;
    let note = discovery::pick_note(&channels, &channel, &picked, running.as_deref());
    Ok(InUse { channel, note })
}

/// The install to use.
pub fn install() -> Result<Install, String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    discovery::locate(choice().game_dir.as_deref(), discovery::config_home().as_deref(), home.as_deref())
}
