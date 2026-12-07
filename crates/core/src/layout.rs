//! The dashboard's own layout settings (SPEC §6): which panels are popped out
//! and where (a corner, or a strip along a monitor edge), hidden or collapsed, which status tiles show in what
//! order, and how long the click lock stays open. Stored as TOML
//! in `$XDG_CONFIG_HOME/sc-cockpit/layout.toml`; a missing file means defaults.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where a surface sits on its monitor: in a corner, or as a strip along one
/// edge (anchored to that edge and both edges beside it, so it spans the
/// monitor's width or height).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Right,
    #[default]
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// Which monitor edges a surface is anchored to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edges {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

impl Anchor {
    /// Clockwise from the top left.
    pub const ALL: [Anchor; 8] = [Anchor::TopLeft, Anchor::Top, Anchor::TopRight, Anchor::Right, Anchor::BottomRight, Anchor::Bottom, Anchor::BottomLeft, Anchor::Left];

    /// The next place clockwise.
    pub fn next(self) -> Anchor {
        let i = Self::ALL.iter().position(|c| *c == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn edges(self) -> Edges {
        let e = |top, bottom, left, right| Edges { top, bottom, left, right };
        match self {
            Anchor::TopLeft => e(true, false, true, false),
            Anchor::TopRight => e(true, false, false, true),
            Anchor::BottomLeft => e(false, true, true, false),
            Anchor::BottomRight => e(false, true, false, true),
            Anchor::Top => e(true, false, true, true),
            Anchor::Bottom => e(false, true, true, true),
            Anchor::Left => e(true, true, true, false),
            Anchor::Right => e(true, true, false, true),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Anchor::TopLeft => "top left corner",
            Anchor::TopRight => "top right corner",
            Anchor::BottomLeft => "bottom left corner",
            Anchor::BottomRight => "bottom right corner",
            Anchor::Top => "top edge",
            Anchor::Bottom => "bottom edge",
            Anchor::Left => "left edge",
            Anchor::Right => "right edge",
        }
    }

    /// The command-line spelling (`top-left`, `top`, ...).
    pub fn parse(s: &str) -> Option<Anchor> {
        Self::ALL.into_iter().find(|a| a.key() == s)
    }

    pub fn key(self) -> &'static str {
        match self {
            Anchor::TopLeft => "top-left",
            Anchor::TopRight => "top-right",
            Anchor::BottomLeft => "bottom-left",
            Anchor::BottomRight => "bottom-right",
            Anchor::Top => "top",
            Anchor::Bottom => "bottom",
            Anchor::Left => "left",
            Anchor::Right => "right",
        }
    }

    pub fn is_corner(self) -> bool {
        matches!(self, Anchor::TopLeft | Anchor::TopRight | Anchor::BottomLeft | Anchor::BottomRight)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PanelState {
    #[serde(default)]
    pub popped: bool,
    /// Where it sits when popped out. Saved as `corner` (the name from before
    /// edges were added), so older files still load.
    #[serde(default, rename = "corner")]
    pub anchor: Anchor,
    /// The user hid the panel; RESET LAYOUT (or SHOW HIDDEN) brings it back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Only the header shows (for panels that can collapse).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
}

pub const DEFAULT_UNLOCK_SECONDS: u32 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    /// Seconds the click lock stays open after unlocking.
    #[serde(default = "default_unlock")]
    pub unlock_seconds: u32,
    #[serde(default)]
    pub panels: BTreeMap<String, PanelState>,
    /// Button actions per page, in order, when the user changed them.
    #[serde(default)]
    pub pages: BTreeMap<String, Vec<String>>,
    /// The status tiles shown, in order, when the user changed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<Vec<String>>,
}

/// Show `item` if it is not in `list` (at the end), else take it out.
pub fn toggle(list: &mut Vec<String>, item: &str) {
    match list.iter().position(|x| x == item) {
        Some(p) => {
            list.remove(p);
        }
        None => list.push(item.to_owned()),
    }
}

/// Move `item` `step` places (negative: earlier). False when it cannot move.
pub fn shift(list: &mut [String], item: &str, step: i32) -> bool {
    let Some(p) = list.iter().position(|x| x == item) else { return false };
    let q = p as i64 + i64::from(step);
    if q < 0 || q as usize >= list.len() {
        return false;
    }
    list.swap(p, q as usize);
    true
}

fn default_unlock() -> u32 {
    DEFAULT_UNLOCK_SECONDS
}

impl Default for Layout {
    fn default() -> Self {
        Layout { unlock_seconds: DEFAULT_UNLOCK_SECONDS, panels: BTreeMap::new(), pages: BTreeMap::new(), tiles: None }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path}: {source}")]
    Parse { path: PathBuf, source: toml::de::Error },
}

impl Layout {
    pub fn path(config_home: &Path) -> PathBuf {
        config_home.join("sc-cockpit").join("layout.toml")
    }

    pub fn panel(&self, name: &str) -> PanelState {
        self.panels.get(name).copied().unwrap_or_default()
    }

    /// Names of the panels the user hid.
    pub fn hidden_panels(&self) -> Vec<String> {
        self.panels.iter().filter(|(_, s)| s.hidden).map(|(n, _)| n.clone()).collect()
    }

    pub fn set_panel(&mut self, name: &str, s: PanelState) {
        if s == PanelState::default() {
            self.panels.remove(name);
        } else {
            self.panels.insert(name.to_owned(), s);
        }
    }

    /// The page's buttons: the user's list, else `default`.
    pub fn page_buttons(&self, page: &str, default: &[String]) -> Vec<String> {
        self.pages.get(page).cloned().unwrap_or_else(|| default.to_vec())
    }

    /// Store the page's buttons; the default list is stored by forgetting it.
    pub fn set_page_buttons(&mut self, page: &str, buttons: Vec<String>, default: &[String]) {
        if buttons == default {
            self.pages.remove(page);
        } else {
            self.pages.insert(page.to_owned(), buttons);
        }
    }

    /// The tiles to show, in order: the user's list without names no longer
    /// known, else `default`.
    pub fn tile_list(&self, default: &[String]) -> Vec<String> {
        match &self.tiles {
            Some(t) => t.iter().filter(|x| default.contains(x)).cloned().collect(),
            None => default.to_vec(),
        }
    }

    /// Store the tiles; the default list is stored by forgetting it.
    pub fn set_tiles(&mut self, tiles: Vec<String>, default: &[String]) {
        self.tiles = (tiles != default).then_some(tiles);
    }

    /// A missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Layout, LayoutError> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t).map_err(|source| LayoutError::Parse { path: path.into(), source }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Layout::default()),
            Err(source) => Err(LayoutError::Io { path: path.into(), source }),
        }
    }

