//! The dashboard's buttons for the two game-file writes (SPEC §4): telemetry
//! on/off in the launch script, and fill/undo missing keybinds. Nothing is
//! written until the user clicks the write button in the view a first click
//! opened (TELEMETRY shows the current state, KEYBINDS shows the plan). The
//! work is the same code the command line runs (`telemetry_cmd::act`,
//! `fill_cmd::act`), with the same rules: keybinds only while the game is
//! closed, backups before the first change, a restart notice. Nothing here is
//! focusable, so the views never take keyboard focus from the game.

use std::rc::Rc;

use gtk::prelude::*;

use crate::args::{FillCmd, TelemetryCmd};
use crate::said::Said;

#[derive(Clone, Copy)]
enum Job {
    Telemetry(TelemetryCmd),
    Fill(FillCmd),
}

fn button(text: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::with_label(text);
    b.add_css_class("hdr-btn");
    b.set_focus_on_click(false);
    b.set_tooltip_text(Some(tip));
    b
}

struct View {
    root: gtk::Box,
    text: gtk::Label,
    telemetry_row: gtk::Box,
    fill_row: gtk::Box,
}

impl View {
    fn run(self: &Rc<Self>, job: Job) {
        self.root.set_visible(true);
        self.telemetry_row.set_visible(matches!(job, Job::Telemetry(_)));
        self.fill_row.set_visible(matches!(job, Job::Fill(_)));
        self.text.set_text(match job {
            Job::Fill(FillCmd::Plan) => "reading the keybinds…",
            _ => "working…",
        });
        let v = self.clone();
        gtk::glib::spawn_future_local(async move {
            let said = gtk::gio::spawn_blocking(move || match job {
                Job::Telemetry(c) => crate::telemetry_cmd::act(c),
                Job::Fill(c) => crate::fill_cmd::act(c),
            })
            .await
            .unwrap_or_else(|_| Said::failed("the job stopped unexpectedly"));
            for l in &said.lines {
                eprintln!("game files: {l}");
            }
            if let Some(e) = &said.error {
                eprintln!("game files: {e}");
            }
            v.text.set_text(&said.text());
        });
    }
}

/// The view (hidden until used); `telemetry` and `keybinds` are the header
/// buttons that open it.
pub fn view(telemetry: &gtk::Button, keybinds: &gtk::Button) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
    root.set_visible(false);
    let text = gtk::Label::new(None);
    text.add_css_class("status");
    text.set_xalign(0.0);
    text.set_wrap(true);
    root.append(&text);

    let telemetry_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let on = button("TURN ON", "add GRPC_CLIENT_SERVER_ENABLED=true to the launch script (original backed up first); restart the game after");
    let off = button("TURN OFF", "remove the dashboard's block from the launch script");
    telemetry_row.append(&on);
    telemetry_row.append(&off);
    root.append(&telemetry_row);

    let fill_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let apply = button("APPLY", "write the keys above into actionmaps.xml (only with the game closed; original backed up first)");
    let undo = button("UNDO", "take out the keys the dashboard added (only with the game closed)");
    fill_row.append(&apply);
    fill_row.append(&undo);
    root.append(&fill_row);

    let close = button("CLOSE", "close this view");
    close.set_halign(gtk::Align::Start);
    root.append(&close);

    let v = Rc::new(View { root: root.clone(), text, telemetry_row, fill_row });
    let jobs: [(&gtk::Button, Job); 6] = [
        (telemetry, Job::Telemetry(TelemetryCmd::Status)),
        (&on, Job::Telemetry(TelemetryCmd::On)),
        (&off, Job::Telemetry(TelemetryCmd::Off)),
        (keybinds, Job::Fill(FillCmd::Plan)),
        (&apply, Job::Fill(FillCmd::Apply)),
        (&undo, Job::Fill(FillCmd::Undo)),
    ];
    for (b, job) in jobs {
        let v = v.clone();
        b.connect_clicked(move |_| v.run(job));
    }
    let r = root.clone();
    close.connect_clicked(move |_| r.set_visible(false));
    root
}
