//! Panels that pop out of the dashboard into their own no-focus layer
//! surface in a monitor corner or along an edge, and dock back (SPEC §6). The user can hide a
//! panel (RESET LAYOUT or SHOW HIDDEN brings it back), and fold one made
//! collapsible to its header. Popping out is only
//! offered with layer-shell: an ordinary window would take keyboard focus from
//! the game when clicked (SPEC §7).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use sc_cockpit_core::layout::{Anchor, Layout, PanelState};

/// Gap between a popped-out panel and the monitor edges: none, so the panel
/// sits flush (SPEC §10). With focus following the mouse, a gap over another
/// window gave that window focus on the way to the panel in the live test
/// (SOURCES.md, "Linux input and windows", the 24 px margin row).
pub const MARGIN: i32 = 0;

/// What every panel shares: the app, where to put pop-outs, the saved layout.
pub struct Shell {
    pub app: gtk::Application,
    pub main: glib::WeakRef<gtk::Window>,
    pub monitor: Option<gdk::Monitor>,
    pub layer_ok: bool,
    pub layout: RefCell<Layout>,
    pub layout_path: Option<PathBuf>,
}

impl Shell {
    /// The monitor given on the command line, else the one the main surface is on.
    fn monitor(&self) -> Option<gdk::Monitor> {
        if self.monitor.is_some() {
            return self.monitor.clone();
        }
        let main = self.main.upgrade()?;
        let surface = main.surface()?;
        gdk::Display::default()?.monitor_at_surface(&surface)
    }

    pub fn save(&self) {
        let Some(p) = &self.layout_path else { return };
        if let Err(e) = self.layout.borrow().save(p) {
            eprintln!("layout: {e}");
        }
    }
}

pub struct Panel {
    shell: Rc<Shell>,
    pub name: &'static str,
    title: &'static str,
    frame: gtk::Box,
    slot: gtk::Box,
    pop_btn: gtk::Button,
    move_btn: gtk::Button,
    fold_btn: Option<gtk::Button>,
    body: gtk::Widget,
    window: RefCell<Option<gtk::Window>>,
    /// False while the current page has no use for this panel.
    shown: Cell<bool>,
    /// Called after the user hides the panel.
    on_hidden: RefCell<Option<Box<dyn Fn()>>>,
}

fn small_button(text: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("hdr-btn");
    b.set_focus_on_click(false);
    b.set_tooltip_text(Some(tip));
    b
}

/// Anchor a layer surface to the edges `a` names.
pub fn anchor(w: &gtk::Window, a: Anchor) {
    let e = a.edges();
    w.set_anchor(Edge::Top, e.top);
    w.set_anchor(Edge::Bottom, e.bottom);
    w.set_anchor(Edge::Left, e.left);
    w.set_anchor(Edge::Right, e.right);
}

impl Panel {
    /// `extra` goes in the panel's header and travels with it when popped out.
    /// A `collapsible` panel gets a button that folds it to its header.
    pub fn new(shell: Rc<Shell>, name: &'static str, title: &'static str, body: &impl IsA<gtk::Widget>, extra: Option<&gtk::Widget>, collapsible: bool) -> Rc<Panel> {
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 6);
        frame.add_css_class("panel");
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let t = gtk::Label::new(Some(title));
        t.add_css_class("section");
        t.set_xalign(0.0);
        t.set_hexpand(true);
        header.append(&t);
        if let Some(e) = extra {
            header.append(e);
        }
        let move_btn = small_button("MOVE", "move this panel to the next corner or edge");
        move_btn.set_visible(false);
        header.append(&move_btn);
        let pop_btn = small_button("POP OUT", "show this panel on its own in a corner or along an edge of the monitor");
        if !shell.layer_ok {
            pop_btn.set_sensitive(false);
            pop_btn.set_tooltip_text(Some("needs layer-shell: an ordinary window would take focus from the game"));
        }
        header.append(&pop_btn);
        let hide_btn = small_button("HIDE", "hide this panel; SHOW HIDDEN or RESET LAYOUT brings it back");
        header.append(&hide_btn);
        let fold_btn = collapsible.then(|| {
            let b = small_button("▾", "fold this panel to its header");
            header.prepend(&b);
            b
        });
        frame.append(&header);
        frame.append(body);

        let slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        slot.append(&frame);

