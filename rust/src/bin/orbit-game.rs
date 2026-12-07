//! Orbit Hunter (轨道猎手) — a first-person cockpit space shooter (macroquad).
//!
//! Dogfight drones around the gas giant Kronos in a real N-body gravity field:
//! the ship, enemies, plasma bolts and torpedoes are all test particles, so
//! torpedoes fly on curved orbits (hold the right mouse button to see the
//! predicted arc). Game rules live in `sim_demo::combat`, the battlefield in
//! `sim_demo::arena`; this file is rendering and input. Spec: docs/GAME_DESIGN.md.
//!
//! Screenshot / CI mode: `orbit-game --demo --frames N --screenshot out.png [--level K]`.

use std::f32::consts::PI;

use macroquad::miniquad::{self, BlendFactor, BlendState, Equation};
use macroquad::prelude::*;
use sim_demo::arena::{self, KRONOS, LOST_GRACE, LOST_RADIUS, TIME_SCALE};
use sim_demo::combat::{
    self, autopilot, Controls, DeathCause, EnemyKind, Event, Forecast, Game, Phase, PickupKind, BLAST_RADIUS,
    FUEL_MAX, HULL_MAX, SHIELD_MAX, TORPEDO_PREDICT_STEPS, TORPEDO_SPEED,
};
use sim_demo::sim3d::World3;
use sim_demo::vec3::Vec3 as V3;

// ---------------------------------------------------------------------------
// Command line

const USAGE: &str = "\
Usage: orbit-game [--demo] [--level K] [--frames N] [--screenshot out.png] [--title]

Orbit Hunter: a first-person cockpit space shooter in a real N-body gravity field.

Options:
  --demo               Skip the title screen and let the built-in autopilot fly:
                       it turns to the nearest enemy and fires the laser; it shows
                       the torpedo prediction arc from frame 70 and launches a
                       torpedo at frame 120. The mouse is never grabbed.
  --level K            Start at wave K (1-3, default 1).
  --frames N           Run N frames, then exit (prints a one-line status).
  --screenshot PATH    Save the window (physical pixels) as PNG after the
                       last frame (implies --frames 300 if not given).
  --title              Show the title screen (default without --demo).
  -h, --help           Print this help.

Controls: mouse look (pitch / yaw), Q/E roll, W/S main engine, A/D and
Space/Ctrl RCS, X brake to a circular orbit, left mouse laser, right mouse
hold = torpedo arc / release = launch, Tab release / lock mouse, M mouse mode
(locked / virtual stick), P/Esc pause, R restart, Enter start / next wave.";

#[derive(Clone, Debug)]
struct Args {
    demo: bool,
    level: usize,
    frames: Option<u64>,
    screenshot: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args { demo: false, level: 1, frames: None, screenshot: None };
    let mut it = std::env::args().skip(1);
    let fail = |msg: String| -> ! {
        eprintln!("{msg}\n\n{USAGE}");
        std::process::exit(2)
    };
    while let Some(arg) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| fail(format!("missing value for {arg}")));
        match arg.as_str() {
            "--demo" => a.demo = true,
            "--title" => a.demo = false,
            "--level" => {
                let k: usize = val().parse().unwrap_or_else(|_| fail("--level <1-3>".into()));
                if !(1..=3).contains(&k) {
                    fail("--level must be 1, 2 or 3".into());
                }
                a.level = k;
            }
            "--frames" => a.frames = Some(val().parse().unwrap_or_else(|_| fail("--frames <N>".into()))),
            "--screenshot" => a.screenshot = Some(val()),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => fail(format!("unknown argument: {other}")),
        }
    }
    if a.screenshot.is_some() && a.frames.is_none() {
        a.frames = Some(300);
    }
    a
}

fn window_conf() -> macroquad::conf::Conf {
    let mq = miniquad::conf::Conf {
        window_title: "轨道猎手 Orbit Hunter".to_owned(),
        window_width: 1280,
        window_height: 800,
        high_dpi: true,
        sample_count: 4,
        window_resizable: true,
        ..Default::default()
    };
    let mut c = macroquad::conf::Conf::from(mq);
    c.draw_call_vertex_capacity = 30_000;
    c.draw_call_index_capacity = 60_000;
    c
}

fn main() {
    let args = parse_args();
    macroquad::Window::from_config(window_conf(), run(args));
}

// ---------------------------------------------------------------------------
// Shaders (GLSL 100, macroquad conventions; work on desktop GL incl. macOS)

const LIT_VS: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
attribute vec4 normal;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;
varying lowp float v_emit;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    vec4 wp = Model * vec4(position, 1.0);
    gl_Position = Projection * wp;
    v_color = color0 / 255.0;
    v_normal = normal.xyz;
    v_emit = normal.w;
    v_pos = wp.xyz;
}"#;

/// Lambert diffuse from a distant star (parallel light), a little Blinn
/// specular and an atmosphere-like rim; `normal.w` = emissive factor.
const LIT_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;
varying lowp float v_emit;

uniform vec3 LightDir;
uniform vec3 CamPos;

void main() {
    vec3 n = normalize(v_normal);
    vec3 l = normalize(LightDir);
    vec3 v = normalize(CamPos - v_pos);
    float diff = max(dot(n, l), 0.0);
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    vec3 h = normalize(l + v);
    float spec = diff > 0.0 ? pow(max(dot(n, h), 0.0), 40.0) * 0.3 : 0.0;
    vec3 base = v_color.rgb;
    vec3 lit = base * (0.045 + 1.1 * diff) + vec3(spec) + base * rim * (0.22 + 0.6 * diff);
    gl_FragColor = vec4(mix(lit, base, v_emit), 1.0);
}"#;

const FX_VS: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;

varying lowp vec4 v_color;
varying mediump vec2 v_uv;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    v_color = color0 / 255.0;
    v_uv = texcoord;
}"#;

/// Additive radial glow on a camera-facing quad (uv in [0,1]^2).
const GLOW_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec2 v_uv;

void main() {
    vec2 d = v_uv * 2.0 - 1.0;
    float f = clamp(1.0 - length(d), 0.0, 1.0);
    float g = f * f * (0.35 + 0.65 * f);
    gl_FragColor = vec4(v_color.rgb * (v_color.a * g), 1.0);
}"#;

/// Additive ribbon line with soft edges (uv.y goes 0..1 across the ribbon).
const LINE_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec2 v_uv;

void main() {
    float e = 1.0 - abs(v_uv.y * 2.0 - 1.0);
    float a = smoothstep(0.0, 0.55, e);
    gl_FragColor = vec4(v_color.rgb * (v_color.a * a), 1.0);
}"#;

struct Materials {
    lit: Material,
    glow: Material,
    line: Material,
}

