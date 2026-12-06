//! Social settings and the local friends list (SPEC §8). Social is off until
//! the user turns it on; nothing goes to a relay before that.
//!
//! - `$XDG_CONFIG_HOME/sc-cockpit/social.toml`: switches and display name.
//! - `$XDG_DATA_HOME/sc-cockpit/friends.toml`: the friends list (mode 0600).
//! - `$XDG_DATA_HOME/sc-cockpit/identity`: the install seed (see the social crate).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sc_cockpit_social::client::Friend;
use sc_cockpit_social::Key;
use sc_cockpit_social::payload::BeaconKind;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub name: String,
    /// `ws://` or `wss://` address of the relay. Empty until a host exists.
    #[serde(default)]
    pub relay: String,
    #[serde(default)]
    pub hide_location: bool,
    #[serde(default)]
    pub hide_server: bool,
    #[serde(default)]
    pub appear_offline: bool,
    /// The user's own org tag, shown beside their name on this install only.
    #[serde(default)]
    pub org: String,
    /// The notification overlay is on by default (SPEC §8); this turns it off.
    #[serde(default)]
    pub overlay_off: bool,
    /// The screen corner the overlay's toasts appear in.
    #[serde(default)]
    pub overlay_corner: crate::overlay::Corner,
    /// Which beacon categories to receive; all off by default (SPEC §8).
    #[serde(default)]
    pub receive: BeaconReceive,
}

/// Per-category switches for received beacons. Off by default: a beacon
/// that is not wanted is dropped on arrival and never shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeaconReceive {
    #[serde(default)]
    pub medical: bool,
    #[serde(default)]
    pub reinforcements: bool,
    #[serde(default)]
    pub mining: bool,
    #[serde(default)]
    pub fuel: bool,
}

impl BeaconReceive {
    fn slot(&mut self, k: BeaconKind) -> &mut bool {
        match k {
            BeaconKind::Medical => &mut self.medical,
            BeaconKind::Reinforcements => &mut self.reinforcements,
            BeaconKind::Mining => &mut self.mining,
            BeaconKind::Fuel => &mut self.fuel,
        }
    }

    pub fn wants(mut self, k: BeaconKind) -> bool {
        *self.slot(k)
    }

    pub fn toggle(&mut self, k: BeaconKind) {
        let s = self.slot(k);
        *s = !*s;
    }
}

pub fn data_home() -> Option<PathBuf> {
    match std::env::var_os("XDG_DATA_HOME") {
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")),
    }
}

impl SocialSettings {
    pub fn path(config_home: &Path) -> PathBuf {
        config_home.join("sc-cockpit").join("social.toml")
    }

    pub fn load(path: &Path) -> Result<SocialSettings, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SocialSettings::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let text = toml::to_string(self).map_err(|e| e.to_string())?;
        sc_cockpit_core::fsutil::write_atomic(path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// What `friends.toml` holds: the friends list and the local block list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SocialData {
    pub friends: Vec<Friend>,
    /// Identity keys blocked on this install (SPEC §8); never sent anywhere.
    pub blocked: Vec<Key>,
}

#[derive(Default, Serialize, Deserialize)]
struct FriendsFile {
    /// Identity keys, hex.
    #[serde(default)]
    blocked: Vec<String>,
    #[serde(default, rename = "friend")]
    friends: Vec<StoredFriend>,
}

/// Keys as hex so the file stays readable.
#[derive(Serialize, Deserialize)]
struct StoredFriend {
    name: String,
    /// Local org tag; never sent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    org: String,
    identity: String,
    sealing: String,
}

fn hex(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

pub fn friends_path(data_home: &Path) -> PathBuf {
    data_home.join("sc-cockpit").join("friends.toml")
}

pub fn load_friends(path: &Path) -> Result<SocialData, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => parse_friends(&t).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SocialData::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The friends file's text.
pub fn parse_friends(text: &str) -> Result<SocialData, String> {
    let f: FriendsFile = toml::from_str(text).map_err(|e| e.to_string())?;
    Ok(SocialData {
        friends: f
            .friends
            .into_iter()
            .filter_map(|s| Some(Friend { name: s.name, org: sc_cockpit_social::client::clean_org(&s.org), public: sc_cockpit_social::identity::Public { identity: unhex(&s.identity)?, sealing: unhex(&s.sealing)? } }))
            .collect(),
        blocked: f.blocked.iter().filter_map(|h| unhex(h)).collect(),
    })
}

pub fn save_friends(path: &Path, data: &SocialData) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let file = FriendsFile {
        blocked: data.blocked.iter().map(hex).collect(),
        friends: data.friends.iter().map(|f| StoredFriend { name: f.name.clone(), org: f.org.clone(), identity: hex(&f.public.identity), sealing: hex(&f.public.sealing) }).collect(),
    };
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let text = toml::to_string(&file).map_err(|e| e.to_string())?;
    sc_cockpit_core::fsutil::write_atomic(path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_cockpit_social::identity::Identity;

    #[test]
    fn settings_and_friends_round_trip() {
        let dir = std::env::temp_dir().join(format!("sc-cockpit-social-cfg-{}", std::process::id()));
        let sp = SocialSettings::path(&dir);
        assert_eq!(SocialSettings::load(&sp).unwrap(), SocialSettings::default());
        assert!(!SocialSettings::default().enabled, "off until the user turns it on");
        assert!(!SocialSettings::default().overlay_off, "overlay on by default");
        let o = SocialSettings { overlay_off: true, overlay_corner: crate::overlay::Corner::BottomLeft, ..Default::default() };
        o.save(&sp).unwrap();
        assert_eq!(SocialSettings::load(&sp).unwrap(), o);
        assert!(std::fs::read_to_string(&sp).unwrap().contains("overlay_corner = \"bottom-left\""));
        let s = SocialSettings { enabled: true, name: "A".into(), relay: "ws://127.0.0.1:7878".into(), hide_location: true, ..Default::default() };
        s.save(&sp).unwrap();
        assert_eq!(SocialSettings::load(&sp).unwrap(), s);
        // Beacon categories: all off by default, saved per category.
        let all = [BeaconKind::Medical, BeaconKind::Reinforcements, BeaconKind::Mining, BeaconKind::Fuel];
        assert!(all.iter().all(|k| !SocialSettings::default().receive.wants(*k)));
        let mut s2 = s.clone();
        s2.receive.toggle(BeaconKind::Fuel);
        assert!(s2.receive.wants(BeaconKind::Fuel) && !s2.receive.wants(BeaconKind::Medical));
        s2.save(&sp).unwrap();
        assert_eq!(SocialSettings::load(&sp).unwrap(), s2);
        s2.receive.toggle(BeaconKind::Fuel);
        assert!(!s2.receive.wants(BeaconKind::Fuel));
        let fp = friends_path(&dir);
        assert_eq!(load_friends(&fp).unwrap(), SocialData::default());
        let f = SocialData { friends: vec![Friend { name: "Ben".into(), org: "TEST".into(), public: Identity::generate().public() }], blocked: vec![Identity::generate().public().identity] };
        save_friends(&fp, &f).unwrap();
        assert_eq!(load_friends(&fp).unwrap(), f);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&fp).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
