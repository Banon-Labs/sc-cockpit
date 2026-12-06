//! Client sessions talking through the relay hub (no network): friends,
//! party key hand-out, and key rolling when a member is removed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sc_cockpit_relay::hub::Hub;
use sc_cockpit_social::client::{Event, FriendStatus, Session};
use sc_cockpit_social::codes;
use sc_cockpit_social::identity::Identity;
use sc_cockpit_social::payload::{Away, BeaconKind, Direct, MemberStatus, PartyMsg};
use sc_cockpit_social::wire::ClientMsg;
use sc_cockpit_social::{Key, PartyId};

struct Net {
    hub: Hub,
    now: Instant,
    s: HashMap<Key, Session>,
    events: HashMap<Key, Vec<Event>>,
}

impl Net {
    fn add(&mut self, name: &str) -> Key {
        let s = Session::new(Identity::generate(), name, vec![]);
        let k = s.public().identity;
        let (out, _) = self.hub.connect(self.s.len() as u64 + 1, s.public(), true, self.now);
        self.s.insert(k, s);
        self.route(out);
        k
    }

    /// Deliver until quiet.
    fn route(&mut self, mut out: Vec<(Key, sc_cockpit_social::wire::ServerMsg)>) {
        while !out.is_empty() {
            let mut next = Vec::new();
            for (to, m) in out {
                let s = self.s.get_mut(&to).expect("known");
                let (msgs, evs) = s.on_server(m);
                self.events.entry(to).or_default().extend(evs);
                for c in msgs {
                    self.now += Duration::from_millis(60);
                    next.extend(self.hub.handle(to, c, self.now));
                }
            }
            out = next;
        }
    }

    fn send(&mut self, from: Key, m: ClientMsg) {
        self.now += Duration::from_millis(60);
        let out = self.hub.handle(from, m, self.now);
        self.route(out);
    }

    fn take(&mut self, k: Key) -> Vec<Event> {
        std::mem::take(self.events.entry(k).or_default())
    }

    fn new() -> Net {
        Net { hub: Hub::default(), now: Instant::now(), s: HashMap::new(), events: HashMap::new() }
    }

    /// `a` adds `b` by code and `b` accepts.
    fn befriend(&mut self, a: Key, b: Key) {
        let m = self.s.get_mut(&a).unwrap().add_friend(&codes::friend_code(&b));
        self.send(a, m);
        let (msgs, _) = self.s.get_mut(&b).unwrap().accept_friend(&a);
        for m in msgs {
            self.send(b, m);
        }
        assert!(self.s[&a].friends.contains_key(&b) && self.s[&b].friends.contains_key(&a));
    }

    fn party(&mut self, leader: Key, open: bool) -> PartyId {
        let before: Vec<PartyId> = self.s[&leader].parties.keys().copied().collect();
        self.send(leader, ClientMsg::CreateParty { open });
        *self.s[&leader].parties.keys().find(|p| !before.contains(p)).unwrap()
    }

    fn sends(&mut self, from: Key, msgs: Vec<ClientMsg>) {
        for m in msgs {
            self.send(from, m);
        }
    }
}