fn load_materials() -> Materials {
    let opaque = PipelineParams { depth_test: Comparison::LessOrEqual, depth_write: true, ..Default::default() };
    let additive = PipelineParams {
        depth_test: Comparison::LessOrEqual,
        depth_write: false,
        color_blend: Some(BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::One)),
        ..Default::default()
    };
    let lit = load_material(
        ShaderSource::Glsl { vertex: LIT_VS, fragment: LIT_FS },
        MaterialParams {
            pipeline_params: opaque,
            uniforms: vec![
                UniformDesc::new("LightDir", UniformType::Float3),
                UniformDesc::new("CamPos", UniformType::Float3),
            ],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("lit shader: {e:?}"));
    let glow = load_material(
        ShaderSource::Glsl { vertex: FX_VS, fragment: GLOW_FS },
        MaterialParams { pipeline_params: additive, ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("glow shader: {e:?}"));
    let line = load_material(
        ShaderSource::Glsl { vertex: FX_VS, fragment: LINE_FS },
        MaterialParams { pipeline_params: additive, ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("line shader: {e:?}"));
    Materials { lit, glow, line }
}

// ---------------------------------------------------------------------------
// Geometry helpers

fn g(v: V3) -> Vec3 {
    vec3(v.x as f32, v.y as f32, v.z as f32)
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color::new(r, g, b, a)
}

fn with_a(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

fn scale_rgb(c: Color, k: f32) -> Color {
    Color::new((c.r * k).min(1.0), (c.g * k).min(1.0), (c.b * k).min(1.0), c.a)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::new(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t)
}

/// Accumulates triangles and flushes them as macroquad meshes.
struct Batch {
    v: Vec<Vertex>,
    i: Vec<u16>,
}

impl Batch {
    fn new() -> Self {
        Self { v: Vec::with_capacity(8192), i: Vec::with_capacity(16384) }
    }
    fn ensure(&mut self, nv: usize) {
        if self.v.len() + nv > 8000 {
            self.flush();
        }
    }
    fn flush(&mut self) {
        if !self.v.is_empty() {
            let mesh = Mesh { vertices: std::mem::take(&mut self.v), indices: std::mem::take(&mut self.i), texture: None };
            draw_mesh(&mesh);
            self.v.reserve(8192);
            self.i.reserve(16384);
        }
    }
    fn base(&self) -> u16 {
        self.v.len() as u16
    }
    fn vert(&mut self, p: Vec3, uv: Vec2, c: Color, n: Vec4) {
        self.v.push(Vertex { position: p, uv, color: c.into(), normal: n });
    }
    fn quad_idx(&mut self, b: u16) {
        self.i.extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
    }
    /// Flat-shaded lit triangle; the normal is oriented away from `inside`.
    fn tri_lit(&mut self, a: Vec3, b: Vec3, c: Vec3, inside: Vec3, col: Color, emit: f32) {
        self.ensure(3);
        let mut n = (b - a).cross(c - a).normalize_or_zero();
        if n.dot((a + b + c) / 3.0 - inside) < 0.0 {
            n = -n;
        }
        let base = self.base();
        for p in [a, b, c] {
            self.vert(p, Vec2::ZERO, col, n.extend(emit));
        }
        self.i.extend_from_slice(&[base, base + 1, base + 2]);
    }
}

/// Unit sphere (lat/long) template.
struct SphereTpl {
    normals: Vec<Vec3>,
    indices: Vec<u16>,
}

fn sphere_tpl(rings: u16, segs: u16) -> SphereTpl {
    let mut normals = Vec::new();
    for r in 0..=rings {
        let lat = PI * (r as f32 / rings as f32) - PI / 2.0;
        for s in 0..=segs {
            let lon = 2.0 * PI * s as f32 / segs as f32;
            normals.push(vec3(lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()));
        }
    }
    let mut indices = Vec::new();
    let w = segs + 1;
    for r in 0..rings {
        for s in 0..segs {
            let a = r * w + s;
            let b = a + w;
            indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    SphereTpl { normals, indices }
}

/// Lit sphere (or ellipsoid via `axes`: local x/y/z half-axes in world space).
fn draw_ellipsoid(batch: &mut Batch, tpl: &SphereTpl, c: Vec3, axes: [Vec3; 3], emit: f32, color: impl Fn(Vec3) -> Color) {
    batch.ensure(tpl.normals.len());
    let base = batch.base();
    let lens = [axes[0].length(), axes[1].length(), axes[2].length()];
    for &n in &tpl.normals {
        let p = c + axes[0] * n.x + axes[1] * n.y + axes[2] * n.z;
        // normal of an ellipsoid: scale by inverse squared axis lengths
        let wn = (axes[0] * (n.x / (lens[0] * lens[0]))
            + axes[1] * (n.y / (lens[1] * lens[1]))
            + axes[2] * (n.z / (lens[2] * lens[2])))
            .normalize_or_zero();
        batch.vert(p, Vec2::ZERO, color(n), wn.extend(emit));
    }
    batch.i.extend(tpl.indices.iter().map(|i| base + i));
}

fn draw_sphere_lit(batch: &mut Batch, tpl: &SphereTpl, c: Vec3, r: f32, emit: f32, color: impl Fn(Vec3) -> Color) {
    draw_ellipsoid(batch, tpl, c, [Vec3::X * r, Vec3::Y * r, Vec3::Z * r], emit, color);
}

/// Camera-facing quad for the glow material.
fn billboard(batch: &mut Batch, cam: &CamView, p: Vec3, size: f32, col: Color) {
    batch.ensure(4);
    let r = cam.right * size;
    let u = cam.up * size;
    let b = batch.base();
    batch.vert(p - r - u, vec2(0.0, 0.0), col, Vec4::ZERO);
    batch.vert(p + r - u, vec2(1.0, 0.0), col, Vec4::ZERO);
    batch.vert(p + r + u, vec2(1.0, 1.0), col, Vec4::ZERO);
    batch.vert(p - r + u, vec2(0.0, 1.0), col, Vec4::ZERO);
    batch.quad_idx(b);
}

/// Camera-facing ribbon through `pts` with a constant on-screen width (`px`
/// logical pixels). `col(i)` gives each point's colour.
fn ribbon(batch: &mut Batch, cam: &CamView, pts: &[Vec3], px: f32, closed: bool, col: impl Fn(usize) -> Color) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let count = if closed { n + 1 } else { n };
    let mut prev: Option<(u16, u16)> = None;
    for k in 0..count {
        let i = k % n;
        let p = pts[i];
        let (pa, pb) = if closed {
            (pts[(i + n - 1) % n], pts[(i + 1) % n])
        } else {
            (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)])
        };
        let t = (pb - pa).normalize_or_zero();
        let to_cam = cam.pos - p;
        let w = cam.px_world * px * to_cam.length() * 0.5;
        let side = t.cross(to_cam).normalize_or_zero() * w;
        if batch.v.len() + 4 > 8000 {
            batch.flush();
            prev = None;
        }
        let c = col(i);
        let b = batch.base();
        batch.vert(p - side, vec2(0.0, 0.0), c, Vec4::ZERO);
        batch.vert(p + side, vec2(0.0, 1.0), c, Vec4::ZERO);
        if let Some((a0, a1)) = prev {
            batch.i.extend_from_slice(&[a0, a1, b + 1, a0, b + 1, b]);
        } else if k > 0 {
            // A flush split the strip: re-emit the previous point so it stays joined.
            let pp = pts[(i + n - 1) % n];
            let c0 = col((i + n - 1) % n);
            let b0 = batch.base();
            batch.vert(pp - side, vec2(0.0, 0.0), c0, Vec4::ZERO);
            batch.vert(pp + side, vec2(0.0, 1.0), c0, Vec4::ZERO);
            batch.i.extend_from_slice(&[b0, b0 + 1, b + 1, b0, b + 1, b]);
        }
        prev = Some((b, b + 1));
    }
}

/// A beam with a constant *world* width (thick near the camera, thin far away).
fn beam(batch: &mut Batch, cam: &CamView, a: Vec3, b: Vec3, width: f32, ca: Color, cb: Color) {
    batch.ensure(4);
    let d = (b - a).normalize_or_zero();
    let mid = (a + b) * 0.5;
    let side = d.cross(cam.pos - mid).normalize_or_zero() * width;
    let base = batch.base();
    batch.vert(a - side, vec2(0.0, 0.0), ca, Vec4::ZERO);
    batch.vert(b - side, vec2(1.0, 0.0), cb, Vec4::ZERO);
    batch.vert(b + side, vec2(1.0, 1.0), cb, Vec4::ZERO);
    batch.vert(a + side, vec2(0.0, 1.0), ca, Vec4::ZERO);
    batch.quad_idx(base);
}

/// Circle of radius `r` around `c` facing the camera.
fn ring_pts(cam: &CamView, c: Vec3, r: f32, n: usize) -> Vec<Vec3> {
    (0..n)
        .map(|k| {
            let a = 2.0 * PI * k as f32 / n as f32;
            c + (cam.right * a.cos() + cam.up * a.sin()) * r
        })
        .collect()
}

/// Deterministic xorshift RNG (fixed seeds keep visuals identical everywhere).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
    fn unit(&mut self) -> Vec3 {
        let z = self.range(-1.0, 1.0);
        let a = self.range(0.0, 2.0 * PI);
        let r = (1.0 - z * z).sqrt();
        vec3(r * a.cos(), r * a.sin(), z)
    }
}

// ---------------------------------------------------------------------------
// Visual data

/// Direction *towards* the distant star (parallel light).
fn light_dir() -> Vec3 {
    vec3(0.2, -0.75, 0.6).normalize()
}

const HUD: Color = Color { r: 0.45, g: 0.88, b: 1.0, a: 1.0 };
const HUD_DIM: Color = Color { r: 0.55, g: 0.70, b: 0.82, a: 1.0 };
const WHITE: Color = Color { r: 0.93, g: 0.97, b: 1.0, a: 1.0 };
const RED: Color = Color { r: 1.0, g: 0.32, b: 0.26, a: 1.0 };
const AMBER: Color = Color { r: 1.0, g: 0.75, b: 0.28, a: 1.0 };
const GREEN: Color = Color { r: 0.45, g: 1.0, b: 0.6, a: 1.0 };
const ARC: Color = Color { r: 1.0, g: 0.86, b: 0.35, a: 1.0 };
const PLASMA: Color = Color { r: 1.0, g: 0.35, b: 0.12, a: 1.0 };
const LASER: Color = Color { r: 0.35, g: 0.9, b: 1.0, a: 1.0 };

fn pickup_color(k: PickupKind) -> Color {
    match k {
        PickupKind::Hull => rgba(0.4, 1.0, 0.5, 1.0),
        PickupKind::Torpedoes => rgba(1.0, 0.72, 0.25, 1.0),
        PickupKind::Fuel => rgba(0.4, 0.7, 1.0, 1.0),
    }
}

fn body_base(i: usize) -> Color {
    match i {
        0 => rgba(0.86, 0.68, 0.46, 1.0),
        1 => rgba(0.70, 0.68, 0.66, 1.0),
        _ => rgba(0.72, 0.52, 0.42, 1.0),
    }
}

/// Banded gas giant with turbulent belts and a storm oval (`n` in body frame).
fn kronos_color(n: Vec3) -> Color {
    let lat = n.z.clamp(-1.0, 1.0).asin();
    let lon = n.y.atan2(n.x);
    let warp = 0.05 * (lon * 3.0 + lat * 9.0).sin() + 0.025 * (lon * 7.0 - lat * 21.0).sin();
    let l = lat + warp;
    let bands = [
        rgba(0.95, 0.88, 0.72, 1.0), // zone (cream)
        rgba(0.78, 0.56, 0.36, 1.0), // belt (tan)
        rgba(0.90, 0.74, 0.52, 1.0),
        rgba(0.62, 0.38, 0.24, 1.0), // dark belt
        rgba(0.92, 0.80, 0.60, 1.0),
        rgba(0.80, 0.50, 0.30, 1.0), // orange belt
    ];
    let x = (l * 5.2 + 3.0).rem_euclid(bands.len() as f32);
    let i = x.floor() as usize % bands.len();
    let f = x.fract();
    let f = f * f * (3.0 - 2.0 * f);
    let mut c = mix(bands[i], bands[(i + 1) % bands.len()], f);
    // storm oval
    let dl = (lat + 0.38) / 0.10;
    let dn = {
        let mut d = lon - 0.9;
        while d > PI {
            d -= 2.0 * PI;
        }
        while d < -PI {
            d += 2.0 * PI;
        }
        d / 0.22
    };
    let s = dl * dl + dn * dn;
    if s < 1.0 {
        let k = 1.0 - s;
        c = mix(c, rgba(0.82, 0.36, 0.22, 1.0), k.sqrt() * 0.9);
    }
    // polar darkening
    let pole = (n.z.abs() - 0.8).max(0.0) * 2.5;
    scale_rgb(c, 1.0 - 0.35 * pole)
}

fn moon_color(i: usize, n: Vec3) -> Color {
    let c = body_base(i);
    let k = 0.85 + 0.15 * ((n.x * 7.0 + n.y * 5.0).sin() * (n.z * 6.0).cos());
    let crater = ((n.x * 13.0).sin() * (n.y * 11.0).sin() * (n.z * 12.0).sin()).abs();
    scale_rgb(c, k * if crater > 0.85 { 0.75 } else { 1.0 })
}

struct Star {
    dir: Vec3,
    size: f32,
    col: Color,
}

fn make_stars() -> Vec<Star> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let band = vec3(0.3, -0.5, 0.81).normalize(); // "Milky Way" plane normal
    let mut stars = Vec::new();
    for k in 0..2400 {
        let mut dir = rng.unit();
        if k % 3 == 0 {
            dir = (dir - band * dir.dot(band) * rng.range(0.75, 1.0)).normalize();
        }
        let m = rng.next().powf(3.0);
        let tint = rng.next();
        let col = if tint < 0.15 {
            rgba(1.0, 0.8, 0.6, 1.0)
        } else if tint < 0.35 {
            rgba(0.7, 0.8, 1.0, 1.0)
        } else {
            rgba(1.0, 1.0, 1.0, 1.0)
        };
        stars.push(Star { dir, size: 0.6 + 2.2 * m, col: Color { a: 0.25 + 0.75 * m, ..col } });
    }
    stars
}

/// Visual-only particle (moves in real time; `vel` in world units per real second).
#[derive(Clone, Copy)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    size: f32,
    col: Color,
}

/// Expanding fireball + shock ring.
struct Blast {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    size: f32,
}

struct Popup {
    pos: Vec3,
    age: f32,
    text: String,
    col: Color,
}

struct Toast {
    text: String,
    col: Color,
    age: f32,
}

/// Drone mesh in local coordinates (+X towards the player, +Y left, +Z up).
fn drone_tris() -> Vec<(Vec3, Vec3, Vec3, Vec3, Color)> {
    let hull = rgba(0.58, 0.60, 0.66, 1.0);
    let plate = rgba(0.78, 0.30, 0.22, 1.0);
    let mut v = Vec::new();
    // four swept fins in an X
    for k in 0..4 {
        let a = PI / 4.0 + k as f32 * PI / 2.0;
        let d = vec3(0.0, a.cos(), a.sin());
        let root_f = vec3(0.10, 0.0, 0.0) + d * 0.12;
        let root_b = vec3(-0.14, 0.0, 0.0) + d * 0.12;
        let tip = vec3(-0.22, 0.0, 0.0) + d * 0.42;
        let side = vec3(0.0, -a.sin(), a.cos()) * 0.012;
        let col = if k % 2 == 0 { hull } else { plate };
        v.push((root_f + side, tip + side, root_b + side, root_f - side * 50.0, col));
        v.push((root_f - side, tip - side, root_b - side, root_f + side * 50.0, col));
    }
    // rear engine cone
    let c = vec3(-0.34, 0.0, 0.0);
    for k in 0..6 {
        let a0 = k as f32 * PI / 3.0;
        let a1 = a0 + PI / 3.0;
        let p0 = vec3(-0.12, 0.13 * a0.cos(), 0.13 * a0.sin());
        let p1 = vec3(-0.12, 0.13 * a1.cos(), 0.13 * a1.sin());
        v.push((p0, p1, c, vec3(-0.1, 0.0, 0.0), hull));
    }
    v
}

/// Gunship mesh in local coordinates (+X towards the player, +Y left, +Z up).
fn gunship_tris() -> Vec<(Vec3, Vec3, Vec3, Vec3, Color)> {
    let hull = rgba(0.52, 0.54, 0.60, 1.0);
    let red = rgba(0.78, 0.22, 0.15, 1.0);
    let mut v = Vec::new();
    for sy in [1.0f32, -1.0] {
        // big wing slabs
        let w0 = vec3(0.35, 0.25 * sy, 0.0);
        let w1 = vec3(-0.55, 1.15 * sy, -0.05);
        let w2 = vec3(-0.75, 0.30 * sy, 0.0);
        let up = vec3(0.0, 0.0, 0.04);
        v.push((w0 + up, w1 + up, w2 + up, w0 - Vec3::Z, hull));
        v.push((w0 - up, w1 - up, w2 - up, w0 + Vec3::Z, red));
        // wingtip pods
        let t = vec3(-0.4, 1.12 * sy, -0.05);
        v.push((t + vec3(0.3, 0.0, 0.0), t + vec3(-0.25, 0.06 * sy, 0.08), t + vec3(-0.25, -0.06 * sy, -0.08), t, red));
    }
    // dorsal fin
    let f0 = vec3(-0.1, 0.0, 0.25);
    let f1 = vec3(-0.85, 0.0, 0.75);
    let f2 = vec3(-0.8, 0.0, 0.2);
    let off = vec3(0.0, 0.02, 0.0);
    v.push((f0 + off, f1 + off, f2 + off, f0 - Vec3::Y, red));
    v.push((f0 - off, f1 - off, f2 - off, f0 + Vec3::Y, red));
    v
}

// ---------------------------------------------------------------------------
// Camera

/// Derived camera frame for this frame's rendering.
#[derive(Clone, Copy)]
struct CamView {
    pos: Vec3,
    fwd: Vec3,
    right: Vec3,
    up: Vec3,
    /// World size of one logical pixel at unit distance.
    px_world: f32,
    fovy: f32,
}

const FOVY: f32 = 75.0 * PI / 180.0;

fn view_basis(pos: Vec3, fwd: Vec3, up_hint: Vec3, fovy: f32) -> CamView {
    let fwd = fwd.normalize_or_zero();
    let mut right = fwd.cross(up_hint);
    if right.length_squared() < 1e-8 {
        right = fwd.cross(Vec3::X);
    }
    let right = right.normalize();
    let up = right.cross(fwd);
    let px_world = 2.0 * (fovy * 0.5).tan() / screen_height().max(1.0);
    CamView { pos, fwd, right, up, px_world, fovy }
}

