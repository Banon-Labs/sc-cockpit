//! Loading the player's binds and resolving the dashboard buttons.

use sc_cockpit_core::buttons::{self, ButtonList, Resolved, Trigger};
use sc_cockpit_core::discovery::Channel;
use sc_cockpit_core::keybinds::{DefaultProfile, Rebind, parse_actionmaps};
use sc_cockpit_core::{cryxml, p4k};

pub const DEFAULT_PROFILE: &str = "Data\\Libs\\Config\\defaultProfile.xml";

/// The channel to use (see [`crate::install`]); a note about the pick goes to stderr.
pub fn channel() -> Result<Channel, String> {
    let u = crate::install::in_use()?;
    if let Some(n) = &u.note {
        eprintln!("channel: {n}");
    }
    Ok(u.channel)
}

/// The game's defaults, the player's rebinds and the raw `actionmaps.xml`
/// (`None` when the file does not exist yet).
pub fn load_parts(ch: &Channel) -> Result<(DefaultProfile, Vec<Rebind>, Option<String>), String> {
    let p4k_path = ch.data_p4k();
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", p4k_path.display());
    let m = p4k::find(&p4k_path, DEFAULT_PROFILE).map_err(|e| at(&e))?;
    let raw = p4k::read(&p4k_path, &m, 16 << 20).map_err(|e| at(&e))?;
    let root = cryxml::parse(&raw).map_err(|e| format!("{DEFAULT_PROFILE} in {}: {e}", p4k_path.display()))?;
    let defaults = DefaultProfile::from_element(&root);
    let (rebinds, text) = match std::fs::read_to_string(ch.actionmaps()) {
        Ok(t) => (parse_actionmaps(&t).map_err(|e| e.to_string())?, Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), None),
        Err(e) => return Err(format!("{}: {e}", ch.actionmaps().display())),
    };
    Ok((defaults, rebinds, text))
}

/// The buttons for the channel called `name` in the install in use.
pub fn load_named(name: &str) -> Result<Vec<Resolved>, String> {
    let inst = crate::install::install()?;
    let ch = inst.channels().into_iter().find(|c| c.name == name).ok_or_else(|| format!("channel {name} is gone from {}", inst.game_dir.display()))?;
    load(&ch)
}

pub fn load(ch: &Channel) -> Result<Vec<Resolved>, String> {
    let (defaults, rebinds, _) = load_parts(ch)?;
    Ok(buttons::resolve(&ButtonList::builtin(), &defaults, &rebinds))
}

/// One line per button for `--list-buttons` and tooltips.
pub fn describe(r: &Resolved) -> String {
    match &r.trigger {
        Trigger::Ready { combo, presses, hold, rebound, .. } => {
            let src = if *rebound { "your bind" } else { "game default" };
            let times = if *presses > 1 { format!(", {presses} presses") } else { String::new() };
            format!("{} ({src}{times}, hold {:.0} ms)", buttons::key_text(combo), hold * 1000.0)
        }
        Trigger::NoKey => "no keyboard key bound".into(),
        Trigger::Cleared => "you cleared its keyboard bind".into(),
        Trigger::NotAKey(c) => format!("bound to {}, which is not a keyboard key", buttons::key_text(c)),
        Trigger::UnknownAction => "not in this game version's actions".into(),
    }
}

pub fn list() -> gtk::glib::ExitCode {
    let ch = match channel() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return gtk::glib::ExitCode::FAILURE;
        }
    };
    match load(&ch) {
        Ok(rs) => {
            use std::io::Write;
            // Stop quietly when the reader goes away (e.g. piped into head).
            let mut out = std::io::stdout().lock();
            if writeln!(out, "buttons for {} ({}):", ch.name, ch.actionmaps().display()).is_err() {
                return gtk::glib::ExitCode::SUCCESS;
            }
            for r in &rs {
                let pages: Vec<&str> = sc_cockpit_core::context::contexts_of(&r.maps).into_iter().map(|c| c.key()).collect();
                let pages = if pages.is_empty() { "no page".to_owned() } else { pages.join(",") };
                if writeln!(out, "  {:22} {:36} {:16} {}", r.def.label, r.def.action, pages, describe(r)).is_err() {
                    return gtk::glib::ExitCode::SUCCESS;
                }
            }
            gtk::glib::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            gtk::glib::ExitCode::FAILURE
        }
    }
}
