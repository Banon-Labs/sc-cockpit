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
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::identity::{Identity, Public};
use crate::payload::{Away, BeaconKind, Direct, MemberStatus, PartyMsg, Say, Squad, clean_name, clean_squads};
use crate::seal::{self, SecretKey};
use crate::wire::{ClientMsg, ServerMsg};
use crate::{Key, PartyId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Friend {
    pub public: Public,
    pub name: String,
    /// An "org" tag the user gave this friend on this install. Local only:
    /// never sent, not verified (SPEC §8). Empty when none.
    #[serde(default)]
    pub org: String,
}

/// Longest org tag, in characters.
pub const MAX_ORG_CHARS: usize = 10;

/// Clean an org tag like a name (no control or invisible characters),
/// upper-cased, at most [`MAX_ORG_CHARS`] characters.
pub fn clean_org(org: &str) -> String {
    clean_name(org).to_uppercase().chars().take(MAX_ORG_CHARS).collect()
}

#[derive(Debug, Clone, Default)]
pub struct PartyState {
    pub leader: Option<Key>,
    pub members: Vec<Public>,
    pub code: Option<String>,
    /// Epoch -> key; the newest two are kept.
    keys: BTreeMap<u32, SecretKey>,
    pub statuses: BTreeMap<Key, MemberStatus>,
    /// Members the relay has lost contact with; removed after two minutes.
    pub offline: BTreeSet<Key>,
    /// Leader's option: friends of members join without approval. Off by
    /// default; kept by the leader's app only.
    pub friends_skip: bool,
    /// Named squads set by the leader (SPEC §8), in the leader's order. A
    /// member is in at most one; anyone may be in none.
    pub squads: Vec<Squad>,
    /// Squads were ever set in this party: the leader then re-sends them to
    /// newcomers and after a removal.
    squads_shared: bool,
}

/// A join request waiting for the leader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinReq {
    pub party: PartyId,
    pub from: Public,
    /// The member (possibly the leader) whose friend this is, if any.
    pub friend_of: Option<Key>,
    pub until: Instant,
}

impl PartyState {
    pub fn epoch(&self) -> Option<u32> {
        self.keys.keys().next_back().copied()
    }
    /// The squad `who` is in, if any.
    pub fn squad_of(&self, who: &Key) -> Option<&Squad> {
        self.squads.iter().find(|s| s.members.contains(who))
    }

    /// The members as a party list shows them to `me`: my squad first, then
    /// the other squads in the leader's order, then the members in no squad
    /// (`None`, always last). Every squad is listed, even an empty one;
    /// within a group, members keep the party's order.
    pub fn grouped(&self, me: &Key) -> Vec<(Option<&Squad>, Vec<Public>)> {
        let mine = self.squad_of(me).map(|s| s.id);
        let mut order: Vec<&Squad> = self.squads.iter().collect();
        order.sort_by_key(|s| Some(s.id) != mine);
        let mut out: Vec<(Option<&Squad>, Vec<Public>)> = order.into_iter().map(|s| (Some(s), self.members.iter().filter(|m| s.members.contains(&m.identity)).copied().collect())).collect();
        out.push((None, self.members.iter().filter(|m| self.squad_of(&m.identity).is_none()).copied().collect()));
        out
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
    /// Someone asks to be friends; their name comes only after accepting.
    FriendRequest { from: Public },
    /// A friend's display name arrived or changed.
    FriendRenamed(Key),
    FriendAdded(Friend),
    FriendRemoved(Key),
    FriendDeclined(Key),
    LookupFailed,
    /// The code belongs to someone this install blocked; nothing was sent.
    LookupBlocked,
    Presence { identity: Key, online: bool },
    /// A friend's status changed (see `Session::friend_status`).
    FriendStatus { from: Key },
    /// A friend asks to join our party (`Direct::AskToJoin`).
    AskToJoin { from: Key, party: PartyId },
    Invite { from: Key, party: PartyId, code: Option<String>, expires_s: u32 },
    /// `party`: the sender's party (the one it came through, for a party beacon).
    /// `squad`: sent to the sender's squad (ours) only.
    Beacon { from: Key, party: Option<PartyId>, kind: BeaconKind, squad: bool },
    PartyCreated(PartyId),
    JoinPending,
    NoSuchParty,
    /// `friend_of`: the member who vouched (a friend of theirs), if any.
    JoinRequest { party: PartyId, from: Public, friend_of: Option<Key> },
    Declined(PartyId),
    PartyChanged(PartyId),
    PartyGone(PartyId),
    MemberStatus { party: PartyId, from: Key },
    /// `squad`: sent to the sender's squad (ours) only.
    Preset { party: PartyId, from: Key, index: u16, squad: bool },
    Emote { party: PartyId, from: Key, index: u16, squad: bool },
    /// The leader changed the squads.
    Squads(PartyId),
    Undelivered(Key),
    Limited,
    Denied,
}

/// What a friend last told us about themselves (`Direct::Status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FriendStatus {
    pub away: Away,
    pub party: Option<PartyId>,
    pub open: bool,
}

