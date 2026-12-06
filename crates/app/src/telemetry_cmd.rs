//! `--telemetry status|on|off`: the explicit user action that changes the
//! launch script (SPEC §4).

use std::path::PathBuf;

use gtk::glib;
use sc_cockpit_core::discovery;
use sc_cockpit_core::launch::{self, Outcome, State};

use crate::args::TelemetryCmd;

fn describe(s: State) -> &'static str {
    match s {
        State::EnabledByUs => "on (the dashboard's marked block is in the launch script)",
        State::EnabledElsewhere => "on (set by a line the dashboard did not add; it will not touch it)",
        State::Disabled => "off",
    }
}

pub fn run(cmd: TelemetryCmd) -> glib::ExitCode {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(inst) = discovery::find_install(discovery::config_home().as_deref(), home.as_deref()) else {
        eprintln!("Star Citizen install not found (looked in the LUG Helper settings and ~/Games/star-citizen)");
        return glib::ExitCode::FAILURE;
    };
    let Some(script) = inst.launch_script() else {
        eprintln!("no LUG Helper launch script (sc-launch.sh) in the Wine prefix; set GRPC_CLIENT_SERVER_ENABLED=true in the game's launch environment by hand");
        return glib::ExitCode::FAILURE;
    };
    let text = match std::fs::read_to_string(&script) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{}: {e}", script.display());
            return glib::ExitCode::FAILURE;
        }
    };
    let result = match cmd {
        TelemetryCmd::Status => {
            println!("telemetry in {}: {}", script.display(), describe(launch::state(&text)));
            return glib::ExitCode::SUCCESS;
        }
        TelemetryCmd::On => launch::enable(&script),
        TelemetryCmd::Off => launch::disable(&script),
    };
    match result {
        Ok(Outcome::Changed { backup }) => {
            if let Some(b) = backup {
                println!("original saved as {}", b.display());
            }
            let now = launch::state(&std::fs::read_to_string(&script).unwrap_or_default());
            println!("telemetry in {}: {}", script.display(), describe(now));
            if !discovery::running_games(std::path::Path::new("/proc")).is_empty() {
                println!("the game is running: the change takes effect when it is restarted from the launcher");
            } else {
                println!("takes effect the next time the game is started from the launcher");
            }
            glib::ExitCode::SUCCESS
        }
        Ok(Outcome::AlreadyDone(s)) => {
            println!("nothing to change: telemetry in {} is {}", script.display(), describe(s));
            glib::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            glib::ExitCode::FAILURE
        }
    }
}