    /// Writes atomically; the defaults are stored by removing the file.
    pub fn save(&self, path: &Path) -> Result<(), LayoutError> {
        let io = |source| LayoutError::Io { path: path.into(), source };
        if *self == Layout::default() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(e)),
                _ => Ok(()),
            };
        }
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(io)?;
        let text = toml::to_string(self).expect("layout serialises");
        let tmp = dir.join(".layout.toml.tmp");
        {
            let mut f = std::fs::File::create(&tmp).map_err(io)?;
            f.write_all(text.as_bytes()).map_err(io)?;
            f.sync_all().map_err(io)?;
        }
        std::fs::rename(&tmp, path).map_err(io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_cycle_and_edges() {
        let mut c = Anchor::TopLeft;
        let mut seen = vec![c];
        for _ in 0..7 {
            c = c.next();
            seen.push(c);
        }
        assert_eq!(c.next(), Anchor::TopLeft);
        seen.sort_by_key(|c| c.name());
        seen.dedup();
        assert_eq!(seen.len(), 8);
        let tr = Anchor::TopRight.edges();
        assert!(tr.top && tr.right && !tr.bottom && !tr.left);
        // An edge strip spans the edge: anchored to it and both sides.
        assert_eq!(Anchor::Top.edges(), Edges { top: true, bottom: false, left: true, right: true });
        assert_eq!(Anchor::Left.edges(), Edges { top: true, bottom: true, left: true, right: false });
        for a in Anchor::ALL {
            assert_eq!(Anchor::parse(a.key()), Some(a));
            let n = [a.edges().top, a.edges().bottom, a.edges().left, a.edges().right].iter().filter(|x| **x).count();
            assert_eq!(n, if a.is_corner() { 2 } else { 3 }, "{a:?}");
        }
        assert_eq!(Anchor::parse("middle"), None);
    }

    #[test]
    fn list_editing() {
        let mut l: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        toggle(&mut l, "b");
        assert_eq!(l, ["a", "c"]);
        toggle(&mut l, "b");
        assert_eq!(l, ["a", "c", "b"]);
        assert!(shift(&mut l, "b", -1));
        assert_eq!(l, ["a", "b", "c"]);
        assert!(!shift(&mut l, "a", -1));
        assert!(!shift(&mut l, "c", 1));
        assert!(!shift(&mut l, "zz", 1));
        assert_eq!(l, ["a", "b", "c"]);
    }

    #[test]
    fn tiles_round_trip_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = Layout::path(dir.path());
        let def: Vec<String> = ["SHIP", "SPEED", "HEALTH"].map(String::from).to_vec();
        let mut l = Layout::default();
        assert_eq!(l.tile_list(&def), def);
        l.set_tiles(vec!["HEALTH".into(), "SHIP".into()], &def);
        l.save(&path).unwrap();
        let back = Layout::load(&path).unwrap();
        assert_eq!(back.tile_list(&def), ["HEALTH", "SHIP"]);
        // A tile a later version dropped is ignored.
        std::fs::write(&path, "tiles = [\"GONE\", \"SPEED\"]\n").unwrap();
        assert_eq!(Layout::load(&path).unwrap().tile_list(&def), ["SPEED"]);
        // Back to the defaults forgets the list.
        l.set_tiles(def.clone(), &def);
        assert_eq!(l, Layout::default());
    }

    #[test]
    fn round_trip_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = Layout::path(dir.path());
        assert_eq!(Layout::load(&path).unwrap(), Layout::default());

        let mut l = Layout::default();
        l.set_panel("controls", PanelState { popped: true, anchor: Anchor::TopLeft, ..PanelState::default() });
        l.set_panel("status", PanelState { popped: true, anchor: Anchor::Bottom, ..PanelState::default() });
        l.set_panel("ship", PanelState { hidden: true, ..PanelState::default() });
        l.set_panel("social", PanelState { collapsed: true, ..PanelState::default() });
        assert_eq!(l.hidden_panels(), vec!["ship".to_owned()]);
        l.unlock_seconds = 10;
        let def = vec!["a".to_owned(), "b".to_owned()];
        l.set_page_buttons("vehicle", vec!["b".into()], &def);
        assert_eq!(l.page_buttons("vehicle", &def), vec!["b".to_owned()]);
        assert_eq!(l.page_buttons("on-foot", &def), def);
        l.save(&path).unwrap();
        let back = Layout::load(&path).unwrap();
        assert_eq!(back, l);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("corner = \"top-left\"") && text.contains("corner = \"bottom\""), "{text}");
        assert!(text.contains("hidden = true") && text.contains("collapsed = true"), "{text}");
        assert!(!text.contains("hidden = false"), "{text}");

        // Back to defaults removes the file.
        l.set_panel("controls", PanelState::default());
        l.set_panel("status", PanelState::default());
        l.set_panel("ship", PanelState::default());
        l.set_panel("social", PanelState::default());
        l.unlock_seconds = DEFAULT_UNLOCK_SECONDS;
        l.set_page_buttons("vehicle", def.clone(), &def);
        assert!(l.panels.is_empty() && l.pages.is_empty());
        l.save(&path).unwrap();
        assert!(!path.exists());

        // Partial files fill in defaults; bad ones are errors.
        std::fs::write(&path, "[panels.flight]\npopped = true\n").unwrap();
        let p = Layout::load(&path).unwrap();
        assert_eq!(p.unlock_seconds, DEFAULT_UNLOCK_SECONDS);
        assert_eq!(p.panel("flight"), PanelState { popped: true, anchor: Anchor::BottomRight, ..PanelState::default() });
        assert!(!p.panel("flight").hidden);
        std::fs::write(&path, "panels = 3").unwrap();
        assert!(Layout::load(&path).is_err());
    }
}
