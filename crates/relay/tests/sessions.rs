//! Client sessions talking through the relay hub (no network): friends,
//! party key hand-out, and key rolling when a member is removed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sc_cockpit_relay::hub::Hub;
use sc_cockpit_social::client::{Event, Session};
use sc_cockpit_social::codes;
use sc_cockpit_social::identity::Identity;
use sc_cockpit_social::payload::{MemberStatus, PartyMsg};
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
}

#[test]
fn friends_party_and_key_roll() {
    let mut n = Net { hub: Hub::default(), now: Instant::now(), s: HashMap::new(), events: HashMap::new() };
    let (a, b, c) = (n.add("Ann"), n.add("Ben"), n.add("Cal"));

    // Friends: Ann adds Ben by code, Ben accepts.
    let m = n.s.get_mut(&a).unwrap().add_friend(&codes::friend_code(&b));
    n.send(a, m);
    assert!(n.take(b).iter().any(|e| matches!(e, Event::FriendRequest { name, .. } if name == "Ann")));
    let (msgs, _) = n.s.get_mut(&b).unwrap().accept_friend(&a);
    for m in msgs {
        n.send(b, m);
    }
    assert!(n.take(a).iter().any(|e| matches!(e, Event::FriendAdded(f) if f.name == "Ben")));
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
