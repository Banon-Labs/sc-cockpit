//! Client sessions talking through the relay hub (no network): friends,
//! party key hand-out, and key rolling when a member is removed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sc_cockpit_relay::hub::Hub;
use sc_cockpit_social::client::{Event, FriendStatus, Session};
use sc_cockpit_social::codes;
use sc_cockpit_social::identity::Identity;
use sc_cockpit_social::payload::{Away, BeaconKind, Direct, MemberStatus, PartyMsg, Say, Squad};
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

    /// `leader` starts an open party and admits `who` in order.
    fn party_of(&mut self, leader: Key, who: &[Key]) -> PartyId {
        let party = self.party(leader, true);
        let code = self.s[&leader].parties[&party].code.clone().unwrap();
        for w in who {
            self.send(*w, ClientMsg::JoinByCode { code: code.clone() });
            self.send(leader, ClientMsg::Admit { party, member: *w });
        }
        party
    }

    /// Squad names and members as `who` holds them.
    fn squads(&self, who: Key, party: PartyId) -> Vec<(String, Vec<Key>)> {
        self.s[&who].parties[&party].squads.iter().map(|q| (q.name.clone(), q.members.clone())).collect()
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
    assert!(got.contains(&Event::Beacon { from: a, party: Some(party), kind: BeaconKind::Medical, squad: false }));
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

/// The leader's squads (SPEC §8), set up as Alpha {Ann, Ben} and Bravo {Cal}.
fn alpha_bravo(n: &mut Net, a: Key, b: Key, c: Key, party: PartyId) -> (u32, u32) {
    let m = n.s.get_mut(&a).unwrap().create_squad(&party, " Alpha\u{200B} ");
    n.sends(a, m);
    let m = n.s.get_mut(&a).unwrap().create_squad(&party, "Bravo");
    n.sends(a, m);
    let ids: Vec<u32> = n.s[&a].parties[&party].squads.iter().map(|q| q.id).collect();
    let (alpha, bravo) = (ids[0], ids[1]);
    for (who, sq) in [(a, alpha), (b, alpha), (c, bravo)] {
        let m = n.s.get_mut(&a).unwrap().assign_squad(&party, &who, Some(sq));
        n.sends(a, m);
    }
    (alpha, bravo)
}

#[test]
fn squads_reach_members_late_joiners_and_follow_removals() {
    let mut n = Net::new();
    let (a, b, c, d) = (n.add("Ann"), n.add("Ben"), n.add("Cal"), n.add("Dan"));
    let party = n.party_of(a, &[b, c]);
    let (alpha, bravo) = alpha_bravo(&mut n, a, b, c, party);
    let want = vec![("Alpha".to_owned(), vec![a, b]), ("Bravo".to_owned(), vec![c])];
    assert_eq!(n.squads(a, party), want, "name cleaned like a display name");
    for who in [b, c] {
        assert_eq!(n.squads(who, party), want, "members hold the leader's squads");
    }
    assert!(n.take(b).contains(&Event::Squads(party)));

    // Only the leader controls squads; a member's own list is not sent.
    assert!(n.s.get_mut(&b).unwrap().create_squad(&party, "Charlie").is_empty());
    assert!(n.s.get_mut(&b).unwrap().assign_squad(&party, &b, Some(bravo)).is_empty());
    // A squad list from a member is ignored by the others.
    let forged = n.s[&c].to_party(&party, &PartyMsg::Squads(vec![Squad { id: 9, name: "Mine".into(), members: vec![a, b, c] }])).unwrap();
    n.send(c, forged);
    assert_eq!(n.squads(b, party), want);
    // An empty name changes nothing.
    assert!(n.s.get_mut(&a).unwrap().rename_squad(&party, alpha, " \u{200B} ").is_empty());

    // Moving a member takes them out of their old squad (at most one each).
    let m = n.s.get_mut(&a).unwrap().assign_squad(&party, &b, Some(bravo));
    n.sends(a, m);
    assert_eq!(n.squads(c, party), vec![("Alpha".to_owned(), vec![a]), ("Bravo".to_owned(), vec![c, b])]);
    let m = n.s.get_mut(&a).unwrap().assign_squad(&party, &b, None);
    n.sends(a, m);
    assert_eq!(n.squads(c, party), vec![("Alpha".to_owned(), vec![a]), ("Bravo".to_owned(), vec![c])], "unassigned is allowed");

    // Dan joins later and gets the current squads with the key.
    let code = n.s[&a].parties[&party].code.clone().unwrap();
    n.send(d, ClientMsg::JoinByCode { code });
    n.send(a, ClientMsg::Admit { party, member: d });
    assert_eq!(n.squads(d, party), n.squads(a, party));

    // Rename and remove reach everyone.
    let m = n.s.get_mut(&a).unwrap().rename_squad(&party, bravo, "Bravo Two");
    n.sends(a, m);
    assert_eq!(n.squads(d, party)[1].0, "Bravo Two");

    // Removing Cal takes him out of Bravo; the squads go out again on the new key.
    n.send(a, ClientMsg::Remove { party, member: c, block: false });
    assert_eq!(n.s[&d].parties[&party].epoch(), Some(2));
    for who in [a, b, d] {
        assert_eq!(n.squads(who, party), vec![("Alpha".to_owned(), vec![a]), ("Bravo Two".to_owned(), vec![])]);
    }
    let m = n.s.get_mut(&a).unwrap().remove_squad(&party, alpha);
    n.sends(a, m);
    assert_eq!(n.squads(d, party), vec![("Bravo Two".to_owned(), vec![])]);
    assert!(n.s[&d].parties[&party].squad_of(&a).is_none());
}

#[test]
fn a_member_back_in_contact_gets_squads_changed_meanwhile() {
    let mut n = Net::new();
    let (a, b, c) = (n.add("Ann"), n.add("Ben"), n.add("Cal"));
    let party = n.party_of(a, &[b, c]);
    alpha_bravo(&mut n, a, b, c, party);
    let out = n.hub.disconnect(2, b, n.now);
    n.route(out);
    let m = n.s.get_mut(&a).unwrap().create_squad(&party, "Charlie");
    n.sends(a, m);
    assert_eq!(n.squads(b, party).len(), 2, "missed while offline");
    let pub_b = n.s[&b].public();
    let (out, _) = n.hub.connect(100, pub_b, true, n.now + Duration::from_secs(30));
    n.route(out);
    assert_eq!(n.squads(b, party), n.squads(a, party));
}

#[test]
fn squad_only_messages_reach_the_squad_and_no_one_else() {
    let mut n = Net::new();
    let (a, b, c, d) = (n.add("Ann"), n.add("Ben"), n.add("Cal"), n.add("Dan"));
    let party = n.party_of(a, &[b, c, d]);
    let (alpha, _) = alpha_bravo(&mut n, a, b, c, party);
    for k in [a, b, c, d] {
        n.take(k);
    }

    // Ben (Alpha) to his squad: Ann (Alpha) gets it, marked; Cal (Bravo) and Dan (none) do not.
    let m = n.s[&b].to_squad(&party, Say::Preset(2)).unwrap();
    assert!(matches!(m, ClientMsg::ToParty { .. }), "an ordinary sealed party message to the relay");
    n.send(b, m);
    assert!(n.take(a).contains(&Event::Preset { party, from: b, index: 2, squad: true }));
    assert!(n.take(c).is_empty() && n.take(d).is_empty());
    for say in [Say::Emote(1), Say::Beacon { kind: BeaconKind::Mining }] {
        let m = n.s[&b].to_squad(&party, say).unwrap();
        n.send(b, m);
    }
    let got = n.take(a);
    assert!(got.contains(&Event::Emote { party, from: b, index: 1, squad: true }));
    assert!(got.contains(&Event::Beacon { from: b, party: Some(party), kind: BeaconKind::Mining, squad: true }));
    assert!(n.take(c).is_empty() && n.take(d).is_empty());

    // No squad, nothing to send to.
    assert!(n.s[&d].to_squad(&party, Say::Preset(0)).is_none());
    // A member outside Alpha naming Alpha is dropped: sender and receiver must both be in it.
    let forged = n.s[&c].to_party(&party, &PartyMsg::ToSquad { squad: alpha, say: Say::Preset(1) }).unwrap();
    n.send(c, forged);
    assert!(n.take(a).is_empty() && n.take(b).is_empty());
    // Party-wide is unchanged: everyone gets it, unmarked.
    let m = n.s[&b].to_party(&party, &PartyMsg::Preset(0)).unwrap();
    n.send(b, m);
    for k in [a, c, d] {
        assert!(n.take(k).contains(&Event::Preset { party, from: b, index: 0, squad: false }));
    }
}

#[test]
fn the_list_groups_my_squad_first_then_other_squads_then_no_squad() {
    let mut n = Net::new();
    let (a, b, c, d, e) = (n.add("Ann"), n.add("Ben"), n.add("Cal"), n.add("Dan"), n.add("Eve"));
    let party = n.party_of(a, &[b, c, d, e]);
    alpha_bravo(&mut n, a, b, c, party);
    let m = n.s.get_mut(&a).unwrap().create_squad(&party, "Charlie");
    n.sends(a, m);
    let groups = |n: &Net, who: Key| -> Vec<(Option<String>, Vec<Key>)> {
        n.s[&who].parties[&party].grouped(&who).into_iter().map(|(q, m)| (q.map(|q| q.name.clone()), m.iter().map(|p| p.identity).collect())).collect()
    };
    let s = |x: &str| Some(x.to_owned());
    // Cal (Bravo): his squad first, then Alpha, then the empty Charlie, then the rest.
    assert_eq!(groups(&n, c), vec![(s("Bravo"), vec![c]), (s("Alpha"), vec![a, b]), (s("Charlie"), vec![]), (None, vec![d, e])]);
    // Ben (Alpha) sees Alpha first.
    assert_eq!(groups(&n, b), vec![(s("Alpha"), vec![a, b]), (s("Bravo"), vec![c]), (s("Charlie"), vec![]), (None, vec![d, e])]);
    // Dan (no squad): squads in the leader's order, then no squad.
    assert_eq!(groups(&n, d), vec![(s("Alpha"), vec![a, b]), (s("Bravo"), vec![c]), (s("Charlie"), vec![]), (None, vec![d, e])]);
}
