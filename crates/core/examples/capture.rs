//! Record the telemetry stream for field mapping: one line per frame with the
//! seconds since start and only the fields that changed (path = value; 32-bit
//! fixed values also shown as f32). Optionally prints a timed script of
//! manoeuvres so changes can be matched to what the player did.
//!
//! usage: cargo run -p sc-cockpit-core --example capture -- OUT.log [--script flight]

use std::collections::BTreeMap;
use std::io::Write;
use std::time::{Duration, Instant};

use sc_cockpit_core::telemetry::{self, DEFAULT_ENDPOINT};
use sc_cockpit_core::wire::Leaf;

const FLIGHT: &[(u64, &str)] = &[
    (15, "sit still: engines on, not moving"),
    (15, "accelerate straight ahead and hold a steady speed"),
    (15, "yaw (turn) LEFT steadily, keep speed"),
    (15, "yaw (turn) RIGHT steadily, keep speed"),
    (15, "pitch UP: climb, keep speed"),
    (15, "pitch DOWN: descend, keep speed"),
    (15, "roll LEFT then RIGHT a few times"),
    (15, "slow down to a full stop"),
];

fn show(l: &Leaf) -> String {
    match l {
        Leaf::Varint(v) => format!("v{v}"),
        Leaf::Fixed32(v) => format!("f32:{} (0x{v:08x})", f32::from_bits(*v)),
        Leaf::Fixed64(v) => format!("f64:{} (0x{v:016x})", f64::from_bits(*v)),
        Leaf::Text(t) => format!("{t:?}"),
        Leaf::Bytes(b) => format!("bytes[{}]", b.len()),
        Leaf::Empty => "empty".into(),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let out_path = args.next().expect("usage: capture OUT.log [--script flight]");
    let script = matches!((args.next().as_deref(), args.next().as_deref()), (Some("--script"), Some("flight")));
    let mut out = std::fs::File::create(&out_path).expect("output file");
    let mut s = telemetry::open(DEFAULT_ENDPOINT, Duration::from_secs(5)).await.expect("telemetry stream (is the game running with telemetry on?)");
    let t0 = Instant::now();
    let mut last: BTreeMap<String, String> = BTreeMap::new();
    let total: u64 = if script { FLIGHT.iter().map(|(d, _)| d).sum::<u64>() + 10 } else { 120 };
    let mut phase = usize::MAX;
    if script {
        println!("get ready: the first step starts in 10 s");
    }
    while t0.elapsed().as_secs() < total {
        let t = t0.elapsed().as_secs_f64();
        if script {
            let mut acc = 10u64;
            let now = (0..FLIGHT.len()).find(|i| {
                acc += FLIGHT[*i].0;
                (t as u64) < acc
            });
            if let Some(i) = now
                && t >= 10.0
                && i != phase
            {
                phase = i;
                println!("STEP {}/{}: {} ({} s)", i + 1, FLIGHT.len(), FLIGHT[i].1, FLIGHT[i].0);
                writeln!(out, "{t:8.2} STEP {} {}", i + 1, FLIGHT[i].1).unwrap();
            }
        }
        let f = match tokio::time::timeout(Duration::from_secs(5), s.next_frame()).await {
            Ok(Ok(Some(f))) => f,
            Ok(Ok(None)) => break,
            Ok(Err(e)) => panic!("stream error: {e}"),
            Err(_) => continue,
        };
        let mut changed = Vec::new();
        let now: BTreeMap<String, String> = f.leaves.iter().map(|(k, v)| (k.clone(), show(v))).collect();
        for (k, v) in &now {
            if last.get(k) != Some(v) {
                changed.push(format!("{k}={v}"));
            }
        }
        for k in last.keys() {
            if !now.contains_key(k) {
                changed.push(format!("{k}=<gone>"));
            }
        }
        if !changed.is_empty() {
            writeln!(out, "{t:8.2} {}", changed.join("  ")).unwrap();
        }
        last = now;
    }
    println!("done: {out_path}");
}
