//! Watches the install, the running game and its `Game.log`, and says in
//! plain words what state the game is in (SPEC §3, §5). For every channel it
//! also says whether telemetry was on in its last session, from that
//! channel's `Game.log` (`<Startup Settings>` `GRPC_CLIENT_SERVER_ENABLED` and
//! the `<GRPC Server>` endpoint, SOURCES.md "Game.log"), game running or not.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use sc_cockpit_core::discovery::{self, Channel, Install};
use sc_cockpit_core::gamelog::{self, Tailer};
use sc_cockpit_core::session::Session;

/// What a channel's last `Game.log` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastLog {
    Missing,
    Unreadable(String),
    Read(Session),
}

/// One channel's telemetry, from its last session's log (or the running one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelTelemetry {
    pub name: String,
    pub version: Option<String>,
    /// The log is the running game's current session.
    pub this_session: bool,
    pub log: LastLog,
}

/// One line for a channel.
pub fn channel_line(c: &ChannelTelemetry) -> String {
    let mut head = c.name.clone();
    if let Some(v) = &c.version {
        head.push(' ');
        head.push_str(v);
    }
    let when = if c.this_session { "this session" } else { "last session" };
    let what = match &c.log {
        LastLog::Missing => "no Game.log yet".to_owned(),
        LastLog::Unreadable(e) => format!("Game.log unreadable: {e}"),
        LastLog::Read(s) if !s.startup_seen => format!("{when}: its Game.log has no startup settings yet"),
        LastLog::Read(s) if !s.telemetry.env_enabled => format!("{when}: telemetry off (started without GRPC_CLIENT_SERVER_ENABLED=true)"),
        LastLog::Read(s) if s.telemetry.endpoints.is_empty() => format!("{when}: telemetry asked for, but no telemetry server registered"),
        LastLog::Read(s) => format!("{when}: telemetry on (server {})", s.telemetry.endpoints.join(", ")),
    };
    format!("{head} · {what}")
}

/// Read a whole `Game.log` into a session.
pub fn read_last_log(path: &Path) -> LastLog {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut s = Session::default();
            for e in gamelog::parse_all(&bytes) {
                s.observe(&e);
            }
            LastLog::Read(s)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => LastLog::Missing,
        Err(e) => LastLog::Unreadable(e.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The channel whose `Game.log` is followed: the running game's, else the one in use.
    pub channel: Option<String>,
    pub version: Option<String>,
    pub running: bool,
    pub session: Session,
    pub install_found: bool,
    /// Why no install is in use, when that is known.
    pub install_error: Option<String>,
    /// Every channel in the install, by name.
    pub channels: Vec<String>,
    /// The channel the buttons use (see `crate::install`).
    pub in_use: Option<String>,
    /// What the user should know about the channel choice.
    pub channel_note: Option<String>,
    /// Telemetry per channel, from each one's last `Game.log`.
    pub per_channel: Vec<ChannelTelemetry>,
}

/// Grace given to a game started with telemetry asked for, from the first
/// time the dashboard sees it so, before an absent or silent server is called
/// "this build sends no telemetry". The verified build registered its server
/// about 4.4 s after the startup settings (SOURCES.md, the `<Startup
/// Settings>` and `<GRPC Server>` sample); 60 s is a chosen margin, not a
/// measured limit.
pub const NO_TELEMETRY_AFTER: Duration = Duration::from_secs(60);

/// What the live check found, as far as the judgement needs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    Live,
    /// Connecting or calling failed (e.g. connection refused).
    NotReached,
    /// Connected, but no frame came.
    NoFrames,
    /// Frames came, then the stream ended.
    Ended,
}

impl From<&sc_cockpit_core::source::Mode> for Feed {
    fn from(m: &sc_cockpit_core::source::Mode) -> Self {
        use sc_cockpit_core::source::{Cause, Mode};
        match m {
            Mode::Live => Feed::Live,
            Mode::Demo { cause: Cause::NotReached, .. } => Feed::NotReached,
            Mode::Demo { cause: Cause::NoFrames, .. } => Feed::NoFrames,
            Mode::Demo { cause: Cause::Ended, .. } => Feed::Ended,
        }
    }
}

/// Whether the running game sends telemetry (SPEC §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    NotRunning,
    Starting,
    /// Started without `GRPC_CLIENT_SERVER_ENABLED=true`.
    NotAskedFor,
    Live,
    /// Asked for, not there yet; still within the grace time.
    Waiting,
    /// Asked for, and after the grace time still no server or no frames.
    BuildSendsNone(String),
}

