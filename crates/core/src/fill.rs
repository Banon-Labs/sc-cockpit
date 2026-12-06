//! "Fill missing binds" (SPEC §4): give every dashboard action that has no
//! keyboard key a spare one, by adding rebinds to the player's
//! `actionmaps.xml`, and take exactly those rebinds out again on undo.
//!
//! Facts relied on (SOURCES.md, "Keybinds"):
//! - `actionmaps.xml` is `ActionMaps > ActionProfiles > actionmap[name] >
//!   action[name] > rebind[input]`, one element per line, indented by one
//!   space per level, CRLF line ends; a keyboard key is `kb1_<name>` in lower
//!   case. Only changed binds are listed.
//! - The defaults (keys and the actionmap each action belongs to) are in
//!   `defaultProfile.xml`.
//! - The running game rewrites `actionmaps.xml` from memory, so a change is
//!   only made while it is not running (the caller checks).
//!
//! Not yet verified: that the game accepts a rebind added while it was closed.
//!
//! A key counts as spare only if no default and no rebind uses it anywhere,
//! with or without modifiers; keys the game may handle outside the keybind
//! table (Escape, Enter, Tab, Space, Backspace, Pause, modifiers) are never
//! used. Only single keys are written: how the game writes a rebind with a
//! modifier has not been seen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

use crate::buttons::{self, ButtonList, Trigger};
use crate::keybinds::{DefaultProfile, Rebind, evdev_code};