#[test]
fn invites_admit_and_expire() {
    let mut n = Net::new();
    let (a, b, c) = (n.add("Ann"), n.add("Ben"), n.add("Cal"));
    n.befriend(a, b);
    n.befriend(b, c);

    // Ann leads a private party and invites Ben: accepting joins at once,
    // because the leader's invite was the approval.
    let party = n.party(a, false);
    let m = n.s.get_mut(&a).unwrap().invite(&b, &party);
    n.sends(a, m);
    assert!(n.take(b).iter().any(|e| matches!(e, Event::Invite { party: p, code: None, expires_s: 600, .. } if *p == party)));
    assert_eq!(n.s[&b].invites.len(), 1);
    let m = n.s.get_mut(&b).unwrap().accept_invite(&a, &party).unwrap();
    n.send(b, m);
    assert!(n.s[&b].parties.get(&party).is_some_and(|p| p.epoch() == Some(1)), "Ben is in, with the key");
    assert!(!n.take(a).iter().any(|e| matches!(e, Event::JoinRequest { .. })), "no second approval asked");

    // A private party: only the leader invites.
    assert!(n.s.get_mut(&b).unwrap().invite(&c, &party).is_empty());

    // An open party: a member's invite brings a join request to the leader.
    let open = n.party(a, true);
    let m = n.s.get_mut(&a).unwrap().invite(&b, &open);
    n.sends(a, m);
    let m = n.s.get_mut(&b).unwrap().accept_invite(&a, &open).unwrap();
    n.send(b, m);
    let m = n.s.get_mut(&b).unwrap().invite(&c, &open);
    assert_eq!(m.len(), 1);
    n.sends(b, m);
    n.take(a);
    let m = n.s.get_mut(&c).unwrap().accept_invite(&b, &open).unwrap();
    n.send(c, m);
    assert!(n.take(a).iter().any(|e| matches!(e, Event::JoinRequest { from, .. } if from.identity == c)));
    assert!(!n.s[&c].parties.contains_key(&open));

    // Unanswered invites expire after 10 minutes.
    let third = n.party(a, false);
    let m = n.s.get_mut(&a).unwrap().invite(&b, &third);
    n.sends(a, m);
    let s = n.s.get_mut(&b).unwrap();
    assert!(!s.tick(Instant::now() + Duration::from_secs(590)));
    assert!(s.tick(Instant::now() + Duration::from_secs(601)), "expiry is reported");
    assert!(s.invites.is_empty() && s.accept_invite(&a, &third).is_none());
}

#[test]
fn friends_party_and_key_roll() {
    let mut n = Net::new();
    let (a, b, c) = (n.add("Ann"), n.add("Ben"), n.add("Cal"));

    // Friends: Ann adds Ben by code, Ben accepts.
    let m = n.s.get_mut(&a).unwrap().add_friend(&codes::friend_code(&b));
    n.send(a, m);
    // The request carries no name: Ben sees only Ann's tag until he accepts.
    assert!(n.take(b).iter().any(|e| matches!(e, Event::FriendRequest { from } if from.identity == a)));
    assert!(n.s[&b].requests.contains_key(&a));
    let (msgs, _) = n.s.get_mut(&b).unwrap().accept_friend(&a);
    assert_eq!(n.s[&b].friends[&a].name, "", "no name before acceptance");
    for m in msgs {
        n.send(b, m);
    }
    assert!(n.take(a).iter().any(|e| matches!(e, Event::FriendAdded(f) if f.name == "Ben")));
    // Accepted: Ann's name follows.
    assert!(n.take(b).contains(&Event::FriendRenamed(a)));
    assert_eq!(n.s[&b].friends[&a].name, "Ann");
    assert!(n.s[&a].friends.contains_key(&b) && n.s[&b].friends.contains_key(&a));

    // Party: Ann leads, Ben and Cal join by code and are admitted.
    n.send(a, ClientMsg::CreateParty { open: true });
    let party: PartyId = *n.s[&a].parties.keys().next().unwrap();
    let code = n.s[&a].parties[&party].code.clone().unwrap();
    for who in [b, c] {
        n.send(who, ClientMsg::JoinByCode { code: code.clone() });
        n.send(a, ClientMsg::Admit { party, member: who });
    }
    assert_eq!(n.s[&c].parties[&party].epoch(), Some(1), "Cal got the key from the leader");

    // Cal's status reaches Ann and Ben.
    let st = PartyMsg::Status(MemberStatus { name: "Cal".into(), ..Default::default() });
    let m = n.s[&c].to_party(&party, &st).unwrap();
    n.send(c, m);
    assert!(n.s[&a].parties[&party].statuses.contains_key(&c));
    assert!(n.s[&b].parties[&party].statuses.contains_key(&c));

    // Ann removes Cal: the key rolls; Ben has epoch 2, Cal is out.
    n.send(a, ClientMsg::Remove { party, member: c, block: true });
    assert_eq!(n.s[&b].parties[&party].epoch(), Some(2));
    assert!(!n.s[&c].parties.contains_key(&party));
    // A message on the new epoch is readable by Ben.
    let m = n.s[&a].to_party(&party, &PartyMsg::Preset(3)).unwrap();
    let ClientMsg::ToParty { epoch, .. } = &m else { panic!() };
    assert_eq!(*epoch, 2);
    n.send(a, m);
    assert!(n.take(b).iter().any(|e| matches!(e, Event::Preset { index: 3, .. })));
}

