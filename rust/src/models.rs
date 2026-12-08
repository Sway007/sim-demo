//! Procedural low-poly 3D models for 怒海长空 Ocean Aces (docs/GAME_DESIGN.md §2, §9).
//!
//! Pure data: no rendering dependency. Every model is a list of [`Part`]s (a small
//! hierarchy: parent index, pivot in parent space, optional hinge axis) carrying
//! flat-shaded triangles with per-vertex colours, plus named attachment points.
//!
//! Axes: X forward (nose / bow), Y left (port), Z up, metres; aircraft origin at
//! the centre of gravity, ships at the waterline (z = 0) amidships.
//!
//! Hinge convention: rotating a part by a **positive** angle about its `hinge`
//! (right-hand rule, through its pivot) gives
//! - ailerons / elevator: trailing edge **down** (both ailerons use the same sense:
//!   to roll right deflect `aileron_l` by +δ and `aileron_r` by −δ),
//! - rudder: trailing edge to the **left** (+Y, i.e. yaw left),
//! - propellers / spinners (hinge +X): clockwise seen from the cockpit (spin with +ω),
//! - turrets / radar (hinge +Z): counter-clockwise seen from above.
//!
//! Factions are fictional: 蓝方 (player, navy/grey, white disc + navy ring + gold
//! chevron) and 赤方 (enemy, sand/green splinter camouflage, red disc + black ring +
//! white bar). The designs are original WWII-style silhouettes.

use std::f32::consts::{PI, TAU};
use std::ops::{Add, Mul, Neg, Sub};

/// One rigid piece of a model.
pub struct Part {
    pub name: &'static str,
    /// Index into [`Model::parts`] (parents always come before their children).
    pub parent: Option<usize>,
    /// Part origin in parent space (metres).
    pub pivot: [f32; 3],
    /// Unit rotation axis (control-surface hinge, propeller / turret spin axis).
    pub hinge: Option<[f32; 3]>,
    /// Vertex positions in part space (relative to the pivot).
    pub positions: Vec<[f32; 3]>,
    /// Flat facet normals (unit length).
    pub normals: Vec<[f32; 3]>,
    /// sRGB colour + alpha (alpha < 255 = glass / translucent).
    pub colors: Vec<[u8; 4]>,
    /// Triangle list, counter-clockwise seen from outside.
    pub indices: Vec<u32>,
}

