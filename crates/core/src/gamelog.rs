//! `Game.log` reader (SOURCES.md, "Game.log").
//!
//! Facts relied on:
//! - An entry is `<ISO-8601 UTC timestamp> [Severity] <Event Name> text`;
//!   some lines carry only a timestamp and text, or a `[Tag]` in place of the
//!   severity.
//! - An entry continues on following lines: a timestamped line whose text
//!   starts with whitespace, or a line with no timestamp at all.
//! - The file is mostly CRLF and is not valid UTF-8 everywhere, so it is read
//!   as bytes and decoded with replacement.
//! - The game starts a new `Game.log` each session (the old one moves to
//!   `logbackups/`), so a file shorter than what was read means start over.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Entry {
    /// The timestamp as written, without the angle brackets.
    pub timestamp: String,
    /// `Notice`, `Warn`, ... or a tag such as `DataCore`; `None` if absent.
    pub severity: Option<String>,
    /// The `<Event Name>`, without brackets; `None` if absent.
    pub event: Option<String>,
    /// Text after the event name (or after the severity/timestamp).
    pub text: String,
    /// Continuation lines, leading whitespace trimmed.
    pub more: Vec<String>,
}

fn split_timestamp(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix('<')?;
    let end = rest.find('>')?;
    let ts = &rest[..end];
    // 2026-12-04T19:00:43.338Z
    let looks = ts.len() >= 20 && ts.as_bytes()[4] == b'-' && ts.as_bytes()[10] == b'T' && ts.ends_with('Z');
    looks.then(|| (ts, &rest[end + 1..]))
}

/// Parse one line that starts an entry. `None` when the line is a
/// continuation of the previous entry.
pub fn parse_start(line: &str) -> Option<Entry> {
    let (ts, rest) = split_timestamp(line)?;
    if rest.starts_with(char::is_whitespace) && rest.trim_start().len() < rest.len() - 1 {
        return None; // "<ts>    continuation": more than the single separator space
    }
    let mut rest = rest.strip_prefix(' ').unwrap_or(rest);
    let mut e = Entry { timestamp: ts.to_owned(), ..Entry::default() };
    if let Some(r) = rest.strip_prefix('[')
        && let Some(end) = r.find(']')
    {
        e.severity = Some(r[..end].to_owned());
        rest = r[end + 1..].strip_prefix(' ').unwrap_or(&r[end + 1..]);
    }
    if let Some(r) = rest.strip_prefix('<')
        && let Some(end) = r.find('>')
    {
        e.event = Some(r[..end].to_owned());
        rest = r[end + 1..].strip_prefix(' ').unwrap_or(&r[end + 1..]);
    }
    e.text = rest.to_owned();
    Some(e)
}

fn continuation_text(line: &str) -> String {
    match split_timestamp(line) {
        Some((_, rest)) => rest.trim().to_owned(),
        None => line.trim().to_owned(),
    }
}

/// Groups lines into entries. Feed complete lines; an entry is returned once
/// the next entry starts (it may still have continuations until then).
#[derive(Debug, Default)]
pub struct Assembler {
    pending: Option<Entry>,
}

impl Assembler {
    pub fn push(&mut self, line: &str) -> Option<Entry> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match parse_start(line) {
            Some(e) => self.pending.replace(e),
            None => {
                if let Some(p) = self.pending.as_mut() {
                    let t = continuation_text(line);
                    if !t.is_empty() {
                        p.more.push(t);
                    }
                }
                None
            }
        }
    }
    /// The entry still being assembled, if any.
    pub fn flush(&mut self) -> Option<Entry> {
        self.pending.take()
    }
}

pub fn parse_all(bytes: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(bytes);
    let mut a = Assembler::default();
    let mut out: Vec<Entry> = text.split('\n').filter_map(|l| a.push(l)).collect();
    out.extend(a.flush());
    out
}

/// Follows a `Game.log` as it grows.
#[derive(Debug)]
pub struct Tailer {
    path: PathBuf,
    offset: u64,
    partial: Vec<u8>,
    asm: Assembler,
}

