//! What goes inside sealed blobs: between two friends (`Direct`) and to a
//! party (`PartyMsg`). The relay never sees these. Free text is limited to
//! the display name (SPEC §8).

use serde::{Deserialize, Serialize};

use crate::PartyId;
use crate::seal::SecretKey;

pub const MAX_NAME_CHARS: usize = 24;

/// Clean a display name: no control or invisible characters, trimmed, at most
/// [`MAX_NAME_CHARS`] characters.
pub fn clean_name(name: &str) -> String {
    let invisible = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}' | '\u{180E}')
    };
    let s: String = name.chars().filter(|c| !invisible(*c)).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME_CHARS).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BeaconKind {
    Medical,
    Reinforcements,
    Mining,
    Fuel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Away {
    Online,
    Away,
}

/// Between two friends, sealed with their pair key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Direct {
    FriendRequest { name: String },
    FriendAccept { name: String },
    FriendDecline,
    Unfriend,
    Status { away: Away, in_party: bool, joinable: Option<String> },
    /// Expires `expires_s` seconds after it was sent (the receiver counts).
    Invite { party: PartyId, code: Option<String>, expires_s: u32 },
    /// The leader hands a member the party key for an epoch.
    PartyKey { party: PartyId, epoch: u32, key: SecretKey },
    AskToJoin { party: PartyId },
    Beacon { kind: BeaconKind },
}

/// Shared status of a party member. `None` fields are hidden by the member
/// ("hide location", "hide game server") or unknown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemberStatus {
    pub name: String,
    pub ship: Option<String>,
    pub hull: Option<f32>,
    pub shields: Option<bool>,
    pub flight_mode: Option<String>,
    pub speed: Option<f32>,
    pub location: Option<String>,
    pub location_hidden: bool,
    pub star_system: Option<String>,
    pub server: Option<String>,
    pub server_hidden: bool,
    pub away: Option<Away>,
}

/// To the whole party, sealed with the party key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PartyMsg {
    Status(MemberStatus),
    /// Index into the built-in preset list.
    Preset(u16),
    Emote(u16),
    Beacon { kind: BeaconKind },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Ban\u{200B}on \n\t pilot "), "Banon pilot");
        assert_eq!(clean_name("\u{202E}evil"), "evil");
        assert_eq!(clean_name(&"x".repeat(40)).chars().count(), MAX_NAME_CHARS);
        assert_eq!(clean_name("Ünïcødé ok"), "Ünïcødé ok");
    }

    #[test]
    fn payloads_round_trip() {
        let d = Direct::PartyKey { party: [1; 16], epoch: 2, key: SecretKey([3; 32]) };
        let b = postcard::to_stdvec(&d).unwrap();
        assert_eq!(postcard::from_bytes::<Direct>(&b).unwrap(), d);
        let p = PartyMsg::Status(MemberStatus { name: "a".into(), location_hidden: true, ..Default::default() });
        assert_eq!(postcard::from_bytes::<PartyMsg>(&postcard::to_stdvec(&p).unwrap()).unwrap(), p);
    }
}
