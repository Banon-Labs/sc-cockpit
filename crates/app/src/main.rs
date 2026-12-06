//! Cockpit dashboard: a no-focus layer-shell surface showing live telemetry,
//! or demo data until telemetry arrives (SPEC §5, §6, §10).
//!
//! The dashboard never takes keyboard focus: it is a layer-shell surface with
//! keyboard interactivity "none", which receives clicks but not focus
//! (SOURCES.md, "Linux input and windows"). Where layer-shell is unavailable
//! it falls back to an ordinary window and says so.

mod args;
mod binds;
mod controls;
mod fill_cmd;
mod focus;
mod lock;
mod overlay;
mod panel;
mod report_cmd;
mod sender;
mod shipview;
mod social;
mod social_cfg;
mod social_net;
mod status;
mod telemetry_cmd;
mod textfield;
mod transfer_cmd;
mod ui;

use std::path::PathBuf;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use sc_cockpit_core::discovery;
use sc_cockpit_core::fields::FieldMap;
use sc_cockpit_core::layout::Layout;
use sc_cockpit_core::source::{self, Options, Update};

use args::{Args, Placement};

const APP_ID: &str = "local.sccockpit.dashboard";

fn monitors() -> Vec<gdk::Monitor> {
    let Some(display) = gdk::Display::default() else { return Vec::new() };
    let list = display.monitors();
    (0..list.n_items()).filter_map(|i| list.item(i).and_then(|o| o.downcast::<gdk::Monitor>().ok())).collect()
}

fn named_monitor(name: &str) -> Option<gdk::Monitor> {
    monitors().into_iter().find(|m| m.connector().is_some_and(|c| c.as_str() == name))
}

fn load_layout() -> (Layout, Option<PathBuf>) {
    let Some(path) = discovery::config_home().map(|c| Layout::path(&c)) else { return (Layout::default(), None) };
    match Layout::load(&path) {
        Ok(l) => (l, Some(path)),
        Err(e) => {
            // Keep the broken file for the user to look at; do not overwrite it.
            eprintln!("layout: {e}; using the defaults and not saving changes");
            (Layout::default(), None)
        }
    }
}

fn place(window: &gtk::Window, args: &Args) -> Result<(), String> {
    if !gtk4_layer_shell::is_supported() {
        return Err("this desktop has no layer-shell support: running as an ordinary window, which takes focus when clicked".into());
    }
    window.init_layer_shell();
    window.set_namespace(Some("sc-cockpit"));
    window.set_layer(Layer::Top);
    window.set_keyboard_mode(KeyboardMode::None);
    if let Some(name) = &args.monitor {
        match named_monitor(name) {
            Some(m) => window.set_monitor(Some(&m)),
            None => return Err(format!("no monitor named {name}; use --list-monitors")),
        }
    }
    match args.placement {
        Placement::Fill => {
            for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_anchor(e, true);
            }
        }
        Placement::Corner { top, left, margin } => {
            window.set_anchor(if top { Edge::Top } else { Edge::Bottom }, true);
            window.set_anchor(if left { Edge::Left } else { Edge::Right }, true);
            for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                window.set_margin(e, margin);
            }
        }
    }
    Ok(())
}

fn field_map(extra: Option<&PathBuf>) -> Result<FieldMap, String> {
    let base = FieldMap::builtin();
    let Some(p) = extra else { return Ok(base) };
    let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(base.with_overlay(FieldMap::parse(&text).map_err(|e| format!("{}: {e}", p.display()))?))
}

fn start_feed(opts: Options) -> async_channel::Receiver<Update> {
    let (ui_tx, ui_rx) = async_channel::bounded::<Update>(8);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("tokio runtime");
        rt.block_on(async move {
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            tokio::spawn(source::run(opts, tx));
            while let Some(u) = rx.recv().await {
                // Drop frames the UI has not caught up with rather than queue them.
                if let Err(async_channel::TrySendError::Closed(_)) = ui_tx.try_send(u) {
                    return;
                }
            }
        });
    });
    ui_rx
}

