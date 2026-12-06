//! Notification overlay (SPEC §8): one toast at a time, 5 seconds each, no
//! sound, on a layer-shell surface on the overlay layer over the game's
//! monitor, with no keyboard and an empty input region, so it can neither
//! take focus nor be clicked (clicks go through to the game). Without
//! layer-shell there is no overlay; never an ordinary window.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::{Deserialize, Serialize};

/// How long one toast stays up.
pub const TOAST: Duration = Duration::from_secs(5);
/// Toasts waiting beyond this many are dropped (oldest first): the dashboard
/// keeps the full list anyway.
const MAX_WAITING: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub fn next(self) -> Corner {
        match self {
            Corner::TopLeft => Corner::TopRight,
            Corner::TopRight => Corner::BottomRight,
            Corner::BottomRight => Corner::BottomLeft,
            Corner::BottomLeft => Corner::TopLeft,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Corner::TopLeft => "top left",
            Corner::TopRight => "top right",
            Corner::BottomLeft => "bottom left",
            Corner::BottomRight => "bottom right",
        }
    }
}

/// What the overlay should do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Show(String),
    Hide,
}

/// One toast at a time, each for [`TOAST`]; the rest wait their turn.
#[derive(Debug, Default)]
pub struct Queue {
    waiting: VecDeque<String>,
    shown_since: Option<Instant>,
}

impl Queue {
    pub fn push(&mut self, text: String) {
        self.waiting.push_back(text);
        while self.waiting.len() > MAX_WAITING {
            self.waiting.pop_front();
        }
    }

    /// Advance to `now`: the next toast when the current one has had its
    /// time (or none is up), `Hide` when the last one has, else nothing.
    pub fn tick(&mut self, now: Instant) -> Option<Change> {
        let done = self.shown_since.is_none_or(|t| now.saturating_duration_since(t) >= TOAST);
        if !done {
            return None;
        }
        match self.waiting.pop_front() {
            Some(t) => {
                self.shown_since = Some(now);
                Some(Change::Show(t))
            }
            None => self.shown_since.take().map(|_| Change::Hide),
        }
    }

    pub fn idle(&self) -> bool {
        self.waiting.is_empty() && self.shown_since.is_none()
    }
}

/// The connector name of the monitor the game window is on, from Hyprland's
/// `activewindow` while the game has focus. Only the game's own entry is
/// read; nothing about other windows is kept. `None` elsewhere.
fn game_monitor() -> Option<String> {
    let sock = crate::focus::hyprland_socket()?;
    let ask = |q: &[u8]| -> Option<serde_json::Value> {
        let mut s = std::os::unix::net::UnixStream::connect(&sock).ok()?;
        s.set_read_timeout(Some(Duration::from_millis(500))).ok()?;
        s.write_all(q).ok()?;
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).ok()?;
        serde_json::from_slice(&buf).ok()
    };
    let games = sc_cockpit_core::discovery::running_games(Path::new("/proc"));
    let active = ask(b"j/activewindow")?;
    let pid = active.get("pid")?.as_i64()?;
    if !games.iter().any(|g| i64::from(g.pid) == pid) {
        return None;
    }
    let id = active.get("monitor")?.as_i64()?;
    let monitors = ask(b"j/monitors")?;
    monitors.as_array()?.iter().find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(id))?.get("name")?.as_str().map(str::to_owned)
}

pub struct Overlay {
    window: gtk::Window,
    text: gtk::Label,
    queue: std::cell::RefCell<Queue>,
    /// Where the game was last seen; the overlay follows it.
    monitor: std::cell::RefCell<Option<String>>,
    ticking: std::cell::Cell<bool>,
}