fn camera3d(v: &CamView) -> Camera3D {
    Camera3D {
        position: v.pos,
        target: v.pos + v.fwd,
        up: v.up,
        fovy: v.fovy,
        z_near: 0.02,
        z_far: 4000.0,
        ..Default::default()
    }
}

/// Project a world point to logical screen pixels. Returns (pos, in_front).
fn project(m: &Mat4, p: Vec3) -> (Vec2, bool) {
    let c = *m * p.extend(1.0);
    let front = c.w > 1e-4;
    let w = if front { c.w } else { -c.w.abs().max(1e-4) };
    let ndc = vec2(c.x / w, c.y / w);
    (vec2((ndc.x + 1.0) * 0.5 * screen_width(), (1.0 - ndc.y) * 0.5 * screen_height()), front)
}

/// World point in front of the camera at depth `z` that projects to NDC (x, y).
fn unproject_ndc(cam: &CamView, x: f32, y: f32, z: f32) -> Vec3 {
    let th = (cam.fovy * 0.5).tan();
    let tw = th * screen_width() / screen_height().max(1.0);
    cam.pos + cam.fwd * z + cam.right * (x * z * tw) + cam.up * (y * z * th)
}

/// Gun port NDC positions (left, right), just above the dashboard.
const PORTS_NDC: [(f32, f32); 2] = [(-0.58, -0.6), (0.58, -0.6)];

// ---------------------------------------------------------------------------
// Front-end state

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Title,
    Playing,
}

#[derive(Clone, Copy, PartialEq)]
enum MouseMode {
    /// Cursor grabbed, relative motion turns the ship.
    Locked,
    /// Fallback: cursor offset from the screen centre sets the turn rate.
    Stick,
}

const MOUSE_SENS: f32 = 1.15; // radians per half-screen-width of mouse travel
const STICK_RATE: f32 = 2.2; // rad/s at full stick deflection
const ROLL_RATE: f64 = 1.8; // rad/s for Q/E
const DEMO_ARC_FROM: u64 = 70;
const DEMO_TORPEDO_AT: u64 = 120;

struct App {
    screen: Screen,
    game: Game,
    start_wave: usize,
    paused: bool,
    demo: bool,
    frame: u64,
    time: f32,
    title_world: World3,
    title_t: f32,
    // input
    mouse_mode: MouseMode,
    released: bool,
    grabbed: bool,
    grab_settle: u32,
    grab_time: f32,
    grab_motion_seen: bool,
    rmb_was_down: bool,
    show_arc: bool,
    forecast: Option<Forecast>,
    // effects
    rng: Rng,
    particles: Vec<Particle>,
    blasts: Vec<Blast>,
    popups: Vec<Popup>,
    toasts: Vec<Toast>,
    damage_flash: f32,
    shake: f32,
    flash: f32,
    hit_marker: f32,
    muzzle: f32,
    death_cam: Option<(Vec3, Vec3, Vec3)>,
    death_t: f32,
}

impl App {
    fn new(args: &Args) -> Self {
        Self {
            screen: if args.demo { Screen::Playing } else { Screen::Title },
            game: Game::new(args.level),
            start_wave: args.level,
            paused: false,
            demo: args.demo,
            frame: 0,
            time: 0.0,
            title_world: arena::kronos_system(),
            title_t: 0.0,
            mouse_mode: MouseMode::Locked,
            released: false,
            grabbed: false,
            grab_settle: 0,
            grab_time: 0.0,
            grab_motion_seen: false,
            rmb_was_down: false,
            show_arc: false,
            forecast: None,
            rng: Rng(0x1234_5678_9ABC_DEF1),
            particles: Vec::new(),
            blasts: Vec::new(),
            popups: Vec::new(),
            toasts: Vec::new(),
            damage_flash: 0.0,
            shake: 0.0,
            flash: 0.0,
            hit_marker: 0.0,
            muzzle: 0.0,
            death_cam: None,
            death_t: 0.0,
        }
    }

    fn restart(&mut self, wave: usize) {
        self.game = Game::new(wave);
        self.paused = false;
        self.particles.clear();
        self.blasts.clear();
        self.popups.clear();
        self.toasts.clear();
        self.damage_flash = 0.0;
        self.shake = 0.0;
        self.flash = 0.0;
        self.death_cam = None;
        self.death_t = 0.0;
        self.forecast = None;
        self.show_arc = false;
        self.toast(format!("第 {} 波来袭", wave), AMBER);
    }

    fn toast(&mut self, text: String, col: Color) {
        self.toasts.push(Toast { text, col, age: 0.0 });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Whether the mouse should be grabbed for flying right now.
    fn wants_grab(&self) -> bool {
        self.screen == Screen::Playing
            && !self.demo
            && !self.paused
            && !self.released
            && self.mouse_mode == MouseMode::Locked
            && matches!(self.game.phase, Phase::Combat | Phase::WaveClear { .. })
    }

    fn update(&mut self, dt: f32) {
        self.time += dt;
        self.frame += 1;
        match self.screen {
            Screen::Title => {
                self.title_t += dt;
                for _ in 0..arena::steps_for(dt as f64) {
                    self.title_world.step(arena::DT);
                }
                if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
                    self.screen = Screen::Playing;
                    self.released = false;
                    self.restart(self.start_wave);
                }
            }
            Screen::Playing => self.update_play(dt),
        }
        self.update_grab(dt);
        self.update_effects(dt);
    }

    fn update_grab(&mut self, dt: f32) {
        let want = self.wants_grab();
        if want != self.grabbed {
            set_cursor_grab(want);
            show_mouse(!want);
            self.grabbed = want;
            self.grab_settle = 2; // ignore the jump in mouse position when switching
        }
        if self.grabbed {
            self.grab_time += dt;
            // Some systems refuse the grab (or deliver no raw motion): switch to the stick.
            if !self.grab_motion_seen && self.grab_time > 4.0 && is_mouse_button_down(MouseButton::Left) {
                self.mouse_mode = MouseMode::Stick;
                self.toast("未检测到鼠标锁定：已切换为摇杆模式（M 切换）".into(), AMBER);
            }
        }
        if self.mouse_mode == MouseMode::Stick && !self.demo {
            show_mouse(true);
        }
    }

    fn update_play(&mut self, dt: f32) {
        let alive = self.game.alive();
        // --- meta keys
        if (is_key_pressed(KeyCode::P) || is_key_pressed(KeyCode::Escape)) && alive {
            self.paused = !self.paused;
        }
        if is_key_pressed(KeyCode::R) {
            self.restart(self.start_wave);
            return;
        }
        if is_key_pressed(KeyCode::Tab) {
            self.released = !self.released;
        }
        if is_key_pressed(KeyCode::M) {
            self.mouse_mode = if self.mouse_mode == MouseMode::Locked { MouseMode::Stick } else { MouseMode::Locked };
            self.released = false;
            self.grab_time = 0.0;
            self.grab_motion_seen = self.mouse_mode == MouseMode::Locked; // explicit choice: trust it
            let msg = if self.mouse_mode == MouseMode::Stick { "鼠标：摇杆模式" } else { "鼠标：锁定视角模式" };
            self.toast(msg.into(), HUD);
        }
        if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
            match self.game.phase {
                Phase::WaveClear { .. } => self.game.next_wave(),
                Phase::Victory { .. } => {
                    self.screen = Screen::Title;
                    return;
                }
                _ => {}
            }
        }
        if self.released && is_mouse_button_pressed(MouseButton::Left) && !self.paused {
            self.released = false; // click to fly again
        }
        if self.paused {
            return;
        }

        // --- controls
        let mut c = Controls::default();
        if self.demo {
            if alive {
                c = autopilot(&self.game);
                // The demo pilot fires in bursts so the fight lasts long enough to watch.
                let cyc = (self.game.time % 1.2) as f32;
                c.laser &= cyc < 0.42;
                self.show_arc = (DEMO_ARC_FROM..DEMO_TORPEDO_AT).contains(&self.frame);
                c.fire_torpedo = self.frame == DEMO_TORPEDO_AT;
            }
        } else if alive {
            self.mouse_look(dt);
            let key = |k: KeyCode| is_key_down(k) as i32 as f64;
            let roll = key(KeyCode::E) - key(KeyCode::Q);
            if roll != 0.0 {
                self.game.player.att.rotate(0.0, 0.0, roll * ROLL_RATE * dt as f64);
            }
            c.thrust = V3::new(
                key(KeyCode::W) - key(KeyCode::S),
                key(KeyCode::D) - key(KeyCode::A),
                key(KeyCode::Space) - key(KeyCode::LeftControl).max(key(KeyCode::RightControl)),
            );
            c.brake = is_key_down(KeyCode::X);
            let input_live = !self.released || self.mouse_mode == MouseMode::Stick;
            c.laser = input_live && is_mouse_button_down(MouseButton::Left);
            let rmb = input_live && is_mouse_button_down(MouseButton::Right);
            self.show_arc = rmb;
            if self.rmb_was_down && !rmb && input_live {
                c.fire_torpedo = true;
            }
            self.rmb_was_down = rmb;
        }

