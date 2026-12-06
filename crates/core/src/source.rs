//! Live/demo switching (SPEC §5).
//!
//! Until telemetry arrives the feed runs on synthetic demo frames and says so;
//! it switches to live as soon as a frame arrives and back to demo, with the
//! reason, when the stream ends or cannot be reached. Reconnects are retried on
//! a fixed interval. A server that accepts the connection but sends nothing
//! (no answer, or no frame within `first_frame_timeout`) counts as "no
//! frames", so the dashboard can tell a build that sends no telemetry from a
//! server that is not there (SPEC §5). The game sends about 13-16 frames a
//! second (SOURCES.md), so a few seconds without one is not a slow frame.

use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::telemetry::{self, Frame};
use crate::wire::Writer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Synthetic data; `reason` says why live data is not available.
    Demo { reason: String, cause: Cause },
    Live,
}

/// Why there is no live data, in a form the status can reason about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The connection or the stream call failed (e.g. connection refused).
    NotReached,
    /// The server took the connection but sent no frame.
    NoFrames,
    /// The stream ended or failed after frames had arrived.
    Ended,
}

#[derive(Debug, Clone)]
pub struct Update {
    pub mode: Mode,
    pub frame: Frame,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub endpoint: String,
    pub connect_timeout: Duration,
    pub retry_every: Duration,
    pub demo_period: Duration,
    /// How long an open connection may stay silent before its first frame.
    pub first_frame_timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            endpoint: telemetry::DEFAULT_ENDPOINT.to_owned(),
            connect_timeout: Duration::from_secs(1),
            retry_every: Duration::from_secs(3),
            demo_period: Duration::from_millis(100),
            first_frame_timeout: Duration::from_secs(5),
        }
    }
}

/// A synthetic frame for demo mode at time `t` seconds. Uses only the paths the
/// built-in field map knows, with plainly fake values.
pub fn demo_frame(t: f64) -> Bytes {
    let lights = (t as u64 / 5) % 2 == 1;
    // 40 s seated in a ship, then 20 s on foot, so page switching shows.
    let on_foot = t.rem_euclid(60.0) >= 40.0;
    let mut w = Writer::new();
    if !on_foot {
        w.message(3, |v| {
            v.message(2, |s| {
                s.text(1, "DEMO_Ship");
                s.text(2, "DEMO_Ship");
                if lights {
                    s.varint(5, 1);
                }
                s.message(7, |a| {
                    a.varint(2, 4);
                    a.varint(4, 1);
                    a.varint(6, 2);
                });
                s.message(8, |f| {
                    f.message(2, |st| {
                        st.message(1, |c| {
                            c.varint(1, 1);
                            c.varint(2, 1);
                        });
                    });
                });
                s.message(9, |p| {
                    p.varint(3, 1);
                    p.varint(8, 1);
                    p.varint(9, 1);
                });
            });
        });
    }
    w.message(6, |a| {
        a.message(1, |v| {
            v.message(1, |h| {
                h.f32(1, 100.0);
                h.f32(2, 100.0);
            });
        });
        a.message(2, |s| {
            if on_foot {
                s.varint(1, 1);
            } else {
                s.varint(1, 3);
                s.text(3, "DEMO_Seat");
            }
        });
    });
    Bytes::from(w.buf)
}

fn demo_update(t: f64, reason: &str, cause: Cause) -> Update {
    let frame = Frame::decode(demo_frame(t)).expect("demo frames are valid");
    Update { mode: Mode::Demo { reason: reason.to_owned(), cause }, frame }
}

