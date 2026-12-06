//! Dashboard buttons: which game actions the dashboard can trigger and with
//! which key (SPEC §7). The list is data (`buttons.toml`); keys come from the
//! player's rebinds over the game's defaults (see [`crate::keybinds`]).

use serde::Deserialize;

use crate::keybinds::{DefaultProfile, Effective, KeyCombo, Rebind, effective};

pub const BUILTIN: &str = include_str!("buttons.toml");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ButtonDef {
    pub label: String,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ButtonList {
    #[serde(default, rename = "button")]
    pub buttons: Vec<ButtonDef>,
}

impl ButtonList {
    pub fn builtin() -> Self {
        toml::from_str(BUILTIN).expect("built-in button list is valid")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// Can be pressed: evdev codes (modifiers first), presses, hold seconds.
    Ready { combo: KeyCombo, codes: Vec<u16>, presses: u32, hold: f32, rebound: bool },
    /// No keyboard key bound (fill missing binds would give it one).
    NoKey,
    /// The player cleared its keyboard bind.
    Cleared,
    /// Bound to something the dashboard cannot press (mouse, wheel, unknown name).
    NotAKey(KeyCombo),
    /// The game's default profile does not have this action.
    UnknownAction,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub def: ButtonDef,
    pub trigger: Trigger,
    /// The default actionmaps the action sits in (empty when unknown).
    pub maps: Vec<String>,
}

pub fn resolve(list: &ButtonList, defaults: &DefaultProfile, rebinds: &[Rebind]) -> Vec<Resolved> {
    list.buttons
        .iter()
        .map(|b| {
            let Some(actions) = defaults.actions.get(&b.action) else {
                return Resolved { def: b.clone(), trigger: Trigger::UnknownAction, maps: Vec::new() };
            };
            let maps: Vec<String> = actions.iter().map(|a| a.actionmap.clone()).collect();
            let mode = defaults.mode_for(&actions[0]);
            let (presses, hold) = mode.map(|m| m.press_plan()).unwrap_or((1, 0.06));
            let (combo, rebound) = match effective(&b.action, rebinds, defaults) {
                Effective::Cleared => return Resolved { def: b.clone(), trigger: Trigger::Cleared, maps },
                Effective::Rebound(c) => (Some(c), true),
                Effective::Default(v) => (v.into_iter().next(), false),
            };
            let trigger = match combo {
                None => Trigger::NoKey,
                Some(c) => match c.evdev_codes() {
                    Some(codes) => Trigger::Ready { combo: c, codes, presses, hold, rebound },
                    None => Trigger::NotAKey(c),
                },
            };
            Resolved { def: b.clone(), trigger, maps }
        })
        .collect()
}

/// Human-readable key, e.g. `RAlt+R`.
pub fn key_text(c: &KeyCombo) -> String {
    let cap = |s: &str| {
        let mut ch = s.chars();
        match ch.next() {
            Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
            None => String::new(),
        }
    };
    let mut parts: Vec<String> = c
        .modifiers
        .iter()
        .map(|m| match m.as_str() {
            "lalt" => "LAlt".into(),
            "ralt" => "RAlt".into(),
            "lctrl" => "LCtrl".into(),
            "rctrl" => "RCtrl".into(),
            "lshift" => "LShift".into(),
            "rshift" => "RShift".into(),
            o => cap(o),
        })
        .collect();
    parts.push(cap(&c.key));
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cryxml::Element;
    use crate::keybinds::parse_actionmaps;

    fn el(tag: &str, attrs: &[(&str, &str)]) -> Element {
        Element { tag: tag.into(), attrs: attrs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), ..Element::default() }
    }

    #[test]
    fn builtin_list_and_resolution() {
        assert!(ButtonList::builtin().buttons.len() >= 10);
        let mut map = el("actionmap", &[("name", "m")]);
        map.children = vec![
            el("action", &[("name", "v_lights"), ("activationMode", "press"), ("keyboard", "l")]),
            el("action", &[("name", "v_flightready"), ("activationMode", "press"), ("keyboard", "ralt+r")]),
            el("action", &[("name", "v_toggle_all_doors"), ("activationMode", "press"), ("keyboard", " ")]),
            el("action", &[("name", "zoom"), ("keyboard", "mwheel_up")]),
        ];
        let mut root = el("profile", &[]);
        let mut modes = el("ActivationModes", &[]);
        modes.children = vec![el("ActivationMode", &[("name", "press"), ("onPress", "1"), ("multiTap", "1"), ("pressTriggerThreshold", "-1"), ("releaseTriggerThreshold", "-1")])];
        root.children = vec![modes, map];
        let d = DefaultProfile::from_element(&root);
        let list = ButtonList {
            buttons: ["v_lights", "v_flightready", "v_toggle_all_doors", "zoom", "nope"].iter().map(|a| ButtonDef { label: a.to_string(), action: a.to_string() }).collect(),
        };
        let r = resolve(&list, &d, &[]);
        assert!(matches!(&r[0].trigger, Trigger::Ready { codes, presses: 1, rebound: false, .. } if codes == &vec![38]));
        assert!(matches!(&r[1].trigger, Trigger::Ready { codes, .. } if codes == &vec![100, 19]));
        assert_eq!(r[2].trigger, Trigger::NoKey);
        assert!(matches!(r[3].trigger, Trigger::NotAKey(_)));
        assert_eq!(r[4].trigger, Trigger::UnknownAction);
        let rb = parse_actionmaps(r#"<ActionMaps><actionmap name="x"><action name="v_toggle_all_doors"><rebind input="kb1_insert"/></action></actionmap></ActionMaps>"#).unwrap();
        let r = resolve(&list, &d, &rb);
        assert!(matches!(&r[2].trigger, Trigger::Ready { rebound: true, .. }));
        if let Trigger::Ready { combo, .. } = &r[1].trigger {
            assert_eq!(key_text(combo), "RAlt+R");
        }
    }
}
