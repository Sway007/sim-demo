//! Orbit Hunter (轨道猎手) — a first-person cockpit space shooter (macroquad).
//!
//! Dogfight drones around the gas giant Kronos in a real N-body gravity field:
//! the ship, enemies, plasma bolts and torpedoes are all test particles, so
//! torpedoes fly on curved orbits (hold the right mouse button to see the
//! predicted arc). Game rules live in `sim_demo::combat`, the battlefield in
//! `sim_demo::arena`; this file is rendering and input. Spec: docs/GAME_DESIGN.md.
//!
//! Two camera modes (V): the cockpit, and a third-person chase camera with
//! free look (Alt / middle mouse) and zoom (wheel); see `sim_demo::camera`.
//!
//! Screenshot / CI mode: `orbit-game --demo --frames N --screenshot out.png [--level K] [--view chase]`
//! (silent unless `--sound`). App icon: `orbit-game --icon out.png`.
//!
//! Sound: every effect is synthesised at start-up by `sim_demo::sfx` and played
//! through macroquad's audio (quad-snd); see `Audio` below. N toggles mute.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

use macroquad::audio::{load_sound_from_bytes, play_sound, set_sound_volume, PlaySoundParams, Sound};
use macroquad::miniquad::{self, BlendFactor, BlendState, BlendValue, Equation};
use macroquad::prelude::*;
use sim_demo::arena::{self, KRONOS, LOST_GRACE, LOST_RADIUS, TIME_SCALE};
use sim_demo::camera::{CameraRig, Pose, ViewMode, CONVERGE, ZOOM_MAX, ZOOM_MIN};
use sim_demo::combat::{
    self, autopilot, Controls, DeathCause, EnemyKind, Event, Forecast, Game, Phase, PickupKind, BLAST_RADIUS,
    FUEL_MAX, GUNSHIP_BARRELS, GUN_PORTS, HULL_MAX, MAIN_THRUST, RCS_THRUST, SHIELD_MAX, TORPEDO_PORT,
    TORPEDO_PREDICT_STEPS, TORPEDO_SPEED,
};
use sim_demo::sfx::{self, Sfx};
use sim_demo::sim3d::World3;
use sim_demo::vec3::Vec3 as V3;

// ---------------------------------------------------------------------------
// Command line

const USAGE: &str = "\
Usage: orbit-game [--demo] [--level K] [--view cockpit|chase] [--zoom Z] [--closeup]
                  [--frames N] [--screenshot out.png] [--title] [--sound | --no-sound]
       orbit-game --icon out.png
       orbit-game --dump-sfx DIR

Orbit Hunter: a first-person cockpit space shooter in a real N-body gravity field.

Options:
  --demo               Skip the title screen and let the built-in autopilot fly:
                       it turns to the nearest enemy and fires the laser; it shows
                       the torpedo prediction arc from frame 70 and launches a
                       torpedo at frame 120. The mouse is never grabbed.
  --level K            Start at wave K (1-3, default 1).
  --view MODE          Initial camera: cockpit (first person, default) or chase
                       (third person). In --demo the chase camera is offset
                       a little to the side so the ship and its beams show.
  --zoom Z             Chase camera distance in ship lengths (1.5-12, default 3.2).
  --closeup            Screenshot aid: film the gunship (else the nearest enemy)
                       from close by instead of the player's camera.
  --frames N           Run N frames, then exit (prints a one-line status).
  --screenshot PATH    Save the window (physical pixels) as PNG after the
                       last frame (implies --frames 300 if not given).
  --title              Show the title screen (default without --demo).
  --sound              Play sound in --demo / --frames / --screenshot runs too
                       (those are silent by default: nothing is loaded or played).
  --no-sound           No sound at all, also in normal play.
  --icon PATH          Render the app icon (a 1024x1024 hero shot of the fighter
                       above Kronos, no HUD; 2048 on Retina) to PATH and exit.
  --dump-sfx DIR       Write every synthesised sound effect to DIR as WAV, print
                       duration / peak / RMS and exit (no window).
  -h, --help           Print this help.

Controls: mouse look (pitch / yaw), Q/E roll, W/S main engine, A/D and
Space/Ctrl RCS, X brake to a circular orbit, left mouse laser, right mouse
hold = torpedo arc / release = launch, V cockpit / third-person view, Alt or
middle mouse (held, third person) free look around the ship, wheel zoom,
H orbital attitude hold on / off, Tab release / lock mouse, M mouse mode
(locked / virtual stick), N mute / unmute, P/Esc pause, R restart, Enter
start / next wave. If no audio device can be opened the game runs silently.";

#[derive(Clone, Debug)]
struct Args {
    demo: bool,
    level: usize,
    frames: Option<u64>,
    screenshot: Option<String>,
    view: ViewMode,
    zoom: Option<f64>,
    closeup: bool,
    /// `--sound` (Some(true)) / `--no-sound` (Some(false)); None = by mode.
    sound: Option<bool>,
    icon: Option<String>,
    dump_sfx: Option<String>,
}

impl Args {
    /// Interactive play has sound; demo / screenshot / icon runs are silent
    /// unless `--sound` asks for it.
    fn wants_sound(&self) -> bool {
        let automated = self.demo || self.frames.is_some() || self.screenshot.is_some() || self.icon.is_some();
        self.sound.unwrap_or(!automated) && self.icon.is_none()
    }
}

fn parse_args() -> Args {
    let mut a = Args {
        demo: false,
        level: 1,
        frames: None,
        screenshot: None,
        view: ViewMode::Cockpit,
        zoom: None,
        closeup: false,
        sound: None,
        icon: None,
        dump_sfx: None,
    };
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
            "--view" => {
                a.view = match val().as_str() {
                    "cockpit" => ViewMode::Cockpit,
                    "chase" => ViewMode::Chase,
                    _ => fail("--view must be cockpit or chase".into()),
                }
            }
            "--closeup" => a.closeup = true,
            "--sound" => a.sound = Some(true),
            "--no-sound" => a.sound = Some(false),
            "--icon" => a.icon = Some(val()),
            "--dump-sfx" => a.dump_sfx = Some(val()),
            "--zoom" => {
                let z: f64 = val().parse().unwrap_or_else(|_| fail("--zoom <ship lengths>".into()));
                if !(ZOOM_MIN..=ZOOM_MAX).contains(&z) {
                    fail(format!("--zoom must be within {ZOOM_MIN}..{ZOOM_MAX}"));
                }
                a.zoom = Some(z);
            }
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

fn window_conf(icon: bool) -> macroquad::conf::Conf {
    let (w, h) = if icon { (ICON_SIZE, ICON_SIZE) } else { (1280, 800) };
    let mq = miniquad::conf::Conf {
        window_title: "轨道猎手 Orbit Hunter".to_owned(),
        window_width: w,
        window_height: h,
        high_dpi: true,
        sample_count: if icon { 8 } else { 4 },
        window_resizable: !icon,
        ..Default::default()
    };
    let mut c = macroquad::conf::Conf::from(mq);
    c.draw_call_vertex_capacity = 30_000;
    c.draw_call_index_capacity = 60_000;
    c
}

fn main() {
    let args = parse_args();
    if let Some(dir) = &args.dump_sfx {
        std::process::exit(match dump_sfx(dir) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("orbit-game: --dump-sfx: {e}");
                1
            }
        });
    }
    // macroquad creates its audio context with the window, whatever the mode:
    // guard it before that happens (see `install_audio_guards`).
    install_audio_guards(args.wants_sound());
    if let Some(path) = args.icon.clone() {
        macroquad::Window::from_config(window_conf(true), run_icon(path));
    } else {
        macroquad::Window::from_config(window_conf(false), run(args));
    }
}

/// `--dump-sfx DIR`: every synthesised sound as a WAV file, with statistics.
fn dump_sfx(dir: &str) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    let mut total = 0.0;
    for s in Sfx::ALL {
        let pcm = s.synth();
        let path = std::path::Path::new(dir).join(format!("{}.wav", s.name()));
        std::fs::write(&path, sfx::wav_bytes(&pcm)).map_err(|e| format!("{}: {e}", path.display()))?;
        let (dur, peak, rms) = sfx::stats(&pcm);
        total += dur;
        println!(
            "{:18} {:5} {dur:5.2} s  peak {peak:6.1} dBFS  rms {rms:6.1} dBFS  mix {:.2}",
            s.name(),
            if s.looped() { "loop" } else { "" },
            s.volume()
        );
    }
    println!("orbit-game: wrote {} sounds ({total:.1} s of audio) to {dir}", Sfx::ALL.len());
    Ok(())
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
varying mediump vec2 v_uv;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    vec4 wp = Model * vec4(position, 1.0);
    gl_Position = Projection * wp;
    v_color = color0 / 255.0;
    v_normal = normal.xyz;
    v_emit = normal.w;
    v_pos = wp.xyz;
    v_uv = texcoord;
}"#;

/// Lambert diffuse from a distant star (parallel light), Blinn specular and an
/// atmosphere-like rim; `normal.w` = emissive factor. Models pass a gloss in
/// `uv.x` (sharper, stronger highlight: canopy, metal) and a fill-light amount
/// in `uv.y` (so hard-surface details stay readable on the night side).
const LIT_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;
varying lowp float v_emit;
varying mediump vec2 v_uv;

uniform vec3 LightDir;
uniform vec3 CamPos;

void main() {
    vec3 n = normalize(v_normal);
    vec3 l = normalize(LightDir);
    vec3 v = normalize(CamPos - v_pos);
    float gloss = v_uv.x;
    float fill = v_uv.y;
    float diff = max(dot(n, l), 0.0);
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    vec3 h = normalize(l + v);
    float spec = diff > 0.0 ? pow(max(dot(n, h), 0.0), 40.0 + 160.0 * gloss) * (0.3 + 1.6 * gloss) : 0.0;
    vec3 base = v_color.rgb;
    // fill: a dim blue sky light from the opposite side plus a little ambient
    float sky = max(dot(n, -l), 0.0) * 0.10 + 0.07;
    vec3 lit = base * (0.045 + fill * sky + 1.1 * diff) + vec3(spec)
        + base * rim * (0.22 + 0.6 * diff) + vec3(0.25, 0.42, 0.65) * rim * fill * (0.15 + 0.35 * gloss);
    gl_FragColor = vec4(mix(lit, base, v_emit), 1.0);
}"#;

/// Additive energy shield: bright at grazing angles, per-vertex shimmer in alpha.
const SHIELD_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;

uniform vec3 CamPos;

