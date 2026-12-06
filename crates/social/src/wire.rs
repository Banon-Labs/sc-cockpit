//! Messages between an install and the relay (`docs/RELAY.md`). One message
//! per WebSocket binary frame, `postcard`-encoded. Blobs are sealed end to end
//! and opaque to the relay.

use serde::{Deserialize, Serialize};

use crate::identity::Public;
use crate::{Key, PartyId};

/// Frames larger than this close the connection.
pub const MAX_FRAME: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello { public: Public, sig: Vec<u8>, visible: bool },
    Lookup { code: String },
    Direct { to: Key, blob: Vec<u8> },
    Watch { identities: Vec<Key> },
    CreateParty { open: bool },
    JoinByCode { code: String },
    /// Ask to join a party known by its id (from a friend's invite, status
    /// or beacon). Works for private parties too; the leader still decides.
    JoinById { party: PartyId },
    Admit { party: PartyId, member: Key },
    Decline { party: PartyId, member: Key },
    Remove { party: PartyId, member: Key, block: bool },
    Leave { party: PartyId },
    SetOpen { party: PartyId, open: bool },
    ToParty { party: PartyId, epoch: u32, blob: Vec<u8> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerMsg {
    Challenge { nonce: [u8; 32] },
    /// `parties`: the parties this identity is still in, held for it since
    /// a disconnect less than two minutes ago. Any other party the client
    /// remembers is gone.
    Welcome { parties: Vec<PartyId> },
    Refused { reason: String },
    Found { public: Public },
    NotFound,
    DirectFrom { from: Public, blob: Vec<u8> },
    Undelivered { to: Key },
    Presence { identity: Key, online: bool },
    PartyCreated { party: PartyId, code: Option<String> },
    JoinPending,
    NoSuchParty,
    JoinRequest { party: PartyId, from: Public },
    Declined { party: PartyId },
    /// Sent to every member after any change; `members` includes the leader.
    /// `offline`: members whose connection dropped; they are removed if not
    /// back within two minutes.
    Members { party: PartyId, leader: Key, members: Vec<Public>, code: Option<String>, offline: Vec<Key> },
    /// This install is no longer in the party (left, removed, or it ended).
    PartyGone { party: PartyId },
    FromParty { party: PartyId, from: Key, epoch: u32, blob: Vec<u8> },
    Limited,
    /// The request was not allowed (e.g. not the leader, not a member).
    Denied,
}

pub fn encode<T: Serialize>(m: &T) -> Vec<u8> {
    postcard::to_stdvec(m).expect("messages serialise")
}

pub fn decode<'a, T: Deserialize<'a>>(b: &'a [u8]) -> Option<T> {
    if b.len() > MAX_FRAME {
        return None;
    }
    postcard::from_bytes(b).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let m = ClientMsg::ToParty { party: [1; 16], epoch: 2, blob: vec![3; 100] };
        assert_eq!(decode::<ClientMsg>(&encode(&m)), Some(m));
        let s = ServerMsg::Challenge { nonce: [5; 32] };
        assert_eq!(decode::<ServerMsg>(&encode(&s)), Some(s));
        assert_eq!(decode::<ClientMsg>(&[0xff, 0xff]), None);
        assert_eq!(decode::<ClientMsg>(&vec![0; MAX_FRAME + 1]), None);
    }
}
