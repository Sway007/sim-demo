//! Orbit Courier — a small 3D orbital-mechanics game (macroquad).
//!
//! Fly a test-particle ship through a real N-body solar system and collect
//! energy crystals with a limited delta-v budget. The predicted trajectory is
//! the main tool. Spec: docs/GAME_DESIGN.md.
//!
//! Screenshot / CI mode: `orbit-game --demo --frames N --screenshot out.png [--level K]`.

use std::collections::VecDeque;
use std::f32::consts::PI;

use macroquad::miniquad::{self, BlendFactor, BlendState, Equation};
use macroquad::prelude::*;
use sim_demo::courier::{self, Mission, Prediction, Status, PREDICT_HORIZON};
use sim_demo::sim3d::{self, World3, DT, PICKUP_RADIUS, PLANETS, STEPS_PER_FRAME};
use sim_demo::vec3::Vec3 as V3;

// ---------------------------------------------------------------------------
// Command line

/// Demo autopilot burn: a gentle orbit raise (0.12 × 15 = 1.8 Δv), not an escape.
const DEMO_BURN: f64 = 0.12;
const USAGE: &str = "\
Usage: orbit-game [--demo] [--level K] [--frames N] [--screenshot out.png] [--title]

Orbit Courier: collect energy crystals in a 3D N-body solar system.

Options:
  --demo               Skip the title screen; the built-in autopilot burns
                       prograde for 0.12 time units (1.8 delta-v), then coasts.
  --level K            Start at level K (1-3, default 1).
  --frames N           Run N frames, then exit (prints a one-line status).
  --screenshot PATH    Save the window (physical pixels) as PNG after the
                       last frame (implies --frames 300 if not given).
  --title              Start on the title screen (default without --demo).
  -h, --help           Print this help.

Keys: W/S pitch, A/D yaw, Space thrust, Q/E align prograde/retrograde,
, / . time warp, C camera, right-drag orbit camera, wheel zoom,
P/Esc pause, R restart level, Enter start / next level.";

#[derive(Clone, Debug)]
struct Args {
    demo: bool,
    level: usize,
    frames: Option<u64>,
    screenshot: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args { demo: false, level: 0, frames: None, screenshot: None };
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
                a.level = k - 1;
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
        window_title: "轨道快递员 Orbit Courier".to_owned(),
        window_width: 1280,
        window_height: 800,
        high_dpi: true,
        sample_count: 4,
        window_resizable: true,
        ..Default::default()
    };
    let mut c = macroquad::conf::Conf::from(mq);
    c.draw_call_vertex_capacity = 20_000;
    c.draw_call_index_capacity = 40_000;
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

/// Lambert diffuse from the Sun (point light) + a little Blinn specular and rim
/// light; `normal.w` = emissive factor (1 = unlit, e.g. the Sun itself).
const LIT_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;
varying lowp float v_emit;

uniform vec3 LightPos;
uniform vec3 CamPos;

