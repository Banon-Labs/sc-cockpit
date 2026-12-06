//! The ship view (SPEC §6): one generic, self-made ship shape (no CIG models),
//! posed by an attitude estimated from heading and speed, and projected to 2D
//! polygons for a plain 2D renderer.
//!
//! Telemetry has no pitch or roll. The estimate is:
//! - yaw: the heading;
//! - roll: the bank of a coordinated turn, `atan(v * turn_rate / g)`, clamped;
//! - pitch: `asin(vertical_speed / speed)` when a vertical speed is known.
//!
//! These are flight-model guesses for a picture, not readings. Axes: x right,
//! y up, z forward (the nose points to +z).

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    fn scale(self, k: f32) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn norm(self) -> V3 {
        let l = self.dot(self).sqrt();
        if l > 0.0 { self.scale(1.0 / l) } else { self }
    }
}

/// Which part a face belongs to, for colouring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Hull,
    Wing,
    Fin,
    Canopy,
    Engine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    NavLeft,
    NavRight,
    Engine,
}

#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub verts: Vec<V3>,
    /// Vertex indices, counter-clockwise seen from outside.
    pub faces: Vec<(Vec<usize>, Part)>,
    pub markers: Vec<(V3, Marker)>,
}

impl Mesh {
    fn push(&mut self, v: V3) -> usize {
        self.verts.push(v);
        self.verts.len() - 1
    }

    /// A closed loft: rings of `sides` points at each station `(z, half_width,
    /// half_height, y_offset)`, a point at the front (`nose`) and a flat cap at the back.
    fn loft(&mut self, stations: &[(f32, f32, f32, f32)], nose: V3, sides: usize, part: Part) {
        let tip = self.push(nose);
        let mut rings = Vec::new();
        for &(z, w, h, y) in stations {
            let ring: Vec<usize> = (0..sides)
                .map(|i| {
                    let a = 2.0 * PI * i as f32 / sides as f32;
                    self.push(v3(w * a.cos(), y + h * a.sin(), z))
                })
                .collect();
            rings.push(ring);
        }
        let n = sides;
        // Ring points run counter-clockwise seen from +z (from the nose).
        for i in 0..n {
            let j = (i + 1) % n;
            self.faces.push((vec![tip, rings[0][i], rings[0][j]], part));
        }
        for r in rings.windows(2) {
            let (f, b) = (&r[0], &r[1]);
            for i in 0..n {
                let j = (i + 1) % n;
                self.faces.push((vec![f[i], b[i], b[j], f[j]], part));
            }
        }
        let back = rings.last().expect("at least one station");
        self.faces.push((back.iter().rev().copied().collect(), part));
    }

    /// A closed slab: a convex outline in the x/z plane, `thick` tall, centred on `y`.
    fn slab_xz(&mut self, outline: &[(f32, f32)], y: f32, thick: f32, part: Part) {
        self.slab(outline, |a, b, up| v3(a, y + if up { thick / 2.0 } else { -thick / 2.0 }, b), part);
    }

    /// A closed slab: a convex outline in the y/z plane, `thick` wide, centred on `x`.
    fn slab_yz(&mut self, outline: &[(f32, f32)], x: f32, thick: f32, part: Part) {
        self.slab(outline, |a, b, up| v3(x + if up { thick / 2.0 } else { -thick / 2.0 }, a, b), part);
    }

    fn slab(&mut self, outline: &[(f32, f32)], at: impl Fn(f32, f32, bool) -> V3, part: Part) {
        let top: Vec<usize> = outline.iter().map(|&(a, b)| self.push(at(a, b, true))).collect();
        let bot: Vec<usize> = outline.iter().map(|&(a, b)| self.push(at(a, b, false))).collect();
        let n = outline.len();
        // Orientation fixed afterwards by `orient`, so the outline winding does not matter.
        self.faces.push((top.clone(), part));
        self.faces.push((bot.iter().rev().copied().collect(), part));
        for i in 0..n {
            let j = (i + 1) % n;
            self.faces.push((vec![top[i], bot[i], bot[j], top[j]], part));
        }
    }

    pub fn normal(&self, face: &[usize]) -> V3 {
        // Newell's method: robust for any planar polygon.
        let mut n = V3::default();
        for i in 0..face.len() {
            let (a, b) = (self.verts[face[i]], self.verts[face[(i + 1) % face.len()]]);
            n = n.add(v3((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y)));
        }
        n.norm()
    }