/// Turns the status and the live check into a [`Verdict`], timing the grace.
#[derive(Debug, Default)]
pub struct Judge {
    bad_since: Option<Instant>,
}

impl Judge {
    pub fn judge(&mut self, s: &Status, feed: Feed, now: Instant) -> Verdict {
        let sess = &s.session;
        let v = if !s.running {
            Verdict::NotRunning
        } else if !sess.startup_seen {
            Verdict::Starting
        } else if !sess.telemetry.env_enabled {
            Verdict::NotAskedFor
        } else if feed == Feed::Live {
            Verdict::Live
        } else {
            let since = *self.bad_since.get_or_insert(now);
            if now.duration_since(since) < NO_TELEMETRY_AFTER {
                return Verdict::Waiting;
            }
            let why = if sess.telemetry.endpoints.is_empty() {
                "it was started with GRPC_CLIENT_SERVER_ENABLED=true but registered no telemetry server".to_owned()
            } else {
                let at = sess.telemetry.endpoints.join(", ");
                match feed {
                    Feed::NoFrames => format!("its telemetry server ({at}) takes the connection but sends nothing"),
                    Feed::Ended => format!("its telemetry server ({at}) stopped sending"),
                    _ => format!("its telemetry server ({at}) does not answer"),
                }
            };
            return Verdict::BuildSendsNone(why);
        };
        self.bad_since = None;
        v
    }
}

/// The status for the dashboard header: the game's state, the channel note,
/// then one line per channel.
pub fn describe(s: &Status) -> String {
    describe_judged(s, None)
}

/// [`describe`], with the game's line from the verdict when it found that the
/// running build sends no telemetry.
pub fn describe_judged(s: &Status, v: Option<&Verdict>) -> String {
    let mut out = match v {
        Some(Verdict::BuildSendsNone(why)) if s.install_found => format!("{} · game running · this build sends no telemetry: {why}", head(s)),
        _ => describe_game(s),
    };
    if !s.install_found {
        return out;
    }
    if let Some(n) = &s.channel_note {
        out.push('\n');
        out.push_str(n);
    }
    for c in &s.per_channel {
        out.push('\n');
        out.push_str(&channel_line(c));
    }
    out
}

fn head(s: &Status) -> String {
    let mut head = s.channel.clone().unwrap_or_else(|| "?".into());
    if let Some(v) = &s.version {
        head.push(' ');
        head.push_str(v);
    }
    head
}

fn describe_game(s: &Status) -> String {
    if !s.install_found {
        return s.install_error.clone().unwrap_or_else(|| discovery::NOT_FOUND.into());
    }
    let head = head(s);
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
    in_use: Option<String>,
    channel_note: Option<String>,
    channel_names: Vec<String>,
    /// Last-session logs by path, with the size and time they were read at.
    logs: BTreeMap<PathBuf, (u64, Option<SystemTime>, LastLog)>,
    per_channel: Vec<ChannelTelemetry>,
}

impl Watch {
    fn new() -> Self {
        Self { install: None, install_error: None, install_checked: None, channel: None, tailer: None, session: Session::default(), in_use: None, channel_note: None, channel_names: Vec::new(), logs: BTreeMap::new(), per_channel: Vec::new() }
    }

