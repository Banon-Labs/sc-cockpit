//! What goes inside sealed blobs: between two friends (`Direct`) and to a
//! party (`PartyMsg`). The relay never sees these. Free text is limited to
//! the display name (SPEC §8).

use serde::{Deserialize, Serialize};

use crate::{Key, PartyId};
use crate::identity::Public;
use crate::seal::SecretKey;

pub const MAX_NAME_CHARS: usize = 24;

/// Preset messages (this project's own wording). The index is what is sent;
/// the text never travels, so no free text reaches the party (SPEC §8).
pub const PRESETS: &[&str] = &["On my way", "Need help here", "Ready", "Wait for me", "Thanks", "Leaving soon"];

/// Emotes: a fixed list (this project's own wording), sent by index like
/// presets, so no free text travels. Each is shown as "<name> <text>".
pub const EMOTES: &[(&str, &str)] = &[("o7", "salutes o7"), ("wave", "waves"), ("thumbs up", "gives a thumbs up"), ("laugh", "laughs"), ("cheer", "cheers"), ("facepalm", "facepalms")];

/// What a received emote says after the sender's name; `None` for an
/// index this build does not know.
pub fn emote_text(index: u16) -> Option<&'static str> {
    EMOTES.get(usize::from(index)).map(|(_, t)| *t)
}

/// The text of a received preset; `None` for an index this build does not know.
pub fn preset_text(index: u16) -> Option<&'static str> {
    PRESETS.get(usize::from(index)).copied()
}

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
    /// Carries no name: a display name is seen only by accepted friends
    /// (SPEC §8). The requester sends `Name` once accepted.
    FriendRequest,
    FriendAccept { name: String },
    /// A friend's display name: from the requester right after acceptance,
    /// and from anyone after a rename. Taken only from friends.
    Name { name: String },
    FriendDecline,
    Unfriend,
    /// To friends: online or away, and the party we are in (if any) and
    /// whether it is open, so a friend can ask to join it in one step.
    Status { away: Away, party: Option<PartyId>, open: bool },
    /// Expires `expires_s` seconds after it was sent (the receiver counts).
    Invite { party: PartyId, code: Option<String>, expires_s: u32 },
    /// The leader hands a member the party key for an epoch.
    PartyKey { party: PartyId, epoch: u32, key: SecretKey },
    /// To a friend who is in `party`: we are asking the leader to let us in
    /// (by `JoinById`); they may vouch for us. Only from friends.
    AskToJoin { party: PartyId },
    /// From a member to the party's leader: `who` is my friend and asked to
    /// join. The leader may let friends of members skip approval.
    Vouch { party: PartyId, who: Public },
    /// A help request. `party`: the sender's party, so accepting it can ask
    /// to join (SPEC §8: accepting a beacon joins the sender's party).
    Beacon { kind: BeaconKind, party: Option<PartyId> },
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

/// Most squads in one party.
pub const MAX_SQUADS: usize = 8;

/// A named sub-group of a party, set by the leader (SPEC §8). `id` stays
/// the same across renames; squad-only messages name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Squad {
    pub id: u32,
    pub name: String,
    /// Identity keys of the members in it.
    pub members: Vec<Key>,
}

/// Clean squads from the leader (or before the leader sends them): names
/// cleaned like display names, unnamed squads and repeated ids dropped, at
/// most [`MAX_SQUADS`], members limited to `party` and to one squad each
/// (the first that names them).
pub fn clean_squads(squads: Vec<Squad>, party: &[Key]) -> Vec<Squad> {
    let mut ids = Vec::new();
    let mut placed: Vec<Key> = Vec::new();
    let mut out = Vec::new();
    for mut sq in squads {
        sq.name = clean_name(&sq.name);
        if sq.name.is_empty() || ids.contains(&sq.id) || out.len() == MAX_SQUADS {
            continue;
        }
        ids.push(sq.id);
        sq.members.retain(|m| {
            let ok = party.contains(m) && !placed.contains(m);
            if ok {
                placed.push(*m);
            }
            ok
        });
        out.push(sq);
    }
    out
}

/// What can go to the sender's own squad only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Say {
    Preset(u16),
    Emote(u16),
    Beacon { kind: BeaconKind },
}

/// To the whole party, sealed with the party key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PartyMsg {
    Status(MemberStatus),
    /// Index into the built-in preset list.
    Preset(u16),
    Emote(u16),
    Beacon { kind: BeaconKind },
    /// From the leader: every squad and who is in it (the whole list each
    /// time). Taken only from the current leader.
    Squads(Vec<Squad>),
    /// For the sender's squad only. Every member can open it (one party
    /// key); a member outside squad `squad`, or a sender not in it, drops it.
    ToSquad { squad: u32, say: Say },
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
    fn presets_by_index() {
        assert_eq!(preset_text(0), Some("On my way"));
        assert_eq!(preset_text(PRESETS.len() as u16 - 1), Some("Leaving soon"));
        assert_eq!(preset_text(PRESETS.len() as u16), None);
        assert_eq!(preset_text(u16::MAX), None);
    }

    #[test]
    fn emotes_by_index() {
        assert_eq!(emote_text(0), Some("salutes o7"));
        assert_eq!(emote_text(EMOTES.len() as u16), None);
        let m = PartyMsg::Emote(1);
        assert_eq!(postcard::from_bytes::<PartyMsg>(&postcard::to_stdvec(&m).unwrap()).unwrap(), m);
    }

    #[test]
    fn squads_are_cleaned() {
        let (a, b, c) = ([1; 32], [2; 32], [3; 32]);
        let sq = |id, name: &str, members: Vec<Key>| Squad { id, name: name.into(), members };
        let got = clean_squads(
            vec![sq(1, " Al\u{200B}pha ", vec![a, b, b]), sq(2, "\u{202E}", vec![c]), sq(1, "Dup", vec![c]), sq(3, &"B".repeat(40), vec![b, c, [9; 32]])],
            &[a, b, c],
        );
        assert_eq!(got, vec![sq(1, "Alpha", vec![a, b]), sq(3, &"B".repeat(MAX_NAME_CHARS), vec![c])], "one squad per member, names cleaned, strangers out");
        let many: Vec<Squad> = (0..20).map(|i| sq(i, "x", vec![])).collect();
        assert_eq!(clean_squads(many, &[]).len(), MAX_SQUADS);
        let m = PartyMsg::ToSquad { squad: 4, say: Say::Beacon { kind: BeaconKind::Fuel } };
        assert_eq!(postcard::from_bytes::<PartyMsg>(&postcard::to_stdvec(&m).unwrap()).unwrap(), m);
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