        if alive {
            let torps_before = self.game.player.torpedoes;
            self.game.advance(dt as f64, &c);
            if self.game.player.torpedoes < torps_before {
                self.muzzle = 1.0;
            }
        }
        self.forecast = if self.show_arc && self.game.alive() && self.game.player.torpedoes > 0 {
            Some(self.game.torpedo_forecast(TORPEDO_PREDICT_STEPS, 12))
        } else {
            None
        };
        if let Phase::Dead(_) = self.game.phase {
            self.death_t += dt;
        }
        self.handle_events();
    }

    fn mouse_look(&mut self, dt: f32) {
        let sw = screen_width();
        let sh = screen_height();
        match self.mouse_mode {
            MouseMode::Locked => {
                if !self.grabbed {
                    return;
                }
                let d = mouse_delta_position();
                if self.grab_settle > 0 {
                    self.grab_settle -= 1;
                    return;
                }
                if d.length_squared() > 0.0 {
                    self.grab_motion_seen = true;
                }
                // delta = last - current in [-1, 1] units: moving right gives d.x < 0.
                let yaw = -d.x * MOUSE_SENS;
                let pitch = d.y * MOUSE_SENS * (sh / sw);
                if yaw != 0.0 || pitch != 0.0 {
                    self.game.player.att.rotate(pitch as f64, yaw as f64, 0.0);
                }
            }
            MouseMode::Stick => {
                let (mx, my) = mouse_position();
                let r = sw.min(sh) * 0.5;
                let mut o = vec2((mx - sw / 2.0) / r, (my - sh / 2.0) / r);
                let len = o.length();
                if len < 0.06 {
                    return;
                }
                o = o / len * ((len - 0.06) / 0.94).min(1.0);
                let yaw = o.x * STICK_RATE * dt;
                let pitch = -o.y * STICK_RATE * dt;
                self.game.player.att.rotate(pitch as f64, yaw as f64, 0.0);
            }
        }
    }

    fn handle_events(&mut self) {
        let events = std::mem::take(&mut self.game.events);
        let cam_pos = g(self.game.player.body.pos);
        for e in events {
            match e {
                Event::Explosion { pos, vel, big } => {
                    let p = g(pos);
                    let v = g(vel) * TIME_SCALE as f32;
                    let size = if big { 1.6 } else { 0.8 };
                    self.blasts.push(Blast { pos: p, vel: v, age: 0.0, size });
                    let n = if big { 220 } else { 110 };
                    for _ in 0..n {
                        let dir = self.rng.unit();
                        let sp = self.rng.range(0.3, 1.6) * size;
                        let hot = self.rng.next() < 0.65;
                        let col = if hot { rgba(1.0, 0.75, 0.35, 1.0) } else { rgba(0.9, 0.35, 0.15, 1.0) };
                        self.particles.push(Particle {
                            pos: p,
                            vel: v + dir * sp,
                            age: 0.0,
                            life: self.rng.range(0.6, 1.8),
                            size: self.rng.range(0.03, 0.09) * size,
                            col,
                        });
                    }
                    let dist = (p - cam_pos).length();
                    self.flash = self.flash.max((1.2 / (1.0 + dist * 0.6)) * if big { 1.0 } else { 0.6 });
                }
                Event::LaserSpark { pos } => {
                    let p = g(pos);
                    let base = g(self.game.player.body.vel) * TIME_SCALE as f32;
                    for _ in 0..5 {
                        let dir = self.rng.unit();
                        self.particles.push(Particle {
                            pos: p,
                            vel: base * 0.9 + dir * self.rng.range(0.4, 1.4),
                            age: 0.0,
                            life: self.rng.range(0.15, 0.4),
                            size: self.rng.range(0.012, 0.03),
                            col: rgba(0.7, 0.95, 1.0, 1.0),
                        });
                    }
                    self.hit_marker = 1.0;
                }
                Event::PlayerHit { damage } => {
                    self.damage_flash = (self.damage_flash + damage as f32 / 20.0).min(1.0);
                    self.shake = (self.shake + damage as f32 / 25.0).min(1.0);
                }
                Event::Kill { pos, kind, score } => {
                    let name = if kind == EnemyKind::Drone { "无人机" } else { "重型炮艇" };
                    self.popups.push(Popup { pos: g(pos), age: 0.0, text: format!("+{score}"), col: AMBER });
                    self.toast(format!("击毁{name}  +{score}"), AMBER);
                }
                Event::Picked { pos, kind } => {
                    let (t, c) = match kind {
                        PickupKind::Hull => ("船体 +30", pickup_color(kind)),
                        PickupKind::Torpedoes => ("鱼雷 +2", pickup_color(kind)),
                        PickupKind::Fuel => ("燃料 +20", pickup_color(kind)),
                    };
                    self.popups.push(Popup { pos: g(pos), age: 0.0, text: t.into(), col: c });
                    self.toast(format!("拾取补给：{t}"), c);
                }
                Event::TorpedoLaunched => self.muzzle = 1.0,
                Event::Overheated => self.toast("激光过热！冷却中".into(), RED),
                Event::EnemyFired { pos } => {
                    let p = g(pos);
                    self.particles.push(Particle {
                        pos: p,
                        vel: Vec3::ZERO,
                        age: 0.0,
                        life: 0.15,
                        size: 0.25,
                        col: PLASMA,
                    });
                }
                Event::WaveCleared { wave, bonus } => {
                    if wave < combat::WAVES {
                        self.toast(format!("第 {wave} 波清除！奖励 +{bonus}"), GREEN);
                    }
                }
                Event::WaveStarted { wave } => {
                    if wave > 1 || self.game.time > 0.1 {
                        self.toast(format!("第 {wave} 波来袭"), AMBER);
                    }
                }
                Event::Died => {
                    let pl = &self.game.player;
                    let p = g(pl.body.pos);
                    let f = g(pl.att.fwd);
                    let u = g(pl.att.up);
                    self.death_cam = Some((p, f, u));
                    self.death_t = 0.0;
                }
            }
        }
    }

    fn update_effects(&mut self, dt: f32) {
        // torpedo exhaust trails
        if self.screen == Screen::Playing && !self.paused {
            for t in &self.game.torpedoes {
                let p = g(t.body.pos);
                let v = g(t.body.vel) * TIME_SCALE as f32;
                for _ in 0..3 {
                    let j = self.rng.unit() * 0.05;
                    self.particles.push(Particle {
                        pos: p + j * 0.3,
                        vel: v * 0.85 + j,
                        age: 0.0,
                        life: self.rng.range(0.4, 0.9),
                        size: self.rng.range(0.03, 0.06),
                        col: rgba(0.6, 0.85, 1.0, 1.0),
                    });
                }
            }
        }
        let k = if self.paused { 0.0 } else { dt };
        for p in &mut self.particles {
            p.pos += p.vel * k;
            p.age += k;
        }
        self.particles.retain(|p| p.age < p.life);
        if self.particles.len() > 4000 {
            let n = self.particles.len() - 4000;
            self.particles.drain(0..n);
        }
        for b in &mut self.blasts {
            b.pos += b.vel * k;
            b.age += k;
        }
        self.blasts.retain(|b| b.age < 1.6);
        for p in &mut self.popups {
            p.age += k;
        }
        self.popups.retain(|p| p.age < 1.4);
        for t in &mut self.toasts {
            t.age += dt;
        }
        self.toasts.retain(|t| t.age < 3.0);
        self.damage_flash = (self.damage_flash - dt * 1.8).max(0.0);
        self.shake = (self.shake - dt * 2.5).max(0.0);
        self.flash = (self.flash - dt * 2.5).max(0.0);
        self.hit_marker = (self.hit_marker - dt * 5.0).max(0.0);
        self.muzzle = (self.muzzle - dt * 4.0).max(0.0);
    }

    /// The camera for the play screen: the cockpit, or a chase view after death.
    fn play_camera(&mut self) -> CamView {
        if let Some((p, f, u)) = self.death_cam {
            let t = self.death_t;
            let back = 1.2 + 2.2 * (1.0 - (-t * 0.8).exp());
            let a = t * 0.25;
            let r = f.cross(u).normalize_or_zero();
            let dir = (f * a.cos() + r * a.sin()).normalize_or_zero();
            let pos = p - dir * back + u * (0.5 * back * 0.4);
            return view_basis(pos, p - pos, u, FOVY);
        }
        let pl = &self.game.player;
        let mut f = g(pl.att.fwd);
        let mut u = g(pl.att.up);
        if self.shake > 0.0 {
            let s = self.shake * self.shake * 0.02;
            let j = self.rng.unit() * s;
            f = (f + j).normalize();
            u = (u + self.rng.unit() * s).normalize();
        }
        view_basis(g(pl.body.pos), f, u, FOVY)
    }
}

// ---------------------------------------------------------------------------
// Rendering

struct Gfx {
    mats: Materials,
    sphere: SphereTpl,
    sphere_lo: SphereTpl,
    sphere_hi: SphereTpl,
    stars: Vec<Star>,
    drone: Vec<(Vec3, Vec3, Vec3, Vec3, Color)>,
    gunship: Vec<(Vec3, Vec3, Vec3, Vec3, Color)>,
    batch: Batch,
}

/// Background: stars, the distant sun, the bodies (lit) and faint moon orbits.
fn draw_backdrop(gfx: &mut Gfx, cam: &CamView, world: &World3, t: f32) {
    set_camera(&camera3d(cam));
    let px = cam.px_world;
    let ld = light_dir();

    // 1. stars (additive, no depth write -> always behind)
    gl_use_material(&gfx.mats.glow);
    for s in &gfx.stars {
        let p = cam.pos + s.dir * 1500.0;
        billboard(&mut gfx.batch, cam, p, s.size * px * 1500.0 * 1.6, s.col);
    }
    let sun = cam.pos + ld * 1500.0;
    billboard(&mut gfx.batch, cam, sun, 260.0, rgba(1.0, 0.85, 0.6, 0.35));
    billboard(&mut gfx.batch, cam, sun, 70.0, rgba(1.0, 0.95, 0.85, 1.0));
    billboard(&mut gfx.batch, cam, sun, 22.0, rgba(1.0, 1.0, 1.0, 1.0));
    gfx.batch.flush();

    // 2. bodies
    gfx.mats.lit.set_uniform("LightDir", ld);
    gfx.mats.lit.set_uniform("CamPos", cam.pos);
    gl_use_material(&gfx.mats.lit);
    for (i, b) in world.bodies.iter().enumerate() {
        let c = g(b.pos);
        let r = b.radius as f32;
        if i == KRONOS {
            let spin = t * 0.02;
            let (sn, cs) = spin.sin_cos();
            draw_sphere_lit(&mut gfx.batch, &gfx.sphere_hi, c, r, 0.0, |n| {
                kronos_color(vec3(n.x * cs - n.y * sn, n.x * sn + n.y * cs, n.z))
            });
            gfx.batch.flush();
        } else {
            draw_sphere_lit(&mut gfx.batch, &gfx.sphere, c, r, 0.0, |n| moon_color(i, n));
        }
    }
    gfx.batch.flush();
}

/// Atmosphere halo of Kronos and moon markers (after the opaque pass).
fn draw_body_glows(gfx: &mut Gfx, cam: &CamView, world: &World3) {
    let px = cam.px_world;
    for (i, b) in world.bodies.iter().enumerate() {
        let p = g(b.pos);
        let r = b.radius as f32;
        if i == KRONOS {
            billboard(&mut gfx.batch, cam, p, r * 1.22, rgba(0.95, 0.75, 0.5, 0.22));
            billboard(&mut gfx.batch, cam, p, r * 1.6, rgba(0.6, 0.55, 0.7, 0.10));
        } else {
            let dist = (p - cam.pos).length();
            let size = (r * 1.8).max(px * dist * 7.0);
            billboard(&mut gfx.batch, cam, p, size, with_a(body_base(i), 0.25));
        }
    }
}

fn moon_orbit_lines(gfx: &mut Gfx, cam: &CamView, alpha: f32) {
    for m in &arena::MOONS {
        let (n, q) = sim_demo::sim3d::plane_basis(m.incl_deg.to_radians(), m.node_deg.to_radians());
        let pts: Vec<Vec3> = (0..240)
            .map(|j| {
                let a = 2.0 * std::f64::consts::PI * j as f64 / 240.0;
                g(n * (m.orbit_radius * a.cos()) + q * (m.orbit_radius * a.sin()))
            })
            .collect();
        ribbon(&mut gfx.batch, cam, &pts, 1.2, true, |_| rgba(0.5, 0.65, 0.9, alpha));
    }
}

/// Local frame of an enemy: +X towards `look`.
fn enemy_frame(pos: Vec3, look: Vec3, spin: f32) -> Mat3 {
    let f = (look - pos).normalize_or_zero();
    let mut l = Vec3::Z.cross(f);
    if l.length_squared() < 1e-6 {
        l = Vec3::Y;
    }
    let l = l.normalize();
    let u = f.cross(l);
    let (s, c) = spin.sin_cos();
    Mat3::from_cols(f, l * c + u * s, u * c - l * s)
}

