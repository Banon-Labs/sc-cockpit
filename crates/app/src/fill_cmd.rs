//! Fill missing binds: give dashboard actions without a keyboard key a spare
//! one in `actionmaps.xml`, or take those keys out again (SPEC §4). Used by
//! `--fill-binds plan|apply|undo` and by the dashboard's KEYBINDS buttons; both
//! go through [`act`]. Changes are refused while the game runs: it rewrites
//! the file from memory.

use std::path::Path;

use sc_cockpit_core::buttons::ButtonList;
use sc_cockpit_core::discovery;
use sc_cockpit_core::fill::{self, Fill, Record};
use sc_cockpit_core::keybinds::{DefaultProfile, Rebind};
use sc_cockpit_core::launch::backup_path;

use crate::args::FillCmd;
use crate::said::Said;

const RUNNING: &str = "the game is running and would overwrite the change; close it and try again";

fn show(f: &Fill) -> String {
    format!("{} -> {} (in {})", f.action, f.key, f.actionmap)
}

fn game_running() -> bool {
    !discovery::running_games(Path::new("/proc")).is_empty()
}

pub fn run(cmd: FillCmd) -> gtk::glib::ExitCode {
    act(cmd).print()
}

/// Do `cmd` on the channel in use.
pub fn act(cmd: FillCmd) -> Said {
    let ch = match crate::binds::channel() {
        Ok(c) => c,
        Err(e) => return Said::failed(e),
    };
    let Some(record_path) = discovery::config_home().map(|c| Record::path(&c)) else {
        return Said::failed("no config folder (HOME and XDG_CONFIG_HOME are unset)");
    };
    match cmd {
        FillCmd::Plan | FillCmd::Apply => match crate::binds::load_parts(&ch) {
            Ok(parts) => fill_with(parts, &ch.actionmaps(), &record_path, cmd == FillCmd::Apply, game_running()),
            Err(e) => Said::failed(e),
        },
        FillCmd::Undo => undo(&ch.actionmaps(), &record_path, game_running()),
    }
}

/// Plan (and with `apply`, write) the fills for `file`, given the game's
/// defaults, the player's rebinds and the file's text.
pub fn fill_with(parts: (DefaultProfile, Vec<Rebind>, Option<String>), file: &Path, record_path: &Path, apply: bool, game_running: bool) -> Said {
    let (defaults, rebinds, text) = parts;
    let mut said = Said::default();
    let plan = fill::plan(&ButtonList::builtin(), &defaults, &rebinds);
    for a in &plan.no_spare {
        said.say(format!("no spare key left for {a}"));
    }
    if plan.fills.is_empty() {
        said.say(format!("nothing to fill: every dashboard action that can have a keyboard key has one ({})", file.display()));
        return said;
    }
    said.say(format!("{} {} in {}:", if apply { "adding" } else { "would add" }, plan.fills.len(), file.display()));
    for f in &plan.fills {
        said.say(format!("  {}", show(f)));
    }
    if !apply {
        said.say("to write this, apply it with the game closed (--fill-binds apply, or APPLY in the dashboard)");
        return said;
    }
    if game_running {
        return said.fail(RUNNING);
    }
    let Some(text) = text else {
        return said.fail(format!("{} does not exist yet; open the game's keybinding options once so it writes the file, then try again", file.display()));
    };
    let new = match fill::insert(&text, &plan.fills) {
        Ok(n) => n,
        Err(e) => return said.fail(e),
    };
    let mut records = match Record::load(record_path) {
        Ok(r) => r,
        Err(e) => return said.fail(e),
    };
    let bk = backup_path(file);
    if !bk.exists() {
        if let Err(e) = std::fs::copy(file, &bk) {
            return said.fail(format!("{}: {e}", bk.display()));
        }
        said.say(format!("original saved as {}", bk.display()));
    }
    // Record first: if the write then fails, undo finds nothing to remove and is harmless.
    match records.iter_mut().find(|r| r.file == file) {
        Some(r) => r.fills.extend(plan.fills.iter().cloned()),
        None => records.push(Record { file: file.to_path_buf(), fills: plan.fills.clone() }),
    }
    if let Err(e) = Record::save(record_path, &records) {
        return said.fail(e);
    }
    if let Err(e) = sc_cockpit_core::fsutil::write_atomic(file, &new) {
        return said.fail(format!("{}: {e}", file.display()));
    }
    said.say("done; start the game and check the keys in its keybinding options (not yet verified that the game keeps binds added while it was closed)");
    said.say("restart the dashboard (or switch CHANNEL) to see the new keys on its buttons; undo with --fill-binds undo or UNDO in the dashboard");
    said
}

