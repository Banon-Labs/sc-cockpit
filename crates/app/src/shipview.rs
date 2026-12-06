//! The ship view widget: the core's generic shape drawn with cairo, posed by
//! the attitude estimate, with nav lights and a shield ring from telemetry.
//! In demo mode the pose follows a made-up gentle turn so the view can be seen
//! moving; the note under it says which.

use std::cell::{Cell, RefCell};
use std::f32::consts::PI;
use std::rc::Rc;
use std::time::Instant;

use gtk::glib;
use gtk::prelude::*;
use sc_cockpit_core::fields::{FieldMap, Value};
use sc_cockpit_core::shipview::{self, Attitude, Camera, Estimator, Marker, Mesh, Part, Sample};
use sc_cockpit_core::source::{Mode, Update};

/// Field-map names the estimate reads. None is mapped yet (SPEC §2): a later
/// flight capture adds them to `fields.toml` or a `--fields` overlay.
pub const HEADING: &str = "heading_deg";
pub const SPEED: &str = "speed_mps";
pub const VERTICAL_SPEED: &str = "vertical_speed_mps";

#[derive(Default)]
struct State {
    est: Estimator,
    attitude: Attitude,
    demo: bool,
    vehicle: bool,
    lights: bool,
    shields: bool,
}

pub struct ShipView {
    pub root: gtk::Box,
    area: gtk::DrawingArea,
    note: gtk::Label,
    state: Rc<RefCell<State>>,
    started: Instant,
    ticking: Cell<bool>,
}

fn base(part: Part) -> (f64, f64, f64) {
    match part {
        Part::Hull => (0.42, 0.50, 0.60),
        Part::Wing => (0.34, 0.41, 0.50),
        Part::Fin => (0.38, 0.46, 0.56),
        Part::Canopy => (0.20, 0.52, 0.66),
        Part::Engine => (0.26, 0.30, 0.36),
    }
}

fn draw(cr: &gtk::cairo::Context, w: f64, h: f64, mesh: &Mesh, s: &State) {
    cr.set_source_rgb(0.071, 0.098, 0.133);
    cr.paint().ok();
    let p = shipview::project(mesh, s.attitude, Camera::default(), w as f32, h as f32);
    let alpha = if s.vehicle { 1.0 } else { 0.35 };
    if s.shields && s.vehicle {
        cr.save().ok();
        cr.translate(w / 2.0, h / 2.0);
        cr.scale(w.min(h) * 0.47, w.min(h) * 0.30);
        cr.arc(0.0, 0.0, 1.0, 0.0, 2.0 * std::f64::consts::PI);
        cr.restore().ok();
        cr.set_source_rgba(0.37, 0.70, 0.94, 0.18);
        cr.fill_preserve().ok();
        cr.set_source_rgba(0.37, 0.70, 0.94, 0.55);
        cr.set_line_width(1.5);
        cr.stroke().ok();
    }
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    for poly in &p.polys {
        let (r, g, b) = base(poly.part);
        let k = poly.light as f64;
        for (i, &(x, y)) in poly.points.iter().enumerate() {
            if i == 0 { cr.move_to(x as f64, y as f64) } else { cr.line_to(x as f64, y as f64) }
        }
        cr.close_path();
        cr.set_source_rgba(r * k, g * k, b * k, alpha);
        cr.fill_preserve().ok();
        cr.set_source_rgba(0.04, 0.06, 0.08, 0.6 * alpha);
        cr.set_line_width(0.8);
        cr.stroke().ok();
    }
    if s.vehicle {
        for &((x, y), m, visible) in &p.markers {
            let colour = match m {
                Marker::NavLeft if s.lights => (0.95, 0.25, 0.25),
                Marker::NavRight if s.lights => (0.30, 0.95, 0.45),
                Marker::Engine => (0.40, 0.80, 1.0),
                _ => continue,
            };
            if !visible {
                continue;
            }
            let (x, y) = (x as f64, y as f64);
            let glow = gtk::cairo::RadialGradient::new(x, y, 0.0, x, y, 9.0);
            glow.add_color_stop_rgba(0.0, colour.0, colour.1, colour.2, 0.9);
            glow.add_color_stop_rgba(1.0, colour.0, colour.1, colour.2, 0.0);
            cr.set_source(&glow).ok();
            cr.arc(x, y, 9.0, 0.0, 2.0 * std::f64::consts::PI);
            cr.fill().ok();
        }
    }
}

