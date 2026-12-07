//! The relay connection (`ws://` or `wss://`, certificates checked against the
//! system store): a tokio thread that runs the client session against
//! the relay, takes commands from the UI and sends back snapshots of what to
//! show. Reconnects with a growing delay. The relay holds parties for two
//! minutes after a drop, so a quick reconnect keeps them; friends are stored locally.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sc_cockpit_social::client::{Event, Friend, FriendStatus, Session};
use sc_cockpit_social::codes;
use sc_cockpit_social::identity::{Identity, Public};
use sc_cockpit_social::payload::{self, Away, BeaconKind, Direct, MemberStatus, PartyMsg, Say};
use sc_cockpit_social::wire::{self, ClientMsg, ServerMsg};
use sc_cockpit_social::{Key, PartyId};
use tokio_tungstenite::tungstenite::Message;

use crate::social_cfg::BeaconReceive;

#[derive(Debug, Clone)]
pub enum Cmd {
    AddFriend(String),
    AcceptFriend(Key),
    DeclineFriend(Key),
    Unfriend(Key),
    /// Block locally: hide them and drop the friendship (SPEC §8).
    Block(Key),
    Unblock(Key),
    /// A friend's local org tag (empty clears it); never sent.
    SetOrg(Key, String),
    CreateParty { open: bool },
    Join(String),
    Admit(PartyId, Key),
    DeclineJoin(PartyId, Key),
    Remove(PartyId, Key),
    Leave(PartyId),
    SetOpen(PartyId, bool),
    Status(MemberStatus),
    /// Away (game closed and the app idle 5 minutes) or back online.
    Away(Away),
    /// The bool: to my squad only.
    Preset(PartyId, u16, bool),
    Emote(PartyId, u16, bool),
    /// The bool: to my squad only (then not to friends).
    Beacon(BeaconKind, bool),
    /// Leader: squads (SPEC §8).
    CreateSquad(PartyId, String),
    RenameSquad(PartyId, u32, String),
    RemoveSquad(PartyId, u32),
    /// Put a member in a squad, or in none.
    AssignSquad(PartyId, Key, Option<u32>),
    Invite(Key, PartyId),
    AcceptInvite(Key, PartyId),
    DeclineInvite(Key, PartyId),
    /// Ask to join the party a friend is in (one step; the leader approves).
    JoinFriend(Key),
    /// Leader: let friends of members skip approval (off by default).
    FriendsSkip(PartyId, bool),
    /// Answer a friend's beacon by asking to join their party.
    AcceptBeacon(Key, PartyId),
    DismissBeacon(Key),
    /// Which beacon categories to receive (changed without reconnecting).
    Receive(BeaconReceive),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Online,
    Retrying(String),
}

#[derive(Debug, Clone)]
pub struct MemberView {
    pub identity: Key,
    pub label: String,
    pub leader: bool,
    pub me: bool,
    pub status: Option<MemberStatus>,
    pub presence: Presence,
    /// The squad they are in.
    pub squad: Option<u32>,
}

/// A squad as the party list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SquadView {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct PartyView {
    pub id: PartyId,
    pub code: Option<String>,
    pub i_lead: bool,
    /// Friends of members join without approval (leader's option).
    pub friends_skip: bool,
    /// In display order: my squad's members first, then the other squads',
    /// then those in no squad (`PartyState::grouped`).
    pub members: Vec<MemberView>,
    /// The same members by group: (squad, members); the last group is
    /// `None`, members in no squad.
    pub groups: Vec<(Option<SquadView>, Vec<MemberView>)>,
    /// Every squad, in the leader's order.
    pub squads: Vec<SquadView>,
    pub my_squad: Option<u32>,
}

/// A friend's beacon that names their party.
#[derive(Debug, Clone)]
pub struct BeaconView {
    pub from: Key,
    pub label: String,
    pub kind: BeaconKind,
    pub party: PartyId,
}

/// A party invite from a friend, with the seconds left to answer it.
#[derive(Debug, Clone)]
pub struct InviteView {
    pub from: Key,
    pub label: String,
    pub party: PartyId,
    pub secs_left: u64,
}

