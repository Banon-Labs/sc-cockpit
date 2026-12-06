//! Finding the Star Citizen install and the running game on Linux
//! (SOURCES.md, "Installation layout").
//!
//! Facts relied on:
//! - The LUG Helper stores the Wine prefix in
//!   `${XDG_CONFIG_HOME:-~/.config}/starcitizen-lug/winedir.conf` and the game
//!   folder in `gamedir.conf`, one path per file; its defaults are
//!   `~/Games/star-citizen` and `<prefix>/drive_c/Program Files/Roberts Space
//!   Industries/StarCitizen`; its launch script is `<prefix>/sc-launch.sh`.
//! - Channels (`LIVE`, `PTU`, ...) are folders of the game folder that hold a
//!   `build_manifest.id` (JSON, `Data.{Branch, Version, RequestedP4ChangeNum}`).
//! - Per channel: `Game.log`, `logbackups/`, `user.cfg` (case varies),
//!   `user/client/0/Profiles/default/actionmaps.xml`, `Data.p4k`.
//! - The running game's command line starts with its Windows path, which ends
//!   in `\<CHANNEL>\Bin64` + `StarCitizen.exe` (separators mixed).

use std::fs;
use std::path::{Path, PathBuf};

pub const LUG_SUBDIR: &str = "starcitizen-lug";
pub const DEFAULT_GAME_SUBPATH: &str = "drive_c/Program Files/Roberts Space Industries/StarCitizen";
pub const LAUNCH_SCRIPT: &str = "sc-launch.sh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// Wine prefix, when known.
    pub prefix: Option<PathBuf>,
    /// The `StarCitizen` folder that holds the channels.
    pub game_dir: PathBuf,
    /// How it was found.
    pub found_by: FoundBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoundBy {
    LugConfig,
    LugDefault,
    Manual,
}

fn read_path_file(p: &Path) -> Option<PathBuf> {
    let s = fs::read_to_string(p).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// `$XDG_CONFIG_HOME`, or `$HOME/.config`.
pub fn config_home() -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME") {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")),
    }
}

/// Look for the install the LUG Helper knows about, then its default location.
pub fn find_install(config_home: Option<&Path>, home: Option<&Path>) -> Option<Install> {
    if let Some(cfg) = config_home {
        let dir = cfg.join(LUG_SUBDIR);
        let prefix = read_path_file(&dir.join("winedir.conf"));
        let game = read_path_file(&dir.join("gamedir.conf"))
            .or_else(|| prefix.as_ref().map(|p| p.join(DEFAULT_GAME_SUBPATH)));
        if let Some(game_dir) = game.filter(|g| g.is_dir()) {
            return Some(Install { prefix, game_dir, found_by: FoundBy::LugConfig });
        }
    }
    let prefix = home?.join("Games/star-citizen");
    let game_dir = prefix.join(DEFAULT_GAME_SUBPATH);
    game_dir.is_dir().then_some(Install { prefix: Some(prefix), game_dir, found_by: FoundBy::LugDefault })
}

impl Install {
    pub fn manual(game_dir: PathBuf, prefix: Option<PathBuf>) -> Self {
        Self { prefix, game_dir, found_by: FoundBy::Manual }
    }

    pub fn launch_script(&self) -> Option<PathBuf> {
        self.prefix.as_ref().map(|p| p.join(LAUNCH_SCRIPT)).filter(|p| p.is_file())
    }

    /// Channel folders, sorted by name.
    pub fn channels(&self) -> Vec<Channel> {
        let Ok(rd) = fs::read_dir(&self.game_dir) else { return Vec::new() };
        let mut out: Vec<Channel> = rd
            .flatten()
            .filter(|e| e.path().join("build_manifest.id").is_file())
            .map(|e| Channel::open(e.path()))
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    pub branch: Option<String>,
    pub version: Option<String>,
    pub p4_change: Option<String>,
}

fn json_str(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let d = v.get("Data")?;
        Some(Self {
            branch: d.get("Branch").and_then(json_str),
            version: d.get("Version").and_then(json_str),
            p4_change: d.get("RequestedP4ChangeNum").and_then(json_str),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    pub name: String,
    pub dir: PathBuf,
    pub manifest: Option<Manifest>,
}

impl Channel {
    pub fn open(dir: PathBuf) -> Self {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let manifest = fs::read_to_string(dir.join("build_manifest.id")).ok().and_then(|t| Manifest::parse(&t));
        Self { name, dir, manifest }
    }
    pub fn game_log(&self) -> PathBuf {
        self.dir.join("Game.log")
    }
    pub fn log_backups(&self) -> PathBuf {
        self.dir.join("logbackups")
    }
    pub fn data_p4k(&self) -> PathBuf {
        self.dir.join("Data.p4k")
    }
    pub fn actionmaps(&self) -> PathBuf {
        self.dir.join("user/client/0/Profiles/default/actionmaps.xml")
    }
    /// `user.cfg`, matched case-insensitively; the lower-case name if absent.
    pub fn user_cfg(&self) -> PathBuf {
        fs::read_dir(&self.dir)
            .ok()
            .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("user.cfg"))))
            .unwrap_or_else(|| self.dir.join("user.cfg"))
    }
}

