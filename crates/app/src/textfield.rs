//! A text field that borrows the keyboard only while the user types (SPEC
//! §6): clicking it switches its layer surface to exclusive keyboard mode;
//! Enter submits, Escape cancels, and either (or the DONE button) switches the
//! surface back to no keyboard. A banner says game keys are paused meanwhile.
//! Exclusive rather than on-demand: on-demand only hands focus over on a later
//! click, so the first click would not let the user type.

use std::rc::Rc;

use gtk::prelude::*;
use gtk4_layer_shell::{KeyboardMode, LayerShell};

pub struct TextField {
    pub root: gtk::Box,
    pub entry: gtk::Entry,
    banner: gtk::Label,
}

fn set_keyboard(w: &impl IsA<gtk::Widget>, mode: KeyboardMode) {
    if let Some(win) = w.root().and_downcast::<gtk::Window>()
        && win.is_layer_window()
    {
        win.set_keyboard_mode(mode);
    }
}

impl TextField {
    /// `on_submit` gets the text on Enter or DONE; the field is cleared after.
    pub fn new(placeholder: &str, button: &str, on_submit: impl Fn(String) + 'static) -> Rc<TextField> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some(placeholder));
        entry.set_hexpand(true);
        let go = gtk::Button::with_label(button);
        go.add_css_class("hdr-btn");
        go.set_focus_on_click(false);
        row.append(&entry);
        row.append(&go);
        root.append(&row);
        let banner = gtk::Label::new(Some("typing — game keys paused (Enter or Escape to give the keyboard back)"));
        banner.add_css_class("peek-note");
        banner.set_xalign(0.0);
        banner.set_visible(false);
        root.append(&banner);
        let f = Rc::new(TextField { root, entry, banner });

        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = Rc::downgrade(&f);
        click.connect_pressed(move |_, _, _, _| {
            if let Some(f) = w.upgrade() {
                f.borrow_keyboard();
            }
        });
        f.entry.add_controller(click);

        let submit = Rc::new(on_submit);
        let (w, s) = (Rc::downgrade(&f), submit.clone());
        f.entry.connect_activate(move |e| {
            let text = e.text().to_string();
            if let Some(f) = w.upgrade() {
                f.give_back();
                f.entry.set_text("");
            }
            if !text.trim().is_empty() {
                s(text);
            }
        });
        let (w, s) = (Rc::downgrade(&f), submit);
        go.connect_clicked(move |_| {
            let Some(f) = w.upgrade() else { return };
            let text = f.entry.text().to_string();
            f.give_back();
            f.entry.set_text("");
            if !text.trim().is_empty() {
                s(text);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(&f);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape
                && let Some(f) = w.upgrade()
            {
                f.give_back();
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        f.entry.add_controller(keys);
        f
    }

    /// True while the field holds the keyboard.
    pub fn typing(&self) -> bool {
        self.banner.is_visible()
    }

    fn borrow_keyboard(&self) {
        set_keyboard(&self.entry, KeyboardMode::Exclusive);
        self.banner.set_visible(true);
        self.entry.grab_focus();
    }

    fn give_back(&self) {
        self.banner.set_visible(false);
        set_keyboard(&self.entry, KeyboardMode::None);
    }
}