#[derive(Debug, Clone)]
pub struct View {
    pub blocked: Vec<Key>,
    pub invites: Vec<InviteView>,
    /// Beacons from friends that can be answered by joining their party.
    pub beacons: Vec<BeaconView>,
    pub link: Link,
    pub my_code: String,
    pub friends: Vec<(Friend, bool)>,
    /// What online friends last said: away, their party, open or not.
    pub friend_status: BTreeMap<Key, FriendStatus>,
    pub requests: Vec<Public>,
    pub parties: Vec<PartyView>,
    /// (party, who, "friend of ..." when a member vouched).
    pub join_requests: Vec<(PartyId, Public, Option<String>)>,
    /// Newest last.
    pub notices: VecDeque<String>,
    /// For the overlay: (sequence number, text), newest last.
    pub toasts: Vec<(u64, String)>,
}

pub struct Config {
    pub relay: String,
    pub name: String,
    pub visible: bool,
    pub identity: Identity,
    pub data: crate::social_cfg::SocialData,
    pub friends_path: Option<PathBuf>,
    pub receive: BeaconReceive,
}

struct Ui {
    online: BTreeMap<Key, bool>,
    notices: VecDeque<String>,
    link: Link,
    last_status: Option<MemberStatus>,
    receive: BeaconReceive,
    away: Away,
    /// The status last sent to friends.
    friend_status_sent: Option<Direct>,
    /// Beacons from friends naming a party we could join: (from, kind, party, until).
    beacons: Vec<(Key, BeaconKind, PartyId, std::time::Instant)>,
    toasts: VecDeque<(u64, String)>,
    toast_seq: u64,
}

fn label(friends: &BTreeMap<Key, Friend>, statuses: Option<&MemberStatus>, k: &Key) -> String {
    let tag = codes::tag(k);
    let name = statuses.map(|s| s.name.clone()).filter(|n| !n.is_empty()).or_else(|| friends.get(k).map(|f| f.name.clone()).filter(|n| !n.is_empty()));
    // The org tag is the user's own local note about a friend.
    let org = friends.get(k).map(|f| f.org.as_str()).filter(|o| !o.is_empty()).map(|o| format!(" [{o}]")).unwrap_or_default();
    match name {
        Some(n) => format!("{n}{org} #{tag}"),
        None => format!("#{tag}{org}"),
    }
}

fn view(s: &Session, ui: &Ui) -> View {
    let me = s.public().identity;
    let parties = s
        .parties
        .iter()
        .map(|(id, p)| {
            let groups: Vec<(Option<SquadView>, Vec<MemberView>)> = p
                .grouped(&me)
                .into_iter()
                .map(|(sq, members)| {
                    let members = members
                        .iter()
                        // Blocked members are hidden (SPEC §8).
                        .filter(|m| !s.blocked.contains(&m.identity))
                        .map(|m| MemberView {
                            identity: m.identity,
                            label: if m.identity == me { "you".into() } else { label(&s.friends, p.statuses.get(&m.identity), &m.identity) },
                            leader: p.leader == Some(m.identity),
                            me: m.identity == me,
                            status: p.statuses.get(&m.identity).cloned(),
                            presence: presence(p.offline.contains(&m.identity), p.statuses.get(&m.identity)),
                            squad: sq.map(|q| q.id),
                        })
                        .collect();
                    (sq.map(|q| SquadView { id: q.id, name: q.name.clone() }), members)
                })
                .collect();
            PartyView {
                id: *id,
                code: p.code.clone(),
                i_lead: p.leader == Some(me),
                friends_skip: p.friends_skip,
                members: groups.iter().flat_map(|(_, m)| m.iter().cloned()).collect(),
                groups,
                squads: p.squads.iter().map(|q| SquadView { id: q.id, name: q.name.clone() }).collect(),
                my_squad: p.squad_of(&me).map(|q| q.id),
            }
        })
        .collect();
    let now = std::time::Instant::now();
    View {
        blocked: s.blocked.iter().copied().collect(),
        beacons: ui
            .beacons
            .iter()
            .filter(|(_, _, p, until)| *until > now && !s.parties.contains_key(p))
            .map(|(from, kind, party, _)| BeaconView { from: *from, label: label(&s.friends, None, from), kind: *kind, party: *party })
            .collect(),
        invites: s
            .invites
            .iter()
            .filter(|i| i.until > now)
            .map(|i| InviteView { from: i.from, label: label(&s.friends, None, &i.from), party: i.party, secs_left: i.until.saturating_duration_since(now).as_secs() })
            .collect(),
        link: ui.link.clone(),
        my_code: codes::friend_code(&me),
        friends: s.friends.values().map(|f| (f.clone(), ui.online.get(&f.public.identity).copied().unwrap_or(false))).collect(),
        friend_status: s.friend_status.clone(),
        requests: s.requests.values().cloned().collect(),
        parties,
        join_requests: s
            .join_requests
            .iter()
            .map(|j| (j.party, j.from, j.friend_of.map(|k| if k == me { "yours".to_owned() } else { label(&s.friends, None, &k) })))
            .collect(),
        notices: ui.notices.clone(),
        toasts: ui.toasts.iter().cloned().collect(),
    }
}