void main() {
    vec3 n = normalize(v_normal);
    vec3 l = normalize(LightPos - v_pos);
    vec3 v = normalize(CamPos - v_pos);
    float diff = max(dot(n, l), 0.0);
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    vec3 h = normalize(l + v);
    float spec = diff > 0.0 ? pow(max(dot(n, h), 0.0), 32.0) * 0.35 : 0.0;
    vec3 base = v_color.rgb;
    vec3 lit = base * (0.05 + 1.1 * diff) + vec3(spec) + base * rim * (0.08 + 0.5 * diff);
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
                UniformDesc::new("LightPos", UniformType::Float3),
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

fn d(v: Vec3) -> V3 {
    V3::new(v.x as f64, v.y as f64, v.z as f64)
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color::new(r, g, b, a)
}

fn scale_rgb(c: Color, k: f32) -> Color {
    Color::new((c.r * k).min(1.0), (c.g * k).min(1.0), (c.b * k).min(1.0), c.a)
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

fn draw_sphere_lit(batch: &mut Batch, tpl: &SphereTpl, c: Vec3, r: f32, emit: f32, color: impl Fn(Vec3) -> Color) {
    batch.ensure(tpl.normals.len());
    let base = batch.base();
    for &n in &tpl.normals {
        batch.vert(c + n * r, Vec2::ZERO, color(n), n.extend(emit));
    }
    batch.i.extend(tpl.indices.iter().map(|i| base + i));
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
        if batch.v.len() + 2 > 8000 {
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

/// Circle of radius `r` around `c` facing the camera.
fn ring_pts(cam: &CamView, c: Vec3, r: f32, n: usize) -> Vec<Vec3> {
    (0..n)
        .map(|k| {
            let a = 2.0 * PI * k as f32 / n as f32;
            c + (cam.right * a.cos() + cam.up * a.sin()) * r
        })
        .collect()
}

/// Deterministic xorshift RNG (fixed seeds keep the starfield identical everywhere).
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

const PLANET_COLORS: [Color; 6] = [
    Color { r: 1.0, g: 0.86, b: 0.45, a: 1.0 },  // Sun
    Color { r: 0.66, g: 0.62, b: 0.58, a: 1.0 }, // Mercury
    Color { r: 0.95, g: 0.80, b: 0.52, a: 1.0 }, // Venus
    Color { r: 0.25, g: 0.52, b: 1.0, a: 1.0 },  // Earth
    Color { r: 0.92, g: 0.42, b: 0.26, a: 1.0 }, // Mars
    Color { r: 0.88, g: 0.72, b: 0.52, a: 1.0 }, // Jupiter
];

const CRYSTAL_COLOR: Color = Color { r: 0.35, g: 1.0, b: 0.85, a: 1.0 };
const PRED_COLOR: Color = Color { r: 0.45, g: 0.85, b: 1.0, a: 1.0 };
const HUD_ACCENT: Color = Color { r: 0.45, g: 0.85, b: 1.0, a: 1.0 };

fn body_color(i: usize, n: Vec3) -> Color {
    let c = PLANET_COLORS[i.min(5)];
    let lat = n.z;
    match i {
        0 => {
            // granulation-ish variation on the Sun
            let k = 0.92 + 0.08 * ((n.x * 9.0).sin() * (n.y * 11.0).cos() * (n.z * 7.0).sin());
            Color::new(1.0, (0.86 * k).min(1.0), 0.45 * k + 0.1 * (1.0 - lat.abs()), 1.0)
        }
        3 => {
            // Earth: blue with greenish "continents" and white poles
            if lat.abs() > 0.85 {
                Color::new(0.92, 0.95, 1.0, 1.0)
            } else if (n.x * 4.0 + (n.y * 3.0).sin()).sin() * (n.z * 5.0 + n.y).cos() > 0.35 {
                Color::new(0.25, 0.62, 0.32, 1.0)
            } else {
                c
            }
        }
        5 => {
            // Jupiter bands
            let k = 0.82 + 0.18 * (lat * 14.0).sin();
            Color::new(c.r * k, c.g * k * (0.95 + 0.05 * (lat * 5.0).cos()), c.b * k, 1.0)
        }
        _ => {
            let k = 0.9 + 0.1 * (n.x * 6.0 + n.y * 5.0).sin() * (n.z * 4.0).cos();
            scale_rgb(c, k)
        }
    }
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
    for k in 0..2200 {
        let mut dir = rng.unit();
        if k % 3 == 0 {
            // concentrate a third of the stars near a great circle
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

#[derive(Clone, Copy)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    size: f32,
    hot: bool,
}

/// Simple ship mesh in local coordinates: +X forward, +Y left, +Z up.
fn ship_triangles() -> Vec<(Vec3, Vec3, Vec3, Vec3, Color)> {
    let hull = rgba(0.86, 0.88, 0.92, 1.0);
    let stripe = rgba(1.0, 0.55, 0.15, 1.0);
    let wing = rgba(0.32, 0.45, 0.72, 1.0);
    let dark = rgba(0.42, 0.44, 0.5, 1.0);
    let s = 1.0;
    let n = vec3(0.62, 0.0, 0.0) * s;
    let t = vec3(-0.12, 0.0, 0.13) * s;
    let l = vec3(-0.12, 0.14, 0.0) * s;
    let b = vec3(-0.12, 0.0, -0.10) * s;
    let r = vec3(-0.12, -0.14, 0.0) * s;
    let c = vec3(-0.30, 0.0, 0.01) * s;
    let core = vec3(-0.05, 0.0, 0.0) * s;
    let mut v = vec![
        (n, t, l, core, hull),
        (n, l, b, core, stripe),
        (n, b, r, core, stripe),
        (n, r, t, core, hull),
        (c, l, t, core, dark),
        (c, b, l, core, dark),
        (c, r, b, core, dark),
        (c, t, r, core, dark),
    ];
    for sy in [1.0f32, -1.0] {
        let w0 = vec3(0.12, 0.06 * sy, 0.0) * s;
        let w1 = vec3(-0.30, 0.46 * sy, -0.03) * s;
        let w2 = vec3(-0.26, 0.10 * sy, 0.0) * s;
        let up = vec3(0.0, 0.0, 0.025) * s;
        v.push((w0 + up, w1 + up, w2 + up, w0 - vec3(0.0, 0.0, 1.0), wing));
        v.push((w0, w1, w2, w0 + vec3(0.0, 0.0, 1.0), wing));
    }
    // tail fin
    let f0 = vec3(-0.05, 0.0, 0.1) * s;
    let f1 = vec3(-0.30, 0.0, 0.30) * s;
    let f2 = vec3(-0.28, 0.0, 0.05) * s;
    let off = vec3(0.0, 0.012, 0.0) * s;
    v.push((f0 + off, f1 + off, f2 + off, f0 - vec3(0.0, 1.0, 0.0), stripe));
    v.push((f0 - off, f1 - off, f2 - off, f0 + vec3(0.0, 1.0, 0.0), stripe));
    v
}

// ---------------------------------------------------------------------------
// Camera

#[derive(Clone, Copy, PartialEq)]
enum CamMode {
    Chase,
    Overview,
}

/// Derived camera frame for this frame's rendering.
#[derive(Clone, Copy)]
struct CamView {
    pos: Vec3,
    target: Vec3,
    right: Vec3,
    up: Vec3,
    /// World size of one logical pixel at unit distance.
    px_world: f32,
    fovy: f32,
}

struct CamCtl {
    mode: CamMode,
    chase_yaw: f32,
    user_yaw: f32,
    user_pitch: f32,
    chase_dist: f32,
    ov_yaw: f32,
    ov_pitch: f32,
    ov_dist: f32,
    blend: f32,
    from: (Vec3, Vec3),
    last: (Vec3, Vec3),
    last_mouse: Option<Vec2>,
}

const FOVY: f32 = 50.0 * PI / 180.0;

impl CamCtl {
    fn new() -> Self {
        Self {
            mode: CamMode::Chase,
            chase_yaw: 0.0,
            user_yaw: 0.0,
            user_pitch: 0.0,
            chase_dist: 5.5,
            ov_yaw: -0.6,
            ov_pitch: 0.95,
            ov_dist: 62.0,
            blend: 1.0,
            from: (Vec3::ZERO, Vec3::ZERO),
            last: (vec3(0.0, -10.0, 5.0), Vec3::ZERO),
            last_mouse: None,
        }
    }

    fn toggle(&mut self) {
        self.mode = if self.mode == CamMode::Chase { CamMode::Overview } else { CamMode::Chase };
        self.from = self.last;
        self.blend = 0.0;
    }

    fn snap_heading(&mut self, fwd: Vec3) {
        self.chase_yaw = fwd.y.atan2(fwd.x);
    }

    fn handle_mouse(&mut self) {
        let (mx, my) = mouse_position();
        let m = vec2(mx, my);
        if is_mouse_button_down(MouseButton::Right) {
            if let Some(prev) = self.last_mouse {
                let dlt = m - prev;
                match self.mode {
                    CamMode::Chase => {
                        self.user_yaw -= dlt.x * 0.006;
                        self.user_pitch = (self.user_pitch + dlt.y * 0.006).clamp(-1.6, 1.15);
                    }
                    CamMode::Overview => {
                        self.ov_yaw -= dlt.x * 0.006;
                        self.ov_pitch = (self.ov_pitch + dlt.y * 0.006).clamp(-1.5, 1.5);
                    }
                }
            }
            self.last_mouse = Some(m);
        } else {
            self.last_mouse = None;
        }
        let w = mouse_wheel().1;
        if w != 0.0 {
            let k = (1.0 - 0.12 * w.signum() * w.abs().min(3.0)).clamp(0.5, 1.5);
            match self.mode {
                CamMode::Chase => self.chase_dist = (self.chase_dist * k).clamp(1.2, 60.0),
                CamMode::Overview => self.ov_dist = (self.ov_dist * k).clamp(8.0, 220.0),
            }
        }
    }

    fn spherical(yaw: f32, pitch: f32, dist: f32) -> Vec3 {
        vec3(yaw.cos() * pitch.cos(), yaw.sin() * pitch.cos(), pitch.sin()) * dist
    }

    /// Compute this frame's view. `ship`/`fwd` are the followed object.
    fn update(&mut self, dt: f32, ship: Vec3, fwd: Vec3, center: Vec3) -> CamView {
        // Smoothly turn the chase camera behind the ship's heading.
        let flat = vec2(fwd.x, fwd.y);
        if flat.length() > 0.2 {
            let want = flat.y.atan2(flat.x);
            let mut diff = want - self.chase_yaw;
            while diff > PI {
                diff -= 2.0 * PI;
            }
            while diff < -PI {
                diff += 2.0 * PI;
            }
            self.chase_yaw += diff * (1.0 - (-3.0 * dt).exp());
        }
        let desired = match self.mode {
            CamMode::Chase => {
                let yaw = self.chase_yaw + self.user_yaw + PI;
                let pitch = (0.36 + self.user_pitch).clamp(-1.35, 1.45);
                let ahead = vec3(self.chase_yaw.cos(), self.chase_yaw.sin(), 0.0);
                let target = ship + ahead * (self.chase_dist * 0.22);
                (ship + Self::spherical(yaw, pitch, self.chase_dist), target)
            }
            CamMode::Overview => {
                // Keep the ship in frame when it wanders far from the Sun.
                let r = (ship - center).length();
                let k = ((r - 18.0) / 40.0).clamp(0.0, 1.0);
                let target = center.lerp(ship, 0.6 * k * k * (3.0 - 2.0 * k));
                let dist = self.ov_dist.max(r * 1.25);
                (target + Self::spherical(self.ov_yaw, self.ov_pitch, dist), target)
            }
        };
        let (pos, target) = if self.blend < 1.0 {
            self.blend = (self.blend + dt / 0.8).min(1.0);
            let s = self.blend * self.blend * (3.0 - 2.0 * self.blend);
            (self.from.0.lerp(desired.0, s), self.from.1.lerp(desired.1, s))
        } else {
            desired
        };
        self.last = (pos, target);
        view_from(pos, target)
    }
}

fn view_from(pos: Vec3, target: Vec3) -> CamView {
    let fwd = (target - pos).normalize_or_zero();
    let mut right = fwd.cross(Vec3::Z);
    if right.length_squared() < 1e-6 {
        right = Vec3::X;
    }
    let right = right.normalize();
    let up = right.cross(fwd);
    let px_world = 2.0 * (FOVY * 0.5).tan() / screen_height().max(1.0);
    CamView { pos, target, right, up, px_world, fovy: FOVY }
}

fn camera3d(v: &CamView) -> Camera3D {
    Camera3D {
        position: v.pos,
        target: v.target,
        up: Vec3::Z,
        fovy: v.fovy,
        z_near: 0.05,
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

// ---------------------------------------------------------------------------
// Game state

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Title,
    Playing,
}

const WARPS: [usize; 4] = [1, 2, 4, 8];
const TRAIL_DT: f64 = 0.03;
const TRAIL_MAX: usize = 600;
const TURN_RATE: f32 = 1.9; // rad/s for W/S/A/D
const ALIGN_RATE: f32 = 3.0; // rad/s for Q/E

struct Popup {
    pos: Vec3,
    age: f32,
    text: String,
}

struct Game {
    screen: Screen,
    level: usize,
    mission: Mission,
    score_base: u32,
    level_score: Option<(u32, u32)>, // (crystal points, fuel bonus) once complete
    game_complete: bool,
    paused: bool,
    warp: usize,
    ship_rot: Quat,
    thrusting: bool,
    cam: CamCtl,
    trail: VecDeque<Vec3>,
    trail_t: f64,
    particles: Vec<Particle>,
    popups: Vec<Popup>,
    pred: Prediction,
    pred_dirty: bool,
    title_world: World3,
    title_t: f32,
    rng: Rng,
    time: f32,
    // demo autopilot
    demo: bool,
    demo_burn: f64,
    demo_cam_switched: bool,
}

fn rot_facing(fwd: Vec3) -> Quat {
    let f = fwd.normalize_or_zero();
    let mut left = Vec3::Z.cross(f);
    if left.length_squared() < 1e-6 {
        left = Vec3::Y;
    }
    let left = left.normalize();
    let up = f.cross(left);
    Quat::from_mat3(&Mat3::from_cols(f, left, up)).normalize()
}

impl Game {
    fn new(args: &Args) -> Self {
        let mission = Mission::new(args.level);
        let pred = mission.predict(PREDICT_HORIZON, 10);
        let mut g = Self {
            screen: if args.demo { Screen::Playing } else { Screen::Title },
            level: args.level,
            mission,
            score_base: 0,
            level_score: None,
            game_complete: false,
            paused: false,
            warp: 0,
            ship_rot: Quat::IDENTITY,
            thrusting: false,
            cam: CamCtl::new(),
            trail: VecDeque::new(),
            trail_t: 0.0,
            particles: Vec::new(),
            popups: Vec::new(),
            pred,
            pred_dirty: false,
            title_world: sim3d::solar_system_3d(),
            title_t: 0.0,
            rng: Rng(0x1234_5678_9ABC_DEF1),
            time: 0.0,
            demo: args.demo,
            demo_burn: 0.0,
            demo_cam_switched: false,
        };
        g.start_level(args.level);
        g
    }

    fn start_level(&mut self, level: usize) {
        self.level = level;
        self.mission = Mission::new(level);
        self.level_score = None;
        self.game_complete = false;
        self.paused = false;
        self.warp = 0;
        let fwd = g(courier::prograde(&self.mission.space));
        self.ship_rot = rot_facing(fwd);
        self.cam.snap_heading(fwd);
        self.trail.clear();
        self.trail_t = 0.0;
        self.particles.clear();
        self.popups.clear();
        self.pred = self.mission.predict(PREDICT_HORIZON, 10);
        self.pred_dirty = false;
        self.demo_burn = 0.0;
    }

    /// The predicted coast ends beyond the deep-space limit.
    fn pred_escapes(&self, world: &World3) -> bool {
        self.pred.impact.is_none()
            && self.pred.points.last().is_some_and(|p| (*p - world.sun().pos).norm() > sim3d::LOST_DISTANCE - 0.5)
    }

    fn fwd(&self) -> Vec3 {
        self.ship_rot * Vec3::X
    }

    fn score(&self) -> u32 {
        let bonus = self.level_score.map_or(0, |(_, b)| b);
        self.score_base + self.mission.crystal_points + bonus
    }

    fn align_towards(&mut self, target: Vec3, dt: f32) {
        let f = self.fwd();
        let t = target.normalize_or_zero();
        if t == Vec3::ZERO {
            return;
        }
        let ang = f.dot(t).clamp(-1.0, 1.0).acos();
        if ang < 1e-4 {
            return;
        }
        let delta = Quat::from_rotation_arc(f, t);
        let s = (ALIGN_RATE * dt / ang).min(1.0);
        self.ship_rot = (Quat::IDENTITY.slerp(delta, s) * self.ship_rot).normalize();
    }

    fn update(&mut self, dt: f32) {
        self.time += dt;
        match self.screen {
            Screen::Title => {
                self.title_t += dt;
                for _ in 0..STEPS_PER_FRAME {
                    self.title_world.step(DT);
                }
                if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
                    self.screen = Screen::Playing;
                    self.score_base = 0;
                    self.start_level(0);
                }
            }
            Screen::Playing => self.update_play(dt),
        }
    }

    fn update_play(&mut self, dt: f32) {
        let status = self.mission.status.clone();
        // --- meta keys
        if (is_key_pressed(KeyCode::P) || is_key_pressed(KeyCode::Escape)) && status == Status::Flying {
            self.paused = !self.paused;
        }
        if is_key_pressed(KeyCode::R) {
            self.start_level(self.level);
            return;
        }
        if is_key_pressed(KeyCode::C) {
            self.cam.toggle();
        }
        if (is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter)) && status == Status::Complete {
            let (c, b) = self.level_score.unwrap_or((self.mission.crystal_points, self.mission.fuel_bonus()));
            if self.game_complete {
                self.screen = Screen::Title;
                self.score_base = 0;
                self.start_level(0);
            } else {
                self.score_base += c + b;
                self.start_level(self.level + 1);
            }
            return;
        }
        if is_key_pressed(KeyCode::Comma) && self.warp > 0 {
            self.warp -= 1;
        }
        if is_key_pressed(KeyCode::Period) && self.warp + 1 < WARPS.len() {
            self.warp += 1;
        }
        self.cam.handle_mouse();

        let flying = status == Status::Flying && !self.paused;
        self.thrusting = false;
        let mut sim_dt = 0.0f64;
        if flying {
            // --- attitude
            let mut thrust_key = false;
            if self.demo {
                if self.demo_burn < DEMO_BURN {
                    let pro = g(courier::prograde(&self.mission.space));
                    self.align_towards(pro, dt);
                    thrust_key = self.fwd().dot(pro) > 0.995;
                } else if !self.demo_cam_switched && self.mission.time() > 1.0 {
                    // like a player pressing C to look at the whole trajectory
                    self.demo_cam_switched = true;
                    self.cam.toggle();
                }
            } else {
                let pitch = (is_key_down(KeyCode::S) as i32 - is_key_down(KeyCode::W) as i32) as f32;
                let yaw = (is_key_down(KeyCode::A) as i32 - is_key_down(KeyCode::D) as i32) as f32;
                if pitch != 0.0 || yaw != 0.0 {
                    // local axes: +Y left (pitch axis), +Z up (yaw axis); S = nose up
                    let q = Quat::from_axis_angle(Vec3::Y, -pitch * TURN_RATE * dt)
                        * Quat::from_axis_angle(Vec3::Z, yaw * TURN_RATE * dt);
                    self.ship_rot = (self.ship_rot * q).normalize();
                }
                if is_key_down(KeyCode::Q) {
                    self.align_towards(g(courier::prograde(&self.mission.space)), dt);
                } else if is_key_down(KeyCode::E) {
                    self.align_towards(-g(courier::prograde(&self.mission.space)), dt);
                }
                thrust_key = is_key_down(KeyCode::Space);
            }
            let thrust = thrust_key && self.mission.is_thrust_possible();
            if thrust {
                self.warp = 0;
            }
            self.thrusting = thrust;
            let dir = d(self.fwd());
            let steps = STEPS_PER_FRAME * WARPS[self.warp];
            for _ in 0..steps {
                let picked = self.mission.step(if thrust { Some(dir) } else { None });
                if thrust && self.demo {
                    self.demo_burn += DT;
                }
                for i in picked {
                    self.popups.push(Popup {
                        pos: g(self.mission.crystal_pos(i)),
                        age: 0.0,
                        text: format!("+{}", courier::CRYSTAL_SCORE),
                    });
                }
                self.trail_t += DT;
                if self.trail_t >= TRAIL_DT {
                    self.trail_t -= TRAIL_DT;
                    self.trail.push_back(g(self.mission.space.ship.pos));
                    if self.trail.len() > TRAIL_MAX {
                        self.trail.pop_front();
                    }
                }
                sim_dt += DT;
                if self.mission.status != Status::Flying {
                    break;
                }
            }
            self.pred_dirty = true;
            match &self.mission.status {
                Status::Crashed(_) | Status::Lost => self.explode(),
                Status::Complete => {
                    let last = self.level + 1 == courier::levels().len();
                    self.level_score = Some((self.mission.crystal_points, self.mission.fuel_bonus()));
                    self.game_complete = last;
                }
                Status::Flying => {}
            }
        }
        if self.pred_dirty && self.mission.status == Status::Flying {
            self.pred = self.mission.predict(PREDICT_HORIZON, 10);
            self.pred_dirty = false;
        }

        // --- particles
        let ship = g(self.mission.space.ship.pos);
        let sv = g(self.mission.space.ship.vel);
        let fwd = self.fwd();
        if self.thrusting {
            for _ in 0..4 {
                let jitter = self.rng.unit() * 0.6;
                self.particles.push(Particle {
                    pos: ship - fwd * 0.32 + jitter * 0.03,
                    vel: sv - fwd * self.rng.range(5.0, 9.0) + jitter,
                    age: 0.0,
                    life: self.rng.range(0.35, 0.7),
                    size: self.rng.range(0.05, 0.10),
                    hot: true,
                });
            }
        }
        let adv = if sim_dt > 0.0 { sim_dt as f32 } else { dt * 0.5 };
        for p in &mut self.particles {
            p.pos += p.vel * adv;
            p.age += dt;
        }
        self.particles.retain(|p| p.age < p.life);
        for p in &mut self.popups {
            p.age += dt;
        }
        self.popups.retain(|p| p.age < 1.4);
    }

    fn explode(&mut self) {
        let p = g(self.mission.space.ship.pos);
        for _ in 0..160 {
            let dir = self.rng.unit();
            let sp = self.rng.range(0.5, 3.5);
            self.particles.push(Particle {
                pos: p,
                vel: dir * sp,
                age: 0.0,
                life: self.rng.range(0.8, 2.0),
                size: self.rng.range(0.08, 0.25),
                hot: self.rng.next() < 0.6,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Rendering

struct Gfx {
    mats: Materials,
    sphere: SphereTpl,
    sphere_hi: SphereTpl,
    stars: Vec<Star>,
    ship_tris: Vec<(Vec3, Vec3, Vec3, Vec3, Color)>,
    batch: Batch,
}

fn draw_world(
    gfx: &mut Gfx,
    cam: &CamView,
    world: &World3,
    t: f32,
    extra: impl FnOnce(&mut Gfx, &CamView),
    mut extra_lines: impl FnMut(&mut Gfx, &CamView),
    mut extra_glow: impl FnMut(&mut Gfx, &CamView),
) {
    let sun = g(world.sun().pos);
    set_camera(&camera3d(cam));

    // 1. stars (additive, no depth write -> always behind)
    gl_use_material(&gfx.mats.glow);
    let px = cam.px_world;
    for s in &gfx.stars {
        let p = cam.pos + s.dir * 1500.0;
        billboard(&mut gfx.batch, cam, p, s.size * px * 1500.0 * 1.6, s.col);
    }
    gfx.batch.flush();

    // 2. opaque lit geometry
    gfx.mats.lit.set_uniform("LightPos", sun);
    gfx.mats.lit.set_uniform("CamPos", cam.pos);
    gl_use_material(&gfx.mats.lit);
    for (i, b) in world.bodies.iter().enumerate() {
        let tpl = if i == 0 || i == 5 { &gfx.sphere_hi } else { &gfx.sphere };
        let emit = if i == 0 { 1.0 } else { 0.0 };
        // spin the texture pattern slowly
        let spin = t * if i == 0 { 0.05 } else { 0.25 };
        let (sn, cs) = spin.sin_cos();
        draw_sphere_lit(&mut gfx.batch, tpl, g(b.pos), b.radius as f32, emit, |n| {
            body_color(i, vec3(n.x * cs - n.y * sn, n.x * sn + n.y * cs, n.z))
        });
    }
    extra(gfx, cam);
    gfx.batch.flush();

    // 3. lines
    gl_use_material(&gfx.mats.line);
    for (k, p) in PLANETS.iter().enumerate() {
        let (n, m) = sim3d::plane_basis(p.incl_deg.to_radians(), p.node_deg.to_radians());
        let pts: Vec<Vec3> = (0..200)
            .map(|j| {
                let a = 2.0 * std::f64::consts::PI * j as f64 / 200.0;
                g(n * (p.orbit_radius * a.cos()) + m * (p.orbit_radius * a.sin()))
            })
            .collect();
        let c = PLANET_COLORS[k + 1];
        ribbon(&mut gfx.batch, cam, &pts, 1.6, true, |_| Color { a: 0.28, ..c });
    }
    extra_lines(gfx, cam);
    gfx.batch.flush();

    // 4. glows
    gl_use_material(&gfx.mats.glow);
    let sun_r = world.sun().radius as f32;
    billboard(&mut gfx.batch, cam, sun, sun_r * 6.0, rgba(1.0, 0.62, 0.22, 0.5));
    billboard(&mut gfx.batch, cam, sun, sun_r * 2.8, rgba(1.0, 0.85, 0.5, 0.9));
    billboard(&mut gfx.batch, cam, sun, sun_r * 11.0, rgba(1.0, 0.5, 0.2, 0.08));
    for (i, b) in world.bodies.iter().enumerate().skip(1) {
        // small halo so planets stay visible from afar
        let p = g(b.pos);
        let dist = (p - cam.pos).length();
        let size = (b.radius as f32 * 2.2).max(px * dist * 9.0);
        billboard(&mut gfx.batch, cam, p, size, Color { a: 0.35, ..PLANET_COLORS[i] });
    }
    extra_glow(gfx, cam);
    gfx.batch.flush();
}

fn draw_play(gfx: &mut Gfx, game: &Game, cam: &CamView) {
    let m = &game.mission;
    let t = game.time;
    let ship = g(m.space.ship.pos);
    let rot = game.ship_rot;
    let crashed = matches!(m.status, Status::Crashed(_) | Status::Lost);
    let crystals: Vec<(usize, Vec3)> =
        (0..m.crystals.len()).filter(|&i| !m.collected[i]).map(|i| (i, g(m.crystal_pos(i)))).collect();

    draw_world(
        gfx,
        cam,
        &m.space.world,
        m.time() as f32,
        |gfx, _cam| {
            // ship
            if !crashed {
                for &(a, b, c, inside, col) in &gfx.ship_tris {
                    gfx.batch.tri_lit(ship + rot * a, ship + rot * b, ship + rot * c, ship + rot * inside, col, 0.0);
                }
            }
            // crystals: spinning octahedra
            for &(i, p) in &crystals {
                let pulse = 1.0 + 0.12 * (t * 3.0 + i as f32).sin();
                let q = Quat::from_rotation_z(t * 1.4 + i as f32) * Quat::from_rotation_x(0.35);
                let w = 0.26 * pulse;
                let h = 0.40 * pulse;
                let ax = [q * vec3(w, 0.0, 0.0), q * vec3(0.0, w, 0.0), q * vec3(0.0, 0.0, h)];
                for sx in [1.0f32, -1.0] {
                    for sy in [1.0f32, -1.0] {
                        for sz in [1.0f32, -1.0] {
                            let col = if sz > 0.0 { CRYSTAL_COLOR } else { scale_rgb(CRYSTAL_COLOR, 0.75) };
                            gfx.batch.tri_lit(p + ax[0] * sx, p + ax[1] * sy, p + ax[2] * sz, p, col, 0.45);
                        }
                    }
                }
            }
        },
        |gfx, cam| {
            // faint orbits of the remaining crystals
            for &(i, _) in &crystals {
                let c = &m.crystals[i];
                let pts: Vec<Vec3> = (0..120)
                    .map(|j| {
                        let a = 2.0 * std::f64::consts::PI * j as f64 / 120.0;
                        let (n, mm) = sim3d::plane_basis(c.incl, c.node);
                        g(n * (c.radius * a.cos()) + mm * (c.radius * a.sin()))
                    })
                    .collect();
                ribbon(&mut gfx.batch, cam, &pts, 1.0, true, |j| {
                    Color { a: if j % 4 < 2 { 0.16 } else { 0.0 }, ..CRYSTAL_COLOR }
                });
            }
            // trail
            let tr: Vec<Vec3> = game.trail.iter().copied().chain(std::iter::once(ship)).collect();
            let n = tr.len().max(2) as f32;
            ribbon(&mut gfx.batch, cam, &tr, 2.2, false, |i| {
                let k = i as f32 / n;
                rgba(1.0, 0.75, 0.45, 0.05 + 0.6 * k * k)
            });
            // predicted trajectory
            if m.status == Status::Flying {
                let pts: Vec<Vec3> = game.pred.points.iter().map(|p| g(*p)).collect();
                let n = pts.len().max(2) as f32;
                let danger = game.pred.impact.is_some();
                ribbon(&mut gfx.batch, cam, &pts, 3.0, false, |i| {
                    let k = i as f32 / n;
                    let a = 0.95 * (1.0 - k) + 0.12;
                    if danger && k > 0.7 {
                        let r = (k - 0.7) / 0.3;
                        Color::new(PRED_COLOR.r + (1.0 - PRED_COLOR.r) * r, PRED_COLOR.g * (1.0 - 0.7 * r), PRED_COLOR.b * (1.0 - 0.8 * r), a + 0.5 * r)
                    } else {
                        Color { a, ..PRED_COLOR }
                    }
                });
                if let Some((p, _)) = &game.pred.impact {
                    let p = g(*p);
                    let dist = (p - cam.pos).length();
                    let r = (dist * cam.px_world * 14.0).max(0.25);
                    ribbon(&mut gfx.batch, cam, &ring_pts(cam, p, r, 40), 2.5, true, |_| rgba(1.0, 0.2, 0.15, 1.0));
                    let x = r * 0.7;
                    let a1 = [p - (cam.right + cam.up) * x, p + (cam.right + cam.up) * x];
                    let a2 = [p - (cam.right - cam.up) * x, p + (cam.right - cam.up) * x];
                    ribbon(&mut gfx.batch, cam, &a1, 2.5, false, |_| rgba(1.0, 0.25, 0.2, 1.0));
                    ribbon(&mut gfx.batch, cam, &a2, 2.5, false, |_| rgba(1.0, 0.25, 0.2, 1.0));
                }
                for (_, p) in &game.pred.pickups {
                    let p = g(*p);
                    let dist = (p - cam.pos).length();
                    let r = (dist * cam.px_world * 10.0).max(PICKUP_RADIUS as f32 * 0.6);
                    ribbon(&mut gfx.batch, cam, &ring_pts(cam, p, r, 32), 2.0, true, |_| rgba(0.4, 1.0, 0.5, 0.9));
                }
                // heading line (where thrust will push)
                let f = rot * Vec3::X;
                ribbon(&mut gfx.batch, cam, &[ship + f * 0.7, ship + f * 2.0], 1.5, false, |i| {
                    rgba(1.0, 0.6, 0.2, if i == 0 { 0.7 } else { 0.0 })
                });
            }
        },
        |gfx, cam| {
            for &(i, p) in &crystals {
                let pulse = 0.8 + 0.2 * (t * 3.0 + i as f32).sin();
                let dist = (p - cam.pos).length();
                let size = (1.1f32).max(cam.px_world * dist * 14.0);
                billboard(&mut gfx.batch, cam, p, size, Color { a: 0.75 * pulse, ..CRYSTAL_COLOR });
            }
            for pa in &game.particles {
                let k = pa.age / pa.life;
                let col = if pa.hot {
                    rgba(1.0, 0.8 - 0.45 * k, 0.45 - 0.4 * k, 0.6 * (1.0 - k))
                } else {
                    rgba(0.9, 0.35, 0.15, 0.8 * (1.0 - k))
                };
                billboard(&mut gfx.batch, cam, pa.pos, pa.size * (1.0 + 1.5 * k), col);
            }
            if !crashed {
                let dist = (ship - cam.pos).length();
                let f = rot * Vec3::X;
                // marker so the ship stays visible from far away
                let far = ((dist - 8.0) / 25.0).clamp(0.0, 1.0);
                if far > 0.0 {
                    billboard(&mut gfx.batch, cam, ship, cam.px_world * dist * 10.0, rgba(0.8, 0.9, 1.0, 0.5 * far));
                }
                if game.thrusting {
                    let flick = 0.85 + 0.15 * (t * 60.0).sin();
                    billboard(&mut gfx.batch, cam, ship - f * 0.34, 0.35 * flick, rgba(1.0, 0.75, 0.35, 1.0));
                }
            }
            if let Some((p, _)) = &game.pred.impact {
                if m.status == Status::Flying {
                    let p = g(*p);
                    let dist = (p - cam.pos).length();
                    let pulse = 0.7 + 0.3 * (t * 8.0).sin();
                    billboard(&mut gfx.batch, cam, p, (dist * cam.px_world * 26.0).max(0.6), rgba(1.0, 0.15, 0.1, pulse));
                }
            }
        },
    );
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
    static UI_FONT: std::cell::RefCell<Option<Font>> = const { std::cell::RefCell::new(None) };
}

/// Load the UI font once at start-up and pre-rasterise the glyphs at the sizes the HUD uses.
fn init_ui_font() {
    let mut font = load_ttf_font_from_bytes(UI_FONT_BYTES).expect("embedded UI font");
    font.set_filter(FilterMode::Linear);
    let mut chars: Vec<char> = UI_TEXT_CHARS.chars().filter(|c| !c.is_ascii()).chain((0x20u8..0x7f).map(char::from)).collect();
    chars.sort_unstable();
    chars.dedup();
    for size in [14u16, 15, 16, 18, 20, 22, 24, 28, 40, 44] {
        font.populate_font_cache(&chars, size);
    }
    UI_FONT.with(|f| *f.borrow_mut() = Some(font));
}

fn ui_font() -> Font {
    UI_FONT.with(|f| f.borrow().clone().expect("init_ui_font() not called"))
}

fn measure(s: &str, size: f32) -> TextDimensions {
    measure_text(s, Some(&ui_font()), size as u16, 1.0)
}

fn text(s: &str, x: f32, y: f32, size: f32, col: Color) -> TextDimensions {
    let font = ui_font();
    let p = TextParams { font: Some(&font), font_size: size as u16, color: rgba(0.0, 0.0, 0.0, 0.7 * col.a), ..Default::default() };
    draw_text_ex(s, x + 1.5, y + 1.5, p.clone());
    draw_text_ex(s, x, y, TextParams { color: col, ..p })
}

fn text_centered(s: &str, cx: f32, y: f32, size: f32, col: Color) {
    let dim = measure(s, size);
    text(s, cx - dim.width / 2.0, y, size, col);
}

/// Display names (the physics core keeps English identifiers).
fn zh_body(name: &str) -> &str {
    match name {
        "Sun" => "太阳",
        "Mercury" => "水星",
        "Venus" => "金星",
        "Earth" => "地球",
        "Mars" => "火星",
        "Jupiter" => "木星",
        other => other,
    }
}

fn zh_level(name: &str) -> &str {
    match name {
        "First Orbit" => "初入轨道",
        "Slingshot" => "引力弹弓",
        "Inclination" => "倾角挑战",
        other => other,
    }
}

fn panel(x: f32, y: f32, w: f32, h: f32) {
    draw_rectangle(x, y, w, h, rgba(0.02, 0.05, 0.10, 0.62));
    draw_rectangle_lines(x, y, w, h, 1.5, rgba(0.35, 0.7, 1.0, 0.35));
    draw_rectangle(x, y, 3.0, h, rgba(0.45, 0.85, 1.0, 0.8));
}

fn diamond(cx: f32, cy: f32, r: f32, filled: bool, col: Color) {
    let pts = [vec2(cx, cy - r), vec2(cx + r * 0.7, cy), vec2(cx, cy + r), vec2(cx - r * 0.7, cy)];
    if filled {
        draw_triangle(pts[0], pts[1], pts[2], col);
        draw_triangle(pts[0], pts[2], pts[3], col);
    }
    for k in 0..4 {
        draw_line(pts[k].x, pts[k].y, pts[(k + 1) % 4].x, pts[(k + 1) % 4].y, 1.5, col);
    }
}

fn overlay_box(lines: &[(&str, f32, Color)], sw: f32, sh: f32) {
    let h: f32 = lines.iter().map(|l| l.1 * 1.35).sum::<f32>() + 40.0;
    let w = 620.0f32.min(sw - 40.0);
    let x = (sw - w) / 2.0;
    let y = (sh - h) / 2.0 - 30.0;
    draw_rectangle(0.0, 0.0, sw, sh, rgba(0.0, 0.0, 0.02, 0.35));
    panel(x, y, w, h);
    let mut cy = y + 26.0;
    for (s, size, col) in lines {
        cy += size * 1.0;
        text_centered(s, sw / 2.0, cy, *size, *col);
        cy += size * 0.35;
    }
}

fn draw_hud(game: &Game, cam: &CamView) {
    set_default_camera();
    gl_use_default_material();
    let sw = screen_width();
    let sh = screen_height();
    let m = &game.mission;
    let t = game.time;
    let white = rgba(0.92, 0.96, 1.0, 1.0);
    let dim = rgba(0.6, 0.72, 0.85, 1.0);
    let mat = camera3d(cam).matrix();

    // --- planet labels
    for b in m.space.world.bodies.iter() {
        let p = g(b.pos);
        let (s, front) = project(&mat, p + cam.up * (b.radius as f32 * 1.3));
        if front && s.x > 0.0 && s.y > 0.0 && s.x < sw && s.y < sh {
            let dist = (p - cam.pos).length();
            if dist < 160.0 {
                text_centered(zh_body(&b.name), s.x, s.y - 6.0, 15.0, rgba(0.75, 0.82, 0.92, 0.75));
            }
        }
    }

    // --- pickup popups
    for p in &game.popups {
        let (s, front) = project(&mat, p.pos);
        if front {
            let a = 1.0 - p.age / 1.4;
            text_centered(&p.text, s.x, s.y - 20.0 - p.age * 40.0, 26.0, Color { a, ..CRYSTAL_COLOR });
        }
    }

    // --- off-screen arrow to the nearest crystal
    let ship = g(m.space.ship.pos);
    if m.status == Status::Flying {
        let nearest = (0..m.crystals.len())
            .filter(|&i| !m.collected[i])
            .map(|i| (g(m.crystal_pos(i)), (g(m.crystal_pos(i)) - ship).length()))
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        if let Some((cp, dist)) = nearest {
            let (s, front) = project(&mat, cp);
            let margin = 46.0;
            let on = front && s.x > margin && s.x < sw - margin && s.y > margin && s.y < sh - margin;
            let center = vec2(sw / 2.0, sh / 2.0);
            if on {
                // bracket around visible nearest crystal (scaled with its on-screen size)
                let (edge, _) = project(&mat, cp + cam.up * 0.6);
                let r = (edge - s).length().max(14.0) + 4.0 + 3.0 * (t * 4.0).sin();
                for k in 0..4 {
                    let a = PI / 4.0 + k as f32 * PI / 2.0;
                    let dv = vec2(a.cos(), a.sin());
                    let p0 = s + dv * r;
                    draw_line(p0.x, p0.y, p0.x - dv.x * 7.0 + dv.y * 7.0, p0.y - dv.y * 7.0 - dv.x * 7.0, 2.0, CRYSTAL_COLOR);
                    draw_line(p0.x, p0.y, p0.x - dv.x * 7.0 - dv.y * 7.0, p0.y - dv.y * 7.0 + dv.x * 7.0, 2.0, CRYSTAL_COLOR);
                }
                text(&format!("{dist:.1}"), s.x + r + 6.0, s.y + 5.0, 16.0, CRYSTAL_COLOR);
            } else {
                let mut dir = s - center;
                if !front {
                    dir = -dir;
                }
                if dir.length() < 1e-3 {
                    dir = vec2(0.0, 1.0);
                }
                let dir = dir.normalize();
                let hw = sw / 2.0 - margin;
                let hh = sh / 2.0 - margin;
                let k = (hw / dir.x.abs().max(1e-4)).min(hh / dir.y.abs().max(1e-4));
                let tip = center + dir * k;
                let perp = vec2(-dir.y, dir.x);
                let pulse = 1.0 + 0.15 * (t * 5.0).sin();
                let a = tip + dir * 14.0 * pulse;
                let b = tip - dir * 10.0 + perp * 12.0 * pulse;
                let c = tip - dir * 10.0 - perp * 12.0 * pulse;
                draw_triangle(a, b, c, Color { a: 0.9, ..CRYSTAL_COLOR });
                draw_triangle_lines(a, b, c, 1.5, white);
                let lbl = format!("晶体 {dist:.1}");
                let dimn = measure(&lbl, 16.0);
                let lp = tip - dir * 34.0 - vec2(dimn.width / 2.0, -5.0);
                text(&lbl, lp.x, lp.y, 16.0, CRYSTAL_COLOR);
            }
        }
    }

    // --- top-left: mission panel
    panel(14.0, 14.0, 300.0, 132.0);
    text(&format!("第 {} 关  {}", game.level + 1, zh_level(m.name)), 28.0, 40.0, 22.0, HUD_ACCENT);
    text(&format!("得分  {}", game.score()), 28.0, 66.0, 20.0, white);
    let n = m.crystals.len();
    text("晶体", 28.0, 92.0, 18.0, dim);
    for i in 0..n {
        diamond(128.0 + i as f32 * 22.0, 86.0, 8.0, m.collected[i], CRYSTAL_COLOR);
    }
    text(&format!("{}/{}", m.collected_count(), n), 132.0 + n as f32 * 22.0, 92.0, 18.0, white);
    // fuel bar
    let frac = (m.fuel / m.fuel_max) as f32;
    text("燃料", 28.0, 124.0, 18.0, dim);
    let (bx, by, bw, bh) = (80.0, 110.0, 160.0, 16.0);
    draw_rectangle(bx, by, bw, bh, rgba(0.1, 0.15, 0.22, 0.9));
    let fcol = if frac > 0.5 {
        rgba(0.35, 0.9, 0.5, 1.0)
    } else if frac > 0.2 {
        rgba(1.0, 0.8, 0.25, 1.0)
    } else {
        rgba(1.0, 0.3, 0.25, 1.0)
    };
    draw_rectangle(bx, by, bw * frac, bh, fcol);
    if game.thrusting {
        draw_rectangle(bx + bw * frac - 3.0, by, 3.0, bh, white);
    }
    draw_rectangle_lines(bx, by, bw, bh, 1.0, rgba(0.6, 0.8, 1.0, 0.5));
    text(&format!("{:.1}", m.fuel), bx + bw + 8.0, 124.0, 18.0, white);

    // --- top-right: flight data
    let px = sw - 274.0;
    panel(px, 14.0, 260.0, 132.0);
    let sv = m.space.ship.vel - m.space.world.sun().vel;
    let (bi, alt) = m.space.world.nearest_surface(m.space.ship.pos);
    text("速度", px + 14.0, 40.0, 18.0, dim);
    text(&format!("{:.2}", sv.norm()), px + 70.0, 40.0, 18.0, white);
    let alt_col = if alt < 1.0 { rgba(1.0, 0.45, 0.3, 1.0) } else { white };
    text("高度", px + 14.0, 64.0, 18.0, dim);
    text(&format!("{:.2}  {}", alt.max(0.0), zh_body(&m.space.world.bodies[bi].name)), px + 70.0, 64.0, 18.0, alt_col);
    let warp = WARPS[game.warp];
    let warp_col = if warp > 1 { rgba(1.0, 0.8, 0.3, 1.0) } else { white };
    text("加速", px + 14.0, 88.0, 18.0, dim);
    text(&format!("{warp}×"), px + 70.0, 88.0, 18.0, warp_col);
    text("时间", px + 14.0, 112.0, 18.0, dim);
    text(&format!("{:.2}", m.time()), px + 70.0, 112.0, 18.0, dim);
    text(&format!("FPS {}", get_fps()), px + 14.0, 136.0, 16.0, dim);
    let cam_lbl = if game.cam.mode == CamMode::Chase { "追尾视角" } else { "星系总览" };
    text(cam_lbl, px + 150.0, 136.0, 16.0, dim);

    // --- impact warning
    if m.status == Status::Flying {
        if let Some((_, name)) = &game.pred.impact {
            if (t * 3.0).fract() < 0.7 {
                text_centered(
                    &format!("撞击警告：前方将撞上{}", zh_body(name)),
                    sw / 2.0,
                    44.0,
                    24.0,
                    rgba(1.0, 0.3, 0.25, 1.0),
                );
            }
        } else if game.pred_escapes(&m.space.world) {
            if (t * 3.0).fract() < 0.7 {
                text_centered("逃逸轨道：即将飞离太阳系", sw / 2.0, 44.0, 22.0, rgba(1.0, 0.6, 0.25, 1.0));
            }
        } else if !game.pred.pickups.is_empty() {
            text_centered("航线将经过晶体", sw / 2.0, 44.0, 20.0, rgba(0.45, 1.0, 0.55, 0.9));
        }
        if m.fuel <= 0.0 {
            text_centered("燃料耗尽：继续滑行，或按 R 重开本关", sw / 2.0, 72.0, 18.0, rgba(1.0, 0.7, 0.3, 1.0));
        }
    }

    // --- bottom hint
    let hint = "W/S 俯仰   A/D 偏航   空格 点火   Q/E 顺行/逆行   , . 时间加速   C 视角   右键 环绕   P 暂停   R 重开";
    let hd = measure(hint, 15.0);
    draw_rectangle(sw / 2.0 - hd.width / 2.0 - 12.0, sh - 34.0, hd.width + 24.0, 24.0, rgba(0.02, 0.05, 0.1, 0.5));
    text(hint, sw / 2.0 - hd.width / 2.0, sh - 17.0, 15.0, rgba(0.7, 0.8, 0.9, 0.85));

    // --- overlays
    let red = rgba(1.0, 0.35, 0.3, 1.0);
    let green = rgba(0.45, 1.0, 0.6, 1.0);
    match &m.status {
        Status::Crashed(name) => {
            let l1 = format!("撞上了{}", zh_body(name));
            overlay_box(&[(&l1, 40.0, red), ("引力总是赢家。", 20.0, dim), ("按 R 重试", 22.0, white)], sw, sh);
        }
        Status::Lost => overlay_box(
            &[("迷失深空", 40.0, red), ("飞船离太阳超过 70 个单位。", 20.0, dim), ("按 R 重试", 22.0, white)],
            sw,
            sh,
        ),
        Status::Complete => {
            let (c, b) = game.level_score.unwrap_or((m.crystal_points, m.fuel_bonus()));
            let l2 = format!("晶体得分  {c}");
            let l3 = format!("燃料奖励  {b}");
            let l4 = format!("总分  {}", game.score());
            if game.game_complete {
                overlay_box(
                    &[
                        ("全部送达！", 40.0, green),
                        ("你已掌握轨道力学！", 20.0, dim),
                        (&l2, 20.0, white),
                        (&l3, 20.0, white),
                        (&l4, 28.0, HUD_ACCENT),
                        ("按 Enter 返回标题画面", 20.0, white),
                    ],
                    sw,
                    sh,
                );
            } else {
                overlay_box(
                    &[
                        ("过关！", 40.0, green),
                        (&l2, 20.0, white),
                        (&l3, 20.0, white),
                        (&l4, 28.0, HUD_ACCENT),
                        ("按 Enter 进入下一关", 20.0, white),
                    ],
                    sw,
                    sh,
                );
            }
        }
        Status::Flying => {
            if game.paused {
                overlay_box(&[("已暂停", 44.0, white), ("按 P / Esc 继续    按 R 重开本关", 20.0, dim)], sw, sh);
            }
        }
    }
}

fn draw_title(gfx: &mut Gfx, game: &Game) {
    let a = game.title_t * 0.06 - 0.8;
    let pos = vec3(a.cos() * 50.0, a.sin() * 50.0, 24.0);
    let cam = view_from(pos, vec3(0.0, 0.0, -4.0));
    draw_world(gfx, &cam, &game.title_world, game.title_t, |_, _| {}, |_, _| {}, |_, _| {});

    set_default_camera();
    gl_use_default_material();
    let sw = screen_width();
    let sh = screen_height();
    let white = rgba(0.92, 0.96, 1.0, 1.0);
    let dim = rgba(0.65, 0.75, 0.88, 1.0);
    // vignette bands for legibility
    draw_rectangle(0.0, 0.0, sw, sh * 0.32, rgba(0.0, 0.0, 0.02, 0.35));
    let title = "轨道快递员";
    let ts = (sw / 11.0).clamp(48.0, 110.0);
    let dimt = measure(title, ts);
    let ty = sh * 0.2;
    // glow behind the title
    for k in 0..3 {
        let o = (k + 1) as f32 * 2.0;
        draw_text_ex(
            title,
            sw / 2.0 - dimt.width / 2.0,
            ty + o * 0.2,
            TextParams { font: Some(&ui_font()), font_size: ts as u16, color: rgba(0.3, 0.7, 1.0, 0.12), ..Default::default() },
        );
    }
    text(title, sw / 2.0 - dimt.width / 2.0, ty, ts, white);
    text_centered("ORBIT COURIER · 在真实的 N 体引力太阳系中运送能量晶体", sw / 2.0, ty + 44.0, 20.0, HUD_ACCENT);

    let w = 560.0f32.min(sw - 40.0);
    let x = (sw - w) / 2.0;
    let y = sh * 0.52;
    let rows = [
        ("W / S", "俯仰"),
        ("A / D", "偏航"),
        ("空格", "主引擎点火（按住）"),
        ("Q / E", "自动对准顺行 / 逆行"),
        (", / .", "时间加速 1× 2× 4× 8×"),
        ("C", "追尾视角 / 星系总览"),
        ("右键拖动、滚轮", "环绕 / 缩放相机"),
        ("P / Esc", "暂停        R  重开本关"),
    ];
    let h = rows.len() as f32 * 24.0 + 28.0;
    panel(x, y, w, h);
    for (k, (key, what)) in rows.iter().enumerate() {
        let yy = y + 30.0 + k as f32 * 24.0;
        text(key, x + 24.0, yy, 18.0, HUD_ACCENT);
        text(what, x + 220.0, yy, 18.0, white);
    }
    if (game.title_t * 1.6).fract() < 0.7 {
        text_centered("按 Enter 开始", sw / 2.0, y + h + 50.0, 28.0, rgba(1.0, 0.85, 0.4, 1.0));
    }
    text_centered("留意预测轨迹。燃料就是 Δv。每颗晶体 100 分。", sw / 2.0, sh - 24.0, 16.0, dim);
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
        sphere: sphere_tpl(18, 32),
        sphere_hi: sphere_tpl(28, 48),
        stars: make_stars(),
        ship_tris: ship_triangles(),
        batch: Batch::new(),
    };
    let mut game = Game::new(&args);
    let mut frame: u64 = 0;
    loop {
        if is_quit_requested() {
            break;
        }
        // Fixed timestep in demo/screenshot mode keeps captures deterministic.
        let dt = if args.frames.is_some() { 1.0 / 60.0 } else { get_frame_time().min(0.1) };
        game.update(dt);

        clear_background(rgba(0.006, 0.008, 0.02, 1.0));
        match game.screen {
            Screen::Title => draw_title(&mut gfx, &game),
            Screen::Playing => {
                let ship = g(game.mission.space.ship.pos);
                let fwd = game.fwd();
                let center = g(game.mission.space.world.sun().pos);
                let cam = game.cam.update(dt, ship, fwd, center);
                draw_play(&mut gfx, &game, &cam);
                draw_hud(&game, &cam);
            }
        }

        frame += 1;
        if let Some(n) = args.frames {
            if frame >= n {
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
                let m = &game.mission;
                let crashed = match &m.status {
                    Status::Crashed(b) => format!("yes ({b})"),
                    Status::Lost => "yes (lost in deep space)".to_string(),
                    _ => "no".to_string(),
                };
                let screen = if game.screen == Screen::Title { "title" } else { "playing" };
                println!(
                    "orbit-game: screen {screen}, level {} ({}), frames {frame}, t = {:.2}, score {}, crystals {}/{}, fuel {:.1}/{:.0}, crashed: {crashed}, {shot}",
                    game.level + 1,
                    m.name,
                    m.time(),
                    game.score(),
                    m.collected_count(),
                    m.crystals.len(),
                    m.fuel,
                    m.fuel_max,
                );
                std::process::exit(0);
            }
        }
        next_frame().await;
    }
}