    fn center(&self, face: &[usize]) -> V3 {
        face.iter().fold(V3::default(), |s, &i| s.add(self.verts[i])).scale(1.0 / face.len() as f32)
    }

    /// Flip faces of the parts added since `from` so each points away from that
    /// part's centre. Every part is convex, so this gives outward normals.
    fn orient(&mut self, from_face: usize, from_vert: usize) {
        let vs = &self.verts[from_vert..];
        let c = vs.iter().fold(V3::default(), |s, v| s.add(*v)).scale(1.0 / vs.len() as f32);
        for k in from_face..self.faces.len() {
            let f = self.faces[k].0.clone();
            if self.normal(&f).dot(self.center(&f).sub(c)) < 0.0 {
                self.faces[k].0.reverse();
            }
        }
    }

    fn part(&mut self, build: impl FnOnce(&mut Mesh)) {
        let (f, v) = (self.faces.len(), self.verts.len());
        build(self);
        self.orient(f, v);
    }
}

/// The dashboard's own generic ship: a pointed hull, a canopy, swept wings,
/// twin fins and an engine block. About 6 units long, nose at +z.
pub fn generic_ship() -> Mesh {
    let mut m = Mesh::default();
    m.part(|m| m.loft(&[(2.2, 0.35, 0.28, 0.0), (0.8, 0.62, 0.42, 0.0), (-1.4, 0.7, 0.45, 0.0), (-2.6, 0.55, 0.38, 0.0)], v3(0.0, -0.05, 3.4), 8, Part::Hull));
    m.part(|m| m.loft(&[(1.3, 0.24, 0.16, 0.36), (0.3, 0.3, 0.22, 0.38)], v3(0.0, 0.3, 2.0), 6, Part::Canopy));
    m.part(|m| m.slab_xz(&[(0.0, 1.2), (2.9, -1.3), (2.9, -1.9), (0.0, -1.8)], -0.08, 0.12, Part::Wing));
    m.part(|m| m.slab_xz(&[(0.0, 1.2), (0.0, -1.8), (-2.9, -1.9), (-2.9, -1.3)], -0.08, 0.12, Part::Wing));
    for x in [-0.55f32, 0.55] {
        m.part(|m| m.slab_yz(&[(0.25, -1.2), (1.35, -2.25), (1.35, -2.65), (0.25, -2.55)], x, 0.08, Part::Fin));
    }
    m.part(|m| m.loft(&[(-2.5, 0.42, 0.3, 0.0), (-3.0, 0.38, 0.27, 0.0)], v3(0.0, 0.0, -2.2), 8, Part::Engine));
    m.markers = vec![(v3(-2.95, -0.08, -1.6), Marker::NavLeft), (v3(2.95, -0.08, -1.6), Marker::NavRight), (v3(0.0, 0.0, -3.05), Marker::Engine)];
    m
}

/// Radians. Yaw turns the nose right (clockwise seen from above), pitch raises
/// the nose, roll lowers the right wing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Attitude {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

impl Attitude {
    fn apply(&self, p: V3) -> V3 {
        // Roll about z: positive lowers the right wing (+x goes down).
        let (s, c) = self.roll.sin_cos();
        let p = v3(p.x * c + p.y * s, -p.x * s + p.y * c, p.z);
        // Pitch about x: positive raises the nose (+z goes up).
        let (s, c) = self.pitch.sin_cos();
        let p = v3(p.x, p.y * c + p.z * s, -p.y * s + p.z * c);
        // Yaw about y: positive turns the nose to +x.
        let (s, c) = self.yaw.sin_cos();
        v3(p.x * c + p.z * s, p.y, -p.x * s + p.z * c)
    }
}

/// One telemetry reading for the estimate. Heading in degrees clockwise from
/// north, speeds in m/s; any of them may be missing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    pub t: f64,
    pub heading_deg: Option<f32>,
    pub speed: Option<f32>,
    pub vertical_speed: Option<f32>,
}

pub const MAX_BANK: f32 = 70.0 * PI / 180.0;
const G: f32 = 9.81;

/// Attitude from heading and speed, smoothed over time.
#[derive(Debug, Clone, Default)]
pub struct Estimator {
    last: Option<Sample>,
    pub attitude: Attitude,
    /// False until a heading has been seen.
    pub has_heading: bool,
}

fn wrap(a: f32) -> f32 {
    let mut a = a % (2.0 * PI);
    if a > PI {
        a -= 2.0 * PI;
    } else if a < -PI {
        a += 2.0 * PI;
    }
    a
}

