//! The dashboard's UPDATE view (SPEC §9): the check on start (when set up and
//! turned on), the new version and its changelog, INSTALL (nothing is
//! downloaded or replaced until it is clicked), CHECK NOW, and the setting
//! with one line of the privacy notice beside it. Nothing here is focusable,
//! so the view never takes keyboard focus from the game.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use sc_cockpit_core::update::{Feed, Trust};

use crate::update_cmd::{self, Found, PRIVACY_LINE};

fn button(text: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("hdr-btn");
    b.set_focus_on_click(false);
    b.set_tooltip_text(Some(tip));
    b
}

/// The header button's label for what the last check found.
pub fn header_label(found: Option<&Result<Found, String>>) -> String {
    match found {
        Some(Ok(Found::Newer(f))) => format!("UPDATE {}", f.version),
        _ => "UPDATE".into(),
    }
}

fn toggle_label(on: bool) -> String {
    format!("{} CHECK ON START", if on { "■" } else { "□" })
}

struct View {
    root: gtk::Box,
    header: gtk::Button,
    text: gtk::Label,
    changelog: gtk::TextView,
    changelog_box: gtk::ScrolledWindow,
    install: gtk::Button,
    check: gtk::Button,
    newer: RefCell<Option<Feed>>,
    set_up: bool,
}

impl View {
    fn show_found(&self, found: Result<Found, String>) {
        self.header.set_label(&header_label(Some(&found)));
        if matches!(found, Ok(Found::Newer(_))) {
            self.header.add_css_class("unlocked");
        } else {
            self.header.remove_css_class("unlocked");
        }
        self.check.set_sensitive(self.set_up);
        match found {
            Ok(f) => {
                let lines = update_cmd::describe(&f);
                self.text.set_text(&lines[0]);
                if let Found::Newer(feed) = f {
                    self.changelog.buffer().set_text(&feed.changelog);
                    self.changelog_box.set_visible(true);
                    self.install.set_visible(true);
                    self.install.set_sensitive(true);
                    if let Err(e) = update_cmd::target() {
                        self.text.set_text(&format!("{}\nINSTALL is not possible here: {e}", lines[0]));
                        self.install.set_sensitive(false);
                    }
                    *self.newer.borrow_mut() = Some(feed);
                } else {
                    self.changelog_box.set_visible(false);
                    self.install.set_visible(false);
                    *self.newer.borrow_mut() = None;
                }
            }
            Err(e) => {
                eprintln!("update check: {e}");
                self.text.set_text(&format!("update check: {e}"));
            }
        }
    }

    fn run_check(self: &Rc<Self>) {
        if !self.set_up {
            return;
        }
        self.check.set_sensitive(false);
        self.text.set_text("asking GitHub for the latest release…");
        let v = self.clone();
        gtk::glib::spawn_future_local(async move {
            let found = gtk::gio::spawn_blocking(update_cmd::check).await.unwrap_or_else(|_| Err("the check stopped unexpectedly".into()));
            v.show_found(found);
        });
    }

    fn run_install(self: &Rc<Self>) {
        let Some(feed) = self.newer.borrow().clone() else { return };
        self.install.set_sensitive(false);
        self.check.set_sensitive(false);
        self.text.set_text(&format!("downloading sc-cockpit {} and checking its signature…", feed.version));
        let v = self.clone();
        gtk::glib::spawn_future_local(async move {
            let version = feed.version.clone();
            let r = gtk::gio::spawn_blocking(move || update_cmd::install(&feed)).await.unwrap_or_else(|_| Err("the install stopped unexpectedly".into()));
            match r {
                Ok(path) => {
                    let note = update_cmd::installed_note(&version, &path);
                    eprintln!("update: {note}");
                    v.text.set_text(&note);
                    v.install.set_visible(false);
                    v.header.set_label("UPDATE");
                    v.header.remove_css_class("unlocked");
                }
                Err(e) => {
                    eprintln!("update: {e}");
                    v.text.set_text(&format!("not installed: {e}"));
                    v.install.set_sensitive(true);
                }
            }
            v.check.set_sensitive(v.set_up);
        });
    }
}

/// The view (hidden until `header` is clicked). Starts the check on start
/// when this build is set up for it and the setting is on.
pub fn view(header: &gtk::Button) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
    root.set_visible(false);
    let text = gtk::Label::new(None);
    text.add_css_class("status");
    text.set_xalign(0.0);
    text.set_wrap(true);
    root.append(&text);

    let changelog = gtk::TextView::new();
    changelog.set_editable(false);
    changelog.set_cursor_visible(false);
    changelog.set_focusable(false);
    changelog.set_wrap_mode(gtk::WrapMode::WordChar);
    let changelog_box = gtk::ScrolledWindow::builder().child(&changelog).min_content_height(80).max_content_height(260).propagate_natural_height(true).build();
    changelog_box.set_visible(false);
    root.append(&changelog_box);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let install = button("INSTALL", "download this release, check its signature against the key built into the app, and replace the AppImage; restart the dashboard after");
    install.set_visible(false);
    let check = button("CHECK NOW", "ask GitHub for the latest release");
    let close = button("CLOSE", "close this view");
    actions.append(&install);
    actions.append(&check);
    actions.append(&close);
    root.append(&actions);

    let setting = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let on = crate::install::choice().update_check;
    let toggle = button(&toggle_label(on), "look for a new release each time the dashboard starts (saved in settings.toml as update_check)");
    setting.append(&toggle);
    let privacy = gtk::Label::new(Some(PRIVACY_LINE));
    privacy.add_css_class("tile-note");
    privacy.set_xalign(0.0);
    privacy.set_wrap(true);
    setting.append(&privacy);
    root.append(&setting);

    let trust = Trust::built_in();
    let v = Rc::new(View {
        root: root.clone(),
        header: header.clone(),
        text,
        changelog,
        changelog_box,
        install: install.clone(),
        check: check.clone(),
        newer: RefCell::new(None),
        set_up: trust.is_ok(),
    });
    match &trust {
        Err(e) => {
            v.text.set_text(&format!("{e}; nothing is contacted"));
            check.set_sensitive(false);
        }
        Ok(_) if on => v.run_check(),
        Ok(_) => v.text.set_text("the check on start is off; CHECK NOW asks once"),
    }

    let w = v.clone();
    header.connect_clicked(move |_| w.root.set_visible(true));
    let w = v.clone();
    check.connect_clicked(move |_| w.run_check());
    let w = v.clone();
    install.connect_clicked(move |_| w.run_install());
    let r = v.root.clone();
    close.connect_clicked(move |_| r.set_visible(false));
    let w = v.clone();
    toggle.connect_clicked(move |b| {
        let want = !crate::install::choice().update_check;
        match crate::install::set_update_check(want) {
            Ok(()) => b.set_label(&toggle_label(want)),
            Err(e) => {
                eprintln!("settings: {e}");
                w.text.set_text(&format!("settings: {e}"));
            }
        }
    });
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(header_label(None), "UPDATE");
        assert_eq!(header_label(Some(&Err("x".into()))), "UPDATE");
        assert_eq!(header_label(Some(&Ok(Found::UpToDate { latest: "0.1.0".into() }))), "UPDATE");
        let f = Feed { format: 1, version: "0.2.0".into(), changelog: String::new(), appimage: String::new(), signature: String::new() };
        assert_eq!(header_label(Some(&Ok(Found::Newer(f)))), "UPDATE 0.2.0");
        assert_eq!(toggle_label(true), "■ CHECK ON START");
        assert_eq!(toggle_label(false), "□ CHECK ON START");
    }
}
