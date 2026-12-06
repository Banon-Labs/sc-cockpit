//! The current game session as `Game.log` describes it (SOURCES.md, "Game.log").
//!
//! Facts relied on (event names and fields as recorded there):
//! - `Log started on ...` is the first entry of a session's log.
//! - `<Startup Settings>` / `<GRPC Server>`: telemetry setup (see
//!   [`crate::gamelog::TelemetrySetup`]).
//! - `<GameTelemetry> Client connected (id=N total=N)`.
//! - `<Join PU> address[..] port[..] shard[..] locationId[..]`.
//! - `<Update Shard Id> New Shard Id: <shard>`.
//! - `<Channel Disconnected> ... reason="..."`.

use crate::gamelog::{Entry, TelemetrySetup};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// Timestamp of the session's first log entry.
    pub started: Option<String>,
    /// The `<Startup Settings>` entry has been seen this session.
    pub startup_seen: bool,
    pub telemetry: TelemetrySetup,
    /// Clients the game reported on its telemetry stream (`total=`).
    pub telemetry_clients: Option<u32>,
    pub shard: Option<String>,
    pub joined_at: Option<String>,
    pub last_disconnect: Option<String>,
}

/// The value inside `name[...]` in `text`.
pub fn bracket_value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}[");
    let mut from = 0;
    while let Some(i) = text[from..].find(&key) {
        let at = from + i;
        // The name must start a word: "shard[" but not "xshard[".
        let starts_word = at == 0 || !text.as_bytes()[at - 1].is_ascii_alphanumeric();
        let start = at + key.len();
        if starts_word && let Some(end) = text[start..].find(']') {
            return Some(&text[start..start + end]);
        }
        from = start;
    }
    None
}

fn quoted_value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let start = text.find(&key)? + key.len();
    let end = text[start..].find('"')?;
    Some(&text[start..start + end])
}

impl Session {
    pub fn observe(&mut self, e: &Entry) {
        if e.event.is_none() && e.text.starts_with("Log started on") {
            *self = Session { started: Some(e.timestamp.clone()), ..Session::default() };
            return;
        }
        self.telemetry.observe(e);
        match e.event.as_deref() {
            Some("Startup Settings") => self.startup_seen = true,
            Some("GameTelemetry") => {
                if let Some(total) = e.text.split("total=").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok()) {
                    self.telemetry_clients = Some(total);
                }
            }
            Some("Join PU") => {
                if let Some(s) = bracket_value(&e.text, "shard") {
                    self.shard = Some(s.to_owned());
                }
                self.joined_at = Some(e.timestamp.clone());
            }
            Some("Update Shard Id") => {
                if let Some(s) = e.text.split("New Shard Id:").nth(1).map(str::trim).and_then(|s| s.split_whitespace().next()) {
                    self.shard = Some(s.to_owned());
                }
            }
            Some("Channel Disconnected") => {
                self.last_disconnect = quoted_value(&e.text, "reason").map(str::to_owned);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamelog::parse_all;

    const LOG: &[u8] = b"<2026-12-04T19:00:43.334Z> Log started on Fri Dec  4 19:00:43 2026\r\n\
<2026-12-04T19:00:43.338Z> [Notice] <Startup Settings> 8 settings set: [Team_OnlineTech]\r\n\
<2026-12-04T19:00:43.338Z>    [Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true\r\n\
<2026-12-04T19:01:45.219Z> [Notice] <Join PU> address[10.0.0.1] port[64325] shard[pub_euw1b_123_45] locationId[99] [Team_GameServices]\r\n\
<2026-12-04T19:06:28.771Z> [Notice] <GameTelemetry> Client connected (id=1 total=2) [Team_GameServices][Services]\r\n\
<2026-12-04T19:10:00.000Z> [Notice] <Update Shard Id> New Shard Id: pub_euw1b_123_46 [Team]\r\n\
<2026-12-04T19:20:00.000Z> [Notice] <Channel Disconnected> cause=30010 reason=\"Nub destroyed\" frame=1\r\n";

    #[test]
    fn builds_the_session() {
        let mut s = Session::default();
        for e in parse_all(LOG) {
            s.observe(&e);
        }
        assert_eq!(s.started.as_deref(), Some("2026-12-04T19:00:43.334Z"));
        assert!(s.startup_seen);
        assert!(s.telemetry.env_enabled);
        assert_eq!(s.telemetry_clients, Some(2));
        assert_eq!(s.shard.as_deref(), Some("pub_euw1b_123_46"));
        assert_eq!(s.joined_at.as_deref(), Some("2026-12-04T19:01:45.219Z"));
        assert_eq!(s.last_disconnect.as_deref(), Some("Nub destroyed"));
    }

    #[test]
    fn new_log_resets_and_bracket_needs_word_start() {
        let mut s = Session { shard: Some("old".into()), ..Session::default() };
        for e in parse_all(b"<2026-12-05T10:00:00.000Z> Log started on Sat\r\n") {
            s.observe(&e);
        }
        assert_eq!(s.shard, None);
        assert_eq!(bracket_value("xshard[a] shard[b]", "shard"), Some("b"));
        assert_eq!(bracket_value("shard[", "shard"), None);
    }
}