impl Estimator {
    pub fn update(&mut self, s: Sample) -> Attitude {
        let Some(h) = s.heading_deg else {
            self.last = None;
            return self.attitude;
        };
        let yaw = h.to_radians();
        let mut roll = 0.0;
        if let (Some(prev), Some(v)) = (self.last, s.speed) {
            let dt = (s.t - prev.t) as f32;
            if dt > 1e-3
                && let Some(ph) = prev.heading_deg
            {
                let rate = wrap(yaw - ph.to_radians()) / dt;
                roll = (v * rate / G).atan().clamp(-MAX_BANK, MAX_BANK);
            }
        }
        let pitch = match (s.vertical_speed, s.speed) {
            (Some(vs), Some(v)) if v > 1.0 => (vs / v).clamp(-1.0, 1.0).asin(),
            _ => 0.0,
        };
        // Smooth roll and pitch (noisy differences); take yaw as given.
        let k = if self.has_heading { 0.25 } else { 1.0 };
        self.attitude = Attitude { yaw, pitch: self.attitude.pitch + k * (pitch - self.attitude.pitch), roll: self.attitude.roll + k * (roll - self.attitude.roll) };
        self.has_heading = true;
        self.last = Some(s);
        self.attitude
    }
}

/// A face projected to the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Poly {
    pub points: Vec<(f32, f32)>,
    pub part: Part,
    /// 0..1, from the fixed light.
    pub light: f32,
    depth: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Turn of the view around the ship, radians (0 = from behind).
    pub azimuth: f32,
    /// Height of the view, radians (positive = from above).
    pub elevation: f32,
    pub distance: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { azimuth: 0.75 * PI, elevation: 0.42, distance: 16.0 }
    }
}

pub struct Projected {
    /// Back to front.
    pub polys: Vec<Poly>,
    pub markers: Vec<((f32, f32), Marker, bool)>,
}

