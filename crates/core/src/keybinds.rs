//! Keybinds: the player's rebinds (`actionmaps.xml`), the game's defaults
//! (`defaultProfile.xml` in `Data.p4k`) and activation modes
//! (SOURCES.md, "Keybinds").
//!
//! Facts relied on:
//! - `actionmaps.xml`: `ActionMaps > ActionProfiles > actionmap[name] >
//!   action[name] > rebind[input]`; keyboard inputs are `kb<instance>_<key>`
//!   (mouse buttons also sit on the keyboard device, `kb1_mouse4`); it lists
//!   only changed binds.
//! - Defaults: `profile > actionmap[name] > action[name, activationMode,
//!   keyboard]`; a combo joins two names with `+` in either order, case
//!   varies; `" "` and `""` mean unbound; 5 actions give the key in a child
//!   `<keyboard input=... activationMode=...>` or
//!   `<keyboard><inputdata input=.../>...</keyboard>`.
//! - `ActivationModes > ActivationMode[name, onPress, onHold, onRelease,
//!   multiTap, pressTriggerThreshold, releaseTriggerThreshold, ...]`, seconds,
//!   -1 = none. Actions without `activationMode` carry `onPress`/`onRelease`.
//! - How the game writes a rebind with a modifier has not been seen, so such
//!   rebinds are parsed leniently (`kb1_lalt+k`) and flagged.

use std::collections::BTreeMap;

use quick_xml::events::Event;

use crate::cryxml::Element;
use crate::keycodes::KEYS;

pub const MODIFIERS: [&str; 6] = ["lalt", "ralt", "lctrl", "rctrl", "lshift", "rshift"];

/// The evdev key code for a game key name, if the name is one the game was
/// seen to use and it is a keyboard key.
pub fn evdev_code(name: &str) -> Option<u16> {
    let n = name.to_ascii_lowercase();
    KEYS.iter().find(|(k, _, _)| *k == n).map(|(_, _, c)| *c)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyCombo {
    pub key: String,
    pub modifiers: Vec<String>,
}

impl KeyCombo {
    /// Parse `lalt+1`, `u+lshift`, `ralt+K`, `insert`. `None` for blank
    /// (unbound) or for more than one non-modifier name.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let mut key = None;
        let mut modifiers = Vec::new();
        for part in s.split('+') {
            let p = part.trim().to_ascii_lowercase();
            if p.is_empty() {
                return None;
            }
            if MODIFIERS.contains(&p.as_str()) {
                modifiers.push(p);
            } else if key.replace(p).is_some() {
                return None;
            }
        }
        // A lone modifier is itself the key.
        let key = match key {
            Some(k) => k,
            None => modifiers.pop()?,
        };
        Some(Self { key, modifiers })
    }

    /// evdev codes to press, modifiers first; `None` if any name is unknown or
    /// not a keyboard key (mouse buttons, wheel, HMD axes).
    pub fn evdev_codes(&self) -> Option<Vec<u16>> {
        self.modifiers.iter().chain(std::iter::once(&self.key)).map(|n| evdev_code(n)).collect()
    }
}

/// One rebind read from `actionmaps.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebind {
    pub actionmap: String,
    pub action: String,
    /// `kb`, `js`, `gp`, `mo`, ... as written before the instance number.
    pub device: String,
    pub instance: u32,
    /// `None` when the input is cleared (`kb1_ `).
    pub combo: Option<KeyCombo>,
    /// True when the input holds a `+` (format not yet observed, see module docs).
    pub unverified_form: bool,
}

/// Split `kb1_np_5` into ("kb", 1, "np_5").
pub fn split_input(input: &str) -> Option<(String, u32, String)> {
    let (dev_inst, rest) = input.split_once('_')?;
    let digits = dev_inst.find(|c: char| c.is_ascii_digit())?;
    let (dev, inst) = dev_inst.split_at(digits);
    Some((dev.to_owned(), inst.parse().ok()?, rest.to_owned()))
}

