//! The relay's state and rules (`docs/RELAY.md`), with no networking: each
//! call returns the messages to deliver, addressed by identity key. Memory
//! only; nothing here is logged.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use sc_cockpit_social::codes::{self, FRIEND_CODE_LEN, PARTY_CODE_LEN};
use sc_cockpit_social::identity::Public;
use sc_cockpit_social::wire::{ClientMsg, ServerMsg};
use sc_cockpit_social::{Key, PartyId};

pub const MSG_RATE: f64 = 20.0;
pub const MSG_BURST: f64 = 40.0;
pub const LOOKUPS_PER_MIN: f64 = 5.0;
pub const JOINS_PER_MIN: f64 = 5.0;
pub const MAX_WATCH: usize = 500;
pub const MAX_MEMBERS: usize = 16;
pub const MAX_PARTIES: usize = 4;

/// Token bucket: `rate` per second, holding at most `burst`.
#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    rate: f64,
    burst: f64,
    last: Instant,
}

impl Bucket {
    fn new(rate: f64, burst: f64, now: Instant) -> Bucket {
        Bucket { tokens: burst, rate, burst, last: now }
    }
    fn take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate).min(self.burst);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct Conn {
    id: u64,
    public: Public,
    visible: bool,
    watches: HashSet<Key>,
    parties: HashSet<PartyId>,
    msgs: Bucket,
    lookups: Bucket,
    joins: Bucket,
}

struct Party {
    leader: Key,
    /// In joining order; the leader is among them.
    members: Vec<Public>,
    code: Option<String>,
    blocked: HashSet<Key>,
    pending: HashMap<Key, Public>,
    /// Members whose connection dropped, and since when. They stay members
    /// for [`GRACE`] (SPEC §8: offline, removed after 2 minutes).
    offline: HashMap<Key, Instant>,
}

/// How long a disconnected member is held in its parties.
pub const GRACE: Duration = Duration::from_secs(120);

pub type Out = Vec<(Key, ServerMsg)>;

#[derive(Default)]
pub struct Hub {
    conns: HashMap<Key, Conn>,
    watchers: HashMap<Key, HashSet<Key>>,
    friend_codes: HashMap<String, Key>,
    parties: HashMap<PartyId, Party>,
    party_codes: HashMap<String, PartyId>,
}

fn random_party_id() -> PartyId {
    let mut id = [0u8; 16];
    getrandom::fill(&mut id).expect("system random source");
    id
}

impl Hub {
    pub fn online(&self) -> usize {
        self.conns.len()
    }

    fn is_online_visible(&self, k: &Key) -> bool {
        self.conns.get(k).is_some_and(|c| c.visible)
    }

    fn presence(&self, identity: Key, online: bool, out: &mut Out) {
        for w in self.watchers.get(&identity).into_iter().flatten() {
            out.push((*w, ServerMsg::Presence { identity, online }));
        }
    }

    /// A verified `Hello`. Returns the messages to send and, when it replaced
    /// an older connection of the same identity, that connection's id.
    pub fn connect(&mut self, id: u64, public: Public, visible: bool, now: Instant) -> (Out, Option<u64>) {
        let mut out = Vec::new();
        let replaced = self.conns.get(&public.identity).map(|c| c.id);
        if let Some(old) = replaced {
            out.extend(self.disconnect(old, public.identity, now));
        }
        self.conns.insert(
            public.identity,
            Conn {
                id,
                public,
                visible,
                watches: HashSet::new(),
                parties: HashSet::new(),
                msgs: Bucket::new(MSG_RATE, MSG_BURST, now),
                lookups: Bucket::new(LOOKUPS_PER_MIN / 60.0, LOOKUPS_PER_MIN, now),
                joins: Bucket::new(JOINS_PER_MIN / 60.0, JOINS_PER_MIN, now),
            },
        );
        if visible {
            self.friend_codes.insert(codes::friend_code(&public.identity), public.identity);
            self.presence(public.identity, true, &mut out);
        }
        // Back within the grace period: the parties held for it are its again.
        let held: Vec<PartyId> = self.parties.iter_mut().filter_map(|(id, p)| p.offline.remove(&public.identity).map(|_| *id)).collect();
        self.conns.get_mut(&public.identity).expect("just inserted").parties.extend(held.iter().copied());
        out.push((public.identity, ServerMsg::Welcome { parties: held.clone() }));
        for p in held {
            self.members_msg(p, &mut out);
        }
        (out, replaced)
    }