impl Overlay {
    /// `None` without layer-shell: then there is no overlay at all.
    pub fn new(corner: Corner) -> Option<std::rc::Rc<Overlay>> {
        if !gtk4_layer_shell::is_supported() {
            return None;
        }
        let window = gtk::Window::new();
        window.init_layer_shell();
        window.set_namespace(Some("sc-cockpit-toast"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_focusable(false);
        window.set_can_target(false);
        window.set_decorated(false);
        let css = gtk::CssProvider::new();
        css.load_from_string(".toast { background-color: rgba(11, 15, 20, 0.92); color: #dfe8f2; border: 1px solid #2c3d50; border-radius: 6px; padding: 10px 16px; font-size: 14px; }");
        gtk::style_context_add_provider_for_display(&WidgetExt::display(&window), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let text = gtk::Label::new(None);
        text.add_css_class("toast");
        text.set_wrap(true);
        text.set_max_width_chars(48);
        window.set_child(Some(&text));
        // No input region: the surface cannot be clicked; clicks reach the game.
        window.connect_realize(|w| {
            if let Some(s) = w.surface() {
                s.set_input_region(Some(&gtk::cairo::Region::create()));
            }
        });
        let o = std::rc::Rc::new(Overlay { window, text, queue: Default::default(), monitor: Default::default(), ticking: Default::default() });
        o.set_corner(corner);
        Some(o)
    }

    pub fn set_corner(&self, c: Corner) {
        let (top, left) = match c {
            Corner::TopLeft => (true, true),
            Corner::TopRight => (true, false),
            Corner::BottomLeft => (false, true),
            Corner::BottomRight => (false, false),
        };
        for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            self.window.set_anchor(e, false);
            self.window.set_margin(e, 24);
        }
        self.window.set_anchor(if top { Edge::Top } else { Edge::Bottom }, true);
        self.window.set_anchor(if left { Edge::Left } else { Edge::Right }, true);
    }

    pub fn push(self: &std::rc::Rc<Self>, text: String) {
        self.queue.borrow_mut().push(text);
        self.step();
        if !self.ticking.replace(true) {
            let w = std::rc::Rc::downgrade(self);
            glib::timeout_add_local(Duration::from_millis(250), move || {
                let Some(o) = w.upgrade() else { return glib::ControlFlow::Break };
                o.step();
                if o.queue.borrow().idle() {
                    o.ticking.set(false);
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        }
    }

    /// Stop showing anything now (overlay turned off).
    pub fn clear(&self) {
        *self.queue.borrow_mut() = Queue::default();
        self.window.set_visible(false);
    }

    fn step(&self) {
        let change = self.queue.borrow_mut().tick(Instant::now());
        match change {
            Some(Change::Show(t)) => {
                if let Some(m) = game_monitor() {
                    *self.monitor.borrow_mut() = Some(m);
                }
                let mon = self.monitor.borrow().clone().and_then(|name| {
                    let list = gdk::Display::default()?.monitors();
                    (0..list.n_items()).filter_map(|i| list.item(i).and_then(|o| o.downcast::<gdk::Monitor>().ok())).find(|m| m.connector().is_some_and(|c| c.as_str() == name))
                });
                // Over the game's monitor when known; the compositor's choice otherwise.
                self.window.set_monitor(mon.as_ref());
                self.text.set_text(&t);
                self.window.set_visible(true);
            }
            Some(Change::Hide) => self.window.set_visible(false),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_toast_at_a_time_for_five_seconds() {
        let t0 = Instant::now();
        let mut q = Queue::default();
        assert!(q.idle());
        assert_eq!(q.tick(t0), None);
        q.push("a".into());
        q.push("b".into());
        assert_eq!(q.tick(t0), Some(Change::Show("a".into())));
        assert_eq!(q.tick(t0 + Duration::from_secs(4)), None, "a stays its 5 seconds");
        assert_eq!(q.tick(t0 + TOAST), Some(Change::Show("b".into())));
        assert_eq!(q.tick(t0 + TOAST + Duration::from_secs(1)), None);
        assert_eq!(q.tick(t0 + TOAST * 2), Some(Change::Hide));
        assert!(q.idle());
        assert_eq!(q.tick(t0 + TOAST * 3), None);
        for i in 0..10 {
            q.push(i.to_string());
        }
        assert_eq!(q.tick(t0), Some(Change::Show("6".into())), "only the newest few wait");
    }

    #[test]
    fn corners_cycle() {
        assert_eq!(Corner::default(), Corner::TopRight);
        let mut c = Corner::TopLeft;
        for _ in 0..4 {
            c = c.next();
        }
        assert_eq!(c, Corner::TopLeft);
    }
}
