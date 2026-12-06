//! The dashboard's own layout settings (SPEC §6): which panels are popped out
//! and to which corner, hidden or collapsed, and how long the click lock stays
//! open. Stored as TOML
//! in `$XDG_CONFIG_HOME/sc-cockpit/layout.toml`; a missing file means defaults.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomRight, Corner::BottomLeft];

    /// The next corner clockwise.
    pub fn next(self) -> Corner {
        let i = Self::ALL.iter().position(|c| *c == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }
    pub fn left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }
    pub fn name(self) -> &'static str {
        match self {
            Corner::TopLeft => "top left",
            Corner::TopRight => "top right",
            Corner::BottomLeft => "bottom left",
            Corner::BottomRight => "bottom right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PanelState {
    #[serde(default)]
    pub popped: bool,
    #[serde(default)]
    pub corner: Corner,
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
}

fn default_unlock() -> u32 {
    DEFAULT_UNLOCK_SECONDS
}

impl Default for Layout {
    fn default() -> Self {
        Layout { unlock_seconds: DEFAULT_UNLOCK_SECONDS, panels: BTreeMap::new(), pages: BTreeMap::new() }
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
    fn corners_cycle() {
        let mut c = Corner::TopLeft;
        let mut seen = vec![c];
        for _ in 0..3 {
            c = c.next();
            seen.push(c);
        }
        assert_eq!(c.next(), Corner::TopLeft);
        seen.sort_by_key(|c| c.name());
        seen.dedup();
        assert_eq!(seen.len(), 4);
        assert!(Corner::TopRight.top() && !Corner::TopRight.left());
    }

    #[test]
    fn round_trip_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = Layout::path(dir.path());
        assert_eq!(Layout::load(&path).unwrap(), Layout::default());

        let mut l = Layout::default();
        l.set_panel("controls", PanelState { popped: true, corner: Corner::TopLeft, ..PanelState::default() });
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
        assert!(text.contains("top-left"));
        assert!(text.contains("hidden = true") && text.contains("collapsed = true"), "{text}");
        assert!(!text.contains("hidden = false"), "{text}");

        // Back to defaults removes the file.
        l.set_panel("controls", PanelState::default());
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
        assert_eq!(p.panel("flight"), PanelState { popped: true, corner: Corner::BottomRight, ..PanelState::default() });
        assert!(!p.panel("flight").hidden);
        std::fs::write(&path, "panels = 3").unwrap();
        assert!(Layout::load(&path).is_err());
    }
}