fn float(map: &FieldMap, u: &Update, name: &str) -> Option<f32> {
    match map.get(&u.frame.leaves, name) {
        Some(Value::Float(v)) => Some(v),
        Some(Value::Count(c)) => Some(c as f32),
        _ => None,
    }
}

impl ShipView {
    pub fn new() -> Rc<ShipView> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let area = gtk::DrawingArea::new();
        area.set_content_width(420);
        area.set_content_height(230);
        area.set_hexpand(true);
        area.add_css_class("tile");
        root.append(&area);
        let note = gtk::Label::new(None);
        note.add_css_class("tile-note");
        note.set_xalign(0.0);
        note.set_wrap(true);
        root.append(&note);
        let state = Rc::new(RefCell::new(State { demo: true, ..State::default() }));
        let mesh = shipview::generic_ship();
        let st = state.clone();
        area.set_draw_func(move |_, cr, w, h| draw(cr, w as f64, h as f64, &mesh, &st.borrow()));
        Rc::new(ShipView { root, area, note, state, started: Instant::now(), ticking: Cell::new(false) })
    }

    /// Demo pose: a slow S-turn with a gentle climb and descent.
    fn demo_sample(&self) -> Sample {
        let t = self.started.elapsed().as_secs_f64();
        let heading = 200.0 + 70.0 * (t / 7.0).sin() as f32;
        Sample { t, heading_deg: Some(heading.rem_euclid(360.0)), speed: Some(140.0), vertical_speed: Some(25.0 * (t / 5.0).sin() as f32) }
    }

    fn start_demo_tick(self: &Rc<Self>) {
        if self.ticking.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            let Some(v) = w.upgrade() else { return glib::ControlFlow::Break };
            if !v.state.borrow().demo {
                v.ticking.set(false);
                return glib::ControlFlow::Break;
            }
            let s = v.demo_sample();
            {
                let mut st = v.state.borrow_mut();
                st.attitude = st.est.update(s);
            }
            v.area.queue_draw();
            glib::ControlFlow::Continue
        });
    }

    /// No data to show (the game runs without telemetry): stop any demo motion.
    pub fn no_data(&self, note: &str) {
        {
            let mut st = self.state.borrow_mut();
            st.demo = false;
            st.vehicle = false;
            st.attitude = Attitude { yaw: 0.0, pitch: 0.05, roll: -0.12 };
        }
        self.note.set_text(note);
        self.area.queue_draw();
    }

    pub fn show(self: &Rc<Self>, map: &FieldMap, u: &Update, vehicle: bool) {
        let flag = |n: &str| matches!(map.get(&u.frame.leaves, n), Some(Value::Bool(true)));
        let demo = matches!(u.mode, Mode::Demo { .. });
        {
            let mut st = self.state.borrow_mut();
            if st.demo != demo {
                st.est = Estimator::default();
                st.attitude = Attitude::default();
            }
            st.demo = demo;
            st.vehicle = vehicle;
            st.lights = flag("lights_on");
            st.shields = flag("shield_power_a") && flag("shield_power_b");
            if !demo {
                let s = Sample {
                    t: self.started.elapsed().as_secs_f64(),
                    heading_deg: float(map, u, HEADING),
                    speed: float(map, u, SPEED),
                    vertical_speed: float(map, u, VERTICAL_SPEED),
                };
                st.attitude = st.est.update(s);
                if !st.est.has_heading {
                    // Fixed three-quarter pose until heading is mapped.
                    st.attitude = Attitude { yaw: 0.0, pitch: 0.05, roll: -0.12 };
                }
            }
        }
        let st = self.state.borrow();
        let note = if !vehicle {
            "no vehicle".to_owned()
        } else if demo {
            "demo motion, not the game's".to_owned()
        } else if !st.est.has_heading {
            "fixed pose: no heading field mapped in telemetry yet".to_owned()
        } else {
            format!("pitch and bank estimated from heading and speed, not read from the game (bank {:.0}°)", st.attitude.roll * 180.0 / PI)
        };
        self.note.set_text(&note);
        drop(st);
        if demo {
            self.start_demo_tick();
        } else {
            self.area.queue_draw();
        }
    }
}
