//! Watches the install, the running game and its `Game.log`, and says in
//! plain words what state the game is in (SPEC §3, §5).

use std::path::Path;
use std::time::{Duration, Instant};

use sc_cockpit_core::discovery::{self, Channel, Install};
use sc_cockpit_core::gamelog::Tailer;
use sc_cockpit_core::session::Session;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub channel: Option<String>,
    pub version: Option<String>,
    pub running: bool,
    pub session: Session,
    pub install_found: bool,
    /// Why no install is in use, when that is known.
    pub install_error: Option<String>,
}

/// One line for the dashboard header.
pub fn describe(s: &Status) -> String {
    if !s.install_found {
        return s.install_error.clone().unwrap_or_else(|| discovery::NOT_FOUND.into());
    }
    let mut head = s.channel.clone().unwrap_or_else(|| "?".into());
    if let Some(v) = &s.version {
        head.push(' ');
        head.push_str(v);
    }
    if !s.running {
        return format!("{head} · game not running");
    }
    let sess = &s.session;
    if !sess.startup_seen {
        return format!("{head} · game starting");
    }
    if !sess.telemetry.env_enabled {
        return format!(
            "{head} · game running WITHOUT telemetry: it was started without GRPC_CLIENT_SERVER_ENABLED=true; add it to the launch environment and restart the game"
        );
    }
    let mut line = format!("{head} · game running · telemetry on for this session");
    if sess.telemetry.endpoints.is_empty() {
        line.push_str(" (server not registered yet)");
    }
    if let Some(sh) = &sess.shard {
        line.push_str(&format!(" · server {sh}"));
    }
    line
}

struct Watch {
    install: Option<Install>,
    install_error: Option<String>,
    install_checked: Option<Instant>,
    channel: Option<Channel>,
    tailer: Option<Tailer>,
    session: Session,
}

impl Watch {
    fn new() -> Self {
        Self { install: None, install_error: None, install_checked: None, channel: None, tailer: None, session: Session::default() }
    }

    fn tick(&mut self, proc_root: &Path) -> Status {
        if self.install.is_none() && self.install_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            match crate::install::install() {
                Ok(i) => (self.install, self.install_error) = (Some(i), None),
                Err(e) => (self.install, self.install_error) = (None, Some(e)),
            }
            self.install_checked = Some(Instant::now());
        }
        let games = discovery::running_games(proc_root);
        let running = !games.is_empty();
        if let Some(inst) = &self.install {
            let channels = inst.channels();
            let wanted = games.first().and_then(|g| g.channel.clone()).or_else(|| self.channel.as_ref().map(|c| c.name.clone())).unwrap_or_else(|| "LIVE".into());
            let pick = channels.iter().find(|c| c.name == wanted).or_else(|| channels.first()).cloned();
            if pick.as_ref().map(|c| &c.name) != self.channel.as_ref().map(|c| &c.name) {
                self.tailer = pick.as_ref().map(|c| Tailer::new(c.game_log()));
                self.session = Session::default();
                self.channel = pick;
            }
        }
        if let Some(t) = self.tailer.as_mut()
            && let Ok(entries) = t.poll()
        {
            for e in &entries {
                self.session.observe(e);
            }
        }
        Status {
            channel: self.channel.as_ref().map(|c| c.name.clone()),
            version: self.channel.as_ref().and_then(|c| c.manifest.as_ref()).and_then(|m| m.version.clone()),
            running,
            session: self.session.clone(),
            install_found: self.install.is_some(),
            install_error: self.install_error.clone(),
        }
    }
}

/// Start the watcher on its own thread; sends a status when it changes.
pub fn start() -> async_channel::Receiver<Status> {
    let (tx, rx) = async_channel::bounded(4);
    std::thread::spawn(move || {
        let mut w = Watch::new();
        let mut last: Option<Status> = None;
        loop {
            let s = w.tick(Path::new("/proc"));
            if last.as_ref() != Some(&s) {
                eprintln!("status: {}", describe(&s));
                if tx.send_blocking(s.clone()).is_err() {
                    return;
                }
                last = Some(s);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(running: bool, startup: bool, env: bool) -> Status {
        let mut session = Session { startup_seen: startup, ..Session::default() };
        session.telemetry.env_enabled = env;
        session.telemetry.endpoints = if env { vec!["127.0.0.1:2942".into()] } else { vec![] };
        Status { channel: Some("LIVE".into()), version: Some("4.10.201".into()), running, session, install_found: true, install_error: None }
    }

    #[test]
    fn describes_each_state() {
        assert_eq!(describe(&st(false, true, true)), "LIVE 4.10.201 · game not running");
        assert_eq!(describe(&st(true, false, false)), "LIVE 4.10.201 · game starting");
        assert!(describe(&st(true, true, false)).contains("WITHOUT telemetry"));
        assert_eq!(describe(&st(true, true, true)), "LIVE 4.10.201 · game running · telemetry on for this session");
        assert!(describe(&Status { install_found: false, ..st(false, false, false) }).contains("not found"));
        let bad = Status { install_found: false, install_error: Some("game folder /x does not exist".into()), ..st(false, false, false) };
        assert_eq!(describe(&bad), "game folder /x does not exist");
    }
}