    /// Remove members offline for longer than [`GRACE`]. Call every few seconds.
    pub fn tick(&mut self, now: Instant) -> Out {
        let mut out = Vec::new();
        let expired: Vec<(PartyId, Key)> =
            self.parties.iter().flat_map(|(id, p)| p.offline.iter().filter(|(_, since)| now.saturating_duration_since(**since) >= GRACE).map(|(k, _)| (*id, *k))).collect();
        for (party, who) in expired {
            self.leave(party, who, &mut out);
        }
        out
    }

    /// The connection `id` of `identity` closed. Ignored if a newer one took
    /// over. Its parties hold it as offline for [`GRACE`].
    pub fn disconnect(&mut self, id: u64, identity: Key, now: Instant) -> Out {
        let mut out = Vec::new();
        if self.conns.get(&identity).map(|c| c.id) != Some(id) {
            return out;
        }
        let conn = self.conns.remove(&identity).expect("checked above");
        for w in &conn.watches {
            if let Some(set) = self.watchers.get_mut(w) {
                set.remove(&identity);
                if set.is_empty() {
                    self.watchers.remove(w);
                }
            }
        }
        if conn.visible {
            self.friend_codes.remove(&codes::friend_code(&identity));
            self.presence(identity, false, &mut out);
        }
        for p in conn.parties {
            if let Some(party) = self.parties.get_mut(&p) {
                party.offline.insert(identity, now);
            }
            self.members_msg(p, &mut out);
        }
        for party in self.parties.values_mut() {
            party.pending.remove(&identity);
        }
        out
    }

    fn members_msg(&self, party: PartyId, out: &mut Out) {
        let Some(p) = self.parties.get(&party) else { return };
        let offline: Vec<Key> = p.members.iter().map(|m| m.identity).filter(|k| p.offline.contains_key(k)).collect();
        for m in p.members.iter().filter(|m| !p.offline.contains_key(&m.identity)) {
            out.push((m.identity, ServerMsg::Members { party, leader: p.leader, members: p.members.clone(), code: p.code.clone(), offline: offline.clone() }));
        }
    }

    fn leave(&mut self, party: PartyId, who: Key, out: &mut Out) {
        let Some(p) = self.parties.get_mut(&party) else { return };
        let Some(pos) = p.members.iter().position(|m| m.identity == who) else { return };
        p.members.remove(pos);
        p.offline.remove(&who);
        if let Some(c) = self.conns.get_mut(&who) {
            c.parties.remove(&party);
            out.push((who, ServerMsg::PartyGone { party }));
        }
        if p.members.is_empty() {
            let p = self.parties.remove(&party).expect("present");
            if let Some(code) = p.code {
                self.party_codes.remove(&code);
            }
            return;
        }
        if p.leader == who {
            // The longest-standing member, preferring one who is connected.
            p.leader = p.members.iter().find(|m| !p.offline.contains_key(&m.identity)).unwrap_or(&p.members[0]).identity;
        }
        self.members_msg(party, out);
    }

    fn leader_of(&self, party: &PartyId, who: &Key) -> bool {
        self.parties.get(party).is_some_and(|p| &p.leader == who)
    }

    fn new_code(&mut self, party: PartyId) -> String {
        loop {
            let c = codes::party_code();
            if !self.party_codes.contains_key(&c) {
                self.party_codes.insert(c.clone(), party);
                return c;
            }
        }
    }