#[test]
fn local_block_hides_and_drops_the_friendship() {
    let mut n = Net::new();
    let (a, b) = (n.add("Ann"), n.add("Ben"));
    n.befriend(a, b);
    let party = n.party(a, true);
    let code = n.s[&a].parties[&party].code.clone().unwrap();
    n.send(b, ClientMsg::JoinByCode { code: code.clone() });
    n.send(a, ClientMsg::Admit { party, member: b });
    n.take(a);

    // Ann blocks Ben: the friendship is gone on both sides.
    let (msgs, evs) = n.s.get_mut(&a).unwrap().block(&b);
    assert!(evs.contains(&Event::FriendRemoved(b)));
    n.sends(a, msgs);
    assert!(!n.s[&a].friends.contains_key(&b) && !n.s[&b].friends.contains_key(&a));
    assert!(n.s[&a].blocked.contains(&b));

    // Nothing from Ben shows: party messages, a new friend request.
    let m = n.s[&b].to_party(&party, &PartyMsg::Preset(1)).unwrap();
    n.send(b, m);
    let m = n.s.get_mut(&b).unwrap().add_friend(&codes::friend_code(&a));
    n.send(b, m);
    assert!(n.take(a).is_empty(), "blocked: nothing reaches the screen");

    // Ben leaves and asks to rejoin: declined unseen.
    n.send(b, ClientMsg::Leave { party });
    n.take(a);
    n.send(b, ClientMsg::JoinByCode { code });
    assert!(n.take(a).iter().all(|e| !matches!(e, Event::JoinRequest { .. })));
    assert!(n.take(b).contains(&Event::Declined(party)));

    // Ann adding Ben's code again sends nothing until she unblocks.
    let m = n.s.get_mut(&a).unwrap().add_friend(&codes::friend_code(&b));
    n.send(a, m);
    assert!(n.take(a).contains(&Event::LookupBlocked));
    assert!(n.take(b).is_empty());
    n.s.get_mut(&a).unwrap().unblock(&b);
    n.befriend(a, b);
}

