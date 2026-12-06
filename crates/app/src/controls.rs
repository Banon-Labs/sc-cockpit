//! The page's control buttons, and the editor that picks and orders them
//! (SPEC §6). A page offers only catalogue actions whose actionmaps are live
//! in its context; a peeked page's buttons are disabled when the game would
//! not take them where the player is.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use sc_cockpit_core::buttons::{Resolved, Trigger, key_text};
use sc_cockpit_core::context::{Context, contexts_of};

use crate::lock::ClickLock;
use crate::panel::Shell;
use crate::sender::Sender;

/// Key sending through uinput, verified in game (SOURCES.md).
pub const SENDING_ENABLED: bool = true;

pub struct Controls {
    pub body: gtk::Box,
    pub header: gtk::Box,
    pub lock: Rc<ClickLock>,
    shell: Rc<Shell>,
    /// The buttons resolved against the channel's keybinds; the error says why there are none.
    catalog: RefCell<Rc<Result<Vec<Resolved>, String>>>,
    page: Cell<Context>,
    /// Where the player is; `None` without live telemetry (unknown).
    live: Cell<Option<Context>>,
    editing: Cell<bool>,
    edit_btn: gtk::Button,
    reset_btn: gtk::Button,
    sender: Sender,
    last: gtk::Label,
    /// Weak self for the button callbacks built in `render`.
    me: RefCell<std::rc::Weak<Controls>>,
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class(class);
    l.set_xalign(0.0);
    l
}

fn hdr_button(text: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("hdr-btn");
    b.set_focus_on_click(false);
    b.set_tooltip_text(Some(tip));
    b
}

impl Controls {
    pub fn new(shell: Rc<Shell>, catalog: Result<Vec<Resolved>, String>) -> Rc<Controls> {
        let lock = ClickLock::new(shell.layout.borrow().unlock_seconds);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let edit_btn = hdr_button("EDIT", "choose and order this page's buttons");
        let reset_btn = hdr_button("DEFAULTS", "put this page's buttons back to the defaults");
        reset_btn.set_visible(false);
        let last = label("", "tile-note");
        last.set_ellipsize(gtk::pango::EllipsizeMode::End);
        last.set_max_width_chars(48);
        header.append(&last);
        header.append(&reset_btn);
        header.append(&edit_btn);
        header.append(&lock.button);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let (sender, results) = Sender::start();
        let c = Rc::new(Controls {
            body,
            header,
            lock,
            shell,
            catalog: RefCell::new(Rc::new(catalog)),
            page: Cell::new(Context::Vehicle),
            live: Cell::new(None),
            editing: Cell::new(false),
            edit_btn,
            reset_btn,
            sender,
            last,
            me: RefCell::new(std::rc::Weak::new()),
        });
        *c.me.borrow_mut() = Rc::downgrade(&c);
        let w = Rc::downgrade(&c);
        gtk::glib::spawn_future_local(async move {
            while let Ok(line) = results.recv().await {
                let Some(c) = w.upgrade() else { return };
                eprintln!("keys: {line}");
                c.last.set_text(&line);
                c.last.set_tooltip_text(Some(&line));
            }
        });
        // Unlocking makes the virtual keyboard, so it is ready by the first press.
        let w = Rc::downgrade(&c);
        c.lock.button.connect_clicked(move |_| {
            if let Some(c) = w.upgrade()
                && !c.lock.locked()
            {
                c.sender.warm();
            }
        });
        let w = Rc::downgrade(&c);
        c.edit_btn.connect_clicked(move |_| {
            if let Some(c) = w.upgrade() {
                c.editing.set(!c.editing.get());
                c.render();
            }
        });
        let w = Rc::downgrade(&c);
        c.reset_btn.connect_clicked(move |_| {
            if let Some(c) = w.upgrade() {
                let page = c.page.get();
                let def = c.defaults(page);
                c.shell.layout.borrow_mut().set_page_buttons(page.key(), def.clone(), &def);
                c.shell.save();
                c.render();
            }
        });
        c.render();
        c
    }

    fn catalog(&self) -> Rc<Result<Vec<Resolved>, String>> {
        self.catalog.borrow().clone()
    }

    /// New keybinds (another channel, or loaded later): show their buttons.
    pub fn set_catalog(&self, catalog: Result<Vec<Resolved>, String>) {
        *self.catalog.borrow_mut() = Rc::new(catalog);
        self.render();
    }

    /// Default buttons for a page: every catalogue action offered on it, in catalogue order.
    fn defaults(&self, page: Context) -> Vec<String> {
        let cat = self.catalog();
        let all: &[Resolved] = cat.as_deref().unwrap_or(&[]);
        all.iter().filter(|r| contexts_of(&r.maps).contains(&page)).map(|r| r.def.action.clone()).collect()
    }

    /// The page's chosen actions, dropping any no longer offered.
    fn chosen(&self, page: Context) -> Vec<String> {
        let def = self.defaults(page);
        self.shell.layout.borrow().page_buttons(page.key(), &def).into_iter().filter(|a| def.contains(a)).collect()
    }

    fn store(&self, page: Context, list: Vec<String>) {
        let def = self.defaults(page);
        self.shell.layout.borrow_mut().set_page_buttons(page.key(), list, &def);
        self.shell.save();
    }

