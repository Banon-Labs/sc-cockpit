//! `--fill-binds plan|apply|undo`: give dashboard actions without a keyboard
//! key a spare one in `actionmaps.xml`, or take those keys out again (SPEC §4).
//! Changes are refused while the game runs: it rewrites the file from memory.

use std::path::Path;

use gtk::glib;
use sc_cockpit_core::buttons::ButtonList;
use sc_cockpit_core::discovery::{self, Channel};
use sc_cockpit_core::fill::{self, Fill, Record};
use sc_cockpit_core::launch::backup_path;

use crate::args::FillCmd;

fn show(f: &Fill) -> String {
    format!("{} -> {} (in {})", f.action, f.key, f.actionmap)
}

fn game_running() -> bool {
    !discovery::running_games(Path::new("/proc")).is_empty()
}

fn fail(msg: impl std::fmt::Display) -> glib::ExitCode {
    eprintln!("{msg}");
    glib::ExitCode::FAILURE
}

pub fn run(cmd: FillCmd) -> glib::ExitCode {
    let ch = match crate::binds::channel() {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let Some(record_path) = discovery::config_home().map(|c| Record::path(&c)) else {
        return fail("no config folder (HOME and XDG_CONFIG_HOME are unset)");
    };
    match cmd {
        FillCmd::Plan | FillCmd::Apply => fill_binds(&ch, &record_path, cmd == FillCmd::Apply),
        FillCmd::Undo => undo(&ch, &record_path),
    }
}

fn fill_binds(ch: &Channel, record_path: &Path, apply: bool) -> glib::ExitCode {
    let (defaults, rebinds, text) = match crate::binds::load_parts(ch) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    let file = ch.actionmaps();
    let plan = fill::plan(&ButtonList::builtin(), &defaults, &rebinds);
    for a in &plan.no_spare {
        println!("no spare key left for {a}");
    }
    if plan.fills.is_empty() {
        println!("nothing to fill: every dashboard action that can have a keyboard key has one ({})", file.display());
        return glib::ExitCode::SUCCESS;
    }
    println!("{} {} in {}:", if apply { "adding" } else { "would add" }, plan.fills.len(), file.display());
    for f in &plan.fills {
        println!("  {}", show(f));
    }
    if !apply {
        println!("run with --fill-binds apply to write this (with the game closed)");
        return glib::ExitCode::SUCCESS;
    }
    if game_running() {
        return fail("the game is running and would overwrite the change; close it and run this again");
    }
    let Some(text) = text else {
        return fail(format!("{} does not exist yet; open the game's keybinding options once so it writes the file, then try again", file.display()));
    };
    let new = match fill::insert(&text, &plan.fills) {
        Ok(n) => n,
        Err(e) => return fail(e),
    };
    let mut records = match Record::load(record_path) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let bk = backup_path(&file);
    if !bk.exists() {
        if let Err(e) = std::fs::copy(&file, &bk) {
            return fail(format!("{}: {e}", bk.display()));
        }
        println!("original saved as {}", bk.display());
    }
    // Record first: if the write then fails, undo finds nothing to remove and is harmless.
    match records.iter_mut().find(|r| r.file == file) {
        Some(r) => r.fills.extend(plan.fills.iter().cloned()),
        None => records.push(Record { file: file.clone(), fills: plan.fills.clone() }),
    }
    if let Err(e) = Record::save(record_path, &records) {
        return fail(e);
    }
    if let Err(e) = sc_cockpit_core::fsutil::write_atomic(&file, &new) {
        return fail(format!("{}: {e}", file.display()));
    }
    println!("done; start the game and check the keys in its keybinding options (not yet verified that the game keeps binds added while it was closed)");
    println!("undo with --fill-binds undo");
    glib::ExitCode::SUCCESS
}

fn undo(ch: &Channel, record_path: &Path) -> glib::ExitCode {
    let file = ch.actionmaps();
    let mut records = match Record::load(record_path) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let Some(i) = records.iter().position(|r| r.file == file) else {
        println!("nothing to undo: the dashboard has not added keys to {}", file.display());
        return glib::ExitCode::SUCCESS;
    };
    if game_running() {
        return fail("the game is running and would overwrite the change; close it and run this again");
    }
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) => return fail(format!("{}: {e}", file.display())),
    };
    let new = match fill::remove(&text, &records[i].fills) {
        Ok(n) => n,
        Err(e) => return fail(e),
    };
    if new != text
        && let Err(e) = sc_cockpit_core::fsutil::write_atomic(&file, &new)
    {
        return fail(format!("{}: {e}", file.display()));
    }
    for f in &records[i].fills {
        println!("removed {} (if it was still bound to that key)", show(f));
    }
    records.remove(i);
    if let Err(e) = Record::save(record_path, &records) {
        return fail(e);
    }
    glib::ExitCode::SUCCESS
}
