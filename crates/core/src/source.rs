//! Live/demo switching (SPEC §5).
//!
//! Until telemetry arrives the feed runs on synthetic demo frames and says so;
//! it switches to live as soon as a frame arrives and back to demo, with the
//! reason, when the stream ends or cannot be reached. Reconnects are retried on
//! a fixed interval.

use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::telemetry::{self, Frame};
use crate::wire::Writer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Synthetic data; `reason` says why live data is not available.
    Demo { reason: String },
    Live,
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
}

impl Default for Options {
    fn default() -> Self {
        Self {
            endpoint: telemetry::DEFAULT_ENDPOINT.to_owned(),
            connect_timeout: Duration::from_secs(1),
            retry_every: Duration::from_secs(3),
            demo_period: Duration::from_millis(100),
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

fn demo_update(t: f64, reason: &str) -> Update {
    let frame = Frame::decode(demo_frame(t)).expect("demo frames are valid");
    Update { mode: Mode::Demo { reason: reason.to_owned() }, frame }
}

/// Run the feed until the receiver is dropped.
pub async fn run(opts: Options, tx: mpsc::Sender<Update>) {
    let start = tokio::time::Instant::now();
    let mut reason: String;
    loop {
        match telemetry::open(&opts.endpoint, opts.connect_timeout).await {
            Ok(mut stream) => loop {
                match stream.next_frame().await {
                    Ok(Some(frame)) => {
                        if tx.send(Update { mode: Mode::Live, frame }).await.is_err() {
                            return;
                        }
                    }
                    Ok(None) => {
                        reason = "the game ended the telemetry stream".into();
                        break;
                    }
                    Err(e) => {
                        reason = e.to_string();
                        break;
                    }
                }
            },
            Err(e) => reason = e.to_string(),
        }
        // Demo frames until the next connection attempt.
        let until = tokio::time::Instant::now() + opts.retry_every;
        while tokio::time::Instant::now() < until {
            let t = start.elapsed().as_secs_f64();
            if tx.send(demo_update(t, &reason)).await.is_err() {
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
        };
        let (tx, mut rx) = mpsc::channel(4);
        let task = tokio::spawn(run(opts, tx));
        let u = rx.recv().await.unwrap();
        assert!(matches!(u.mode, Mode::Demo { .. }), "{:?}", u.mode);
        drop(rx);
        task.await.unwrap();
    }
}