    /// Show `page`'s buttons; `live` is the page for where the player is,
    /// `None` when that is unknown (no live telemetry): then every page sends.
    pub fn set_page(&self, page: Context, live: Option<Context>) {
        let changed = self.page.replace(page) != page;
        self.live.set(live);
        if changed {
            self.editing.set(false);
        }
        self.render();
    }

    fn clear(&self) {
        while let Some(ch) = self.body.first_child() {
            self.body.remove(&ch);
        }
        self.lock.clear();
    }

    fn render(&self) {
        self.clear();
        let editing = self.editing.get();
        self.edit_btn.set_label(if editing { "DONE" } else { "EDIT" });
        self.reset_btn.set_visible(editing);
        let cat = self.catalog();
        let all: &[Resolved] = match cat.as_ref() {
            Ok(v) => v,
            Err(e) => {
                self.body.append(&label(&format!("controls unavailable: {e}"), "warn"));
                return;
            }
        };
        let page = self.page.get();
        if editing {
            self.render_editor(page, all);
            return;
        }
        let chosen = self.chosen(page);
        if chosen.is_empty() {
            self.body.append(&label("no buttons on this page (EDIT to add some)", "tile-note"));
            return;
        }
        match self.live.get() {
            Some(l) if l != page => self.body.append(&label("peeking: the game takes these only on its own page", "tile-note")),
            None => self.body.append(&label("no live telemetry, so the dashboard cannot tell where you are: buttons send on every page", "tile-note")),
            _ => {}
        }
        let flow = gtk::FlowBox::new();
        flow.set_selection_mode(gtk::SelectionMode::None);
        flow.set_column_spacing(8);
        flow.set_row_spacing(8);
        flow.set_max_children_per_line(7);
        for action in &chosen {
            let Some(r) = all.iter().find(|r| &r.def.action == action) else { continue };
            let b = gtk::Button::new();
            let inner = gtk::Box::new(gtk::Orientation::Vertical, 2);
            inner.append(&label(&r.def.label, "btn-label"));
            let key = match &r.trigger {
                Trigger::Ready { combo, .. } => key_text(combo),
                _ => "no key".into(),
            };
            inner.append(&label(&key, "btn-key"));
            b.set_child(Some(&inner));
            b.add_css_class("ctl");
            let mut tip = crate::binds::describe(r);
            if !SENDING_ENABLED {
                tip.push_str(" — key sending not enabled yet");
            }
            b.set_tooltip_text(Some(&tip));
            b.set_focus_on_click(false);
            if let Trigger::Ready { combo, codes, presses, hold, .. } = &r.trigger {
                let (what, codes, presses, hold) = (format!("{} ({})", r.def.label, key_text(combo)), codes.clone(), *presses, *hold);
                let w = self.me.borrow().clone();
                b.connect_clicked(move |_| {
                    let Some(c) = w.upgrade() else { return };
                    if c.lock.locked() {
                        eprintln!("keys: click on {what} ignored: controls are locked");
                        c.last.set_text("locked: click LOCKED first, then the button within the unlock time");
                    } else if !c.live.get().is_none_or(|l| l == page) {
                        eprintln!("keys: click on {what} ignored: not the page for where you are");
                    } else {
                        eprintln!("keys: click on {what}: sending");
                        c.sender.press(what.clone(), codes.clone(), presses, hold);
                    }
                });
            }
            flow.insert(&b, -1);
            let can_send = SENDING_ENABLED && matches!(r.trigger, Trigger::Ready { .. }) && self.live.get().is_none_or(|l| l == page);
            self.lock.add(b, can_send);
        }
        self.body.append(&flow);
    }

    fn render_editor(&self, page: Context, all: &[Resolved]) {
        self.body.append(&label(&format!("{}: click a button to show or hide it, arrows to move it", page.title()), "tile-note"));
        let chosen = self.chosen(page);
        let rest: Vec<String> = self.defaults(page).into_iter().filter(|a| !chosen.contains(a)).collect();
        for (i, action) in chosen.iter().chain(rest.iter()).enumerate() {
            let Some(r) = all.iter().find(|r| &r.def.action == action) else { continue };
            let on = i < chosen.len();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let toggle = hdr_button(&format!("{} {}", if on { "■" } else { "□" }, r.def.label), if on { "shown: click to hide" } else { "hidden: click to show" });
            toggle.set_hexpand(true);
            let w = self.me.borrow().clone();
            let a = action.clone();
            toggle.connect_clicked(move |_| {
                let Some(c) = w.upgrade() else { return };
                let mut list = c.chosen(page);
                match list.iter().position(|x| *x == a) {
                    Some(p) => {
                        list.remove(p);
                    }
                    None => list.push(a.clone()),
                }
                c.store(page, list);
                c.render();
            });
            row.append(&toggle);
            if on {
                for (text, step) in [("◀", -1i32), ("▶", 1)] {
                    let b = hdr_button(text, if step < 0 { "move earlier" } else { "move later" });
                    let w = self.me.borrow().clone();
                    let a = action.clone();
                    b.connect_clicked(move |_| {
                        let Some(c) = w.upgrade() else { return };
                        let mut list = c.chosen(page);
                        if let Some(p) = list.iter().position(|x| *x == a) {
                            let q = p as i32 + step;
                            if q >= 0 && (q as usize) < list.len() {
                                list.swap(p, q as usize);
                                c.store(page, list);
                                c.render();
                            }
                        }
                    });
                    row.append(&b);
                }
            }
            self.body.append(&row);
        }
    }
}