/// Longest an invite is honoured, whatever the sender asked for (SPEC §8:
/// invites expire if unanswered).
pub const INVITE_SECS: u32 = 600;

/// A party invite received from a friend, waiting for an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteIn {
    pub from: Key,
    pub party: PartyId,
    pub code: Option<String>,
    pub until: Instant,
}

pub struct Session {
    me: Identity,
    name: String,
    /// The clock, set by [`Session::tick`]; expiry is measured against it.
    now: Instant,
    /// Invites received, oldest first.
    pub invites: Vec<InviteIn>,
    /// As leader: friends invited to a party, admitted without asking again
    /// until the invite expires (the invite was the leader's approval).
    offered: BTreeMap<(PartyId, Key), Instant>,
    /// As leader: join requests waiting for an answer, oldest first.
    pub join_requests: Vec<JoinReq>,
    /// As leader: (party, who) -> (the member who vouched, until).
    vouches: BTreeMap<(PartyId, Key), (Key, Instant)>,
    /// Blocked locally (SPEC §8): nothing from them is shown, no friendship,
    /// and as leader their join requests are declined unseen.
    pub blocked: BTreeSet<Key>,
    /// Friends' last `Status`, while they are online.
    pub friend_status: BTreeMap<Key, FriendStatus>,
    pub friends: BTreeMap<Key, Friend>,
    /// Friend requests received and not yet answered.
    pub requests: BTreeMap<Key, Public>,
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
            now: Instant::now(),
            invites: Vec::new(),
            offered: BTreeMap::new(),
            join_requests: Vec::new(),
            vouches: BTreeMap::new(),
            blocked: BTreeSet::new(),
            friend_status: BTreeMap::new(),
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
        let Some(public) = self.requests.remove(who) else { return (vec![], vec![]) };
        let f = Friend { public, name: String::new(), org: String::new() };
        self.friends.insert(*who, f.clone());
        let mut msgs: Vec<ClientMsg> = self.direct(&public, &Direct::FriendAccept { name: self.name.clone() }).into_iter().collect();
        msgs.push(self.watch());
        (msgs, vec![Event::FriendAdded(f)])
    }

    pub fn decline_friend(&mut self, who: &Key) -> Vec<ClientMsg> {
        self.requests.remove(who).and_then(|p| self.direct(&p, &Direct::FriendDecline)).into_iter().collect()
    }

    pub fn unfriend(&mut self, who: &Key) -> Out {
        let Some(f) = self.friends.remove(who) else { return (vec![], vec![]) };
        let mut msgs: Vec<ClientMsg> = self.direct(&f.public, &Direct::Unfriend).into_iter().collect();
        msgs.push(self.watch());
        (msgs, vec![Event::FriendRemoved(*who)])
    }

    /// Block someone locally: hidden from now on, and the friendship (if
    /// any) is dropped on both sides.
    pub fn block(&mut self, who: &Key) -> Out {
        if *who == self.me.public().identity {
            return (vec![], vec![]);
        }
        let (msgs, evs) = self.unfriend(who);
        self.blocked.insert(*who);
        self.requests.remove(who);
        self.asked.remove(who);
        self.invites.retain(|i| i.from != *who);
        self.offered.retain(|(_, k), _| k != who);
        self.join_requests.retain(|j| j.from.identity != *who);
        self.vouches.retain(|(_, k), _| k != who);
        for p in self.parties.values_mut() {
            p.statuses.remove(who);
        }
        (msgs, evs)
    }

    /// Set (or with an empty text, clear) a friend's local org tag. Nothing
    /// is sent. False when `who` is not a friend.
    pub fn set_org(&mut self, who: &Key, org: &str) -> bool {
        match self.friends.get_mut(who) {
            Some(f) => {
                f.org = clean_org(org);
                true
            }
            None => false,
        }
    }

    pub fn unblock(&mut self, who: &Key) {
        self.blocked.remove(who);
    }

    /// Our status for friends: away or not, and the party we are in (the
    /// first one, preferring one we lead) and whether it is open.
    pub fn my_status(&self, away: Away) -> Direct {
        let pick = self.my_party();
        Direct::Status { away, party: pick.map(|(p, _)| p), open: pick.is_some_and(|(_, open)| open) }
    }

    /// The party we show friends (the first we lead, else the first) and whether it is open.
    fn my_party(&self) -> Option<(PartyId, bool)> {
        let me = self.me.public().identity;
        let pick = self.parties.iter().find(|(_, p)| p.leader == Some(me)).or_else(|| self.parties.iter().next());
        pick.map(|(id, p)| (*id, p.code.is_some()))
    }

    /// Join a friend's open party in one step: a join request by its id (the
    /// leader still approves, SPEC §8). Nothing when the friend is in no
    /// open party or we are already in it.
    pub fn join_friend(&self, who: &Key) -> Vec<ClientMsg> {
        match self.friend_status.get(who) {
            Some(FriendStatus { party: Some(p), .. }) => self.ask_to_join(who, p),
            _ => vec![],
        }
    }

    /// Ask to join `party`, which friend `via` is in (their open or private
    /// party, or the party a beacon of theirs named): a join request by id
    /// for the leader to approve, and `AskToJoin` to the friend so they can
    /// vouch for us. Nothing if `via` is not a friend or we are already in.
    pub fn ask_to_join(&self, via: &Key, party: &PartyId) -> Vec<ClientMsg> {
        if !self.friends.contains_key(via) || self.parties.contains_key(party) {
            return vec![];
        }
        let mut out = vec![ClientMsg::JoinById { party: *party }];
        out.extend(self.to_friend(via, &Direct::AskToJoin { party: *party }));
        out
    }

    /// A beacon for friends: kind, and our party so accepting can join it.
    pub fn beacon(&self, kind: BeaconKind) -> Direct {
        Direct::Beacon { kind, party: self.my_party().map(|(p, _)| p) }
    }

    /// Our display name for a friend (sent when they come online, so a
    /// rename reaches them). `None` for someone who is not a friend.
    pub fn name_to(&self, who: &Key) -> Option<ClientMsg> {
        self.to_friend(who, &Direct::Name { name: self.name.clone() })
    }

    /// Send a direct payload (status, invite, beacon) to one friend.
    pub fn to_friend(&self, who: &Key, d: &Direct) -> Option<ClientMsg> {
        self.direct(&self.friends.get(who)?.public, d)
    }

    /// As leader: who vouches for `who` joining `party`. Our own friends
    /// count (the leader is a member); otherwise a current member's vouch.
    fn voucher(&self, party: &PartyId, who: &Key) -> Option<Key> {
        if self.friends.contains_key(who) {
            return Some(self.me.public().identity);
        }
        let members = &self.parties.get(party)?.members;
        self.vouches.get(&(*party, *who)).filter(|(m, until)| *until > self.now && members.iter().any(|x| x.identity == *m)).map(|(m, _)| *m)
    }

    /// Record a vouch; admit a waiting request if the party lets friends of
    /// members skip approval, else mark the request with who vouched.
    fn vouched(&mut self, party: PartyId, who: Key, by: Key) -> Option<ClientMsg> {
        self.vouches.insert((party, who), (by, self.now + Duration::from_secs(INVITE_SECS.into())));
        let skip = self.parties.get(&party).is_some_and(|p| p.friends_skip);
        let pos = self.join_requests.iter().position(|j| j.party == party && j.from.identity == who)?;
        if skip {
            self.join_requests.remove(pos);
            Some(ClientMsg::Admit { party, member: who })
        } else {
            self.join_requests[pos].friend_of = Some(by);
            None
        }
    }

    /// As leader: let friends of members skip approval, or not (off by
    /// default). Turning it on admits vouched requests already waiting.
    pub fn set_friends_skip(&mut self, party: &PartyId, on: bool) -> Vec<ClientMsg> {
        if !self.is_leader(party) {
            return vec![];
        }
        if let Some(p) = self.parties.get_mut(party) {
            p.friends_skip = on;
        }
        if !on {
            return vec![];
        }
        let ready: Vec<Key> = self.join_requests.iter().filter(|j| j.party == *party && self.voucher(party, &j.from.identity).is_some()).map(|j| j.from.identity).collect();
        self.join_requests.retain(|j| !(j.party == *party && ready.contains(&j.from.identity)));
        ready.into_iter().map(|member| ClientMsg::Admit { party: *party, member }).collect()
    }

    /// As leader: admit or decline a waiting join request.
    pub fn answer_join(&mut self, party: &PartyId, who: &Key, admit: bool) -> ClientMsg {
        self.join_requests.retain(|j| !(j.party == *party && j.from.identity == *who));
        if admit { ClientMsg::Admit { party: *party, member: *who } } else { ClientMsg::Decline { party: *party, member: *who } }
    }

    /// Advance the clock and drop what expired. Returns true when something
    /// shown to the user went away.
    pub fn tick(&mut self, now: Instant) -> bool {
        self.now = now;
        let before = self.invites.len();
        self.invites.retain(|i| i.until > now);
        self.offered.retain(|_, until| *until > now);
        self.vouches.retain(|_, (_, until)| *until > now);
        let joins = self.join_requests.len();
        self.join_requests.retain(|j| j.until > now);
        self.invites.len() != before || self.join_requests.len() != joins
    }

    /// Invite a friend to a party. In a private party only the leader may
    /// invite (SPEC §8). The leader's invite is its approval: the friend is
    /// admitted on arrival until the invite expires.
    pub fn invite(&mut self, friend: &Key, party: &PartyId) -> Vec<ClientMsg> {
        let Some(p) = self.parties.get(party) else { return vec![] };
        let lead = self.is_leader(party);
        if p.code.is_none() && !lead {
            return vec![];
        }
        let code = p.code.clone();
        let Some(m) = self.to_friend(friend, &Direct::Invite { party: *party, code, expires_s: INVITE_SECS }) else { return vec![] };
        if lead {
            self.offered.insert((*party, *friend), self.now + Duration::from_secs(INVITE_SECS.into()));
        }
        vec![m]
    }

    /// Accept a received invite: ask the relay to join that party. Nothing if
    /// it expired or was never received.
    pub fn accept_invite(&mut self, from: &Key, party: &PartyId) -> Option<ClientMsg> {
        let pos = self.invites.iter().position(|i| i.from == *from && i.party == *party && i.until > self.now)?;
        self.invites.remove(pos);
        Some(ClientMsg::JoinById { party: *party })
    }

    pub fn decline_invite(&mut self, from: &Key, party: &PartyId) {
        self.invites.retain(|i| !(i.from == *from && i.party == *party));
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

    /// Our squad in `party`, if we are in one.
    pub fn my_squad(&self, party: &PartyId) -> Option<&Squad> {
        self.parties.get(party)?.squad_of(&self.me.public().identity)
    }

    /// A preset, emote or beacon for our own squad only. `None` when we are
    /// in no squad. It is sealed with the party key like any party message;
    /// members outside the squad drop it.
    pub fn to_squad(&self, party: &PartyId, say: Say) -> Option<ClientMsg> {
        let squad = self.my_squad(party)?.id;
        self.to_party(party, &PartyMsg::ToSquad { squad, say })
    }

    /// As leader: a new squad named `name` (cleaned like a display name).
    /// Returns the squad list for the party; nothing when not the leader,
    /// the name is empty, or the party has [`crate::payload::MAX_SQUADS`].
    pub fn create_squad(&mut self, party: &PartyId, name: &str) -> Vec<ClientMsg> {
        let name = clean_name(name);
        if name.is_empty() {
            return vec![];
        }
        self.edit_squads(party, |sq| {
            let id = sq.iter().map(|s| s.id).max().map_or(1, |m| m.saturating_add(1));
            sq.push(Squad { id, name, members: vec![] });
        })
    }

    /// As leader: rename squad `id`. An empty name changes nothing.
    pub fn rename_squad(&mut self, party: &PartyId, id: u32, name: &str) -> Vec<ClientMsg> {
        let name = clean_name(name);
        if name.is_empty() {
            return vec![];
        }
        self.edit_squads(party, |sq| sq.iter_mut().filter(|s| s.id == id).for_each(|s| s.name = name.clone()))
    }

    /// As leader: remove squad `id`; its members are then in no squad.
    pub fn remove_squad(&mut self, party: &PartyId, id: u32) -> Vec<ClientMsg> {
        self.edit_squads(party, |sq| sq.retain(|s| s.id != id))
    }

    /// As leader: put `member` in squad `id`, or in none with `None`. A
    /// member is in at most one squad, so this takes them out of any other.
    pub fn assign_squad(&mut self, party: &PartyId, member: &Key, id: Option<u32>) -> Vec<ClientMsg> {
        self.edit_squads(party, |sq| {
            for s in sq.iter_mut() {
                s.members.retain(|m| m != member);
                if Some(s.id) == id {
                    s.members.push(*member);
                }
            }
        })
    }

    /// As leader: apply `edit` to the squads, clean the result, and send
    /// the whole list to the party when it changed.
    fn edit_squads(&mut self, party: &PartyId, edit: impl FnOnce(&mut Vec<Squad>)) -> Vec<ClientMsg> {
        if !self.is_leader(party) {
            return vec![];
        }
        let Some(p) = self.parties.get_mut(party) else { return vec![] };
        let mut sq = p.squads.clone();
        edit(&mut sq);
        let members: Vec<Key> = p.members.iter().map(|m| m.identity).collect();
        let sq = clean_squads(sq, &members);
        if sq == p.squads {
            return vec![];
        }
        p.squads = sq;
        p.squads_shared = true;
        self.send_squads(party)
    }

    /// The squad list to the party (sealed, on the newest epoch).
    fn send_squads(&self, party: &PartyId) -> Vec<ClientMsg> {
        let Some(p) = self.parties.get(party) else { return vec![] };
        self.to_party(party, &PartyMsg::Squads(p.squads.clone())).into_iter().collect()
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
            ServerMsg::Welcome { parties } => {
                // Parties held for us across a reconnect stay (keys and all);
                // the relay has let go of any other.
                let gone: Vec<PartyId> = self.parties.keys().filter(|p| !parties.contains(p)).copied().collect();
                for p in gone {
                    self.parties.remove(&p);
                    evs.push(Event::PartyGone(p));
                }
                msgs.push(self.watch());
                evs.push(Event::Welcome);
            }
            ServerMsg::Refused { reason } => evs.push(Event::Refused(reason)),
            ServerMsg::Found { public } => {
                if self.lookups > 0 {
                    self.lookups -= 1;
                    if self.blocked.contains(&public.identity) {
                        evs.push(Event::LookupBlocked);
                    } else if public.identity != me && !self.friends.contains_key(&public.identity) {
                        self.asked.insert(public.identity);
                        msgs.extend(self.direct(&public, &Direct::FriendRequest));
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
                // Blocked: nothing shown. A party key from a blocked leader is
                // still taken, or the rest of the party could not be read.
                if self.blocked.contains(&from.identity) && !matches!(d, Direct::PartyKey { .. }) {
                    return (msgs, evs);
                }
                let friend = self.friends.contains_key(&from.identity);
                let in_party = self.parties.values().any(|p| p.members.iter().any(|m| m.identity == from.identity));
                match d {
                    Direct::FriendRequest if !friend => {
                        self.requests.insert(from.identity, from);
                        evs.push(Event::FriendRequest { from });
                    }
                    Direct::FriendAccept { name } if self.asked.remove(&from.identity) => {
                        let f = Friend { public: from, name: clean_name(&name), org: String::new() };
                        self.friends.insert(from.identity, f.clone());
                        // Now a friend: they may see our name.
                        msgs.extend(self.direct(&from, &Direct::Name { name: self.name.clone() }));
                        msgs.push(self.watch());
                        evs.push(Event::FriendAdded(f));
                    }
                    Direct::Name { name } if friend => {
                        let name = clean_name(&name);
                        if let Some(f) = self.friends.get_mut(&from.identity).filter(|f| f.name != name) {
                            f.name = name;
                            evs.push(Event::FriendRenamed(from.identity));
                        }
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
                    Direct::Beacon { kind, party } if friend || in_party => evs.push(Event::Beacon { from: from.identity, party, kind, squad: false }),
                    Direct::AskToJoin { party } if friend && self.parties.contains_key(&party) => {
                        // A friend of ours asks to join a party we are in: we vouch for them.
                        if self.is_leader(&party) {
                            msgs.extend(self.vouched(party, from.identity, me));
                        } else if let Some(leader) = self.parties[&party].leader.and_then(|l| self.parties[&party].members.iter().find(|m| m.identity == l).copied()) {
                            msgs.extend(self.direct(&leader, &Direct::Vouch { party, who: from }));
                        }
                        evs.push(Event::AskToJoin { from: from.identity, party });
                    }
                    Direct::Vouch { party, who } if self.is_leader(&party) && who.identity != from.identity && self.parties[&party].members.iter().any(|m| m.identity == from.identity) => {
                        msgs.extend(self.vouched(party, who.identity, from.identity));
                    }
                    Direct::Invite { party, code, expires_s } if friend && !self.parties.contains_key(&party) => {
                        let secs = expires_s.min(INVITE_SECS);
                        self.invites.retain(|i| !(i.from == from.identity && i.party == party));
                        self.invites.push(InviteIn { from: from.identity, party, code: code.clone(), until: self.now + Duration::from_secs(secs.into()) });
                        evs.push(Event::Invite { from: from.identity, party, code, expires_s: secs });
                    }
                    Direct::Status { away, party, open } if friend => {
                        let st = FriendStatus { away, party, open };
                        if self.friend_status.insert(from.identity, st) != Some(st) {
                            evs.push(Event::FriendStatus { from: from.identity });
                        }
                    }
                    _ => {}
                }
            }
            ServerMsg::Undelivered { to } => evs.push(Event::Undelivered(to)),
            ServerMsg::Presence { identity, online } if !self.blocked.contains(&identity) => {
                if !online {
                    self.friend_status.remove(&identity);
                }
                evs.push(Event::Presence { identity, online });
            }
            ServerMsg::Presence { .. } => {}
            ServerMsg::PartyCreated { party, code } => {
                let mut p = PartyState { leader: Some(me), members: vec![self.me.public()], code, ..PartyState::default() };
                p.add_key(1, SecretKey::random());
                self.parties.insert(party, p);
                evs.push(Event::PartyCreated(party));
            }
            ServerMsg::JoinPending => evs.push(Event::JoinPending),
            ServerMsg::NoSuchParty => evs.push(Event::NoSuchParty),
            ServerMsg::JoinRequest { party, from } => {
                if self.blocked.contains(&from.identity) {
                    msgs.push(ClientMsg::Decline { party, member: from.identity });
                } else if self.is_leader(&party) && self.offered.get(&(party, from.identity)).is_some_and(|until| *until > self.now) {
                    // Invited by us: the invite was the approval.
                    self.offered.remove(&(party, from.identity));
                    msgs.push(ClientMsg::Admit { party, member: from.identity });
                } else {
                    let friend_of = self.voucher(&party, &from.identity);
                    if self.is_leader(&party) && friend_of.is_some() && self.parties.get(&party).is_some_and(|p| p.friends_skip) {
                        // The leader let friends of members skip approval.
                        msgs.push(ClientMsg::Admit { party, member: from.identity });
                    } else {
                        self.join_requests.retain(|j| !(j.party == party && j.from.identity == from.identity));
                        self.join_requests.push(JoinReq { party, from, friend_of, until: self.now + Duration::from_secs(INVITE_SECS.into()) });
                        evs.push(Event::JoinRequest { party, from, friend_of });
                    }
                }
            }
            ServerMsg::Declined { party } => evs.push(Event::Declined(party)),
            ServerMsg::Members { party, leader, members, code, offline } => {
                let was_leader = self.is_leader(&party);
                let p = self.parties.entry(party).or_default();
                let before: BTreeSet<Key> = p.members.iter().map(|m| m.identity).collect();
                let after: BTreeSet<Key> = members.iter().map(|m| m.identity).collect();
                let offline: BTreeSet<Key> = offline.into_iter().collect();
                // Back in contact: they may have missed a key roll while away.
                let returned: BTreeSet<Key> = p.offline.difference(&offline).filter(|k| after.contains(*k)).copied().collect();
                p.leader = Some(leader);
                p.members = members;
                p.code = code;
                p.offline = offline;
                p.statuses.retain(|k, _| after.contains(k));
                // Whoever left or was removed leaves their squad too.
                for sq in &mut p.squads {
                    sq.members.retain(|k| after.contains(k));
                }
                // Admitted (by us or by whoever leads now): no longer waiting.
                self.join_requests.retain(|j| !(j.party == party && after.contains(&j.from.identity)));
                let leader_now = leader == me;
                if leader_now && was_leader {
                    if before.difference(&after).next().is_some() {
                        // Someone left or was removed: they must not read what comes next.
                        msgs.extend(self.roll_key(party));
                        if self.parties[&party].squads_shared {
                            msgs.extend(self.send_squads(&party));
                        }
                    } else {
                        let p = &self.parties[&party];
                        if let Some(epoch) = p.epoch() {
                            let key = p.keys[&epoch].clone();
                            let newcomers: Vec<Public> = p.members.iter().filter(|m| !before.contains(&m.identity) || returned.contains(&m.identity)).copied().collect();
                            msgs.extend(newcomers.iter().filter_map(|m| self.direct(m, &Direct::PartyKey { party, epoch, key: key.clone() })));
                            // Newcomers (and members back in contact) get the squads after the key.
                            if !newcomers.is_empty() && p.squads_shared {
                                msgs.extend(self.send_squads(&party));
                            }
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
                if self.blocked.contains(&from) {
                    return (msgs, evs);
                }
                let Some(p) = self.parties.get_mut(&party) else { return (msgs, evs) };
                let Some(key) = p.keys.get(&epoch) else { return (msgs, evs) };
                let Some(plain) = seal::open(key, &seal::party_aad(&party, epoch, &from), &blob) else { return (msgs, evs) };
                match postcard::from_bytes::<PartyMsg>(&plain) {
                    Ok(PartyMsg::Status(mut s)) => {
                        s.name = clean_name(&s.name);
                        p.statuses.insert(from, s);
                        evs.push(Event::MemberStatus { party, from });
                    }
                    Ok(PartyMsg::Preset(index)) => evs.push(Event::Preset { party, from, index, squad: false }),
                    Ok(PartyMsg::Emote(index)) => evs.push(Event::Emote { party, from, index, squad: false }),
                    Ok(PartyMsg::Beacon { kind }) => evs.push(Event::Beacon { from, party: Some(party), kind, squad: false }),
                    Ok(PartyMsg::Squads(sq)) if p.leader == Some(from) => {
                        let members: Vec<Key> = p.members.iter().map(|m| m.identity).collect();
                        p.squads = clean_squads(sq, &members);
                        p.squads_shared = true;
                        evs.push(Event::Squads(party));
                    }
                    // Only when both the sender and we are in that squad.
                    Ok(PartyMsg::ToSquad { squad, say }) if p.squad_of(&me).is_some_and(|s| s.id == squad && s.members.contains(&from)) => evs.push(match say {
                        Say::Preset(index) => Event::Preset { party, from, index, squad: true },
                        Say::Emote(index) => Event::Emote { party, from, index, squad: true },
                        Say::Beacon { kind } => Event::Beacon { from, party: Some(party), kind, squad: true },
                    }),
                    Ok(_) | Err(_) => {}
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
    fn org_tags_are_local_and_clean() {
        assert_eq!(clean_org(" test\u{200B} squad "), "TEST SQUAD");
        assert_eq!(clean_org("abcdefghijklmnop").chars().count(), MAX_ORG_CHARS);
        let them = Identity::generate().public();
        let mut s = Session::new(Identity::generate(), "A", vec![Friend { public: them, name: "B".into(), org: String::new() }]);
        assert!(s.set_org(&them.identity, "rsi"));
        assert_eq!(s.friends[&them.identity].org, "RSI");
        assert!(!s.set_org(&[0; 32], "X"), "only friends get one");
        assert!(s.set_org(&them.identity, ""));
        assert_eq!(s.friends[&them.identity].org, "");
    }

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
        let beacon = sb.direct(&ap, &Direct::Beacon { kind: BeaconKind::Fuel, party: None }).unwrap();
        let ClientMsg::Direct { blob, .. } = beacon else { panic!() };
        let (_, evs) = sa.on_server(ServerMsg::DirectFrom { from: bp, blob });
        assert!(evs.is_empty(), "beacon from a stranger is dropped");
        // A name from a stranger is not taken.
        let name = sb.direct(&ap, &Direct::Name { name: "Bob".into() }).unwrap();
        let ClientMsg::Direct { blob, .. } = name else { panic!() };
        assert!(sa.on_server(ServerMsg::DirectFrom { from: bp, blob }).1.is_empty());
        let req = sb.direct(&ap, &Direct::FriendRequest).unwrap();
        let ClientMsg::Direct { blob, .. } = req else { panic!() };
        let (_, evs) = sa.on_server(ServerMsg::DirectFrom { from: bp, blob });
        assert_eq!(evs, vec![Event::FriendRequest { from: bp }]);
        // An accept we did not ask for is ignored.
        let acc = sb.direct(&ap, &Direct::FriendAccept { name: "B".into() }).unwrap();
        let ClientMsg::Direct { blob, .. } = acc else { panic!() };
        let mut sa2 = Session::new(Identity::generate(), "x", vec![]);
        assert!(sa2.on_server(ServerMsg::DirectFrom { from: bp, blob }).1.is_empty());
    }
}