fn draw_play(gfx: &mut Gfx, app: &App, cam: &CamView) {
    let game = &app.game;
    let t = app.time;
    let world = &game.world;
    let player = g(game.player.body.pos);
    draw_backdrop(gfx, cam, world, t);

    // --- opaque: enemies, torpedo bodies, pick-ups
    gl_use_material(&gfx.mats.lit);
    for e in &game.enemies {
        let p = g(e.body.pos);
        let flash = if e.since_hit < 0.08 { 0.6 } else { 0.12 };
        match e.kind {
            EnemyKind::Drone => {
                let m = enemy_frame(p, player, t * 1.3 + e.id as f32);
                draw_sphere_lit(&mut gfx.batch, &gfx.sphere_lo, p, 0.16, flash, |n| {
                    if n.x > 0.75 {
                        rgba(1.0, 0.25, 0.1, 1.0)
                    } else if (n.z * 10.0).sin() > 0.6 {
                        rgba(0.40, 0.42, 0.46, 1.0)
                    } else {
                        rgba(0.70, 0.72, 0.78, 1.0)
                    }
                });
                for &(a, b, c, ins, col) in &gfx.drone {
                    gfx.batch.tri_lit(p + m * a, p + m * b, p + m * c, p + m * ins, col, flash);
                }
            }
            EnemyKind::Gunship => {
                let m = enemy_frame(p, player, 0.0);
                let axes = [m.x_axis * 0.62, m.y_axis * 0.3, m.z_axis * 0.24];
                draw_ellipsoid(&mut gfx.batch, &gfx.sphere, p - m.x_axis * 0.1, axes, flash, |n| {
                    if n.x > 0.85 {
                        rgba(1.0, 0.3, 0.12, 1.0)
                    } else if n.z.abs() < 0.12 {
                        rgba(0.65, 0.18, 0.12, 1.0)
                    } else {
                        rgba(0.62, 0.64, 0.70, 1.0)
                    }
                });
                for &(a, b, c, ins, col) in &gfx.gunship {
                    gfx.batch.tri_lit(p + m * a, p + m * b, p + m * c, p + m * ins, col, flash);
                }
            }
        }
    }
    for tp in &game.torpedoes {
        let p = g(tp.body.pos);
        draw_sphere_lit(&mut gfx.batch, &gfx.sphere_lo, p, 0.045, 0.6, |_| rgba(0.85, 0.9, 1.0, 1.0));
    }
    for (k, pk) in game.pickups.iter().enumerate() {
        let p = g(pk.body.pos);
        let col = pickup_color(pk.kind);
        let q = Quat::from_rotation_z(t * 1.6 + k as f32) * Quat::from_rotation_x(0.4);
        let w = 0.12;
        let ax = [q * vec3(w, 0.0, 0.0), q * vec3(0.0, w, 0.0), q * vec3(0.0, 0.0, w * 1.6)];
        for sx in [1.0f32, -1.0] {
            for sy in [1.0f32, -1.0] {
                for sz in [1.0f32, -1.0] {
                    let c = if sz > 0.0 { col } else { scale_rgb(col, 0.7) };
                    gfx.batch.tri_lit(p + ax[0] * sx, p + ax[1] * sy, p + ax[2] * sz, p, c, 0.5);
                }
            }
        }
    }
    gfx.batch.flush();

    // --- lines: orbits, laser, torpedo arc, bolt streaks
    gl_use_material(&gfx.mats.line);
    moon_orbit_lines(gfx, cam, 0.10);
    if let Some(f) = &app.forecast {
        draw_arc(gfx, cam, f, t);
    }
    for b in &game.bolts {
        let p = g(b.body.pos);
        let rv = (g(b.body.vel) - g(game.player.body.vel)).normalize_or_zero();
        let len = if b.heavy { 0.5 } else { 0.35 };
        ribbon(&mut gfx.batch, cam, &[p - rv * len, p], if b.heavy { 5.0 } else { 3.5 }, false, |i| {
            with_a(PLASMA, if i == 0 { 0.0 } else { 0.9 })
        });
    }
    gfx.batch.flush();

    // laser beams from the gun ports (world-width beams)
    if game.laser.firing && game.alive() {
        let end = g(game.laser.end);
        let flick = 0.85 + 0.15 * (t * 70.0).sin();
        for &(x, y) in &PORTS_NDC {
            let port = unproject_ndc(cam, x, y, 0.4);
            let far = 1.0 / (1.0 + (end - port).length() * 0.05);
            beam(&mut gfx.batch, cam, port, end, 0.028, with_a(LASER, 0.55 * flick), with_a(LASER, 0.45 * far));
            beam(&mut gfx.batch, cam, port, end, 0.008, rgba(0.9, 1.0, 1.0, 1.0), rgba(0.85, 1.0, 1.0, 0.8));
        }
        gfx.batch.flush();
    }

    // --- glows
    gl_use_material(&gfx.mats.glow);
    draw_body_glows(gfx, cam, world);
    for e in &game.enemies {
        let p = g(e.body.pos);
        let to_p = (player - p).normalize_or_zero();
        let pulse = 0.8 + 0.2 * (t * 6.0 + e.id as f32).sin();
        match e.kind {
            EnemyKind::Drone => {
                billboard(&mut gfx.batch, cam, p + to_p * 0.17, 0.12 * pulse, rgba(1.0, 0.3, 0.1, 0.9));
                let m = enemy_frame(p, player, t * 1.3 + e.id as f32);
                let blink = ((t * 2.0 + e.id as f32 * 0.37).fract() < 0.25) as i32 as f32;
                for k in 0..4 {
                    let a = PI / 4.0 + k as f32 * PI / 2.0;
                    let tip = p + m * (vec3(-0.22, 0.0, 0.0) + vec3(0.0, a.cos(), a.sin()) * 0.42);
                    let c = if k % 2 == 0 { rgba(1.0, 0.25, 0.2, 1.0) } else { rgba(0.9, 0.95, 1.0, 1.0) };
                    billboard(&mut gfx.batch, cam, tip, 0.035 + 0.04 * blink, with_a(c, 0.5 + 0.5 * blink));
                }
                billboard(&mut gfx.batch, cam, p - to_p * 0.33, 0.1 + 0.1 * (e.thrust.norm() as f32 / 5.0), rgba(1.0, 0.55, 0.2, 0.7));
            }
            EnemyKind::Gunship => {
                billboard(&mut gfx.batch, cam, p + to_p * 0.55, 0.22 * pulse, rgba(1.0, 0.3, 0.1, 0.9));
                let m = enemy_frame(p, player, 0.0);
                for sy in [1.0f32, -1.0] {
                    billboard(&mut gfx.batch, cam, p + m * vec3(-0.75, 0.3 * sy, 0.0), 0.2, rgba(1.0, 0.5, 0.2, 0.7));
                }
            }
        }
        if e.since_hit < 0.1 {
            billboard(&mut gfx.batch, cam, p, e.kind.radius() as f32 * 1.6, rgba(0.6, 0.9, 1.0, 0.5));
        }
    }
    for b in &game.bolts {
        let p = g(b.body.pos);
        let s = if b.heavy { 1.4 } else { 1.0 };
        billboard(&mut gfx.batch, cam, p, 0.2 * s, rgba(1.0, 0.3, 0.1, 0.55));
        billboard(&mut gfx.batch, cam, p, 0.07 * s, rgba(1.0, 0.85, 0.6, 1.0));
    }
    for tp in &game.torpedoes {
        let p = g(tp.body.pos);
        let fl = 0.85 + 0.15 * (t * 40.0).sin();
        billboard(&mut gfx.batch, cam, p, 0.35 * fl, rgba(0.5, 0.8, 1.0, 0.7));
        billboard(&mut gfx.batch, cam, p, 0.1, rgba(1.0, 1.0, 1.0, 1.0));
    }
    for (k, pk) in game.pickups.iter().enumerate() {
        let p = g(pk.body.pos);
        let pulse = 0.75 + 0.25 * (t * 4.0 + k as f32).sin();
        let dist = (p - cam.pos).length();
        billboard(&mut gfx.batch, cam, p, (0.4f32).max(cam.px_world * dist * 10.0), with_a(pickup_color(pk.kind), 0.6 * pulse));
    }
    for pa in &app.particles {
        let k = pa.age / pa.life;
        let col = Color::new(pa.col.r, pa.col.g * (1.0 - 0.4 * k), pa.col.b * (1.0 - 0.6 * k), (1.0 - k) * 0.85);
        billboard(&mut gfx.batch, cam, pa.pos, pa.size * (1.0 + 1.5 * k), col);
    }
    for b in &app.blasts {
        let k = (b.age / 1.6).min(1.0);
        let grow = 1.0 - (1.0 - k).powi(3);
        let r = b.size * (0.25 + 0.9 * grow);
        let fade = (1.0 - k).powf(1.5);
        billboard(&mut gfx.batch, cam, b.pos, r * 1.6, rgba(1.0, 0.5, 0.18, 0.7 * fade));
        billboard(&mut gfx.batch, cam, b.pos, r * 0.8, rgba(1.0, 0.85, 0.55, fade));
        if b.age < 0.12 {
            billboard(&mut gfx.batch, cam, b.pos, b.size * 2.5, rgba(1.0, 0.95, 0.85, 1.0 - b.age / 0.12));
        }
    }
    if app.muzzle > 0.0 && app.death_cam.is_none() {
        let (x, y) = (0.0, -0.43);
        let p = unproject_ndc(cam, x, y, 0.4);
        billboard(&mut gfx.batch, cam, p, 0.12 * app.muzzle, rgba(0.6, 0.85, 1.0, app.muzzle));
    }
    if game.laser.firing && game.alive() {
        for &(x, y) in &PORTS_NDC {
            let port = unproject_ndc(cam, x, y, 0.4);
            billboard(&mut gfx.batch, cam, port, 0.05, rgba(0.6, 0.95, 1.0, 0.9));
        }
        if game.laser.hit_enemy.is_some() || game.laser.hit_body.is_some() {
            let e = g(game.laser.end);
            billboard(&mut gfx.batch, cam, e, 0.18 + 0.05 * (t * 50.0).sin(), rgba(0.7, 0.95, 1.0, 0.9));
        }
    }
    gfx.batch.flush();

    // shock rings (lines, after glows so they sit on top)
    gl_use_material(&gfx.mats.line);
    for b in &app.blasts {
        let k = (b.age / 0.9).min(1.0);
        if k < 1.0 {
            let r = b.size * (0.3 + 1.8 * k);
            ribbon(&mut gfx.batch, cam, &ring_pts(cam, b.pos, r, 48), 3.0, true, |_| rgba(1.0, 0.75, 0.45, 0.8 * (1.0 - k)));
        }
    }
    gfx.batch.flush();
}

/// The torpedo prediction arc: a dashed glowing ribbon bent by gravity, with
/// one-second ticks, the impact cross and the predicted hit.
fn draw_arc(gfx: &mut Gfx, cam: &CamView, f: &Forecast, t: f32) {
    let pts: Vec<Vec3> = f.path.points.iter().map(|p| g(*p)).collect();
    let n = pts.len().max(2) as f32;
    // soft wide glow
    ribbon(&mut gfx.batch, cam, &pts, 11.0, false, |i| {
        let k = i as f32 / n;
        with_a(ARC, 0.18 * (1.0 - k * 0.8))
    });
    // dashed core, dashes flow outwards
    ribbon(&mut gfx.batch, cam, &pts, 3.5, false, |i| {
        let k = i as f32 / n;
        let dash = ((i as f32 * 0.5 - t * 9.0).rem_euclid(6.0) < 3.6) as i32 as f32;
        with_a(mix(ARC, rgba(1.0, 0.45, 0.2, 1.0), k * 0.6), (0.35 + 0.65 * dash) * (1.0 - 0.6 * k))
    });
    // one tick per real second of flight (12-step samples; 1 s = 500 steps)
    let per_sec = (1.0 / arena::REAL_PER_STEP / 12.0).round() as usize;
    gfx.batch.flush();
    gl_use_material(&gfx.mats.glow);
    for (k, p) in pts.iter().enumerate().skip(per_sec).step_by(per_sec.max(1)) {
        let dist = (*p - cam.pos).length();
        billboard(&mut gfx.batch, cam, *p, (dist * cam.px_world * 9.0).max(0.03), with_a(ARC, 0.9 - 0.1 * (k / per_sec) as f32));
    }
    if let Some((_, at, _)) = f.hit {
        let p = g(at);
        let dist = (p - cam.pos).length();
        let pulse = 0.75 + 0.25 * (t * 8.0).sin();
        billboard(&mut gfx.batch, cam, p, (dist * cam.px_world * 30.0).max(BLAST_RADIUS as f32) * pulse, rgba(0.4, 1.0, 0.5, 0.6));
    }
    if let Some((at, _)) = f.path.impact {
        let p = g(at);
        let dist = (p - cam.pos).length();
        billboard(&mut gfx.batch, cam, p, (dist * cam.px_world * 24.0).max(0.2), rgba(1.0, 0.25, 0.15, 0.8));
    }
    gfx.batch.flush();
    gl_use_material(&gfx.mats.line);
    if let Some((_, at, _)) = f.hit {
        let p = g(at);
        ribbon(&mut gfx.batch, cam, &ring_pts(cam, p, BLAST_RADIUS as f32, 40), 2.5, true, |_| rgba(0.45, 1.0, 0.55, 0.95));
    }
}

// ---------------------------------------------------------------------------
// HUD (2D, after set_default_camera)

// UI font: a subset of Noto Sans SC (SIL OFL 1.1) holding printable ASCII plus every
// Chinese character used in this file. Regenerate with scripts/make-ui-font.sh after
// adding new UI text.
static UI_FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/NotoSansSC-UI.ttf");

/// Every character used by the UI is in this source file, so pre-cache from it.
const UI_TEXT_CHARS: &str = include_str!("orbit-game.rs");

thread_local! {
    /// (base size, font) pairs, smallest first; each has its own glyph atlas.
    static UI_FONTS: std::cell::RefCell<Vec<(u16, Font)>> = const { std::cell::RefCell::new(Vec::new()) };
}

const TITLE: &str = "轨道猎手";
const TITLE_SIZE: u16 = 120;
/// Glyphs are rasterised at a few base sizes only and scaled to the requested
/// size. macroquad 0.4's atlas can grow without bound when thousands of glyphs
/// are packed into one atlas (a 2-pixel gap is not accounted for when a row
/// fills up, and every growth re-packs everything), so each base size gets its
/// own font object and atlas with only a few hundred glyphs.
const BASE_SIZES: [u16; 3] = [16, 24, 44];

/// Load the UI font once at start-up and pre-rasterise every glyph the UI uses.
fn init_ui_font() {
    let mut chars: Vec<char> = UI_TEXT_CHARS.chars().filter(|c| !c.is_ascii()).chain((0x20u8..0x7f).map(char::from)).collect();
    chars.sort_unstable();
    chars.dedup();
    let mut fonts = Vec::new();
    for base in BASE_SIZES {
        let mut font = load_ttf_font_from_bytes(UI_FONT_BYTES).expect("embedded UI font");
        font.set_filter(FilterMode::Linear);
        font.populate_font_cache(&chars, base);
        fonts.push((base, font));
    }
    let mut font = load_ttf_font_from_bytes(UI_FONT_BYTES).expect("embedded UI font");
    font.set_filter(FilterMode::Linear);
    let title: Vec<char> = TITLE.chars().collect();
    font.populate_font_cache(&title, TITLE_SIZE);
    fonts.push((TITLE_SIZE, font));
    UI_FONTS.with(|f| *f.borrow_mut() = fonts);
}

/// Font, base size and scale for drawing at `size` logical pixels.
fn ui_font(size: f32) -> (Font, u16, f32) {
    UI_FONTS.with(|f| {
        let f = f.borrow();
        assert!(!f.is_empty(), "init_ui_font() not called");
        let (base, font) = f.iter().find(|(b, _)| size <= *b as f32 + 0.5).unwrap_or(&f[f.len() - 1]);
        (font.clone(), *base, size / *base as f32)
    })
}

fn measure(s: &str, size: f32) -> TextDimensions {
    let (font, base, scale) = ui_font(size);
    measure_text(s, Some(&font), base, scale)
}