/// A member's state as SPEC §8 names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    /// Game closed and app idle for 5 minutes.
    Away,
    /// No contact; removed after 2 minutes.
    Offline,
}

fn presence(offline: bool, st: Option<&MemberStatus>) -> Presence {
    match (offline, st.and_then(|s| s.away)) {
        (true, _) => Presence::Offline,
        (false, Some(Away::Away)) => Presence::Away,
        _ => Presence::Online,
    }
}

/// What a received preset shows: its text, never its number. An index this
/// build does not know is dropped.
fn preset_notice(friends: &BTreeMap<Key, Friend>, statuses: Option<&MemberStatus>, from: &Key, index: u16) -> Option<String> {
    payload::preset_text(index).map(|t| format!("{}: {t}", label(friends, statuses, from)))
}

/// A received beacon, or `None` when its category is switched off (the
/// default): then it is dropped unseen.
fn beacon_notice(receive: BeaconReceive, friends: &BTreeMap<Key, Friend>, from: &Key, kind: BeaconKind) -> Option<String> {
    receive.wants(kind).then(|| format!("beacon from {}: {}", label(friends, None, from), beacon_name(kind)))
}

/// Marks a notice that came to our squad only.
fn squad_mark(squad: bool, text: String) -> String {
    if squad { format!("[squad] {text}") } else { text }
}

pub fn beacon_name(kind: BeaconKind) -> &'static str {
    match kind {
        BeaconKind::Medical => "medical",
        BeaconKind::Reinforcements => "reinforcements",
        BeaconKind::Mining => "mining",
        BeaconKind::Fuel => "fuel",
    }
}

/// What a received emote shows: "<name> waves". Unknown index: dropped.
fn emote_notice(friends: &BTreeMap<Key, Friend>, statuses: Option<&MemberStatus>, from: &Key, index: u16) -> Option<String> {
    payload::emote_text(index).map(|t| format!("{} {t}", label(friends, statuses, from)))
}

/// Something for the notification overlay (SPEC §8: join requests to the
/// leader, invites from friends, beacons from friends or the party).
fn toast(ui: &mut Ui, text: String) {
    ui.toast_seq += 1;
    ui.toasts.push_back((ui.toast_seq, text));
    while ui.toasts.len() > 8 {
        ui.toasts.pop_front();
    }
}

fn notice(ui: &mut Ui, text: String) {
    ui.notices.push_back(text);
    while ui.notices.len() > 6 {
        ui.notices.pop_front();
    }
}

/// Start the thread. Drop the command sender to stop it.
pub fn start(cfg: Config) -> (async_channel::Sender<Cmd>, async_channel::Receiver<View>) {
    let (cmd_tx, cmd_rx) = async_channel::unbounded::<Cmd>();
    let (view_tx, view_rx) = async_channel::bounded::<View>(4);
    std::thread::spawn(move || {
        // TLS for wss:// relays: rustls with the system's certificate store.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
        rt.block_on(run(cfg, cmd_rx, view_tx));
    });
    (cmd_tx, view_rx)
}