impl Tailer {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), offset: 0, partial: Vec::new(), asm: Assembler::default() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read what was appended since the last call and return the entries
    /// completed by it. A missing file returns nothing; a file shorter than the
    /// read position (a new session) is read again from the start.
    pub fn poll(&mut self) -> std::io::Result<Vec<Entry>> {
        let mut f = match File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let len = f.metadata()?.len();
        if len < self.offset {
            self.offset = 0;
            self.partial.clear();
            self.asm = Assembler::default();
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        self.offset += buf.len() as u64;
        self.partial.extend_from_slice(&buf);
        let mut out = Vec::new();
        let Some(last_nl) = self.partial.iter().rposition(|&b| b == b'\n') else {
            return Ok(out);
        };
        let complete: Vec<u8> = self.partial.drain(..=last_nl).collect();
        for line in String::from_utf8_lossy(&complete).split('\n') {
            if let Some(e) = self.asm.push(line) {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// The entry still being assembled (call when the log has gone quiet).
    pub fn flush(&mut self) -> Option<Entry> {
        self.asm.flush()
    }
}

/// What a session's log says about the local telemetry server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetrySetup {
    /// `GRPC_CLIENT_SERVER_ENABLED=true` among the startup environment.
    pub env_enabled: bool,
    /// Endpoints the game registered the telemetry service on.
    pub endpoints: Vec<String>,
}

pub const TELEMETRY_SERVICE: &str = "sc.game.telemetry.v1.GameTelemetryService";

impl TelemetrySetup {
    pub fn observe(&mut self, e: &Entry) {
        match e.event.as_deref() {
            Some("Startup Settings") => {
                for l in &e.more {
                    if let Some(v) = l.strip_prefix("[Env Var  ]").map(str::trim)
                        && let Some(val) = v.strip_prefix("GRPC_CLIENT_SERVER_ENABLED=")
                    {
                        self.env_enabled = val.trim().eq_ignore_ascii_case("true");
                    }
                }
            }
            Some("GRPC Server") => {
                for l in &e.more {
                    // [sc.game.telemetry.v1.GameTelemetryService]: 127.0.0.1:2942 [Insecure]
                    if let Some(rest) = l.strip_prefix(&format!("[{TELEMETRY_SERVICE}]:"))
                        && let Some(ep) = rest.split_whitespace().next()
                        && !self.endpoints.iter().any(|x| x == ep)
                    {
                        self.endpoints.push(ep.to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    pub fn from_entries<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Self {
        let mut s = Self::default();
        for e in entries {
            s.observe(e);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"<2026-12-04T19:00:43.334Z> Log started on Fri Dec  4 19:00:43 2026\r\n\
<2026-12-04T19:00:43.338Z> [Notice] <Startup Settings> 8 settings set: [Team_OnlineTech][System][Initialization]\r\n\
<2026-12-04T19:00:43.338Z>    [Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true\r\n\
<2026-12-04T19:00:43.338Z>    [Cmdline  ] --services-config-enabled=true\r\n\
<2026-12-04T19:00:47.723Z> [Notice] <GRPC Server> Services configured: 1 [Team_OnlineTech][gRPC]\r\n\
<2026-12-04T19:00:47.723Z>    [sc.game.telemetry.v1.GameTelemetryService]: 127.0.0.1:2942 [Insecure]\r\n\
<2026-12-04T19:06:37.755Z> Warning in EntitySpawnBatch  Data/x\n Size:[27] State:[x]\r\n\
<2026-12-04T19:06:38.000Z> [Notice] <Camera> Selected camera: \xeb6\xe4 Logitech\r\n";

    #[test]
    fn entries_continuations_and_bad_bytes() {
        let es = parse_all(SAMPLE);
        assert_eq!(es.len(), 5);
        assert_eq!(es[0].text, "Log started on Fri Dec  4 19:00:43 2026");
        assert_eq!(es[1].severity.as_deref(), Some("Notice"));
        assert_eq!(es[1].event.as_deref(), Some("Startup Settings"));
        assert_eq!(es[1].more, vec!["[Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true", "[Cmdline  ] --services-config-enabled=true"]);
        assert_eq!(es[3].more, vec!["Size:[27] State:[x]"]);
        assert!(es[4].text.contains("Logitech"));
        let t = TelemetrySetup::from_entries(&es);
        assert!(t.env_enabled);
        assert_eq!(t.endpoints, vec!["127.0.0.1:2942"]);
    }

    #[test]
    fn tailer_reads_growth_partial_lines_and_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Game.log");
        std::fs::write(&p, b"<2026-12-04T19:00:43.334Z> [Notice] <A> one\r\n<2026-12-04T19:00:43.335Z> [Notice] <B> tw").unwrap();
        let mut t = Tailer::new(&p);
        assert!(t.poll().unwrap().is_empty()); // A pending, B partial
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        std::io::Write::write_all(&mut f, b"o\r\n<2026-12-04T19:00:44.000Z> [Notice] <C> three\r\n").unwrap();
        let got = t.poll().unwrap();
        assert_eq!(got.iter().map(|e| e.event.clone().unwrap()).collect::<Vec<_>>(), vec!["A", "B"]);
        assert_eq!(got[1].text, "two");
        std::fs::write(&p, b"<2026-12-04T20:00:00.000Z> [Notice] <New> s\r\n").unwrap();
        let got = t.poll().unwrap();
        assert!(got.is_empty());
        assert_eq!(t.flush().unwrap().event.as_deref(), Some("New"));
    }
}