fn text(s: &str, x: f32, y: f32, size: f32, col: Color) -> TextDimensions {
    let (font, base, scale) = ui_font(size);
    let p = TextParams {
        font: Some(&font),
        font_size: base,
        font_scale: scale,
        color: rgba(0.0, 0.0, 0.0, 0.7 * col.a),
        ..Default::default()
    };
    draw_text_ex(s, x + 1.5, y + 1.5, p.clone());
    draw_text_ex(s, x, y, TextParams { color: col, ..p })
}

fn text_centered(s: &str, cx: f32, y: f32, size: f32, col: Color) {
    let dim = measure(s, size);
    text(s, cx - dim.width / 2.0, y, size, col);
}

fn text_right(s: &str, rx: f32, y: f32, size: f32, col: Color) {
    let dim = measure(s, size);
    text(s, rx - dim.width, y, size, col);
}

/// Display names (the physics core keeps English identifiers).
fn zh_body(name: &str) -> &str {
    match name {
        "Kronos" => "克洛诺斯",
        "Eos" => "伊俄斯",
        "Talos" => "塔洛斯",
        other => other,
    }
}

fn panel(x: f32, y: f32, w: f32, h: f32) {
    draw_rectangle(x, y, w, h, rgba(0.02, 0.05, 0.10, 0.62));
    draw_rectangle_lines(x, y, w, h, 1.5, rgba(0.35, 0.7, 1.0, 0.35));
    draw_rectangle(x, y, 3.0, h, rgba(0.45, 0.85, 1.0, 0.8));
}

fn overlay_box(lines: &[(&str, f32, Color)], sw: f32, sh: f32) {
    let h: f32 = lines.iter().map(|l| l.1 * 1.35).sum::<f32>() + 40.0;
    let w = 640.0f32.min(sw - 40.0);
    let x = (sw - w) / 2.0;
    let y = (sh - h) / 2.0 - 60.0;
    draw_rectangle(0.0, 0.0, sw, sh, rgba(0.0, 0.0, 0.02, 0.35));
    panel(x, y, w, h);
    let mut cy = y + 26.0;
    for (s, size, col) in lines {
        cy += size * 1.0;
        text_centered(s, sw / 2.0, cy, *size, *col);
        cy += size * 0.35;
    }
}

/// Horizontal bar with label and value.
fn bar(x: f32, y: f32, w: f32, label: &str, frac: f32, col: Color, value: &str) {
    text(label, x, y + 13.0, 16.0, HUD_DIM);
    let bx = x + 64.0;
    let bw = w - 64.0 - 46.0;
    draw_rectangle(bx, y + 1.0, bw, 14.0, rgba(0.08, 0.12, 0.18, 0.95));
    draw_rectangle(bx, y + 1.0, bw * frac.clamp(0.0, 1.0), 14.0, col);
    // segment ticks
    for k in 1..10 {
        let xx = bx + bw * k as f32 / 10.0;
        draw_line(xx, y + 1.0, xx, y + 15.0, 1.0, rgba(0.0, 0.0, 0.0, 0.35));
    }
    draw_rectangle_lines(bx, y + 1.0, bw, 14.0, 1.0, rgba(0.5, 0.75, 1.0, 0.45));
    text_right(value, x + w, y + 13.0, 16.0, WHITE);
}

/// Screen-space dashboard outline (shared by drawing and layout).
fn dash_top(sw: f32, sh: f32) -> f32 {
    sh - (sh * 0.15).clamp(96.0, 130.0).min(sw * 0.2)
}

/// 2D cockpit: canopy struts, top frame and the instrument panel silhouette.
fn draw_cockpit(sw: f32, sh: f32, shake: Vec2) {
    let o = shake;
    let frame = rgba(0.035, 0.04, 0.055, 0.97);
    let edge = rgba(0.35, 0.55, 0.75, 0.55);
    let dy = dash_top(sw, sh);
    // top canopy bow
    let top = [vec2(0.0, 0.0) + o, vec2(sw, 0.0) + o, vec2(sw * 0.82, 30.0) + o, vec2(sw * 0.18, 30.0) + o];
    draw_triangle(top[0], top[1], top[2], frame);
    draw_triangle(top[0], top[2], top[3], frame);
    draw_line(top[3].x, top[3].y, top[2].x, top[2].y, 2.0, edge);
    // side struts: from the top corners down to the dashboard
    for s in [-1.0f32, 1.0] {
        let x0 = if s < 0.0 { 0.0 } else { sw };
        let p = |x: f32, y: f32| vec2(x0 - s * x, y) + o;
        let a = p(0.0, 0.0);
        let b = p(sw * 0.18, 30.0);
        let c = p(sw * 0.075, dy + 12.0);
        let d = p(0.0, dy + 40.0);
        draw_triangle(a, b, c, frame);
        draw_triangle(a, c, d, frame);
        draw_line(b.x, b.y, c.x, c.y, 2.0, edge);
        // inner strut highlight
        let b2 = p(sw * 0.165, 30.0);
        let c2 = p(sw * 0.065, dy + 12.0);
        draw_line(b2.x, b2.y, c2.x, c2.y, 1.0, rgba(0.5, 0.7, 0.9, 0.18));
    }
    // dashboard: a raised centre console
    let pts = [
        vec2(0.0, dy + 40.0),
        vec2(sw * 0.075, dy + 12.0),
        vec2(sw * 0.30, dy + 4.0),
        vec2(sw * 0.38, dy - 14.0),
        vec2(sw * 0.62, dy - 14.0),
        vec2(sw * 0.70, dy + 4.0),
        vec2(sw * 0.925, dy + 12.0),
        vec2(sw, dy + 40.0),
    ];
    let bottom = vec2(sw * 0.5, sh + 40.0) + o;
    for k in 0..pts.len() - 1 {
        draw_triangle(pts[k] + o, pts[k + 1] + o, bottom, frame);
    }
    draw_triangle(pts[0] + o, vec2(0.0, sh) + o, bottom, frame);
    draw_triangle(pts[pts.len() - 1] + o, vec2(sw, sh) + o, bottom, frame);
    for k in 0..pts.len() - 1 {
        let (a, b) = (pts[k] + o, pts[k + 1] + o);
        draw_line(a.x, a.y, b.x, b.y, 2.0, edge);
    }
    // gun barrels at the ports
    for &(x, y) in &PORTS_NDC {
        let px = (x + 1.0) * 0.5 * sw + o.x;
        let py = (1.0 - y) * 0.5 * sh + o.y;
        let dir = vec2(sw * 0.5 - px, sh * 0.5 - py).normalize();
        let perp = vec2(-dir.y, dir.x);
        let base = vec2(px, py) - dir * 70.0;
        let tip = vec2(px, py);
        let c = rgba(0.10, 0.11, 0.14, 1.0);
        draw_triangle(base + perp * 11.0, base - perp * 11.0, tip - perp * 5.0, c);
        draw_triangle(base + perp * 11.0, tip - perp * 5.0, tip + perp * 5.0, c);
        draw_line(base.x + perp.x * 11.0, base.y + perp.y * 11.0, tip.x + perp.x * 5.0, tip.y + perp.y * 5.0, 1.5, edge);
        draw_circle(tip.x, tip.y, 4.0, rgba(0.05, 0.05, 0.07, 1.0));
    }
}

fn draw_crosshair(cx: f32, cy: f32, on_target: bool, hit: f32, heat_lock: bool) {
    let col = if heat_lock {
        with_a(RED, 0.7)
    } else if on_target {
        rgba(1.0, 0.4, 0.3, 0.95)
    } else {
        with_a(HUD, 0.9)
    };
    let r = 14.0;
    for k in 0..4 {
        let a = k as f32 * PI / 2.0;
        let d = vec2(a.cos(), a.sin());
        draw_line(cx + d.x * (r - 6.0), cy + d.y * (r - 6.0), cx + d.x * (r + 8.0), cy + d.y * (r + 8.0), 2.0, col);
    }
    draw_circle(cx, cy, 1.8, col);
    // arc segments
    for k in 0..4 {
        let a0 = PI / 4.0 + k as f32 * PI / 2.0 - 0.35;
        for j in 0..6 {
            let a = a0 + j as f32 * 0.7 / 6.0;
            let b = a + 0.7 / 6.0;
            draw_line(cx + a.cos() * 24.0, cy + a.sin() * 24.0, cx + b.cos() * 24.0, cy + b.sin() * 24.0, 1.5, with_a(col, 0.6));
        }
    }
    if hit > 0.0 {
        let c = rgba(1.0, 1.0, 1.0, hit);
        for k in 0..4 {
            let a = PI / 4.0 + k as f32 * PI / 2.0;
            let d = vec2(a.cos(), a.sin());
            draw_line(cx + d.x * 8.0, cy + d.y * 8.0, cx + d.x * 16.0, cy + d.y * 16.0, 2.5, c);
        }
    }
}

fn corner_brackets(c: Vec2, r: f32, col: Color, th: f32) {
    let l = (r * 0.45).max(6.0);
    for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let p = c + vec2(sx * r, sy * r);
        draw_line(p.x, p.y, p.x - sx * l, p.y, th, col);
        draw_line(p.x, p.y, p.x, p.y - sy * l, th, col);
    }
}

fn edge_arrow(sw: f32, sh: f32, s: Vec2, front: bool, col: Color, label: &str, t: f32, inset: f32) {
    let center = vec2(sw / 2.0, sh / 2.0);
    let mut dir = s - center;
    if !front {
        dir = -dir;
    }
    if dir.length() < 1e-3 {
        dir = vec2(0.0, 1.0);
    }
    let dir = dir.normalize();
    let hw = sw / 2.0 - inset - sw * 0.09;
    let hh = (sh / 2.0 - inset).min(dash_top(sw, sh) - sh / 2.0 - 24.0);
    let k = (hw / dir.x.abs().max(1e-4)).min(hh / dir.y.abs().max(1e-4));
    let tip = center + dir * k;
    let perp = vec2(-dir.y, dir.x);
    let pulse = 1.0 + 0.12 * (t * 5.0).sin();
    let a = tip + dir * 13.0 * pulse;
    let b = tip - dir * 9.0 + perp * 10.0 * pulse;
    let c = tip - dir * 9.0 - perp * 10.0 * pulse;
    draw_triangle(a, b, c, with_a(col, 0.85));
    draw_triangle_lines(a, b, c, 1.5, WHITE);
    let dimn = measure(label, 15.0);
    let lp = tip - dir * (22.0 + dimn.width * 0.5 * dir.x.abs() + 8.0 * dir.y.abs()) - vec2(dimn.width / 2.0, -5.0);
    text(label, lp.x, lp.y, 15.0, col);
}

fn draw_radar(game: &Game, cx: f32, cy: f32, r: f32, t: f32) {
    draw_circle(cx, cy, r + 4.0, rgba(0.01, 0.03, 0.05, 0.95));
    draw_circle(cx, cy, r, rgba(0.02, 0.10, 0.12, 0.95));
    for k in 1..=3 {
        draw_circle_lines(cx, cy, r * k as f32 / 3.0, 1.0, rgba(0.3, 0.9, 0.8, 0.22));
    }
    draw_line(cx - r, cy, cx + r, cy, 1.0, rgba(0.3, 0.9, 0.8, 0.18));
    draw_line(cx, cy - r, cx, cy + r, 1.0, rgba(0.3, 0.9, 0.8, 0.18));
    // sweep
    let sa = t * 2.0;
    for j in 0..12 {
        let a = sa - j as f32 * 0.05;
        draw_line(cx, cy, cx + a.cos() * r, cy + a.sin() * r, 2.0, rgba(0.3, 1.0, 0.8, 0.12 * (1.0 - j as f32 / 12.0)));
    }
    draw_circle_lines(cx, cy, r, 1.5, rgba(0.4, 0.95, 0.85, 0.6));
    let pl = &game.player;
    let range = 12.0f32;
    let to_radar = |w: V3| -> (Vec2, f32, bool) {
        let rel = w - pl.body.pos;
        let l = pl.att.to_local(rel);
        let mut v = vec2(l.y as f32, -l.x as f32) / range * r;
        let clipped = v.length() > r;
        if clipped {
            v = v.normalize() * r;
        }
        let h = (l.z as f32 / range * r).clamp(-r * 0.6, r * 0.6);
        (vec2(cx, cy) + v, h, clipped)
    };
    // Kronos direction marker on the rim
    let (kp, _, _) = to_radar(game.world.bodies[KRONOS].pos);
    let kd = (kp - vec2(cx, cy)).normalize_or_zero();
    let km = vec2(cx, cy) + kd * (r - 3.0);
    draw_circle(km.x, km.y, 5.0, rgba(0.9, 0.7, 0.45, 0.9));
    for pk in &game.pickups {
        let (p, h, _) = to_radar(pk.body.pos);
        draw_circle(p.x, p.y - h, 2.5, pickup_color(pk.kind));
    }
    for b in &game.bolts {
        let (p, h, clipped) = to_radar(b.body.pos);
        if !clipped {
            draw_circle(p.x, p.y - h, 1.5, PLASMA);
        }
    }
    for e in &game.enemies {
        let (p, h, clipped) = to_radar(e.body.pos);
        let col = if e.kind == EnemyKind::Gunship { rgba(1.0, 0.5, 0.2, 1.0) } else { RED };
        draw_line(p.x, p.y, p.x, p.y - h, 1.5, with_a(col, 0.7));
        draw_circle(p.x, p.y, 1.5, with_a(col, 0.6));
        let size = if e.kind == EnemyKind::Gunship { 5.0 } else { 3.5 };
        if clipped {
            draw_circle_lines(p.x, p.y - h, size, 1.5, col);
        } else {
            draw_circle(p.x, p.y - h, size, col);
        }
    }
    // own ship
    draw_triangle(vec2(cx, cy - 6.0), vec2(cx - 4.5, cy + 4.0), vec2(cx + 4.5, cy + 4.0), WHITE);
    text_centered("雷达", cx, cy + r + 18.0, 14.0, HUD_DIM);
}

