//! The click lock (SPEC §6): control buttons start locked; one click on the
//! lock opens them for a set time, then they lock again by themselves.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

pub struct ClickLock {
    pub button: gtk::Button,
    seconds: u32,
    left: Cell<u32>,
    timer: RefCell<Option<glib::SourceId>>,
    /// (button, could send if unlocked)
    controls: RefCell<Vec<(gtk::Button, bool)>>,
}

impl ClickLock {
    pub fn new(seconds: u32) -> Rc<ClickLock> {
        let button = gtk::Button::new();
        button.add_css_class("hdr-btn");
        button.set_focus_on_click(false);
        let l = Rc::new(ClickLock { button, seconds: seconds.max(1), left: Cell::new(0), timer: RefCell::new(None), controls: RefCell::new(Vec::new()) });
        let w = Rc::downgrade(&l);
        l.button.connect_clicked(move |_| {
            if let Some(l) = w.upgrade() {
                if l.locked() { l.unlock() } else { l.lock() }
            }
        });
        l.refresh();
        l
    }

    pub fn add(&self, b: gtk::Button, can_send: bool) {
        self.controls.borrow_mut().push((b, can_send));
        self.refresh();
    }

    /// Forget the controls (they are being rebuilt).
    pub fn clear(&self) {
        self.controls.borrow_mut().clear();
    }

    pub fn locked(&self) -> bool {
        self.left.get() == 0
    }

    pub fn lock(&self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
        self.left.set(0);
        self.refresh();
    }

    fn unlock(self: &Rc<Self>) {
        self.left.set(self.seconds);
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_seconds_local(1, move || {
            let Some(l) = w.upgrade() else { return glib::ControlFlow::Break };
            let n = l.left.get().saturating_sub(1);
            l.left.set(n);
            l.refresh();
            if n == 0 {
                l.timer.borrow_mut().take();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        if let Some(old) = self.timer.borrow_mut().replace(id) {
            old.remove();
        }
        self.refresh();
    }

    fn refresh(&self) {
        let locked = self.locked();
        if locked {
            self.button.set_label("LOCKED");
            self.button.remove_css_class("unlocked");
            self.button.set_tooltip_text(Some(&format!("controls are locked against stray clicks; click to unlock for {} s", self.seconds)));
        } else {
            self.button.set_label(&format!("UNLOCKED {}s", self.left.get()));
            self.button.add_css_class("unlocked");
            self.button.set_tooltip_text(Some("click to lock now"));
        }
        for (b, can_send) in self.controls.borrow().iter() {
            // Locked buttons stay clickable so a click can say why nothing was sent.
            b.set_sensitive(*can_send);
            if locked {
                b.add_css_class("locked");
            } else {
                b.remove_css_class("locked");
            }
        }
    }
}
