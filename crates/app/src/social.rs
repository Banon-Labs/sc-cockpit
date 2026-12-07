//! Social on the dashboard (SPEC §6, §8): a small panel on every context page
//! and the full SOCIAL page. Social is off until the user turns it on here;
//! only then does anything go to the relay.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use sc_cockpit_social::client::FriendStatus;
use sc_cockpit_social::identity::Identity;
use sc_cockpit_social::payload::{Away, BeaconKind, MemberStatus, PRESETS};

use crate::social_cfg::{self, SocialSettings};
use crate::social_net::{self, Cmd, Link, Presence, SquadView, View};
use crate::textfield::TextField;

const BEACONS: &[(BeaconKind, &str)] = &[(BeaconKind::Medical, "Medical"), (BeaconKind::Reinforcements, "Reinforcements"), (BeaconKind::Mining, "Mining"), (BeaconKind::Fuel, "Fuel")];

pub struct Social {
    /// The small panel's body (context pages).
    pub small: gtk::Box,
    /// The SOCIAL page's body.
    pub page: gtk::Box,
    settings: RefCell<SocialSettings>,
    settings_path: Option<PathBuf>,
    relay_override: Option<String>,
    cmd: RefCell<Option<async_channel::Sender<Cmd>>>,
    view: RefCell<Option<View>>,
    note: RefCell<String>,
    last_status: Cell<Option<Instant>>,
    /// The game server (shard) from `Game.log` while the game runs.
    server: RefCell<Option<String>>,
    /// Whose org tag the org field sets: a friend, or `None` for the user's own.
    org_target: RefCell<Option<sc_cockpit_social::Key>>,
    game_running: Cell<bool>,
    /// The last click or pointer movement on the dashboard.
    last_input: Cell<Instant>,
    away: Cell<Away>,
    /// The notification overlay, made on the first toast (none without layer-shell).
    overlay: RefCell<Option<Rc<crate::overlay::Overlay>>>,
    /// The newest toast already handed to the overlay.
    toast_seen: Cell<u64>,
    me: RefCell<std::rc::Weak<Social>>,
    /// Built once: their text survives re-rendering.
    fields: RefCell<Vec<Rc<TextField>>>,
    /// Leader: the squad the squad-name field renames; `None` makes a new one.
    squad_target: Cell<Option<u32>>,
    /// Presets, emotes and beacons go to my squad only.
    squad_only: Cell<bool>,
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class(class);
    l.set_xalign(0.0);
    l.set_wrap(true);
    l
}

fn button(text: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("hdr-btn");
    b.set_focus_on_click(false);
    b
}

/// Away after this long without input on the dashboard while the game is closed.
pub const AWAY_AFTER: Duration = Duration::from_secs(5 * 60);

/// SPEC §8: away = game closed and app idle for 5 minutes.
pub fn away_state(game_running: bool, idle: Duration) -> Away {
    if !game_running && idle >= AWAY_AFTER { Away::Away } else { Away::Online }
}

/// The marker before a party member's name.
fn presence_mark(p: Presence) -> &'static str {
    match p {
        Presence::Online => "● ",
        Presence::Away => "◐ away · ",
        Presence::Offline => "○ offline (removed after 2 min) · ",
    }
}

/// The marker before a friend: online, away or offline.
fn friend_mark(online: bool, fs: Option<&FriendStatus>) -> &'static str {
    match (online, fs.map(|s| s.away)) {
        (false, _) => "○",
        (true, Some(Away::Away)) => "◐ away ·",
        (true, _) => "●",
    }
}

/// " · in your party" / " · in an open party" / " · in a private party".
fn friend_party_note(fs: Option<&FriendStatus>, v: &View) -> String {
    match fs.and_then(|s| s.party.map(|p| (p, s.open))) {
        Some((p, _)) if v.parties.iter().any(|x| x.id == p) => " · in your party".into(),
        Some((_, true)) => " · in an open party".into(),
        Some((_, false)) => " · in a private party".into(),
        None => String::new(),
    }
}

/// " (friend of Ben #7K2Q)" when a member vouched for a join request.
fn friend_of_note(by: &Option<String>) -> String {
    by.as_ref().map(|b| format!(" (friend of {b})")).unwrap_or_default()
}

/// " [ORG]" for a non-empty local org tag.
fn org_suffix(org: &str) -> String {
    if org.is_empty() { String::new() } else { format!(" [{org}]") }
}

