//! The dashboard widgets: dark instrument tiles. Every value shown comes from the field map;
//! anything inferred rather than verified says so on the tile.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::gdk;
use sc_cockpit_core::buttons::Resolved;
use sc_cockpit_core::context::{self, Context, Switcher};
use sc_cockpit_core::fields::{Confidence, FieldMap, Value};
use sc_cockpit_core::source::{Mode, Update};
use sc_cockpit_core::layout::Layout;
use sc_cockpit_core::wire::Leaf;

use crate::controls::Controls;
use crate::panel::{Panel, Shell};
use crate::shipview::ShipView;
use crate::social::Social;

/// Tiles shown on foot; a vehicle page shows them all.
const ON_FOOT_TILES: &[&str] = &["PLAYER", "HEALTH"];
/// Seconds a new context must hold before the page follows it.
const SETTLE_SECONDS: f64 = 1.5;

const CSS: &str = r#"
window, .dash { background-color: #0b0f14; color: #c9d4e0; }
.dash { padding: 18px; }
.header { margin-bottom: 14px; }
.title { font-size: 15px; font-weight: 700; letter-spacing: 3px; color: #7f8ea0; }
.badge { font-family: monospace; font-weight: 700; padding: 3px 10px; border-radius: 4px; }
.badge.live { background-color: #123d2a; color: #5ee08f; }
.badge.demo { background-color: #3d3012; color: #f0c14b; }
.reason { color: #8a7a4a; font-size: 12px; }
.rate { font-family: monospace; color: #5d6b7a; font-size: 12px; }
.status { color: #8fa0b2; font-size: 13px; margin-bottom: 6px; }
.section { font-size: 11px; letter-spacing: 3px; color: #6a7888; margin-top: 12px; }
.ctl { background: #121922; border: 1px solid #1d2733; border-radius: 6px; padding: 8px 12px; min-width: 120px; }
.btn-label { font-size: 12px; color: #c9d4e0; }
.btn-key { font-family: monospace; font-size: 11px; color: #6a7888; }
.warn { color: #f08a4b; font-size: 12px; }
.panel { margin-top: 6px; }
.hdr-btn { background: #121922; border: 1px solid #1d2733; border-radius: 4px; padding: 2px 10px; min-height: 0; font-size: 11px; letter-spacing: 1px; color: #8fa0b2; }
.ctl.locked { opacity: 0.45; }
.hdr-btn.unlocked { background: #3d2412; color: #f0a04b; border-color: #6a3d1a; }
.tile { background-color: #121922; border: 1px solid #1d2733; border-radius: 6px; padding: 12px 14px; min-width: 170px; }
.tile-title { font-size: 11px; letter-spacing: 2px; color: #6a7888; }
.tile-value { font-family: monospace; font-size: 22px; font-weight: 700; color: #dfe8f2; }
.tile-note { font-size: 11px; color: #5d6b7a; }
.tile.on .tile-value { color: #5ee08f; }
.tile.off .tile-value { color: #6a7888; }
.tile.alert .tile-value { color: #f08a4b; }
.tile.demo { border-style: dashed; border-color: #3d3012; }
.tile.demo .tile-value, .tile.demo.on .tile-value, .tile.demo.alert .tile-value { color: #4a4636; }
.tile.demo .tile-note { color: #8a7a4a; }
.tab { background: transparent; border: 1px solid #1d2733; border-radius: 4px; padding: 2px 12px; min-height: 0; font-size: 11px; letter-spacing: 2px; color: #6a7888; }
.tab.shown { background: #1a2633; color: #dfe8f2; border-color: #2c3d50; }
.tab.peek { border-color: #8a7a4a; color: #f0c14b; }
.peek-note { color: #b8a060; font-size: 12px; }
"#;

pub fn load_css() {
    let p = gtk::CssProvider::new();
    p.load_from_string(CSS);
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    On,
    Off,
    Alert,
    Plain,
}

struct Shown {
    value: String,
    note: String,
    tone: Tone,
}

type Leaves = BTreeMap<String, Leaf>;

fn text(m: &FieldMap, f: &Leaves, n: &str) -> String {
    match m.get(f, n) {
        Some(Value::Text(t)) => t,
        _ => String::new(),
    }
}
fn flag(m: &FieldMap, f: &Leaves, n: &str) -> Option<bool> {
    match m.get(f, n) {
        Some(Value::Bool(b)) => Some(b),
        _ => None,
    }
}
fn count(m: &FieldMap, f: &Leaves, n: &str) -> Option<u64> {
    match m.get(f, n) {
        Some(Value::Count(c)) => Some(c),
        _ => None,
    }
}
fn float(m: &FieldMap, f: &Leaves, n: &str) -> Option<f32> {
    match m.get(f, n) {
        Some(Value::Float(v)) => Some(v),
        _ => None,
    }
}
fn observed_note(m: &FieldMap, names: &[&str]) -> &'static str {
    let weak = names.iter().any(|n| m.fields.get(*n).is_some_and(|d| d.confidence == Confidence::Observed));
    if weak { "meaning not yet confirmed" } else { "" }
}
fn onoff(b: Option<bool>, on: &str, off: &str) -> (String, Tone) {
    match b {
        Some(true) => (on.into(), Tone::On),
        Some(false) => (off.into(), Tone::Off),
        None => ("?".into(), Tone::Alert),
    }
}

type Render = fn(&FieldMap, &Leaves, bool) -> Shown;

/// (title, render). `bool` = a vehicle is present in the frame.
const TILES: &[(&str, Render)] = &[
    ("SHIP", |m, f, _| {
        let class = text(m, f, "vehicle_class");
        let seat = text(m, f, "seat_name");
        if class.is_empty() {
            Shown { value: "—".into(), note: "no vehicle".into(), tone: Tone::Off }
        } else {
            Shown { value: class, note: seat, tone: Tone::Plain }
        }
    }),
    ("SPEED", |m, f, v| {
        let Some(sp) = float(m, f, "speed_mps").filter(|_| v) else {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        };
        let vs = float(m, f, "vertical_speed_mps").map(|x| format!("vertical {x:+.0} m/s")).unwrap_or_default();
        Shown { value: format!("{sp:.0} m/s"), note: vs, tone: Tone::Plain }
    }),
    ("ALTITUDE", |m, f, v| {
        let Some(alt) = float(m, f, "altitude_m").filter(|_| v) else {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        };
        let g = float(m, f, "g_load").map(|g| format!("{g:.1} g")).unwrap_or_default();
        let tone = if float(m, f, "g_load").is_some_and(|g| g > 6.0) { Tone::Alert } else { Tone::Plain };
        Shown { value: format!("{alt:.0} m"), note: g, tone }
    }),
    ("LIGHTS", |m, f, v| {
        if !v {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        }
        let (value, tone) = onoff(flag(m, f, "lights_on"), "ON", "OFF");
        Shown { value, note: String::new(), tone }
    }),
    ("WEAPONS POWER", |m, f, v| {
        if !v {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        }
        let (value, tone) = onoff(flag(m, f, "weapons_powered"), "ON", "OFF");
        Shown { value, note: String::new(), tone }
    }),
    ("SHIELDS", |m, f, v| {
        if !v {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        }
        let both = match (flag(m, f, "shield_power_a"), flag(m, f, "shield_power_b")) {
            (Some(a), Some(b)) => Some(a && b),
            _ => None,
        };
        let (value, tone) = onoff(both, "UP", "DOWN");
        Shown { value, note: observed_note(m, &["shield_power_a", "shield_power_b"]).into(), tone }
    }),
    ("COUPLED", |m, f, v| {
        if !v {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        }
        let (value, tone) = onoff(flag(m, f, "coupled_active"), "COUPLED", "DECOUPLED");
        Shown { value, note: String::new(), tone }
    }),
    ("MASTER MODE", |m, f, v| {
        if !v {
            return Shown { value: "—".into(), note: String::new(), tone: Tone::Off };
        }
        let (value, tone) = match count(m, f, "master_mode_indicator") {
            Some(1) => ("NAV".to_owned(), Tone::Plain),
            Some(2) => ("SCM".to_owned(), Tone::Plain),
            Some(n) => (format!("? ({n})"), Tone::Alert),
            None => ("?".to_owned(), Tone::Alert),
        };
        Shown { value, note: "NAV/SCM inferred, not read off the HUD".into(), tone }
    }),
    ("HEALTH", |m, f, _| {
        let (cur, max) = (float(m, f, "health_current"), float(m, f, "health_max"));
        let value = match (cur, max) {
            (Some(c), Some(mx)) if mx > 0.0 => format!("{:.0}%", 100.0 * c / mx),
            _ => "?".into(),
        };
        let tone = match (cur, max) {
            (Some(c), Some(mx)) if mx > 0.0 && c / mx < 0.35 => Tone::Alert,
            _ => Tone::Plain,
        };
        Shown { value, note: observed_note(m, &["health_current", "health_max"]).into(), tone }
    }),
    ("PLAYER", |m, f, _| {
        let value = match count(m, f, "seated_state") {
            Some(1) => "ON FOOT".to_owned(),
            Some(3) => "SEATED".to_owned(),
            Some(0) | None => "—".to_owned(),
            Some(n) => format!("? ({n})"),
        };
        Shown { value, note: String::new(), tone: Tone::Plain }
    }),
];

struct Tile {
    title: &'static str,
    frame: gtk::Box,
    value: gtk::Label,
    note: gtk::Label,
}

pub struct Dashboard {
    root: gtk::Box,
    badge: gtk::Label,
    reason: gtk::Label,
    rate: gtk::Label,
    status: gtk::Label,
    /// The live check: what connecting to the telemetry server gives.
    live_check: gtk::Label,
    tabs: Vec<(Context, gtk::Button)>,
    peek_note: gtk::Label,
    tiles: Vec<Tile>,
    flow: gtk::FlowBox,
    tile_editor: gtk::Box,
    tile_edit_btn: gtk::Button,
    editing_tiles: Cell<bool>,
    map: FieldMap,
    panels: Vec<Rc<Panel>>,
    ship_panel: Rc<Panel>,
    ship: Rc<ShipView>,
    controls: Rc<Controls>,
    social: Rc<Social>,
    social_tab: gtk::Button,
    social_panel: Rc<Panel>,
    social_page: gtk::ScrolledWindow,
    social_open: Cell<bool>,
    channel_btn: gtk::Button,
    show_hidden: gtk::Button,
    shell: Rc<Shell>,
    /// Channels in the install, and the one whose keybinds the buttons have.
    channels: RefCell<Vec<String>>,
    catalog_for: RefCell<Option<String>>,
    /// The last game status, the live check, and what they add up to (SPEC §5).
    last_status: RefCell<Option<crate::status::Status>>,
    feed: Cell<crate::status::Feed>,
    judge: RefCell<crate::status::Judge>,
    verdict: RefCell<crate::status::Verdict>,
    switcher: RefCell<Option<Switcher>>,
    started: Instant,
    shown: Cell<Option<Context>>,
    /// Frames are from the game, so the context is real.
    live_known: Cell<bool>,
    /// The game is running; then demo data is never shown.
    game_running: Cell<bool>,
    /// Last data source logged ("live", "demo", "no telemetry").
    logged_mode: Cell<&'static str>,
    arrivals: RefCell<VecDeque<Instant>>,
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class(class);
    l.set_xalign(0.0);
    l
}

/// The saved report's path and contents (SPEC §9), shown under the header by REPORT. Read-only
/// and not focusable, so showing it never takes keyboard focus from the game.
fn report_view(button: &gtk::Button) -> gtk::Box {
    let view = gtk::Box::new(gtk::Orientation::Vertical, 4);
    view.add_css_class("report");
    view.set_visible(false);
    let note = label("", "status");
    note.set_wrap(true);
    view.append(&note);
    let text = gtk::TextView::new();
    text.set_editable(false);
    text.set_cursor_visible(false);
    text.set_focusable(false);
    text.set_monospace(true);
    text.set_wrap_mode(gtk::WrapMode::WordChar);
    let scroll = gtk::ScrolledWindow::builder().child(&text).min_content_height(220).max_content_height(420).propagate_natural_height(true).build();
    view.append(&scroll);
    let close = gtk::Button::with_label("CLOSE REPORT");
    close.add_css_class("hdr-btn");
    close.set_focus_on_click(false);
    close.set_halign(gtk::Align::Start);
    view.append(&close);
    let v = view.clone();
    close.connect_clicked(move |_| v.set_visible(false));
    let v = view.clone();
    button.connect_clicked(move |_| {
        match crate::report_cmd::save() {
            Ok((path, body)) => {
                note.set_text(&crate::report_cmd::saved_note(&path));
                text.buffer().set_text(&body);
            }
            Err(e) => {
                note.set_text(&format!("report: {e}"));
                text.buffer().set_text("");
            }
        }
        v.set_visible(true);
    });
    view
}

impl Dashboard {
    pub fn new(shell: Rc<Shell>, map: FieldMap, placement_note: Option<String>, buttons: Result<Vec<Resolved>, String>, social: Rc<Social>) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
        root.add_css_class("dash");

        let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        header.add_css_class("header");
        header.append(&label("COCKPIT", "title"));
        let badge = label("DEMO", "badge");
        badge.add_css_class("demo");
        header.append(&badge);
        let mut tabs = Vec::new();
        for c in Context::ALL {
            let b = gtk::Button::with_label(c.title());
            b.add_css_class("tab");
            b.set_focus_on_click(false);
            header.append(&b);
            tabs.push((c, b));
        }
        let social_tab = gtk::Button::with_label("SOCIAL");
        social_tab.add_css_class("tab");
        social_tab.set_focus_on_click(false);
        social_tab.set_tooltip_text(Some("friends, party, beacons; the page switches back when your context changes"));
        header.append(&social_tab);
        let reason = label("starting", "reason");
        reason.set_hexpand(true);
        reason.set_ellipsize(gtk::pango::EllipsizeMode::End);
        header.append(&reason);
        let rate = label("", "rate");
        header.append(&rate);
        let channel_btn = gtk::Button::with_label("CHANNEL");
        channel_btn.add_css_class("hdr-btn");
        channel_btn.set_focus_on_click(false);
        channel_btn.set_sensitive(false);
        header.append(&channel_btn);
        let show_hidden = gtk::Button::with_label("SHOW HIDDEN");
        show_hidden.add_css_class("hdr-btn");
        show_hidden.set_focus_on_click(false);
        show_hidden.set_visible(false);
        header.append(&show_hidden);
        let reset = gtk::Button::with_label("RESET LAYOUT");
        reset.add_css_class("hdr-btn");
        reset.set_focus_on_click(false);
        reset.set_tooltip_text(Some("dock all panels and restore the default layout and buttons"));
        header.append(&reset);
        let telemetry_btn = gtk::Button::with_label("TELEMETRY");
        telemetry_btn.add_css_class("hdr-btn");
        telemetry_btn.set_focus_on_click(false);
        telemetry_btn.set_tooltip_text(Some("show whether the launch script turns the game's telemetry on, with buttons to change it"));
        header.append(&telemetry_btn);
        let keybinds_btn = gtk::Button::with_label("KEYBINDS");
        keybinds_btn.add_css_class("hdr-btn");
        keybinds_btn.set_focus_on_click(false);
        keybinds_btn.set_tooltip_text(Some("show which dashboard actions have no keyboard key and the spare keys they would get; writing needs another click, with the game closed"));
        header.append(&keybinds_btn);
        let report = gtk::Button::with_label("REPORT");
        report.add_css_class("hdr-btn");
        report.set_focus_on_click(false);
        report.set_tooltip_text(Some("save a local report (log, last crash, versions; home path and user name removed) and show what is in it; nothing is sent"));
        header.append(&report);
        let update = gtk::Button::with_label("UPDATE");
        update.add_css_class("hdr-btn");
        update.set_focus_on_click(false);
        update.set_tooltip_text(Some("new release, changelog and INSTALL; turn the check on start on or off"));
        header.append(&update);
        // The dashboard takes no keyboard, so a click is the only way to close it.
        let quit = gtk::Button::with_label("QUIT");
        quit.add_css_class("hdr-btn");
        quit.set_focus_on_click(false);
        quit.set_tooltip_text(Some("close the dashboard"));
        quit.connect_clicked(|b| {
            if let Some(app) = b.root().and_downcast::<gtk::Window>().and_then(|w| w.application()) {
                app.quit();
            }
        });
        header.append(&quit);
        root.append(&header);
        let status = label("looking for the game", "status");
        status.set_wrap(true);
        root.append(&status);
        let live_check = label("live check: not tried yet", "status");
        live_check.set_wrap(true);
        root.append(&live_check);
        let peek_note = label("", "peek-note");
        peek_note.set_visible(false);
        root.append(&peek_note);
        root.append(&report_view(&report));
        root.append(&crate::update_view::view(&update));
        root.append(&crate::gamefiles::view(&telemetry_btn, &keybinds_btn));
        if let Some(n) = placement_note {
            let w = label(&n, "warn");
            w.set_wrap(true);
            w.set_max_width_chars(90);
            root.append(&w);
        }

        let flow = gtk::FlowBox::new();
        flow.set_selection_mode(gtk::SelectionMode::None);
        flow.set_column_spacing(10);
        flow.set_row_spacing(10);
        flow.set_max_children_per_line(4);
        flow.set_homogeneous(true);
        let mut tiles = Vec::new();
        for (title, _) in TILES {
            let frame = gtk::Box::new(gtk::Orientation::Vertical, 4);
            frame.add_css_class("tile");
            frame.append(&label(title, "tile-title"));
            let value = label("—", "tile-value");
            frame.append(&value);
            let note = label("", "tile-note");
            note.set_ellipsize(gtk::pango::EllipsizeMode::End);
            frame.append(&note);
            flow.insert(&frame, -1);
            tiles.push(Tile { title, frame, value, note });
        }
        // The tile editor shows in place of the tiles while editing (SPEC §6).
        let status_body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        status_body.append(&flow);
        let tile_editor = gtk::Box::new(gtk::Orientation::Vertical, 4);
        tile_editor.set_visible(false);
        status_body.append(&tile_editor);
        let tile_edit_btn = gtk::Button::with_label("EDIT");
        tile_edit_btn.add_css_class("hdr-btn");
        tile_edit_btn.set_focus_on_click(false);
        tile_edit_btn.set_tooltip_text(Some("choose and order the tiles"));
        let status_panel = Panel::new(shell.clone(), "status", "STATUS", &status_body, Some(tile_edit_btn.upcast_ref()), false);
        root.append(status_panel.slot());

        let ship = ShipView::new();
        let ship_panel = Panel::new(shell.clone(), "ship", "SHIP VIEW", &ship.root, None, false);
        root.append(ship_panel.slot());

        let controls = Controls::new(shell.clone(), buttons);
        let controls_panel = Panel::new(shell.clone(), "controls", "CONTROLS", &controls.body, Some(controls.header.upcast_ref()), false);
        root.append(controls_panel.slot());

        let social_panel = Panel::new(shell.clone(), "social", "SOCIAL", &social.small, None, true);
        root.append(social_panel.slot());
        let social_page = gtk::ScrolledWindow::new();
        social_page.set_child(Some(&social.page));
        social_page.set_vexpand(true);
        social_page.set_min_content_height(420);
        social_page.set_hscrollbar_policy(gtk::PolicyType::Never);
        social_page.set_visible(false);
        root.append(&social_page);

        let panels = vec![status_panel, ship_panel.clone(), controls_panel, social_panel.clone()];
        let d = Rc::new(Self {
            root,
            badge,
            reason,
            rate,
            status,
            live_check,
            tabs,
            peek_note,
            tiles,
            flow,
            tile_editor,
            tile_edit_btn,
            editing_tiles: Cell::new(false),
            map,
            panels,
            ship_panel,
            ship,
            controls,
            social,
            social_tab,
            social_panel,
            social_page,
            social_open: Cell::new(false),
            channel_btn,
            show_hidden,
            shell: shell.clone(),
            channels: RefCell::new(Vec::new()),
            catalog_for: RefCell::new(None),
            last_status: RefCell::new(None),
            feed: Cell::new(crate::status::Feed::NotReached),
            judge: RefCell::new(crate::status::Judge::default()),
            verdict: RefCell::new(crate::status::Verdict::NotRunning),
            switcher: RefCell::new(None),
            started: Instant::now(),
            shown: Cell::new(None),
            live_known: Cell::new(false),
            game_running: Cell::new(false),
            logged_mode: Cell::new(""),
            arrivals: Default::default(),
        });
        for (c, b) in &d.tabs {
            let w = Rc::downgrade(&d);
            let c = *c;
            b.connect_clicked(move |_| {
                let Some(d) = w.upgrade() else { return };
                d.social_open.set(false);
                let (shown, auto, peeking) = {
                    let mut guard = d.switcher.borrow_mut();
                    let sw = guard.get_or_insert_with(|| Switcher::new(c, SETTLE_SECONDS));
                    sw.peek(c);
                    (sw.shown(), sw.auto(), sw.peeking())
                };
                d.apply_page(shown, auto, peeking);
            });
        }
        let w = Rc::downgrade(&d);
        d.social_tab.connect_clicked(move |_| {
            let Some(d) = w.upgrade() else { return };
            d.social_open.set(true);
            d.refresh();
        });
        let w = Rc::downgrade(&d);
        d.channel_btn.connect_clicked(move |b| {
            let Some(d) = w.upgrade() else { return };
            let names = d.channels.borrow().clone();
            let now = d.catalog_for.borrow().clone();
            let i = now.and_then(|n| names.iter().position(|x| *x == n)).map_or(0, |i| (i + 1) % names.len().max(1));
            let Some(next) = names.get(i) else { return };
            // The status watcher picks the new choice up within a second, then the keybinds load.
            match crate::install::set_channel(next) {
                Ok(()) => b.set_label(&format!("CHANNEL {next}…")),
                Err(e) => eprintln!("channel: {e}"),
            }
        });
        let w = Rc::downgrade(&d);
        d.tile_edit_btn.connect_clicked(move |_| {
            let Some(d) = w.upgrade() else { return };
            d.editing_tiles.set(!d.editing_tiles.get());
            d.render_tile_editor();
        });
        for p in &d.panels {
            let w = Rc::downgrade(&d);
            p.connect_hidden(move || {
                if let Some(d) = w.upgrade() {
                    d.update_show_hidden();
                }
            });
        }
        let w = Rc::downgrade(&d);
        d.show_hidden.connect_clicked(move |_| {
            let Some(d) = w.upgrade() else { return };
            for p in &d.panels {
                p.set_hidden(false);
            }
            d.update_show_hidden();
        });
        let w = Rc::downgrade(&d);
        reset.connect_clicked(move |_| {
            let Some(d) = w.upgrade() else { return };
            d.controls.lock.lock();
            for p in &d.panels {
                p.dock();
            }
            *d.shell.layout.borrow_mut() = Layout::default();
            d.shell.save();
            for p in &d.panels {
                p.restore();
            }
            d.update_show_hidden();
            d.arrange_tiles();
            d.render_tile_editor();
            if let Some(sw) = d.switcher.borrow().as_ref() {
                d.shown.set(None);
                d.apply_page(sw.shown(), sw.auto(), sw.peeking());
            }
        });
        d.arrange_tiles();
        d.apply_page(Context::Vehicle, Context::Vehicle, false);
        d
    }

    fn default_tiles() -> Vec<String> {
        TILES.iter().map(|(t, _)| (*t).to_owned()).collect()
    }

    /// The tiles the user shows, in order.
    fn chosen_tiles(&self) -> Vec<String> {
        self.shell.layout.borrow().tile_list(&Self::default_tiles())
    }

    fn store_tiles(self: &Rc<Self>, list: Vec<String>) {
        self.shell.layout.borrow_mut().set_tiles(list, &Self::default_tiles());
        self.shell.save();
        self.arrange_tiles();
        self.render_tile_editor();
    }

    /// Put the tiles in the user's order (hidden ones last) and show the right ones.
    fn arrange_tiles(&self) {
        let chosen = self.chosen_tiles();
        let rank = |t: &str| chosen.iter().position(|x| x == t).unwrap_or(usize::MAX);
        let mut order: Vec<&Tile> = self.tiles.iter().collect();
        order.sort_by_key(|t| rank(t.title));
        for t in &order {
            self.flow.remove(&t.frame);
        }
        for t in &order {
            self.flow.insert(&t.frame, -1);
        }
        self.apply_tile_visibility(self.shown.get().unwrap_or(Context::Vehicle));
    }

    /// A tile shows when the user keeps it and the page uses it.
    fn apply_tile_visibility(&self, page: Context) {
        let chosen = self.chosen_tiles();
        for t in &self.tiles {
            let on = chosen.iter().any(|x| x == t.title) && (page == Context::Vehicle || ON_FOOT_TILES.contains(&t.title));
            if let Some(child) = t.frame.parent() {
                child.set_visible(on);
            }
        }
    }

    /// The tile editor: click a tile to show or hide it, arrows to move it.
    fn render_tile_editor(self: &Rc<Self>) {
        let editing = self.editing_tiles.get();
        self.tile_edit_btn.set_label(if editing { "DONE" } else { "EDIT" });
        self.flow.set_visible(!editing);
        self.tile_editor.set_visible(editing);
        while let Some(ch) = self.tile_editor.first_child() {
            self.tile_editor.remove(&ch);
        }
        if !editing {
            return;
        }
        self.tile_editor.append(&label("click a tile to show or hide it, arrows to move it; RESET LAYOUT restores them all", "tile-note"));
        let chosen = self.chosen_tiles();
        let rest: Vec<String> = Self::default_tiles().into_iter().filter(|t| !chosen.contains(t)).collect();
        for (i, title) in chosen.iter().chain(rest.iter()).enumerate() {
            let on = i < chosen.len();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let toggle = gtk::Button::with_label(&format!("{} {title}", if on { "■" } else { "□" }));
            toggle.add_css_class("hdr-btn");
            toggle.set_focus_on_click(false);
            toggle.set_hexpand(true);
            toggle.set_tooltip_text(Some(if on { "shown: click to hide" } else { "hidden: click to show" }));
            let (w, t) = (Rc::downgrade(self), title.clone());
            toggle.connect_clicked(move |_| {
                let Some(d) = w.upgrade() else { return };
                let mut list = d.chosen_tiles();
                sc_cockpit_core::layout::toggle(&mut list, &t);
                d.store_tiles(list);
            });
            row.append(&toggle);
            if on {
                for (text, step) in [("◀", -1i32), ("▶", 1)] {
                    let b = gtk::Button::with_label(text);
                    b.add_css_class("hdr-btn");
                    b.set_focus_on_click(false);
                    b.set_tooltip_text(Some(if step < 0 { "move earlier" } else { "move later" }));
                    let (w, t) = (Rc::downgrade(self), title.clone());
                    b.connect_clicked(move |_| {
                        let Some(d) = w.upgrade() else { return };
                        let mut list = d.chosen_tiles();
                        if sc_cockpit_core::layout::shift(&mut list, &t, step) {
                            d.store_tiles(list);
                        }
                    });
                    row.append(&b);
                }
            }
            self.tile_editor.append(&row);
        }
    }

    pub fn root(&self) -> &gtk::Box {
        &self.root
    }

    /// Pop panels back out where they were last time; hidden and folded as saved.
    pub fn restore_layout(&self) {
        for p in &self.panels {
            p.restore();
        }
        self.update_show_hidden();
    }

    /// SHOW HIDDEN is there while the user has hidden panels.
    fn update_show_hidden(&self) {
        let hidden = self.shell.layout.borrow().hidden_panels();
        self.show_hidden.set_visible(!hidden.is_empty());
        self.show_hidden.set_tooltip_text(Some(&format!("show the hidden panels again ({})", hidden.join(", "))));
    }

    pub fn show_status(self: &Rc<Self>, s: &crate::status::Status) {
        *self.last_status.borrow_mut() = Some(s.clone());
        self.rejudge(true);
        self.game_running.set(s.running);
        *self.channels.borrow_mut() = s.channels.clone();
        self.channel_btn.set_sensitive(s.channels.len() > 1);
        self.channel_btn.set_tooltip_text(Some(&format!(
            "the channel whose keybinds the buttons use; click for the next ({})",
            if s.channels.is_empty() { "none found".to_owned() } else { s.channels.join(", ") }
        )));
        if let Some(name) = &s.in_use {
            self.channel_btn.set_label(&format!("CHANNEL {name}"));
        }
        if s.in_use != *self.catalog_for.borrow() {
            self.load_catalog(s.in_use.clone());
        }
    }

    /// Judge again whether the running game sends telemetry; rewrite the
    /// status when the verdict or the status changed.
    fn rejudge(&self, status_changed: bool) {
        let guard = self.last_status.borrow();
        let Some(s) = guard.as_ref() else { return };
        let v = self.judge.borrow_mut().judge(s, self.feed.get(), Instant::now());
        let changed = *self.verdict.borrow() != v;
        if changed {
            if let crate::status::Verdict::BuildSendsNone(why) = &v {
                eprintln!("telemetry: this build sends no telemetry: {why}");
            }
            *self.verdict.borrow_mut() = v.clone();
        }
        if changed || status_changed {
            self.status.set_text(&crate::status::describe_judged(s, Some(&v)));
        }
    }

    /// Load the buttons for `channel`'s keybinds off the main thread.
    fn load_catalog(self: &Rc<Self>, channel: Option<String>) {
        *self.catalog_for.borrow_mut() = channel.clone();
        let Some(name) = channel else {
            self.controls.set_catalog(Err("no channel in use".into()));
            return;
        };
        let w = Rc::downgrade(self);
        gtk::glib::spawn_future_local(async move {
            let n = name.clone();
            let res = gtk::gio::spawn_blocking(move || crate::binds::load_named(&n)).await.unwrap_or_else(|_| Err("loading the keybinds failed".into()));
            let Some(d) = w.upgrade() else { return };
            // A later choice wins over a slow load.
            if d.catalog_for.borrow().as_deref() != Some(name.as_str()) {
                return;
            }
            match &res {
                Ok(_) => eprintln!("buttons: keybinds of {name} loaded"),
                Err(e) => eprintln!("buttons: {e}"),
            }
            d.controls.set_catalog(res);
        });
    }

    fn refresh(&self) {
        let st = self.switcher.borrow().as_ref().map(|s| (s.shown(), s.auto(), s.peeking()));
        let (shown, auto, peeking) = st.unwrap_or((Context::Vehicle, Context::Vehicle, false));
        self.apply_page(shown, auto, peeking);
    }

    fn apply_page(&self, shown: Context, auto: Context, peeking: bool) {
        let social = self.social_open.get();
        self.social_tab.remove_css_class("peek");
        if social {
            self.social_tab.add_css_class("peek");
        }
        self.social_page.set_visible(social);
        self.social_panel.set_shown(!social);
        for (c, b) in &self.tabs {
            for cls in ["shown", "peek"] {
                b.remove_css_class(cls);
            }
            if social {
                continue;
            }
            if *c == shown {
                b.add_css_class(if peeking { "peek" } else { "shown" });
            }
            let tip = if *c == auto { "the page for where you are now" } else { "click to peek; the page switches back when your context changes" };
            b.set_tooltip_text(Some(tip));
        }
        self.peek_note.set_visible(peeking && !social);
        if peeking {
            self.peek_note.set_text(&format!("peeking at {} (you are {}); the page follows you again when you {}", shown.title(), auto.title().to_lowercase(), if auto == Context::OnFoot { "sit down" } else { "get up" }));
        }
        self.apply_tile_visibility(shown);
        self.ship_panel.set_shown(shown == Context::Vehicle && !social);
        for p in &self.panels {
            if p.name == "status" || p.name == "controls" {
                p.set_shown(!social);
            }
        }
        self.controls.set_page(shown, self.live_known.get().then_some(auto));
        if self.shown.replace(Some(shown)) != Some(shown) {
            eprintln!("page: {}{}", shown.key(), if peeking { " (peek)" } else { "" });
        }
    }

    /// The game runs without telemetry: blank tiles, no demo motion, and the
    /// page stays where the user put it (no fake context changes).
    fn show_no_data(&self) {
        if self.live_known.replace(false) {
            self.shown.set(None);
        }
        if self.shown.get().is_none() {
            self.refresh();
        }
        for tile in &self.tiles {
            tile.value.set_text("—");
            tile.note.set_text("no telemetry this session");
            tile.frame.add_css_class("demo");
            for c in ["on", "off", "alert"] {
                tile.frame.remove_css_class(c);
            }
        }
        self.ship.no_data("no telemetry this session");
    }

    pub fn show(&self, u: &Update) {
        let now = Instant::now();
        {
            let mut a = self.arrivals.borrow_mut();
            a.push_back(now);
            while a.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(2)) {
                a.pop_front();
            }
            self.rate.set_text(&format!("{:.0} frames/s", a.len() as f64 / 2.0));
        }
        let mode = match &u.mode {
            Mode::Live => "live",
            Mode::Demo { .. } if self.game_running.get() => "no telemetry",
            Mode::Demo { .. } => "demo",
        };
        if self.logged_mode.replace(mode) != mode {
            eprintln!("data: {mode}");
        }
        let check = match &u.mode {
            Mode::Live => "live check: receiving telemetry frames".to_owned(),
            Mode::Demo { reason, .. } => format!("live check: {reason}"),
        };
        self.feed.set(crate::status::Feed::from(&u.mode));
        self.rejudge(false);
        if self.live_check.text() != check {
            self.live_check.set_text(&check);
        }
        match &u.mode {
            Mode::Live => {
                self.badge.set_text("LIVE");
                self.badge.remove_css_class("demo");
                self.badge.add_css_class("live");
                self.reason.set_text("");
            }
            Mode::Demo { .. } if self.game_running.get() => {
                self.badge.set_text("NO TELEMETRY");
                self.badge.remove_css_class("live");
                self.badge.add_css_class("demo");
                let why = match &*self.verdict.borrow() {
                    crate::status::Verdict::BuildSendsNone(w) => format!("this build sends no telemetry: {w}; buttons still work"),
                    crate::status::Verdict::NotAskedFor => "the game was started without telemetry, so there is nothing to show; buttons still work".to_owned(),
                    _ => "waiting for the game's telemetry; buttons still work".to_owned(),
                };
                self.reason.set_text(&why);
                self.show_no_data();
                return;
            }
            Mode::Demo { reason, .. } => {
                self.badge.set_text("DEMO");
                self.badge.remove_css_class("live");
                self.badge.add_css_class("demo");
                self.reason.set_text(&format!("demo data, not the game — {reason}"));
            }
        }
        let live = matches!(u.mode, Mode::Live);
        if self.live_known.replace(live) != live {
            self.shown.set(None); // re-apply the page with the new knowledge
        }
        let ctx = context::from_frame(&self.map, &u.frame.leaves);
        let t = self.started.elapsed().as_secs_f64();
        let auto_before = self.switcher.borrow().as_ref().map(|s| s.auto());
        let page = {
            let mut sw = self.switcher.borrow_mut();
            let changed = match (sw.as_mut(), ctx) {
                (Some(s), c) => s.update(c, t),
                // The first known context is taken at once.
                (None, Some(c)) => {
                    *sw = Some(Switcher::new(c, SETTLE_SECONDS));
                    true
                }
                (None, None) => false,
            };
            sw.as_ref().filter(|_| changed || self.shown.get().is_none()).map(|s| (s.shown(), s.auto(), s.peeking()))
        };
        let auto_now = self.switcher.borrow().as_ref().map(|s| s.auto());
        if auto_now != auto_before && self.social_open.get() {
            // The SOCIAL page is a peek: a context change ends it.
            self.social_open.set(false);
            self.refresh();
        } else if let Some((shown, auto, peeking)) = page {
            self.apply_page(shown, auto, peeking);
        }
        let vehicle = !text(&self.map, &u.frame.leaves, "vehicle_name").is_empty();
        self.ship.show(&self.map, u, vehicle);
        if matches!(u.mode, Mode::Live) {
            let f = &u.frame.leaves;
            let ship = text(&self.map, f, "vehicle_class");
            self.social.status(sc_cockpit_social::payload::MemberStatus {
                ship: (vehicle && !ship.is_empty()).then_some(ship),
                shields: if vehicle { flag(&self.map, f, "shield_power_a").zip(flag(&self.map, f, "shield_power_b")).map(|(a, b)| a && b) } else { None },
                flight_mode: if vehicle { flag(&self.map, f, "coupled_active").map(|c| if c { "coupled".into() } else { "decoupled".into() }) } else { None },
                speed: if vehicle { float(&self.map, f, "speed_mps") } else { None },
                ..Default::default()
            });
        }
        for (tile, (_, render)) in self.tiles.iter().zip(TILES) {
            let s = render(&self.map, &u.frame.leaves, vehicle);
            tile.value.set_text(&s.value);
            // Demo values must never pass for the game's.
            if live {
                tile.note.set_text(&s.note);
                tile.frame.remove_css_class("demo");
            } else {
                tile.note.set_text("demo data, not the game");
                tile.frame.add_css_class("demo");
            }
            for c in ["on", "off", "alert"] {
                tile.frame.remove_css_class(c);
            }
            match s.tone {
                Tone::On => tile.frame.add_css_class("on"),
                Tone::Off => tile.frame.add_css_class("off"),
                Tone::Alert => tile.frame.add_css_class("alert"),
                Tone::Plain => {}
            }
        }
    }
}
