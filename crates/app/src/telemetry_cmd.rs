//! Telemetry status, on and off: the explicit user action that changes the
//! launch script (SPEC §4). Used by `--telemetry status|on|off` and by the
//! dashboard's TELEMETRY buttons; both go through [`act`].

use std::path::Path;

use sc_cockpit_core::discovery::{self, Install};
use sc_cockpit_core::launch::{self, Outcome, State};

use crate::args::TelemetryCmd;
use crate::said::Said;

fn describe(s: State) -> &'static str {
    match s {
        State::EnabledByUs => "on (the dashboard's marked block is in the launch script)",
        State::EnabledElsewhere => "on (set by a line the dashboard did not add; it will not touch it)",
        State::Disabled => "off",
    }
}

pub fn run(cmd: TelemetryCmd) -> gtk::glib::ExitCode {
    act(cmd).print()
}

/// Do `cmd` on the install in use.
pub fn act(cmd: TelemetryCmd) -> Said {
    let inst = match crate::install::install() {
        Ok(i) => i,
        Err(e) => return Said::failed(e),
    };
    let running = !discovery::running_games(Path::new("/proc")).is_empty();
    act_on(cmd, &inst, running)
}

/// Do `cmd` on `inst`'s launch script; `game_running` picks the restart notice.
pub fn act_on(cmd: TelemetryCmd, inst: &Install, game_running: bool) -> Said {
    let mut said = Said::default();
    let Some(script) = inst.launch_script() else {
        return said.fail("no LUG Helper launch script (sc-launch.sh) in the Wine prefix; set GRPC_CLIENT_SERVER_ENABLED=true in the game's launch environment by hand");
    };
    let text = match std::fs::read_to_string(&script) {
        Ok(t) => t,
        Err(e) => return said.fail(format!("{}: {e}", script.display())),
    };
    let result = match cmd {
        TelemetryCmd::Status => {
            said.say(format!("telemetry in {}: {}", script.display(), describe(launch::state(&text))));
            return said;
        }
        TelemetryCmd::On => launch::enable(&script),
        TelemetryCmd::Off => launch::disable(&script),
    };
    match result {
        Ok(Outcome::Changed { backup }) => {
            if let Some(b) = backup {
                said.say(format!("original saved as {}", b.display()));
            }
            let now = launch::state(&std::fs::read_to_string(&script).unwrap_or_default());
            said.say(format!("telemetry in {}: {}", script.display(), describe(now)));
            said.say(if game_running {
                "the game is running: the change takes effect when it is restarted from the launcher"
            } else {
                "takes effect the next time the game is started from the launcher"
            });
            said
        }
        Ok(Outcome::AlreadyDone(s)) => {
            said.say(format!("nothing to change: telemetry in {} is {}", script.display(), describe(s)));
            said
        }
        Err(e) => said.fail(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const LUG: &str = "#!/usr/bin/env bash\nexport WINEPREFIX=\"$HOME/Games/star-citizen\"\n\n#####\n# END ENVIRONMENT VARIABLES\n#####\nwine launcher\n";

    #[test]
    fn on_status_off_with_backup_and_restart_notice() {
        let t = tempfile::tempdir().unwrap();
        let prefix = t.path().join("prefix");
        fs::create_dir_all(&prefix).unwrap();
        let script = prefix.join("sc-launch.sh");
        fs::write(&script, LUG).unwrap();
        let inst = Install::manual(prefix.join("game"), Some(prefix.clone()));

        let on = act_on(TelemetryCmd::On, &inst, true);
        assert_eq!(on.error, None);
        assert!(on.lines[0].starts_with("original saved as ") && on.lines[0].ends_with("sc-launch.sh.sc-cockpit-backup"), "{on:?}");
        assert!(on.lines[1].ends_with("on (the dashboard's marked block is in the launch script)"));
        assert_eq!(on.lines[2], "the game is running: the change takes effect when it is restarted from the launcher");
        assert_eq!(fs::read_to_string(launch::backup_path(&script)).unwrap(), LUG);

        let st = act_on(TelemetryCmd::Status, &inst, false);
        assert!(st.lines[0].contains(": on ("), "{st:?}");
        assert!(act_on(TelemetryCmd::On, &inst, false).lines[0].starts_with("nothing to change"));

        let off = act_on(TelemetryCmd::Off, &inst, false);
        assert_eq!(off.lines.last().unwrap(), "takes effect the next time the game is started from the launcher");
        assert_eq!(fs::read_to_string(&script).unwrap(), LUG);

        let none = act_on(TelemetryCmd::On, &Install::manual(t.path().into(), None), false);
        assert!(none.error.unwrap().contains("no LUG Helper launch script"));
    }
}