void main() {
    vec3 n = normalize(v_normal);
    vec3 v = normalize(CamPos - v_pos);
    float rim = pow(1.0 - abs(dot(n, v)), 2.0);
    gl_FragColor = vec4(v_color.rgb * (v_color.a * (0.12 + 1.4 * rim)), 1.0);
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

/// Alpha-blended soft puff (smoke can darken what is behind it).
const SMOKE_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec2 v_uv;

void main() {
    vec2 d = v_uv * 2.0 - 1.0;
    float f = clamp(1.0 - length(d), 0.0, 1.0);
    gl_FragColor = vec4(v_color.rgb, v_color.a * f * f);
}"#;

struct Materials {
    lit: Material,
    glow: Material,
    line: Material,
    shield: Material,
    smoke: Material,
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
    let shield = load_material(
        ShaderSource::Glsl { vertex: LIT_VS, fragment: SHIELD_FS },
        MaterialParams {
            pipeline_params: additive,
            uniforms: vec![UniformDesc::new("CamPos", UniformType::Float3)],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("shield shader: {e:?}"));
    let alpha = PipelineParams {
        depth_test: Comparison::LessOrEqual,
        depth_write: false,
        color_blend: Some(BlendState::new(
            Equation::Add,
            BlendFactor::Value(BlendValue::SourceAlpha),
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
        )),
        ..Default::default()
    };
    let smoke = load_material(
        ShaderSource::Glsl { vertex: FX_VS, fragment: SMOKE_FS },
        MaterialParams { pipeline_params: alpha, ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("smoke shader: {e:?}"));
    Materials { lit, glow, line, shield, smoke }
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

/// A tumbling hull fragment after a kill (falls in the gravity field, cools down).
struct Debris {
    pos: Vec3,
    vel: Vec3,
    axis: Vec3,
    angle: f32,
    spin: f32,
    size: f32,
    age: f32,
    life: f32,
    model: usize,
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

// ---------------------------------------------------------------------------
// Procedural low-poly models (built once at start-up, flat shaded)
//
// Model space: +X forward (nose / towards the target), +Y and +Z the other two
// axes. The player's ship uses (forward, right, up) like `combat::Attitude`, so
// `combat::GUN_PORTS` / `TORPEDO_PORT` are directly the barrel and tube muzzles.

/// Surface material of a model triangle.
#[derive(Clone, Copy)]
struct Mtl {
    col: Color,
    emit: f32,
    gloss: f32,
}

const fn mtl(r: f32, g: f32, b: f32, gloss: f32) -> Mtl {
    Mtl { col: Color { r, g, b, a: 1.0 }, emit: 0.0, gloss }
}

const fn hot(r: f32, g: f32, b: f32) -> Mtl {
    Mtl { col: Color { r, g, b, a: 1.0 }, emit: 1.0, gloss: 0.0 }
}

#[derive(Clone, Copy)]
struct MVert {
    p: Vec3,
    n: Vec3,
    m: Mtl,
}

/// Triangle soup with one normal per triangle (hard-surface look).
#[derive(Default)]
struct Model {
    v: Vec<MVert>,
}

/// Regular polygon profile (unit radius) for lofts, rotated by `rot` radians.
fn ngon(k: usize, rot: f32) -> Vec<Vec2> {
    (0..k).map(|i| Vec2::from_angle(rot + 2.0 * PI * i as f32 / k as f32)).collect()
}

/// Beveled box cross-section (y right, z up), width 2 x height 2.
fn bevel_profile(bev_y: f32, bev_z: f32) -> Vec<Vec2> {
    vec![
        vec2(1.0, bev_z),
        vec2(bev_y, 1.0),
        vec2(-bev_y, 1.0),
        vec2(-1.0, bev_z),
        vec2(-1.0, -bev_z),
        vec2(-bev_y, -1.0),
        vec2(bev_y, -1.0),
        vec2(1.0, -bev_z),
    ]
}

impl Model {
    fn tris(&self) -> usize {
        self.v.len() / 3
    }

    /// Flat triangle; the normal points away from `inside`.
    fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3, inside: Vec3, m: Mtl) {
        let mut n = (b - a).cross(c - a).normalize_or_zero();
        if n == Vec3::ZERO {
            return;
        }
        if n.dot((a + b + c) / 3.0 - inside) < 0.0 {
            n = -n;
        }
        for p in [a, b, c] {
            self.v.push(MVert { p, n, m });
        }
    }

    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, inside: Vec3, m: Mtl) {
        self.tri(a, b, c, inside, m);
        self.tri(a, c, d, inside, m);
    }

    /// Loft along X through rings `[x, y, z, sy, sz]` (centre and half sizes) of a
    /// unit `profile`; `mt(ring, segment)` picks each panel's material. Optional
    /// end caps on the first / last ring.
    fn loft(
        &mut self,
        rings: &[[f32; 5]],
        profile: &[Vec2],
        cap_first: Option<Mtl>,
        cap_last: Option<Mtl>,
        mt: impl Fn(usize, usize) -> Mtl,
    ) {
        let pt = |r: &[f32; 5], p: Vec2| vec3(r[0], r[1] + r[3] * p.x, r[2] + r[4] * p.y);
        let ctr = |r: &[f32; 5]| vec3(r[0], r[1], r[2]);
        let k = profile.len();
        for i in 0..rings.len() - 1 {
            let (r0, r1) = (&rings[i], &rings[i + 1]);
            let inside = (ctr(r0) + ctr(r1)) * 0.5;
            for s in 0..k {
                let (p0, p1) = (profile[s], profile[(s + 1) % k]);
                self.quad(pt(r0, p0), pt(r0, p1), pt(r1, p1), pt(r1, p0), inside, mt(i, s));
            }
        }
        let n = rings.len();
        for (cap, ri, other) in [(cap_first, 0, 1), (cap_last, n - 1, n - 2)] {
            if let Some(m) = cap {
                let r = &rings[ri];
                let c = ctr(r);
                let inside = c + (ctr(&rings[other]) - c) * 0.5;
                for s in 0..k {
                    self.tri(c, pt(r, profile[s]), pt(r, profile[(s + 1) % k]), inside, m);
                }
            }
        }
    }

    /// Flat plate: `outline` (star-shaped around its centroid) in the plane
    /// spanned by `ax`, `ay` at `origin`, extruded `thick` along the normal.
    fn slab(&mut self, outline: &[Vec2], origin: Vec3, ax: Vec3, ay: Vec3, thick: f32, face: Mtl, edge: Mtl) {
        let n = ax.cross(ay).normalize() * (thick * 0.5);
        let w = |p: Vec2| origin + ax * p.x + ay * p.y;
        let c = w(outline.iter().copied().sum::<Vec2>() / outline.len() as f32);
        let k = outline.len();
        let convex = k <= 4; // triangles and the (convex) quads used here: fan from a corner
        for s in 0..k {
            let (a, b) = (w(outline[s]), w(outline[(s + 1) % k]));
            if !convex {
                self.tri(c + n, a + n, b + n, c, face);
                self.tri(c - n, a - n, b - n, c, face);
            } else if s >= 1 && s + 1 < k {
                let o = w(outline[0]);
                self.tri(o + n, a + n, b + n, c, face);
                self.tri(o - n, a - n, b - n, c, face);
            }
            self.quad(a + n, b + n, b - n, a - n, c, edge);
        }
    }
}

// Player livery
const GRAPHITE: Mtl = mtl(0.17, 0.18, 0.20, 0.45);
const GRAPHITE_DK: Mtl = mtl(0.10, 0.105, 0.12, 0.35);
const LIVERY_WHITE: Mtl = mtl(0.86, 0.88, 0.90, 0.55);
const ACCENT: Mtl = mtl(0.10, 0.72, 0.95, 0.5);
const CANOPY: Mtl = mtl(0.05, 0.09, 0.14, 1.0);
const TITANIUM: Mtl = mtl(0.38, 0.38, 0.40, 0.8);
const GUNMETAL: Mtl = mtl(0.22, 0.23, 0.25, 0.7);
const NOZZLE_HOT: Mtl = hot(0.75, 0.95, 1.0);

/// Nozzle centres of the player's ship (forward, right, up).
const NOZZLES: [(f64, f64, f64); 2] = [(-0.30, -0.048, -0.014), (-0.30, 0.048, -0.014)];
/// Navigation lights: left wingtip (red), right wingtip (green), tail strobe.
const NAV_LEFT: (f64, f64, f64) = (-0.075, -0.276, -0.014);
const NAV_RIGHT: (f64, f64, f64) = (-0.075, 0.276, -0.014);
const NAV_TAIL: (f64, f64, f64) = (-0.235, 0.0, 0.035);

/// The player's fighter: tapered beveled fuselage, glossy canopy, swept wings
/// with wingtip rails, twin canted fins, recessed twin engine nacelles, two gun
/// pods whose muzzles sit at `GUN_PORTS` and a ventral torpedo tube at
/// `TORPEDO_PORT`. About 0.64 long (nose 0.345, nozzles -0.30).
fn build_fighter() -> Model {
    let mut m = Model::default();
    let oct = bevel_profile(0.55, 0.35);
    // fuselage: white nose top, cyan side stripe, graphite elsewhere, darker belly
    let fus = [
        [0.345, 0.0, -0.004, 0.004, 0.003],
        [0.30, 0.0, -0.002, 0.022, 0.018],
        [0.22, 0.0, 0.0, 0.040, 0.032],
        [0.12, 0.0, 0.002, 0.056, 0.044],
        [0.00, 0.0, 0.0, 0.066, 0.050],
        [-0.12, 0.0, 0.0, 0.074, 0.050],
        [-0.22, 0.0, -0.002, 0.072, 0.046],
        [-0.26, 0.0, -0.004, 0.064, 0.040],
    ];
    m.loft(&fus, &oct, None, Some(GRAPHITE_DK), |ring, seg| match seg {
        0..=2 if ring <= 3 => LIVERY_WHITE,
        1 if ring == 4 => LIVERY_WHITE,
        3 | 7 if (2..=5).contains(&ring) => ACCENT,
        4..=6 => GRAPHITE_DK,
        _ => GRAPHITE,
    });
    // canopy: glossy dark glass with a graphite frame ring
    let canopy = [
        [0.20, 0.0, 0.028, 0.004, 0.003],
        [0.15, 0.0, 0.040, 0.026, 0.020],
        [0.07, 0.0, 0.048, 0.034, 0.028],
        [-0.01, 0.0, 0.046, 0.030, 0.024],
        [-0.06, 0.0, 0.038, 0.012, 0.010],
    ];
    m.loft(&canopy, &oct, None, Some(GRAPHITE), |ring, _| if ring == 2 { mtl(0.07, 0.12, 0.18, 1.0) } else { CANOPY });
    for s in [-1.0f32, 1.0] {
        let y = |v: f32| v * s;
        // swept wing
        let wing = [vec2(0.04, y(0.06)), vec2(-0.15, y(0.27)), vec2(-0.21, y(0.27)), vec2(-0.21, y(0.07))];
        m.slab(&wing, vec3(0.0, 0.0, -0.014), Vec3::X, Vec3::Y, 0.012, GRAPHITE, LIVERY_WHITE);
        // wing root extension carrying the gun pod
        let strake = [vec2(0.16, y(0.04)), vec2(0.06, y(0.125)), vec2(-0.02, y(0.125)), vec2(0.02, y(0.06))];
        m.slab(&strake, vec3(0.0, 0.0, -0.012), Vec3::X, Vec3::Y, 0.010, GRAPHITE, GRAPHITE_DK);
        // gun pod and barrel (muzzle = GUN_PORTS)
        let gy = y(0.125);
        let gz = -0.012;
        let hex = ngon(6, 0.0);
        m.loft(
            &[[0.10, gy, gz, 0.014, 0.014], [0.03, gy, gz, 0.018, 0.018], [-0.04, gy, gz, 0.016, 0.016], [-0.07, gy, gz, 0.006, 0.006]],
            &hex,
            Some(GUNMETAL),
            None,
            |r, _| if r == 0 { LIVERY_WHITE } else { GRAPHITE },
        );
        m.loft(
            &[[GUN_PORTS[0].0 as f32 + 0.005, gy, gz, 0.0065, 0.0065], [0.10, gy, gz, 0.0065, 0.0065]],
            &hex,
            Some(mtl(0.02, 0.02, 0.02, 0.0)),
            None,
            |_, _| TITANIUM,
        );
        // wingtip rail with an accent tip (the nav light sits on its nose)
        let ty = y(0.274);
        m.loft(
            &[[-0.06, ty, -0.014, 0.004, 0.004], [-0.09, ty, -0.014, 0.011, 0.011], [-0.22, ty, -0.014, 0.011, 0.011], [-0.245, ty, -0.014, 0.005, 0.005]],
            &hex,
            None,
            None,
            |r, _| if r == 0 { ACCENT } else { LIVERY_WHITE },
        );
        // twin canted fins (20 degrees outwards) with accent tips
        let cant = 20f32.to_radians();
        let fy = vec3(0.0, cant.sin() * s, cant.cos());
        let fin = [vec2(-0.10, 0.0), vec2(-0.1846, 0.11), vec2(-0.2458, 0.11), vec2(-0.25, 0.0)];
        let tip = [vec2(-0.1846, 0.11), vec2(-0.20, 0.13), vec2(-0.245, 0.13), vec2(-0.2458, 0.11)];
        let root = vec3(0.0, y(0.05), 0.03);
        m.slab(&fin, root, Vec3::X, fy, 0.008, GRAPHITE, GRAPHITE_DK);
        m.slab(&tip, root, Vec3::X, fy, 0.008, ACCENT, ACCENT);
        // engine nacelle, titanium nozzle and the hot core inside it
        let ny = NOZZLES[0].1.abs() as f32 * s;
        let nz = NOZZLES[0].2 as f32;
        let oct8 = ngon(8, PI / 8.0);
        m.loft(
            &[[-0.06, ny, nz, 0.010, 0.010], [-0.10, ny, nz, 0.030, 0.030], [-0.24, ny, nz, 0.033, 0.033], [-0.272, ny, nz, 0.031, 0.031]],
            &oct8,
            None,
            None,
            |r, seg| if r == 1 && seg < 4 { GRAPHITE } else { GRAPHITE_DK },
        );
        m.loft(&[[-0.272, ny, nz, 0.031, 0.031], [-0.30, ny, nz, 0.026, 0.026]], &oct8, None, None, |_, _| TITANIUM);
        m.loft(&[[-0.274, ny, nz, 0.024, 0.024], [-0.292, ny, nz, 0.022, 0.022]], &oct8, None, Some(NOZZLE_HOT), |_, _| mtl(0.5, 0.75, 0.9, 0.0));
    }
    // ventral torpedo tube (muzzle = TORPEDO_PORT)
    let tz = TORPEDO_PORT.1 as f32 + 0.008;
    m.loft(
        &[[TORPEDO_PORT.0 as f32, 0.0, tz, 0.014, 0.014], [0.05, 0.0, tz, 0.016, 0.016], [-0.03, 0.0, tz + 0.01, 0.006, 0.006]],
        &ngon(6, PI / 6.0),
        Some(mtl(0.02, 0.02, 0.02, 0.0)),
        None,
        |r, _| if r == 0 { GRAPHITE_DK } else { GRAPHITE },
    );
    m
}

const DRONE_PLATE: Mtl = mtl(0.46, 0.48, 0.53, 0.6);
const DRONE_DARK: Mtl = mtl(0.20, 0.20, 0.24, 0.5);
const HOSTILE_RED: Mtl = mtl(0.72, 0.14, 0.10, 0.5);
const DRONE_EYE: Mtl = hot(1.0, 0.18, 0.08);
/// Drone thruster positions (model space; +X faces the player).
const DRONE_THRUSTERS: [(f32, f32, f32); 4] = [(-0.245, 0.085, 0.0), (-0.245, -0.085, 0.0), (-0.245, 0.0, 0.085), (-0.245, 0.0, -0.085)];

/// Hostile drone (radius ~0.3): faceted armoured hexagonal core with a glowing
/// red eye, four spiky fins, a broken armour ring and four small thrusters.
fn build_drone() -> Model {
    let mut m = Model::default();
    let hex = ngon(6, PI / 6.0);
    m.loft(
        &[
            [0.17, 0.0, 0.0, 0.075, 0.075],
            [0.13, 0.0, 0.0, 0.13, 0.13],
            [0.03, 0.0, 0.0, 0.165, 0.165],
            [-0.09, 0.0, 0.0, 0.15, 0.15],
            [-0.17, 0.0, 0.0, 0.085, 0.085],
            [-0.20, 0.0, 0.0, 0.03, 0.03],
        ],
        &hex,
        Some(DRONE_DARK),
        Some(DRONE_DARK),
        |r, seg| match r {
            0 => HOSTILE_RED,
            1 | 2 => {
                if seg % 2 == 0 {
                    DRONE_PLATE
                } else {
                    DRONE_DARK
                }
            }
            _ => DRONE_DARK,
        },
    );
    // the eye: an emissive lens just proud of the front face
    m.loft(&[[0.172, 0.0, 0.0, 0.05, 0.05], [0.18, 0.0, 0.0, 0.035, 0.035]], &hex, None, Some(DRONE_EYE), |_, _| DRONE_EYE);
    for k in 0..4 {
        let a = PI / 4.0 + k as f32 * PI / 2.0;
        let d = vec3(0.0, a.cos(), a.sin());
        let spike = [vec2(0.08, 0.12), vec2(-0.07, 0.40), vec2(-0.12, 0.12)];
        let col = if k % 2 == 0 { DRONE_PLATE } else { HOSTILE_RED };
        m.slab(&spike, Vec3::ZERO, Vec3::X, d, 0.016, col, DRONE_DARK);
        // armour ring segment between two spikes (annular sector in the YZ plane)
        let c = a + PI / 4.0;
        let ring: Vec<Vec2> = [(0.24, -0.42), (0.30, -0.42), (0.30, 0.0), (0.30, 0.42), (0.24, 0.42), (0.24, 0.0)]
            .iter()
            .map(|&(r, da)| Vec2::from_angle(c + da) * r)
            .collect();
        m.slab(&ring, vec3(-0.03, 0.0, 0.0), Vec3::Y, Vec3::Z, 0.035, DRONE_DARK, HOSTILE_RED);
    }
    for &(x, y, z) in &DRONE_THRUSTERS {
        m.loft(&[[-0.15, y, z, 0.028, 0.028], [x, y, z, 0.024, 0.024]], &ngon(6, 0.0), None, Some(hot(1.0, 0.55, 0.2)), |_, _| GUNMETAL);
    }
    m
}

const GS_HULL: Mtl = mtl(0.34, 0.36, 0.38, 0.45);
const GS_PLATE: Mtl = mtl(0.26, 0.27, 0.29, 0.4);
const WARN_ORANGE: Mtl = mtl(1.0, 0.48, 0.08, 0.35);
/// Gunship engine nozzles (model space).
const GUNSHIP_ENGINES: [(f32, f32, f32); 4] = [(-0.66, 0.10, 0.0), (-0.66, -0.10, 0.0), (-0.58, 0.30, 0.0), (-0.58, -0.30, 0.0)];

/// Heavy gunship (radius ~0.6, ~2.9x the drone): bulky beveled armoured hull,
/// two side sponsons, three turret barrels whose muzzles are the burst origins
/// (`GUNSHIP_BARRELS` across, 0.65 forward), four engines, warning stripes.
fn build_gunship() -> Model {
    let mut m = Model::default();
    let oct = bevel_profile(0.6, 0.45);
    m.loft(
        &[
            [0.56, 0.0, -0.02, 0.07, 0.045],
            [0.48, 0.0, 0.0, 0.16, 0.10],
            [0.30, 0.0, 0.02, 0.24, 0.16],
            [0.00, 0.0, 0.03, 0.27, 0.19],
            [-0.30, 0.0, 0.02, 0.27, 0.18],
            [-0.50, 0.0, 0.0, 0.22, 0.14],
            [-0.58, 0.0, 0.0, 0.18, 0.11],
        ],
        &oct,
        Some(hot(1.0, 0.22, 0.08)),
        Some(GS_PLATE),
        |r, seg| match (r, seg) {
            (1, 0..=2) => WARN_ORANGE,
            (3, 3) | (3, 7) => WARN_ORANGE,
            (_, 4..=6) => GS_PLATE,
            (2, _) | (4, _) if seg % 2 == 1 => GS_PLATE,
            _ => GS_HULL,
        },
    );
    let box4 = bevel_profile(0.7, 0.7);
    for s in [-1.0f32, 1.0] {
        let y = 0.30 * s;
        m.loft(
            &[[0.30, y, 0.0, 0.05, 0.05], [0.22, y, 0.0, 0.08, 0.08], [-0.40, y, 0.0, 0.08, 0.08], [-0.50, y, 0.0, 0.065, 0.065]],
            &box4,
            Some(GS_PLATE),
            None,
            |r, seg| if r == 1 && (1..=2).contains(&seg) { WARN_ORANGE } else if seg >= 4 { GS_PLATE } else { GS_HULL },
        );
        // armour skirt joining sponson and hull
        m.slab(
            &[vec2(0.20, 0.18 * s), vec2(0.20, 0.30 * s), vec2(-0.40, 0.30 * s), vec2(-0.45, 0.18 * s)],
            vec3(0.0, 0.0, -0.01),
            Vec3::X,
            Vec3::Y,
            0.05,
            GS_PLATE,
            WARN_ORANGE,
        );
    }
    // turret barrels; the bolt origin is 0.65 ahead at GUNSHIP_BARRELS across
    for &b in &GUNSHIP_BARRELS {
        let y = b as f32;
        let x0 = if y == 0.0 { 0.45 } else { 0.24 };
        let hex = ngon(6, 0.0);
        m.loft(&[[x0 - 0.06, y, 0.0, 0.045, 0.045], [x0 + 0.04, y, 0.0, 0.045, 0.045]], &hex, Some(GUNMETAL), Some(GUNMETAL), |_, _| GS_PLATE);
        m.loft(&[[0.60, y, 0.0, 0.022, 0.022], [x0 + 0.04, y, 0.0, 0.022, 0.022]], &hex, None, None, |_, _| GUNMETAL);
        m.loft(&[[0.65, y, 0.0, 0.03, 0.03], [0.60, y, 0.0, 0.03, 0.03]], &hex, Some(mtl(0.03, 0.03, 0.03, 0.0)), Some(TITANIUM), |_, _| TITANIUM);
    }
    // dorsal fin and engine bells
    m.slab(&[vec2(-0.10, 0.0), vec2(-0.42, 0.17), vec2(-0.54, 0.17), vec2(-0.52, 0.0)], vec3(0.0, 0.0, 0.18), Vec3::X, Vec3::Z, 0.025, GS_HULL, WARN_ORANGE);
    for &(x, y, z) in &GUNSHIP_ENGINES {
        let r0 = if y.abs() > 0.2 { 0.045 } else { 0.06 };
        m.loft(&[[x + 0.10, y, z, r0 * 0.8, r0 * 0.8], [x, y, z, r0, r0]], &ngon(8, PI / 8.0), None, Some(hot(1.0, 0.5, 0.15)), |_, _| TITANIUM);
    }
    m
}

/// Irregular hull fragments for explosion debris (unit size).
fn build_chunks() -> Vec<Model> {
    let mut rng = Rng(0xD3B5_1A77_0042_9E11);
    let mats = [DRONE_PLATE, DRONE_DARK, HOSTILE_RED, GS_HULL, WARN_ORANGE, GUNMETAL];
    (0..6)
        .map(|k| {
            let mut m = Model::default();
            let pts: Vec<Vec3> = (0..5).map(|_| rng.unit() * vec3(1.0, rng.range(0.3, 0.8), rng.range(0.15, 0.5))).collect();
            let c = pts.iter().copied().sum::<Vec3>() / 5.0;
            for i in 0..5 {
                for j in i + 1..5 {
                    for l in j + 1..5 {
                        m.tri(pts[i], pts[j], pts[l], c, mats[k]);
                    }
                }
            }
            m
        })
        .collect()
}

/// Append a model at `pos` with rotation `m` (columns = model axes in world).
/// `flash` mixes towards white (hit), `ember` towards hot orange (debris).
fn draw_model(batch: &mut Batch, model: &Model, pos: Vec3, m: Mat3, scale: f32, flash: f32, ember: f32) {
    let n = model.v.len();
    let mut start = 0;
    while start < n {
        let count = (n - start).min(7998);
        batch.ensure(count);
        let base = batch.base();
        for (j, v) in model.v[start..start + count].iter().enumerate() {
            let mut col = v.m.col;
            let mut emit = v.m.emit;
            if ember > 0.0 {
                col = mix(col, rgba(1.0, 0.42, 0.10, 1.0), ember);
                emit = emit.max(ember * 0.85);
            }
            if flash > 0.0 {
                col = mix(col, WHITE, flash);
                emit = emit.max(flash * 0.8);
            }
            batch.vert(pos + m * (v.p * scale), vec2(v.m.gloss, 1.0), col, (m * v.n).extend(emit));
            batch.i.push(base + j as u16);
        }
        start += count;
    }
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
/// Free-look sensitivity (radians per half-screen-width of mouse travel).
const FREE_LOOK_SENS: f32 = 2.4;
/// Side / height offset of the demo's chase camera (radians) so the ship's
/// silhouette and its beams are visible in screenshots.
const DEMO_CHASE_YAW: f64 = 0.35;
const DEMO_CHASE_PITCH: f64 = 0.12;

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
    // camera rig (cockpit / chase) and ship effects
    rig: CameraRig,
    pose: Option<Pose>,
    free_held: bool,
    /// Smoothed distance of the crosshair's convergence point ahead of the nose.
    conv: f32,
    shield_fx: f32,
    smoke: Vec<Particle>,
    debris: Vec<Debris>,
    last_blast_vel: Vec3,
    closeup: bool,
    // sound
    sound: SoundMode,
    muted: bool,
    /// One-shots requested this frame (played by `Audio::frame`).
    sfx: Vec<SfxCue>,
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
            rig: {
                let mut r = CameraRig::new(args.view);
                if let Some(z) = args.zoom {
                    r.zoom = z;
                }
                r
            },
            pose: None,
            free_held: false,
            conv: CONVERGE as f32,
            shield_fx: 0.0,
            smoke: Vec::new(),
            debris: Vec::new(),
            last_blast_vel: Vec3::ZERO,
            closeup: args.closeup,
            sound: if !args.wants_sound() {
                SoundMode::Off
            } else if AUDIO_FAILED.load(Ordering::Relaxed) {
                SoundMode::Unavailable
            } else {
                SoundMode::On
            },
            muted: false,
            sfx: Vec::new(),
        }
    }

    /// The HUD shows 静音 when sound is wanted but muted or unavailable.
    fn shows_muted(&self) -> bool {
        self.sound == SoundMode::Unavailable || (self.sound == SoundMode::On && self.muted)
    }

    /// Queue a one-shot sound (volume 0..1, before mix levels).
    fn cue(&mut self, sfx: Sfx, vol: f32) {
        self.sfx.push(SfxCue { sfx, vol });
    }

    /// Queue a sound at world position `pos`, attenuated by its distance to the
    /// ship (`reach` = distance of half volume).
    fn cue_at(&mut self, sfx: Sfx, pos: V3, reach: f64, vol: f32) {
        let d = (pos - self.game.player.body.pos).norm();
        self.cue(sfx, vol * sfx::attenuation(d, reach));
    }

    fn restart(&mut self, wave: usize) {
        self.game = Game::new(wave);
        self.paused = false;
        self.particles.clear();
        self.smoke.clear();
        self.debris.clear();
        self.shield_fx = 0.0;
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
        if is_key_pressed(KeyCode::N) && self.sound != SoundMode::Off {
            self.muted = !self.muted;
            let msg = if self.sound == SoundMode::Unavailable {
                "未检测到音频设备：静音运行"
            } else if self.muted {
                "声音：静音"
            } else {
                "声音：开"
            };
            self.toast(msg.into(), HUD);
            self.cue(Sfx::UiClick, 1.0);
        }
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
                    self.cue(Sfx::UiClick, 1.0);
                }
            }
            Screen::Playing => self.update_play(dt),
        }
        self.update_grab(dt);
        self.update_effects(dt);
        if self.screen == Screen::Playing {
            if self.demo && self.rig.mode == ViewMode::Chase {
                // fixed side offset (held free look) so the ship's silhouette shows
                self.rig.free_yaw = DEMO_CHASE_YAW;
                self.rig.free_pitch = DEMO_CHASE_PITCH;
                self.free_held = true;
            }
            let pl = &self.game.player;
            self.pose = Some(self.rig.update(dt as f64, pl.body.pos, &pl.att, self.free_held));
            // crosshair convergence: what the laser hits, else a locked target
            // near the nose, else the default distance
            let pp = pl.body.pos;
            let mut want = CONVERGE;
            if self.game.laser.firing && (self.game.laser.hit_enemy.is_some() || self.game.laser.hit_body.is_some()) {
                want = (self.game.laser.end - pp).norm();
            } else if let Some(d) = self
                .game
                .enemies
                .iter()
                .filter(|e| pl.att.fwd.dot((e.body.pos - pp).normalized()) > 0.985)
                .map(|e| (e.body.pos - pp).norm())
                .min_by(|a, b| a.total_cmp(b))
            {
                want = d;
            }
            let want = want.clamp(1.0, 25.0) as f32;
            self.conv += (want - self.conv) * (1.0 - (-8.0 * dt).exp());
        }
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
            self.cue(Sfx::UiPause, 1.0);
        }
        if is_key_pressed(KeyCode::R) {
            self.restart(self.start_wave);
            self.cue(Sfx::UiClick, 1.0);
            return;
        }
        if is_key_pressed(KeyCode::Tab) {
            self.released = !self.released;
        }
        if is_key_pressed(KeyCode::V) {
            self.rig.toggle();
            let msg = if self.rig.mode == ViewMode::Chase { "视角：第三人称" } else { "视角：驾驶舱" };
            self.toast(msg.into(), HUD);
        }
        if is_key_pressed(KeyCode::H) {
            self.game.attitude_hold = !self.game.attitude_hold;
            let msg = if self.game.attitude_hold { "轨道姿态保持：开" } else { "轨道姿态保持：关（惯性姿态）" };
            self.toast(msg.into(), HUD);
        }
        let wheel = mouse_wheel().1;
        if wheel != 0.0 && !self.demo {
            self.rig.zoom_by(0.88f64.powf(wheel.clamp(-5.0, 5.0) as f64));
        }
        self.free_held = !self.demo
            && self.rig.mode == ViewMode::Chase
            && (is_key_down(KeyCode::LeftAlt) || is_key_down(KeyCode::RightAlt) || is_mouse_button_down(MouseButton::Middle));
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
                Phase::WaveClear { .. } => {
                    self.game.next_wave();
                    self.cue(Sfx::UiClick, 1.0);
                }
                Phase::Victory { .. } => {
                    self.screen = Screen::Title;
                    self.cue(Sfx::UiClick, 1.0);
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
                if self.free_held {
                    // orbit the camera (mouse right = view turns right) without steering
                    let k = FREE_LOOK_SENS / MOUSE_SENS;
                    let yaw = -d.x * MOUSE_SENS * k;
                    let pitch = d.y * MOUSE_SENS * (sh / sw) * k;
                    self.rig.free_look(-yaw as f64, -pitch as f64);
                    return;
                }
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
                if self.free_held {
                    self.rig.free_look(-yaw as f64 * 1.5, -pitch as f64 * 1.5);
                    return;
                }
                self.game.player.att.rotate(pitch as f64, yaw as f64, 0.0);
            }
        }
    }

    fn handle_events(&mut self) {
        let events = std::mem::take(&mut self.game.events);
        let cam_pos = g(self.game.player.body.pos);
        // an enemy's death explosion comes with a Kill at the same position
        let kills: Vec<(V3, EnemyKind)> = events
            .iter()
            .filter_map(|e| if let Event::Kill { pos, kind, .. } = e { Some((*pos, *kind)) } else { None })
            .collect();
        for e in events {
            match e {
                Event::Explosion { pos, vel, big } => {
                    match kills.iter().find(|(kp, _)| (*kp - pos).norm() < 1e-9) {
                        Some((_, EnemyKind::Gunship)) => self.cue_at(Sfx::ExplosionBig, pos, 6.0, 1.0),
                        Some((_, EnemyKind::Drone)) => self.cue_at(Sfx::ExplosionSmall, pos, 6.0, 1.0),
                        None if big => self.cue_at(Sfx::ExplosionBig, pos, 6.0, 1.0),
                        None => self.cue_at(Sfx::TorpedoBoom, pos, 6.0, 1.0),
                    }
                    let p = g(pos);
                    let v = g(vel) * TIME_SCALE as f32;
                    self.last_blast_vel = v;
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
                    let loud = (0.6 + damage as f32 / 30.0).min(1.0);
                    self.cue(if self.game.player.shield > 0.0 { Sfx::ShieldHit } else { Sfx::HullHit }, loud);
                    let pl = &self.game.player;
                    if pl.shield > 0.0 {
                        // absorbed by the shield: shimmer, softer jolt
                        self.shield_fx = 1.0;
                        self.damage_flash = (self.damage_flash + damage as f32 / 60.0).min(1.0);
                    } else {
                        self.damage_flash = (self.damage_flash + damage as f32 / 20.0).min(1.0);
                        let p = g(pl.body.pos);
                        let base = g(pl.body.vel) * TIME_SCALE as f32;
                        for _ in 0..14 {
                            let dir = self.rng.unit();
                            self.particles.push(Particle {
                                pos: p + dir * 0.12,
                                vel: base + dir * self.rng.range(0.4, 1.4),
                                age: 0.0,
                                life: self.rng.range(0.2, 0.5),
                                size: self.rng.range(0.012, 0.03),
                                col: rgba(1.0, 0.75, 0.4, 1.0),
                            });
                        }
                    }
                    self.shake = (self.shake + damage as f32 / 25.0).min(1.0);
                }
                Event::Kill { pos, kind, score } => {
                    self.cue_at(Sfx::Crackle, pos, 3.0, if kind == EnemyKind::Gunship { 1.0 } else { 0.7 });
                    // tumbling hull fragments
                    let (n, r) = if kind == EnemyKind::Gunship { (24, 0.6f32) } else { (11, 0.3) };
                    let p = g(pos);
                    for _ in 0..n {
                        let dir = self.rng.unit();
                        self.debris.push(Debris {
                            pos: p + dir * r * 0.4,
                            vel: self.last_blast_vel + dir * self.rng.range(0.3, 1.5) * (0.7 + r),
                            axis: self.rng.unit(),
                            angle: self.rng.range(0.0, 6.28),
                            spin: self.rng.range(2.0, 9.0),
                            size: r * self.rng.range(0.10, 0.28),
                            age: 0.0,
                            life: self.rng.range(2.2, 4.0),
                            model: (self.rng.next() * 6.0) as usize % 6,
                        });
                    }
                    let name = if kind == EnemyKind::Drone { "无人机" } else { "重型炮艇" };
                    self.popups.push(Popup { pos: g(pos), age: 0.0, text: format!("+{score}"), col: AMBER });
                    self.toast(format!("击毁{name}  +{score}"), AMBER);
                }
                Event::Picked { pos, kind } => {
                    self.cue(
                        match kind {
                            PickupKind::Hull => Sfx::PickupHull,
                            PickupKind::Torpedoes => Sfx::PickupTorpedoes,
                            PickupKind::Fuel => Sfx::PickupFuel,
                        },
                        1.0,
                    );
                    let (t, c) = match kind {
                        PickupKind::Hull => ("船体 +30", pickup_color(kind)),
                        PickupKind::Torpedoes => ("鱼雷 +2", pickup_color(kind)),
                        PickupKind::Fuel => ("燃料 +20", pickup_color(kind)),
                    };
                    self.popups.push(Popup { pos: g(pos), age: 0.0, text: t.into(), col: c });
                    self.toast(format!("拾取补给：{t}"), c);
                }
                Event::TorpedoLaunched => {
                    self.muzzle = 1.0;
                    self.cue(Sfx::TorpedoLaunch, 1.0);
                }
                Event::Overheated => {
                    self.toast("激光过热！冷却中".into(), RED);
                    self.cue(Sfx::Overheat, 1.0);
                    self.cue(Sfx::CoolHiss, 1.0);
                }
                Event::EnemyFired { pos } => {
                    self.cue_at(Sfx::Bolt, pos, 2.5, 1.0);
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
                    self.cue(Sfx::Fanfare, 1.0);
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
                    self.cue(Sfx::DeathSting, 1.0);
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

    /// Number of particles to emit this frame for `rate` per second.
    fn emit_count(&mut self, rate: f32, dt: f32) -> usize {
        (rate * dt + self.rng.next()).floor() as usize
    }

    /// Engine plume, RCS puffs and damage smoke of the player's ship, smoke and
    /// fire from damaged enemies.
    fn ship_effects(&mut self, dt: f32) {
        if !self.game.alive() {
            return;
        }
        // the ship's own plume / RCS / smoke only matter when it is seen from outside
        let outside = self.rig.eased() > 0.2;
        let pl = self.game.player.clone();
        let base = g(pl.body.vel) * TIME_SCALE as f32;
        let fwd = g(pl.att.fwd);
        let lt = pl.att.to_local(pl.thrust);
        let main = (lt.x / MAIN_THRUST).clamp(0.0, 1.0) as f32;
        let pt = |o: (f64, f64, f64)| g(pl.body.pos + pl.att.fwd * o.0 + pl.att.right() * o.1 + pl.att.up * o.2);
        // engine plume particles
        let n = if outside { self.emit_count(10.0 + 70.0 * main, dt) } else { 0 };
        for _ in 0..n {
            for &nz in &NOZZLES {
                let j = self.rng.unit() * 0.08;
                self.particles.push(Particle {
                    pos: pt(nz) - fwd * self.rng.range(0.0, 0.05),
                    vel: base - fwd * self.rng.range(0.8, 1.6) * (0.4 + main) + j,
                    age: 0.0,
                    life: self.rng.range(0.12, 0.28),
                    size: self.rng.range(0.012, 0.022) * (1.0 + main),
                    col: if main > 0.97 { rgba(0.75, 0.9, 1.0, 1.0) } else { rgba(0.4, 0.75, 1.0, 1.0) },
                });
            }
        }
        // RCS puffs on the firing side (opposite to the commanded acceleration)
        let rcs = [
            (lt.y / RCS_THRUST, vec3(0.0, -1.0, 0.0), [(0.16, -0.06, 0.0), (-0.20, -0.09, 0.0)]),
            (-lt.y / RCS_THRUST, vec3(0.0, 1.0, 0.0), [(0.16, 0.06, 0.0), (-0.20, 0.09, 0.0)]),
            (lt.z / RCS_THRUST, vec3(0.0, 0.0, -1.0), [(0.16, 0.0, -0.05), (-0.20, 0.0, -0.06)]),
            (-lt.z / RCS_THRUST, vec3(0.0, 0.0, 1.0), [(0.16, 0.0, 0.05), (-0.20, 0.0, 0.06)]),
            (-lt.x / RCS_THRUST, vec3(1.0, 0.0, 0.0), [(0.30, 0.03, 0.0), (0.30, -0.03, 0.0)]),
        ];
        for (amount, dir_l, spots) in rcs {
            if amount > 0.1 && outside {
                let dir = g(pl.att.to_world(V3::new(dir_l.x as f64, dir_l.y as f64, dir_l.z as f64)));
                let n = self.emit_count(90.0 * amount.min(1.0) as f32, dt);
                for _ in 0..n {
                    for &sp in &spots {
                        self.particles.push(Particle {
                            pos: pt(sp),
                            vel: base + dir * self.rng.range(0.6, 1.2) + self.rng.unit() * 0.12,
                            age: 0.0,
                            life: self.rng.range(0.12, 0.25),
                            size: self.rng.range(0.012, 0.02),
                            col: rgba(0.85, 0.9, 1.0, 1.0),
                        });
                    }
                }
            }
        }
        // damage smoke (and sparks when critical)
        if pl.hull < 40.0 && outside {
            let n = self.emit_count(30.0, dt);
            for _ in 0..n {
                let o = (self.rng.range(-0.25, 0.05) as f64, self.rng.range(-0.08, 0.08) as f64, self.rng.range(-0.02, 0.04) as f64);
                self.smoke.push(Particle {
                    pos: pt(o),
                    vel: base * 0.92 - fwd * 0.15 + self.rng.unit() * 0.08,
                    age: 0.0,
                    life: self.rng.range(0.8, 1.6),
                    size: self.rng.range(0.04, 0.07),
                    col: rgba(0.16, 0.16, 0.17, 0.75),
                });
            }
            if pl.hull < 20.0 {
                let n = self.emit_count(25.0, dt);
                for _ in 0..n {
                    self.particles.push(Particle {
                        pos: pt((-0.1, 0.0, 0.03)) + self.rng.unit() * 0.05,
                        vel: base + self.rng.unit() * 0.5,
                        age: 0.0,
                        life: 0.25,
                        size: 0.018,
                        col: rgba(1.0, 0.6, 0.25, 1.0),
                    });
                }
            }
        }
        // damaged enemies smoke and burn below half health
        let damaged: Vec<(Vec3, Vec3, f32, f32)> = self
            .game
            .enemies
            .iter()
            .filter(|e| e.hp < 0.5 * e.kind.max_hp())
            .map(|e| (g(e.body.pos), g(e.body.vel) * TIME_SCALE as f32, e.kind.radius() as f32, (1.0 - e.hp / e.kind.max_hp()) as f32))
            .collect();
        for (p, v, r, hurt) in damaged {
            let n = self.emit_count(25.0 * hurt * (1.0 + r * 2.0), dt);
            for _ in 0..n {
                let o = self.rng.unit() * r * 0.4;
                self.smoke.push(Particle {
                    pos: p + o,
                    vel: v * 0.9 + o * 0.6 + self.rng.unit() * 0.06,
                    age: 0.0,
                    life: self.rng.range(0.8, 1.5),
                    size: r * self.rng.range(0.22, 0.35),
                    col: rgba(0.15, 0.14, 0.14, 0.7),
                });
                self.particles.push(Particle {
                    pos: p + o * 0.8,
                    vel: v + o * 1.2,
                    age: 0.0,
                    life: self.rng.range(0.15, 0.35),
                    size: r * self.rng.range(0.12, 0.22),
                    col: rgba(1.0, 0.55, 0.15, 1.0),
                });
            }
        }
    }

    fn update_effects(&mut self, dt: f32) {
        if self.screen == Screen::Playing && !self.paused {
            self.ship_effects(dt);
        }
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
        for p in &mut self.smoke {
            p.pos += p.vel * k;
            p.age += k;
        }
        self.smoke.retain(|p| p.age < p.life);
        if self.smoke.len() > 1500 {
            let n = self.smoke.len() - 1500;
            self.smoke.drain(0..n);
        }
        // debris falls in the real gravity field (sim accel x TIME_SCALE^2 per real s^2)
        let ts2 = (TIME_SCALE * TIME_SCALE) as f32;
        for d in &mut self.debris {
            let a = g(self.game.world.gravity_at(V3::new(d.pos.x as f64, d.pos.y as f64, d.pos.z as f64)));
            d.vel += a * ts2 * k;
            d.pos += d.vel * k;
            d.angle += d.spin * k;
            d.age += k;
        }
        self.debris.retain(|d| d.age < d.life);
        self.shield_fx = (self.shield_fx - dt * 2.2).max(0.0);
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
        if self.closeup {
            let pp = pl.body.pos;
            let pick = self
                .game
                .enemies
                .iter()
                .max_by(|a, b| {
                    let key = |e: &combat::Enemy| (e.kind == EnemyKind::Gunship, -(e.body.pos - pp).norm());
                    let (ka, kb) = (key(a), key(b));
                    ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
                });
            if let Some(e) = pick {
                let (p, m) = enemy_pose(e, g(pp), self.time);
                let r = e.kind.radius() as f32;
                let (sa, ca) = 0.6f32.sin_cos();
                let dir = (m.x_axis * ca + m.y_axis * sa + m.z_axis * 0.35).normalize();
                let pos = p + dir * r * 4.2;
                return view_basis(pos, p - pos, m.z_axis, FOVY);
            }
        }
        let pose = self.pose.unwrap_or(Pose { pos: pl.body.pos, fwd: pl.att.fwd, up: pl.att.up });
        let mut f = g(pose.fwd);
        let mut u = g(pose.up);
        if self.shake > 0.0 {
            let s = self.shake * self.shake * 0.02;
            let j = self.rng.unit() * s;
            f = (f + j).normalize();
            u = (u + self.rng.unit() * s).normalize();
        }
        // a far zoomed-out chase camera must not end up inside a planet or moon
        let mut pos = pose.pos;
        for b in &self.game.world.bodies {
            let d = pos - b.pos;
            let min = b.radius * 1.04 + 0.05;
            if d.norm() < min {
                pos = b.pos + d.normalized() * min;
            }
        }
        view_basis(g(pos), f, u, FOVY)
    }
}


// ---------------------------------------------------------------------------
// Sound
//
// macroquad (feature "audio") always creates a quad-snd context together with
// the window. On Linux that spawns a thread which opens ALSA's "default" PCM
// and panics if there is no device (Xvfb / CI); on macOS it opens a CoreAudio
// output queue. The game therefore
//  * never calls any audio function unless sound is wanted (demo, screenshot
//    and icon runs are silent by default; `--sound` / `--no-sound`),
//  * installs a panic hook that turns quad-snd's audio-thread panic into a
//    flag (`AUDIO_FAILED`) and one line on stderr (only if sound was wanted),
//  * silences libasound's own error messages (Linux), and
//  * stops talking to the mixer once the flag is set (quad-snd would print
//    "Audio thread died" for every message sent to a dead thread).
// Volume changes reach the mixer once per 4096-frame block (~93 ms), so loops
// play continuously from start-up and are only faded in and out (no clicks).

/// Set when quad-snd's audio thread died (no device): run silently.
static AUDIO_FAILED: AtomicBool = AtomicBool::new(false);
/// Whether the user asked for sound (decides if the failure is reported).
static AUDIO_WANTED: AtomicBool = AtomicBool::new(false);

/// Master volume applied on top of every effect's mix level.
const MASTER_VOLUME: f32 = 0.7;

fn install_audio_guards(wanted: bool) {
    AUDIO_WANTED.store(wanted, Ordering::Relaxed);
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let from_audio = info.location().is_some_and(|l| l.file().contains("quad-snd") || l.file().contains("quad_snd"));
        if from_audio && std::thread::current().name() != Some("main") {
            AUDIO_FAILED.store(true, Ordering::Relaxed);
            if AUDIO_WANTED.load(Ordering::Relaxed) {
                let msg = info
                    .payload()
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| info.payload().downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                eprintln!("orbit-game: audio unavailable ({msg}); running silently");
            }
            return;
        }
        default_hook(info);
    }));
    #[cfg(target_os = "linux")]
    silence_alsa_errors();
}