async fn run(cfg: Config, cmds: async_channel::Receiver<Cmd>, views: async_channel::Sender<View>) {
    let Config { relay, name, visible, identity, data, friends_path, receive } = cfg;
    let mut s = Session::new(identity, &name, data.friends);
    s.blocked = data.blocked.into_iter().collect();
    let mut ui = Ui { online: BTreeMap::new(), notices: VecDeque::new(), link: Link::Connecting, last_status: None, receive, away: Away::Online, friend_status_sent: None, beacons: Vec::new(), toasts: VecDeque::new(), toast_seq: 0 };
    let mut delay = Duration::from_secs(2);
    loop {
        ui.link = Link::Connecting;
        let _ = views.force_send(view(&s, &ui));
        let result = session(&relay, visible, &mut s, &mut ui, &cmds, &views, friends_path.as_ref()).await;
        if cmds.is_closed() {
            return;
        }
        // Presence and pending join requests are forgotten on disconnect.
        // Parties are kept: the relay holds them for two minutes (Welcome says which).
        ui.online.clear();
        ui.friend_status_sent = None;
        let reason = match result {
            Ok(()) => "connection closed".to_owned(),
            Err(e) => e,
        };
        if matches!(ui.link, Link::Online) {
            delay = Duration::from_secs(2);
        }
        eprintln!("social: relay connection: {reason}");
        ui.link = Link::Retrying(format!("{reason}; retrying in {} s", delay.as_secs()));
        let _ = views.force_send(view(&s, &ui));
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(60));
    }
}

/// `--relay-check`: connect, read the challenge, report. Sends nothing.
pub fn check(url: &str) -> Result<(), String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let (mut ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(url)).await.map_err(|_| "no answer within 10 s".to_owned())?.map_err(|e| e.to_string())?;
        let first = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.map_err(|_| "connected, but no challenge within 10 s".to_owned())?;
        match first {
            Some(Ok(Message::Binary(b))) if matches!(wire::decode::<ServerMsg>(&b), Some(ServerMsg::Challenge { .. })) => {
                let _ = ws.close(None).await;
                Ok(())
            }
            _ => Err("connected, but the server did not speak the relay protocol".into()),
        }
    })
}

fn save(s: &Session, path: Option<&PathBuf>) {
    if let Some(p) = path {
        let data = crate::social_cfg::SocialData { friends: s.friends.values().cloned().collect(), blocked: s.blocked.iter().copied().collect() };
        if let Err(e) = crate::social_cfg::save_friends(p, &data) {
            eprintln!("social: {e}");
        }
    }
}