#[test]
fn a_short_drop_keeps_the_party_and_the_key_catches_up() {
    let mut n = Net::new();
    let (a, b, c) = (n.add("Ann"), n.add("Ben"), n.add("Cal"));
    let party = n.party(a, true);
    let code = n.s[&a].parties[&party].code.clone().unwrap();
    for who in [b, c] {
        n.send(who, ClientMsg::JoinByCode { code: code.clone() });
        n.send(a, ClientMsg::Admit { party, member: who });
    }
    // Ben's connection drops: the others see him offline, still a member.
    let now = n.now;
    let out = n.hub.disconnect(2, b, now);
    n.route(out);
    assert_eq!(n.s[&a].parties[&party].offline.iter().copied().collect::<Vec<_>>(), vec![b]);
    // While he is away Ann removes Cal: the key rolls, and Ben cannot get it yet.
    n.send(a, ClientMsg::Remove { party, member: c, block: false });
    assert_eq!(n.s[&a].parties[&party].epoch(), Some(2));
    assert_eq!(n.s[&b].parties[&party].epoch(), Some(1));
    // Ben is back within two minutes: same party, and the leader re-sends the key.
    let pub_b = n.s[&b].public();
    let (out, _) = n.hub.connect(100, pub_b, true, now + Duration::from_secs(30));
    n.route(out);
    assert!(n.s[&b].parties.contains_key(&party), "kept across the reconnect");
    assert!(n.s[&a].parties[&party].offline.is_empty());
    assert_eq!(n.s[&b].parties[&party].epoch(), Some(2));
    let m = n.s[&a].to_party(&party, &PartyMsg::Preset(0)).unwrap();
    n.take(b);
    n.send(a, m);
    assert!(n.take(b).iter().any(|e| matches!(e, Event::Preset { index: 0, .. })));

    // A drop past two minutes: the relay lets go, and the client forgets the party.
    let out = n.hub.disconnect(100, b, n.now);
    n.route(out);
    let out = n.hub.tick(n.now + Duration::from_secs(121));
    n.route(out);
    assert_eq!(n.s[&a].parties[&party].members.len(), 1);
    let (out, _) = n.hub.connect(101, pub_b, true, n.now + Duration::from_secs(122));
    n.route(out);
    assert!(!n.s[&b].parties.contains_key(&party));
    assert!(n.take(b).contains(&Event::PartyGone(party)));
}

#[test]
fn friends_see_status_and_join_an_open_party_in_one_step() {
    let mut n = Net::new();
    let (a, b) = (n.add("Ann"), n.add("Ben"));
    n.befriend(a, b);
    let party = n.party(a, true);
    // Ann tells Ben where she is.
    let st = n.s[&a].my_status(Away::Online);
    assert_eq!(st, Direct::Status { away: Away::Online, party: Some(party), open: true });
    let m = n.s[&a].to_friend(&b, &st).unwrap();
    n.take(b);
    n.send(a, m);
    assert!(n.take(b).contains(&Event::FriendStatus { from: a }));
    assert_eq!(n.s[&b].friend_status[&a], FriendStatus { away: Away::Online, party: Some(party), open: true });
    // One step: JOIN sends a request the leader still approves.
    let msgs = n.s[&b].join_friend(&a);
    assert_eq!(msgs[0], ClientMsg::JoinById { party });
    assert_eq!(msgs.len(), 2, "and AskToJoin to the friend");
    n.sends(b, msgs);
    let ev = n.take(a);
    assert!(ev.iter().any(|e| matches!(e, Event::JoinRequest { from, .. } if from.identity == b)));
    assert!(ev.contains(&Event::AskToJoin { from: b, party }));
    assert!(!n.s[&b].parties.contains_key(&party), "not in before the leader admits");
    assert!(n.take(b).contains(&Event::JoinPending));
    // The same status again is no event.
    let m = n.s[&a].to_friend(&b, &n.s[&a].my_status(Away::Online)).unwrap();
    n.send(a, m);
    assert!(n.take(b).is_empty());
}

