//! Two installs through a real relay on localhost: friend lookup, a sealed
//! friend request, a party joined by code with leader approval, the party key
//! handed over sealed, and a party message only members can read.

use futures_util::{SinkExt, StreamExt};
use sc_cockpit_social::codes;
use sc_cockpit_social::identity::Identity;
use sc_cockpit_social::payload::{Direct, MemberStatus, PartyMsg};
use sc_cockpit_social::seal::{self, SecretKey};
use sc_cockpit_social::wire::{self, ClientMsg, ServerMsg};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn recv(ws: &mut Ws) -> ServerMsg {
    loop {
        let m = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await.expect("reply in time").expect("open").expect("ok");
        if let Message::Binary(b) = m {
            return wire::decode(&b).expect("decodes");
        }
    }
}

async fn send(ws: &mut Ws, m: &ClientMsg) {
    ws.send(Message::binary(wire::encode(m))).await.unwrap();
}

async fn login(url: &str, id: &Identity) -> Ws {
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ServerMsg::Challenge { nonce } = recv(&mut ws).await else { panic!("no challenge") };
    send(&mut ws, &ClientMsg::Hello { public: id.public(), sig: id.sign_hello(&nonce), visible: true }).await;
    assert_eq!(recv(&mut ws).await, ServerMsg::Welcome { parties: vec![] });
    ws
}

#[tokio::test]
async fn friends_and_party_end_to_end() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(sc_cockpit_relay::server::serve(listener));

    // A wrong signature is refused.
    let (mut bad, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let ServerMsg::Challenge { .. } = recv(&mut bad).await else { panic!() };
    let x = Identity::generate();
    send(&mut bad, &ClientMsg::Hello { public: x.public(), sig: x.sign_hello(&[0; 32]), visible: true }).await;
    assert!(matches!(recv(&mut bad).await, ServerMsg::Refused { .. }));

    let (alice, bob) = (Identity::generate(), Identity::generate());
    let mut a = login(&url, &alice).await;
    let mut b = login(&url, &bob).await;

    // Alice finds Bob by friend code and sends a sealed friend request.
    send(&mut a, &ClientMsg::Lookup { code: codes::friend_code(&bob.public().identity) }).await;
    let ServerMsg::Found { public } = recv(&mut a).await else { panic!("not found") };
    assert_eq!(public, bob.public());
    let ab = seal::pair_key(&alice, &public).unwrap();
    let aad = seal::direct_aad(&alice.public().identity, &public.identity);
    let req = postcard::to_stdvec(&Direct::FriendRequest).unwrap();
    send(&mut a, &ClientMsg::Direct { to: public.identity, blob: seal::seal(&ab, &aad, &req) }).await;
    let ServerMsg::DirectFrom { from, blob } = recv(&mut b).await else { panic!() };
    let ba = seal::pair_key(&bob, &from).unwrap();
    let opened = seal::open(&ba, &seal::direct_aad(&from.identity, &bob.public().identity), &blob).unwrap();
    assert_eq!(postcard::from_bytes::<Direct>(&opened).unwrap(), Direct::FriendRequest);
    // After acceptance the name travels sealed: the relay never sees it.
    let name = postcard::to_stdvec(&Direct::Name { name: "Alice".into() }).unwrap();
    send(&mut a, &ClientMsg::Direct { to: public.identity, blob: seal::seal(&ab, &aad, &name) }).await;
    let ServerMsg::DirectFrom { blob, .. } = recv(&mut b).await else { panic!() };
    assert!(!blob.windows(5).any(|w| w == b"Alice"), "the relay saw only sealed bytes");

    // Alice makes a party; Bob asks to join with the code; Alice admits him.
    send(&mut a, &ClientMsg::CreateParty { open: true }).await;
    let ServerMsg::PartyCreated { party, code: Some(code) } = recv(&mut a).await else { panic!() };
    assert!(matches!(recv(&mut a).await, ServerMsg::Members { .. }));
    send(&mut b, &ClientMsg::JoinByCode { code }).await;
    assert_eq!(recv(&mut b).await, ServerMsg::JoinPending);
    let ServerMsg::JoinRequest { from: joiner, .. } = recv(&mut a).await else { panic!() };
    send(&mut a, &ClientMsg::Admit { party, member: joiner.identity }).await;
    assert!(matches!(recv(&mut a).await, ServerMsg::Members { members, .. } if members.len() == 2));
    assert!(matches!(recv(&mut b).await, ServerMsg::Members { members, .. } if members.len() == 2));

    // The leader hands over the party key, sealed with the pair key.
    let party_key = SecretKey::random();
    let pk = postcard::to_stdvec(&Direct::PartyKey { party, epoch: 1, key: party_key.clone() }).unwrap();
    send(&mut a, &ClientMsg::Direct { to: joiner.identity, blob: seal::seal(&ab, &aad, &pk) }).await;
    let ServerMsg::DirectFrom { blob, .. } = recv(&mut b).await else { panic!() };
    let Direct::PartyKey { key, epoch, .. } = postcard::from_bytes(&seal::open(&ba, &seal::direct_aad(&alice.public().identity, &bob.public().identity), &blob).unwrap()).unwrap() else { panic!() };

    // Bob's status reaches Alice sealed with the party key.
    let status = PartyMsg::Status(MemberStatus { name: "Bob".into(), ship: Some("generic".into()), location_hidden: true, ..Default::default() });
    let blob = seal::seal(&key, &seal::party_aad(&party, epoch, &bob.public().identity), &postcard::to_stdvec(&status).unwrap());
    send(&mut b, &ClientMsg::ToParty { party, epoch, blob }).await;
    let ServerMsg::FromParty { from, epoch, blob, .. } = recv(&mut a).await else { panic!() };
    let got: PartyMsg = postcard::from_bytes(&seal::open(&party_key, &seal::party_aad(&party, epoch, &from), &blob).unwrap()).unwrap();
    assert_eq!(got, status);

    // Bob drops off: Alice is told he is offline; he stays a member for two minutes.
    drop(b);
    assert!(matches!(recv(&mut a).await, ServerMsg::Members { members, offline, .. } if members.len() == 2 && offline == vec![bob.public().identity]));
}