async fn session(
    relay: &str,
    visible: bool,
    s: &mut Session,
    ui: &mut Ui,
    cmds: &async_channel::Receiver<Cmd>,
    views: &async_channel::Sender<View>,
    friends_path: Option<&PathBuf>,
) -> Result<(), String> {
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(relay)).await.map_err(|_| "relay did not answer".to_owned())?.map_err(|e| e.to_string())?;
    let first = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.map_err(|_| "no challenge".to_owned())?;
    let Some(Ok(Message::Binary(b))) = first else { return Err("no challenge".into()) };
    let Some(ServerMsg::Challenge { nonce }) = wire::decode(&b) else { return Err("unexpected first message".into()) };
    ws.send(Message::binary(wire::encode(&s.hello(&nonce, visible)))).await.map_err(|e| e.to_string())?;
    // Expiry (invites) is checked on this beat; the view is refreshed with it.
    let mut beat = tokio::time::interval(Duration::from_secs(5));
    loop {
        let mut out: Vec<ClientMsg> = Vec::new();
        let now = std::time::Instant::now();
        s.tick(now);
        ui.beacons.retain(|(.., until)| *until > now);
        tokio::select! {
            _ = beat.tick() => {}
            incoming = ws.next() => {
                let m = match incoming {
                    Some(Ok(Message::Binary(b))) => wire::decode::<ServerMsg>(&b).ok_or("undecodable message from relay")?,
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.to_string()),
                };
                let (msgs, evs) = s.on_server(m);
                out.extend(msgs);
                let mut friends_changed = false;
                for e in evs {
                    match e {
                        Event::Welcome => ui.link = Link::Online,
                        Event::Refused(r) => return Err(format!("relay refused: {r}")),
                        Event::Presence { identity, online } => {
                            let was = ui.online.insert(identity, online).unwrap_or(false);
                            if online && !was && visible {
                                // A friend came online: our current name (renames reach them this way).
                                out.extend(s.name_to(&identity));
                                if let Some(st) = &ui.friend_status_sent {
                                    out.extend(s.to_friend(&identity, st));
                                }
                            }
                        }
                        Event::FriendRequest { from } => notice(ui, format!("friend request from #{} (their name shows once you accept)", codes::tag(&from.identity))),
                        Event::FriendRenamed(_) => friends_changed = true,
                        Event::FriendAdded(f) => {
                            friends_changed = true;
                            notice(ui, format!("{} is now a friend", f.name));
                        }
                        Event::FriendRemoved(_) => friends_changed = true,
                        Event::FriendDeclined(_) => notice(ui, "friend request declined".into()),
                        Event::LookupFailed => notice(ui, "no one online with that friend code".into()),
                        Event::LookupBlocked => notice(ui, "you blocked that person; unblock them on the SOCIAL page first".into()),
                        Event::JoinRequest { from, friend_of, .. } => {
                            let by = friend_of.map(|k| format!(" (friend of {})", if k == s.public().identity { "yours".into() } else { label(&s.friends, None, &k) })).unwrap_or_default();
                            toast(ui, format!("#{} asks to join your party{by}", codes::tag(&from.identity)));
                            notice(ui, format!("#{} asks to join your party{by}", codes::tag(&from.identity)));
                        }
                        Event::JoinPending => notice(ui, "join request sent; waiting for the leader".into()),
                        Event::NoSuchParty => notice(ui, "no party with that code".into()),
                        Event::Declined(_) => notice(ui, "the leader declined your join request".into()),
                        Event::PartyGone(_) => notice(ui, "you are no longer in the party".into()),
                        Event::Beacon { from, kind, party, squad } => {
                            if let Some(n) = beacon_notice(ui.receive, &s.friends, &from, kind).map(|n| squad_mark(squad, n)) {
                                toast(ui, n.clone());
                                notice(ui, n);
                                // A friend's beacon naming a party we are not in: ACCEPT asks to join it.
                                if let Some(p) = party.filter(|p| !s.parties.contains_key(p) && s.friends.contains_key(&from)) {
                                    ui.beacons.retain(|(f, ..)| *f != from);
                                    ui.beacons.push((from, kind, p, std::time::Instant::now() + Duration::from_secs(sc_cockpit_social::client::INVITE_SECS.into())));
                                }
                            }
                        }
                        Event::AskToJoin { from, .. } => notice(ui, format!("{} asks to join your party; the leader approves", label(&s.friends, None, &from))),
                        Event::Invite { from, .. } => {
                            let who = label(&s.friends, None, &from);
                            toast(ui, format!("{who} invites you to a party"));
                            notice(ui, format!("{who} invites you to a party (answer on the SOCIAL page within 10 minutes)"));
                        }
                        Event::Preset { party, from, index, squad } => {
                            let st = s.parties.get(&party).and_then(|p| p.statuses.get(&from));
                            if let Some(n) = preset_notice(&s.friends, st, &from, index) {
                                notice(ui, squad_mark(squad, n));
                            }
                        }
                        Event::Emote { party, from, index, squad } => {
                            let st = s.parties.get(&party).and_then(|p| p.statuses.get(&from));
                            if let Some(n) = emote_notice(&s.friends, st, &from, index) {
                                notice(ui, squad_mark(squad, n));
                            }
                        }
                        Event::Limited => notice(ui, "slow down: the relay limited a request".into()),
                        Event::Denied => notice(ui, "the relay did not allow that".into()),
                        Event::PartyChanged(party) => {
                            // Send our status to the party once we hold its key.
                            if let Some(st) = &ui.last_status {
                                out.extend(s.to_party(&party, &PartyMsg::Status(st.clone())));
                            }
                        }
                        _ => {}
                    }
                }
                if friends_changed {
                    save(s, friends_path);
                }
            }
            cmd = cmds.recv() => {
                let Ok(cmd) = cmd else { return Ok(()) };
                match cmd {
                    Cmd::AddFriend(code) => out.push(s.add_friend(&code)),
                    Cmd::AcceptFriend(k) => {
                        let (m, _) = s.accept_friend(&k);
                        out.extend(m);
                        save(s, friends_path);
                    }
                    Cmd::DeclineFriend(k) => out.extend(s.decline_friend(&k)),
                    Cmd::Block(k) => {
                        let (m, _) = s.block(&k);
                        out.extend(m);
                        save(s, friends_path);
                    }
                    Cmd::SetOrg(k, org) => {
                        if s.set_org(&k, &org) {
                            save(s, friends_path);
                        }
                    }
                    Cmd::Unblock(k) => {
                        s.unblock(&k);
                        save(s, friends_path);
                    }
                    Cmd::Unfriend(k) => {
                        let (m, _) = s.unfriend(&k);
                        out.extend(m);
                        save(s, friends_path);
                    }
                    Cmd::CreateParty { open } => out.push(s.create_party(open)),
                    Cmd::Join(code) => out.push(ClientMsg::JoinByCode { code }),
                    Cmd::Admit(p, k) => out.push(s.answer_join(&p, &k, true)),
                    Cmd::DeclineJoin(p, k) => out.push(s.answer_join(&p, &k, false)),
                    Cmd::FriendsSkip(p, on) => out.extend(s.set_friends_skip(&p, on)),
                    Cmd::Remove(p, k) => out.push(ClientMsg::Remove { party: p, member: k, block: true }),
                    Cmd::Leave(p) => out.push(ClientMsg::Leave { party: p }),
                    Cmd::SetOpen(p, open) => out.push(ClientMsg::SetOpen { party: p, open }),
                    Cmd::Away(a) => {
                        if ui.away != a {
                            ui.away = a;
                            // Tell the party at once; telemetry may have stopped with the game.
                            let st = MemberStatus { away: Some(a), ..ui.last_status.clone().unwrap_or_default() };
                            for p in s.parties.keys().copied().collect::<Vec<_>>() {
                                out.extend(s.to_party(&p, &PartyMsg::Status(st.clone())));
                            }
                            ui.last_status = Some(st);
                        }
                    }
                    Cmd::Status(mut st) => {
                        st.away = Some(ui.away);
                        if ui.last_status.as_ref() != Some(&st) {
                            for p in s.parties.keys().copied().collect::<Vec<_>>() {
                                out.extend(s.to_party(&p, &PartyMsg::Status(st.clone())));
                            }
                            ui.last_status = Some(st);
                        }
                    }
                    Cmd::Preset(p, i, false) => out.extend(s.to_party(&p, &PartyMsg::Preset(i))),
                    Cmd::Emote(p, i, false) => out.extend(s.to_party(&p, &PartyMsg::Emote(i))),
                    Cmd::Preset(p, i, true) => out.extend(s.to_squad(&p, Say::Preset(i))),
                    Cmd::Emote(p, i, true) => out.extend(s.to_squad(&p, Say::Emote(i))),
                    Cmd::Beacon(kind, true) => {
                        // To my squad in each party where I have one; not to friends.
                        for p in s.parties.keys().copied().collect::<Vec<_>>() {
                            out.extend(s.to_squad(&p, Say::Beacon { kind }));
                        }
                    }
                    Cmd::CreateSquad(p, name) => out.extend(s.create_squad(&p, &name)),
                    Cmd::RenameSquad(p, id, name) => out.extend(s.rename_squad(&p, id, &name)),
                    Cmd::RemoveSquad(p, id) => out.extend(s.remove_squad(&p, id)),
                    Cmd::AssignSquad(p, k, id) => out.extend(s.assign_squad(&p, &k, id)),
                    Cmd::Beacon(kind, false) => {
                        for p in s.parties.keys().copied().collect::<Vec<_>>() {
                            out.extend(s.to_party(&p, &PartyMsg::Beacon { kind }));
                        }
                        for f in s.friends.keys().copied().collect::<Vec<_>>() {
                            if ui.online.get(&f).copied().unwrap_or(false) {
                                out.extend(s.to_friend(&f, &s.beacon(kind)));
                            }
                        }
                    }
                    Cmd::Receive(r) => ui.receive = r,
                    Cmd::Invite(friend, party) => {
                        let m = s.invite(&friend, &party);
                        if m.is_empty() {
                            notice(ui, "only the leader can invite to a private party".into());
                        }
                        out.extend(m);
                    }
                    Cmd::AcceptInvite(from, party) => match s.accept_invite(&from, &party) {
                        Some(m) => out.push(m),
                        None => notice(ui, "that invite has expired".into()),
                    },
                    Cmd::DeclineInvite(from, party) => s.decline_invite(&from, &party),
                    Cmd::JoinFriend(k) => {
                        let m = s.join_friend(&k);
                        if m.is_empty() {
                            notice(ui, "that friend is not in a party now".into());
                        }
                        out.extend(m);
                    }
                    Cmd::AcceptBeacon(from, party) => {
                        ui.beacons.retain(|(f, ..)| *f != from);
                        out.extend(s.ask_to_join(&from, &party));
                    }
                    Cmd::DismissBeacon(from) => ui.beacons.retain(|(f, ..)| *f != from),
                }
            }
        }
        // Friends learn our status (away, party, open) whenever it changes;
        // with appear-offline nothing is sent.
        if visible && matches!(ui.link, Link::Online) {
            let st = s.my_status(ui.away);
            if ui.friend_status_sent.as_ref() != Some(&st) {
                for f in s.friends.keys().copied().collect::<Vec<_>>() {
                    if ui.online.get(&f).copied().unwrap_or(false) {
                        out.extend(s.to_friend(&f, &st));
                    }
                }
                ui.friend_status_sent = Some(st);
            }
        }
        for m in out {
            ws.send(Message::binary(wire::encode(&m))).await.map_err(|e| e.to_string())?;
        }
        let _ = views.force_send(view(s, ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_cockpit_social::identity::Identity;

    #[test]
    fn presets_show_their_text() {
        let k = Identity::generate().public().identity;
        let st = MemberStatus { name: "Ann".into(), ..Default::default() };
        let tag = codes::tag(&k);
        assert_eq!(preset_notice(&BTreeMap::new(), Some(&st), &k, 2), Some(format!("Ann #{tag}: Ready")));
        assert_eq!(preset_notice(&BTreeMap::new(), None, &k, 0), Some(format!("#{tag}: On my way")));
        assert_eq!(preset_notice(&BTreeMap::new(), None, &k, 999), None, "unknown index is dropped, not shown as a number");
    }

    #[test]
    fn toasts_are_numbered_and_capped() {
        let mut ui = Ui {
            online: BTreeMap::new(),
            notices: VecDeque::new(),
            link: Link::Online,
            last_status: None,
            receive: BeaconReceive::default(),
            away: Away::Online,
            friend_status_sent: None,
            beacons: Vec::new(),
            toasts: VecDeque::new(),
            toast_seq: 0,
        };
        for i in 0..10 {
            toast(&mut ui, format!("t{i}"));
        }
        assert_eq!(ui.toasts.len(), 8);
        assert_eq!(ui.toasts.back(), Some(&(10, "t9".to_owned())));
        assert_eq!(ui.toasts.front().map(|t| t.0), Some(3));
    }

    #[test]
    fn member_presence() {
        let away = MemberStatus { away: Some(Away::Away), ..Default::default() };
        assert_eq!(presence(false, None), Presence::Online);
        assert_eq!(presence(false, Some(&away)), Presence::Away);
        assert_eq!(presence(true, Some(&away)), Presence::Offline, "no contact wins");
        assert_eq!(presence(false, Some(&MemberStatus { away: Some(Away::Online), ..Default::default() })), Presence::Online);
    }

    #[test]
    fn emotes_show_as_actions() {
        let k = Identity::generate().public().identity;
        let st = MemberStatus { name: "Ann".into(), ..Default::default() };
        assert_eq!(emote_notice(&BTreeMap::new(), Some(&st), &k, 1), Some(format!("Ann #{} waves", codes::tag(&k))));
        assert_eq!(emote_notice(&BTreeMap::new(), None, &k, 500), None);
    }

    #[test]
    fn org_tag_shows_beside_a_friend() {
        let p = Identity::generate().public();
        let mut friends = BTreeMap::new();
        friends.insert(p.identity, Friend { public: p, name: "Ben".into(), org: "TEST".into() });
        assert_eq!(label(&friends, None, &p.identity), format!("Ben [TEST] #{}", codes::tag(&p.identity)));
        friends.get_mut(&p.identity).unwrap().org.clear();
        assert_eq!(label(&friends, None, &p.identity), format!("Ben #{}", codes::tag(&p.identity)));
    }

    #[test]
    fn squad_only_notices_are_marked() {
        assert_eq!(squad_mark(true, "Ann: Ready".into()), "[squad] Ann: Ready");
        assert_eq!(squad_mark(false, "Ann: Ready".into()), "Ann: Ready");
    }

    #[test]
    fn beacons_only_in_switched_on_categories() {
        let k = Identity::generate().public().identity;
        let mut r = BeaconReceive::default();
        assert_eq!(beacon_notice(r, &BTreeMap::new(), &k, BeaconKind::Medical), None, "off by default");
        r.toggle(BeaconKind::Medical);
        assert_eq!(beacon_notice(r, &BTreeMap::new(), &k, BeaconKind::Medical), Some(format!("beacon from #{}: medical", codes::tag(&k))));
        assert_eq!(beacon_notice(r, &BTreeMap::new(), &k, BeaconKind::Fuel), None);
    }
}