/// A running game process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningGame {
    pub pid: u32,
    /// The channel folder name taken from the executable's path, if present.
    pub channel: Option<String>,
}

/// Recognise the game from a process's first command-line argument.
pub fn game_from_argv0(argv0: &str) -> Option<Option<String>> {
    let norm = argv0.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if !lower.ends_with("/bin64/starcitizen.exe") {
        return None;
    }
    let parts: Vec<&str> = norm.split('/').collect();
    // [..., <CHANNEL>, Bin64, StarCitizen.exe]
    Some(parts.len().checked_sub(3).map(|i| parts[i].to_owned()).filter(|c| !c.is_empty()))
}

/// Scan `/proc` (or another proc root, for tests) for running game processes.
pub fn running_games(proc_root: &Path) -> Vec<RunningGame> {
    let Ok(rd) = fs::read_dir(proc_root) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(cmd) = fs::read(e.path().join("cmdline")) else { continue };
        let argv0 = cmd.split(|&b| b == 0).next().unwrap_or_default();
        if let Some(channel) = game_from_argv0(&String::from_utf8_lossy(argv0)) {
            out.push(RunningGame { pid, channel });
        }
    }
    out.sort_by_key(|g| g.pid);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lug_config_then_channels() {
        let t = tempfile::tempdir().unwrap();
        let prefix = t.path().join("prefix");
        let game = prefix.join(DEFAULT_GAME_SUBPATH);
        let live = game.join("LIVE");
        fs::create_dir_all(&live).unwrap();
        fs::write(live.join("build_manifest.id"), r#"{"Data":{"Branch":"sc-alpha-4.10.0","Version":"4.10.201.48085","RequestedP4ChangeNum":"13220821"}}"#).unwrap();
        fs::write(live.join("USER.cfg"), "r_WindowMode = 1\n").unwrap();
        fs::create_dir_all(game.join("notachannel")).unwrap();
        let cfg = t.path().join("cfg");
        fs::create_dir_all(cfg.join(LUG_SUBDIR)).unwrap();
        fs::write(cfg.join(LUG_SUBDIR).join("winedir.conf"), format!("{}\n", prefix.display())).unwrap();

        let inst = find_install(Some(&cfg), None).unwrap();
        assert_eq!(inst.found_by, FoundBy::LugConfig);
        assert_eq!(inst.game_dir, game);
        let ch = inst.channels();
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].name, "LIVE");
        assert_eq!(ch[0].manifest.as_ref().unwrap().p4_change.as_deref(), Some("13220821"));
        assert_eq!(ch[0].user_cfg(), live.join("USER.cfg"));
    }

    #[test]
    fn falls_back_to_default_location_and_none() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(find_install(Some(t.path()), Some(t.path())), None);
        fs::create_dir_all(t.path().join("Games/star-citizen").join(DEFAULT_GAME_SUBPATH)).unwrap();
        assert_eq!(find_install(None, Some(t.path())).unwrap().found_by, FoundBy::LugDefault);
    }

    #[test]
    fn recognises_the_game_process() {
        let a = r"Z:\home\u\Games\star-citizen\drive_c\Program Files\Roberts Space Industries\StarCitizen\LIVE\Bin64/StarCitizen.exe";
        assert_eq!(game_from_argv0(a), Some(Some("LIVE".into())));
        assert_eq!(game_from_argv0(r"C:\x\RSI Launcher.exe"), None);
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("42")).unwrap();
        fs::write(t.path().join("42/cmdline"), format!("{a}\0-no_login_dialog\0")).unwrap();
        fs::create_dir_all(t.path().join("43")).unwrap();
        fs::write(t.path().join("43/cmdline"), b"/usr/bin/bash\0").unwrap();
        assert_eq!(running_games(t.path()), vec![RunningGame { pid: 42, channel: Some("LIVE".into()) }]);
    }
}