/// Take out the keys the dashboard added to `file`.
pub fn undo(file: &Path, record_path: &Path, game_running: bool) -> Said {
    let mut said = Said::default();
    let mut records = match Record::load(record_path) {
        Ok(r) => r,
        Err(e) => return said.fail(e),
    };
    let Some(i) = records.iter().position(|r| r.file == file) else {
        said.say(format!("nothing to undo: the dashboard has not added keys to {}", file.display()));
        return said;
    };
    if game_running {
        return said.fail(RUNNING);
    }
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) => return said.fail(format!("{}: {e}", file.display())),
    };
    let new = match fill::remove(&text, &records[i].fills) {
        Ok(n) => n,
        Err(e) => return said.fail(e),
    };
    if new != text
        && let Err(e) = sc_cockpit_core::fsutil::write_atomic(file, &new)
    {
        return said.fail(format!("{}: {e}", file.display()));
    }
    for f in &records[i].fills {
        said.say(format!("removed {} (if it was still bound to that key)", show(f)));
    }
    records.remove(i);
    if let Err(e) = Record::save(record_path, &records) {
        return said.fail(e);
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_cockpit_core::cryxml::Element;
    use sc_cockpit_core::keybinds::parse_actionmaps;
    use std::fs;

    const FILE: &str = "<ActionMaps>\r\n <ActionProfiles version=\"1\" profileName=\"default\">\r\n  <modifiers />\r\n </ActionProfiles>\r\n</ActionMaps>\r\n";

    fn el(tag: &str, attrs: &[(&str, &str)]) -> Element {
        Element { tag: tag.into(), attrs: attrs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), ..Element::default() }
    }

    /// The door actions with no default key, as on 4.10 (SOURCES.md, Keybinds).
    fn profile() -> DefaultProfile {
        let mut general = el("actionmap", &[("name", "spaceship_general")]);
        general.children = vec![el("action", &[("name", "v_toggle_all_doors"), ("keyboard", " ")]), el("action", &[("name", "v_toggle_all_doorlocks"), ("keyboard", " ")])];
        let mut root = el("profile", &[]);
        root.children = vec![general];
        DefaultProfile::from_element(&root)
    }

    #[test]
    fn plan_apply_refuse_and_undo() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("actionmaps.xml");
        let record = t.path().join("cfg/filled-binds.toml");
        fs::write(&file, FILE).unwrap();
        let parts = || (profile(), parse_actionmaps(FILE).unwrap(), Some(FILE.to_owned()));

        let plan = fill_with(parts(), &file, &record, false, false);
        assert_eq!(plan.error, None);
        assert!(plan.lines.iter().any(|l| l.contains("v_toggle_all_doors -> ")), "{plan:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), FILE, "a plan writes nothing");

        let refused = fill_with(parts(), &file, &record, true, true);
        assert_eq!(refused.error.as_deref(), Some(RUNNING));
        assert_eq!(fs::read_to_string(&file).unwrap(), FILE);
        assert!(!record.exists() && !backup_path(&file).exists());

        let applied = fill_with(parts(), &file, &record, true, false);
        assert_eq!(applied.error, None, "{applied:?}");
        assert_eq!(fs::read_to_string(backup_path(&file)).unwrap(), FILE);
        let written = fs::read_to_string(&file).unwrap();
        assert!(written.contains("v_toggle_all_doors") && written.contains("v_toggle_all_doorlocks"), "{written}");

        assert_eq!(undo(&file, &record, true).error.as_deref(), Some(RUNNING));
        let undone = undo(&file, &record, false);
        assert_eq!(undone.error, None);
        assert_eq!(undone.lines.len(), 2);
        assert_eq!(fs::read_to_string(&file).unwrap(), FILE);
        assert!(undo(&file, &record, false).lines[0].starts_with("nothing to undo"));
    }
}