    /// One message from a connected identity.
    pub fn handle(&mut self, from: Key, msg: ClientMsg, now: Instant) -> Out {
        let mut out = Vec::new();
        let Some(conn) = self.conns.get_mut(&from) else { return out };
        if !conn.msgs.take(now) {
            out.push((from, ServerMsg::Limited));
            return out;
        }
        let me = conn.public;
        match msg {
            ClientMsg::Hello { .. } => out.push((from, ServerMsg::Denied)),
            ClientMsg::Lookup { code } => {
                if !conn.lookups.take(now) {
                    out.push((from, ServerMsg::Limited));
                } else {
                    let found = codes::normalize(&code, FRIEND_CODE_LEN).and_then(|c| self.friend_codes.get(&c)).and_then(|k| self.conns.get(k)).filter(|c| c.visible);
                    out.push((from, found.map_or(ServerMsg::NotFound, |c| ServerMsg::Found { public: c.public })));
                }
            }
            ClientMsg::Direct { to, blob } => {
                let share_party = self.conns.get(&to).is_some_and(|c| c.parties.iter().any(|p| conn_parties_contains(&self.conns, &from, p)));
                if to != from && (self.is_online_visible(&to) || share_party) {
                    out.push((to, ServerMsg::DirectFrom { from: me, blob }));
                } else {
                    out.push((from, ServerMsg::Undelivered { to }));
                }
            }
            ClientMsg::Watch { identities } => {
                if identities.len() > MAX_WATCH {
                    out.push((from, ServerMsg::Limited));
                    return out;
                }
                let old = std::mem::take(&mut self.conns.get_mut(&from).expect("connected").watches);
                for w in &old {
                    if let Some(set) = self.watchers.get_mut(w) {
                        set.remove(&from);
                        if set.is_empty() {
                            self.watchers.remove(w);
                        }
                    }
                }
                let new: HashSet<Key> = identities.into_iter().filter(|k| *k != from).collect();
                for w in &new {
                    self.watchers.entry(*w).or_default().insert(from);
                    out.push((from, ServerMsg::Presence { identity: *w, online: self.is_online_visible(w) }));
                }
                self.conns.get_mut(&from).expect("connected").watches = new;
            }
            ClientMsg::CreateParty { open } => {
                if conn.parties.len() >= MAX_PARTIES {
                    out.push((from, ServerMsg::Limited));
                    return out;
                }
                let id = random_party_id();
                let code = open.then(|| self.new_code(id));
                self.parties.insert(id, Party { leader: from, members: vec![me], code: code.clone(), blocked: HashSet::new(), pending: HashMap::new(), offline: HashMap::new() });
                self.conns.get_mut(&from).expect("connected").parties.insert(id);
                out.push((from, ServerMsg::PartyCreated { party: id, code }));
                self.members_msg(id, &mut out);
            }
            ClientMsg::JoinByCode { .. } | ClientMsg::JoinById { .. } => {
                if !conn.joins.take(now) {
                    out.push((from, ServerMsg::Limited));
                    return out;
                }
                let full = conn.parties.len() >= MAX_PARTIES;
                let target = match msg {
                    ClientMsg::JoinByCode { code } => codes::normalize(&code, PARTY_CODE_LEN).and_then(|c| self.party_codes.get(&c).copied()),
                    ClientMsg::JoinById { party } => Some(party),
                    _ => None,
                };
                let Some((id, p)) = target.and_then(|id| self.parties.get_mut(&id).map(|p| (id, p))).filter(|(_, p)| !p.blocked.contains(&from)) else {
                    out.push((from, ServerMsg::NoSuchParty));
                    return out;
                };
                if full || p.members.len() >= MAX_MEMBERS || p.members.iter().any(|m| m.identity == from) {
                    out.push((from, ServerMsg::Denied));
                    return out;
                }
                p.pending.insert(from, me);
                out.push((p.leader, ServerMsg::JoinRequest { party: id, from: me }));
                out.push((from, ServerMsg::JoinPending));
            }
            ClientMsg::Admit { party, member } => {
                let ok = self.leader_of(&party, &from) && self.conns.get(&member).is_some_and(|c| c.parties.len() < MAX_PARTIES);
                let p = self.parties.get_mut(&party);
                match (ok, p) {
                    (true, Some(p)) if p.members.len() < MAX_MEMBERS => match p.pending.remove(&member) {
                        Some(public) => {
                            p.members.push(public);
                            self.conns.get_mut(&member).expect("checked").parties.insert(party);
                            self.members_msg(party, &mut out);
                        }
                        None => out.push((from, ServerMsg::Denied)),
                    },
                    _ => out.push((from, ServerMsg::Denied)),
                }
            }
            ClientMsg::Decline { party, member } => {
                if self.leader_of(&party, &from) && self.parties.get_mut(&party).is_some_and(|p| p.pending.remove(&member).is_some()) {
                    out.push((member, ServerMsg::Declined { party }));
                } else {
                    out.push((from, ServerMsg::Denied));
                }
            }
            ClientMsg::Remove { party, member, block } => {
                let is_member = self.parties.get(&party).is_some_and(|p| p.members.iter().any(|m| m.identity == member));
                if self.leader_of(&party, &from) && member != from && is_member {
                    if block {
                        self.parties.get_mut(&party).expect("present").blocked.insert(member);
                    }
                    self.leave(party, member, &mut out);
                } else {
                    out.push((from, ServerMsg::Denied));
                }
            }
            ClientMsg::Leave { party } => {
                if conn.parties.contains(&party) {
                    self.leave(party, from, &mut out);
                } else {
                    out.push((from, ServerMsg::Denied));
                }
            }
            ClientMsg::SetOpen { party, open } => {
                if !self.leader_of(&party, &from) {
                    out.push((from, ServerMsg::Denied));
                    return out;
                }
                let has = self.parties[&party].code.clone();
                match (open, has) {
                    (true, None) => {
                        let c = self.new_code(party);
                        self.parties.get_mut(&party).expect("present").code = Some(c);
                    }
                    (false, Some(c)) => {
                        self.party_codes.remove(&c);
                        self.parties.get_mut(&party).expect("present").code = None;
                    }
                    _ => {}
                }
                self.members_msg(party, &mut out);
            }
            ClientMsg::ToParty { party, epoch, blob } => match self.parties.get(&party).filter(|p| p.members.iter().any(|m| m.identity == from)) {
                Some(p) => {
                    for m in p.members.iter().filter(|m| m.identity != from && !p.offline.contains_key(&m.identity)) {
                        out.push((m.identity, ServerMsg::FromParty { party, from, epoch, blob: blob.clone() }));
                    }
                }
                None => out.push((from, ServerMsg::Denied)),
            },
        }
        out
    }
}