    /// A channel's last log, read again only when its size or time changed.
    fn last_log(&mut self, path: &Path) -> LastLog {
        let meta = std::fs::metadata(path).ok();
        let key = (meta.as_ref().map_or(0, |m| m.len()), meta.as_ref().and_then(|m| m.modified().ok()));
        if let Some((len, time, log)) = self.logs.get(path)
            && (*len, *time) == key
        {
            return log.clone();
        }
        let log = read_last_log(path);
        self.logs.insert(path.to_path_buf(), (key.0, key.1, log.clone()));
        log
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
            let running_channel = games.iter().find_map(|g| g.channel.clone());
            let chosen = crate::install::choice().channel;
            self.channel_names = channels.iter().map(|c| c.name.clone()).collect();
            let in_use = match discovery::pick_channel(&channels, chosen.as_deref(), running_channel.as_deref()) {
                Ok((c, why)) => {
                    self.channel_note = discovery::pick_note(&channels, &c, &why, running_channel.as_deref());
                    Some(c)
                }
                Err(e) => {
                    self.channel_note = Some(e);
                    None
                }
            };
            self.in_use = in_use.as_ref().map(|c| c.name.clone());
            // The log of the game that runs, whatever channel the buttons use.
            let running_dir = running_channel.as_deref().and_then(|r| channels.iter().find(|c| c.name.eq_ignore_ascii_case(r)));
            let pick = running_dir.cloned().or(in_use);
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
        let channels = self.install.as_ref().map(|i| i.channels()).unwrap_or_default();
        let live_name = self.channel.as_ref().filter(|_| running).map(|c| c.name.clone());
        let mut per_channel = Vec::new();
        for c in &channels {
            let version = c.manifest.as_ref().and_then(|m| m.version.clone());
            let this_session = live_name.as_deref() == Some(c.name.as_str());
            // The running game's log is followed by the tailer; the others are read whole.
            let log = if this_session { LastLog::Read(self.session.clone()) } else { self.last_log(&c.game_log()) };
            per_channel.push(ChannelTelemetry { name: c.name.clone(), version, this_session, log });
        }
        self.per_channel = per_channel;
        Status {
            channel: self.channel.as_ref().map(|c| c.name.clone()),
            version: self.channel.as_ref().and_then(|c| c.manifest.as_ref()).and_then(|m| m.version.clone()),
            running,
            session: self.session.clone(),
            install_found: self.install.is_some(),
            install_error: self.install_error.clone(),
            channels: self.channel_names.clone(),
            in_use: self.in_use.clone(),
            channel_note: self.channel_note.clone(),
            per_channel: self.per_channel.clone(),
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
        Status { channel: Some("LIVE".into()), version: Some("4.10.201".into()), running, session, install_found: true, install_error: None, channels: vec!["LIVE".into()], in_use: Some("LIVE".into()), channel_note: None, per_channel: Vec::new() }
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
        let note = Status { channel_note: Some("2 channels (LIVE, PTU): showing LIVE".into()), ..st(false, true, true) };
        assert_eq!(describe(&note), "LIVE 4.10.201 · game not running\n2 channels (LIVE, PTU): showing LIVE");
    }

    const LOG_ON: &[u8] = b"<2026-12-04T19:00:43.334Z> Log started on Fri Dec  4 19:00:43 2026\r\n\
<2026-12-04T19:00:43.338Z> [Notice] <Startup Settings> 8 settings set: [Team_OnlineTech]\r\n\
<2026-12-04T19:00:43.338Z>    [Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true\r\n\
<2026-12-04T19:00:47.723Z> [Notice] <GRPC Server> Services configured: 1 [Team_OnlineTech][gRPC]\r\n\
<2026-12-04T19:00:47.723Z>    [sc.game.telemetry.v1.GameTelemetryService]: 127.0.0.1:2942 [Insecure]\r\n\
<2026-12-04T19:00:48.000Z> [Notice] <Next> x\r\n";
    const LOG_ASKED: &[u8] = b"<2026-12-04T19:00:43.334Z> Log started on Fri Dec  4 19:00:43 2026\r\n\
<2026-12-04T19:00:43.338Z> [Notice] <Startup Settings> 8 settings set: [Team_OnlineTech]\r\n\
<2026-12-04T19:00:43.338Z>    [Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true\r\n\
<2026-12-04T19:00:48.000Z> [Notice] <Next> x\r\n";
    const LOG_OFF: &[u8] = b"<2026-12-04T19:00:43.334Z> Log started on Fri Dec  4 19:00:43 2026\r\n\
<2026-12-04T19:00:43.338Z> [Notice] <Startup Settings> 7 settings set: [Team_OnlineTech]\r\n\
<2026-12-04T19:00:43.338Z>    [Cmdline  ] --services-config-enabled=true\r\n\
<2026-12-04T19:00:48.000Z> [Notice] <Next> x\r\n";

    #[test]
    fn no_telemetry_state_machine() {
        let t0 = Instant::now();
        let later = t0 + NO_TELEMETRY_AFTER;
        let mut j = Judge::default();
        assert_eq!(j.judge(&st(false, true, true), Feed::NotReached, t0), Verdict::NotRunning);
        assert_eq!(j.judge(&st(true, false, false), Feed::NotReached, t0), Verdict::Starting);
        assert_eq!(j.judge(&st(true, true, false), Feed::NotReached, later), Verdict::NotAskedFor);

        // Asked for, server registered, but refused: waits out the grace, then says so.
        let on = st(true, true, true);
        assert_eq!(j.judge(&on, Feed::NotReached, t0), Verdict::Waiting);
        assert_eq!(j.judge(&on, Feed::NotReached, later - Duration::from_secs(1)), Verdict::Waiting);
        let v = j.judge(&on, Feed::NotReached, later);
        assert_eq!(v, Verdict::BuildSendsNone("its telemetry server (127.0.0.1:2942) does not answer".into()));
        assert!(describe_judged(&on, Some(&v)).starts_with("LIVE 4.10.201 · game running · this build sends no telemetry: its telemetry server"));
        assert!(matches!(j.judge(&on, Feed::NoFrames, later), Verdict::BuildSendsNone(w) if w.contains("sends nothing")));

        // Frames arrive: live, and the grace starts again afterwards.
        assert_eq!(j.judge(&on, Feed::Live, later), Verdict::Live);
        assert_eq!(j.judge(&on, Feed::Ended, later), Verdict::Waiting);

        // No server registered at all, whatever the live check says.
        let mut none = st(true, true, true);
        none.session.telemetry.endpoints.clear();
        let mut j = Judge::default();
        assert_eq!(j.judge(&none, Feed::NotReached, t0), Verdict::Waiting);
        assert!(matches!(j.judge(&none, Feed::NotReached, later), Verdict::BuildSendsNone(w) if w.contains("registered no telemetry server")));
        // The game closes: the clock resets.
        assert_eq!(j.judge(&st(false, true, true), Feed::NotReached, later), Verdict::NotRunning);
        assert_eq!(j.judge(&none, Feed::NotReached, later), Verdict::Waiting);
        // Without a verdict the old wording stays.
        assert_eq!(describe_judged(&none, Some(&Verdict::Waiting)), "LIVE 4.10.201 · game running · telemetry on for this session (server not registered yet)");
    }

    #[test]
    fn channel_lines() {
        let line = |this_session, log| channel_line(&ChannelTelemetry { name: "PTU".into(), version: Some("4.10.3".into()), this_session, log });
        let read = |b: &[u8]| {
            let mut s = Session::default();
            for e in gamelog::parse_all(b) {
                s.observe(&e);
            }
            LastLog::Read(s)
        };
        assert_eq!(line(false, read(LOG_ON)), "PTU 4.10.3 · last session: telemetry on (server 127.0.0.1:2942)");
        assert_eq!(line(true, read(LOG_OFF)), "PTU 4.10.3 · this session: telemetry off (started without GRPC_CLIENT_SERVER_ENABLED=true)");
        assert_eq!(line(false, read(LOG_ASKED)), "PTU 4.10.3 · last session: telemetry asked for, but no telemetry server registered");
        assert_eq!(line(false, LastLog::Read(Session::default())), "PTU 4.10.3 · last session: its Game.log has no startup settings yet");
        assert_eq!(line(false, LastLog::Missing), "PTU 4.10.3 · no Game.log yet");
    }

    #[test]
    fn every_channel_is_reported_with_the_game_closed() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join("StarCitizen");
        for (name, log) in [("LIVE", Some(LOG_ON)), ("PTU", Some(LOG_OFF)), ("EPTU", None)] {
            let d = game.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("build_manifest.id"), r#"{"Data":{"Version":"4.10.1"}}"#).unwrap();
            if let Some(l) = log {
                std::fs::write(d.join("Game.log"), l).unwrap();
            }
        }
        crate::install::init(Some(game.clone()), Some("LIVE".into()));
        let proc_root = t.path().join("proc");
        std::fs::create_dir_all(&proc_root).unwrap();
        let mut w = Watch::new();
        let s = w.tick(&proc_root);
        assert!(!s.running);
        let text = describe(&s);
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            vec![
                "LIVE 4.10.1 · game not running",
                "EPTU 4.10.1 · no Game.log yet",
                "LIVE 4.10.1 · last session: telemetry on (server 127.0.0.1:2942)",
                "PTU 4.10.1 · last session: telemetry off (started without GRPC_CLIENT_SERVER_ENABLED=true)",
            ],
            "{text}"
        );
        // A changed log is read again.
        std::fs::write(game.join("PTU/Game.log"), LOG_ON).unwrap();
        let again = describe(&w.tick(&proc_root));
        assert!(again.contains("PTU 4.10.1 · last session: telemetry on"), "{again}");
    }
}