#[derive(Debug, thiserror::Error)]
pub enum KeybindError {
    #[error("actionmaps.xml: {0}")]
    Xml(#[from] quick_xml::Error),
    #[error("actionmaps.xml: bad attribute: {0}")]
    Attr(String),
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> Result<Option<String>, KeybindError> {
    for a in e.attributes() {
        let a = a.map_err(|x| KeybindError::Attr(x.to_string()))?;
        if a.key.as_ref() == name {
            return Ok(Some(a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|x| KeybindError::Attr(x.to_string()))?.into_owned()));
        }
    }
    Ok(None)
}

/// Every rebind in an `actionmaps.xml` (all devices).
pub fn parse_actionmaps(xml: &str) -> Result<Vec<Rebind>, KeybindError> {
    let mut r = quick_xml::Reader::from_str(xml);
    let (mut map, mut action) = (String::new(), String::new());
    let mut out = Vec::new();
    loop {
        match r.read_event()? {
            Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                b"actionmap" => map = attr(&e, b"name")?.unwrap_or_default(),
                b"action" => action = attr(&e, b"name")?.unwrap_or_default(),
                b"rebind" => {
                    if let Some(input) = attr(&e, b"input")?
                        && let Some((device, instance, rest)) = split_input(&input)
                    {
                        out.push(Rebind {
                            actionmap: map.clone(),
                            action: action.clone(),
                            device,
                            instance,
                            unverified_form: rest.contains('+'),
                            combo: KeyCombo::parse(&rest),
                        });
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivationMode {
    pub on_press: bool,
    pub on_hold: bool,
    pub on_release: bool,
    pub multi_tap: u32,
    /// Seconds a press must be held before it fires; `None` = no threshold.
    pub press_threshold: Option<f32>,
    /// Seconds within which a release must come; `None` = no threshold.
    pub release_threshold: Option<f32>,
}

fn flag(e: &Element, k: &str) -> bool {
    e.attr(k).is_some_and(|v| v.trim() == "1")
}

fn secs(e: &Element, k: &str) -> Option<f32> {
    e.attr(k).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| *v >= 0.0)
}

impl ActivationMode {
    fn from_element(e: &Element) -> Self {
        Self {
            on_press: flag(e, "onPress"),
            on_hold: flag(e, "onHold"),
            on_release: flag(e, "onRelease"),
            multi_tap: e.attr("multiTap").and_then(|v| v.trim().parse().ok()).unwrap_or(1),
            press_threshold: secs(e, "pressTriggerThreshold"),
            release_threshold: secs(e, "releaseTriggerThreshold"),
        }
    }

    /// How to press a key so this mode fires: (presses, hold time in seconds
    /// per press). A tap must be released before its release threshold; a
    /// delayed press must be held past its press threshold.
    pub fn press_plan(&self) -> (u32, f32) {
        const SHORT: f32 = 0.06;
        const MARGIN: f32 = 0.1;
        let hold = match (self.press_threshold, self.release_threshold) {
            (Some(p), _) => p + MARGIN,
            (None, Some(r)) => (r / 2.0).min(SHORT),
            (None, None) => SHORT,
        };
        (self.multi_tap.max(1), hold)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DefaultAction {
    pub actionmap: String,
    pub action: String,
    /// Default keyboard combos (several when the profile lists several).
    pub keyboard: Vec<KeyCombo>,
    /// Named activation mode, when given.
    pub activation_mode: Option<String>,
    /// Inline mode when the action has `onPress`/`onRelease` itself instead.
    pub inline_mode: Option<ActivationMode>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefaultProfile {
    pub modes: BTreeMap<String, ActivationMode>,
    /// Keyed by action name. The same action can appear in several actionmaps;
    /// all are kept.
    pub actions: BTreeMap<String, Vec<DefaultAction>>,
}

impl DefaultProfile {
    pub fn from_element(root: &Element) -> Self {
        let mut p = DefaultProfile::default();
        for e in root.descendants() {
            if e.tag == "ActivationMode"
                && let Some(n) = e.attr("name")
            {
                p.modes.insert(n.to_owned(), ActivationMode::from_element(e));
            }
        }
        for map in root.descendants().into_iter().filter(|e| e.tag == "actionmap") {
            let map_name = map.attr("name").unwrap_or_default().to_owned();
            for a in map.children.iter().filter(|c| c.tag == "action") {
                let Some(name) = a.attr("name") else { continue };
                let mut keyboard: Vec<KeyCombo> = a.attr("keyboard").and_then(KeyCombo::parse).into_iter().collect();
                let mut mode = a.attr("activationMode").map(str::to_owned);
                for k in a.children.iter().filter(|c| c.tag == "keyboard") {
                    keyboard.extend(k.attr("input").and_then(KeyCombo::parse));
                    keyboard.extend(k.children.iter().filter(|d| d.tag == "inputdata").filter_map(|d| d.attr("input").and_then(KeyCombo::parse)));
                    if let Some(m) = k.attr("activationMode") {
                        mode = Some(m.to_owned());
                    }
                }
                let inline_mode = (mode.is_none() && (a.attr("onPress").is_some() || a.attr("onRelease").is_some())).then(|| ActivationMode::from_element(a));
                p.actions.entry(name.to_owned()).or_default().push(DefaultAction {
                    actionmap: map_name.clone(),
                    action: name.to_owned(),
                    keyboard,
                    activation_mode: mode,
                    inline_mode,
                });
            }
        }
        p
    }

    pub fn mode_for<'a>(&'a self, a: &'a DefaultAction) -> Option<&'a ActivationMode> {
        a.inline_mode.as_ref().or_else(|| a.activation_mode.as_ref().and_then(|m| self.modes.get(m)))
    }
}

/// The keyboard binding in effect for one action.
#[derive(Debug, Clone, PartialEq)]
pub enum Effective {
    /// The player's rebind on the keyboard.
    Rebound(KeyCombo),
    /// The player cleared it.
    Cleared,
    /// No rebind: the default (possibly none).
    Default(Vec<KeyCombo>),
}

/// The effective keyboard binding for `action`. Only keyboard-device rebinds
/// (`kb`) count; an action rebound in any actionmap overrides the default.
pub fn effective(action: &str, rebinds: &[Rebind], defaults: &DefaultProfile) -> Effective {
    if let Some(r) = rebinds.iter().rev().find(|r| r.action == action && r.device == "kb") {
        return match &r.combo {
            Some(c) => Effective::Rebound(c.clone()),
            None => Effective::Cleared,
        };
    }
    let combos = defaults.actions.get(action).map(|v| v.iter().flat_map(|a| a.keyboard.clone()).collect()).unwrap_or_default();
    Effective::Default(combos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_in_either_order_and_codes() {
        let a = KeyCombo::parse("ralt+K").unwrap();
        assert_eq!(a, KeyCombo { key: "k".into(), modifiers: vec!["ralt".into()] });
        let b = KeyCombo::parse("u+lshift").unwrap();
        assert_eq!(b.key, "u");
        assert_eq!(b.modifiers, vec!["lshift"]);
        assert_eq!(KeyCombo::parse(" "), None);
        assert_eq!(KeyCombo::parse("a+b"), None);
        assert_eq!(b.evdev_codes(), Some(vec![42, 22])); // KEY_LEFTSHIFT, KEY_U
        assert_eq!(KeyCombo::parse("mouse2").unwrap().evdev_codes(), None);
        assert_eq!(evdev_code("]"), evdev_code("rbracket"));
        assert_eq!(evdev_code("semicolon"), Some(39));
    }

    const ACTIONMAPS: &str = r#"<ActionMaps>
 <ActionProfiles version="1" profileName="default">
  <options type="keyboard" instance="1" Product="Wine Keyboard"/>
  <actionmap name="spaceship_general">
   <action name="v_toggle_all_doors"><rebind input="kb1_insert"/></action>
   <action name="v_lights"><rebind input="kb1_ "/></action>
  </actionmap>
  <actionmap name="spaceship_movement">
   <action name="v_master_mode_cycle"><rebind input="kb1_semicolon"/></action>
   <action name="v_strafe"><rebind input="js1_x"/></action>
  </actionmap>
 </ActionProfiles>
</ActionMaps>"#;

    #[test]
    fn reads_rebinds() {
        let r = parse_actionmaps(ACTIONMAPS).unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].action, "v_toggle_all_doors");
        assert_eq!(r[0].combo.as_ref().unwrap().key, "insert");
        assert_eq!(r[1].combo, None);
        assert_eq!(r[2].actionmap, "spaceship_movement");
        assert_eq!(r[3].device, "js");
        assert_eq!(split_input("kb1_np_5"), Some(("kb".into(), 1, "np_5".into())));
    }

    fn el(tag: &str, attrs: &[(&str, &str)], children: Vec<Element>) -> Element {
        Element { tag: tag.into(), attrs: attrs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), text: String::new(), children }
    }

    #[test]
    fn defaults_modes_and_effective() {
        let root = el(
            "profile",
            &[],
            vec![
                el(
                    "ActivationModes",
                    &[],
                    vec![
                        el("ActivationMode", &[("name", "tap"), ("onRelease", "1"), ("multiTap", "1"), ("pressTriggerThreshold", "-1"), ("releaseTriggerThreshold", "0.25")], vec![]),
                        el("ActivationMode", &[("name", "delayed_press"), ("onPress", "1"), ("multiTap", "1"), ("pressTriggerThreshold", "0.25"), ("releaseTriggerThreshold", "-1")], vec![]),
                        el("ActivationMode", &[("name", "double_tap"), ("onPress", "1"), ("multiTap", "2"), ("pressTriggerThreshold", "-1"), ("releaseTriggerThreshold", "-1")], vec![]),
                    ],
                ),
                el(
                    "actionmap",
                    &[("name", "spaceship_general")],
                    vec![
                        el("action", &[("name", "v_lights"), ("activationMode", "tap"), ("keyboard", "l")], vec![]),
                        el("action", &[("name", "v_eject"), ("activationMode", "delayed_press"), ("keyboard", "ralt+y")], vec![]),
                        el("action", &[("name", "v_toggle_all_doors"), ("keyboard", " ")], vec![]),
                        el("action", &[("name", "roll"), ("joystick", " ")], vec![el("keyboard", &[("activationMode", "double_tap"), ("input", "q")], vec![])]),
                        el("action", &[("name", "ok"), ("onPress", "1"), ("onRelease", "1")], vec![el("keyboard", &[], vec![el("inputdata", &[("input", "enter")], vec![]), el("inputdata", &[("input", "np_enter")], vec![])])]),
                    ],
                ),
            ],
        );
        let p = DefaultProfile::from_element(&root);
        assert_eq!(p.modes.len(), 3);
        let eject = &p.actions["v_eject"][0];
        assert_eq!(eject.keyboard[0].modifiers, vec!["ralt"]);
        let (n, hold) = p.mode_for(eject).unwrap().press_plan();
        assert_eq!(n, 1);
        assert!(hold > 0.25);
        let (n, hold) = p.mode_for(&p.actions["v_lights"][0]).unwrap().press_plan();
        assert_eq!(n, 1);
        assert!(hold < 0.25);
        assert_eq!(p.mode_for(&p.actions["roll"][0]).unwrap().press_plan().0, 2);
        assert_eq!(p.actions["ok"][0].keyboard.len(), 2);
        assert!(p.actions["ok"][0].inline_mode.is_some());
        assert!(p.actions["v_toggle_all_doors"][0].keyboard.is_empty());

        let r = parse_actionmaps(ACTIONMAPS).unwrap();
        assert_eq!(effective("v_toggle_all_doors", &r, &p), Effective::Rebound(KeyCombo { key: "insert".into(), modifiers: vec![] }));
        assert_eq!(effective("v_lights", &r, &p), Effective::Cleared);
        assert_eq!(effective("v_eject", &r, &p), Effective::Default(vec![KeyCombo { key: "y".into(), modifiers: vec!["ralt".into()] }]));
    }
}