/// libasound prints every failed device probe to stderr; the game reports a
/// missing device itself (one line, and only when sound was wanted).
#[cfg(target_os = "linux")]
fn silence_alsa_errors() {
    use std::os::raw::{c_char, c_int};
    // The real handler type is variadic; a handler that ignores the variadic
    // tail is call-compatible on the Linux ABIs (x86-64 SysV, AArch64).
    type Handler = unsafe extern "C" fn(*const c_char, c_int, *const c_char, c_int, *const c_char);
    unsafe extern "C" fn quiet(_: *const c_char, _: c_int, _: *const c_char, _: c_int, _: *const c_char) {}
    #[link(name = "asound")]
    extern "C" {
        fn snd_lib_error_set_handler(handler: Option<Handler>) -> c_int;
    }
    unsafe {
        snd_lib_error_set_handler(Some(quiet));
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SoundMode {
    /// Demo / screenshot / `--no-sound`: the audio is never touched.
    Off,
    /// Sound wanted but no device could be opened.
    Unavailable,
    On,
}

/// A one-shot sound requested by the game (volume 0..1 before mix levels).
struct SfxCue {
    sfx: Sfx,
    vol: f32,
}

/// Loops and the role they play.
const LOOPS: [Sfx; 6] = [Sfx::LaserLo, Sfx::LaserHi, Sfx::EngineLo, Sfx::EngineHi, Sfx::Alarm, Sfx::Ambient];

struct Audio {
    /// Indexed by `Sfx::index`; empty while the sound is off.
    sounds: Vec<Sound>,
    /// Voice book-keeping per voice group (indexed by `Sfx::index` of the group).
    voices: Vec<sfx::Voices>,
    /// Smoothed loop levels (0..1 before mix levels) and what the mixer last got.
    level: [f32; LOOPS.len()],
    sent: [f32; LOOPS.len()],
    clock: f64,
    laser_was: bool,
    rcs_was: bool,
    rcs_t: f32,
    warn_t: f32,
}

impl Audio {
    /// Synthesise and load every sound (only when sound is wanted and the
    /// device is alive) and start the loops at volume 0.
    async fn new(mode: SoundMode) -> Self {
        let mut a = Audio {
            sounds: Vec::new(),
            voices: vec![sfx::Voices::default(); Sfx::ALL.len()],
            level: [0.0; LOOPS.len()],
            sent: [0.0; LOOPS.len()],
            clock: 0.0,
            laser_was: false,
            rcs_was: false,
            rcs_t: 0.0,
            warn_t: 0.0,
        };
        if mode != SoundMode::On {
            return a;
        }
        let wavs: Vec<Vec<u8>> = Sfx::ALL.iter().map(|s| s.wav()).collect();
        if AUDIO_FAILED.load(Ordering::Relaxed) {
            return a;
        }
        for w in &wavs {
            match load_sound_from_bytes(w).await {
                Ok(snd) => a.sounds.push(snd),
                Err(e) => {
                    eprintln!("orbit-game: could not load a sound ({e:?}); running silently");
                    a.forget();
                    return a;
                }
            }
        }
        for s in LOOPS {
            play_sound(&a.sounds[s.index()], PlaySoundParams { looped: true, volume: 0.0 });
        }
        a
    }

    fn live(&self) -> bool {
        !self.sounds.is_empty() && !AUDIO_FAILED.load(Ordering::Relaxed)
    }

    /// Drop the sounds without telling a dead mixer (avoids its console spam).
    fn forget(&mut self) {
        std::mem::forget(std::mem::take(&mut self.sounds));
    }

    /// Play the queued one-shots and steer the loops from the game state.
    fn frame(&mut self, app: &mut App, dt: f32) {
        let cues = std::mem::take(&mut app.sfx);
        if self.sounds.is_empty() {
            return;
        }
        if AUDIO_FAILED.load(Ordering::Relaxed) {
            self.forget();
            app.sound = SoundMode::Unavailable;
            app.toast("未检测到音频设备：静音运行".into(), AMBER);
            return;
        }
        self.clock += dt as f64;
        let muted = app.muted;
        if !muted {
            for c in &cues {
                self.play(c.sfx, c.vol);
            }
        }

        // --- continuous sounds
        let playing = app.screen == Screen::Playing && !app.paused;
        let alive = playing && app.game.alive();
        let pl = &app.game.player;
        let lt = pl.att.to_local(pl.thrust);
        let main = if alive { (lt.x / MAIN_THRUST).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let rcs = if alive { (lt.y.abs().max(lt.z.abs()).max(-lt.x) / RCS_THRUST) as f32 } else { 0.0 };
        let firing = alive && app.game.laser.firing;
        let heat = pl.heat as f32;
        let (lo, hi) = sfx::crossfade(heat);
        let (elo, ehi) = sfx::crossfade(main);
        let engine = main.powf(0.7);
        let alarm = alive && pl.hull < 25.0 && matches!(app.game.phase, Phase::Combat | Phase::WaveClear { .. });
        let fire = if firing { 1.0 } else { 0.0 };
        let targets = [fire * lo, fire * hi, engine * elo, engine * ehi, alarm as i32 as f32, 1.0];
        // attack / release time constants: laser snappy, engine smooth
        let taus = [(0.03, 0.06), (0.03, 0.06), (0.12, 0.25), (0.12, 0.25), (0.05, 0.1), (1.0, 1.0)];
        for (k, s) in LOOPS.iter().enumerate() {
            let target = if muted { 0.0 } else { targets[k] };
            let tau = if target > self.level[k] { taus[k].0 } else { taus[k].1 };
            self.level[k] = sfx::smooth(self.level[k], target, dt, tau);
            if self.level[k] < 1e-3 && target == 0.0 {
                self.level[k] = 0.0;
            }
            let vol = self.level[k] * s.volume() * MASTER_VOLUME;
            if (vol - self.sent[k]).abs() > 0.002 || (vol == 0.0 && self.sent[k] != 0.0) {
                set_sound_volume(&self.sounds[s.index()], vol);
                self.sent[k] = vol;
            }
        }
        if muted {
            self.laser_was = firing;
            self.rcs_was = rcs > 0.1;
            return;
        }
        // laser onset zap
        if firing && !self.laser_was {
            self.play(Sfx::LaserZap, 1.0);
        }
        self.laser_was = firing;
        // RCS puffs: on onset, then every 0.22 s while held
        let rcs_on = rcs > 0.1;
        self.rcs_t -= dt;
        if rcs_on && (!self.rcs_was || self.rcs_t <= 0.0) {
            self.play(Sfx::RcsPuff, (0.5 + 0.5 * rcs.min(1.0)) * if self.rcs_was { 0.7 } else { 1.0 });
            self.rcs_t = 0.22;
        }
        self.rcs_was = rcs_on;
        // impact / deep-space warning beeps
        let warn = alive && (app.game.lost_timer > 0.0 || app.game.world.nearest_surface(pl.body.pos).1 < 0.6);
        self.warn_t -= dt;
        if warn && self.warn_t <= 0.0 {
            self.play(Sfx::WarnBeep, 1.0);
            self.warn_t = 0.75;
        } else if !warn {
            self.warn_t = 0.0;
        }
    }

    /// Start a one-shot, respecting its voice limit; extra simultaneous
    /// instances are ducked so a pile-up of explosions does not distort.
    fn play(&mut self, s: Sfx, vol: f32) {
        if vol < 0.02 || !self.live() {
            return;
        }
        let group = s.voice_group().index();
        if let Some(n) = self.voices[group].start(self.clock, s.duration() as f64, s.max_voices()) {
            let duck = 1.0 / (1.0 + 0.35 * n as f32);
            let v = (vol.min(1.0) * s.volume() * MASTER_VOLUME * duck).min(1.0);
            play_sound(&self.sounds[s.index()], PlaySoundParams { looped: false, volume: v });
        }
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
    fighter: Model,
    drone: Model,
    gunship: Model,
    chunks: Vec<Model>,
    batch: Batch,
}

/// World position of a point given in the player's ship frame (forward, right, up).
fn ship_point(pl: &combat::Player, o: (f64, f64, f64)) -> Vec3 {
    g(pl.body.pos + pl.att.fwd * o.0 + pl.att.right() * o.1 + pl.att.up * o.2)
}

fn ship_frame(pl: &combat::Player) -> Mat3 {
    Mat3::from_cols(g(pl.att.fwd), g(pl.att.right()), g(pl.att.up))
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

/// The player's ship is drawn once the camera has moved out of the cockpit.
fn ship_visible(app: &App, cam: &CamView) -> bool {
    app.death_cam.is_none() && app.game.alive() && (cam.pos - g(app.game.player.body.pos)).length() > 0.32
}

/// Render position and orientation of an enemy (+X towards the player). Drones
/// spin slowly about that axis and bob a little; the gunship stays level.
fn enemy_pose(e: &combat::Enemy, player: Vec3, t: f32) -> (Vec3, Mat3) {
    let p = g(e.body.pos);
    match e.kind {
        EnemyKind::Drone => {
            let m = enemy_frame(p, player, t * 0.9 + e.id as f32);
            (p + m.z_axis * (0.025 * (t * 2.1 + e.id as f32).sin()), m)
        }
        EnemyKind::Gunship => (p, enemy_frame(p, player, 0.0)),
    }
}

/// Laser beam origins: the cockpit's gun ports, or the gun pod muzzles of the
/// ship model in third person.
fn gun_ports(app: &App, cam: &CamView) -> [Vec3; 2] {
    if app.rig.eased() < 0.5 {
        PORTS_NDC.map(|(x, y)| unproject_ndc(cam, x, y, 0.4))
    } else {
        GUN_PORTS.map(|o| ship_point(&app.game.player, o))
    }
}

/// Engine glow and plume (scaled by the main engine's thrust, afterburner at
/// full thrust) and the navigation lights of the player's ship.
fn draw_ship_lights(gfx: &mut Gfx, app: &App, cam: &CamView) {
    let pl = &app.game.player;
    let t = app.time;
    let fwd = g(pl.att.fwd);
    let lt = pl.att.to_local(pl.thrust);
    let main = (lt.x / MAIN_THRUST).clamp(0.0, 1.0) as f32;
    let burner = main > 0.97;
    let fl = 0.9 + 0.1 * (t * 47.0).sin();
    for &nz in &NOZZLES {
        let p = ship_point(pl, nz);
        let core = if burner { rgba(1.0, 1.0, 1.0, 1.0) } else { rgba(0.75, 0.95, 1.0, 0.9) };
        billboard(&mut gfx.batch, cam, p, (0.02 + 0.016 * main) * fl, core);
        billboard(&mut gfx.batch, cam, p, (0.045 + 0.06 * main + if burner { 0.04 } else { 0.0 }) * fl, rgba(0.3, 0.7, 1.0, 0.55 + 0.3 * main));
        let len = 0.06 + 0.42 * main + if burner { 0.25 } else { 0.0 };
        let tail = p - fwd * len * fl;
        beam(&mut gfx.batch, cam, p, tail, 0.022 + 0.01 * main, rgba(0.45, 0.8, 1.0, 0.5 + 0.4 * main), rgba(0.1, 0.3, 1.0, 0.0));
        beam(&mut gfx.batch, cam, p, p - fwd * len * 0.55, 0.008 + 0.004 * main, rgba(0.95, 1.0, 1.0, 0.9), rgba(0.5, 0.85, 1.0, 0.0));
        if burner {
            // shock diamonds
            for k in 1..4 {
                let q = p - fwd * (0.07 * k as f32) * fl;
                billboard(&mut gfx.batch, cam, q, 0.022 - 0.004 * k as f32, rgba(0.9, 0.97, 1.0, 0.8));
            }
        }
    }
    billboard(&mut gfx.batch, cam, ship_point(pl, NAV_LEFT), 0.03, rgba(1.0, 0.15, 0.1, 1.0));
    billboard(&mut gfx.batch, cam, ship_point(pl, NAV_RIGHT), 0.03, rgba(0.15, 1.0, 0.3, 1.0));
    let strobe = (t * 1.1).fract();
    if strobe < 0.07 {
        billboard(&mut gfx.batch, cam, ship_point(pl, NAV_TAIL), 0.10, rgba(1.0, 1.0, 1.0, 1.0));
    } else {
        billboard(&mut gfx.batch, cam, ship_point(pl, NAV_TAIL), 0.012, rgba(1.0, 1.0, 1.0, 0.6));
    }
}

fn draw_play(gfx: &mut Gfx, app: &App, cam: &CamView) {
    let game = &app.game;
    let t = app.time;
    let world = &game.world;
    let player = g(game.player.body.pos);
    draw_backdrop(gfx, cam, world, t);

    // --- opaque: player ship (third person), enemies, debris, torpedo bodies, pick-ups
    gl_use_material(&gfx.mats.lit);
    let ship_visible = ship_visible(app, cam);
    if ship_visible {
        draw_model(&mut gfx.batch, &gfx.fighter, player, ship_frame(&game.player), 1.0, 0.0, 0.0);
    }
    for e in &game.enemies {
        let flash = if e.since_hit < 0.08 { 0.7 } else { 0.0 };
        let (p, m) = enemy_pose(e, player, t);
        let model = if e.kind == EnemyKind::Drone { &gfx.drone } else { &gfx.gunship };
        draw_model(&mut gfx.batch, model, p, m, 1.0, flash, 0.0);
    }
    for d in &app.debris {
        let k = d.age / d.life;
        let m = Mat3::from_axis_angle(d.axis, d.angle);
        let scale = d.size * (1.0 - k * k * k);
        let ember = (1.0 - k * 2.5).max(0.0).powi(2);
        draw_model(&mut gfx.batch, &gfx.chunks[d.model], d.pos, m, scale, 0.0, ember);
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

    // --- smoke (alpha blended, after the opaque pass)
    if !app.smoke.is_empty() {
        gl_use_material(&gfx.mats.smoke);
        for pa in &app.smoke {
            if (pa.pos - cam.pos).length() < 0.25 {
                continue;
            }
            let k = pa.age / pa.life;
            let a = pa.col.a * (1.0 - k) * (k * 8.0).min(1.0);
            billboard(&mut gfx.batch, cam, pa.pos, pa.size * (1.0 + 2.5 * k), with_a(pa.col, a));
        }
        gfx.batch.flush();
    }

    // --- shield shimmer around the ship (third person)
    if ship_visible && app.shield_fx > 0.0 {
        gfx.mats.shield.set_uniform("CamPos", cam.pos);
        gl_use_material(&gfx.mats.shield);
        let pl = &game.player;
        let axes = [g(pl.att.fwd) * 0.40, g(pl.att.right()) * 0.36, g(pl.att.up) * 0.17];
        let a = app.shield_fx;
        draw_ellipsoid(&mut gfx.batch, &gfx.sphere, player, axes, 0.0, |n| {
            let h = ((n.x * 12.9 + n.y * 78.2 + n.z * 37.7).sin() * 43758.5 + t * 9.0).sin() * 0.5 + 0.5;
            rgba(0.35, 0.75, 1.0, a * (0.35 + 0.65 * h))
        });
        gfx.batch.flush();
    }

    // --- lines: orbits, laser, torpedo arc, bolt streaks
    gl_use_material(&gfx.mats.line);
    moon_orbit_lines(gfx, cam, 0.10);
    if let Some(f) = &app.forecast {
        draw_arc(gfx, cam, f, g(game.player.body.pos), t);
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
    let ports = gun_ports(app, cam);
    if game.laser.firing && game.alive() {
        let end = g(game.laser.end);
        let flick = 0.85 + 0.15 * (t * 70.0).sin();
        for &port in &ports {
            let far = 1.0 / (1.0 + (end - port).length() * 0.05);
            beam(&mut gfx.batch, cam, port, end, 0.028, with_a(LASER, 0.55 * flick), with_a(LASER, 0.45 * far));
            beam(&mut gfx.batch, cam, port, end, 0.008, rgba(0.9, 1.0, 1.0, 1.0), rgba(0.85, 1.0, 1.0, 0.8));
        }
        gfx.batch.flush();
    }

    // --- glows
    gl_use_material(&gfx.mats.glow);
    draw_body_glows(gfx, cam, world);
    if ship_visible {
        draw_ship_lights(gfx, app, cam);
    }
    for e in &game.enemies {
        let (p, m) = enemy_pose(e, player, t);
        let pulse = 0.8 + 0.2 * (t * 6.0 + e.id as f32).sin();
        let thrust = (e.thrust.norm() as f32 / e.kind.accel() as f32).min(1.5);
        match e.kind {
            EnemyKind::Drone => {
                billboard(&mut gfx.batch, cam, p + m * vec3(0.19, 0.0, 0.0), 0.10 * pulse, rgba(1.0, 0.25, 0.08, 0.95));
                billboard(&mut gfx.batch, cam, p + m * vec3(0.19, 0.0, 0.0), 0.035, rgba(1.0, 0.85, 0.7, 1.0));
                let blink = ((t * 2.0 + e.id as f32 * 0.37).fract() < 0.25) as i32 as f32;
                for k in 0..4 {
                    let a = PI / 4.0 + k as f32 * PI / 2.0;
                    let tip = p + m * (vec3(-0.07, 0.0, 0.0) + vec3(0.0, a.cos(), a.sin()) * 0.40);
                    billboard(&mut gfx.batch, cam, tip, 0.025 + 0.035 * blink, rgba(1.0, 0.25, 0.2, 0.4 + 0.6 * blink));
                }
                for &(x, y, z) in &DRONE_THRUSTERS {
                    let q = p + m * vec3(x - 0.01, y, z);
                    billboard(&mut gfx.batch, cam, q, 0.04 + 0.05 * thrust, rgba(1.0, 0.55, 0.2, 0.75));
                }
            }
            EnemyKind::Gunship => {
                billboard(&mut gfx.batch, cam, p + m * vec3(0.57, 0.0, -0.02), 0.16 * pulse, rgba(1.0, 0.3, 0.1, 0.9));
                for &(x, y, z) in &GUNSHIP_ENGINES {
                    let q = p + m * vec3(x - 0.01, y, z);
                    billboard(&mut gfx.batch, cam, q, 0.10 + 0.08 * thrust, rgba(1.0, 0.5, 0.18, 0.8));
                    billboard(&mut gfx.batch, cam, q, 0.04, rgba(1.0, 0.9, 0.7, 1.0));
                }
                // warning beacons on the sponsons
                let blink = ((t * 1.5 + e.id as f32 * 0.21).fract() < 0.2) as i32 as f32;
                for sy in [1.0f32, -1.0] {
                    billboard(&mut gfx.batch, cam, p + m * vec3(-0.45, 0.30 * sy, 0.08), 0.03 + 0.06 * blink, rgba(1.0, 0.6, 0.1, 0.5 + 0.5 * blink));
                }
            }
        }
        if e.since_hit < 0.1 {
            billboard(&mut gfx.batch, cam, p, e.kind.radius() as f32 * 1.3, rgba(0.8, 0.95, 1.0, 0.45));
        }
    }
    for d in &app.debris {
        let k = d.age / d.life;
        let heat = (1.0 - k * 2.0).max(0.0);
        if heat > 0.0 {
            billboard(&mut gfx.batch, cam, d.pos, d.size * 1.6 * heat, rgba(1.0, 0.5, 0.15, 0.7 * heat));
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
        // keep the glow small right after launch (it starts next to the camera)
        let near = ((p - cam.pos).length() * 0.12).min(1.0);
        billboard(&mut gfx.batch, cam, p, 0.35 * fl * near, rgba(0.5, 0.8, 1.0, 0.7));
        billboard(&mut gfx.batch, cam, p, 0.1 * near.max(0.3), rgba(1.0, 1.0, 1.0, 1.0));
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
        let p = ship_point(&game.player, (TORPEDO_PORT.0 + 0.02, 0.0, TORPEDO_PORT.1));
        let size = 0.12 * ((p - cam.pos).length() * 0.6).min(1.0);
        billboard(&mut gfx.batch, cam, p, size * app.muzzle, rgba(0.6, 0.85, 1.0, app.muzzle));
    }
    if game.laser.firing && game.alive() {
        let cockpit = app.rig.eased() < 0.5;
        for &port in &ports {
            let size = if cockpit { 0.05 } else { 0.035 };
            billboard(&mut gfx.batch, cam, port, size, rgba(0.6, 0.95, 1.0, 0.9));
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
/// The arc is drawn as the pilot will see it (relative to the coasting ship, in
/// the view frame that turns with the orbit), starting at the torpedo tube.
fn draw_arc(gfx: &mut Gfx, cam: &CamView, f: &Forecast, origin: Vec3, t: f32) {
    let o = V3::new(origin.x as f64, origin.y as f64, origin.z as f64);
    let pts: Vec<Vec3> = f.pilot_view(o).into_iter().map(g).collect();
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
    let hit_at = f.hit.map(|(_, at, tt, ship)| g(f.to_view(o, at, ship, tt)));
    if let Some(p) = hit_at {
        let dist = (p - cam.pos).length();
        let pulse = 0.75 + 0.25 * (t * 8.0).sin();
        billboard(&mut gfx.batch, cam, p, (dist * cam.px_world * 30.0).max(BLAST_RADIUS as f32) * pulse, rgba(0.4, 1.0, 0.5, 0.6));
    }
    if let (Some(_), Some(&p)) = (f.path.impact, pts.last()) {
        let dist = (p - cam.pos).length();
        billboard(&mut gfx.batch, cam, p, (dist * cam.px_world * 24.0).max(0.2), rgba(1.0, 0.25, 0.15, 0.8));
    }
    gfx.batch.flush();
    gl_use_material(&gfx.mats.line);
    if let Some(p) = hit_at {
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
/// `alpha` fades the frame out during the switch to the third-person view.
fn draw_cockpit(sw: f32, sh: f32, shake: Vec2, alpha: f32) {
    let o = shake;
    let frame = rgba(0.035, 0.04, 0.055, 0.97 * alpha);
    let edge = rgba(0.35, 0.55, 0.75, 0.55 * alpha);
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
        let c = rgba(0.10, 0.11, 0.14, alpha);
        draw_triangle(base + perp * 11.0, base - perp * 11.0, tip - perp * 5.0, c);
        draw_triangle(base + perp * 11.0, tip - perp * 5.0, tip + perp * 5.0, c);
        draw_line(base.x + perp.x * 11.0, base.y + perp.y * 11.0, tip.x + perp.x * 5.0, tip.y + perp.y * 5.0, 1.5, edge);
        draw_circle(tip.x, tip.y, 4.0, rgba(0.05, 0.05, 0.07, alpha));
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
        let size = if e.kind == EnemyKind::Gunship { 5.0 } else { 3.5 };
        if clipped {
            // out of range: a hollow marker on the rim, no height stalk
            draw_circle_lines(p.x, p.y, size, 1.5, col);
        } else {
            draw_line(p.x, p.y, p.x, p.y - h, 1.5, with_a(col, 0.7));
            draw_circle(p.x, p.y, 1.5, with_a(col, 0.6));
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
    let view = app.rig.eased() as f32;
    if app.death_cam.is_none() {
        if view < 1.0 && !app.closeup {
            // the frame slides down and fades while the camera pulls back
            let alpha = (1.0 - view * 1.6).clamp(0.0, 1.0);
            draw_cockpit(sw, sh, shake_px + vec2(0.0, view * sh * 0.35), alpha);
        }
        if app.shield_fx > 0.0 && view < 0.5 {
            // shield hit seen from inside: a blue shimmer at the canopy edges
            let a = app.shield_fx * 0.5;
            for k in 0..5 {
                let f = a * (1.0 - k as f32 / 5.0) * 0.4;
                let d = k as f32 * 14.0;
                draw_rectangle(0.0, d, sw, 14.0, rgba(0.3, 0.7, 1.0, f));
                draw_rectangle(d, 0.0, 14.0, sh, rgba(0.3, 0.7, 1.0, f));
                draw_rectangle(sw - d - 14.0, 0.0, 14.0, sh, rgba(0.3, 0.7, 1.0, f));
            }
        }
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
        } else if app.rig.mode == ViewMode::Chase {
            "按住 Alt/中键 自由环视 · 滚轮 缩放 · V 驾驶舱视角".to_string()
        } else {
            "Tab 释放鼠标 · V 切换视角 · N 静音 · P 暂停 · R 重开".to_string()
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

        // crosshair at the projection of the convergence point ahead of the nose
        // (the screen centre in the cockpit)
        let (aim, aim_front) = project(&mat, g(pp + pl.att.fwd * app.conv as f64));
        let (ax, ay) = if aim_front { (aim.x, aim.y) } else { (cx, cy) };
        if app.death_cam.is_none() {
            draw_crosshair(ax, ay, on_target, app.hit_marker, pl.overheat > 0.0);
        }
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
    let view_name = if app.rig.mode == ViewMode::Chase { "视角：第三人称" } else { "视角：驾驶舱" };
    text_right(view_name, sw - 18.0, 98.0, 15.0, HUD);
    let mut ry = 118.0;
    if !game.attitude_hold {
        text_right("姿态保持：关", sw - 18.0, ry, 15.0, AMBER);
        ry += 20.0;
    }
    if app.shows_muted() {
        text_right("静音", sw - 18.0, ry, 15.0, AMBER);
        ry += 20.0;
    }
    if app.show_arc && alive {
        text_right("弹道预测", sw - 18.0, ry, 15.0, ARC);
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
            if let Some((id, _, tt, _)) = f.hit {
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
                        ("V 切换视角   Alt/中键 自由环视   滚轮 缩放   H 轨道姿态保持", 16.0, dim),
                        ("Tab 释放鼠标   M 鼠标模式（锁定/摇杆）   N 静音", 16.0, dim),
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
        ("V", "切换视角：驾驶舱 / 第三人称"),
        ("Alt / 中键 · 滚轮", "第三人称自由环视 · 缩放"),
        ("H · N", "轨道姿态保持 开 / 关 · 静音"),
        ("P / Esc · R", "暂停 · 重新开始"),
    ];
    let h = rows.len() as f32 * 25.0 + 26.0;
    let y = y.min(sh - h - 110.0).max(sh * 0.30);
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
    if app.shows_muted() {
        text_right("静音", sw - 18.0, 30.0, 16.0, AMBER);
    }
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
// App icon (`--icon out.png`)

/// Logical size of the square icon window (2x physical pixels on Retina).
const ICON_SIZE: i32 = 1024;

/// Camera-relative placement: `right`, `up` offsets and distance along the view.
fn icon_place(cam: &CamView, right: f32, up: f32, dist: f32) -> Vec3 {
    cam.pos + cam.fwd * dist + cam.right * right + cam.up * up
}

/// Hero shot of the player's fighter: a 3/4 front view of it climbing past the
/// camera, engines at full burn, lasers firing, the banded gas giant Kronos and
/// the moon Eos behind it. The
/// scene is framed for the inner part of macOS's icon grid (the corners are
/// masked off by `save_icon`).
fn draw_icon(gfx: &mut Gfx, t: f32) {
    // camera direction (yaw / pitch of the view in the world, radians)
    let (yaw, pitch): (f32, f32) = (1.15, 0.10);
    let fwd = vec3(pitch.cos() * yaw.cos(), pitch.cos() * yaw.sin(), pitch.sin());
    let fov = 34.0 * PI / 180.0;
    let mut world = arena::kronos_system();
    // Kronos sits behind the ship: put the camera where Kronos lands at
    // (kx, ky) in the frame at distance kd
    let probe = view_basis(Vec3::ZERO, fwd, Vec3::Z, fov);
    let (kx, ky, kd) = (1.7, -1.0, 9.0);
    let cam_pos = -(probe.fwd * kd + probe.right * kx + probe.up * ky);
    let cam = view_basis(cam_pos, fwd, Vec3::Z, fov);
    // the moon Eos in the upper left; Talos out of the picture (behind the camera)
    let eos = icon_place(&cam, -1.5, 1.6, 9.0);
    world.bodies[1].pos = V3::new(eos.x as f64, eos.y as f64, eos.z as f64);
    let talos = icon_place(&cam, 0.0, 0.0, -40.0);
    world.bodies[2].pos = V3::new(talos.x as f64, talos.y as f64, talos.z as f64);

    // the ship: centred, climbing towards the upper left and a little towards
    // the camera, banked so its top and swept wings show
    let ship = icon_place(&cam, -0.01, -0.06, 1.62);
    let nose = (cam.right * -0.7 + cam.up * 0.3 - cam.fwd * 0.4).normalize();
    let up0 = (cam.up - nose * cam.up.dot(nose)).normalize();
    let bank: f32 = -0.6;
    let side = nose.cross(up0);
    let up = (up0 * bank.cos() + side * bank.sin()).normalize();
    let right = nose.cross(up).normalize();
    let frame = Mat3::from_cols(nose, right, up);
    let at = |o: (f64, f64, f64)| ship + frame * vec3(o.0 as f32, o.1 as f32, o.2 as f32);

    draw_backdrop(gfx, &cam, &world, t);
    gl_use_material(&gfx.mats.lit);
    draw_model(&mut gfx.batch, &gfx.fighter, ship, frame, 1.0, 0.0, 0.0);
    gfx.batch.flush();

    // laser beams firing ahead of the nose (fading out of the frame)
    gl_use_material(&gfx.mats.line);
    let target = ship + nose * 6.0;
    for o in GUN_PORTS {
        let a = at(o);
        beam(&mut gfx.batch, &cam, a, target, 0.010, with_a(LASER, 0.75), with_a(LASER, 0.0));
        beam(&mut gfx.batch, &cam, a, target, 0.0035, rgba(0.9, 1.0, 1.0, 1.0), rgba(0.85, 1.0, 1.0, 0.0));
    }
    gfx.batch.flush();

    gl_use_material(&gfx.mats.glow);
    draw_body_glows(gfx, &cam, &world);
    // engines at full burn: core, halo, plume and shock diamonds
    for nz in NOZZLES {
        let q = at(nz);
        billboard(&mut gfx.batch, &cam, q, 0.034, rgba(1.0, 1.0, 1.0, 1.0));
        billboard(&mut gfx.batch, &cam, q, 0.09, rgba(0.3, 0.7, 1.0, 0.85));
        billboard(&mut gfx.batch, &cam, q, 0.16, rgba(0.2, 0.5, 1.0, 0.25));
        let tail = q - nose * 0.75;
        beam(&mut gfx.batch, &cam, q, tail, 0.034, rgba(0.45, 0.8, 1.0, 0.9), rgba(0.1, 0.3, 1.0, 0.0));
        beam(&mut gfx.batch, &cam, q, q - nose * 0.4, 0.012, rgba(0.95, 1.0, 1.0, 1.0), rgba(0.5, 0.85, 1.0, 0.0));
        for k in 1..4 {
            billboard(&mut gfx.batch, &cam, q - nose * (0.08 * k as f32), 0.026 - 0.005 * k as f32, rgba(0.9, 0.97, 1.0, 0.8));
        }
    }
    billboard(&mut gfx.batch, &cam, at(NAV_LEFT), 0.035, rgba(1.0, 0.15, 0.1, 1.0));
    billboard(&mut gfx.batch, &cam, at(NAV_RIGHT), 0.035, rgba(0.15, 1.0, 0.3, 1.0));
    billboard(&mut gfx.batch, &cam, at(NAV_TAIL), 0.05, rgba(1.0, 1.0, 1.0, 0.9));
    for o in GUN_PORTS {
        billboard(&mut gfx.batch, &cam, at(o), 0.05, rgba(0.6, 0.95, 1.0, 0.95));
    }
    gfx.batch.flush();
}

/// Save the back buffer as an RGBA PNG masked to macOS's rounded icon shape
/// (an 824/1024 rounded square with a soft drop shadow, transparent outside).
fn save_icon(path: &str) -> Result<(u32, u32), String> {
    unsafe {
        get_internal_gl().flush();
    }
    let (w, h) = miniquad::window::screen_size();
    let (w, h) = (w as i32, h as i32);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    unsafe {
        use miniquad::gl;
        const GL_PACK_ALIGNMENT: u32 = 0x0D05;
        gl::glPixelStorei(GL_PACK_ALIGNMENT, 1);
        gl::glReadPixels(0, 0, w, h, gl::GL_RGBA, gl::GL_UNSIGNED_BYTE, buf.as_mut_ptr() as *mut _);
    }
    let s = w.min(h) as f32 / 1024.0;
    let (half, radius) = (412.0 * s, 185.0 * s);
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    // signed distance to the rounded square (negative inside)
    let sdf = |x: f32, y: f32| -> f32 {
        let qx = (x - cx).abs() - (half - radius);
        let qy = (y - cy).abs() - (half - radius);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        outside + qx.max(qy).min(0.0) - radius
    };
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    // GL rows are bottom-up: emit top row first
    for row in (0..h).rev() {
        for x in 0..w {
            let i = ((row * w + x) * 4) as usize;
            let (px, py) = (x as f32 + 0.5, (h - 1 - row) as f32 + 0.5);
            let d = sdf(px, py);
            let cover = (0.5 - d / s.max(1.0)).clamp(0.0, 1.0);
            // drop shadow: 10 px down, 24 px soft
            let ds = sdf(px, py - 10.0 * s);
            let shadow = 0.45 * (1.0 - (ds / (24.0 * s)).clamp(0.0, 1.0)).powi(2);
            // thin light rim just inside the edge
            let rim = (1.0 - ((d + 3.0 * s).abs() / (2.0 * s)).min(1.0)) * 0.3;
            let mut c = [buf[i] as f32, buf[i + 1] as f32, buf[i + 2] as f32];
            for (k, v) in c.iter_mut().enumerate() {
                let tint = [150.0, 200.0, 255.0][k];
                *v += (tint - *v).max(0.0) * rim;
            }
            // the masked image over its (black) shadow, straight alpha
            let a = cover + shadow * (1.0 - cover);
            let rgb = c.map(|v| if a > 0.0 { (v * cover / a).round().clamp(0.0, 255.0) as u8 } else { 0 });
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], (a * 255.0).round() as u8]);
        }
    }
    let file = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&out).map_err(|e| e.to_string())?;
    Ok((w as u32, h as u32))
}

async fn run_icon(path: String) {
    let mut gfx = make_gfx();
    // a few frames so the window has its final size before the capture
    for frame in 0..6 {
        clear_background(rgba(0.004, 0.006, 0.015, 1.0));
        draw_icon(&mut gfx, 40.0);
        if frame == 5 {
            match save_icon(&path) {
                Ok((w, h)) => {
                    println!("orbit-game: icon {path} ({w}x{h})");
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("failed to write icon: {e}");
                    std::process::exit(1);
                }
            }
        }
        next_frame().await;
    }
}

// ---------------------------------------------------------------------------

fn make_gfx() -> Gfx {
    Gfx {
        mats: load_materials(),
        sphere: sphere_tpl(14, 24),
        sphere_lo: sphere_tpl(8, 12),
        sphere_hi: sphere_tpl(64, 96),
        stars: make_stars(),
        fighter: build_fighter(),
        drone: build_drone(),
        gunship: build_gunship(),
        chunks: build_chunks(),
        batch: Batch::new(),
    }
}

async fn run(args: Args) {
    init_ui_font();
    prevent_quit(); // Esc pauses; closing the window is handled below
    let mut gfx = make_gfx();
    let mut app = App::new(&args);
    if !args.demo {
        app.toast("第 1 波来袭".into(), AMBER);
    }
    let mut audio = Audio::new(app.sound).await;
    if app.sound == SoundMode::On && !audio.live() {
        app.sound = SoundMode::Unavailable;
    }
    if app.sound == SoundMode::Unavailable {
        app.toast("未检测到音频设备：静音运行".into(), AMBER);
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
        audio.frame(&mut app, dt);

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
                let view = if app.rig.mode == ViewMode::Chase { "chase" } else { "cockpit" };
                println!(
                    "orbit-game: models fighter {} tris, drone {} tris, gunship {} tris, debris {} tris",
                    gfx.fighter.tris(),
                    gfx.drone.tris(),
                    gfx.gunship.tris(),
                    gfx.chunks.iter().map(Model::tris).sum::<usize>()
                );
                println!(
                    "orbit-game: screen {screen}, view {view}, wave {}, kills {}, enemies left {}, hull {:.0}, shield {:.0}, torpedoes {}, fuel {:.1}, score {}, dead: {dead}, frames {}, {shot}",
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