/// The squad after `cur` in the leader's order; after the last, none; from
/// none, the first. What the leader's SQUAD button on a member steps to.
fn next_squad(squads: &[SquadView], cur: Option<u32>) -> Option<u32> {
    match cur {
        None => squads.first().map(|q| q.id),
        Some(id) => squads.iter().skip_while(|q| q.id != id).nth(1).map(|q| q.id),
    }
}

/// A squad group's heading in the party list.
fn squad_heading(sq: Option<&SquadView>, mine: Option<u32>) -> String {
    match sq {
        Some(q) if Some(q.id) == mine => format!("SQUAD {} (yours)", q.name),
        Some(q) => format!("SQUAD {}", q.name),
        None => "NO SQUAD".into(),
    }
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn status_line(s: &MemberStatus) -> String {
    let mut parts = Vec::new();
    if let Some(ship) = &s.ship {
        parts.push(ship.clone());
    }
    if let Some(sh) = s.shields {
        parts.push(if sh { "shields up".into() } else { "shields down".into() });
    }
    if let Some(m) = &s.flight_mode {
        parts.push(m.clone());
    }
    if let Some(sp) = s.speed.filter(|v| v.is_finite()) {
        parts.push(format!("{sp:.0} m/s"));
    }
    match (&s.location, s.location_hidden, &s.star_system) {
        (_, true, Some(sys)) => parts.push(format!("{sys} (location hidden)")),
        (_, true, None) => parts.push("location hidden".into()),
        (Some(l), false, _) => parts.push(l.clone()),
        (None, false, Some(sys)) => parts.push(sys.clone()),
        _ => {}
    }
    if s.server_hidden {
        parts.push("server hidden".into());
    } else if let Some(sv) = &s.server {
        parts.push(format!("server {sv}"));
    }
    if parts.is_empty() { "no status yet".into() } else { parts.join(" · ") }
}

/// The status as it goes to the party: the player's name, the game server
/// from `Game.log`, and the hide switches applied.
fn outgoing(mut st: MemberStatus, cfg: &SocialSettings, server: Option<String>) -> MemberStatus {
    st.name = cfg.name.clone();
    st.server = server;
    if cfg.hide_location {
        st.location = None;
        st.location_hidden = true;
    }
    if cfg.hide_server {
        st.server = None;
        st.server_hidden = true;
    }
    st
}

impl Social {
    pub fn new(relay_override: Option<String>) -> Rc<Social> {
        let settings_path = sc_cockpit_core::discovery::config_home().map(|c| SocialSettings::path(&c));
        let (settings, note) = match settings_path.as_deref().map(SocialSettings::load) {
            Some(Ok(s)) => (s, String::new()),
            Some(Err(e)) => (SocialSettings::default(), format!("settings: {e}; using defaults")),
            None => (SocialSettings::default(), String::new()),
        };
        let s = Rc::new(Social {
            small: gtk::Box::new(gtk::Orientation::Vertical, 4),
            page: gtk::Box::new(gtk::Orientation::Vertical, 8),
            settings: RefCell::new(settings),
            settings_path,
            relay_override,
            cmd: RefCell::new(None),
            view: RefCell::new(None),
            note: RefCell::new(note),
            last_status: Cell::new(None),
            server: RefCell::new(None),
            org_target: RefCell::new(None),
            game_running: Cell::new(false),
            last_input: Cell::new(Instant::now()),
            away: Cell::new(Away::Online),
            overlay: RefCell::new(None),
            toast_seen: Cell::new(0),
            me: RefCell::new(std::rc::Weak::new()),
            fields: RefCell::new(Vec::new()),
            squad_target: Cell::new(None),
            squad_only: Cell::new(false),
        });
        *s.me.borrow_mut() = Rc::downgrade(&s);
        s.make_fields();
        if s.settings.borrow().enabled {
            s.connect();
        }
        s.render();
        let w = Rc::downgrade(&s);
        glib::timeout_add_seconds_local(15, move || match w.upgrade() {
            Some(s) => {
                s.check_away();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        s
    }

    fn weak(&self) -> std::rc::Weak<Social> {
        self.me.borrow().clone()
    }

    fn make_fields(&self) {
        let w = self.weak();
        let name = TextField::new("display name (shown with your tag)", "SET NAME", move |t| {
            if let Some(s) = w.upgrade() {
                s.settings.borrow_mut().name = sc_cockpit_social::payload::clean_name(&t);
                s.save_and_restart();
            }
        });
        let w = self.weak();
        let relay = TextField::new("relay address (ws://...)", "SET RELAY", move |t| {
            if let Some(s) = w.upgrade() {
                s.settings.borrow_mut().relay = t.trim().to_owned();
                s.save_and_restart();
            }
        });
        let w = self.weak();
        let join = TextField::new("party code (6 characters)", "JOIN", move |t| {
            if let Some(s) = w.upgrade() {
                s.send(Cmd::Join(t));
            }
        });
        let w = self.weak();
        let friend = TextField::new("friend code (8 characters)", "ADD", move |t| {
            if let Some(s) = w.upgrade() {
                s.send(Cmd::AddFriend(t));
            }
        });
        let w = self.weak();
        let org = TextField::new("org tag (local only, not verified; empty clears)", "SET ORG", move |t| {
            if let Some(s) = w.upgrade() {
                match s.org_target.borrow_mut().take() {
                    Some(friend) => s.send(Cmd::SetOrg(friend, t)),
                    None => {
                        s.settings.borrow_mut().org = sc_cockpit_social::client::clean_org(&t);
                        s.save();
                    }
                }
                s.render();
            }
        });
        let w = self.weak();
        let squad = TextField::new("squad name (e.g. Alpha)", "SET SQUAD", move |t| {
            if let Some(s) = w.upgrade() {
                let party = s.view.borrow().as_ref().and_then(|v| v.parties.first().filter(|p| p.i_lead).map(|p| p.id));
                if let Some(p) = party {
                    match s.squad_target.take() {
                        Some(id) => s.send(Cmd::RenameSquad(p, id, t)),
                        None => s.send(Cmd::CreateSquad(p, t)),
                    }
                }
                s.render();
            }
        });
        *self.fields.borrow_mut() = vec![name, relay, join, friend, org, squad];
    }

    fn field(&self, i: usize) -> gtk::Box {
        let f = self.fields.borrow()[i].clone();
        if let Some(p) = f.root.parent().and_downcast::<gtk::Box>() {
            p.remove(&f.root);
        }
        f.root.clone()
    }

    fn relay(&self) -> String {
        self.relay_override.clone().unwrap_or_else(|| self.settings.borrow().relay.clone())
    }

    fn send(&self, c: Cmd) {
        if let Some(tx) = self.cmd.borrow().as_ref() {
            let _ = tx.try_send(c);
        }
    }

    fn connect(&self) {
        self.cmd.borrow_mut().take();
        let relay = self.relay();
        if relay.is_empty() {
            *self.note.borrow_mut() = "no relay address: this project has no relay host yet; set one below for testing".into();
            return;
        }
        let Some(data) = social_cfg::data_home() else {
            *self.note.borrow_mut() = "no data folder (HOME unset)".into();
            return;
        };
        let identity = match Identity::load_or_create(&Identity::path(&data)) {
            Ok(i) => i,
            Err(e) => {
                *self.note.borrow_mut() = format!("identity: {e}");
                return;
            }
        };
        let fpath = social_cfg::friends_path(&data);
        // A friends file that does not read is left alone: never overwritten with an empty list.
        let (data, friends_path, note) = match social_cfg::load_friends(&fpath) {
            Ok(d) => (d, Some(fpath), String::new()),
            Err(e) => (social_cfg::SocialData::default(), None, format!("friends: {e}; not saving friend changes")),
        };
        let st = self.settings.borrow().clone();
        let (tx, rx) = social_net::start(social_net::Config { relay, name: st.name.clone(), visible: !st.appear_offline, identity, data, friends_path, receive: st.receive });
        *self.cmd.borrow_mut() = Some(tx);
        self.send(Cmd::Away(self.away.get()));
        *self.note.borrow_mut() = note;
        let w = self.weak();
        // A new connection thread numbers its toasts from 1 again.
        self.toast_seen.set(0);
        glib::spawn_future_local(async move {
            while let Ok(v) = rx.recv().await {
                let Some(s) = w.upgrade() else { return };
                s.toasts(&v);
                *s.view.borrow_mut() = Some(v);
                s.render();
            }
        });
    }

    fn save(&self) {
        if let Some(p) = &self.settings_path
            && let Err(e) = self.settings.borrow().save(p)
        {
            *self.note.borrow_mut() = e;
        }
    }

    /// A beacon-category switch: saved and applied without reconnecting.
    fn receive_toggle(&self, kind: BeaconKind, text: &str) -> gtk::Button {
        let on = self.settings.borrow().receive.wants(kind);
        let b = button(&format!("{} {text}", if on { "■" } else { "□" }));
        b.set_tooltip_text(Some("show beacons of this kind from friends and your party; off drops them unseen"));
        let w = self.weak();
        b.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                s.settings.borrow_mut().receive.toggle(kind);
                s.save();
                let r = s.settings.borrow().receive;
                s.send(Cmd::Receive(r));
                s.render();
            }
        });
        b
    }

    fn save_and_restart(&self) {
        self.save();
        self.view.borrow_mut().take();
        if self.settings.borrow().enabled {
            self.connect();
        } else {
            // Dropping the sender stops the connection thread.
            self.cmd.borrow_mut().take();
        }
        self.render();
    }

    /// Feed the player's state; sent to parties at most every 2 seconds and only when it changed.
    pub fn status(&self, st: MemberStatus) {
        if self.cmd.borrow().is_none() || self.last_status.get().is_some_and(|t| t.elapsed().as_secs_f32() < 2.0) {
            return;
        }
        let st = outgoing(st, &self.settings.borrow(), self.server.borrow().clone());
        self.last_status.set(Some(Instant::now()));
        self.send(Cmd::Status(st));
    }

    /// The game's state from the `Game.log` watcher: running, and the game
    /// server (shard) it joined.
    pub fn game(&self, running: bool, server: Option<String>) {
        *self.server.borrow_mut() = server.filter(|_| running);
        self.game_running.set(running);
        self.check_away();
    }

    /// Hand new toasts to the overlay (on by default; none without layer-shell).
    fn toasts(&self, v: &View) {
        let seen = self.toast_seen.get();
        let new: Vec<&String> = v.toasts.iter().filter(|(id, _)| *id > seen).map(|(_, t)| t).collect();
        if let Some((id, _)) = v.toasts.last() {
            self.toast_seen.set(seen.max(*id));
        }
        let st = self.settings.borrow().clone();
        if new.is_empty() || st.overlay_off {
            return;
        }
        if self.overlay.borrow().is_none() {
            *self.overlay.borrow_mut() = crate::overlay::Overlay::new(st.overlay_corner);
        }
        if let Some(o) = self.overlay.borrow().as_ref() {
            for t in new {
                o.push(t.clone());
            }
        }
    }

    /// The overlay switch and corner: saved, applied without reconnecting.
    fn overlay_controls(&self) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let st = self.settings.borrow().clone();
        let on = button(&format!("{} notification overlay", if st.overlay_off { "□" } else { "■" }));
        on.set_tooltip_text(Some(if crate::ontop::desktop().supported() {
            "toasts over the game for join requests, invites and beacons: 5 seconds, no sound, not clickable"
        } else {
            "needs layer-shell, which this desktop lacks: no overlay is shown"
        }));
        let w = self.weak();
        on.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                let off = {
                    let mut st = s.settings.borrow_mut();
                    st.overlay_off = !st.overlay_off;
                    st.overlay_off
                };
                if off && let Some(o) = s.overlay.borrow().as_ref() {
                    o.clear();
                }
                s.save();
                s.render();
            }
        });
        row.append(&on);
        let corner = button(&format!("corner: {}", st.overlay_corner.name()));
        let w = self.weak();
        corner.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                let c = {
                    let mut st = s.settings.borrow_mut();
                    st.overlay_corner = st.overlay_corner.next();
                    st.overlay_corner
                };
                if let Some(o) = s.overlay.borrow().as_ref() {
                    o.set_corner(c);
                }
                s.save();
                s.render();
            }
        });
        row.append(&corner);
        row
    }

    /// The user touched the dashboard (click or pointer movement).
    pub fn activity(&self) {
        self.last_input.set(Instant::now());
        if self.away.get() == Away::Away {
            self.check_away();
        }
    }

    fn check_away(&self) {
        let a = away_state(self.game_running.get(), self.last_input.get().elapsed());
        if self.away.replace(a) != a {
            self.send(Cmd::Away(a));
        }
    }

    fn toggle(&self, text: &str, on: bool, tip: &str, set: impl Fn(&mut SocialSettings) + 'static) -> gtk::Button {
        let b = button(&format!("{} {text}", if on { "■" } else { "□" }));
        b.set_tooltip_text(Some(tip));
        let w = self.weak();
        b.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                set(&mut s.settings.borrow_mut());
                s.save_and_restart();
            }
        });
        b
    }

    fn act(&self, text: &str, cmd: Cmd) -> gtk::Button {
        let b = button(text);
        let w = self.weak();
        b.connect_clicked(move |_| {
            if let Some(s) = w.upgrade() {
                s.send(cmd.clone());
            }
        });
        b
    }

    fn block_button(&self, who: sc_cockpit_social::Key) -> gtk::Button {
        let b = self.act("BLOCK", Cmd::Block(who));
        b.set_tooltip_text(Some("hide this person on this install and drop the friendship; nothing is reported"));
        b
    }

    fn link_text(&self) -> String {
        let note = self.note.borrow().clone();
        if !self.settings.borrow().enabled {
            return "social is off: nothing is sent until you turn it on on the SOCIAL page".into();
        }
        if !note.is_empty() {
            return note;
        }
        match self.view.borrow().as_ref().map(|v| v.link.clone()) {
            Some(Link::Online) => "connected to the relay".into(),
            Some(Link::Retrying(r)) => format!("relay: {r}"),
            Some(Link::Connecting) | None => "connecting to the relay…".into(),
        }
    }

    pub fn render(&self) {
        self.render_small();
        self.render_page();
    }

    /// Invites from friends: ACCEPT asks to join, DECLINE drops it; either
    /// way it is gone after 10 minutes.
    fn invite_rows(&self, b: &gtk::Box, v: &View) {
        for i in &v.invites {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let l = label(&format!("{} invites you to a party ({}:{:02} left)", i.label, i.secs_left / 60, i.secs_left % 60), "btn-label");
            l.set_hexpand(true);
            row.append(&l);
            row.append(&self.act("ACCEPT", Cmd::AcceptInvite(i.from, i.party)));
            row.append(&self.act("DECLINE", Cmd::DeclineInvite(i.from, i.party)));
            b.append(&row);
        }
        // Friends' beacons that name their party: accepting asks to join it.
        for bc in &v.beacons {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let l = label(&format!("{} needs help: {}", bc.label, social_net::beacon_name(bc.kind)), "btn-label");
            l.set_hexpand(true);
            row.append(&l);
            let a = self.act("ACCEPT", Cmd::AcceptBeacon(bc.from, bc.party));
            a.set_tooltip_text(Some("ask to join their party; the leader approves"));
            row.append(&a);
            row.append(&self.act("DISMISS", Cmd::DismissBeacon(bc.from)));
            b.append(&row);
        }
    }

    fn render_small(&self) {
        let b = &self.small;
        clear(b);
        b.append(&label(&self.link_text(), "tile-note"));
        let view = self.view.borrow().clone();
        let Some(v) = view else { return };
        self.invite_rows(b, &v);
        for (party, from, by) in &v.join_requests {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let l = label(&format!("#{} wants to join{}", sc_cockpit_social::codes::tag(&from.identity), friend_of_note(by)), "btn-label");
            l.set_hexpand(true);
            row.append(&l);
            row.append(&self.act("ADMIT", Cmd::Admit(*party, from.identity)));
            row.append(&self.act("DECLINE", Cmd::DeclineJoin(*party, from.identity)));
            b.append(&row);
        }
        match v.parties.first() {
            Some(p) => {
                for m in p.members.iter().filter(|m| !m.me) {
                    let st = m.status.as_ref().map(status_line).unwrap_or_else(|| "no status yet".into());
                    b.append(&label(&format!("{}{}{}: {st}", presence_mark(m.presence), m.label, if m.leader { " (lead)" } else { "" }), "btn-label"));
                }
                if p.members.len() == 1 {
                    b.append(&label("your party is empty so far", "tile-note"));
                }
            }
            None => b.append(&label("no party (SOCIAL page to start or join one)", "tile-note")),
        }
        for n in v.notices.iter().rev().take(2) {
            b.append(&label(n, "tile-note"));
        }
    }

    fn render_page(&self) {
        // Rebuilding would move the field being typed in and drop its focus.
        if self.fields.borrow().iter().any(|f| f.typing()) {
            return;
        }
        let b = &self.page;
        clear(b);
        let st = self.settings.borrow().clone();
        b.append(&label("SOCIAL", "section"));
        b.append(&label(&self.link_text(), "status"));
        let switches = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        switches.append(&self.toggle("social on", st.enabled, "connect to the relay; off means nothing is sent", |s| s.enabled = !s.enabled));
        switches.append(&self.toggle("appear offline", st.appear_offline, "friends see you as offline and cannot find your code", |s| s.appear_offline = !s.appear_offline));
        switches.append(&self.toggle("hide location", st.hide_location, "send only the star system to your party", |s| s.hide_location = !s.hide_location));
        switches.append(&self.toggle("hide game server", st.hide_server, "do not send your game server to your party", |s| s.hide_server = !s.hide_server));
        b.append(&switches);
        b.append(&self.overlay_controls());
        b.append(&label(&format!("display name: {}{}", if st.name.is_empty() { "(not set)" } else { &st.name }, org_suffix(&st.org)), "btn-label"));
        b.append(&self.field(0));
        let target = *self.org_target.borrow();
        let whose = match (target, self.view.borrow().as_ref()) {
            (Some(k), Some(v)) => v.friends.iter().find(|(f, _)| f.public.identity == k).map(|(f, _)| format!("org tag for {} #{}", f.name, sc_cockpit_social::codes::tag(&k))),
            _ => None,
        };
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let l = label(&whose.clone().unwrap_or_else(|| "your org tag (shown on this install only; ORG on a friend tags them)".into()), "tile-note");
        l.set_hexpand(true);
        row.append(&l);
        if whose.is_some() {
            let w = self.weak();
            let back = button("MINE");
            back.connect_clicked(move |_| {
                if let Some(s) = w.upgrade() {
                    s.org_target.borrow_mut().take();
                    s.render();
                }
            });
            row.append(&back);
        }
        b.append(&row);
        b.append(&self.field(4));
        if self.relay_override.is_none() {
            b.append(&label(&format!("relay: {}", if st.relay.is_empty() { "(none: no host yet)" } else { &st.relay }), "tile-note"));
            b.append(&self.field(1));
        }
        let view = self.view.borrow().clone();
        let Some(v) = view.filter(|_| st.enabled) else { return };
        b.append(&label(&format!("your friend code: {}  (tag #{})", v.my_code, &v.my_code[..4]), "btn-label"));

        b.append(&label("PARTY", "section"));
        self.invite_rows(b, &v);
        match v.parties.first() {
            None => {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.append(&self.act("START PARTY", Cmd::CreateParty { open: true }));
                row.append(&self.act("START PRIVATE PARTY", Cmd::CreateParty { open: false }));
                b.append(&row);
                b.append(&self.field(2));
            }
            Some(p) => {
                let head = match (&p.code, p.i_lead) {
                    (Some(c), _) => format!("party code {c} (joins need the leader's approval)"),
                    (None, true) => "private party: only you can invite".into(),
                    (None, false) => "private party".into(),
                };
                b.append(&label(&head, "btn-label"));
                // Grouped: my squad first, then the other squads, then no squad.
                for (sq, members) in &p.groups {
                    if !p.squads.is_empty() {
                        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                        let l = label(&squad_heading(sq.as_ref(), p.my_squad), "tile-note");
                        l.set_hexpand(true);
                        row.append(&l);
                        if let (true, Some(q)) = (p.i_lead, sq) {
                            let rename = button("RENAME");
                            rename.set_tooltip_text(Some("type the new name in the squad field below"));
                            let (w, id) = (self.weak(), q.id);
                            rename.connect_clicked(move |_| {
                                if let Some(s) = w.upgrade() {
                                    s.squad_target.set(Some(id));
                                    s.render();
                                }
                            });
                            row.append(&rename);
                            row.append(&self.act("REMOVE SQUAD", Cmd::RemoveSquad(p.id, q.id)));
                        }
                        b.append(&row);
                    }
                    for m in members {
                        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                        let st = if m.me { String::new() } else { m.status.as_ref().map(status_line).unwrap_or_else(|| "no status yet".into()) };
                        let l = label(&format!("{}{}{}  {st}", if m.me { "" } else { presence_mark(m.presence) }, if m.me { format!("you{}", org_suffix(&self.settings.borrow().org)) } else { m.label.clone() }, if m.leader { " (lead)" } else { "" }), "btn-label");
                        l.set_hexpand(true);
                        row.append(&l);
                        if p.i_lead && !p.squads.is_empty() {
                            let next = next_squad(&p.squads, m.squad);
                            let a = self.act("SQUAD ▸", Cmd::AssignSquad(p.id, m.identity, next));
                            a.set_tooltip_text(Some(&format!("move to {}", next.and_then(|id| p.squads.iter().find(|q| q.id == id)).map_or("no squad".to_owned(), |q| format!("squad {}", q.name)))));
                            row.append(&a);
                        }
                        if p.i_lead && !m.me {
                            row.append(&self.act("REMOVE", Cmd::Remove(p.id, m.identity)));
                        }
                        if !m.me {
                            row.append(&self.block_button(m.identity));
                        }
                        b.append(&row);
                    }
                }
                if p.i_lead {
                    let target = self.squad_target.get().and_then(|id| p.squads.iter().find(|q| q.id == id));
                    b.append(&label(&target.map_or("new squad: name it below (the leader splits the party into named squads)".to_owned(), |q| format!("rename squad {}", q.name)), "tile-note"));
                    b.append(&self.field(5));
                }
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                if p.i_lead {
                    row.append(&self.act(if p.code.is_some() { "MAKE PRIVATE" } else { "OPEN WITH CODE" }, Cmd::SetOpen(p.id, p.code.is_none())));
                    let skip = self.act(&format!("{} friends of members skip approval", if p.friends_skip { "■" } else { "□" }), Cmd::FriendsSkip(p.id, !p.friends_skip));
                    skip.set_tooltip_text(Some("a member's friend who asks to join (or your own friend) gets in without your ADMIT; off by default"));
                    row.append(&skip);
                }
                row.append(&self.act("LEAVE", Cmd::Leave(p.id)));
                b.append(&row);
                let squad_only = self.squad_only.get() && p.my_squad.is_some();
                if p.my_squad.is_some() {
                    let t = button(&format!("{} my squad only", if squad_only { "■" } else { "□" }));
                    t.set_tooltip_text(Some("presets, emotes and beacons go to your squad only (beacons then not to friends)"));
                    let w = self.weak();
                    t.connect_clicked(move |_| {
                        if let Some(s) = w.upgrade() {
                            s.squad_only.set(!s.squad_only.get());
                            s.render();
                        }
                    });
                    b.append(&t);
                }
                let presets = gtk::FlowBox::new();
                presets.set_selection_mode(gtk::SelectionMode::None);
                presets.set_max_children_per_line(6);
                for (i, text) in PRESETS.iter().enumerate() {
                    presets.insert(&self.act(text, Cmd::Preset(p.id, i as u16, squad_only)), -1);
                }
                b.append(&presets);
                let emotes = gtk::FlowBox::new();
                emotes.set_selection_mode(gtk::SelectionMode::None);
                emotes.set_max_children_per_line(6);
                for (i, (name, _)) in sc_cockpit_social::payload::EMOTES.iter().enumerate() {
                    emotes.insert(&self.act(name, Cmd::Emote(p.id, i as u16, squad_only)), -1);
                }
                b.append(&emotes);
            }
        }
        for (party, from, by) in &v.join_requests {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let l = label(&format!("#{} asks to join{}", sc_cockpit_social::codes::tag(&from.identity), friend_of_note(by)), "btn-label");
            l.set_hexpand(true);
            row.append(&l);
            row.append(&self.act("ADMIT", Cmd::Admit(*party, from.identity)));
            row.append(&self.act("DECLINE", Cmd::DeclineJoin(*party, from.identity)));
            row.append(&self.block_button(from.identity));
            b.append(&row);
        }

        let squad_only = self.squad_only.get() && v.parties.first().is_some_and(|p| p.my_squad.is_some());
        b.append(&label(if squad_only { "BEACON (to your squad only)" } else { "BEACON (to friends and your party)" }, "section"));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for (k, text) in BEACONS {
            row.append(&self.act(text, Cmd::Beacon(*k, squad_only)));
        }
        b.append(&row);
        b.append(&label("RECEIVE BEACONS (all off until you switch a kind on)", "section"));
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for (k, text) in BEACONS {
            row.append(&self.receive_toggle(*k, text));
        }
        b.append(&row);

        b.append(&label("FRIENDS", "section"));
        b.append(&self.field(3));
        for public in &v.requests {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let l = label(&format!("#{} wants to be friends (name shown after you accept)", sc_cockpit_social::codes::tag(&public.identity)), "btn-label");
            l.set_hexpand(true);
            row.append(&l);
            row.append(&self.act("ACCEPT", Cmd::AcceptFriend(public.identity)));
            row.append(&self.act("DECLINE", Cmd::DeclineFriend(public.identity)));
            row.append(&self.block_button(public.identity));
            b.append(&row);
        }
        if v.friends.is_empty() {
            b.append(&label("no friends yet: share your friend code, or add theirs", "tile-note"));
        }
        // In a private party only the leader invites (SPEC §8).
        let party = v.parties.first().filter(|p| p.code.is_some() || p.i_lead).map(|p| p.id);
        for (f, online) in &v.friends {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let fs = v.friend_status.get(&f.public.identity).filter(|_| *online);
            let l = label(&format!("{} {}{} #{}{}", friend_mark(*online, fs), f.name, org_suffix(&f.org), sc_cockpit_social::codes::tag(&f.public.identity), friend_party_note(fs, &v)), "btn-label");
            l.set_hexpand(true);
            row.append(&l);
            if let (Some(p), true) = (party, *online) {
                row.append(&self.act("INVITE", Cmd::Invite(f.public.identity, p)));
            }
            if let Some(FriendStatus { party: Some(fp), open, .. }) = fs
                && !v.parties.iter().any(|p| p.id == *fp)
            {
                let j = self.act(if *open { "JOIN PARTY" } else { "ASK TO JOIN" }, Cmd::JoinFriend(f.public.identity));
                j.set_tooltip_text(Some(if *open { "ask to join their open party; the leader approves" } else { "ask the leader of their private party to let you in" }));
                row.append(&j);
            }
            let (w, k) = (self.weak(), f.public.identity);
            let org = button("ORG");
            org.set_tooltip_text(Some("give this friend a local org tag with the org field above"));
            org.connect_clicked(move |_| {
                if let Some(s) = w.upgrade() {
                    *s.org_target.borrow_mut() = Some(k);
                    s.render();
                }
            });
            row.append(&org);
            row.append(&self.act("UNFRIEND", Cmd::Unfriend(f.public.identity)));
            row.append(&self.block_button(f.public.identity));
            b.append(&row);
        }
        if !v.blocked.is_empty() {
            b.append(&label("BLOCKED (on this install only; hidden, no friendship)", "section"));
            for k in &v.blocked {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let l = label(&format!("#{}", sc_cockpit_social::codes::tag(k)), "btn-label");
                l.set_hexpand(true);
                row.append(&l);
                row.append(&self.act("UNBLOCK", Cmd::Unblock(*k)));
                b.append(&row);
            }
        }
        if !v.notices.is_empty() {
            b.append(&label("RECENT", "section"));
            for n in v.notices.iter().rev() {
                b.append(&label(n, "tile-note"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squad_button_steps_through_the_squads_then_none() {
        let sq = |id: u32, name: &str| SquadView { id, name: name.into() };
        let squads = vec![sq(3, "Alpha"), sq(1, "Bravo")];
        assert_eq!(next_squad(&squads, None), Some(3));
        assert_eq!(next_squad(&squads, Some(3)), Some(1));
        assert_eq!(next_squad(&squads, Some(1)), None);
        assert_eq!(next_squad(&[], None), None);
        assert_eq!(squad_heading(Some(&squads[0]), Some(3)), "SQUAD Alpha (yours)");
        assert_eq!(squad_heading(Some(&squads[1]), Some(3)), "SQUAD Bravo");
        assert_eq!(squad_heading(None, Some(3)), "NO SQUAD");
    }

    #[test]
    fn friend_markers() {
        let away = FriendStatus { away: Away::Away, party: None, open: false };
        assert_eq!(friend_mark(false, None), "○");
        assert_eq!(friend_mark(true, None), "●");
        assert_eq!(friend_mark(true, Some(&away)), "◐ away ·");
        assert_eq!(presence_mark(Presence::Offline), "○ offline (removed after 2 min) · ");
    }

    #[test]
    fn away_needs_the_game_closed_and_five_idle_minutes() {
        let min = |m: u64| Duration::from_secs(60 * m);
        assert_eq!(away_state(false, min(4)), Away::Online);
        assert_eq!(away_state(false, min(5)), Away::Away);
        assert_eq!(away_state(true, min(60)), Away::Online, "the game running is not away");
    }

    #[test]
    fn speed_and_server_go_out_and_show() {
        let cfg = SocialSettings { name: "Ann".into(), ..Default::default() };
        let st = outgoing(MemberStatus { ship: Some("Cutter".into()), speed: Some(212.4), ..Default::default() }, &cfg, Some("pub_euw1b_123".into()));
        assert_eq!(st.name, "Ann");
        assert_eq!(st.server.as_deref(), Some("pub_euw1b_123"));
        assert_eq!(status_line(&st), "Cutter · 212 m/s · server pub_euw1b_123");
        // Hide game server: nothing about it goes out, and the others see that it is hidden.
        let hidden = SocialSettings { hide_server: true, ..cfg };
        let st = outgoing(MemberStatus { speed: Some(3.0), ..Default::default() }, &hidden, Some("pub_euw1b_123".into()));
        assert_eq!((st.server.as_deref(), st.server_hidden), (None, true));
        assert_eq!(status_line(&st), "3 m/s · server hidden");
        assert_eq!(status_line(&MemberStatus { speed: Some(f32::NAN), ..Default::default() }), "no status yet");
    }
}