fn conn_parties_contains(conns: &HashMap<Key, Conn>, who: &Key, party: &PartyId) -> bool {
    conns.get(who).is_some_and(|c| c.parties.contains(party))
}

/// How long a client has to answer the challenge.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
mod tests {
    use super::*;
    use sc_cockpit_social::identity::Identity;

    struct T {
        hub: Hub,
        now: Instant,
        next: u64,
    }

    impl T {
        fn new() -> T {
            T { hub: Hub::default(), now: Instant::now(), next: 0 }
        }
        fn join(&mut self, visible: bool) -> (Public, u64) {
            let p = Identity::generate().public();
            self.next += 1;
            let (out, _) = self.hub.connect(self.next, p, visible, self.now);
            assert!(out.contains(&(p.identity, ServerMsg::Welcome { parties: vec![] })));
            (p, self.next)
        }
        fn send(&mut self, from: &Public, m: ClientMsg) -> Out {
            self.now += Duration::from_millis(100);
            self.hub.handle(from.identity, m, self.now)
        }
    }

    fn to<'a>(out: &'a Out, k: &Public) -> Vec<&'a ServerMsg> {
        out.iter().filter(|(t, _)| *t == k.identity).map(|(_, m)| m).collect()
    }

    #[test]
    fn lookup_direct_and_presence() {
        let mut t = T::new();
        let (a, _) = t.join(true);
        let (b, b_id) = t.join(true);
        let (ghost, _) = t.join(false);
        let out = t.send(&a, ClientMsg::Lookup { code: codes::friend_code(&b.identity).to_lowercase() });
        assert_eq!(to(&out, &a), vec![&ServerMsg::Found { public: b }]);
        let out = t.send(&a, ClientMsg::Lookup { code: codes::friend_code(&ghost.identity) });
        assert_eq!(to(&out, &a), vec![&ServerMsg::NotFound], "appear-offline is not found");
        let out = t.send(&a, ClientMsg::Direct { to: b.identity, blob: vec![1] });
        assert_eq!(to(&out, &b), vec![&ServerMsg::DirectFrom { from: a, blob: vec![1] }]);
        let out = t.send(&a, ClientMsg::Direct { to: ghost.identity, blob: vec![1] });
        assert_eq!(to(&out, &a), vec![&ServerMsg::Undelivered { to: ghost.identity }]);
        let out = t.send(&a, ClientMsg::Watch { identities: vec![b.identity, ghost.identity] });
        assert!(to(&out, &a).contains(&&ServerMsg::Presence { identity: b.identity, online: true }));
        assert!(to(&out, &a).contains(&&ServerMsg::Presence { identity: ghost.identity, online: false }));
        let out = t.hub.disconnect(b_id, b.identity, t.now);
        assert_eq!(to(&out, &a), vec![&ServerMsg::Presence { identity: b.identity, online: false }]);
        // b comes back on a new connection.
        t.next += 1;
        let (out, _) = t.hub.connect(t.next, b, true, t.now);
        assert!(to(&out, &a).contains(&&ServerMsg::Presence { identity: b.identity, online: true }));
    }

    #[test]
    fn reconnect_replaces_and_stale_disconnect_is_ignored() {
        let mut t = T::new();
        let (a, old) = t.join(true);
        t.next += 1;
        let (_, replaced) = t.hub.connect(t.next, a, true, t.now);
        assert_eq!(replaced, Some(old));
        assert!(t.hub.disconnect(old, a.identity, t.now).is_empty());
        assert_eq!(t.hub.online(), 1);
    }

    #[test]
    fn party_flow() {
        let mut t = T::new();
        let (lead, _) = t.join(true);
        let (b, b_id) = t.join(true);
        let (c, _) = t.join(false);
        let out = t.send(&lead, ClientMsg::CreateParty { open: true });
        let (party, code) = match to(&out, &lead)[0] {
            ServerMsg::PartyCreated { party, code } => (*party, code.clone().unwrap()),
            m => panic!("{m:?}"),
        };
        // Join needs approval; nothing about the party reaches b before that.
        let out = t.send(&b, ClientMsg::JoinByCode { code: code.clone() });
        assert_eq!(to(&out, &b), vec![&ServerMsg::JoinPending]);
        assert_eq!(to(&out, &lead), vec![&ServerMsg::JoinRequest { party, from: b }]);
        assert_eq!(to(&t.send(&b, ClientMsg::ToParty { party, epoch: 0, blob: vec![] }), &b), vec![&ServerMsg::Denied]);
        // Only the leader admits.
        assert_eq!(to(&t.send(&b, ClientMsg::Admit { party, member: b.identity }), &b), vec![&ServerMsg::Denied]);
        let out = t.send(&lead, ClientMsg::Admit { party, member: b.identity });
        assert!(matches!(to(&out, &b)[0], ServerMsg::Members { members, .. } if members.len() == 2));
        // Party messages go to the others only.
        let out = t.send(&b, ClientMsg::ToParty { party, epoch: 0, blob: vec![7] });
        assert_eq!(out, vec![(lead.identity, ServerMsg::FromParty { party, from: b.identity, epoch: 0, blob: vec![7] })]);
        // An invisible member can still get the leader's party-key Direct.
        t.send(&c, ClientMsg::JoinByCode { code: code.clone() });
        t.send(&lead, ClientMsg::Admit { party, member: c.identity });
        let out = t.send(&lead, ClientMsg::Direct { to: c.identity, blob: vec![9] });
        assert_eq!(to(&out, &c).len(), 1);
        // Remove and block c: gone, and the code now says no such party.
        let out = t.send(&lead, ClientMsg::Remove { party, member: c.identity, block: true });
        assert_eq!(to(&out, &c), vec![&ServerMsg::PartyGone { party }]);
        assert_eq!(to(&t.send(&c, ClientMsg::JoinByCode { code: code.clone() }), &c), vec![&ServerMsg::NoSuchParty]);
        // Private mode drops the code.
        t.send(&lead, ClientMsg::SetOpen { party, open: false });
        let (d, _) = t.join(true);
        assert_eq!(to(&t.send(&d, ClientMsg::JoinByCode { code: code.clone() }), &d), vec![&ServerMsg::NoSuchParty]);
        // By id (from a friend's invite) a private party can still be asked; the leader decides.
        let out = t.send(&d, ClientMsg::JoinById { party });
        assert_eq!(to(&out, &d), vec![&ServerMsg::JoinPending]);
        assert_eq!(to(&out, &lead), vec![&ServerMsg::JoinRequest { party, from: d }]);
        assert_eq!(to(&t.send(&c, ClientMsg::JoinById { party }), &c), vec![&ServerMsg::NoSuchParty], "blocked by id too");
        assert_eq!(to(&t.send(&d, ClientMsg::JoinById { party: [9; 16] }), &d), vec![&ServerMsg::NoSuchParty]);
        t.send(&lead, ClientMsg::Decline { party, member: d.identity });
        // Leader leaves: b leads. b disconnects: held for two minutes, then the party ends.
        let out = t.send(&lead, ClientMsg::Leave { party });
        assert!(matches!(to(&out, &b)[0], ServerMsg::Members { leader, .. } if *leader == b.identity));
        t.hub.disconnect(b_id, b.identity, t.now);
        assert!(t.hub.tick(t.now + GRACE - Duration::from_secs(1)).is_empty());
        assert_eq!(t.hub.parties.len(), 1, "held while offline");
        t.hub.tick(t.now + GRACE);
        assert!(t.hub.parties.is_empty() && t.hub.party_codes.is_empty());
    }

    #[test]
    fn offline_members_are_held_then_removed() {
        let mut t = T::new();
        let (lead, _) = t.join(true);
        let (b, b_id) = t.join(true);
        let (c, c_id) = t.join(true);
        let out = t.send(&lead, ClientMsg::CreateParty { open: true });
        let ServerMsg::PartyCreated { party, code: Some(code) } = to(&out, &lead)[0].clone() else { panic!() };
        for m in [b, c] {
            t.send(&m, ClientMsg::JoinByCode { code: code.clone() });
            t.send(&lead, ClientMsg::Admit { party, member: m.identity });
        }
        // b drops: still a member, marked offline to the others.
        let out = t.hub.disconnect(b_id, b.identity, t.now);
        assert!(matches!(to(&out, &lead)[0], ServerMsg::Members { members, offline, .. } if members.len() == 3 && *offline == vec![b.identity]));
        assert!(to(&out, &b).is_empty());
        // Back within the grace period: the party is still its own.
        t.next += 1;
        let (out, _) = t.hub.connect(t.next, b, true, t.now + Duration::from_secs(60));
        assert_eq!(to(&out, &b)[0], &ServerMsg::Welcome { parties: vec![party] });
        assert!(matches!(to(&out, &lead)[0], ServerMsg::Members { offline, .. } if offline.is_empty()));
        let out = t.send(&b, ClientMsg::ToParty { party, epoch: 1, blob: vec![1] });
        assert_eq!(to(&out, &lead).len(), 1, "a member again");
        // c drops and stays away: removed after two minutes, the rest are told.
        let gone_at = t.now;
        t.hub.disconnect(c_id, c.identity, gone_at);
        assert!(t.hub.tick(gone_at + Duration::from_secs(119)).is_empty());
        let out = t.hub.tick(gone_at + GRACE);
        assert!(matches!(to(&out, &lead)[0], ServerMsg::Members { members, offline, .. } if members.len() == 2 && offline.is_empty()));
        // c reconnecting after that gets no parties back.
        t.next += 1;
        let (out, _) = t.hub.connect(t.next, c, true, gone_at + GRACE + Duration::from_secs(1));
        assert_eq!(to(&out, &c), vec![&ServerMsg::Welcome { parties: vec![] }]);
    }

    #[test]
    fn limits() {
        let mut t = T::new();
        let (a, _) = t.join(true);
        for i in 0..5 {
            assert_ne!(to(&t.send(&a, ClientMsg::Lookup { code: "22222222".into() }), &a), vec![&ServerMsg::Limited], "lookup {i}");
        }
        assert_eq!(to(&t.send(&a, ClientMsg::Lookup { code: "22222222".into() }), &a), vec![&ServerMsg::Limited]);
        // Message flood: the burst runs out.
        let mut limited = 0;
        for _ in 0..100 {
            if t.hub.handle(a.identity, ClientMsg::Watch { identities: vec![] }, t.now).iter().any(|(_, m)| *m == ServerMsg::Limited) {
                limited += 1;
            }
        }
        assert!(limited >= 50, "{limited}");
        // Join attempts: 5 a minute, guessing codes gets nowhere fast.
        let (b, _) = t.join(true);
        let mut answers = Vec::new();
        for _ in 0..7 {
            answers.push(to(&t.send(&b, ClientMsg::JoinByCode { code: "ABCDEF".into() }), &b)[0].clone());
        }
        assert_eq!(answers.iter().filter(|m| **m == ServerMsg::NoSuchParty).count(), 5);
        assert_eq!(answers.iter().filter(|m| **m == ServerMsg::Limited).count(), 2);
        assert_eq!(to(&t.send(&b, ClientMsg::Watch { identities: vec![[0; 32]; MAX_WATCH + 1] }), &b), vec![&ServerMsg::Limited]);
    }
}
