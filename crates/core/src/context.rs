//! Where the player is, which page the dashboard shows for it, and which
//! game actions belong to that page (SPEC §6).
//!
//! Facts relied on (SOURCES.md, "Message layout" and "Keybinds"):
//! - `seated_state` is 1 on foot and 3 seated; `vehicle_name` is present in
//!   a vehicle.
//! - Each default action sits in one or more named actionmaps.
//!
//! Inferred, not tested in game: which actionmaps the game listens to in
//! which context. The table below goes by the map names. A ship and a ground
//! vehicle cannot be told apart yet, so both are `Vehicle`.

use std::collections::BTreeSet;

use crate::fields::{FieldMap, Value};
use crate::wire::Leaf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Context {
    OnFoot,
    Vehicle,
}

impl Context {
    pub const ALL: [Context; 2] = [Context::OnFoot, Context::Vehicle];

    /// Key used in the saved layout.
    pub fn key(self) -> &'static str {
        match self {
            Context::OnFoot => "on-foot",
            Context::Vehicle => "vehicle",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Context::OnFoot => "ON FOOT",
            Context::Vehicle => "IN VEHICLE",
        }
    }
}

/// The context a frame shows, if it says.
pub fn from_frame(map: &FieldMap, leaves: &std::collections::BTreeMap<String, Leaf>) -> Option<Context> {
    let seated = match map.get(leaves, "seated_state") {
        Some(Value::Count(c)) => Some(c),
        _ => None,
    };
    let vehicle = matches!(map.get(leaves, "vehicle_name"), Some(Value::Text(t)) if !t.is_empty());
    match seated {
        Some(1) => Some(Context::OnFoot),
        Some(3) if vehicle => Some(Context::Vehicle),
        _ => None,
    }
}

/// Contexts an actionmap is live in, by its name (inferred). Unknown maps
/// give none, so their actions are not offered as buttons.
pub fn actionmap_contexts(name: &str) -> &'static [Context] {
    const FOOT: &[Context] = &[Context::OnFoot];
    const VEHICLE: &[Context] = &[Context::Vehicle];
    const BOTH: &[Context] = &[Context::OnFoot, Context::Vehicle];
    match name {
        "player" | "player_choice" | "player_emotes" | "prone" | "incapacitated" | "zero_gravity_eva" | "zero_gravity_traversal" => FOOT,
        "seat_general" | "lights_controller" | "IFCS_controls" | "vehicle_driver" | "vehicle_general" | "vehicle_mfd" | "turret_movement" | "turret_advanced" => VEHICLE,
        "default" | "player_input_optical_tracking" | "mapui" => BOTH,
        n if n.starts_with("spaceship_") => VEHICLE,
        _ => &[],
    }
}

pub fn contexts_of(actionmaps: &[String]) -> BTreeSet<Context> {
    actionmaps.iter().flat_map(|m| actionmap_contexts(m).iter().copied()).collect()
}

/// Which page to show: follows the context once it has held for `settle`
/// seconds; a peek shows another page until the context next changes.
#[derive(Debug, Clone)]
pub struct Switcher {
    settle: f64,
    auto: Context,
    candidate: Option<(Context, f64)>,
    peek: Option<Context>,
}

impl Switcher {
    pub fn new(start: Context, settle: f64) -> Self {
        Switcher { settle, auto: start, candidate: None, peek: None }
    }

    /// The page shown.
    pub fn shown(&self) -> Context {
        self.peek.unwrap_or(self.auto)
    }

    /// The page for where the player is.
    pub fn auto(&self) -> Context {
        self.auto
    }

    pub fn peeking(&self) -> bool {
        self.peek.is_some()
    }

    /// Show `page` until the context changes; peeking at the current page ends the peek.
    pub fn peek(&mut self, page: Context) {
        self.peek = (page != self.auto).then_some(page);
    }

    /// Feed one reading at time `t`. Returns true when the shown page changed.
    pub fn update(&mut self, ctx: Option<Context>, t: f64) -> bool {
        let before = self.shown();
        match ctx {
            None => self.candidate = None,
            Some(c) if c == self.auto => self.candidate = None,
            Some(c) => {
                let since = match self.candidate {
                    Some((cc, s)) if cc == c => s,
                    _ => t,
                };
                self.candidate = Some((c, since));
                if t - since >= self.settle {
                    self.auto = c;
                    self.candidate = None;
                    self.peek = None;
                }
            }
        }
        self.shown() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::demo_frame;
    use crate::telemetry::Frame;

    #[test]
    fn frames_give_contexts() {
        let m = FieldMap::builtin();
        let seated = Frame::decode(demo_frame(0.0)).unwrap();
        assert_eq!(from_frame(&m, &seated.leaves), Some(Context::Vehicle));
        let foot = Frame::decode(demo_frame(45.0)).unwrap();
        assert_eq!(from_frame(&m, &foot.leaves), Some(Context::OnFoot));
        assert_eq!(from_frame(&m, &Default::default()), None);
    }

    #[test]
    fn map_table() {
        assert_eq!(actionmap_contexts("spaceship_general"), &[Context::Vehicle]);
        assert_eq!(actionmap_contexts("lights_controller"), &[Context::Vehicle]);
        assert_eq!(actionmap_contexts("player"), &[Context::OnFoot]);
        assert!(actionmap_contexts("view_director_mode").is_empty());
        let c = contexts_of(&["player".into(), "spaceship_general".into()]);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn switcher_settles_and_peeks() {
        let mut s = Switcher::new(Context::Vehicle, 1.5);
        assert!(!s.update(Some(Context::OnFoot), 0.0));
        assert!(!s.update(Some(Context::OnFoot), 1.0));
        // A blip back resets the wait.
        assert!(!s.update(Some(Context::Vehicle), 1.2));
        assert!(!s.update(Some(Context::OnFoot), 1.4));
        assert!(!s.update(Some(Context::OnFoot), 2.8));
        assert!(s.update(Some(Context::OnFoot), 2.9));
        assert_eq!(s.shown(), Context::OnFoot);
        // Unknown readings change nothing.
        assert!(!s.update(None, 3.0));
        // Peek holds until the context changes.
        s.peek(Context::Vehicle);
        assert!(s.peeking() && s.shown() == Context::Vehicle);
        assert!(!s.update(Some(Context::OnFoot), 10.0));
        assert_eq!(s.shown(), Context::Vehicle);
        s.update(Some(Context::Vehicle), 11.0);
        // Already showing Vehicle (peek) and the context becomes Vehicle: no visible change, peek over.
        assert!(!s.update(Some(Context::Vehicle), 12.6));
        assert!(!s.peeking() && s.auto() == Context::Vehicle);
        // Peeking at the current page is no peek.
        s.peek(Context::Vehicle);
        assert!(!s.peeking());
    }
}