fn main() -> glib::ExitCode {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n\n{}", args::USAGE);
            return glib::ExitCode::FAILURE;
        }
    };
    if args.help {
        println!("{}", args::USAGE);
        return glib::ExitCode::SUCCESS;
    }
    if args.list_buttons {
        return binds::list();
    }
    if let Some(url) = &args.relay_check {
        return match social_net::check(url) {
            Ok(()) => {
                println!("{url}: relay answered");
                glib::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{url}: {e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    if let Some(cmd) = args.fill {
        return fill_cmd::run(cmd);
    }
    if let Some(cmd) = args.telemetry {
        return telemetry_cmd::run(cmd);
    }
    if args.report {
        return report_cmd::run();
    }
    match &args.transfer {
        Some(args::TransferCmd::Export(f)) => return transfer_cmd::run_export(f),
        Some(args::TransferCmd::Import { file, code, force }) => return transfer_cmd::run_import(file, code, *force),
        None => {}
    }
    // The dashboard run keeps a log and leaves a local report on a panic (SPEC §9).
    if let Some(dir) = report_cmd::data_dir() {
        if let Err(e) = report_cmd::start_log(&dir) {
            eprintln!("app log: {e}; continuing without one");
        }
        report_cmd::install_panic_hook(dir);
    }
    // The AppImage uses the system's GTK; older than 4.12 lacks calls we use.
    if (gtk::major_version(), gtk::minor_version()) < (4, 12) {
        eprintln!("sc-cockpit needs GTK 4.12 or newer; this system has {}.{}", gtk::major_version(), gtk::minor_version());
        return glib::ExitCode::FAILURE;
    }
    let map = match field_map(args.fields.as_ref()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("field map: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = gtk::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(move |app| {
        if args.list_monitors {
            for m in monitors() {
                let g = m.geometry();
                println!("{}  {}x{}+{}+{}", m.connector().map(|c| c.to_string()).unwrap_or_default(), g.width(), g.height(), g.x(), g.y());
            }
            app.quit();
            return;
        }
        ui::load_css();
        let window = gtk::ApplicationWindow::builder().application(app).title("Cockpit").build();
        let mut placement_note = place(window.upcast_ref(), &args).err();
        if placement_note.is_none() && matches!(args.placement, Placement::Corner { .. }) && focus::follow_mouse_on() {
            placement_note = Some(
                "focus follows the mouse here (Hyprland follow_mouse = 1): move the pointer straight from the game onto this panel; crossing another window gives it focus and the buttons will refuse to send. Filling a monitor, or follow_mouse = 2, avoids this".into(),
            );
        }
        if let Some(n) = &placement_note {
            eprintln!("placement: {n}");
        }
        let buttons = binds::channel().and_then(|c| binds::load(&c));
        if let Err(e) = &buttons {
            eprintln!("buttons: {e}");
        }
        let (layout, layout_path) = load_layout();
        let shell = Rc::new(panel::Shell {
            app: app.clone(),
            main: window.upcast_ref::<gtk::Window>().downgrade(),
            monitor: args.monitor.as_deref().and_then(named_monitor),
            layer_ok: gtk4_layer_shell::is_supported(),
            layout: RefCell::new(layout),
            layout_path,
        });
        let social = social::Social::new(args.relay.clone());
        let dash = ui::Dashboard::new(shell, map.clone(), placement_note, buttons, social.clone());
        // Input on the dashboard keeps the player from counting as away (SPEC §8).
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let s = social.clone();
        click.connect_pressed(move |_, _, _, _| s.activity());
        window.add_controller(click);
        let motion = gtk::EventControllerMotion::new();
        let s = social.clone();
        motion.connect_motion(move |_, _, _| s.activity());
        window.add_controller(motion);
        window.set_child(Some(dash.root()));
        // Popped-out panels are windows of the app too; closing the dashboard ends it.
        let a = app.clone();
        window.connect_close_request(move |_| {
            a.quit();
            glib::Propagation::Proceed
        });
        window.present();
        dash.restore_layout();

        let opts = Options { endpoint: args.endpoint.clone(), retry_every: Duration::from_secs(3), ..Options::default() };
        let rx = start_feed(opts);
        let d = dash.clone();
        glib::spawn_future_local(async move {
            while let Ok(u) = rx.recv().await {
                d.show(&u);
            }
        });
        let srx = status::start();
        glib::spawn_future_local(async move {
            while let Ok(s) = srx.recv().await {
                // The game server (shard) from Game.log, for the party (hide-server applies).
                social.game(s.running, s.session.shard.clone());
                dash.show_status(&status::describe(&s), s.running);
            }
        });
    });
    app.run_with_args::<&str>(&[])
}