fn draw_hud(app: &App, cam: &CamView) {
    set_default_camera();
    gl_use_default_material();
    let sw = screen_width();
    let sh = screen_height();
    let game = &app.game;
    let pl = &game.player;
    let t = app.time;
    let mat = camera3d(cam).matrix();
    let alive = game.alive();
    let cx = sw / 2.0;
    let cy = sh / 2.0;
    let pp = pl.body.pos;

    // --- body labels
    for b in game.world.bodies.iter() {
        let p = g(b.pos);
        let (s, front) = project(&mat, p + cam.up * (b.radius as f32 * 1.15));
        if front && s.x > 0.0 && s.y > 40.0 && s.x < sw && s.y < dash_top(sw, sh) {
            text_centered(zh_body(&b.name), s.x, s.y - 4.0, 15.0, rgba(0.8, 0.85, 0.95, 0.7));
        }
    }

    // --- popups
    for p in &app.popups {
        let (s, front) = project(&mat, p.pos);
        if front {
            let a = 1.0 - p.age / 1.4;
            text_centered(&p.text, s.x, s.y - 24.0 - p.age * 40.0, 24.0, with_a(p.col, a));
        }
    }

    // --- pickups labels when close
    for pk in &game.pickups {
        let d = (pk.body.pos - pp).norm() as f32;
        if d < 6.0 && pk.age > 0.3 {
            let (s, front) = project(&mat, g(pk.body.pos));
            if front && s.y < dash_top(sw, sh) - 10.0 {
                let name = match pk.kind {
                    PickupKind::Hull => "船体补给",
                    PickupKind::Torpedoes => "鱼雷补给",
                    PickupKind::Fuel => "燃料补给",
                };
                text_centered(&format!("{name} {d:.1}"), s.x, s.y - 18.0, 14.0, pickup_color(pk.kind));
            }
        }
    }

    // --- cockpit frame and instruments
    let shake_px = if app.shake > 0.0 { vec2((t * 63.0).sin(), (t * 71.0).cos()) * app.shake * 7.0 } else { Vec2::ZERO };
    if app.death_cam.is_none() {
        draw_cockpit(sw, sh, shake_px);
        let dy = dash_top(sw, sh) + shake_px.y;
        let o = shake_px.x;
        // left MFD: shield / hull / heat
        let lw = (sw * 0.26).clamp(250.0, 330.0);
        let lx = sw * 0.075 + 18.0 + o;
        let ly = dy + 22.0;
        let rw = lw;
        let rx = sw - sw * 0.075 - 18.0 - rw + o;
        for x in [lx, rx] {
            draw_rectangle(x - 10.0, ly - 9.0, lw + 20.0, 78.0, rgba(0.01, 0.025, 0.04, 0.95));
            draw_rectangle_lines(x - 10.0, ly - 9.0, lw + 20.0, 78.0, 1.5, rgba(0.3, 0.6, 0.8, 0.45));
        }
        let shield_col = rgba(0.35, 0.75, 1.0, 1.0);
        let hull_frac = (pl.hull / HULL_MAX) as f32;
        let hull_col = if hull_frac > 0.5 { GREEN } else if hull_frac > 0.25 { AMBER } else { RED };
        bar(lx, ly, lw, "护盾", (pl.shield / SHIELD_MAX) as f32, shield_col, &format!("{:.0}", pl.shield));
        bar(lx, ly + 24.0, lw, "船体", hull_frac, hull_col, &format!("{:.0}", pl.hull));
        let heat_col = if pl.overheat > 0.0 {
            if (t * 6.0).fract() < 0.5 { RED } else { rgba(0.6, 0.1, 0.1, 1.0) }
        } else {
            mix(rgba(0.4, 0.9, 1.0, 1.0), RED, (pl.heat as f32).powf(2.0))
        };
        let heat_label = if pl.overheat > 0.0 { "过热".to_string() } else { format!("{:.0}%", pl.heat * 100.0) };
        bar(lx, ly + 48.0, lw, "激光热量", pl.heat as f32, heat_col, &heat_label);
        // right MFD: torpedoes, fuel, speed, altitude
        text("鱼雷", rx, ly + 14.0, 16.0, HUD_DIM);
        for k in 0..pl.torpedoes.min(10) {
            let x = rx + 64.0 + k as f32 * 15.0;
            draw_rectangle(x, ly + 3.0, 10.0, 12.0, ARC);
            draw_triangle(vec2(x, ly + 3.0), vec2(x + 10.0, ly + 3.0), vec2(x + 5.0, ly - 2.0), ARC);
        }
        text_right(&format!("{}", pl.torpedoes), rx + rw, ly + 14.0, 16.0, WHITE);
        let fuel_frac = (pl.fuel / FUEL_MAX) as f32;
        let fuel_col = if fuel_frac > 0.3 { rgba(0.4, 0.7, 1.0, 1.0) } else { AMBER };
        bar(rx, ly + 24.0, rw, "燃料", fuel_frac, fuel_col, &format!("{:.0}", pl.fuel));
        let k = &game.world.bodies[KRONOS];
        let speed = (pl.body.vel - k.vel).norm();
        let (bi, alt) = game.world.nearest_surface(pp);
        let alt_col = if alt < 0.8 { RED } else { WHITE };
        text("速度", rx, ly + 62.0, 16.0, HUD_DIM);
        text(&format!("{speed:.2}"), rx + 44.0, ly + 62.0, 16.0, WHITE);
        text("高度", rx + rw * 0.42, ly + 62.0, 16.0, HUD_DIM);
        text(&format!("{:.2} {}", alt.max(0.0), zh_body(&game.world.bodies[bi].name)), rx + rw * 0.42 + 40.0, ly + 62.0, 16.0, alt_col);
        // radar in the centre console
        let rr = ((sh - dy) * 0.40).clamp(38.0, 56.0);
        draw_radar(game, cx + o, dy + rr - 2.0, rr, t);
        // hint strip on the console
        let hint = if app.demo {
            "演示模式：自动驾驶".to_string()
        } else if app.released {
            "鼠标已释放 · 单击或 Tab 继续驾驶".to_string()
        } else {
            "Tab 释放鼠标 · P 暂停 · R 重开".to_string()
        };
        text_centered(&hint, cx + o, 20.0 + shake_px.y, 13.0, with_a(HUD_DIM, 0.85));
    }

    if alive {
        // --- target lock: the enemy closest to the crosshair (in front), else nearest
        let fwd = pl.att.fwd;
        let mut lock: Option<(usize, f64)> = None;
        for (i, e) in game.enemies.iter().enumerate() {
            let rel = e.body.pos - pp;
            let ang = fwd.dot(rel.normalized()).clamp(-1.0, 1.0).acos();
            if lock.is_none_or(|(_, a)| ang < a) {
                lock = Some((i, ang));
            }
        }
        let on_target = game.laser.hit_enemy.is_some();
        let dash_y = dash_top(sw, sh);
        for (i, e) in game.enemies.iter().enumerate() {
            let p = g(e.body.pos);
            let dist = (e.body.pos - pp).norm() as f32;
            let (s, front) = project(&mat, p);
            let on = front && s.x > 30.0 && s.x < sw - 30.0 && s.y > 40.0 && s.y < dash_y - 20.0;
            let locked = lock.is_some_and(|(li, _)| li == i);
            let col = if e.kind == EnemyKind::Gunship { rgba(1.0, 0.55, 0.2, 1.0) } else { RED };
            let name = if e.kind == EnemyKind::Gunship { "重型炮艇" } else { "无人机" };
            if on {
                let (edge, _) = project(&mat, p + cam.up * e.kind.radius() as f32);
                let r = (edge - s).length().max(12.0) + 6.0;
                let frac = (e.hp / e.kind.max_hp()) as f32;
                if locked {
                    let pulse = 1.0 + 0.06 * (t * 6.0).sin();
                    corner_brackets(s, r * pulse, col, 2.0);
                    text(&format!("{name}  {dist:.1}"), s.x + r + 8.0, s.y - r + 12.0, 15.0, col);
                    text("锁定", s.x + r + 8.0, s.y - r + 30.0, 13.0, with_a(col, 0.8));
                    // HP bar
                    let bw = (r * 2.0).max(50.0);
                    draw_rectangle(s.x - bw / 2.0, s.y + r + 6.0, bw, 5.0, rgba(0.15, 0.05, 0.05, 0.9));
                    draw_rectangle(s.x - bw / 2.0, s.y + r + 6.0, bw * frac, 5.0, col);
                    draw_rectangle_lines(s.x - bw / 2.0, s.y + r + 6.0, bw, 5.0, 1.0, rgba(1.0, 0.8, 0.7, 0.5));
                    // torpedo lead indicator (straight-line extrapolation of the relative motion)
                    let rel = e.body.pos - pp;
                    let rv = e.body.vel - pl.body.vel;
                    if let Some((_, tt)) = combat::intercept(rel, rv, TORPEDO_SPEED) {
                        let lead = g(e.body.pos + rv * tt);
                        let (ls, lf) = project(&mat, lead);
                        if lf && (ls - s).length() > 3.0 {
                            draw_line(s.x, s.y, ls.x, ls.y, 1.0, rgba(1.0, 0.86, 0.35, 0.45));
                        }
                        if lf {
                            draw_circle_lines(ls.x, ls.y, 9.0, 1.8, ARC);
                            draw_circle(ls.x, ls.y, 1.8, ARC);
                        }
                    }
                } else {
                    corner_brackets(s, r, with_a(col, 0.6), 1.2);
                    let bw = (r * 1.6).max(30.0);
                    draw_rectangle(s.x - bw / 2.0, s.y + r + 4.0, bw * frac, 3.0, with_a(col, 0.8));
                    text(&format!("{dist:.1}"), s.x + r + 4.0, s.y + 5.0, 13.0, with_a(col, 0.8));
                }
            } else {
                edge_arrow(sw, sh, s, front, col, &format!("{name} {dist:.1}"), t, 46.0);
            }
        }

        draw_crosshair(cx, cy, on_target, app.hit_marker, pl.overheat > 0.0);
        if app.mouse_mode == MouseMode::Stick && !app.demo && !app.paused {
            let (mx, my) = mouse_position();
            draw_line(cx, cy, mx, my, 1.0, with_a(HUD, 0.35));
            draw_circle_lines(mx, my, 6.0, 1.5, with_a(HUD, 0.8));
            draw_circle_lines(cx, cy, sw.min(sh) * 0.5 * 0.06, 1.0, with_a(HUD, 0.25));
        }
    }

    // --- red flash when hit
    if app.damage_flash > 0.0 {
        let a = app.damage_flash * 0.45;
        draw_rectangle(0.0, 0.0, sw, sh, rgba(1.0, 0.05, 0.02, a * 0.35));
        let w = 90.0;
        for k in 0..6 {
            let f = a * (1.0 - k as f32 / 6.0) * 0.5;
            let d = k as f32 * w / 6.0;
            draw_rectangle(0.0, d, sw, w / 6.0, rgba(1.0, 0.0, 0.0, f));
            draw_rectangle(0.0, sh - d - w / 6.0, sw, w / 6.0, rgba(1.0, 0.0, 0.0, f));
            draw_rectangle(d, 0.0, w / 6.0, sh, rgba(1.0, 0.0, 0.0, f));
            draw_rectangle(sw - d - w / 6.0, 0.0, w / 6.0, sh, rgba(1.0, 0.0, 0.0, f));
        }
    }
    if app.flash > 0.0 {
        draw_rectangle(0.0, 0.0, sw, sh, rgba(1.0, 0.85, 0.6, (app.flash * 0.35).min(0.5)));
    }

    // --- top-left: wave / enemies / score; top-right: FPS
    panel(14.0, 40.0, 210.0, 86.0);
    text(&format!("第 {} / {} 波", game.wave, combat::WAVES), 28.0, 64.0, 20.0, HUD);
    text(&format!("剩余敌机  {}", game.enemies.len()), 28.0, 88.0, 17.0, WHITE);
    text(&format!("分数  {}", game.score), 28.0, 112.0, 17.0, WHITE);
    text_right(&format!("FPS {}", get_fps()), sw - 18.0, 58.0, 15.0, HUD_DIM);
    text_right(&format!("击毁 {}", game.kills), sw - 18.0, 78.0, 15.0, HUD_DIM);
    if app.show_arc && alive {
        text_right("弹道预测", sw - 18.0, 98.0, 15.0, ARC);
    }

    // --- warnings (centre, above the crosshair)
    let mut wy = sh * 0.27;
    let mut warn = |s: &str, col: Color, blink: bool| {
        if !blink || (t * 3.0).fract() < 0.7 {
            text_centered(s, cx, wy, 24.0, col);
        }
        wy += 30.0;
    };
    if alive {
        if game.lost_timer > 0.0 {
            warn(&format!("警告：远离克洛诺斯 {:.0}，{:.1} 秒后迷失深空", game.kronos_distance(), (LOST_GRACE - game.lost_timer).max(0.0)), RED, true);
        } else if game.kronos_distance() > LOST_RADIUS - 5.0 {
            warn("接近深空边界", AMBER, false);
        }
        let (_, alt) = game.world.nearest_surface(pp);
        if alt < 0.6 {
            warn("高度过低！", RED, true);
        }
        if pl.overheat > 0.0 {
            warn("激光过热", RED, true);
        }
        if pl.fuel <= 0.0 {
            warn("燃料耗尽", AMBER, false);
        }
        if let Some(f) = &app.forecast {
            if let Some((id, _, tt)) = f.hit {
                let name = match game.enemy(id).map(|e| e.kind) {
                    Some(EnemyKind::Gunship) => "重型炮艇",
                    _ => "无人机",
                };
                warn(&format!("预计命中{name} · {:.1} 秒", tt / TIME_SCALE), GREEN, false);
            } else if let Some((_, b)) = f.path.impact {
                warn(&format!("鱼雷将撞上{}", zh_body(&game.world.bodies[b].name)), AMBER, false);
            }
        }
    }
    // toasts
    let mut ty = 62.0;
    for to in &app.toasts {
        let a = (1.0 - (to.age - 2.2).max(0.0) / 0.8).clamp(0.0, 1.0);
        text_centered(&to.text, cx, ty, 18.0, with_a(to.col, a));
        ty += 24.0;
    }

    // --- overlays
    let dim = HUD_DIM;
    match &game.phase {
        Phase::Dead(cause) => {
            if app.death_t > 0.8 || app.demo {
                let reason = match cause {
                    DeathCause::Crash(b) => format!("撞上{}", zh_body(b)),
                    DeathCause::HullDestroyed => "船体被击毁".to_string(),
                    DeathCause::Lost => "迷失深空".to_string(),
                };
                let detail = match cause {
                    DeathCause::Crash(_) => "引力总是赢家。",
                    DeathCause::HullDestroyed => "护盾挡不住所有等离子弹。",
                    DeathCause::Lost => "离克洛诺斯太远，再也回不来了。",
                };
                let sc = format!("得分  {}    击毁  {}", game.score, game.kills);
                overlay_box(
                    &[("阵亡", 44.0, RED), (&reason, 28.0, WHITE), (detail, 18.0, dim), (&sc, 22.0, HUD), ("按 R 重新开始", 22.0, WHITE)],
                    sw,
                    sh,
                );
            }
        }
        Phase::WaveClear { timer, bonus } => {
            let l1 = format!("第 {} 波清除！", game.wave);
            let l2 = format!("剩余船体奖励  +{bonus}");
            let l3 = format!("分数  {}", game.score);
            let l4 = format!("按 Enter 迎接第 {} 波（{:.0} 秒后自动开始）", game.wave + 1, timer.ceil());
            overlay_box(&[(&l1, 40.0, GREEN), (&l2, 20.0, WHITE), (&l3, 26.0, HUD), (&l4, 18.0, dim)], sw, sh);
        }
        Phase::Victory { bonus } => {
            let l2 = format!("最后一波奖励  +{bonus}");
            let l3 = format!("总分  {}", game.score);
            overlay_box(
                &[
                    ("全部通关！", 44.0, GREEN),
                    ("克洛诺斯星域已肃清。", 20.0, dim),
                    (&l2, 20.0, WHITE),
                    (&l3, 30.0, HUD),
                    ("按 Enter 返回标题画面", 20.0, WHITE),
                ],
                sw,
                sh,
            );
        }
        Phase::Combat => {
            if app.paused {
                overlay_box(
                    &[
                        ("已暂停", 44.0, WHITE),
                        ("鼠标 俯仰/偏航   Q/E 滚转   W/S 主推进   A/D 空格/Ctrl RCS", 16.0, dim),
                        ("X 制动入圆轨道   左键 激光   右键 按住预测弹道，松开发射鱼雷", 16.0, dim),
                        ("Tab 释放鼠标   M 鼠标模式（锁定/摇杆）", 16.0, dim),
                        ("按 P / Esc 继续    按 R 重新开始", 20.0, WHITE),
                    ],
                    sw,
                    sh,
                );
            }
        }
    }
}