/// A complete model: parts, named points (model space, metres) and a bounding radius
/// around the model origin.
pub struct Model {
    pub name: &'static str,
    pub parts: Vec<Part>,
    pub points: Vec<(&'static str, [f32; 3])>,
    pub bounds_radius: f32,
}

impl Part {
    pub fn tris(&self) -> usize {
        self.indices.len() / 3
    }
}

impl Model {
    pub fn tris(&self) -> usize {
        self.parts.iter().map(Part::tris).sum()
    }
    pub fn part_index(&self, name: &str) -> Option<usize> {
        self.parts.iter().position(|p| p.name == name)
    }
    pub fn part(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }
    pub fn point(&self, name: &str) -> Option<[f32; 3]> {
        self.points.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
    }
    /// Model-space origin of part `i` at rest (all hinges at zero).
    pub fn part_origin(&self, i: usize) -> [f32; 3] {
        let mut o = [0.0; 3];
        let mut j = Some(i);
        while let Some(k) = j {
            let pv = self.parts[k].pivot;
            o = [o[0] + pv[0], o[1] + pv[1], o[2] + pv[2]];
            j = self.parts[k].parent;
        }
        o
    }
}

// ---------------------------------------------------------------------------
// Small vector type

#[derive(Clone, Copy, Debug, PartialEq)]
struct P {
    x: f32,
    y: f32,
    z: f32,
}

const fn p(x: f32, y: f32, z: f32) -> P {
    P { x, y, z }
}

impl Add for P {
    type Output = P;
    fn add(self, o: P) -> P {
        p(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for P {
    type Output = P;
    fn sub(self, o: P) -> P {
        p(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for P {
    type Output = P;
    fn mul(self, k: f32) -> P {
        p(self.x * k, self.y * k, self.z * k)
    }
}
impl Neg for P {
    type Output = P;
    fn neg(self) -> P {
        p(-self.x, -self.y, -self.z)
    }
}

impl P {
    fn dot(self, o: P) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn cross(self, o: P) -> P {
        p(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn norm(self) -> P {
        let l = self.len();
        if l > 1e-12 {
            self * (1.0 / l)
        } else {
            self
        }
    }
    fn arr(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

const X: P = p(1.0, 0.0, 0.0);
const Y: P = p(0.0, 1.0, 0.0);
const Z: P = p(0.0, 0.0, 1.0);
const O: P = p(0.0, 0.0, 0.0);

fn lerpf(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ---------------------------------------------------------------------------
// Colours

type C = [u8; 4];

const fn rgb(r: u8, g: u8, b: u8) -> C {
    [r, g, b, 255]
}

fn mixc(a: C, b: C, t: f32) -> C {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    [f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2]), f(a[3], b[3])]
}

fn scalec(c: C, k: f32) -> C {
    let f = |x: u8| (x as f32 * k).round().clamp(0.0, 255.0) as u8;
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

/// Deterministic value noise in (-1, 1) from a position (quantised to ~3 cm).
fn hash(v: P) -> f32 {
    let q = (v.x * 31.0).round() * 0.1731 + (v.y * 31.0).round() * 0.3191 + (v.z * 31.0).round() * 0.2533;
    (q.sin() * 43758.547).fract()
}

fn hash2(a: f32, b: f32) -> f32 {
    ((a * 12.9898 + b * 78.233).sin() * 43758.547).fract().abs()
}

// Liveries
const NAVY: C = rgb(34, 50, 92);
const NAVY_DARK: C = rgb(22, 32, 60);
const ROUNDEL_BLUE: C = rgb(30, 62, 150);
const LIGHT_GREY: C = rgb(178, 184, 188);
const WHITE: C = rgb(236, 236, 228);
const GOLD: C = rgb(230, 178, 40);
const YELLOW: C = rgb(232, 196, 52);
const RED: C = rgb(182, 30, 28);
const BLACK: C = rgb(24, 22, 22);
const SAND: C = rgb(190, 164, 108);
const GREEN: C = rgb(70, 86, 52);
const RED_LOWER: C = rgb(168, 176, 172);
const GUNMETAL: C = rgb(58, 60, 64);
const ENGINE: C = rgb(46, 46, 48);
const EXHAUST: C = rgb(78, 52, 40);
const PROP_BLACK: C = rgb(30, 30, 32);
const COCKPIT: C = rgb(36, 40, 40);
const GLASS: C = [52, 72, 92, 150];
const HULL_GREY: C = rgb(116, 122, 128);
const HULL_RED: C = rgb(112, 36, 32);
const STEEL_DECK: C = rgb(82, 84, 86);

// ---------------------------------------------------------------------------
// Mesh builder (positions in model space; converted to part space at the end)

type Cf<'a> = &'a dyn Fn(P, P, P) -> C;

#[derive(Clone, Default)]
struct Mb {
    pos: Vec<P>,
    nrm: Vec<P>,
    col: Vec<C>,
    idx: Vec<u32>,
    /// Per-vertex brightness variation (weathering), e.g. 0.05 = ±5 %.
    wear: f32,
}

impl Mb {
    fn new(wear: f32) -> Self {
        Mb { wear, ..Default::default() }
    }

    fn push(&mut self, v: P, n: P, c: C) {
        let c = if self.wear > 0.0 { scalec(c, 1.0 + self.wear * hash(v)) } else { c };
        self.idx.push(self.pos.len() as u32);
        self.pos.push(v);
        self.nrm.push(n);
        self.col.push(c);
    }

    /// Triangle with a colour function `f(vertex, facet normal, facet centroid)`.
    fn trif(&mut self, a: P, b: P, c: P, f: Cf) {
        self.trif_ct(a, b, c, (a + b + c) * (1.0 / 3.0), f);
    }

    /// Like `trif`, with an explicit "facet centre" for the colour function (lofts
    /// pass the quad centre so both halves of a quad get the same pattern colour).
    fn trif_ct(&mut self, a: P, b: P, c: P, ct: P, f: Cf) {
        let n = (b - a).cross(c - a);
        let l = n.len();
        if l.is_nan() || l < 1e-9 {
            return;
        }
        let n = n * (1.0 / l);
        for v in [a, b, c] {
            let col = f(v, n, ct);
            self.push(v, n, col);
        }
    }

    fn tri(&mut self, a: P, b: P, c: P, col: C) {
        self.trif(a, b, c, &|_, _, _| col);
    }

    fn quadf(&mut self, a: P, b: P, c: P, d: P, f: Cf) {
        self.trif(a, b, c, f);
        self.trif(a, c, d, f);
    }

    /// Quad oriented so its normal points along `out`.
    fn quad_out(&mut self, a: P, b: P, c: P, d: P, out: P, f: Cf) {
        if (c - a).cross(d - b).dot(out) >= 0.0 {
            self.quadf(a, b, c, d, f);
        } else {
            self.quadf(a, d, c, b, f);
        }
    }

    /// Nearest hit distance along `d` (unit) from `o`, both triangle sides.
    fn raycast(&self, o: P, d: P) -> Option<f32> {
        let mut best: Option<f32> = None;
        for t in self.idx.chunks_exact(3) {
            let (a, b, c) = (self.pos[t[0] as usize], self.pos[t[1] as usize], self.pos[t[2] as usize]);
            let e1 = b - a;
            let e2 = c - a;
            let h = d.cross(e2);
            let det = e1.dot(h);
            if det.abs() < 1e-12 {
                continue;
            }
            let inv = 1.0 / det;
            let s = o - a;
            let u = inv * s.dot(h);
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = s.cross(e1);
            let v = inv * d.dot(q);
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let tt = inv * e2.dot(q);
            if tt > 1e-5 && best.is_none_or(|b| tt < b) {
                best = Some(tt);
            }
        }
        best
    }
}

/// Collects parts; tracks each part's model-space origin so pivots can be expressed
/// in parent space.
struct Asm {
    parts: Vec<Part>,
    origins: Vec<P>,
    points: Vec<(&'static str, [f32; 3])>,
}

impl Asm {
    fn new() -> Self {
        Asm { parts: Vec::new(), origins: Vec::new(), points: Vec::new() }
    }

    fn add(&mut self, mb: Mb, name: &'static str, parent: Option<usize>, origin: P, hinge: Option<P>) -> usize {
        let pivot = match parent {
            Some(i) => origin - self.origins[i],
            None => origin,
        };
        self.parts.push(Part {
            name,
            parent,
            pivot: pivot.arr(),
            hinge: hinge.map(|h| h.norm().arr()),
            positions: mb.pos.iter().map(|&v| (v - origin).arr()).collect(),
            normals: mb.nrm.iter().map(|n| n.arr()).collect(),
            colors: mb.col,
            indices: mb.idx,
        });
        self.origins.push(origin);
        self.parts.len() - 1
    }

    fn point(&mut self, name: &'static str, v: P) {
        self.points.push((name, v.arr()));
    }

    fn finish(self, name: &'static str) -> Model {
        let mut r: f32 = 0.0;
        for (part, o) in self.parts.iter().zip(&self.origins) {
            for v in &part.positions {
                r = r.max((p(v[0], v[1], v[2]) + *o).len());
            }
        }
        for (_, v) in &self.points {
            r = r.max(p(v[0], v[1], v[2]).len());
        }
        Model { name, parts: self.parts, points: self.points, bounds_radius: r }
    }
}

// ---------------------------------------------------------------------------
// Primitive generators

fn centroid(r: &[P]) -> P {
    r.iter().fold(O, |a, &b| a + b) * (1.0 / r.len() as f32)
}

/// Skin a sequence of rings (same point count). Orientation is chosen so normals
/// point away from the ring centres (majority vote); caps are fans from the centroid.
fn loft(mb: &mut Mb, rings: &[Vec<P>], closed: bool, cap0: bool, cap1: bool, f: Cf) {
    let m = rings.len();
    let n = rings[0].len();
    debug_assert!(rings.iter().all(|r| r.len() == n));
    let cents: Vec<P> = rings.iter().map(|r| centroid(r)).collect();
    let kmax = if closed { n } else { n - 1 };
    let mut vote = 0.0;
    for i in 0..m - 1 {
        let mid = (cents[i] + cents[i + 1]) * 0.5;
        for k in 0..kmax {
            let k1 = (k + 1) % n;
            let (a, b, c, d) = (rings[i][k], rings[i + 1][k], rings[i + 1][k1], rings[i][k1]);
            let nq = (c - a).cross(d - b);
            let q = (a + b + c + d) * 0.25;
            vote += nq.dot(q - mid).signum() * nq.len().clamp(1e-3, 1.0);
        }
    }
    let flip = vote < 0.0;
    for i in 0..m - 1 {
        for k in 0..kmax {
            let k1 = (k + 1) % n;
            let (a, b, c, d) = (rings[i][k], rings[i + 1][k], rings[i + 1][k1], rings[i][k1]);
            let q = (a + b + c + d) * 0.25;
            if flip {
                mb.trif_ct(a, c, b, q, f);
                mb.trif_ct(a, d, c, q, f);
            } else {
                mb.trif_ct(a, b, c, q, f);
                mb.trif_ct(a, c, d, q, f);
            }
        }
    }
    let mut cap = |ri: usize, away: P| {
        let r = &rings[ri];
        let ct = cents[ri];
        for k in 0..n {
            let (a, b) = (r[k], r[(k + 1) % n]);
            if (a - ct).cross(b - ct).dot(away) >= 0.0 {
                mb.trif(ct, a, b, f);
            } else {
                mb.trif(ct, b, a, f);
            }
        }
    };
    if cap0 {
        cap(0, cents[0] - cents[m - 1]);
    }
    if cap1 {
        cap(m - 1, cents[m - 1] - cents[0]);
    }
}

/// Superelliptic fuselage ring at `x` (θ = 0 at the top, increasing towards +Y).
fn ring_fus(x: f32, w: f32, ht: f32, hb: f32, zc: f32, n: usize, e: f32) -> Vec<P> {
    (0..n)
        .map(|k| {
            let th = TAU * k as f32 / n as f32;
            let (s, c) = th.sin_cos();
            let sy = s.signum() * s.abs().powf(2.0 / e);
            let cz = c.signum() * c.abs().powf(2.0 / e);
            p(x, w * sy, zc + if c >= 0.0 { ht } else { hb } * cz)
        })
        .collect()
}

/// Circle of radius `r` around `c`, perpendicular to `axis`.
fn ring_axis(c: P, axis: P, r: f32, n: usize) -> Vec<P> {
    let a = axis.norm();
    let t = if a.z.abs() < 0.9 { Z } else { X };
    let u = a.cross(t).norm();
    let v = a.cross(u);
    (0..n)
        .map(|k| {
            let th = TAU * k as f32 / n as f32;
            c + u * (r * th.cos()) + v * (r * th.sin())
        })
        .collect()
}

/// Capped cylinder from `a` to `b`.
fn cyl(mb: &mut Mb, a: P, b: P, r: f32, n: usize, col: C) {
    tube(mb, a, b, r, n, col, true, true);
}

/// Cylinder from `a` to `b` with optional end caps.
#[allow(clippy::too_many_arguments)]
fn tube(mb: &mut Mb, a: P, b: P, r: f32, n: usize, col: C, cap_a: bool, cap_b: bool) {
    let ax = b - a;
    loft(mb, &[ring_axis(a, ax, r, n), ring_axis(b, ax, r, n)], true, cap_a, cap_b, &|_, _, _| col);
}

/// Oriented box: centre and three half-extent vectors.
fn obox(mb: &mut Mb, c: P, ex: P, ey: P, ez: P, f: Cf) {
    for (a, u, v) in [(ex, ey, ez), (ey, ez, ex), (ez, ex, ey)] {
        for s in [1.0, -1.0] {
            let fc = c + a * s;
            mb.quad_out(fc - u - v, fc + u - v, fc + u + v, fc - u + v, a * s, f);
        }
    }
}

fn abox(mb: &mut Mb, lo: P, hi: P, col: C) {
    let c = (lo + hi) * 0.5;
    let h = (hi - lo) * 0.5;
    obox(mb, c, X * h.x, Y * h.y, Z * h.z, &|_, _, _| col);
}

/// Ellipsoid with radii `r` (low poly).
fn ellipsoid(mb: &mut Mb, c: P, r: P, nlat: usize, nlon: usize, f: Cf) {
    let rings: Vec<Vec<P>> = (0..=nlat)
        .map(|i| {
            let phi = PI * i as f32 / nlat as f32;
            let (sp, cp) = phi.sin_cos();
            (0..nlon)
                .map(|k| {
                    let th = TAU * k as f32 / nlon as f32;
                    c + p(r.x * sp * th.cos(), r.y * sp * th.sin(), r.z * cp)
                })
                .collect()
        })
        .collect();
    loft(mb, &rings, true, false, false, f);
}

/// Flat disc facing `n`.
fn disc(mb: &mut Mb, c: P, n: P, r: f32, seg: usize, col: C) {
    let ring = ring_axis(c, n, r, seg);
    for k in 0..seg {
        let (a, b) = (ring[k], ring[(k + 1) % seg]);
        if (a - c).cross(b - c).dot(n) >= 0.0 {
            mb.tri(c, a, b, col);
        } else {
            mb.tri(c, b, a, col);
        }
    }
}

// ---------------------------------------------------------------------------
// Lifting surfaces

/// Airfoil station: span coordinate `s` (y for horizontal, z for vertical
/// surfaces), leading edge x, chord, height (z or y of the chord line), thickness
/// ratio and the chord range [u0, u1] to build.
#[derive(Clone, Copy, Debug)]
struct St {
    s: f32,
    xle: f32,
    c: f32,
    h: f32,
    t: f32,
    u0: f32,
    u1: f32,
}

fn half_thick(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    5.0 * (0.2969 * u.sqrt() - 0.1260 * u - 0.3516 * u * u + 0.2843 * u.powi(3) - 0.1036 * u.powi(4))
}

fn foil_pt(st: &St, u: f32, side: f32, vertical: bool, camber: f32) -> P {
    let x = st.xle - u * st.c;
    let off = side * half_thick(u) * st.t * st.c;
    let cz = camber * st.c * 4.0 * u * (1.0 - u);
    if vertical {
        p(x, st.h + off, st.s)
    } else {
        p(x, st.s, st.h + cz + off)
    }
}

/// Closed airfoil section ring with a constant point count for a given `nsamp`
/// and the same (u0 > 0, u1 < 1) flags.
fn foil_ring(st: &St, nsamp: usize, vertical: bool, camber: f32) -> Vec<P> {
    let full_le = st.u0 <= 1e-4;
    let full_te = st.u1 >= 0.9999;
    let us: Vec<f32> = (0..nsamp)
        .map(|i| {
            let s = i as f32 / (nsamp - 1) as f32;
            let s = if full_le { s.powf(1.6) } else { s };
            st.u0 + (st.u1 - st.u0) * s
        })
        .filter(|&u| !(full_le && u <= 1e-4) && !(full_te && u >= 0.9999))
        .collect();
    let mut ring = Vec::with_capacity(us.len() * 2 + 2);
    if full_le {
        ring.push(foil_pt(st, 0.0, 0.0, vertical, camber));
    } else {
        ring.push(foil_pt(st, (st.u0 - 0.03).max(0.0), 0.0, vertical, camber));
    }
    for &u in &us {
        ring.push(foil_pt(st, u, 1.0, vertical, camber));
    }
    if full_te {
        ring.push(foil_pt(st, 1.0, 0.0, vertical, camber));
    }
    for &u in us.iter().rev() {
        ring.push(foil_pt(st, u, -1.0, vertical, camber));
    }
    ring
}

fn foil_loft(mb: &mut Mb, sts: &[St], nsamp: usize, vertical: bool, camber: f32, f: Cf) {
    let rings: Vec<Vec<P>> = sts.iter().map(|s| foil_ring(s, nsamp, vertical, camber)).collect();
    loft(mb, &rings, true, true, true, f);
}

/// Wing planform key (y ≥ 0).
#[derive(Clone, Copy)]
struct Key {
    y: f32,
    xle: f32,
    c: f32,
    z: f32,
    t: f32,
}

fn key_at(keys: &[Key], y: f32) -> Key {
    let y = y.abs();
    for w in keys.windows(2) {
        if y <= w[1].y {
            let t = ((y - w[0].y) / (w[1].y - w[0].y)).clamp(0.0, 1.0);
            return Key {
                y,
                xle: lerpf(w[0].xle, w[1].xle, t),
                c: lerpf(w[0].c, w[1].c, t),
                z: lerpf(w[0].z, w[1].z, t),
                t: lerpf(w[0].t, w[1].t, t),
            };
        }
    }
    let k = *keys.last().unwrap();
    Key { y, ..k }
}

fn st_from(keys: &[Key], s: f32, u0: f32, u1: f32) -> St {
    let k = key_at(keys, s);
    St { s, xle: k.xle, c: k.c, h: k.z, t: k.t, u0, u1 }
}

/// Key ys strictly between a and b (a < b).
fn keys_between(keys: &[Key], a: f32, b: f32) -> Vec<f32> {
    keys.iter().map(|k| k.y).filter(|&y| y > a + 1e-3 && y < b - 1e-3).collect()
}

struct Aileron {
    mb: Mb,
    pivot: P,
    axis: P,
}

/// Main wing: centre panel (full chord, both sides), aileron-bay panels (chord cut
/// at the hinge), tip panels, and the two ailerons (index 0 = left, +Y).
fn build_wing(keys: &[Key], ail: [f32; 3], nsamp: usize, camber: f32, wear: f32, f: Cf) -> (Mb, [Aileron; 2]) {
    let [ya, yb, uh] = ail;
    let tip = keys.last().unwrap().y;
    let mut mb = Mb::new(wear);
    // centre panel
    let mut ys: Vec<f32> = vec![-ya];
    for y in keys_between(keys, 0.0, ya).iter().rev() {
        ys.push(-y);
    }
    ys.push(0.0);
    ys.extend(keys_between(keys, 0.0, ya));
    ys.push(ya);
    let sts: Vec<St> = ys.iter().map(|&y| st_from(keys, y, 0.0, 1.0)).collect();
    foil_loft(&mut mb, &sts, nsamp, false, camber, f);
    let gap = 0.03;
    let mk_ail = |side: f32| -> Aileron {
        let mut am = Mb::new(wear);
        let mut ys = vec![ya + gap];
        ys.extend(keys_between(keys, ya + gap, yb - gap));
        ys.push(yb - gap);
        let sts: Vec<St> = ys.iter().map(|&y| st_from(keys, side * y, uh, 1.0)).collect();
        foil_loft(&mut am, &sts, nsamp.div_ceil(2), false, camber, f);
        let pa = foil_pt(&sts[0], uh, 0.0, false, camber);
        let pb = foil_pt(sts.last().unwrap(), uh, 0.0, false, camber);
        let mut d = pb - pa;
        if d.y > 0.0 {
            d = -d;
        }
        Aileron { mb: am, pivot: pa, axis: d.norm() }
    };
    for side in [1.0f32, -1.0] {
        // aileron bay
        let mut ys = vec![ya];
        ys.extend(keys_between(keys, ya, yb));
        ys.push(yb);
        let sts: Vec<St> = ys.iter().map(|&y| st_from(keys, side * y, 0.0, uh)).collect();
        let rings: Vec<Vec<P>> = sts.iter().map(|s| foil_ring(s, nsamp, false, camber)).collect();
        loft(&mut mb, &rings, true, false, false, f);
        // tip
        let mut ys = vec![yb];
        ys.extend(keys_between(keys, yb, tip));
        ys.push(tip);
        let sts: Vec<St> = ys.iter().map(|&y| st_from(keys, side * y, 0.0, 1.0)).collect();
        foil_loft(&mut mb, &sts, nsamp, false, camber, f);
    }
    (mb, [mk_ail(1.0), mk_ail(-1.0)])
}

/// Tail surface key: (span coord, leading-edge x, trailing-edge x).
type TKey = (f32, f32, f32);

fn tkey_at(keys: &[TKey], s: f32) -> (f32, f32) {
    let s = s.abs();
    for w in keys.windows(2) {
        if s <= w[1].0 {
            let t = ((s - w[0].0) / (w[1].0 - w[0].0)).clamp(0.0, 1.0);
            return (lerpf(w[0].1, w[1].1, t), lerpf(w[0].2, w[1].2, t));
        }
    }
    let k = keys.last().unwrap();
    (k.1, k.2)
}

/// Station of a tail surface with a straight hinge at x = `xh`; `fixed` builds the
/// part ahead of the hinge, otherwise the movable part behind it.
fn tail_st(keys: &[TKey], s: f32, h: f32, t: f32, xh: f32, fixed: bool) -> St {
    let (xle, xte) = tkey_at(keys, s);
    let c = (xle - xte).max(1e-3);
    let uh = ((xle - xh) / c).clamp(0.02, 0.98);
    if fixed {
        St { s, xle, c, h, t, u0: 0.0, u1: uh }
    } else {
        St { s, xle, c, h, t, u0: uh, u1: 1.0 }
    }
}

// ---------------------------------------------------------------------------
// Decals (projected onto an existing mesh along -n, raised by eps)

type T2 = ([[f32; 2]; 3], C);

fn d_ring(out: &mut Vec<T2>, r0: f32, r1: f32, seg: usize, col: C) {
    for k in 0..seg {
        let a0 = TAU * k as f32 / seg as f32;
        let a1 = TAU * (k + 1) as f32 / seg as f32;
        let (c0, s0) = (a0.cos(), a0.sin());
        let (c1, s1) = (a1.cos(), a1.sin());
        if r0 <= 0.0 {
            out.push(([[0.0, 0.0], [r1 * c0, r1 * s0], [r1 * c1, r1 * s1]], col));
        } else {
            out.push(([[r0 * c0, r0 * s0], [r1 * c0, r1 * s0], [r1 * c1, r1 * s1]], col));
            out.push(([[r0 * c0, r0 * s0], [r1 * c1, r1 * s1], [r0 * c1, r0 * s1]], col));
        }
    }
}

fn d_quad(out: &mut Vec<T2>, a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2], col: C) {
    out.push(([a, b, c], col));
    out.push(([a, c, d], col));
}

fn d_line(out: &mut Vec<T2>, a: [f32; 2], b: [f32; 2], hw: f32, col: C) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = (dx * dx + dy * dy).sqrt().max(1e-6);
    let (nx, ny) = (-dy / l * hw, dx / l * hw);
    d_quad(out, [a[0] + nx, a[1] + ny], [b[0] + nx, b[1] + ny], [b[0] - nx, b[1] - ny], [a[0] - nx, a[1] - ny], col);
}

/// Project 2D triangles (frame: `u` = first axis, n × u = second) onto `target`.
fn decal(mb: &mut Mb, target: &Mb, c: P, n: P, u: P, tris: &[T2], eps: f32) {
    let n = n.norm();
    let u = (u - n * u.dot(n)).norm();
    let v = n.cross(u);
    let proj = |a: [f32; 2]| -> Option<P> {
        let o = c + u * a[0] + v * a[1] + n * 3.0;
        target.raycast(o, -n).map(|t| o - n * t + n * eps)
    };
    for (t, col) in tris {
        if let (Some(a), Some(b), Some(cc)) = (proj(t[0]), proj(t[1]), proj(t[2])) {
            if (b - a).cross(cc - a).dot(n) >= 0.0 {
                mb.tri(a, b, cc, *col);
            } else {
                mb.tri(a, cc, b, *col);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Faction {
    Blue,
    Red,
}

/// (base layer, top layer) of a faction roundel of radius `r`.
fn roundel(f: Faction, r: f32) -> (Vec<T2>, Vec<T2>) {
    let mut base = Vec::new();
    let mut top = Vec::new();
    match f {
        Faction::Blue => {
            d_ring(&mut base, 0.0, 0.68 * r, 16, WHITE);
            d_ring(&mut base, 0.68 * r, r, 16, ROUNDEL_BLUE);
            let apex = [0.38 * r, 0.0];
            d_line(&mut top, apex, [-0.22 * r, 0.42 * r], 0.085 * r, GOLD);
            d_line(&mut top, apex, [-0.22 * r, -0.42 * r], 0.085 * r, GOLD);
        }
        Faction::Red => {
            d_ring(&mut base, 0.0, 0.70 * r, 16, RED);
            d_ring(&mut base, 0.70 * r, r, 16, BLACK);
            d_quad(&mut top, [-0.58 * r, -0.13 * r], [0.58 * r, -0.13 * r], [0.58 * r, 0.13 * r], [-0.58 * r, 0.13 * r], WHITE);
        }
    }
    (base, top)
}

#[allow(clippy::too_many_arguments)]
fn put_roundel(mb: &mut Mb, target: &Mb, fac: Faction, c: P, n: P, u: P, r: f32, eps: f32) {
    let (base, top) = roundel(fac, r);
    decal(mb, target, c, n, u, &base, eps);
    // the top layer spans long straight edges: lift it clear of the surface curvature
    decal(mb, target, c, n, u, &top, eps * 1.5 + 0.03 * r);
}

// ---------------------------------------------------------------------------
// Propulsion

/// Ring around the X axis at height zc.
fn ring_x(x: f32, r: f32, zc: f32, n: usize) -> Vec<P> {
    (0..n)
        .map(|k| {
            let th = TAU * k as f32 / n as f32;
            p(x, r * th.sin(), zc + r * th.cos())
        })
        .collect()
}

fn ring_x_at(c: P, r: f32, n: usize) -> Vec<P> {
    ring_x(c.x, r, c.z, n).into_iter().map(|v| v + p(0.0, c.y, 0.0)).collect()
}

fn spinner(hub: P, r: f32, len: f32, col: C, tip: C, seg: usize) -> Mb {
    let mut mb = Mb::new(0.03);
    let prof = [(-0.05, 1.0), (0.3, 0.94), (0.62, 0.68), (0.85, 0.36), (1.0, 0.0)];
    let rings: Vec<Vec<P>> =
        prof.iter().map(|&(t, k)| ring_x_at(hub + X * (len * t), (r * k).max(1e-4), seg)).collect();
    let x_tip = hub.x + len * 0.86;
    loft(&mut mb, &rings, true, true, false, &|_, _, ct| if ct.x > x_tip { tip } else { col });
    mb
}

/// Variable-pitch-looking blades around the X axis through `hub`.
fn propeller(hub: P, blades: usize, radius: f32, col: C, tip: C) -> Mb {
    let mut mb = Mb::new(0.02);
    let rs = [0.10, 0.32, 0.6, 0.875, 0.96, 1.0];
    for b in 0..blades {
        let phi = TAU * b as f32 / blades as f32;
        let er = p(0.0, -phi.sin(), phi.cos());
        let et = p(0.0, -phi.cos(), -phi.sin()); // direction of travel for +X spin
        let rings: Vec<Vec<P>> = rs
            .iter()
            .map(|&rr| {
                let r = rr * radius;
                let chord = radius * if rr < 0.97 { 0.07 + 0.07 * (PI * rr.min(0.9)).sin() } else { 0.05 };
                let beta = lerpf(58.0f32, 16.0, rr).to_radians();
                let cd = et * beta.cos() + X * beta.sin();
                let fd = X * beta.cos() - et * beta.sin();
                let th = radius * 0.016 * (1.25 - rr);
                let c = hub + er * r;
                vec![c + cd * (0.45 * chord), c + fd * th + cd * (0.1 * chord), c - cd * (0.55 * chord), c - fd * (0.6 * th)]
            })
            .collect();
        let rt = 0.875 * radius;
        loft(&mut mb, &rings, true, true, true, &|_, _, ct| {
            let d = ct - hub;
            if (d.y * d.y + d.z * d.z).sqrt() > rt {
                tip
            } else {
                col
            }
        });
    }
    mb
}

/// Translucent blurred propeller disc in the YZ plane (both faces), centred on the
/// origin, for high rpm. Place it at a `prop_hub` point; hinge = +X.
pub fn propeller_disc(radius: f32) -> Part {
    let mut mb = Mb::new(0.0);
    let seg = 32;
    let bands: [(f32, f32, C); 5] = [
        (0.0, 0.12, [40, 40, 42, 120]),
        (0.12, 0.70, [60, 60, 64, 70]),
        (0.70, 0.86, [70, 70, 74, 56]),
        (0.86, 0.97, [215, 180, 60, 78]),
        (0.97, 1.0, [200, 190, 150, 24]),
    ];
    for &(r0, r1, col) in &bands {
        let a = ring_x(0.0, (r0 * radius).max(1e-4), 0.0, seg);
        let b = ring_x(0.0, r1 * radius, 0.0, seg);
        for k in 0..seg {
            let k1 = (k + 1) % seg;
            // shimmer: alternate sector alpha a little
            let mut c = col;
            c[3] = (c[3] as f32 * if k % 2 == 0 { 1.0 } else { 0.82 }) as u8;
            for face in [X, -X] {
                let off = face * 0.002;
                mb.quad_out(a[k] + off, b[k] + off, b[k1] + off, a[k1] + off, face, &|_, _, _| c);
            }
        }
    }
    Part {
        name: "propeller_disc",
        parent: None,
        pivot: [0.0; 3],
        hinge: Some([1.0, 0.0, 0.0]),
        positions: mb.pos.iter().map(|v| v.arr()).collect(),
        normals: mb.nrm.iter().map(|n| n.arr()).collect(),
        colors: mb.col,
        indices: mb.idx,
    }
}

/// Radial engine face (dark disc + cylinder heads) facing +X at `c`.
fn engine_face(mb: &mut Mb, c: P, r: f32, cyls: usize) {
    disc(mb, c, X, r, 12, ENGINE);
    disc(mb, c + X * (r * 0.12), X, r * 0.3, 8, rgb(70, 70, 72));
    for i in 0..cyls {
        let a = TAU * (i as f32 + 0.5) / cyls as f32;
        let er = p(0.0, a.sin(), a.cos());
        let et = p(0.0, a.cos(), -a.sin());
        let cc = c + er * (r * 0.66) + X * (r * 0.07);
        obox(mb, cc, X * (r * 0.07), et * (r * 0.13), er * (r * 0.26), &|_, _, _| rgb(84, 84, 86));
    }
}

// ---------------------------------------------------------------------------
// Fighters

struct Canopy {
    /// (x, half-width, top z) profile from the windscreen base backwards.
    prof: &'static [(f32, f32, f32)],
    base_z: f32,
    /// x of opaque frame arches.
    arches: &'static [f32],
    spine: bool,
}

struct FighterSpec {
    name: &'static str,
    faction: Faction,
    /// (x, half-width, top, bottom, z-centre), nose to tail.
    fus: &'static [[f32; 5]],
    cowl: (f32, f32, f32), // (lip x, lip outer radius, axis z)
    wing: &'static [Key],
    ail: [f32; 3],
    guns_y: [f32; 2],
    stab: &'static [TKey],
    stab_z: f32,
    stab_hinge: f32,
    elev_from: f32,
    fin: &'static [TKey],
    rudder: &'static [TKey],
    rudder_hinge: f32,
    canopy: Canopy,
    prop_r: f32,
    spinner_len: f32,
    roundel_wing: (f32, f32),
    roundel_fus: (f32, f32, f32),
}

fn splinter(ct: P) -> bool {
    let a = (ct.x * 0.85 + ct.y * 0.55).sin() + 0.8 * (-ct.x * 0.45 + ct.y * 1.25 + 1.7).sin() + 0.35 * (ct.z * 3.0 + ct.x).sin();
    a > 0.1
}

fn upper_col(fac: Faction, ct: P) -> C {
    match fac {
        Faction::Blue => NAVY,
        Faction::Red => {
            if splinter(ct) {
                GREEN
            } else {
                SAND
            }
        }
    }
}

fn lower_col(fac: Faction) -> C {
    match fac {
        Faction::Blue => LIGHT_GREY,
        Faction::Red => RED_LOWER,
    }
}

fn fus_at(fus: &[[f32; 5]], x: f32) -> [f32; 5] {
    // fus is ordered nose (high x) to tail (low x); skip the cowl lip rings
    let mut prev = fus[0];
    for r in fus.iter() {
        if r[0] <= x {
            if (prev[0] - r[0]).abs() < 1e-6 {
                return *r;
            }
            let t = (x - r[0]) / (prev[0] - r[0]);
            let mut o = [0.0; 5];
            for i in 0..5 {
                o[i] = lerpf(r[i], prev[i], t);
            }
            return o;
        }
        prev = *r;
    }
    *fus.last().unwrap()
}

fn fighter(sp: &FighterSpec) -> Model {
    let fac = sp.faction;
    let wear = 0.06;
    let mut asm = Asm::new();
    let (cowl_x, cowl_r, axis_z) = sp.cowl;
    let canopy_x0 = sp.canopy.prof[0].0;
    let canopy_x1 = sp.canopy.prof.last().unwrap().0;
    let base_z = sp.canopy.base_z;

    // ---------------- fuselage
    let mut fus = Mb::new(wear);
    let n_ring = 14;
    let rings: Vec<Vec<P>> = sp.fus.iter().map(|r| ring_fus(r[0], r[1], r[2], r[3], r[4], n_ring, 2.3)).collect();
    let band = (-3.25, -2.65);
    let fus_col = |v: P, n: P, ct: P| -> C {
        let radial = ((ct.y * ct.y) + (ct.z - axis_z) * (ct.z - axis_z)).sqrt();
        if ct.x > cowl_x - 0.25 {
            if radial < cowl_r * 0.86 {
                return ENGINE;
            }
            return match fac {
                Faction::Blue => GUNMETAL,
                Faction::Red => RED,
            };
        }
        if fac == Faction::Red && ct.x > cowl_x - 0.82 {
            return RED;
        }
        if ct.x < canopy_x0 - 0.05 && ct.x > canopy_x1 + 0.1 && n.z > 0.55 && ct.z > base_z - 0.08 {
            return COCKPIT;
        }
        let up = upper_col(fac, ct);
        let lo = lower_col(fac);
        let mut c = mixc(lo, up, smooth(-0.24, -0.08, v.z));
        if fac == Faction::Blue && ct.x > band.0 && ct.x < band.1 {
            c = if ct.x > band.1 - 0.1 || ct.x < band.0 + 0.1 { WHITE } else { YELLOW };
        }
        c
    };
    loft(&mut fus, &rings, true, false, true, &fus_col);
    engine_face(&mut fus, p(sp.fus[0][0] + 0.02, 0.0, axis_z), sp.fus[0][1] * 0.98, 7);
    let fus_shell = fus.clone();

    // pilot, headrest
    let head = p(lerpf(canopy_x0, canopy_x1, 0.42), 0.0, base_z + 0.30);
    ellipsoid(&mut fus, head, p(0.13, 0.12, 0.14), 3, 7, &|_, _, _| rgb(84, 64, 44));
    abox(&mut fus, p(head.x - 0.24, -0.2, base_z - 0.05), p(head.x - 0.16, 0.2, base_z + 0.36), COCKPIT);
    // instrument coaming
    abox(&mut fus, p(canopy_x0 - 0.35, -0.28, base_z - 0.02), p(canopy_x0 - 0.1, 0.28, base_z + 0.1), COCKPIT);

    // tail surfaces (fixed parts belong to the fuselage)
    let tcol = |_: P, n: P, ct: P| -> C {
        if n.z < -0.3 {
            lower_col(fac)
        } else {
            upper_col(fac, ct)
        }
    };
    let skip = |y: f32| (y - sp.elev_from).abs() < 1e-3;
    let mut ys: Vec<f32> = sp.stab.iter().rev().map(|k| -k.0).filter(|&y| y < 0.0 && !skip(-y)).collect();
    ys.extend(sp.stab.iter().map(|k| k.0).filter(|&y| !skip(y)));
    let sts: Vec<St> = ys.iter().map(|&s| tail_st(sp.stab, s, sp.stab_z, 0.10, sp.stab_hinge, true)).collect();
    foil_loft(&mut fus, &sts, 4, false, 0.0, &tcol);
    let fin_sts: Vec<St> = sp.fin.iter().map(|k| tail_st(sp.fin, k.0, 0.0, 0.11, sp.rudder_hinge, true)).collect();
    let fincol = |_: P, _: P, ct: P| upper_col(fac, ct);
    foil_loft(&mut fus, &fin_sts, 4, true, 0.0, &fincol);

    // bomb rack / pylon (player), radio mast
    if fac == Faction::Blue {
        let rk = fus_at(sp.fus, 0.2);
        abox(&mut fus, p(-0.35, -0.06, rk[4] - rk[3] - 0.16), p(0.55, 0.06, rk[4] - rk[3] + 0.05), GUNMETAL);
    }

    // roundels on the fuselage sides
    let (rx, rz, rr) = sp.roundel_fus;
    for side in [1.0f32, -1.0] {
        put_roundel(&mut fus, &fus_shell, fac, p(rx, 0.0, rz), Y * side, X, rr, 0.022);
    }
    let fus_i = asm.add(fus, "fuselage", None, O, None);

    // ---------------- wing
    let wcol = |_: P, n: P, ct: P| -> C {
        if n.z < -0.25 {
            lower_col(fac)
        } else if fac == Faction::Red && ct.y.abs() < 2.6 && ct.y.abs() > 0.5 && n.x > 0.55 {
            YELLOW
        } else {
            upper_col(fac, ct)
        }
    };
    let (mut wing, [ail_l, ail_r]) = build_wing(sp.wing, sp.ail, 8, 0.025, wear, &wcol);
    let wing_shell = wing.clone();
    // guns
    let mut guns = Vec::new();
    for side in [1.0f32, -1.0] {
        for &gy in &sp.guns_y {
            let k = key_at(sp.wing, gy);
            let y = side * gy;
            let a = p(k.xle - 0.15, y, k.z - 0.01);
            let b = p(k.xle + 0.32, y, k.z - 0.01);
            tube(&mut wing, a, b, 0.028, 5, GUNMETAL, false, true);
            let fa = p(k.xle + 0.02, y, k.z - 0.01);
            let fb = p(k.xle + 0.1, y, k.z - 0.01);
            tube(&mut wing, fa - X * 0.2, fb, 0.055, 5, upper_col(fac, fa), false, true);
            guns.push(b);
        }
    }
    // roundels: top and bottom
    let (ry, rrw) = sp.roundel_wing;
    for side in [1.0f32, -1.0] {
        let k = key_at(sp.wing, ry);
        let c = p(k.xle - 0.36 * k.c, side * ry, k.z);
        put_roundel(&mut wing, &wing_shell, fac, c, Z, X, rrw, 0.012);
        put_roundel(&mut wing, &wing_shell, fac, c, -Z, X, rrw * 0.9, 0.012);
    }
    let wing_i = asm.add(wing, "wing", Some(fus_i), O, None);
    asm.add(ail_l.mb, "aileron_l", Some(wing_i), ail_l.pivot, Some(ail_l.axis));
    asm.add(ail_r.mb, "aileron_r", Some(wing_i), ail_r.pivot, Some(ail_r.axis));

    // ---------------- elevator (both halves, hinge -Y)
    let mut el = Mb::new(wear);
    for side in [1.0f32, -1.0] {
        let mut ys = vec![sp.elev_from];
        ys.extend(sp.stab.iter().map(|k| k.0).filter(|&y| y > sp.elev_from + 1e-3));
        let sts: Vec<St> = ys.iter().map(|&y| tail_st(sp.stab, side * y, sp.stab_z, 0.10, sp.stab_hinge, false)).collect();
        foil_loft(&mut el, &sts, 3, false, 0.0, &tcol);
    }
    asm.add(el, "elevator", Some(fus_i), p(sp.stab_hinge, 0.0, sp.stab_z), Some(-Y));

    // ---------------- rudder (hinge -Z: positive = trailing edge left)
    let mut ru = Mb::new(wear);
    let sts: Vec<St> = sp.rudder.iter().map(|k| tail_st(sp.rudder, k.0, 0.0, 0.11, sp.rudder_hinge, false)).collect();
    foil_loft(&mut ru, &sts, 3, true, 0.0, &fincol);
    let r0 = p(sp.rudder_hinge, 0.0, sp.rudder[0].0);
    asm.add(ru, "rudder", Some(fus_i), r0, Some(-Z));

    // ---------------- canopy (glass + frames)
    let mut cn = Mb::new(0.0);
    let prof = sp.canopy.prof;
    let cring = |x: f32, w: f32, zt: f32, k: f32| -> Vec<P> {
        let n = 9;
        (0..n)
            .map(|i| {
                let a = PI * i as f32 / (n - 1) as f32; // 0 = left base, PI = right base
                let (s, c) = a.sin_cos();
                p(x, w * k * c, base_z + (zt - base_z) * k * s.powf(0.8))
            })
            .collect()
    };
    let rings: Vec<Vec<P>> = prof.iter().map(|&(x, w, zt)| cring(x, w, zt, 1.0)).collect();
    loft(&mut cn, &rings, false, false, true, &|_, _, _| GLASS);
    let prof_at = |x: f32| -> (f32, f32) {
        for w in prof.windows(2) {
            if x <= w[0].0 && x >= w[1].0 {
                let t = (w[0].0 - x) / (w[0].0 - w[1].0);
                return (lerpf(w[0].1, w[1].1, t), lerpf(w[0].2, w[1].2, t));
            }
        }
        (prof[0].1, prof[0].2)
    };
    let frame = upper_col(fac, p(0.0, 0.0, 1.0));
    let frame = if fac == Faction::Blue { NAVY_DARK } else { frame };
    for &ax in sp.canopy.arches {
        let (w0, z0) = prof_at(ax + 0.035);
        let (w1, z1) = prof_at(ax - 0.035);
        let rs = vec![cring(ax + 0.035, w0, z0, 1.02), cring(ax - 0.035, w1, z1, 1.02)];
        loft(&mut cn, &rs, false, false, false, &|_, _, _| frame);
    }
    // base rails and optional spine
    for i in 0..prof.len() - 1 {
        let (xa, wa, za) = prof[i];
        let (xb, wb, zb) = prof[i + 1];
        for s in [1.0f32, -1.0] {
            let a = p(xa, s * wa * 1.02, base_z);
            let b = p(xb, s * wb * 1.02, base_z);
            cn.quad_out(a, b, b + Z * 0.06, a + Z * 0.06, Y * s, &|_, _, _| frame);
        }
        if sp.canopy.spine {
            let a = p(xa, 0.0, za + 0.012);
            let b = p(xb, 0.0, zb + 0.012);
            let w = Y * 0.035;
            cn.quad_out(a - w, b - w, b + w, a + w, Z, &|_, _, _| frame);
        }
    }
    asm.add(cn, "canopy", Some(fus_i), O, None);

    // ---------------- exhaust stacks
    let mut ex = Mb::new(0.05);
    let cowl_end = sp.fus[5];
    let mut ex_pts = [O; 2];
    for (si, side) in [1.0f32, -1.0].into_iter().enumerate() {
        for i in 0..3 {
            let x = cowl_end[0] - 0.08 - i as f32 * 0.16;
            let f = fus_at(sp.fus, x);
            let c = p(x, side * (f[1] + 0.02), axis_z - 0.12);
            obox(&mut ex, c, p(0.07, 0.0, -0.01), p(0.0, 0.045, 0.0) * side, p(0.0, 0.0, 0.05), &|_, _, _| EXHAUST);
            ex_pts[si] = c + p(-0.09, side * 0.04, 0.0);
        }
    }
    asm.add(ex, "exhaust", Some(fus_i), O, None);

    // ---------------- spinner + propeller
    let hub = p(sp.fus[2][0] + 0.06, 0.0, axis_z);
    let (spin_c, spin_tip, blade_tip) = match fac {
        Faction::Blue => (rgb(210, 212, 208), NAVY, YELLOW),
        Faction::Red => (RED, RED, rgb(180, 150, 60)),
    };
    let sr = cowl_r * 0.46;
    asm.add(spinner(hub, sr, sp.spinner_len, spin_c, spin_tip, 10), "spinner", Some(fus_i), hub, Some(X));
    asm.add(propeller(hub + X * 0.12, 3, sp.prop_r, PROP_BLACK, blade_tip), "propeller", Some(fus_i), hub, Some(X));

    // ---------------- points
    asm.point("gun_0", guns[0]);
    asm.point("gun_1", guns[1]);
    asm.point("gun_2", guns[2]);
    asm.point("gun_3", guns[3]);
    asm.point("prop_hub", hub + X * 0.12);
    asm.point("exhaust_l", ex_pts[0]);
    asm.point("exhaust_r", ex_pts[1]);
    let tip = *sp.wing.last().unwrap();
    let tipk = key_at(sp.wing, tip.y - 0.05);
    asm.point("wingtip_l", p(tipk.xle - 0.5 * tipk.c, tip.y, tipk.z));
    asm.point("wingtip_r", p(tipk.xle - 0.5 * tipk.c, -tip.y, tipk.z));
    asm.point("smoke", p(cowl_end[0] + 0.2, 0.0, axis_z));
    asm.point("cockpit", p(head.x + 0.05, 0.0, head.z + 0.05));
    if fac == Faction::Blue {
        let rk = fus_at(sp.fus, 0.2);
        asm.point("bomb_rack", p(0.1, 0.0, rk[4] - rk[3] - 0.24));
    }
    asm.finish(sp.name)
}

const PLAYER_FUS: [[f32; 5]; 19] = [
    [3.22, 0.50, 0.50, 0.50, 0.05],
    [3.40, 0.545, 0.545, 0.545, 0.05],
    [3.46, 0.60, 0.60, 0.60, 0.05],
    [3.40, 0.655, 0.655, 0.655, 0.05],
    [3.15, 0.675, 0.675, 0.675, 0.05],
    [2.62, 0.675, 0.675, 0.675, 0.05],
    [2.50, 0.64, 0.655, 0.66, 0.04],
    [1.60, 0.60, 0.62, 0.68, 0.02],
    [0.95, 0.57, 0.58, 0.70, 0.0],
    [0.00, 0.55, 0.56, 0.70, 0.0],
    [-1.75, 0.46, 0.50, 0.60, 0.02],
    [-2.65, 0.385, 0.455, 0.50, 0.06],
    [-2.75, 0.375, 0.45, 0.49, 0.065],
    [-3.15, 0.335, 0.425, 0.45, 0.08],
    [-3.25, 0.325, 0.42, 0.44, 0.085],
    [-4.10, 0.22, 0.36, 0.30, 0.14],
    [-4.70, 0.15, 0.31, 0.19, 0.19],
    [-4.98, 0.09, 0.26, 0.12, 0.22],
    [-5.06, 0.05, 0.20, 0.07, 0.23],
];

const PLAYER_WING: [Key; 6] = [
    Key { y: 0.0, xle: 1.15, c: 2.35, z: -0.42, t: 0.16 },
    Key { y: 1.5, xle: 1.10, c: 2.25, z: -0.42, t: 0.15 },
    Key { y: 3.0, xle: 0.97, c: 1.90, z: -0.262, t: 0.13 },
    Key { y: 5.0, xle: 0.74, c: 1.30, z: -0.052, t: 0.10 },
    Key { y: 5.35, xle: 0.64, c: 1.08, z: -0.015, t: 0.09 },
    Key { y: 5.5, xle: 0.50, c: 0.78, z: 0.0, t: 0.08 },
];

const PLAYER_STAB: [TKey; 7] = [
    (0.0, -4.25, -4.98),
    (0.12, -4.26, -5.02),
    (0.45, -4.29, -5.30),
    (1.2, -4.38, -5.30),
    (1.75, -4.50, -5.22),
    (2.05, -4.64, -5.08),
    (2.18, -4.80, -4.97),
];

const PLAYER_FIN: [TKey; 5] =
    [(0.25, -4.05, -5.06), (0.55, -4.38, -5.06), (1.0, -4.62, -5.06), (1.45, -4.80, -5.06), (1.66, -4.95, -5.06)];

const PLAYER_RUDDER: [TKey; 6] = [
    (-0.02, -5.06, -5.40),
    (0.30, -5.06, -5.58),
    (0.90, -5.06, -5.62),
    (1.40, -5.06, -5.52),
    (1.64, -5.04, -5.36),
    (1.76, -5.0, -5.16),
];

/// 蓝方 single-engine carrier fighter (player): ~11 m span, ~9.5 m long.
pub fn player_fighter() -> Model {
    fighter(&FighterSpec {
        name: "player_fighter",
        faction: Faction::Blue,
        fus: &PLAYER_FUS,
        cowl: (3.46, 0.675, 0.05),
        wing: &PLAYER_WING,
        ail: [3.0, 5.0, 0.72],
        guns_y: [2.25, 2.65],
        stab: &PLAYER_STAB,
        stab_z: 0.26,
        stab_hinge: -4.92,
        elev_from: 0.12,
        fin: &PLAYER_FIN,
        rudder: &PLAYER_RUDDER,
        rudder_hinge: -5.06,
        canopy: Canopy {
            prof: &[
                (0.95, 0.44, 0.64),
                (0.42, 0.31, 1.02),
                (0.0, 0.33, 1.07),
                (-0.6, 0.33, 1.06),
                (-1.1, 0.29, 0.98),
                (-1.5, 0.20, 0.80),
                (-1.75, 0.09, 0.62),
            ],
            base_z: 0.54,
            arches: &[0.42, 0.04],
            spine: false,
        },
        prop_r: 1.6,
        spinner_len: 0.5,
        roundel_wing: (3.85, 0.46),
        roundel_fus: (-2.05, 0.08, 0.36),
    })
}

const ENEMY_FUS: [[f32; 5]; 16] = [
    [3.12, 0.44, 0.44, 0.44, 0.04],
    [3.28, 0.48, 0.48, 0.48, 0.04],
    [3.34, 0.53, 0.53, 0.53, 0.04],
    [3.28, 0.575, 0.575, 0.575, 0.04],
    [3.05, 0.59, 0.59, 0.59, 0.04],
    [2.55, 0.585, 0.585, 0.585, 0.04],
    [2.40, 0.55, 0.56, 0.58, 0.03],
    [1.40, 0.52, 0.54, 0.60, 0.02],
    [0.95, 0.50, 0.52, 0.60, 0.0],
    [-0.50, 0.47, 0.50, 0.58, 0.0],
    [-2.00, 0.40, 0.48, 0.50, 0.03],
    [-3.00, 0.31, 0.42, 0.42, 0.07],
    [-4.00, 0.21, 0.36, 0.30, 0.14],
    [-4.70, 0.13, 0.31, 0.19, 0.19],
    [-4.93, 0.08, 0.26, 0.11, 0.22],
    [-5.00, 0.045, 0.20, 0.06, 0.23],
];

const ENEMY_WING: [Key; 8] = [
    Key { y: 0.0, xle: 1.10, c: 2.25, z: -0.38, t: 0.15 },
    Key { y: 1.3, xle: 1.06, c: 2.15, z: -0.245, t: 0.14 },
    Key { y: 2.9, xle: 0.95, c: 1.86, z: -0.08, t: 0.12 },
    Key { y: 4.6, xle: 0.80, c: 1.44, z: 0.10, t: 0.10 },
    Key { y: 5.1, xle: 0.70, c: 1.18, z: 0.155, t: 0.09 },
    Key { y: 5.4, xle: 0.55, c: 0.86, z: 0.187, t: 0.085 },
    Key { y: 5.58, xle: 0.36, c: 0.48, z: 0.206, t: 0.08 },
    Key { y: 5.64, xle: 0.20, c: 0.16, z: 0.212, t: 0.07 },
];

const ENEMY_STAB: [TKey; 7] = [
    (0.0, -4.15, -4.92),
    (0.12, -4.16, -4.96),
    (0.45, -4.18, -5.25),
    (1.1, -4.26, -5.25),
    (1.6, -4.38, -5.18),
    (1.95, -4.55, -5.05),
    (2.08, -4.72, -4.93),
];

const ENEMY_FIN: [TKey; 6] = [
    (0.25, -3.90, -5.0),
    (0.55, -4.30, -5.0),
    (1.0, -4.55, -5.0),
    (1.4, -4.72, -5.0),
    (1.62, -4.88, -5.0),
    (1.70, -4.97, -5.0),
];

const ENEMY_RUDDER: [TKey; 6] = [
    (-0.02, -5.0, -5.35),
    (0.30, -5.0, -5.52),
    (0.90, -5.0, -5.56),
    (1.35, -5.0, -5.48),
    (1.60, -4.98, -5.33),
    (1.76, -4.96, -5.12),
];

/// 赤方 fighter: slimmer, rounded wingtips, long greenhouse canopy, splinter camo,
/// red cowling ring and spinner.
pub fn enemy_fighter() -> Model {
    fighter(&FighterSpec {
        name: "enemy_fighter",
        faction: Faction::Red,
        fus: &ENEMY_FUS,
        cowl: (3.34, 0.59, 0.04),
        wing: &ENEMY_WING,
        ail: [2.9, 4.6, 0.72],
        guns_y: [1.85, 2.25],
        stab: &ENEMY_STAB,
        stab_z: 0.25,
        stab_hinge: -4.85,
        elev_from: 0.12,
        fin: &ENEMY_FIN,
        rudder: &ENEMY_RUDDER,
        rudder_hinge: -5.0,
        canopy: Canopy {
            prof: &[
                (1.05, 0.40, 0.58),
                (0.70, 0.27, 0.92),
                (-0.20, 0.28, 0.95),
                (-1.20, 0.27, 0.94),
                (-1.90, 0.22, 0.84),
                (-2.25, 0.10, 0.62),
            ],
            base_z: 0.50,
            arches: &[0.70, 0.22, -0.35, -0.95, -1.55],
            spine: true,
        },
        prop_r: 1.5,
        spinner_len: 0.55,
        roundel_wing: (3.85, 0.45),
        roundel_fus: (-2.45, 0.1, 0.36),
    })
}

// ---------------------------------------------------------------------------
// Bomber

const BOMBER_WING: [Key; 8] = [
    Key { y: 0.0, xle: 1.85, c: 3.9, z: -0.35, t: 0.17 },
    Key { y: 1.0, xle: 1.82, c: 3.8, z: -0.35, t: 0.17 },
    Key { y: 3.6, xle: 1.62, c: 3.25, z: -0.168, t: 0.15 },
    Key { y: 6.5, xle: 1.30, c: 2.55, z: 0.035, t: 0.13 },
    Key { y: 9.0, xle: 0.95, c: 1.85, z: 0.21, t: 0.11 },
    Key { y: 9.7, xle: 0.75, c: 1.45, z: 0.26, t: 0.10 },
    Key { y: 10.0, xle: 0.45, c: 0.85, z: 0.28, t: 0.09 },
    Key { y: 10.1, xle: 0.20, c: 0.35, z: 0.29, t: 0.08 },
];

const BOMBER_FUS: [[f32; 5]; 10] = [
    [5.30, 0.60, 0.60, 0.66, -0.02],
    [4.80, 0.76, 0.80, 0.88, 0.0],
    [3.80, 0.86, 0.96, 0.98, 0.05],
    [2.00, 0.88, 1.0, 1.02, 0.05],
    [-0.50, 0.86, 0.98, 1.0, 0.05],
    [-2.50, 0.75, 0.92, 0.88, 0.10],
    [-4.50, 0.55, 0.80, 0.62, 0.20],
    [-6.00, 0.34, 0.62, 0.38, 0.30],
    [-6.45, 0.28, 0.54, 0.30, 0.32],
    [-6.60, 0.25, 0.48, 0.27, 0.32],
];

const BOMBER_STAB: [TKey; 6] =
    [(0.0, -4.9, -6.3), (0.35, -4.92, -6.62), (2.4, -5.15, -6.62), (3.1, -5.4, -6.48), (3.45, -5.7, -6.27), (3.58, -5.95, -6.10)];

const BOMBER_FIN: [TKey; 6] =
    [(0.5, -4.4, -6.55), (1.2, -5.2, -6.55), (2.2, -5.7, -6.55), (2.9, -6.08, -6.55), (3.15, -6.35, -6.55), (3.24, -6.5, -6.55)];

const BOMBER_RUDDER: [TKey; 5] =
    [(0.80, -6.55, -7.0), (1.5, -6.55, -7.22), (2.4, -6.55, -7.18), (2.95, -6.55, -7.0), (3.22, -6.52, -6.78)];

/// 赤方 twin-engine medium bomber: ~20 m span, glazed nose, dorsal turret, tail gun.
pub fn enemy_bomber() -> Model {
    let fac = Faction::Red;
    let wear = 0.06;
    let mut asm = Asm::new();
    let lower = lower_col(fac);

    // ---------------- fuselage
    let mut fus = Mb::new(wear);
    let rings: Vec<Vec<P>> = BOMBER_FUS.iter().map(|r| ring_fus(r[0], r[1], r[2], r[3], r[4], 16, 2.4)).collect();
    let fcol = |v: P, _: P, ct: P| -> C {
        if ct.x > 3.0 && ct.x < 4.95 && ct.z > 0.75 && ct.y.abs() < 0.55 {
            return COCKPIT;
        }
        mixc(lower, upper_col(fac, ct), smooth(-0.35, -0.1, v.z))
    };
    loft(&mut fus, &rings, true, true, true, &fcol);
    let shell = fus.clone();
    // tail surfaces
    let tcol = |_: P, n: P, ct: P| if n.z < -0.3 { lower } else { upper_col(fac, ct) };
    let mut ys: Vec<f32> = BOMBER_STAB.iter().rev().map(|k| -k.0).filter(|&y| y < 0.0).collect();
    ys.extend(BOMBER_STAB.iter().map(|k| k.0));
    let sts: Vec<St> = ys.iter().map(|&s| tail_st(&BOMBER_STAB, s, 0.55, 0.11, -6.05, true)).collect();
    foil_loft(&mut fus, &sts, 4, false, 0.0, &tcol);
    let fincol = |_: P, _: P, ct: P| upper_col(fac, ct);
    let sts: Vec<St> = BOMBER_FIN.iter().map(|k| tail_st(&BOMBER_FIN, k.0, 0.0, 0.12, -6.55, true)).collect();
    foil_loft(&mut fus, &sts, 4, true, 0.0, &fincol);
    // turret ring
    let ring_a: Vec<P> = ring_axis(p(0.2, 0.0, 0.95), Z, 0.56, 12);
    let ring_b: Vec<P> = ring_axis(p(0.2, 0.0, 1.12), Z, 0.56, 12);
    loft(&mut fus, &[ring_a, ring_b], true, false, true, &|_, _, ct| upper_col(fac, ct));
    // bomb bay outline on the belly, roundels
    let mut bay = Vec::new();
    let (bx0, bx1, by) = (-1.6, 1.9, 0.42);
    let dark = rgb(40, 40, 38);
    for k in 0..4 {
        let (a, b) = (lerpf(bx0, bx1, k as f32 / 4.0), lerpf(bx0, bx1, (k + 1) as f32 / 4.0));
        d_line(&mut bay, [a, -by], [b, -by], 0.03, dark);
        d_line(&mut bay, [a, by], [b, by], 0.03, dark);
        d_line(&mut bay, [a, 0.0], [b, 0.0], 0.022, dark);
    }
    d_line(&mut bay, [bx0, -by], [bx0, by], 0.03, dark);
    d_line(&mut bay, [bx1, -by], [bx1, by], 0.03, dark);
    decal(&mut fus, &shell, p(0.0, 0.0, 0.0), -Z, X, &bay, 0.03);
    for side in [1.0f32, -1.0] {
        put_roundel(&mut fus, &shell, fac, p(-3.3, 0.0, 0.2), Y * side, X, 0.55, 0.026);
    }
    let fus_i = asm.add(fus, "fuselage", None, O, None);

    // ---------------- wing + nacelles
    let wcol = |_: P, n: P, ct: P| if n.z < -0.25 { lower } else { upper_col(fac, ct) };
    let (mut wing, [ail_l, ail_r]) = build_wing(&BOMBER_WING, [6.0, 9.4, 0.72], 7, 0.025, wear, &wcol);
    let wshell = wing.clone();
    for side in [1.0f32, -1.0] {
        let k = key_at(&BOMBER_WING, 7.6);
        let c = p(k.xle - 0.34 * k.c, side * 7.6, k.z);
        put_roundel(&mut wing, &wshell, fac, c, Z, X, 0.68, 0.014);
        put_roundel(&mut wing, &wshell, fac, c, -Z, X, 0.62, 0.014);
    }
    let ny = 3.6;
    let nz = -0.12;
    let nac: [[f32; 5]; 10] = [
        [3.42, 0.48, 0.48, 0.48, nz],
        [3.56, 0.52, 0.52, 0.52, nz],
        [3.62, 0.57, 0.57, 0.57, nz],
        [3.56, 0.62, 0.62, 0.62, nz],
        [3.30, 0.64, 0.64, 0.64, nz],
        [2.70, 0.64, 0.64, 0.64, nz],
        [2.55, 0.56, 0.58, 0.62, nz],
        [-1.2, 0.40, 0.40, 0.54, nz - 0.04],
        [-2.0, 0.22, 0.22, 0.30, nz],
        [-2.3, 0.07, 0.07, 0.08, nz + 0.02],
    ];
    let mut ex = Mb::new(0.05);
    let mut ex_pts = [O; 2];
    for (si, side) in [1.0f32, -1.0].into_iter().enumerate() {
        let yc = side * ny;
        let rings: Vec<Vec<P>> = nac
            .iter()
            .map(|r| ring_fus(r[0], r[1], r[2], r[3], r[4], 12, 2.2).into_iter().map(|v| v + p(0.0, yc, 0.0)).collect())
            .collect();
        loft(&mut wing, &rings, true, false, true, &|v: P, _: P, ct: P| {
            let rad = ((ct.y - yc).powi(2) + (ct.z - nz).powi(2)).sqrt();
            if ct.x > 3.35 && rad < 0.53 {
                ENGINE
            } else if ct.x > 2.69 {
                RED
            } else {
                mixc(lower, upper_col(fac, ct), smooth(-0.45, -0.2, v.z))
            }
        });
        engine_face(&mut wing, p(3.44, yc, nz), 0.47, 6);
        // exhaust stacks on the outboard side
        for i in 0..2 {
            let x = 2.45 - i as f32 * 0.2;
            let c = p(x, yc + side * 0.60, nz - 0.12);
            obox(&mut ex, c, p(0.08, 0.0, -0.01), p(0.0, 0.05, 0.0) * side, p(0.0, 0.0, 0.055), &|_, _, _| EXHAUST);
            ex_pts[si] = c + p(-0.1, side * 0.05, 0.0);
        }
    }
    let wing_i = asm.add(wing, "wing", Some(fus_i), O, None);
    asm.add(ail_l.mb, "aileron_l", Some(wing_i), ail_l.pivot, Some(ail_l.axis));
    asm.add(ail_r.mb, "aileron_r", Some(wing_i), ail_r.pivot, Some(ail_r.axis));

    // ---------------- elevator, rudder
    let mut el = Mb::new(wear);
    for side in [1.0f32, -1.0] {
        let ys: Vec<f32> = BOMBER_STAB.iter().map(|k| k.0).filter(|&y| y >= 0.35).collect();
        let sts: Vec<St> = ys.iter().map(|&y| tail_st(&BOMBER_STAB, side * y, 0.55, 0.11, -6.05, false)).collect();
        foil_loft(&mut el, &sts, 4, false, 0.0, &tcol);
    }
    asm.add(el, "elevator", Some(fus_i), p(-6.05, 0.0, 0.55), Some(-Y));
    let mut ru = Mb::new(wear);
    let sts: Vec<St> = BOMBER_RUDDER.iter().map(|k| tail_st(&BOMBER_RUDDER, k.0, 0.0, 0.12, -6.55, false)).collect();
    foil_loft(&mut ru, &sts, 4, true, 0.0, &fincol);
    asm.add(ru, "rudder", Some(fus_i), p(-6.55, 0.0, BOMBER_RUDDER[0].0), Some(-Z));

    // ---------------- glass: nose, cockpit, tail gun position (+ frames)
    let mut cn = Mb::new(0.0);
    let frame = rgb(60, 70, 50);
    let nose: [[f32; 5]; 6] = [
        [5.25, 0.61, 0.61, 0.67, -0.02],
        [5.90, 0.55, 0.53, 0.60, -0.04],
        [6.50, 0.44, 0.40, 0.47, -0.07],
        [6.95, 0.30, 0.26, 0.32, -0.09],
        [7.22, 0.14, 0.12, 0.15, -0.10],
        [7.30, 0.02, 0.02, 0.02, -0.10],
    ];
    let nrings: Vec<Vec<P>> = nose.iter().map(|r| ring_fus(r[0], r[1], r[2], r[3], r[4], 12, 2.2)).collect();
    loft(&mut cn, &nrings, true, false, false, &|_, _, _| GLASS);
    for r in &nose[1..3] {
        let a = ring_fus(r[0] + 0.03, r[1] * 1.02 + 0.004, r[2] * 1.02 + 0.004, r[3] * 1.02 + 0.004, r[4], 12, 2.2);
        let b = ring_fus(r[0] - 0.03, r[1] * 1.02 + 0.004, r[2] * 1.02 + 0.004, r[3] * 1.02 + 0.004, r[4], 12, 2.2);
        loft(&mut cn, &[a, b], true, false, false, &|_, _, _| frame);
    }
    // nose gun
    tube(&mut cn, p(7.0, 0.0, -0.12), p(7.75, 0.0, -0.12), 0.035, 5, GUNMETAL, false, true);
    // cockpit canopy
    let cprof: [(f32, f32, f32); 5] = [(5.0, 0.55, 0.80), (4.55, 0.50, 1.30), (3.9, 0.50, 1.40), (3.2, 0.46, 1.36), (2.75, 0.30, 1.10)];
    let base_z = 0.78;
    let cring = |x: f32, w: f32, zt: f32, k: f32| -> Vec<P> {
        (0..9)
            .map(|i| {
                let a = PI * i as f32 / 8.0;
                let (s, c) = a.sin_cos();
                p(x, w * k * c, base_z + (zt - base_z) * k * s.powf(0.7))
            })
            .collect()
    };
    let crings: Vec<Vec<P>> = cprof.iter().map(|&(x, w, z)| cring(x, w, z, 1.0)).collect();
    loft(&mut cn, &crings, false, false, true, &|_, _, _| GLASS);
    for &(x, w, z) in &cprof[1..3] {
        let a = cring(x + 0.035, w, z, 1.02);
        let b = cring(x - 0.035, w, z, 1.02);
        loft(&mut cn, &[a, b], false, false, false, &|_, _, _| frame);
    }
    // tail gun glazing
    let tail: [[f32; 5]; 4] =
        [[-6.55, 0.26, 0.40, 0.28, 0.32], [-6.95, 0.24, 0.30, 0.25, 0.30], [-7.30, 0.14, 0.16, 0.14, 0.28], [-7.42, 0.03, 0.03, 0.03, 0.27]];
    let trings: Vec<Vec<P>> = tail.iter().map(|r| ring_fus(r[0], r[1], r[2], r[3], r[4], 12, 2.2)).collect();
    loft(&mut cn, &trings, true, false, false, &|_, _, _| GLASS);
    let a = ring_fus(-6.92, 0.25, 0.31, 0.26, 0.30, 12, 2.2);
    let b = ring_fus(-6.98, 0.25, 0.31, 0.26, 0.30, 12, 2.2);
    loft(&mut cn, &[a, b], true, false, false, &|_, _, _| frame);
    for s in [1.0f32, -1.0] {
        tube(&mut cn, p(-7.0, 0.06 * s, 0.24), p(-7.85, 0.06 * s, 0.22), 0.03, 5, GUNMETAL, false, true);
    }
    asm.add(cn, "canopy", Some(fus_i), O, None);

    // ---------------- dorsal turret (rotates about +Z)
    let tc = p(0.2, 0.0, 1.12);
    let mut tu = Mb::new(0.0);
    let dome: Vec<Vec<P>> = (0..=4)
        .map(|i| {
            let phi = (PI * 0.5) * i as f32 / 4.0;
            let r = 0.52 * phi.cos();
            let z = tc.z + 0.48 * phi.sin();
            ring_axis(p(tc.x, 0.0, z), Z, r.max(1e-3), 12)
        })
        .collect();
    loft(&mut tu, &dome, true, false, false, &|_, _, _| GLASS);
    let d0 = ring_axis(p(tc.x, 0.0, tc.z + 0.22), Z, 0.535, 12);
    let d1 = ring_axis(p(tc.x, 0.0, tc.z + 0.28), Z, 0.505, 12);
    loft(&mut tu, &[d0, d1], true, false, false, &|_, _, _| frame);
    for s in [1.0f32, -1.0] {
        tube(&mut tu, p(tc.x - 0.25, 0.1 * s, tc.z + 0.2), p(tc.x - 1.3, 0.1 * s, tc.z + 0.36), 0.03, 5, GUNMETAL, false, true);
    }
    asm.add(tu, "turret", Some(fus_i), tc, Some(Z));

    // ---------------- exhausts, spinners, propellers
    asm.add(ex, "exhaust", Some(fus_i), O, None);
    let hubs = [p(3.68, ny, nz), p(3.68, -ny, nz)];
    asm.add(spinner(hubs[0], 0.27, 0.5, RED, RED, 8), "spinner_l", Some(fus_i), hubs[0], Some(X));
    asm.add(spinner(hubs[1], 0.27, 0.5, RED, RED, 8), "spinner_r", Some(fus_i), hubs[1], Some(X));
    let tipc = rgb(180, 150, 60);
    asm.add(propeller(hubs[0] + X * 0.1, 3, 1.55, PROP_BLACK, tipc), "propeller_l", Some(fus_i), hubs[0], Some(X));
    asm.add(propeller(hubs[1] + X * 0.1, 3, 1.55, PROP_BLACK, tipc), "propeller_r", Some(fus_i), hubs[1], Some(X));

    // ---------------- points
    asm.point("prop_hub", hubs[0] + X * 0.1);
    asm.point("prop_hub_l", hubs[0] + X * 0.1);
    asm.point("prop_hub_r", hubs[1] + X * 0.1);
    asm.point("exhaust_l", ex_pts[0]);
    asm.point("exhaust_r", ex_pts[1]);
    asm.point("smoke", p(2.6, ny, nz));
    asm.point("smoke_l", p(2.6, ny, nz));
    asm.point("smoke_r", p(2.6, -ny, nz));
    let tk = key_at(&BOMBER_WING, 10.0);
    asm.point("wingtip_l", p(tk.xle - 0.5 * tk.c, 10.05, tk.z));
    asm.point("wingtip_r", p(tk.xle - 0.5 * tk.c, -10.05, tk.z));
    asm.point("turret_top", tc + Z * 0.3);
    asm.point("turret_tail", p(-7.1, 0.0, 0.26));
    asm.point("bomb_bay", p(0.15, 0.0, -0.9));
    asm.point("nose_gun", p(7.75, 0.0, -0.12));
    asm.finish("enemy_bomber")
}

// ---------------------------------------------------------------------------
// Ships

/// Hull station: x, waterline half-beam, top half-beam, top z, keel z, bow rake.
#[derive(Clone, Copy)]
struct HSt {
    x: f32,
    bw: f32,
    bt: f32,
    zt: f32,
    keel: f32,
    rake: f32,
}

fn hull_ring(s: &HSt) -> Vec<P> {
    let HSt { x, bw, bt, zt, keel, rake } = *s;
    let port: [(f32, f32); 7] = [
        (bt, zt),
        (bw + (bt - bw) * 0.55, zt * 0.55),
        (bw + (bt - bw) * 0.06, 0.9),
        (bw, 0.0),
        (bw * 0.98, keel * 0.4),
        (bw * 0.86, keel * 0.85),
        (bw * 0.5, keel),
    ];
    let mut pts: Vec<(f32, f32)> = port.to_vec();
    pts.push((0.0, keel));
    for &(y, z) in port.iter().rev() {
        pts.push((-y, z));
    }
    pts.iter()
        .map(|&(y, z)| {
            let shift = rake * ((z - keel) / (zt - keel)).clamp(0.0, 1.0).powf(1.3);
            p(x + shift, y, z)
        })
        .collect()
}

fn hull(mb: &mut Mb, sts: &[HSt], side: C, deck: C) {
    let rings: Vec<Vec<P>> = sts.iter().map(hull_ring).collect();
    loft(mb, &rings, true, true, true, &|_, n, ct| {
        if n.z > 0.8 && ct.z > 1.5 {
            deck
        } else if ct.z < -0.02 {
            HULL_RED
        } else if ct.z < 0.88 {
            rgb(28, 28, 30)
        } else {
            side
        }
    });
}

/// Twin-barrel AA mount (base at origin `c`, facing yaw `yaw`).
fn aa_mount(c: P, yaw: f32, k: f32) -> Mb {
    let mut mb = Mb::new(0.04);
    let grey = rgb(104, 110, 114);
    let base = vec![ring_axis(c, Z, 1.35, 10), ring_axis(c + Z * 0.55, Z, 1.25, 10)];
    loft(&mut mb, &base, true, false, true, &|_, _, _| grey);
    let f = p(yaw.cos(), yaw.sin(), 0.0);
    let s = Z.cross(f);
    // shield: open-backed box with sloped front
    obox(&mut mb, c + Z * 1.05 + f * 0.1, f * 0.9, s * 1.05, Z * 0.5, &|_, _, _| grey);
    obox(&mut mb, c + Z * 1.0 - f * 0.65, f * 0.25, s * 0.45, Z * 0.35, &|_, _, _| rgb(90, 96, 100));
    let el = 30f32.to_radians();
    let dir = f * el.cos() + Z * el.sin();
    for k in [-1.0f32, 1.0] {
        let a = c + Z * 1.15 + s * (0.38 * k) + f * 0.6;
        cyl(&mut mb, a, a + dir * 3.4, 0.08, 6, rgb(60, 62, 66));
        cyl(&mut mb, a, a + dir * 0.6, 0.16, 6, rgb(80, 84, 88));
    }
    for v in mb.pos.iter_mut() {
        *v = c + (*v - c) * k;
    }
    mb
}

/// Single main-gun turret (destroyer).
fn gun_turret(c: P, yaw: f32) -> Mb {
    let mut mb = Mb::new(0.04);
    let grey = rgb(112, 118, 124);
    let f = p(yaw.cos(), yaw.sin(), 0.0);
    let s = Z.cross(f);
    let base = vec![ring_axis(c, Z, 1.6, 10), ring_axis(c + Z * 0.35, Z, 1.6, 10)];
    loft(&mut mb, &base, true, false, true, &|_, _, _| rgb(96, 100, 104));
    // gun house: tapered loft along f
    let sec = |x: f32, w: f32, h: f32| -> Vec<P> {
        let o = c + f * x + Z * 0.35;
        vec![o + s * w, o + s * w + Z * h, o - s * w + Z * h, o - s * w]
    };
    let rings = vec![sec(-1.9, 1.5, 1.9), sec(0.8, 1.5, 2.1), sec(1.9, 1.1, 1.5)];
    loft(&mut mb, &rings, true, true, true, &|_, _, _| grey);
    let a = c + f * 1.85 + Z * 1.25;
    cyl(&mut mb, a, a + f * 5.6 + Z * 0.25, 0.11, 6, rgb(70, 72, 76));
    cyl(&mut mb, a - f * 0.05, a + f * 0.9, 0.24, 6, rgb(86, 90, 94));
    mb
}

/// Low-poly parked aircraft silhouette (red faction), nose along `yaw`.
fn parked_plane(mb: &mut Mb, c: P, yaw: f32) {
    let f = p(yaw.cos(), yaw.sin(), 0.0);
    let s = Z.cross(f);
    let at = |x: f32, y: f32, z: f32| c + f * x + s * y + Z * z;
    let camo = |_: P, n: P, ct: P| if n.z < -0.3 { RED_LOWER } else if splinter(ct * 0.6) { GREEN } else { SAND };
    let prof: [(f32, f32, f32); 5] = [(4.0, 0.45, 1.7), (3.2, 0.62, 1.7), (0.0, 0.52, 1.75), (-3.0, 0.26, 1.85), (-5.0, 0.06, 2.0)];
    let rings: Vec<Vec<P>> = prof
        .iter()
        .map(|&(x, r, z)| (0..6).map(|k| at(x, r * (TAU * k as f32 / 6.0).sin(), z + r * (TAU * k as f32 / 6.0).cos())).collect())
        .collect();
    loft(mb, &rings, true, true, true, &|v, n, ct| if ct.x * f.x + ct.y * f.y > (c + f * 3.0).dot(f) { RED } else { camo(v, n, ct) });
    // wings, tail, canopy
    let wing = [at(1.2, 0.0, 1.35), at(1.0, 5.5, 1.75), at(0.4, 5.5, 1.75), at(-1.0, 0.0, 1.35)];
    let wr = [wing[0], wing[1].my_about(c, s), wing[2].my_about(c, s), wing[3]];
    for w in [wing, wr] {
        mb.quad_out(w[0], w[1], w[2], w[3], Z, &camo);
        mb.quad_out(w[0] - Z * 0.08, w[1] - Z * 0.04, w[2] - Z * 0.04, w[3] - Z * 0.08, -Z, &camo);
    }
    let st = [at(-4.1, 0.0, 2.0), at(-4.3, 2.0, 2.0), at(-4.8, 2.0, 2.0), at(-5.0, 0.0, 2.0)];
    let sr = [st[0], st[1].my_about(c, s), st[2].my_about(c, s), st[3]];
    for w in [st, sr] {
        mb.quad_out(w[0], w[1], w[2], w[3], Z, &camo);
        mb.quad_out(w[0], w[1], w[2], w[3], -Z, &camo);
    }
    let fin = [at(-3.9, 0.0, 2.1), at(-4.7, 0.0, 3.6), at(-5.2, 0.0, 3.6), at(-5.2, 0.0, 2.0)];
    mb.quad_out(fin[0], fin[1], fin[2], fin[3], s, &camo);
    mb.quad_out(fin[0], fin[1], fin[2], fin[3], -s, &camo);
    ellipsoid(mb, at(-0.3, 0.0, 2.2), p(1.2, 0.35, 0.3), 3, 6, &|_, _, _| rgb(50, 66, 80));
}

impl P {
    /// Mirror across the vertical plane through `c` spanned by the forward axis
    /// (normal `s`).
    fn my_about(self, c: P, s: P) -> P {
        let d = (self - c).dot(s);
        self - s * (2.0 * d)
    }
}

fn carrier_deck_hw(x: f32) -> f32 {
    if x < 96.0 {
        15.0
    } else {
        15.0 - 8.0 * ((x - 96.0) / 35.0).clamp(0.0, 1.0).powf(1.6)
    }
}

const DECK_TOP: f32 = 17.0;

fn carrier_deck_col(cx: f32, cy: f32, strip: usize) -> C {
    let wood = {
        let h = hash2(strip as f32, ((cx + strip as f32 * 2.3) / 9.0).floor());
        let base = rgb(164, 124, 76);
        scalec(base, 0.9 + 0.17 * h)
    };
    let ay = cy.abs();
    let in_rect = |x0: f32, x1: f32, y0: f32, y1: f32| cx > x0 && cx < x1 && cy > y0 && cy < y1;
    // elevators with yellow outline
    for (x0, x1) in [(30.0, 44.0), (-62.0, -48.0)] {
        if in_rect(x0, x1, -7.0, 7.0) {
            if in_rect(x0 + 0.4, x1 - 0.4, -6.6, 6.6) {
                return scalec(rgb(128, 102, 70), 0.95 + 0.06 * hash2(strip as f32, 3.0));
            }
            return rgb(214, 172, 44);
        }
    }
    if !(-117.0..=125.0).contains(&cx) {
        let k = ((cy + 15.0) / 2.0).floor() as i32;
        return if k % 2 == 0 { WHITE } else { rgb(40, 40, 42) };
    }
    if ay > 13.6 && ay < 14.0 {
        return WHITE;
    }
    if in_rect(70.0, 131.0, 6.35, 6.65) {
        return rgb(58, 60, 62);
    }
    if in_rect(66.0, 67.5, 4.8, 8.2) {
        return YELLOW;
    }
    if cx > -104.0 && cx < -102.5 && ay < 13.6 {
        return YELLOW;
    }
    if cx > -80.0 && cx < -78.0 && ay > 2.5 && ay < 8.5 {
        return WHITE;
    }
    if ay < 0.35 && cx > -100.0 && cx < 120.0 && !(cx > 80.0 && cx < 96.0) {
        let m = (cx + 100.0).rem_euclid(12.0);
        if m < 6.0 {
            return WHITE;
        }
    }
    wood
}

/// 赤方 fleet carrier: ~250 m long, 30 m flight deck, starboard island.
pub fn carrier() -> Model {
    let mut asm = Asm::new();
    let side = HULL_GREY;

    // ---------------- hull
    let mut hm = Mb::new(0.04);
    let sts = [
        HSt { x: -116.0, bw: 8.5, bt: 12.0, zt: 10.0, keel: -2.0, rake: 0.0 },
        HSt { x: -110.0, bw: 10.5, bt: 12.8, zt: 10.0, keel: -4.5, rake: 0.0 },
        HSt { x: -95.0, bw: 12.2, bt: 13.6, zt: 10.0, keel: -7.0, rake: 0.0 },
        HSt { x: -70.0, bw: 13.0, bt: 14.0, zt: 10.0, keel: -8.0, rake: 0.0 },
        HSt { x: 40.0, bw: 13.0, bt: 14.0, zt: 10.0, keel: -8.0, rake: 0.0 },
        HSt { x: 75.0, bw: 12.2, bt: 13.8, zt: 10.5, keel: -8.0, rake: 0.0 },
        HSt { x: 98.0, bw: 9.5, bt: 12.8, zt: 12.0, keel: -7.8, rake: 1.0 },
        HSt { x: 105.0, bw: 7.7, bt: 11.9, zt: 13.0, keel: -7.6, rake: 1.9 },
        HSt { x: 112.0, bw: 5.6, bt: 10.8, zt: 14.0, keel: -7.2, rake: 3.0 },
        HSt { x: 116.5, bw: 4.0, bt: 9.6, zt: 14.9, keel: -6.7, rake: 4.0 },
        HSt { x: 120.0, bw: 2.4, bt: 8.2, zt: 15.6, keel: -6.0, rake: 5.0 },
        HSt { x: 124.0, bw: 0.5, bt: 5.0, zt: 16.2, keel: -4.5, rake: 6.5 },
        HSt { x: 125.5, bw: 0.02, bt: 1.2, zt: 16.4, keel: -2.5, rake: 7.5 },
    ];
    hull(&mut hm, &sts, side, STEEL_DECK);

    // hangar walls with recessed openings
    let hw = 12.4;
    let (hz0, hz1) = (10.0, 16.25);
    let (hx0, hx1) = (-104.0, 100.0);
    let wall = rgb(124, 130, 135);
    let dark = rgb(34, 36, 40);
    let openings: [(f32, f32); 6] = [(-92.0, -78.0), (-66.0, -52.0), (-40.0, -26.0), (-10.0, 2.0), (46.0, 60.0), (70.0, 84.0)];
    for s in [1.0f32, -1.0] {
        let mut x = hx0;
        let out = Y * s;
        let wq = |mb: &mut Mb, x0: f32, x1: f32, z0: f32, z1: f32, y: f32, c: C| {
            mb.quad_out(p(x0, y, z0), p(x1, y, z0), p(x1, y, z1), p(x0, y, z1), out, &|_, _, _| c);
        };
        for &(o0, o1) in &openings {
            wq(&mut hm, x, o0, hz0, hz1, s * hw, wall);
            wq(&mut hm, o0, o1, hz0, 11.4, s * hw, wall);
            wq(&mut hm, o0, o1, 15.2, hz1, s * hw, wall);
            wq(&mut hm, o0, o1, 11.4, 15.2, s * (hw - 1.2), dark);
            // jambs, sill, lintel
            hm.quad_out(p(o0, s * hw, 11.4), p(o0, s * (hw - 1.2), 11.4), p(o0, s * (hw - 1.2), 15.2), p(o0, s * hw, 15.2), X, &|_, _, _| wall);
            hm.quad_out(p(o1, s * hw, 11.4), p(o1, s * (hw - 1.2), 11.4), p(o1, s * (hw - 1.2), 15.2), p(o1, s * hw, 15.2), -X, &|_, _, _| wall);
            hm.quad_out(p(o0, s * hw, 11.4), p(o1, s * hw, 11.4), p(o1, s * (hw - 1.2), 11.4), p(o0, s * (hw - 1.2), 11.4), Z, &|_, _, _| wall);
            hm.quad_out(p(o0, s * hw, 15.2), p(o1, s * hw, 15.2), p(o1, s * (hw - 1.2), 15.2), p(o0, s * (hw - 1.2), 15.2), -Z, &|_, _, _| dark);
            x = o1;
        }
        wq(&mut hm, x, hx1, hz0, hz1, s * hw, wall);
    }
    for (x, out) in [(hx0, -X), (hx1, X)] {
        hm.quad_out(p(x, -hw, hz0), p(x, hw, hz0), p(x, hw, hz1), p(x, -hw, hz1), out, &|_, _, _| wall);
    }
    // quarterdeck pillars under the stern overhang
    for y in [-9.0f32, 0.0, 9.0] {
        abox(&mut hm, p(-118.0, y - 0.35, 9.5), p(-117.3, y + 0.35, 16.3), rgb(96, 100, 104));
    }
    // AA sponsons
    let aa_pos: [(f32, f32, f32); 8] = [
        (92.0, 1.0, 0.7),
        (40.0, 1.0, 1.2),
        (-40.0, 1.0, 1.9),
        (-92.0, 1.0, 2.4),
        (92.0, -1.0, -0.7),
        (50.0, -1.0, -1.2),
        (-40.0, -1.0, -1.9),
        (-92.0, -1.0, -2.4),
    ];
    for &(x, s, _) in &aa_pos {
        let hb = sts.iter().rev().find(|st| st.x <= x).map(|st| st.bt).unwrap_or(13.0).min(14.0);
        abox(&mut hm, p(x - 2.8, (s * (hb - 1.0)).min(s * 18.6), 14.6), p(x + 2.8, (s * (hb - 1.0)).max(s * 18.6), 15.4), rgb(100, 106, 110));
        let lo = p(x - 1.6, if s > 0.0 { hb - 1.0 } else { -17.5 }, 12.0);
        let hi = p(x + 1.6, if s > 0.0 { 17.5 } else { -(hb - 1.0) }, 14.6);
        abox(&mut hm, lo, hi, rgb(96, 102, 106));
    }
    let hull_i = asm.add(hm, "hull", None, O, None);

    // ---------------- flight deck
    let mut dm = Mb::new(0.03);
    let (dx0, dx1) = (-121.0f32, 131.0f32);
    let mut xs: Vec<f32> = Vec::new();
    let mut x = dx0;
    while x < dx1 {
        xs.push(x);
        x += 3.0;
    }
    for v in [
        -117.0, -104.0, -102.5, -80.0, -78.0, -62.0, -61.6, -48.4, -48.0, 30.0, 30.4, 43.6, 44.0, 66.0, 67.5, 70.0, 80.0, 96.0, 125.0,
    ] {
        xs.push(v);
    }
    for k in 0..21 {
        xs.push(-100.0 + 12.0 * k as f32);
        xs.push(-94.0 + 12.0 * k as f32);
    }
    xs.push(dx1);
    xs.retain(|&v| (dx0..=dx1).contains(&v));
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    let mut ys: Vec<f32> = (0..=30).map(|k| -15.0 + k as f32).collect();
    for v in [-14.0, -13.6, 13.6, 14.0, -0.35, 0.35, 6.35, 6.65, 4.8, 8.2, -7.0, -6.6, 6.6, 7.0, 2.5, -2.5, 8.5, -8.5] {
        ys.push(v);
    }
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    for j in 0..ys.len() - 1 {
        let (y0, y1) = (ys[j], ys[j + 1]);
        let strip = ((y0 + y1) * 0.5 + 15.0).floor() as usize;
        let mut i = 0;
        while i < xs.len() - 1 {
            let cy = (y0 + y1) * 0.5;
            let col = carrier_deck_col((xs[i] + xs[i + 1]) * 0.5, cy, strip);
            let mut k = i + 1;
            while k < xs.len() - 1 && xs[k] < 95.0 && carrier_deck_col((xs[k] + xs[k + 1]) * 0.5, cy, strip) == col {
                k += 1;
            }
            let (xa, xb) = (xs[i], xs[k]);
            let (ha, hb) = (carrier_deck_hw(xa), carrier_deck_hw(xb));
            let ca = (y0.clamp(-ha, ha), y1.clamp(-ha, ha));
            let cb = (y0.clamp(-hb, hb), y1.clamp(-hb, hb));
            if ca.1 - ca.0 > 1e-3 || cb.1 - cb.0 > 1e-3 {
                let q = [p(xa, ca.0, DECK_TOP), p(xb, cb.0, DECK_TOP), p(xb, cb.1, DECK_TOP), p(xa, ca.1, DECK_TOP)];
                dm.quad_out(q[0], q[1], q[2], q[3], Z, &|_, _, _| col);
            }
            i = k;
        }
    }
    // deck edge + underside
    let mut outline: Vec<f32> = vec![dx0, -110.0, -60.0, 0.0, 60.0, 96.0];
    for k in 1..=8 {
        outline.push(96.0 + 35.0 * k as f32 / 8.0);
    }
    let edge = rgb(84, 88, 92);
    let dz = DECK_TOP - 0.8;
    for w in outline.windows(2) {
        let (xa, xb) = (w[0], w[1]);
        let (ha, hb) = (carrier_deck_hw(xa), carrier_deck_hw(xb));
        for s in [1.0f32, -1.0] {
            dm.quad_out(p(xa, s * ha, dz), p(xb, s * hb, dz), p(xb, s * hb, DECK_TOP), p(xa, s * ha, DECK_TOP), Y * s, &|_, _, _| edge);
        }
        dm.quad_out(p(xa, -ha, dz), p(xb, -hb, dz), p(xb, hb, dz), p(xa, ha, dz), -Z, &|_, _, _| rgb(70, 72, 76));
    }
    for (x, out) in [(dx0, -X), (dx1, X)] {
        let h = carrier_deck_hw(x);
        dm.quad_out(p(x, -h, dz), p(x, h, dz), p(x, h, DECK_TOP), p(x, -h, DECK_TOP), out, &|_, _, _| edge);
    }
    // painted faction roundel near the bow (raised slightly above the planks)
    let (base, top) = roundel(Faction::Red, 5.5);
    let rc = p(88.0, 0.0, DECK_TOP);
    for (layer, dzr) in [(&base, 0.06f32), (&top, 0.12)] {
        for (t, col) in layer.iter() {
            let v = |a: [f32; 2]| rc + p(a[0], a[1], dzr);
            let (a, b, c) = (v(t[0]), v(t[1]), v(t[2]));
            if (b - a).cross(c - a).z >= 0.0 {
                dm.tri(a, b, c, *col);
            } else {
                dm.tri(a, c, b, *col);
            }
        }
    }
    // parked aircraft spotted aft
    for &(x, y) in &[(-96.0f32, 6.5f32), (-96.0, -6.5), (-109.0, 0.0), (-84.0, 0.0)] {
        parked_plane(&mut dm, p(x, y, DECK_TOP), 0.0);
    }
    let deck_i = asm.add(dm, "flight_deck", Some(hull_i), O, None);
    let _ = deck_i;

    // ---------------- island (starboard)
    let mut im = Mb::new(0.04);
    let ig = rgb(120, 126, 131);
    let glass = rgb(28, 40, 50);
    abox(&mut im, p(0.0, -16.9, DECK_TOP), p(40.0, -12.2, 24.0), ig);
    abox(&mut im, p(10.0, -16.5, 24.0), p(36.0, -12.6, 27.6), ig);
    // bridge with a band of windows, flag bridge above
    abox(&mut im, p(20.3, -16.15, 27.6), p(35.7, -12.95, 28.8), glass);
    abox(&mut im, p(20.0, -16.5, 28.8), p(36.0, -12.6, 29.4), ig);
    abox(&mut im, p(24.0, -16.0, 29.4), p(34.0, -13.1, 31.4), ig);
    abox(&mut im, p(24.2, -15.85, 30.2), p(33.8, -13.25, 30.9), glass);
    // bridge wings
    abox(&mut im, p(31.0, -18.4, 27.6), p(34.0, -11.6, 27.95), ig);
    // gun director / rangefinder
    cyl(&mut im, p(30.0, -14.55, 31.4), p(30.0, -14.55, 32.6), 1.1, 10, ig);
    cyl(&mut im, p(30.0, -16.8, 32.9), p(30.0, -12.3, 32.9), 0.3, 6, rgb(90, 96, 100));
    // searchlight platforms
    abox(&mut im, p(4.0, -17.6, 24.0), p(9.0, -12.0, 24.3), ig);
    // funnel: oval, leaning outboard, black cap
    let frings: Vec<Vec<P>> = (0..=4)
        .map(|i| {
            let t = i as f32 / 4.0;
            let z = lerpf(24.0, 37.0, t);
            let cy = lerpf(-14.6, -16.2, t);
            let (rx, ry) = (lerpf(5.0, 4.2, t), lerpf(2.4, 2.0, t));
            (0..12)
                .map(|k| {
                    let a = TAU * k as f32 / 12.0;
                    p(8.0 + rx * a.cos(), cy + ry * a.sin(), z)
                })
                .collect()
        })
        .collect();
    let mut frings = frings;
    let cap_ring: Vec<P> = frings[4].iter().map(|v| *v + Z * 1.4).collect();
    frings.push(cap_ring);
    loft(&mut im, &frings, true, false, true, &|_, n, ct| if ct.z > 36.6 || n.z > 0.9 { rgb(26, 26, 28) } else { ig });
    // tripod mast, yard, radar platform
    let mast_top = p(22.0, -14.5, 45.0);
    let mg = rgb(96, 100, 104);
    cyl(&mut im, p(22.0, -14.5, 27.6), mast_top, 0.3, 6, mg);
    cyl(&mut im, p(17.0, -12.8, 27.6), p(21.8, -14.4, 40.0), 0.22, 6, mg);
    cyl(&mut im, p(17.0, -16.2, 27.6), p(21.8, -14.6, 40.0), 0.22, 6, mg);
    cyl(&mut im, p(22.0, -19.0, 41.0), p(22.0, -10.0, 41.0), 0.13, 5, mg);
    abox(&mut im, p(20.4, -16.0, 42.6), p(23.6, -13.0, 42.9), mg);
    let island_i = asm.add(im, "island", Some(hull_i), O, None);

    // radar (rotates about +Z)
    let mut rm = Mb::new(0.0);
    cyl(&mut rm, mast_top, mast_top + Z * 0.8, 0.22, 6, rgb(80, 84, 88));
    let rc = mast_top + Z * 1.6;
    obox(&mut rm, rc, X * 0.12, Y * 2.2, Z * 0.95, &|_, _, _| rgb(64, 66, 70));
    for k in 0..5 {
        let yy = -1.8 + 0.9 * k as f32;
        abox(&mut rm, rc + p(0.1, yy - 0.05, -0.9), rc + p(0.4, yy + 0.05, 0.9), rgb(90, 94, 98));
    }
    asm.add(rm, "radar", Some(island_i), mast_top, Some(Z));

    // AA mounts
    const AA_NAMES: [&str; 8] = ["aa_0", "aa_1", "aa_2", "aa_3", "aa_4", "aa_5", "aa_6", "aa_7"];
    const AA_PARTS: [&str; 8] =
        ["aa_turret_0", "aa_turret_1", "aa_turret_2", "aa_turret_3", "aa_turret_4", "aa_turret_5", "aa_turret_6", "aa_turret_7"];
    for (i, &(x, s, yaw)) in aa_pos.iter().enumerate() {
        let c = p(x, s * 16.6, 15.4);
        asm.add(aa_mount(c, yaw, 1.35), AA_PARTS[i], Some(hull_i), c, Some(Z));
        asm.point(AA_NAMES[i], c + Z * 1.6);
    }

    asm.point("funnel", p(8.0, -16.2, 38.4));
    asm.point("catapult_start", p(68.0, 6.5, DECK_TOP));
    asm.point("catapult_end", p(129.0, 6.5, DECK_TOP));
    asm.point("deck_dir", p(1.0, 0.0, 0.0));
    asm.point("deck_center", p(0.0, 0.0, DECK_TOP));
    asm.point("bridge", p(28.0, -14.5, 28.2));
    asm.point("bow", p(131.0, 0.0, 0.0));
    asm.point("stern", p(-116.0, 0.0, 0.0));
    asm.finish("carrier")
}

/// 赤方 escort destroyer: ~110 m, two AA mounts, four single main guns.
pub fn destroyer() -> Model {
    let mut asm = Asm::new();
    let side = rgb(108, 114, 120);
    let mut hm = Mb::new(0.04);
    let sts = [
        HSt { x: -54.0, bw: 3.2, bt: 4.4, zt: 4.0, keel: -1.2, rake: 0.0 },
        HSt { x: -48.0, bw: 4.4, bt: 5.0, zt: 4.0, keel: -3.0, rake: 0.0 },
        HSt { x: -30.0, bw: 5.2, bt: 5.5, zt: 4.0, keel: -3.6, rake: 0.0 },
        HSt { x: 10.0, bw: 5.3, bt: 5.6, zt: 4.0, keel: -3.6, rake: 0.0 },
        HSt { x: 13.9, bw: 5.25, bt: 5.6, zt: 4.0, keel: -3.6, rake: 0.0 },
        HSt { x: 14.0, bw: 5.25, bt: 5.6, zt: 6.2, keel: -3.6, rake: 0.0 },
        HSt { x: 30.0, bw: 4.6, bt: 5.3, zt: 6.4, keel: -3.6, rake: 0.0 },
        HSt { x: 42.0, bw: 3.0, bt: 4.3, zt: 6.8, keel: -3.4, rake: 0.8 },
        HSt { x: 50.0, bw: 1.2, bt: 2.9, zt: 7.2, keel: -3.0, rake: 2.0 },
        HSt { x: 54.0, bw: 0.02, bt: 0.6, zt: 7.4, keel: -2.0, rake: 3.0 },
    ];
    hull(&mut hm, &sts, side, STEEL_DECK);
    let sg = rgb(118, 124, 130);
    // deckhouses
    abox(&mut hm, p(-30.0, -2.6, 3.9), p(14.5, 2.6, 6.2), sg);
    abox(&mut hm, p(14.0, -3.2, 6.1), p(24.0, 3.2, 8.6), sg);
    abox(&mut hm, p(17.0, -3.4, 8.6), p(23.5, 3.4, 10.6), sg);
    abox(&mut hm, p(17.2, -3.25, 10.6), p(23.3, 3.25, 11.4), rgb(30, 42, 52));
    abox(&mut hm, p(17.0, -3.4, 11.4), p(23.5, 3.4, 11.8), sg);
    cyl(&mut hm, p(19.5, 0.0, 11.8), p(19.5, 0.0, 12.9), 0.9, 10, sg);
    cyl(&mut hm, p(19.5, -2.2, 13.1), p(19.5, 2.2, 13.1), 0.22, 6, rgb(90, 96, 100));
    abox(&mut hm, p(24.5, -2.2, 6.1), p(29.5, 2.2, 7.6), sg); // B-gun platform
    abox(&mut hm, p(-38.5, -2.4, 3.9), p(-30.0, 2.4, 5.6), sg); // X-gun platform
    abox(&mut hm, p(-28.0, -3.7, 6.1), p(-21.0, 3.7, 7.2), sg); // AA platform
    // funnels (raked)
    for (fx, h) in [(4.0f32, 13.2f32), (-8.0, 12.6)] {
        let band = (h - 1.2 - 6.1) / (h - 6.1);
        let rings: Vec<Vec<P>> = [0.0, band * 0.5, band, 1.0]
            .iter()
            .map(|&t| {
                let z = lerpf(6.1, h, t);
                let cx = fx - 1.6 * t;
                (0..10)
                    .map(|k| {
                        let a = TAU * k as f32 / 10.0;
                        p(cx + 2.2 * a.cos(), 1.5 * a.sin(), z)
                    })
                    .collect()
            })
            .collect();
        loft(&mut hm, &rings, true, false, true, &|_, n, ct| if ct.z > h - 1.15 || n.z > 0.9 { rgb(26, 26, 28) } else { sg });
    }
    // torpedo tubes (quad mount)
    cyl(&mut hm, p(-14.0, 0.0, 6.2), p(-14.0, 0.0, 6.7), 1.6, 10, rgb(96, 100, 104));
    for k in 0..4 {
        let y = -0.9 + 0.6 * k as f32;
        cyl(&mut hm, p(-17.5, y, 7.0), p(-10.5, y, 7.0), 0.27, 6, rgb(92, 96, 100));
    }
    // depth-charge racks
    for s in [1.0f32, -1.0] {
        abox(&mut hm, p(-53.0, s * 2.0 - 0.4, 4.0), p(-48.0, s * 2.0 + 0.4, 4.9), rgb(80, 84, 88));
    }
    // mast
    let mast_top = p(13.0, 0.0, 21.0);
    cyl(&mut hm, p(13.0, 0.0, 8.6), mast_top, 0.22, 6, rgb(96, 100, 104));
    cyl(&mut hm, p(15.5, 1.8, 8.6), p(13.1, 0.1, 17.0), 0.16, 5, rgb(96, 100, 104));
    cyl(&mut hm, p(15.5, -1.8, 8.6), p(13.1, -0.1, 17.0), 0.16, 5, rgb(96, 100, 104));
    cyl(&mut hm, p(13.0, -4.0, 18.0), p(13.0, 4.0, 18.0), 0.1, 5, rgb(96, 100, 104));
    let hull_i = asm.add(hm, "hull", None, O, None);

    let mut rm = Mb::new(0.0);
    let rc = mast_top + Z * 0.9;
    obox(&mut rm, rc, X * 0.1, Y * 1.4, Z * 0.6, &|_, _, _| rgb(64, 66, 70));
    cyl(&mut rm, mast_top, rc, 0.15, 5, rgb(80, 84, 88));
    asm.add(rm, "radar", Some(hull_i), mast_top, Some(Z));

    let guns: [(P, f32, &str); 4] = [
        (p(36.0, 0.0, 6.5), 0.0, "gun_turret_0"),
        (p(27.0, 0.0, 7.6), 0.0, "gun_turret_1"),
        (p(-34.0, 0.0, 5.6), PI, "gun_turret_2"),
        (p(-44.0, 0.0, 4.0), PI, "gun_turret_3"),
    ];
    for &(c, yaw, name) in &guns {
        asm.add(gun_turret(c, yaw), name, Some(hull_i), c, Some(Z));
    }
    let aa = [(p(-24.5, 2.1, 7.2), 0.9f32), (p(-24.5, -2.1, 7.2), -0.9)];
    asm.add(aa_mount(aa[0].0, aa[0].1, 1.0), "aa_turret_0", Some(hull_i), aa[0].0, Some(Z));
    asm.add(aa_mount(aa[1].0, aa[1].1, 1.0), "aa_turret_1", Some(hull_i), aa[1].0, Some(Z));
    asm.point("aa_0", aa[0].0 + Z * 1.2);
    asm.point("aa_1", aa[1].0 + Z * 1.2);
    asm.point("funnel", p(2.4, 0.0, 13.4));
    asm.point("funnel_2", p(-9.6, 0.0, 12.8));
    asm.point("main_gun_0", p(43.0, 0.0, 7.9));
    asm.point("main_gun_1", p(34.0, 0.0, 9.0));
    asm.point("main_gun_2", p(-41.0, 0.0, 7.0));
    asm.point("main_gun_3", p(-51.0, 0.0, 5.4));
    asm.point("bridge", p(20.0, 0.0, 10.8));
    asm.point("bow", p(57.0, 0.0, 0.0));
    asm.point("stern", p(-54.0, 0.0, 0.0));
    asm.finish("destroyer")
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Model> {
        vec![player_fighter(), enemy_fighter(), enemy_bomber(), carrier(), destroyer()]
    }

    fn check_part(m: &str, part: &Part, nparts: usize) {
        let n = part.positions.len();
        assert_eq!(part.normals.len(), n, "{m}/{}: normals", part.name);
        assert_eq!(part.colors.len(), n, "{m}/{}: colors", part.name);
        assert!(!part.indices.is_empty(), "{m}/{}: empty", part.name);
        assert_eq!(part.indices.len() % 3, 0, "{m}/{}: indices %3", part.name);
        assert!(part.indices.iter().all(|&i| (i as usize) < n), "{m}/{}: index range", part.name);
        for v in &part.positions {
            assert!(v.iter().all(|c| c.is_finite()), "{m}/{}: NaN position", part.name);
        }
        for nn in &part.normals {
            let l = (nn[0] * nn[0] + nn[1] * nn[1] + nn[2] * nn[2]).sqrt();
            assert!((l - 1.0).abs() < 1e-3, "{m}/{}: normal length {l}", part.name);
        }
        assert!(part.pivot.iter().all(|c| c.is_finite()));
        if let Some(h) = part.hinge {
            let l = (h[0] * h[0] + h[1] * h[1] + h[2] * h[2]).sqrt();
            assert!((l - 1.0).abs() < 1e-4, "{m}/{}: hinge length {l}", part.name);
        }
        if let Some(pi) = part.parent {
            assert!(pi < nparts);
        }
    }

    #[test]
    fn meshes_are_well_formed() {
        for m in all() {
            for (i, part) in m.parts.iter().enumerate() {
                check_part(m.name, part, m.parts.len());
                if let Some(pi) = part.parent {
                    assert!(pi < i, "{}: parent after child", m.name);
                }
            }
            assert!(m.bounds_radius.is_finite() && m.bounds_radius > 1.0);
        }
        check_part("disc", &propeller_disc(1.6), 1);
        assert!(propeller_disc(1.6).colors.iter().all(|c| c[3] < 255));
    }

    /// Model-space bounding box at rest.
    fn bbox(m: &Model, only: Option<&str>) -> ([f32; 3], [f32; 3]) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for (i, part) in m.parts.iter().enumerate() {
            if only.is_some_and(|n| n != part.name) {
                continue;
            }
            let o = m.part_origin(i);
            for v in &part.positions {
                for k in 0..3 {
                    lo[k] = lo[k].min(v[k] + o[k]);
                    hi[k] = hi[k].max(v[k] + o[k]);
                }
            }
        }
        (lo, hi)
    }

    fn near(v: f32, target: f32, what: &str) {
        assert!((v - target).abs() <= 0.15 * target, "{what}: {v} vs {target}");
    }

    #[test]
    fn dimensions() {
        let (lo, hi) = bbox(&player_fighter(), None);
        near(hi[1] - lo[1], 11.0, "player span");
        near(hi[0] - lo[0], 9.5, "player length");
        let (lo, hi) = bbox(&enemy_fighter(), None);
        near(hi[1] - lo[1], 11.2, "enemy span");
        near(hi[0] - lo[0], 9.3, "enemy length");
        let (lo, hi) = bbox(&enemy_bomber(), None);
        near(hi[1] - lo[1], 20.0, "bomber span");
        near(hi[0] - lo[0], 15.0, "bomber length");
        let c = carrier();
        let (lo, hi) = bbox(&c, None);
        near(hi[0] - lo[0], 250.0, "carrier length");
        let (lo, hi) = bbox(&c, Some("flight_deck"));
        near(hi[1] - lo[1], 30.0, "carrier deck beam");
        assert!((hi[2] - DECK_TOP).abs() < 4.0);
        let (lo, _) = bbox(&c, Some("hull"));
        assert!(lo[2] < -6.0, "carrier draft");
        let (lo, hi) = bbox(&destroyer(), None);
        near(hi[0] - lo[0], 110.0, "destroyer length");
    }

    #[test]
    fn triangle_budgets() {
        let b = [("player_fighter", 2500), ("enemy_fighter", 2500), ("enemy_bomber", 3500), ("carrier", 12000), ("destroyer", 5000)];
        for (m, (name, max)) in all().iter().zip(b) {
            assert_eq!(m.name, name);
            assert!(m.tris() <= max, "{name}: {} tris > {max}", m.tris());
            assert!(m.tris() > max / 10, "{name}: suspiciously few tris");
        }
    }

    fn has(m: &Model, parts: &[&str], points: &[&str]) {
        for p in parts {
            assert!(m.part(p).is_some(), "{}: missing part {p}", m.name);
        }
        for p in points {
            assert!(m.point(p).is_some(), "{}: missing point {p}", m.name);
            assert!(m.point(p).unwrap().iter().all(|c| c.is_finite()));
        }
    }

    #[test]
    fn required_parts_and_points() {
        let ac = ["fuselage", "wing", "aileron_l", "aileron_r", "elevator", "rudder", "canopy", "exhaust"];
        for m in [player_fighter(), enemy_fighter()] {
            has(&m, &ac, &["gun_0", "gun_1", "gun_2", "gun_3", "prop_hub", "exhaust_l", "exhaust_r", "wingtip_l", "wingtip_r", "smoke"]);
            has(&m, &["spinner", "propeller"], &[]);
            for g in ["gun_0", "gun_1"] {
                assert!(m.point(g).unwrap()[1] > 1.0, "left guns on +Y");
            }
            for g in ["gun_2", "gun_3"] {
                assert!(m.point(g).unwrap()[1] < -1.0, "right guns on -Y");
            }
            assert!(m.point("wingtip_l").unwrap()[1] > 5.0);
        }
        has(&player_fighter(), &[], &["bomb_rack"]);
        let b = enemy_bomber();
        has(&b, &ac, &["prop_hub_l", "prop_hub_r", "exhaust_l", "exhaust_r", "wingtip_l", "wingtip_r", "turret_top", "turret_tail", "smoke"]);
        has(&b, &["spinner_l", "spinner_r", "propeller_l", "propeller_r"], &[]);
        let c = carrier();
        has(&c, &["hull", "flight_deck", "island", "radar"], &["funnel", "catapult_start", "deck_dir"]);
        for i in 0..8 {
            assert!(c.point(&format!("aa_{i}")).is_some());
        }
        let d = c.point("deck_dir").unwrap();
        assert!((d[0] - 1.0).abs() < 1e-6);
        let cs = c.point("catapult_start").unwrap();
        assert!((cs[2] - DECK_TOP).abs() < 0.01 && cs[0] > 0.0);
        has(&destroyer(), &["hull"], &["aa_0", "aa_1", "funnel"]);
        // propellers spin about +X
        for m in [player_fighter(), enemy_fighter(), b] {
            for part in &m.parts {
                if part.name.starts_with("propeller") || part.name.starts_with("spinner") {
                    assert_eq!(part.hinge, Some([1.0, 0.0, 0.0]), "{}/{}", m.name, part.name);
                }
            }
        }
    }

    /// Rodrigues rotation of v about unit axis k.
    fn rot(v: [f32; 3], k: [f32; 3], a: f32) -> [f32; 3] {
        let (s, c) = a.sin_cos();
        let kv = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
        let kx = [k[1] * v[2] - k[2] * v[1], k[2] * v[0] - k[0] * v[2], k[0] * v[1] - k[1] * v[0]];
        [0, 1, 2].map(|i| v[i] * c + kx[i] * s + k[i] * kv * (1.0 - c))
    }

    /// Average displacement of the part's aftmost vertices after +0.3 rad.
    fn te_shift(part: &Part) -> [f32; 3] {
        let minx = part.positions.iter().map(|v| v[0]).fold(f32::MAX, f32::min);
        let te: Vec<&[f32; 3]> = part.positions.iter().filter(|v| v[0] < minx + 0.05).collect();
        let mut d = [0.0; 3];
        for v in &te {
            let r = rot(**v, part.hinge.unwrap(), 0.3);
            for k in 0..3 {
                d[k] += (r[k] - v[k]) / te.len() as f32;
            }
        }
        d
    }

    #[test]
    fn hinge_sign_conventions() {
        for m in [player_fighter(), enemy_fighter(), enemy_bomber()] {
            for n in ["aileron_l", "aileron_r", "elevator"] {
                let d = te_shift(m.part(n).unwrap());
                assert!(d[2] < -0.02, "{}/{n}: +deflection must move the trailing edge down ({d:?})", m.name);
            }
            let d = te_shift(m.part("rudder").unwrap());
            assert!(d[1] > 0.02, "{}: +rudder must move the trailing edge left ({d:?})", m.name);
            // ailerons sit on their own wing and behind the wing's hinge line
            let l = m.part_origin(m.part_index("aileron_l").unwrap());
            let r = m.part_origin(m.part_index("aileron_r").unwrap());
            assert!(l[1] > 1.0 && r[1] < -1.0);
        }
    }
}