        let body = body.clone().upcast::<gtk::Widget>();
        let p = Rc::new(Panel {
            shell,
            name,
            title,
            frame,
            slot,
            pop_btn,
            move_btn,
            fold_btn,
            body,
            window: RefCell::new(None),
            shown: Cell::new(true),
            on_hidden: RefCell::new(None),
        });
        let w = Rc::downgrade(&p);
        hide_btn.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.set_hidden(true);
                if let Some(f) = p.on_hidden.borrow().as_ref() {
                    f();
                }
            }
        });
        if let Some(b) = &p.fold_btn {
            let w = Rc::downgrade(&p);
            b.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    let collapsed = !p.state().collapsed;
                    p.set_state(PanelState { collapsed, ..p.state() });
                    p.apply_fold();
                }
            });
        }
        let w = Rc::downgrade(&p);
        p.pop_btn.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                if p.window.borrow().is_some() { p.dock() } else { p.pop_out() }
            }
        });
        let w = Rc::downgrade(&p);
        p.move_btn.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.next_place();
            }
        });
        p
    }

    /// Where the panel sits in the main dashboard.
    pub fn slot(&self) -> &gtk::Box {
        &self.slot
    }

    fn state(&self) -> PanelState {
        self.shell.layout.borrow().panel(self.name)
    }

    /// Run `f` after the user hides this panel.
    pub fn connect_hidden(&self, f: impl Fn() + 'static) {
        *self.on_hidden.borrow_mut() = Some(Box::new(f));
    }

    /// The page wants it and the user has not hidden it.
    fn visible(&self) -> bool {
        self.shown.get() && !self.state().hidden
    }

    fn apply_visibility(&self) {
        let v = self.visible();
        match self.window.borrow().as_ref() {
            Some(w) => w.set_visible(v),
            None => self.slot.set_visible(v),
        }
    }

    fn apply_fold(&self) {
        let Some(b) = &self.fold_btn else { return };
        let collapsed = self.state().collapsed;
        self.body.set_visible(!collapsed);
        b.set_label(if collapsed { "▸" } else { "▾" });
        b.set_tooltip_text(Some(if collapsed { "unfold this panel" } else { "fold this panel to its header" }));
    }

    /// Hide or show the panel for the user (saved), wherever it is.
    pub fn set_hidden(&self, hidden: bool) {
        if self.state().hidden != hidden {
            self.set_state(PanelState { hidden, ..self.state() });
        }
        self.apply_visibility();
    }

    fn set_state(&self, s: PanelState) {
        self.shell.layout.borrow_mut().set_panel(self.name, s);
        self.shell.save();
    }

    pub fn pop_out(&self) {
        if !self.shell.layer_ok || self.window.borrow().is_some() {
            return;
        }
        let place = self.state().anchor;
        let win = gtk::Window::builder().application(&self.shell.app).title(self.title).build();
        win.init_layer_shell();
        win.set_namespace(Some("sc-cockpit-panel"));
        win.set_layer(Layer::Top);
        win.set_keyboard_mode(KeyboardMode::None);
        if let Some(m) = self.shell.monitor() {
            win.set_monitor(Some(&m));
        }
        for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            win.set_margin(e, MARGIN);
        }
        anchor(&win, place);
        self.slot.remove(&self.frame);
        self.slot.set_visible(false);
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        holder.add_css_class("dash");
        holder.append(&self.frame);
        win.set_child(Some(&holder));
        if self.visible() {
            win.present();
        }
        *self.window.borrow_mut() = Some(win);
        self.pop_btn.set_label("DOCK");
        self.pop_btn.set_tooltip_text(Some("put this panel back in the dashboard"));
        self.move_btn.set_visible(true);
        self.move_btn.set_tooltip_text(Some(&format!("now {}; click for the next place", place.name())));
        self.set_state(PanelState { popped: true, anchor: place, ..self.state() });
    }

    pub fn dock(&self) {
        let Some(win) = self.window.borrow_mut().take() else { return };
        if let Some(holder) = self.frame.parent().and_downcast::<gtk::Box>() {
            holder.remove(&self.frame);
        }
        win.destroy();
        self.slot.append(&self.frame);
        self.slot.set_visible(self.visible());
        self.pop_btn.set_label("POP OUT");
        self.pop_btn.set_tooltip_text(Some("show this panel on its own in a corner or along an edge of the monitor"));
        self.move_btn.set_visible(false);
        self.set_state(PanelState { popped: false, ..self.state() });
    }

    /// Clockwise through the four corners and the four edges.
    fn next_place(&self) {
        let place = self.state().anchor.next();
        if let Some(win) = self.window.borrow().as_ref() {
            anchor(win, place);
        }
        self.move_btn.set_tooltip_text(Some(&format!("now {}; click for the next place", place.name())));
        self.set_state(PanelState { popped: self.window.borrow().is_some(), anchor: place, ..self.state() });
    }

    /// Show or hide the panel, docked or popped out, keeping its place.
    pub fn set_shown(&self, shown: bool) {
        if self.shown.replace(shown) == shown {
            return;
        }
        self.apply_visibility();
    }

    /// Re-open as saved last time (also after the layout was reset).
    pub fn restore(&self) {
        if self.state().popped {
            self.pop_out();
        }
        self.apply_visibility();
        self.apply_fold();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pop_outs_sit_flush_against_the_edges() {
        assert_eq!(super::MARGIN, 0);
    }
}
