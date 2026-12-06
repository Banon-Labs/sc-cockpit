//! Print what enabling telemetry would change in a launch script, without writing.
//! Usage: cargo run -p sc-cockpit-core --example launch_dry_run -- <script>
fn main() {
    let p = std::env::args().nth(1).expect("script path");
    let text = std::fs::read_to_string(&p).expect("read");
    println!("state: {:?}", sc_cockpit_core::launch::state(&text));
    match sc_cockpit_core::launch::with_block(&text) {
        Err(e) => println!("cannot edit: {e}"),
        Ok(None) => println!("nothing to change"),
        Ok(Some(new)) => {
            let (a, b): (Vec<&str>, Vec<&str>) = (text.lines().collect(), new.lines().collect());
            let first = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len());
            for (i, l) in b.iter().enumerate().skip(first.saturating_sub(3)).take(9) {
                let mark = if i >= first && i < first + 3 { "+" } else { " " };
                println!("{mark} {l}");
            }
        }
    }
}