/// Spare-key candidates, most preferred first.
pub const CANDIDATES: &[&str] = &[
    "np_0", "np_1", "np_2", "np_3", "np_4", "np_5", "np_6", "np_7", "np_8", "np_9", "np_divide", "np_multiply", "np_subtract", "np_add", "np_period",
    "home", "end", "pgup", "pgdn", "insert", "delete", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f1", "f2", "f3", "f4", "lbracket", "rbracket",
    "semicolon", "apostrophe", "comma", "period", "slash", "backslash", "minus", "equals", "up", "down", "left", "right", "0", "1", "2", "3", "4", "5",
    "6", "7", "8", "9", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Fill {
    pub actionmap: String,
    pub action: String,
    /// Game key name, lower case (`np_7`).
    pub key: String,
}

impl Fill {
    pub fn input(&self) -> String {
        format!("kb1_{}", self.key)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub fills: Vec<Fill>,
    /// Actions that need a key but no spare key was left.
    pub no_spare: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum FillError {
    #[error("actionmaps.xml: {0}")]
    Xml(String),
    #[error("actionmaps.xml has no ActionProfiles element; open the game's keybinding options once so it writes the file, then try again")]
    NoProfile,
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Record(PathBuf, String),
}

/// Every key name used by a default or a rebind, as key or modifier.
pub fn used_keys(defaults: &DefaultProfile, rebinds: &[Rebind]) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    let combos = defaults.actions.values().flatten().flat_map(|a| a.keyboard.iter()).chain(rebinds.iter().filter(|r| r.device == "kb").filter_map(|r| r.combo.as_ref()));
    for c in combos {
        used.insert(c.key.clone());
        used.extend(c.modifiers.iter().cloned());
    }
    used
}

pub fn plan(list: &ButtonList, defaults: &DefaultProfile, rebinds: &[Rebind]) -> Plan {
    let mut used = used_keys(defaults, rebinds);
    let mut out = Plan::default();
    for r in buttons::resolve(list, defaults, rebinds) {
        if r.trigger != Trigger::NoKey {
            continue;
        }
        let Some(map) = defaults.actions.get(&r.def.action).and_then(|v| v.first()).map(|a| a.actionmap.clone()) else { continue };
        match CANDIDATES.iter().find(|k| !used.contains(**k) && evdev_code(k).is_some()) {
            Some(k) => {
                used.insert((*k).to_owned());
                out.fills.push(Fill { actionmap: map, action: r.def.action.clone(), key: (*k).to_owned() });
            }
            None => out.no_spare.push(r.def.action.clone()),
        }
    }
    out
}

/// An element of the file with its byte span.
#[derive(Debug, Default)]
struct Node {
    tag: String,
    name: Option<String>,
    input: Option<String>,
    start: usize,
    end: usize,
    /// Byte offset of the closing tag (`end` for a self-closing element).
    close: usize,
    children: Vec<Node>,
}

fn attr(e: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Result<Option<String>, FillError> {
    for a in e.attributes() {
        let a = a.map_err(|x| FillError::Xml(x.to_string()))?;
        if a.key.as_ref() == key {
            return Ok(Some(a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|x| FillError::Xml(x.to_string()))?.into_owned()));
        }
    }
    Ok(None)
}

fn parse(xml: &str) -> Result<Vec<Node>, FillError> {
    let mut r = quick_xml::Reader::from_str(xml);
    let mut stack: Vec<Node> = vec![Node::default()];
    loop {
        let before = r.buffer_position() as usize;
        let ev = r.read_event().map_err(|e| FillError::Xml(e.to_string()))?;
        let after = r.buffer_position() as usize;
        match ev {
            Event::Start(e) | Event::Empty(e) => {
                let empty = xml[before..after].ends_with("/>");
                let n = Node {
                    tag: String::from_utf8_lossy(e.name().as_ref()).into_owned(),
                    name: attr(&e, b"name")?,
                    input: attr(&e, b"input")?,
                    start: before,
                    end: after,
                    close: after,
                    children: Vec::new(),
                };
                if empty {
                    stack.last_mut().expect("root").children.push(n);
                } else {
                    stack.push(n);
                }
            }
            Event::End(_) => {
                let mut n = stack.pop().filter(|_| !stack.is_empty()).ok_or_else(|| FillError::Xml("unbalanced closing tag".into()))?;
                n.close = before;
                n.end = after;
                stack.last_mut().ok_or_else(|| FillError::Xml("unbalanced closing tag".into()))?.children.push(n);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 {
        return Err(FillError::Xml("unclosed element".into()));
    }
    Ok(stack.pop().expect("root").children)
}

fn find<'a>(nodes: &'a [Node], tag: &str) -> Option<&'a Node> {
    nodes.iter().find_map(|n| if n.tag == tag { Some(n) } else { find(&n.children, tag) })
}

fn line_ending(xml: &str) -> &'static str {
    if xml.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Start of the line holding `pos` and its indentation, if only blanks precede `pos` there.
fn line_start(xml: &str, pos: usize) -> Option<(usize, &str)> {
    let start = xml[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let lead = &xml[start..pos];
    lead.chars().all(|c| c == ' ' || c == '\t').then_some((start, lead))
}

/// Insert `lines` (without indentation of the closing tag's own level) just
/// before the closing tag at `close`, indented one level deeper than it.
fn insert_before_close(xml: &str, close: usize, lines: &[(usize, String)], out: &mut Vec<(usize, usize, String)>) {
    let nl = line_ending(xml);
    match line_start(xml, close) {
        Some((at, indent)) => {
            let text: String = lines.iter().map(|(depth, l)| format!("{indent}{}{l}{nl}", " ".repeat(*depth))).collect();
            out.push((at, at, text));
        }
        None => {
            let text: String = lines.iter().map(|(depth, l)| format!("{nl}{}{l}", " ".repeat(*depth))).collect::<String>() + nl;
            out.push((close, close, text));
        }
    }
}

fn apply(xml: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut s = xml.to_owned();
    for (from, to, text) in edits {
        s.replace_range(from..to, &text);
    }
    s
}

/// Add the fills' rebinds. Fills whose action already has a keyboard rebind
/// in the file are skipped (the player bound it meanwhile).
pub fn insert(xml: &str, fills: &[Fill]) -> Result<String, FillError> {
    let tree = parse(xml)?;
    let profile = find(&tree, "ActionProfiles").ok_or(FillError::NoProfile)?;
    if profile.close == profile.end {
        return Err(FillError::NoProfile);
    }
    let has_kb = |action: &str| {
        profile.children.iter().filter(|m| m.tag == "actionmap").flat_map(|m| &m.children).any(|a| {
            a.name.as_deref() == Some(action) && a.children.iter().any(|r| r.input.as_deref().is_some_and(|i| i.to_ascii_lowercase().starts_with("kb")))
        })
    };
    let mut by_map: BTreeMap<&str, Vec<&Fill>> = BTreeMap::new();
    for f in fills.iter().filter(|f| !has_kb(&f.action)) {
        by_map.entry(f.actionmap.as_str()).or_default().push(f);
    }
    let mut edits = Vec::new();
    for (map, fs) in by_map {
        let existing = profile.children.iter().find(|m| m.tag == "actionmap" && m.name.as_deref() == Some(map));
        match existing {
            Some(m) if m.close != m.end => {
                for f in &fs {
                    let rebind = format!("<rebind input=\"{}\"/>", f.input());
                    match m.children.iter().find(|a| a.tag == "action" && a.name.as_deref() == Some(f.action.as_str())) {
                        Some(a) if a.close != a.end => insert_before_close(xml, a.close, &[(1, rebind)], &mut edits),
                        Some(_) => return Err(FillError::Xml(format!("action {} is written as an empty element; not changing it", f.action))),
                        None => insert_before_close(
                            xml,
                            m.close,
                            &[(1, format!("<action name=\"{}\">", f.action)), (2, rebind), (1, "</action>".into())],
                            &mut edits,
                        ),
                    }
                }
            }
            Some(_) => return Err(FillError::Xml(format!("actionmap {map} is written as an empty element; not changing it"))),
            None => {
                let mut lines = vec![(1, format!("<actionmap name=\"{map}\">"))];
                for f in &fs {
                    lines.push((2, format!("<action name=\"{}\">", f.action)));
                    lines.push((3, format!("<rebind input=\"{}\"/>", f.input())));
                    lines.push((2, "</action>".into()));
                }
                lines.push((1, "</actionmap>".into()));
                insert_before_close(xml, profile.close, &lines, &mut edits);
            }
        }
    }
    Ok(apply(xml, edits))
}

/// The span of a node, widened to whole lines when it is alone on them.
fn whole_lines(xml: &str, n: &Node) -> (usize, usize) {
    let Some((from, _)) = line_start(xml, n.start) else { return (n.start, n.end) };
    let rest = &xml[n.end..];
    let line_end = rest.find('\n').map(|i| n.end + i + 1).unwrap_or(xml.len());
    if xml[n.end..line_end].trim().is_empty() { (from, line_end) } else { (n.start, n.end) }
}

/// Take out the fills' rebinds, where still present with the same key, and
/// any action or actionmap element that is left empty by that.
pub fn remove(xml: &str, fills: &[Fill]) -> Result<String, FillError> {
    let tree = parse(xml)?;
    let Some(profile) = find(&tree, "ActionProfiles") else { return Ok(xml.to_owned()) };
    let mut edits = Vec::new();
    for m in profile.children.iter().filter(|m| m.tag == "actionmap") {
        let mut map_kept = m.children.len();
        let mut map_edits = Vec::new();
        for a in m.children.iter().filter(|a| a.tag == "action") {
            let ours = |r: &Node| {
                fills.iter().any(|f| {
                    f.actionmap.as_str() == m.name.as_deref().unwrap_or_default()
                        && Some(f.action.as_str()) == a.name.as_deref()
                        && r.tag == "rebind"
                        && r.input.as_deref().is_some_and(|i| i.eq_ignore_ascii_case(&f.input()))
                })
            };
            let gone: Vec<&Node> = a.children.iter().filter(|r| ours(r)).collect();
            if gone.is_empty() {
                continue;
            }
            if gone.len() == a.children.len() {
                map_kept -= 1;
                let (f, t) = whole_lines(xml, a);
                map_edits.push((f, t, String::new()));
            } else {
                for r in gone {
                    let (f, t) = whole_lines(xml, r);
                    map_edits.push((f, t, String::new()));
                }
            }
        }
        if map_kept == 0 && !m.children.is_empty() {
            let (f, t) = whole_lines(xml, m);
            edits.push((f, t, String::new()));
        } else {
            edits.extend(map_edits);
        }
    }
    Ok(apply(xml, edits))
}

/// What the dashboard added, kept so undo removes only that.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// `actionmaps.xml` the fills went into.
    pub file: PathBuf,
    #[serde(default, rename = "fill")]
    pub fills: Vec<Fill>,
}

impl Record {
    pub fn path(config_home: &Path) -> PathBuf {
        config_home.join("sc-cockpit").join("filled-binds.toml")
    }

    pub fn load(path: &Path) -> Result<Vec<Record>, FillError> {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            record: Vec<Record>,
        }
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str::<File>(&t).map(|f| f.record).map_err(|e| FillError::Record(path.into(), e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(FillError::Io(path.into(), e)),
        }
    }

    /// Writes all records; none removes the file.
    pub fn save(path: &Path, records: &[Record]) -> Result<(), FillError> {
        #[derive(Serialize)]
        struct File<'a> {
            record: &'a [Record],
        }
        let records: Vec<Record> = records.iter().filter(|r| !r.fills.is_empty()).cloned().collect();
        if records.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(FillError::Io(path.into(), e)),
                _ => Ok(()),
            };
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(|e| FillError::Io(dir.into(), e))?;
        let text = toml::to_string(&File { record: &records }).map_err(|e| FillError::Record(path.into(), e.to_string()))?;
        crate::fsutil::write_atomic(path, &text).map_err(|e| FillError::Io(path.into(), e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buttons::ButtonDef;
    use crate::cryxml::Element;
    use crate::keybinds::parse_actionmaps;

    const FILE: &str = "<ActionMaps>\r\n <ActionProfiles version=\"1\" profileName=\"default\">\r\n  <modifiers />\r\n  <actionmap name=\"spaceship_general\">\r\n   <action name=\"v_toggle_all_doors\">\r\n    <rebind input=\"kb1_insert\"/>\r\n   </action>\r\n  </actionmap>\r\n  <actionmap name=\"player\">\r\n   <action name=\"emote\">\r\n    <rebind input=\"js1_button3\"/>\r\n   </action>\r\n  </actionmap>\r\n </ActionProfiles>\r\n</ActionMaps>\r\n";

    fn el(tag: &str, attrs: &[(&str, &str)]) -> Element {
        Element { tag: tag.into(), attrs: attrs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), ..Element::default() }
    }

    fn profile() -> DefaultProfile {
        let mut general = el("actionmap", &[("name", "spaceship_general")]);
        general.children = vec![
            el("action", &[("name", "v_toggle_all_doors"), ("keyboard", " ")]),
            el("action", &[("name", "v_toggle_all_doorlocks"), ("keyboard", " ")]),
            el("action", &[("name", "v_lights"), ("keyboard", "np_0")]),
        ];
        let mut movement = el("actionmap", &[("name", "spaceship_movement")]);
        movement.children = vec![el("action", &[("name", "v_master_mode_cycle"), ("keyboard", "")]), el("action", &[("name", "boost"), ("keyboard", "lalt+np_1")])];
        let mut root = el("profile", &[]);
        root.children = vec![general, movement];
        DefaultProfile::from_element(&root)
    }

    fn list(actions: &[&str]) -> ButtonList {
        ButtonList { buttons: actions.iter().map(|a| ButtonDef { label: a.to_string(), action: a.to_string() }).collect() }
    }

    #[test]
    fn plan_uses_only_spare_keys() {
        let d = profile();
        let rb = parse_actionmaps(FILE).unwrap();
        let used = used_keys(&d, &rb);
        assert!(used.contains("np_0") && used.contains("np_1") && used.contains("lalt") && used.contains("insert"));
        let p = plan(&list(&["v_toggle_all_doors", "v_toggle_all_doorlocks", "v_master_mode_cycle", "v_lights", "nope"]), &d, &rb);
        assert_eq!(
            p.fills,
            vec![
                Fill { actionmap: "spaceship_general".into(), action: "v_toggle_all_doorlocks".into(), key: "np_2".into() },
                Fill { actionmap: "spaceship_movement".into(), action: "v_master_mode_cycle".into(), key: "np_3".into() },
            ]
        );
        assert!(p.no_spare.is_empty());
        for k in CANDIDATES {
            assert!(evdev_code(k).is_some(), "{k}");
        }
    }

    #[test]
    fn insert_then_remove_round_trips() {
        let fills = vec![
            Fill { actionmap: "spaceship_general".into(), action: "v_toggle_all_doorlocks".into(), key: "np_2".into() },
            Fill { actionmap: "spaceship_movement".into(), action: "v_master_mode_cycle".into(), key: "np_3".into() },
            Fill { actionmap: "player".into(), action: "emote".into(), key: "np_4".into() },
            // Already has a keyboard rebind: skipped.
            Fill { actionmap: "spaceship_general".into(), action: "v_toggle_all_doors".into(), key: "np_5".into() },
        ];
        let out = insert(FILE, &fills).unwrap();
        assert!(out.contains("  <actionmap name=\"spaceship_general\">\r\n   <action name=\"v_toggle_all_doors\">\r\n    <rebind input=\"kb1_insert\"/>\r\n   </action>\r\n   <action name=\"v_toggle_all_doorlocks\">\r\n    <rebind input=\"kb1_np_2\"/>\r\n   </action>\r\n  </actionmap>\r\n"), "{out}");
        assert!(out.contains("   <action name=\"emote\">\r\n    <rebind input=\"js1_button3\"/>\r\n    <rebind input=\"kb1_np_4\"/>\r\n   </action>\r\n"), "{out}");
        assert!(out.contains("  <actionmap name=\"spaceship_movement\">\r\n   <action name=\"v_master_mode_cycle\">\r\n    <rebind input=\"kb1_np_3\"/>\r\n   </action>\r\n  </actionmap>\r\n </ActionProfiles>"), "{out}");
        assert!(!out.contains("np_5"));
        assert!(!out.replace("\r\n", "").contains('\n'));
        let rb = parse_actionmaps(&out).unwrap();
        assert!(rb.iter().any(|r| r.action == "v_master_mode_cycle" && r.combo.as_ref().is_some_and(|c| c.key == "np_3")));
        // Inserting again changes nothing: the actions now have keyboard rebinds.
        assert_eq!(insert(&out, &fills).unwrap(), out);
        assert_eq!(remove(&out, &fills).unwrap(), FILE);
    }

    #[test]
    fn remove_leaves_changed_binds_alone() {
        let fills = vec![Fill { actionmap: "spaceship_general".into(), action: "v_toggle_all_doors".into(), key: "np_9".into() }];
        assert_eq!(remove(FILE, &fills).unwrap(), FILE);
        let ours = vec![Fill { actionmap: "spaceship_general".into(), action: "v_toggle_all_doors".into(), key: "insert".into() }];
        let out = remove(FILE, &ours).unwrap();
        assert!(!out.contains("spaceship_general"), "{out}");
        assert!(out.contains("<actionmap name=\"player\">"));
    }

    #[test]
    fn missing_profile_and_records() {
        assert!(matches!(insert("<ActionMaps/>", &[]), Err(FillError::NoProfile)));
        let dir = tempfile::tempdir().unwrap();
        let p = Record::path(dir.path());
        assert!(Record::load(&p).unwrap().is_empty());
        let r = Record { file: "/x/actionmaps.xml".into(), fills: vec![Fill { actionmap: "m".into(), action: "a".into(), key: "np_1".into() }] };
        Record::save(&p, std::slice::from_ref(&r)).unwrap();
        assert_eq!(Record::load(&p).unwrap(), vec![r]);
        Record::save(&p, &[]).unwrap();
        assert!(!p.exists());
    }
}
