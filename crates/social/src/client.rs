//! The client side of the relay protocol as a state machine, without
//! networking (`docs/RELAY.md`). Feed it the relay's messages and the user's
//! actions; it returns the messages to send and the events for the UI. It
//! owns the pair keys, party keys and epochs.
//!
//! Rules it enforces on what it receives:
//! - From someone who is neither a friend nor in a shared party, only a
//!   friend request is accepted; anything else is dropped.
//! - A party key is accepted only from that party's current leader.
//! - Blobs that do not open are dropped.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::identity::{Identity, Public};
use crate::payload::{BeaconKind, Direct, MemberStatus, PartyMsg, clean_name};
use crate::seal::{self, SecretKey};
use crate::wire::{ClientMsg, ServerMsg};
use crate::{Key, PartyId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Friend {
    pub public: Public,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub struct PartyState {
    pub leader: Option<Key>,
    pub members: Vec<Public>,
    pub code: Option<String>,
    /// Epoch -> key; the newest two are kept.
    keys: BTreeMap<u32, SecretKey>,
    pub statuses: BTreeMap<Key, MemberStatus>,
}

impl PartyState {
    pub fn epoch(&self) -> Option<u32> {
        self.keys.keys().next_back().copied()
    }
    fn add_key(&mut self, epoch: u32, key: SecretKey) {
        self.keys.insert(epoch, key);
        while self.keys.len() > 2 {
            let first = *self.keys.keys().next().expect("non-empty");
            self.keys.remove(&first);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Welcome,
    Refused(String),
    FriendRequest { from: Public, name: String },
    FriendAdded(Friend),
    FriendRemoved(Key),
    FriendDeclined(Key),
    LookupFailed,
    Presence { identity: Key, online: bool },
    FriendStatus { from: Key, status: Direct },
    Invite { from: Key, party: PartyId, code: Option<String>, expires_s: u32 },
    Beacon { from: Key, party: Option<PartyId>, kind: BeaconKind },
    PartyCreated(PartyId),
    JoinPending,
    NoSuchParty,
    JoinRequest { party: PartyId, from: Public },
    Declined(PartyId),
    PartyChanged(PartyId),
    PartyGone(PartyId),
    MemberStatus { party: PartyId, from: Key },
    Preset { party: PartyId, from: Key, index: u16 },
    Emote { party: PartyId, from: Key, index: u16 },
    Undelivered(Key),
    Limited,
    Denied,
}

pub struct Session {
    me: Identity,
    name: String,
    pub friends: BTreeMap<Key, Friend>,
    /// Friend requests received and not yet answered.
    pub requests: BTreeMap<Key, (Public, String)>,
    /// Lookups sent, waiting for `Found`; a request is sent when it comes.
    lookups: usize,
    /// Identities we sent a friend request to.
    asked: BTreeSet<Key>,
    pub parties: BTreeMap<PartyId, PartyState>,
}

type Out = (Vec<ClientMsg>, Vec<Event>);

impl Session {
    pub fn new(me: Identity, name: &str, friends: Vec<Friend>) -> Session {
        Session {
            me,
            name: clean_name(name),
            friends: friends.into_iter().map(|f| (f.public.identity, f)).collect(),
            requests: BTreeMap::new(),
            lookups: 0,
            asked: BTreeSet::new(),
            parties: BTreeMap::new(),
        }
    }

    pub fn public(&self) -> Public {
        self.me.public()
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = clean_name(name);
    }

    pub fn hello(&self, nonce: &[u8; 32], visible: bool) -> ClientMsg {
        ClientMsg::Hello { public: self.me.public(), sig: self.me.sign_hello(nonce), visible }
    }

    pub fn watch(&self) -> ClientMsg {
        ClientMsg::Watch { identities: self.friends.keys().copied().collect() }
    }

    fn direct(&self, to: &Public, d: &Direct) -> Option<ClientMsg> {
        let key = seal::pair_key(&self.me, to)?;
        let aad = seal::direct_aad(&self.me.public().identity, &to.identity);
        Some(ClientMsg::Direct { to: to.identity, blob: seal::seal(&key, &aad, &postcard::to_stdvec(d).ok()?) })
    }

    // ---- user actions ----

    pub fn add_friend(&mut self, code: &str) -> ClientMsg {
        self.lookups += 1;
        ClientMsg::Lookup { code: code.to_owned() }
    }

    pub fn accept_friend(&mut self, who: &Key) -> Out {
        let Some((public, name)) = self.requests.remove(who) else { return (vec![], vec![]) };
        let f = Friend { public, name };
        self.friends.insert(*who, f.clone());
        let mut msgs: Vec<ClientMsg> = self.direct(&public, &Direct::FriendAccept { name: self.name.clone() }).into_iter().collect();
        msgs.push(self.watch());
        (msgs, vec![Event::FriendAdded(f)])
    }

    pub fn decline_friend(&mut self, who: &Key) -> Vec<ClientMsg> {
        self.requests.remove(who).and_then(|(p, _)| self.direct(&p, &Direct::FriendDecline)).into_iter().collect()
    }

    pub fn unfriend(&mut self, who: &Key) -> Out {
        let Some(f) = self.friends.remove(who) else { return (vec![], vec![]) };
        let mut msgs: Vec<ClientMsg> = self.direct(&f.public, &Direct::Unfriend).into_iter().collect();
        msgs.push(self.watch());
        (msgs, vec![Event::FriendRemoved(*who)])
    }

    /// Send a direct payload (status, invite, beacon) to one friend.
    pub fn to_friend(&self, who: &Key, d: &Direct) -> Option<ClientMsg> {
        self.direct(&self.friends.get(who)?.public, d)
    }

    pub fn create_party(&self, open: bool) -> ClientMsg {
        ClientMsg::CreateParty { open }
    }

    pub fn to_party(&self, party: &PartyId, m: &PartyMsg) -> Option<ClientMsg> {
        let p = self.parties.get(party)?;
        let epoch = p.epoch()?;
        let aad = seal::party_aad(party, epoch, &self.me.public().identity);
        Some(ClientMsg::ToParty { party: *party, epoch, blob: seal::seal(&p.keys[&epoch], &aad, &postcard::to_stdvec(m).ok()?) })
    }

    fn is_leader(&self, party: &PartyId) -> bool {
        self.parties.get(party).and_then(|p| p.leader) == Some(self.me.public().identity)
    }

    /// Make the next party key and send it to every other member.
    fn roll_key(&mut self, party: PartyId) -> Vec<ClientMsg> {
        let me = self.me.public().identity;
        let Some(p) = self.parties.get_mut(&party) else { return vec![] };
        let epoch = p.epoch().map_or(1, |e| e + 1);
        let key = SecretKey::random();
        p.add_key(epoch, key.clone());
        let members: Vec<Public> = p.members.iter().filter(|m| m.identity != me).copied().collect();
        members.iter().filter_map(|m| self.direct(m, &Direct::PartyKey { party, epoch, key: key.clone() })).collect()
    }

    // ---- relay messages ----

    pub fn on_server(&mut self, m: ServerMsg) -> Out {
        let me = self.me.public().identity;
        let (mut msgs, mut evs) = (Vec::new(), Vec::new());
        match m {
            ServerMsg::Challenge { .. } => {}
            ServerMsg::Welcome => {
                msgs.push(self.watch());
                evs.push(Event::Welcome);
            }
            ServerMsg::Refused { reason } => evs.push(Event::Refused(reason)),
            ServerMsg::Found { public } => {
                if self.lookups > 0 {
                    self.lookups -= 1;
                    if public.identity != me && !self.friends.contains_key(&public.identity) {
                        self.asked.insert(public.identity);
                        msgs.extend(self.direct(&public, &Direct::FriendRequest { name: self.name.clone() }));
                    }
                }
            }
            ServerMsg::NotFound => {
                self.lookups = self.lookups.saturating_sub(1);
                evs.push(Event::LookupFailed);
            }
            ServerMsg::DirectFrom { from, blob } => {
                let Some(key) = seal::pair_key(&self.me, &from) else { return (msgs, evs) };
                let Some(plain) = seal::open(&key, &seal::direct_aad(&from.identity, &me), &blob) else { return (msgs, evs) };
                let Ok(d) = postcard::from_bytes::<Direct>(&plain) else { return (msgs, evs) };
                let friend = self.friends.contains_key(&from.identity);
                let in_party = self.parties.values().any(|p| p.members.iter().any(|m| m.identity == from.identity));
                match d {
                    Direct::FriendRequest { name } if !friend => {
                        let name = clean_name(&name);
                        self.requests.insert(from.identity, (from, name.clone()));
                        evs.push(Event::FriendRequest { from, name });
                    }
                    Direct::FriendAccept { name } if self.asked.remove(&from.identity) => {
                        let f = Friend { public: from, name: clean_name(&name) };
                        self.friends.insert(from.identity, f.clone());
                        msgs.push(self.watch());
                        evs.push(Event::FriendAdded(f));
                    }
                    Direct::FriendDecline if self.asked.remove(&from.identity) => evs.push(Event::FriendDeclined(from.identity)),
                    Direct::Unfriend if friend => {
                        self.friends.remove(&from.identity);
                        msgs.push(self.watch());
                        evs.push(Event::FriendRemoved(from.identity));
                    }
                    Direct::PartyKey { party, epoch, key } => {
                        if let Some(p) = self.parties.get_mut(&party).filter(|p| p.leader == Some(from.identity)) {
                            p.add_key(epoch, key);
                            evs.push(Event::PartyChanged(party));
                        }
                    }
                    Direct::Beacon { kind } if friend || in_party => evs.push(Event::Beacon { from: from.identity, party: None, kind }),
                    Direct::Invite { party, code, expires_s } if friend => evs.push(Event::Invite { from: from.identity, party, code, expires_s }),
                    d @ (Direct::Status { .. } | Direct::AskToJoin { .. }) if friend => evs.push(Event::FriendStatus { from: from.identity, status: d }),
                    _ => {}
                }
            }
            ServerMsg::Undelivered { to } => evs.push(Event::Undelivered(to)),
            ServerMsg::Presence { identity, online } => evs.push(Event::Presence { identity, online }),
            ServerMsg::PartyCreated { party, code } => {
                let mut p = PartyState { leader: Some(me), members: vec![self.me.public()], code, ..PartyState::default() };
                p.add_key(1, SecretKey::random());
                self.parties.insert(party, p);
                evs.push(Event::PartyCreated(party));
            }
            ServerMsg::JoinPending => evs.push(Event::JoinPending),
            ServerMsg::NoSuchParty => evs.push(Event::NoSuchParty),
            ServerMsg::JoinRequest { party, from } => evs.push(Event::JoinRequest { party, from }),
            ServerMsg::Declined { party } => evs.push(Event::Declined(party)),
            ServerMsg::Members { party, leader, members, code } => {
                let was_leader = self.is_leader(&party);
                let p = self.parties.entry(party).or_default();
                let before: BTreeSet<Key> = p.members.iter().map(|m| m.identity).collect();
                let after: BTreeSet<Key> = members.iter().map(|m| m.identity).collect();
                p.leader = Some(leader);
                p.members = members;
                p.code = code;
                p.statuses.retain(|k, _| after.contains(k));
                let leader_now = leader == me;
                if leader_now && was_leader {
                    if before.difference(&after).next().is_some() {
                        // Someone left or was removed: they must not read what comes next.
                        msgs.extend(self.roll_key(party));
                    } else {
                        let p = &self.parties[&party];
                        if let Some(epoch) = p.epoch() {
                            let key = p.keys[&epoch].clone();
                            let newcomers: Vec<Public> = p.members.iter().filter(|m| !before.contains(&m.identity)).copied().collect();
                            msgs.extend(newcomers.iter().filter_map(|m| self.direct(m, &Direct::PartyKey { party, epoch, key: key.clone() })));
                        }
                    }
                } else if leader_now && self.parties[&party].epoch().is_none() {
                    // Became leader without a key (should not happen): start one.
                    msgs.extend(self.roll_key(party));
                }
                evs.push(Event::PartyChanged(party));
            }
            ServerMsg::PartyGone { party } => {
                self.parties.remove(&party);
                evs.push(Event::PartyGone(party));
            }
            ServerMsg::FromParty { party, from, epoch, blob } => {
                let Some(p) = self.parties.get_mut(&party) else { return (msgs, evs) };
                let Some(key) = p.keys.get(&epoch) else { return (msgs, evs) };
                let Some(plain) = seal::open(key, &seal::party_aad(&party, epoch, &from), &blob) else { return (msgs, evs) };
                match postcard::from_bytes::<PartyMsg>(&plain) {
                    Ok(PartyMsg::Status(mut s)) => {
                        s.name = clean_name(&s.name);
                        p.statuses.insert(from, s);
                        evs.push(Event::MemberStatus { party, from });
                    }
                    Ok(PartyMsg::Preset(index)) => evs.push(Event::Preset { party, from, index }),
                    Ok(PartyMsg::Emote(index)) => evs.push(Event::Emote { party, from, index }),
                    Ok(PartyMsg::Beacon { kind }) => evs.push(Event::Beacon { from, party: Some(party), kind }),
                    Err(_) => {}
                }
            }
            ServerMsg::Limited => evs.push(Event::Limited),
            ServerMsg::Denied => evs.push(Event::Denied),
        }
        (msgs, evs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epochs_keep_two() {
        let mut p = PartyState::default();
        for e in 1..=4 {
            p.add_key(e, SecretKey::random());
        }
        assert_eq!(p.keys.keys().copied().collect::<Vec<_>>(), vec![3, 4]);
        assert_eq!(p.epoch(), Some(4));
    }

    #[test]
    fn strangers_can_only_ask_to_be_friends() {
        let (a, b) = (Identity::generate(), Identity::generate());
        let (ap, bp) = (a.public(), b.public());
        let mut sa = Session::new(a, "A", vec![]);
        let sb = Session::new(b, "B", vec![]);
        let beacon = sb.direct(&ap, &Direct::Beacon { kind: BeaconKind::Fuel }).unwrap();
        let ClientMsg::Direct { blob, .. } = beacon else { panic!() };
        let (_, evs) = sa.on_server(ServerMsg::DirectFrom { from: bp, blob });
        assert!(evs.is_empty(), "beacon from a stranger is dropped");
        let req = sb.direct(&ap, &Direct::FriendRequest { name: "B\u{200B}ob".into() }).unwrap();
        let ClientMsg::Direct { blob, .. } = req else { panic!() };
        let (_, evs) = sa.on_server(ServerMsg::DirectFrom { from: bp, blob });
        assert_eq!(evs, vec![Event::FriendRequest { from: bp, name: "Bob".into() }]);
        // An accept we did not ask for is ignored.
        let acc = sb.direct(&ap, &Direct::FriendAccept { name: "B".into() }).unwrap();
        let ClientMsg::Direct { blob, .. } = acc else { panic!() };
        let mut sa2 = Session::new(Identity::generate(), "x", vec![]);
        assert!(sa2.on_server(ServerMsg::DirectFrom { from: bp, blob }).1.is_empty());
    }
}