#[test]
fn ask_to_join_a_private_party_and_answer_a_beacon() {
    let mut n = Net::new();
    let (a, b, c, d) = (n.add("Ann"), n.add("Ben"), n.add("Cal"), n.add("Dan"));
    n.befriend(a, b);
    n.befriend(b, c);
    n.befriend(a, d);
    // Ann leads a private party; Ben is in it.
    let party = n.party(a, false);
    let m = n.s.get_mut(&a).unwrap().invite(&b, &party);
    n.sends(a, m);
    let m = n.s.get_mut(&b).unwrap().accept_invite(&a, &party).unwrap();
    n.send(b, m);
    assert!(n.s[&b].parties.contains_key(&party));

    // Cal (Ben's friend, a stranger to Ann) sees Ben in a private party and asks.
    let st = n.s[&b].my_status(Away::Online);
    assert_eq!(st, Direct::Status { away: Away::Online, party: Some(party), open: false });
    let m = n.s[&b].to_friend(&c, &st).unwrap();
    n.send(b, m);
    n.take(a);
    n.take(b);
    let m = n.s[&c].join_friend(&b);
    n.sends(c, m);
    assert!(n.take(b).contains(&Event::AskToJoin { from: c, party }), "Ben hears who asks");
    assert!(n.take(a).iter().any(|e| matches!(e, Event::JoinRequest { from, .. } if from.identity == c)), "the leader decides");
    assert!(!n.s[&c].parties.contains_key(&party));
    n.send(a, ClientMsg::Admit { party, member: c });
    assert!(n.s[&c].parties[&party].epoch().is_some());

    // Ann sends a beacon to her friend Dan; it names her party, and accepting asks to join it.
    let beacon = n.s[&a].beacon(BeaconKind::Medical);
    assert_eq!(beacon, Direct::Beacon { kind: BeaconKind::Medical, party: Some(party) });
    let m = n.s[&a].to_friend(&d, &beacon).unwrap();
    n.send(a, m);
    let got = n.take(d);
    assert!(got.contains(&Event::Beacon { from: a, party: Some(party), kind: BeaconKind::Medical }));
    let m = n.s[&d].ask_to_join(&a, &party);
    n.sends(d, m);
    assert!(n.take(a).iter().any(|e| matches!(e, Event::JoinRequest { from, .. } if from.identity == d)));
    // Not a friend: nothing is sent.
    assert!(n.s[&c].ask_to_join(&d, &party).is_empty());
}

#[test]
fn friends_of_members_skip_approval_only_when_the_leader_says_so() {
    let mut n = Net::new();
    let (a, b, c, d, e) = (n.add("Ann"), n.add("Ben"), n.add("Cal"), n.add("Dan"), n.add("Eve"));
    n.befriend(a, b);
    n.befriend(b, c);
    n.befriend(a, d);
    let party = n.party(a, true);
    let code = n.s[&a].parties[&party].code.clone().unwrap();
    n.send(b, ClientMsg::JoinByCode { code: code.clone() });
    n.send(a, ClientMsg::Admit { party, member: b });
    assert!(!n.s[&a].parties[&party].friends_skip, "off by default");

    // Off: Cal (Ben's friend) asks through Ben. Ben vouches to the leader, who still decides.
    let m = n.s[&c].ask_to_join(&b, &party);
    n.sends(c, m);
    assert!(!n.s[&c].parties.contains_key(&party));
    let waiting: Vec<_> = n.s[&a].join_requests.iter().map(|j| (j.from.identity, j.friend_of)).collect();
    assert_eq!(waiting, vec![(c, Some(b))], "marked as Ben's friend");

    // A member cannot switch it; the leader turning it on admits the vouched request.
    assert!(n.s.get_mut(&b).unwrap().set_friends_skip(&party, true).is_empty());
    let m = n.s.get_mut(&a).unwrap().set_friends_skip(&party, true);
    assert_eq!(m, vec![ClientMsg::Admit { party, member: c }]);
    n.sends(a, m);
    assert!(n.s[&c].parties[&party].epoch().is_some(), "Cal is in, with the key");

    // On: the leader's own friend gets in by code without an ADMIT; a stranger still waits.
    n.send(d, ClientMsg::JoinByCode { code: code.clone() });
    assert!(n.s[&d].parties.contains_key(&party));
    n.take(a);
    n.send(e, ClientMsg::JoinByCode { code });
    assert!(n.take(a).iter().any(|ev| matches!(ev, Event::JoinRequest { from, friend_of: None, .. } if from.identity == e)));
    assert!(!n.s[&e].parties.contains_key(&party));
    // A vouch from someone outside the party counts for nothing.
    assert!(n.s[&a].join_requests.iter().all(|j| j.friend_of.is_none()));
}
