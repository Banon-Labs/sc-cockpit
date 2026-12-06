//! Named telemetry values: a map from this project's own names to field paths.
//!
//! The meanings live in data, not code, so newly mapped fields only add lines
//! to a TOML file. The built-in map (`fields.toml` next to this module) holds
//! only rows that `SOURCES.md` records from runtime captures; each entry says
//! how sure that row is.
//!
//! Proto3 leaves zero values out, so an absent path reads as false, zero or
//! empty (see `SOURCES.md`, "Telemetry stream: message layout").

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::wire::Leaf;

pub const BUILTIN: &str = include_str!("fields.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Non-zero varint = true; absent = false.
    Bool,
    /// Unsigned integer; absent = 0.
    Count,
    /// float32 (fixed32 on the wire); absent = 0.0.
    Float,
    /// Text; absent = "".
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Tied to a change in a runtime capture.
    Verified,
    /// Seen in captures, meaning from value or community naming only.
    Observed,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FieldDef {
    pub path: String,
    pub kind: Kind,
    pub confidence: Confidence,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct FieldMap {
    #[serde(default)]
    pub fields: BTreeMap<String, FieldDef>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Count(u64),
    Float(f32),
    Text(String),
}

#[derive(Debug, thiserror::Error)]
pub enum FieldMapError {
    #[error("field map: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("field {name}: path {path:?} is not a dotted list of field numbers")]
    BadPath { name: String, path: String },
}

impl FieldMap {
    pub fn builtin() -> Self {
        Self::parse(BUILTIN).expect("built-in field map is valid")
    }

    pub fn parse(text: &str) -> Result<Self, FieldMapError> {
        let map: FieldMap = toml::from_str(text)?;
        for (name, def) in &map.fields {
            let ok = !def.path.is_empty()
                && def.path.split('.').all(|seg| {
                    let num = seg.split('[').next().unwrap_or("");
                    !num.is_empty() && num.bytes().all(|c| c.is_ascii_digit())
                });
            if !ok {
                return Err(FieldMapError::BadPath { name: name.clone(), path: def.path.clone() });
            }
        }
        Ok(map)
    }

    /// The built-in map with `overlay`'s entries added or replacing.
    pub fn with_overlay(mut self, overlay: FieldMap) -> Self {
        self.fields.extend(overlay.fields);
        self
    }

    /// Read one named value from a flattened frame. `None` when the name is
    /// unknown or the leaf at the path has a different type than the map says
    /// (a mismatch is not papered over as a default).
    pub fn get(&self, frame: &BTreeMap<String, Leaf>, name: &str) -> Option<Value> {
        let def = self.fields.get(name)?;
        let leaf = frame.get(&def.path);
        Some(match (def.kind, leaf) {
            (Kind::Bool, None) => Value::Bool(false),
            (Kind::Bool, Some(Leaf::Varint(v))) => Value::Bool(*v != 0),
            (Kind::Count, None) => Value::Count(0),
            (Kind::Count, Some(Leaf::Varint(v))) => Value::Count(*v),
            (Kind::Float, None) => Value::Float(0.0),
            (Kind::Float, Some(Leaf::Fixed32(u))) => Value::Float(f32::from_bits(*u)),
            (Kind::Text, None | Some(Leaf::Empty)) => Value::Text(String::new()),
            (Kind::Text, Some(Leaf::Text(t))) => Value::Text(t.clone()),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{Writer, flatten};

    #[test]
    fn builtin_parses_and_reads_a_frame() {
        let map = FieldMap::builtin();
        let mut w = Writer::new();
        w.message(3, |v| {
            v.message(2, |s| {
                s.text(1, "DRAK_Clipper_1");
                s.varint(5, 1);
            });
        });
        let f = flatten(&w.buf).unwrap();
        assert_eq!(map.get(&f, "vehicle_name"), Some(Value::Text("DRAK_Clipper_1".into())));
        assert_eq!(map.get(&f, "lights_on"), Some(Value::Bool(true)));
        assert_eq!(map.get(&f, "coupled_enabled"), Some(Value::Bool(false)));
        assert_eq!(map.get(&f, "no_such_name"), None);
    }

    #[test]
    fn type_mismatch_is_none_and_bad_paths_are_refused() {
        let map = FieldMap::parse("[fields.x]\npath = \"1\"\nkind = \"float\"\nconfidence = \"observed\"\n").unwrap();
        let mut w = Writer::new();
        w.varint(1, 3);
        assert_eq!(map.get(&flatten(&w.buf).unwrap(), "x"), None);
        assert!(FieldMap::parse("[fields.x]\npath = \"a.b\"\nkind = \"bool\"\nconfidence = \"observed\"\n").is_err());
    }

    #[test]
    fn overlay_adds_and_replaces() {
        let extra = FieldMap::parse("[fields.lights_on]\npath = \"9\"\nkind = \"bool\"\nconfidence = \"observed\"\n").unwrap();
        let m = FieldMap::builtin().with_overlay(extra);
        assert_eq!(m.fields["lights_on"].path, "9");
        assert!(m.fields.contains_key("vehicle_name"));
    }
}