fn draw_title(gfx: &mut Gfx, app: &App) {
    let a = app.title_t * 0.04 + 0.15;
    let pos = vec3(a.cos() * 12.0, a.sin() * 12.0, 3.0);
    let fov = 50.0 * PI / 180.0;
    let base = view_basis(pos, -pos, Vec3::Z, fov);
    // aim left of and above Kronos so it sits to the right of the controls panel
    let target = -base.right * 3.3 + base.up * 0.9;
    let cam = view_basis(pos, target - pos, Vec3::Z, fov);
    let world = &app.title_world;
    draw_backdrop(gfx, &cam, world, app.title_t);
    gl_use_material(&gfx.mats.line);
    moon_orbit_lines(gfx, &cam, 0.3);
    gfx.batch.flush();
    gl_use_material(&gfx.mats.glow);
    draw_body_glows(gfx, &cam, world);
    gfx.batch.flush();

    set_default_camera();
    gl_use_default_material();
    let sw = screen_width();
    let sh = screen_height();
    let dim = rgba(0.65, 0.75, 0.88, 1.0);
    draw_rectangle(0.0, 0.0, sw, sh * 0.30, rgba(0.0, 0.0, 0.02, 0.35));
    let title = TITLE;
    let ts = (sw / 10.5).clamp(56.0, TITLE_SIZE as f32);
    let dimt = measure(title, ts);
    let ty = sh * 0.19;
    for k in 0..3 {
        let o = (k + 1) as f32 * 2.0;
        text(title, sw / 2.0 - dimt.width / 2.0 + o * 0.3, ty + o * 0.3, ts, rgba(1.0, 0.6, 0.25, 0.12));
    }
    text(title, sw / 2.0 - dimt.width / 2.0, ty, ts, WHITE);
    text_centered("ORBIT HUNTER", sw / 2.0, ty + 40.0, 26.0, AMBER);
    text_centered("在气态巨行星的真实 N 体引力场中格斗——鱼雷沿弯曲的轨道飞行", sw / 2.0, ty + 72.0, 18.0, HUD);

    let w = 560.0f32.min(sw * 0.5);
    let x = (sw * 0.06).max(16.0);
    let y = sh * 0.40;
    let rows = [
        ("鼠标", "俯仰 / 偏航（视角即机头方向）"),
        ("Q / E", "滚转"),
        ("W / S", "主推进 前 / 后"),
        ("A / D · 空格 / Ctrl", "侧向 / 上下 RCS"),
        ("X（按住）", "制动：回到圆轨道"),
        ("左键（按住）", "激光（注意热量）"),
        ("右键", "按住显示鱼雷弹道，松开发射"),
        ("Tab · M", "释放鼠标 · 鼠标模式"),
        ("P / Esc · R", "暂停 · 重新开始"),
    ];
    let h = rows.len() as f32 * 25.0 + 26.0;
    panel(x, y, w, h);
    for (k, (key, what)) in rows.iter().enumerate() {
        let yy = y + 30.0 + k as f32 * 25.0;
        text(key, x + 24.0, yy, 18.0, HUD);
        text(what, x + w * 0.42, yy, 18.0, WHITE);
    }
    if (app.title_t * 1.6).fract() < 0.7 {
        text_centered("按 Enter 开始", x + w / 2.0, y + h + 50.0, 30.0, rgba(1.0, 0.85, 0.4, 1.0));
    }
    text_centered("三波敌机：无人机、重型炮艇。击毁掉落补给晶体。燃料就是 Δv。", sw / 2.0, sh - 24.0, 16.0, dim);
}

// ---------------------------------------------------------------------------
// Screenshot

/// Read the current back buffer (physical pixels), flip to top-down rows and save as RGB PNG.
fn save_screenshot(path: &str) -> Result<(u32, u32), String> {
    unsafe {
        get_internal_gl().flush();
    }
    let (w, h) = miniquad::window::screen_size();
    let (w, h) = (w as i32, h as i32);
    let mut rgba_buf = vec![0u8; (w * h * 4) as usize];
    unsafe {
        use miniquad::gl;
        const GL_PACK_ALIGNMENT: u32 = 0x0D05;
        gl::glPixelStorei(GL_PACK_ALIGNMENT, 1);
        gl::glReadPixels(0, 0, w, h, gl::GL_RGBA, gl::GL_UNSIGNED_BYTE, rgba_buf.as_mut_ptr() as *mut _);
    }
    // GL rows are bottom-up: flip vertically, drop alpha.
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in (0..h).rev() {
        let row = &rgba_buf[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        for px in row.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
    }
    let file = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&rgb).map_err(|e| e.to_string())?;
    Ok((w as u32, h as u32))
}

// ---------------------------------------------------------------------------

async fn run(args: Args) {
    init_ui_font();
    prevent_quit(); // Esc pauses; closing the window is handled below
    let mut gfx = Gfx {
        mats: load_materials(),
        sphere: sphere_tpl(14, 24),
        sphere_lo: sphere_tpl(8, 12),
        sphere_hi: sphere_tpl(64, 96),
        stars: make_stars(),
        drone: drone_tris(),
        gunship: gunship_tris(),
        batch: Batch::new(),
    };
    let mut app = App::new(&args);
    if !args.demo {
        app.toast("第 1 波来袭".into(), AMBER);
    }
    loop {
        if is_quit_requested() {
            set_cursor_grab(false);
            show_mouse(true);
            break;
        }
        // Fixed timestep in demo/screenshot mode keeps captures deterministic.
        let dt = if args.frames.is_some() { 1.0 / 60.0 } else { get_frame_time().min(0.05) };
        app.update(dt);

        clear_background(rgba(0.004, 0.006, 0.015, 1.0));
        match app.screen {
            Screen::Title => draw_title(&mut gfx, &app),
            Screen::Playing => {
                let cam = app.play_camera();
                draw_play(&mut gfx, &app, &cam);
                draw_hud(&app, &cam);
            }
        }

        if let Some(n) = args.frames {
            if app.frame >= n {
                let shot = match &args.screenshot {
                    Some(path) => match save_screenshot(path) {
                        Ok((w, h)) => format!("screenshot {path} ({w}x{h})"),
                        Err(e) => {
                            eprintln!("failed to write screenshot: {e}");
                            std::process::exit(1);
                        }
                    },
                    None => "no screenshot".to_string(),
                };
                let gm = &app.game;
                let dead = match &gm.phase {
                    Phase::Dead(DeathCause::Crash(b)) => format!("yes (crashed into {b})"),
                    Phase::Dead(DeathCause::HullDestroyed) => "yes (hull destroyed)".to_string(),
                    Phase::Dead(DeathCause::Lost) => "yes (lost in deep space)".to_string(),
                    _ => "no".to_string(),
                };
                let screen = if app.screen == Screen::Title { "title" } else { "playing" };
                println!(
                    "orbit-game: screen {screen}, wave {}, kills {}, enemies left {}, hull {:.0}, shield {:.0}, torpedoes {}, fuel {:.1}, score {}, dead: {dead}, frames {}, {shot}",
                    gm.wave,
                    gm.kills,
                    gm.enemies.len(),
                    gm.player.hull,
                    gm.player.shield,
                    gm.player.torpedoes,
                    gm.player.fuel,
                    gm.score,
                    app.frame,
                );
                std::process::exit(0);
            }
        }
        next_frame().await;
    }
}