/// Run the feed until the receiver is dropped.
pub async fn run(opts: Options, tx: mpsc::Sender<Update>) {
    let start = tokio::time::Instant::now();
    let mut reason: String;
    let mut cause: Cause;
    loop {
        // An answer that never comes (a listener that does not speak gRPC) must not stall the feed.
        let opened = tokio::time::timeout(opts.connect_timeout + opts.first_frame_timeout, telemetry::open(&opts.endpoint, opts.connect_timeout)).await;
        match opened {
            Ok(Ok(mut stream)) => {
                let mut frames = 0u64;
                loop {
                    let next = if frames == 0 { tokio::time::timeout(opts.first_frame_timeout, stream.next_frame()).await } else { Ok(stream.next_frame().await) };
                    match next {
                        Ok(Ok(Some(frame))) => {
                            frames += 1;
                            if tx.send(Update { mode: Mode::Live, frame }).await.is_err() {
                                return;
                            }
                        }
                        Ok(Ok(None)) => {
                            reason = "the game ended the telemetry stream".into();
                            cause = if frames == 0 { Cause::NoFrames } else { Cause::Ended };
                            break;
                        }
                        Ok(Err(e)) => {
                            reason = e.to_string();
                            cause = if frames == 0 { Cause::NoFrames } else { Cause::Ended };
                            break;
                        }
                        Err(_) => {
                            reason = format!("the telemetry server sent no frame within {} s", opts.first_frame_timeout.as_secs());
                            cause = Cause::NoFrames;
                            break;
                        }
                    }
                }
            }
            Ok(Err(e)) => {
                reason = e.to_string();
                cause = Cause::NotReached;
            }
            Err(_) => {
                reason = "the telemetry server took the connection but did not answer".into();
                cause = Cause::NoFrames;
            }
        }
        // Demo frames until the next connection attempt.
        let until = tokio::time::Instant::now() + opts.retry_every;
        while tokio::time::Instant::now() < until {
            let t = start.elapsed().as_secs_f64();
            if tx.send(demo_update(t, &reason, cause)).await.is_err() {
                return;
            }
            tokio::time::sleep(opts.demo_period).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{FieldMap, Value};

    #[test]
    fn demo_frames_read_through_the_builtin_map() {
        let map = FieldMap::builtin();
        let f = Frame::decode(demo_frame(6.0)).unwrap();
        assert_eq!(map.get(&f.leaves, "vehicle_name"), Some(Value::Text("DEMO_Ship".into())));
        assert_eq!(map.get(&f.leaves, "lights_on"), Some(Value::Bool(true)));
        assert_eq!(map.get(&f.leaves, "seated_state"), Some(Value::Count(3)));
        let f0 = Frame::decode(demo_frame(0.0)).unwrap();
        assert_eq!(map.get(&f0.leaves, "lights_on"), Some(Value::Bool(false)));
    }

    #[tokio::test]
    async fn falls_back_to_demo_when_nothing_listens() {
        // Port 9 (discard) on loopback: nothing listens there on a normal system.
        let opts = Options {
            endpoint: "http://127.0.0.1:9".into(),
            connect_timeout: Duration::from_millis(200),
            retry_every: Duration::from_millis(300),
            demo_period: Duration::from_millis(50),
            first_frame_timeout: Duration::from_millis(300),
        };
        let (tx, mut rx) = mpsc::channel(4);
        let task = tokio::spawn(run(opts, tx));
        let u = rx.recv().await.unwrap();
        assert!(matches!(u.mode, Mode::Demo { cause: Cause::NotReached, .. }), "{:?}", u.mode);
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_silent_server_counts_as_no_frames_not_a_hang() {
        // Accepts connections and never answers.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let held = tokio::spawn(async move {
            let mut socks = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                socks.push(s);
            }
        });
        let opts = Options {
            endpoint: format!("http://127.0.0.1:{port}"),
            connect_timeout: Duration::from_millis(200),
            retry_every: Duration::from_millis(300),
            demo_period: Duration::from_millis(50),
            first_frame_timeout: Duration::from_millis(300),
        };
        let (tx, mut rx) = mpsc::channel(4);
        let task = tokio::spawn(run(opts, tx));
        let u = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("the feed must not stall").unwrap();
        assert!(matches!(u.mode, Mode::Demo { cause: Cause::NoFrames, .. }), "{:?}", u.mode);
        drop(rx);
        task.await.unwrap();
        held.abort();
    }
}