/// Project the mesh into a `w` x `h` box (y down). Back faces are dropped and
/// the rest sorted back to front. Heading-only yaw is not applied to the view
/// (the ship turns, the camera stays), so the turn is visible.
pub fn project(mesh: &Mesh, att: Attitude, cam: Camera, w: f32, h: f32) -> Projected {
    let (sa, ca) = cam.azimuth.sin_cos();
    let (se, ce) = cam.elevation.sin_cos();
    // Camera space: x right, y up, z towards the viewer.
    let view = |p: V3| {
        let p = v3(p.x * ca - p.z * sa, p.y, p.x * sa + p.z * ca);
        v3(p.x, p.y * ce - p.z * se, p.y * se + p.z * ce)
    };
    let world: Vec<V3> = mesh.verts.iter().map(|v| view(att.apply(*v))).collect();
    let scale = 0.62 * w.min(h) / 4.0;
    let screen = |p: V3| {
        let k = cam.distance / (cam.distance - p.z).max(0.1);
        (w / 2.0 + p.x * k * scale, h / 2.0 - p.y * k * scale)
    };
    let light = v3(-0.4, 0.8, 0.45).norm();
    let mut polys: Vec<Poly> = mesh
        .faces
        .iter()
        .filter_map(|(f, part)| {
            let a = world[f[0]];
            let mut n = V3::default();
            for i in 0..f.len() {
                let (p, q) = (world[f[i]], world[f[(i + 1) % f.len()]]);
                n = n.add(v3((p.y - q.y) * (p.z + q.z), (p.z - q.z) * (p.x + q.x), (p.x - q.x) * (p.y + q.y)));
            }
            let n = n.norm();
            // The eye is at +z, distance away: face visible if it points towards it.
            let eye = v3(0.0, 0.0, cam.distance);
            if n.dot(eye.sub(a)) <= 0.0 {
                return None;
            }
            let depth = f.iter().map(|&i| world[i].z).sum::<f32>() / f.len() as f32;
            Some(Poly { points: f.iter().map(|&i| screen(world[i])).collect(), part: *part, light: 0.3 + 0.7 * n.dot(light).max(0.0), depth })
        })
        .collect();
    polys.sort_by(|a, b| a.depth.total_cmp(&b.depth));
    let markers = mesh
        .markers
        .iter()
        .map(|(p, m)| {
            let q = view(att.apply(*p));
            // Hidden behind the hull when its centre is nearer the camera.
            (screen(q), *m, q.z > -0.4)
        })
        .collect();
    Projected { polys, markers }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn mesh_is_closed_and_outward() {
        let m = generic_ship();
        assert!(m.faces.len() > 40);
        // Every edge is used once in each direction: each part is closed and
        // consistently wound.
        let mut edges: BTreeMap<(usize, usize), i32> = BTreeMap::new();
        for (f, _) in &m.faces {
            for i in 0..f.len() {
                let (a, b) = (f[i], f[(i + 1) % f.len()]);
                *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        assert!(edges.values().all(|v| *v == 0), "open or inconsistently wound edges");
        // Outward: every face's signed volume against the origin adds up
        // positive per part, so no part is inside out.
        let mut vol: BTreeMap<String, f32> = BTreeMap::new();
        for (f, part) in &m.faces {
            let a = m.verts[f[0]];
            for i in 1..f.len() - 1 {
                let (b, c) = (m.verts[f[i]], m.verts[f[i + 1]]);
                let det = a.x * (b.y * c.z - b.z * c.y) - a.y * (b.x * c.z - b.z * c.x) + a.z * (b.x * c.y - b.y * c.x);
                *vol.entry(format!("{part:?}")).or_default() += det / 6.0;
            }
        }
        assert!(vol.values().all(|v| *v > 0.0), "{vol:?}");
        // Symmetric left/right.
        let xs: Vec<f32> = m.verts.iter().map(|v| v.x).collect();
        let (lo, hi) = xs.iter().fold((0f32, 0f32), |(a, b), x| (a.min(*x), b.max(*x)));
        assert!((lo + hi).abs() < 1e-4);
        // The nose is the frontmost point.
        let front = m.verts.iter().map(|v| v.z).fold(f32::MIN, f32::max);
        assert!((front - 3.4).abs() < 1e-4);
    }

    #[test]
    fn attitude_axes() {
        let a = Attitude { yaw: PI / 2.0, ..Default::default() };
        let p = a.apply(v3(0.0, 0.0, 1.0));
        assert!((p.x - 1.0).abs() < 1e-5, "yaw right moves the nose to +x: {p:?}");
        let a = Attitude { pitch: 0.3, ..Default::default() };
        assert!(a.apply(v3(0.0, 0.0, 1.0)).y > 0.0);
        let a = Attitude { roll: 0.3, ..Default::default() };
        assert!(a.apply(v3(1.0, 0.0, 0.0)).y < 0.0);
    }

    #[test]
    fn estimate_banks_into_turns() {
        let mut e = Estimator::default();
        assert_eq!(e.update(Sample { t: 0.0, ..Default::default() }), Attitude::default());
        assert!(!e.has_heading);
        e.update(Sample { t: 0.0, heading_deg: Some(350.0), speed: Some(200.0), vertical_speed: None });
        // A right turn through north at 10°/s and 200 m/s: bank ~ atan(200*0.1745/9.81), clamped to 70°.
        let mut a = Attitude::default();
        for i in 1..30 {
            a = e.update(Sample { t: i as f64, heading_deg: Some((350.0 + 10.0 * i as f32) % 360.0), speed: Some(200.0), vertical_speed: Some(0.0) });
        }
        assert!(a.roll > 1.1 && a.roll <= MAX_BANK + 1e-6, "{a:?}");
        // Left turn, slow: small negative bank. Climbing: positive pitch.
        let mut e = Estimator::default();
        for i in 0..30 {
            a = e.update(Sample { t: i as f64, heading_deg: Some(90.0 - i as f32), speed: Some(20.0), vertical_speed: Some(10.0) });
        }
        assert!(a.roll < 0.0 && a.roll > -0.2, "{a:?}");
        assert!((a.pitch - std::f32::consts::FRAC_PI_6).abs() < 0.01, "{a:?}");
    }

    #[test]
    fn projection_fits_and_culls() {
        let m = generic_ship();
        let (w, h) = (400.0, 300.0);
        for yaw in [0.0, 1.0, 2.5, -2.0] {
            let p = project(&m, Attitude { yaw, pitch: 0.2, roll: -0.4 }, Camera::default(), w, h);
            assert!(!p.polys.is_empty() && p.polys.len() < m.faces.len());
            for poly in &p.polys {
                for &(x, y) in &poly.points {
                    assert!((0.0..=w).contains(&x) && (0.0..=h).contains(&y), "({x},{y}) outside at yaw {yaw}");
                }
                assert!((0.0..=1.0).contains(&poly.light));
            }
            assert!(p.polys.windows(2).all(|w| w[0].depth <= w[1].depth));
            assert_eq!(p.markers.len(), 3);
        }
    }
}
