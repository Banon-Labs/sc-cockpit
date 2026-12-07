//! Whether the game window has keyboard focus (SPEC §7, §10): one of the two
//! desktop-specific parts (the other, keeping the dashboard on top without
//! focus, is `ontop.rs`). Hyprland: its IPC socket's `activewindow`, compared
//! by process id with the running game. Only the pid is read; nothing about
//! the focused window is kept or logged.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Game,
    NotGame,
    /// This desktop is not one the app can ask.
    Unknown,
}

pub(crate) fn hyprland_socket() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let run = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&run).join("hypr").join(sig).join(".socket.sock"))
}

fn active_pid_hyprland(sock: &Path) -> Option<i64> {
    let mut s = std::os::unix::net::UnixStream::connect(sock).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
    s.write_all(b"j/activewindow").ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&buf).ok()?;
    v.get("pid")?.as_i64()
}

/// Hyprland's `input:follow_mouse` when it is 1 (focus follows the pointer
/// over windows); false otherwise or when it cannot be asked.
pub fn follow_mouse_on() -> bool {
    let Some(sock) = hyprland_socket() else { return false };
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(sock) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    if s.write_all(b"j/getoption input:follow_mouse").is_err() {
        return false;
    }
    let mut buf = Vec::new();
    if s.read_to_end(&mut buf).is_err() {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&buf).ok().and_then(|v| v.get("int")?.as_i64()) == Some(1)
}

pub fn game() -> Focus {
    let games = sc_cockpit_core::discovery::running_games(Path::new("/proc"));
    if games.is_empty() {
        return Focus::NotGame;
    }
    let Some(sock) = hyprland_socket() else { return Focus::Unknown };
    match active_pid_hyprland(&sock) {
        Some(pid) if games.iter().any(|g| i64::from(g.pid) == pid) => Focus::Game,
        Some(_) => Focus::NotGame,
        None => Focus::Unknown,
    }
}
