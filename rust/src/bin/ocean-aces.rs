//! 怒海长空 Ocean Aces — a WWII-style naval air-combat game (macroquad).
//!
//! Fly a propeller fighter over the ocean against enemy fighters, bombers and
//! finally an aircraft carrier. The aircraft fly a real lift-based flight model
//! (`sim_demo::flight`): to turn, the flight assistant rolls the lift vector
//! into the turn and pulls, so the fuselage visibly banks; ailerons, elevator
//! and rudder deflect with the stick. Game rules live in `sim_demo::battle`,
//! the camera rig in `sim_demo::camera`, the models in `sim_demo::models`;
//! this file is rendering, input, HUD, effects and audio. Spec:
//! docs/GAME_DESIGN.md.
//!
//! Screenshot / CI mode: `ocean-aces --demo --frames N --screenshot out.png
//! [--level K] [--view cockpit|chase]` (silent unless `--sound`). App icon:
//! `ocean-aces --icon out.png`. Sounds: `ocean-aces --dump-sfx DIR`.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};

use macroquad::audio::{load_sound_from_bytes, play_sound, set_sound_volume, PlaySoundParams, Sound};
use macroquad::miniquad::{self, BlendFactor, BlendState, BlendValue, Equation};
use macroquad::prelude::*;
use sim_demo::battle::{
    self, autopilot, Ai, Controls, Craft, CraftKind, DeathCause, Event, Game, Phase, PilotTask, Ship, ShipKind, AMMO, BOMBS,
    CONVERGENCE, ISLANDS, MUZZLE_SPEED, PLAYER_HP, ZONE_GRACE, ZONE_RADIUS,
};
use sim_demo::camera::{CameraRig, Pose, ViewMode, ZOOM_MAX, ZOOM_MIN};
use sim_demo::flight::{self, Quat};
use sim_demo::models;
use sim_demo::sfx::{self, Sfx};
use sim_demo::vec3::Vec3 as V3;

// ---------------------------------------------------------------------------
// Command line

const USAGE: &str = "\
Usage: ocean-aces [--demo] [--level K] [--view cockpit|chase] [--zoom Z]
                  [--frames N] [--screenshot out.png] [--title] [--sound | --no-sound]
                  [--scene turn|flak|bomb|kill]
       ocean-aces --icon out.png
       ocean-aces --dump-sfx DIR

怒海长空 Ocean Aces: WWII-style naval air combat over the ocean.

Options:
  --demo               Skip the title screen and let the built-in autopilot fly:
                       it dogfights the nearest enemy with lead and fires in
                       bursts; in wave 3 it flies a bombing run on the carrier.
                       The mouse is never grabbed.
  --level K            Start at wave K (1-3, default 1).
  --view MODE          Initial camera: cockpit (first person, default) or chase
                       (third person). In --demo the chase camera is offset a
                       little to the side so the aircraft's bank shows.
  --zoom Z             Chase camera distance in aircraft lengths (1.4-12, default 2.5).
  --frames N           Run N frames, then exit (prints a one-line status).
  --screenshot PATH    Save the window (physical pixels) as PNG after the
                       last frame (implies --frames 300 if not given).
  --scene NAME         Screenshot aid (implies --demo): turn = a hard banked
                       turn seen from behind; flak = the carrier's AA firing;
                       bomb = a falling bomb and its impact marker; kill = an
                       enemy fighter going down in smoke.
  --title              Show the title screen (default without --demo).
  --sound              Play sound in --demo / --frames / --screenshot runs too
                       (those are silent by default: nothing is loaded or played).
  --no-sound           No sound at all, also in normal play.
  --icon PATH          Render the app icon (a 1024x1024 hero shot of the
                       fighter banking over the ocean; 2048 on Retina) and exit.
  --dump-sfx DIR       Write every synthesised sound effect to DIR as WAV, print
                       duration / peak / RMS and exit (no window).
  -h, --help           Print this help.

Controls: the mouse moves the aim point; the flight assistant rolls and pulls
the aircraft onto it (real banked turns). W/S throttle, Shift (held) war
emergency power (overheats), A/D direct roll, Q/E rudder, left mouse guns,
right mouse or B drop a bomb, V cockpit / third person, Alt or middle mouse
(held, third person) free look, wheel zoom, N mute, P/Esc pause, R restart
the wave, Enter start / next wave, Tab release the mouse, M mouse mode
(locked / virtual stick). If no audio device can be opened the game runs
silently.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scene {
    Turn,
    Flak,
    Bomb,
    Kill,
}

#[derive(Clone, Debug)]
struct Args {
    demo: bool,
    level: usize,
    frames: Option<u64>,
    screenshot: Option<String>,
    view: ViewMode,
    zoom: Option<f64>,
    /// `--sound` (Some(true)) / `--no-sound` (Some(false)); None = by mode.
    sound: Option<bool>,
    icon: Option<String>,
    dump_sfx: Option<String>,
    scene: Option<Scene>,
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
        sound: None,
        icon: None,
        dump_sfx: None,
        scene: None,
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
            "--scene" => {
                a.scene = Some(match val().as_str() {
                    "turn" => Scene::Turn,
                    "flak" => Scene::Flak,
                    "bomb" => Scene::Bomb,
                    "kill" => Scene::Kill,
                    _ => fail("--scene must be turn, flak, bomb or kill".into()),
                });
                a.demo = true;
            }
            "--sound" => a.sound = Some(true),
            "--no-sound" => a.sound = Some(false),
            "--icon" => a.icon = Some(val()),
            "--dump-sfx" => a.dump_sfx = Some(val()),
            "--zoom" => {
                let z: f64 = val().parse().unwrap_or_else(|_| fail("--zoom <aircraft lengths>".into()));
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
        window_title: "怒海长空 Ocean Aces".to_owned(),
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
                eprintln!("ocean-aces: --dump-sfx: {e}");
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
            "{:14} {:5} {dur:5.2} s  peak {peak:6.1} dBFS  rms {rms:6.1} dBFS  mix {:.2}",
            s.name(),
            if s.looped() { "loop" } else { "" },
            s.volume()
        );
    }
    println!("ocean-aces: wrote {} sounds ({total:.1} s of audio) to {dir}", Sfx::ALL.len());
    Ok(())
}

// ---------------------------------------------------------------------------
// Shaders (GLSL 100, macroquad conventions; work on desktop GL incl. macOS)

/// Sky colour for a view direction: blue zenith, pale hazy horizon, warm
/// glow around the sun; below the horizon the haze continues (sea reflection).
const SKY_FN: &str = r#"
vec3 skyColor(vec3 d, vec3 sun) {
    float e = d.z;
    vec3 zenith = vec3(0.16, 0.36, 0.72);
    vec3 horizon = vec3(0.70, 0.80, 0.90);
    float h = clamp(e, 0.0, 1.0);
    vec3 c = mix(horizon, zenith, pow(h, 0.55));
    // haze band just above the horizon
    c = mix(c, vec3(0.80, 0.86, 0.92), exp(-abs(e) * 18.0) * 0.6);
    float s = max(dot(d, sun), 0.0);
    c += vec3(1.0, 0.82, 0.55) * (pow(s, 8.0) * 0.25 + pow(s, 64.0) * 0.5);
    if (e < 0.0) { c = mix(c, vec3(0.50, 0.62, 0.74), clamp(-e * 6.0, 0.0, 1.0)); }
    return c;
}
"#;

const SKY_VS: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying highp vec3 v_pos;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    vec4 wp = Model * vec4(position, 1.0);
    gl_Position = Projection * wp;
    v_pos = wp.xyz;
}"#;

fn sky_fs() -> String {
    format!(
        r#"#version 100
precision highp float;
varying highp vec3 v_pos;
uniform vec3 CamPos;
uniform vec3 SunDir;
{SKY_FN}
void main() {{
    vec3 d = normalize(v_pos - CamPos);
    vec3 c = skyColor(d, normalize(SunDir));
    float s = max(dot(d, normalize(SunDir)), 0.0);
    c += vec3(1.0, 0.97, 0.9) * smoothstep(0.9993, 0.9997, s) * 2.0;
    gl_FragColor = vec4(c, 1.0);
}}"#
    )
}

const OCEAN_VS: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying highp vec3 v_pos;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    vec4 wp = Model * vec4(position, 1.0);
    gl_Position = Projection * wp;
    v_pos = wp.xyz;
}"#;

/// Ocean: procedural wave normals (a sum of travelling sine waves, faded
/// with distance), Fresnel mix of deep water and the reflected sky, a sharp
/// sun glint and haze towards the horizon.
fn ocean_fs() -> String {
    format!(
        r#"#version 100
precision highp float;
varying highp vec3 v_pos;
uniform vec3 CamPos;
uniform vec3 SunDir;
uniform float Time;
{SKY_FN}
vec2 wave(vec2 p, vec2 dir, float k, float amp, float w, float fade) {{
    float ph = dot(dir, p) * k + Time * w;
    return dir * (amp * k * cos(ph) * fade);
}}
void main() {{
    vec3 sun = normalize(SunDir);
    vec2 p = v_pos.xy;
    float dist = length(v_pos - CamPos);
    vec2 g = vec2(0.0);
    // long swell to short chop; each fades once it would alias
    g += wave(p, vec2(0.80, 0.60), 0.021, 1.10, 0.45, 1.0 - smoothstep(4000.0, 14000.0, dist));
    g += wave(p, vec2(-0.45, 0.89), 0.037, 0.55, 0.60, 1.0 - smoothstep(2500.0, 9000.0, dist));
    g += wave(p, vec2(0.98, -0.20), 0.071, 0.26, 0.83, 1.0 - smoothstep(1500.0, 6000.0, dist));
    g += wave(p, vec2(0.20, 0.98), 0.130, 0.12, 1.13, 1.0 - smoothstep(800.0, 3500.0, dist));
    g += wave(p, vec2(-0.70, -0.71), 0.260, 0.05, 1.60, 1.0 - smoothstep(400.0, 1800.0, dist));
    g += wave(p, vec2(0.55, -0.83), 0.520, 0.022, 2.26, 1.0 - smoothstep(200.0, 900.0, dist));
    vec3 n = normalize(vec3(-g.x, -g.y, 1.0));
    vec3 v = normalize(CamPos - v_pos);
    float ndv = max(dot(n, v), 0.0);
    float fres = 0.02 + 0.98 * pow(1.0 - ndv, 5.0);
    vec3 r = reflect(-v, n);
    r.z = abs(r.z);
    vec3 sky = skyColor(r, sun);
    float sunUp = max(sun.z, 0.0);
    vec3 deep = vec3(0.015, 0.085, 0.14) * (0.55 + 0.6 * sunUp);
    // light scattered in the water on the sun-facing wave flanks
    deep += vec3(0.0, 0.07, 0.08) * max(dot(n, sun), 0.0) * 0.6;
    vec3 c = mix(deep, sky, fres);
    float sp = max(dot(r, sun), 0.0);
    c += vec3(1.0, 0.92, 0.75) * (pow(sp, 900.0) * 9.0 + pow(sp, 120.0) * 0.6) * (1.0 - smoothstep(6000.0, 20000.0, dist));
    // haze: the sea melts into the horizon colour
    vec3 hz = skyColor(normalize(vec3(-v.xy, 0.02)), sun);
    float f = 1.0 - exp(-dist / 11000.0);
    c = mix(c, hz, clamp(f, 0.0, 1.0));
    gl_FragColor = vec4(c, 1.0);
}}"#
    )
}

const LIT_VS: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
attribute vec4 normal;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying highp vec3 v_pos;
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

/// Sunlit flat-shaded surfaces: Lambert from the sun, sky light from above,
/// a little sea bounce from below, Blinn specular (gloss in `uv.x`), emissive
/// in `normal.w`, and distance haze matching the sky.
fn lit_fs() -> String {
    format!(
        r#"#version 100
precision highp float;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying highp vec3 v_pos;
varying lowp float v_emit;
varying mediump vec2 v_uv;

uniform vec3 SunDir;
uniform vec3 CamPos;
{SKY_FN}
void main() {{
    vec3 n = normalize(v_normal);
    vec3 l = normalize(SunDir);
    vec3 v = normalize(CamPos - v_pos);
    float gloss = v_uv.x;
    float diff = max(dot(n, l), 0.0);
    vec3 h = normalize(l + v);
    float spec = diff > 0.0 ? pow(max(dot(n, h), 0.0), 24.0 + 200.0 * gloss) * (0.08 + 1.2 * gloss) : 0.0;
    vec3 base = v_color.rgb;
    float skyl = 0.5 + 0.5 * n.z;
    vec3 amb = vec3(0.30, 0.38, 0.50) * skyl * 0.75 + vec3(0.06, 0.12, 0.14) * (1.0 - skyl);
    vec3 lit = base * (amb + vec3(1.05, 0.98, 0.88) * diff) + vec3(1.0, 0.95, 0.85) * spec;
    vec3 c = mix(lit, base, v_emit);
    float dist = length(CamPos - v_pos);
    vec3 hz = skyColor(normalize(vec3(-v.xy, max(-v.z, 0.0) * 0.3 + 0.03)), l);
    float f = (1.0 - exp(-dist / 14000.0)) * (1.0 - v_emit * 0.7);
    gl_FragColor = vec4(mix(c, hz, clamp(f, 0.0, 0.95)), 1.0);
}}"#
    )
}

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
    if (g * v_color.a < 0.004) discard;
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
    if (a * v_color.a < 0.004) discard;
    gl_FragColor = vec4(v_color.rgb * (v_color.a * a), 1.0);
}"#;

/// Alpha-blended soft puff (smoke, clouds, spray): a lumpy round blob, the
/// side towards `uv` (0.5, 1) a little brighter.
const PUFF_FS: &str = r#"#version 100
precision mediump float;
varying lowp vec4 v_color;
varying mediump vec2 v_uv;
void main() {
    vec2 d = v_uv * 2.0 - 1.0;
    float r = length(d);
    float lump = 0.08 * sin(atan(d.y, d.x) * 5.0 + v_color.a * 30.0);
    float f = clamp(1.0 - r / (0.92 + lump), 0.0, 1.0);
    float a = f * f * (3.0 - 2.0 * f);
    float shade = 0.82 + 0.25 * d.y;
    if (v_color.a * a < 0.02) discard;
    gl_FragColor = vec4(v_color.rgb * shade, v_color.a * a);
}"#;

/// Alpha-blended flat colour (wakes, foam, shallow water, propeller disc).
const FLAT_FS: &str = r#"#version 100
precision mediump float;
varying lowp vec4 v_color;
varying mediump vec2 v_uv;
void main() {
    if (v_color.a < 0.01) discard;
    gl_FragColor = v_color;
}"#;

struct Materials {
    sky: Material,
    ocean: Material,
    lit: Material,
    glow: Material,
    line: Material,
    puff: Material,
    flat: Material,
    /// Like `flat` but drawn over everything (no depth test): wakes on the sea.
    decal: Material,
}

fn load_materials() -> Materials {
    let opaque = PipelineParams { depth_test: Comparison::LessOrEqual, depth_write: true, ..Default::default() };
    // NB: miniquad 0.4 turns the depth test off whenever depth_write is false,
    // so the blended effects write depth too (their shaders discard the
    // transparent texels, and puffs are drawn back to front).
    let additive = PipelineParams {
        depth_test: Comparison::LessOrEqual,
        depth_write: true,
        color_blend: Some(BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::One)),
        ..Default::default()
    };
    let alpha_blend = Some(BlendState::new(
        Equation::Add,
        BlendFactor::Value(BlendValue::SourceAlpha),
        BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
    ));
    let alpha = PipelineParams { depth_test: Comparison::LessOrEqual, depth_write: true, color_blend: alpha_blend, ..Default::default() };
    let decal = PipelineParams { depth_test: Comparison::Always, depth_write: false, color_blend: alpha_blend, ..Default::default() };
    let background = PipelineParams { depth_test: Comparison::Always, depth_write: false, ..Default::default() };
    let sun_cam = || vec![UniformDesc::new("CamPos", UniformType::Float3), UniformDesc::new("SunDir", UniformType::Float3)];
    let sky_fs = sky_fs();
    let sky = load_material(
        ShaderSource::Glsl { vertex: SKY_VS, fragment: &sky_fs },
        MaterialParams { pipeline_params: background, uniforms: sun_cam(), ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("sky shader: {e:?}"));
    let ocean_fs = ocean_fs();
    let mut u = sun_cam();
    u.push(UniformDesc::new("Time", UniformType::Float1));
    let ocean = load_material(
        ShaderSource::Glsl { vertex: OCEAN_VS, fragment: &ocean_fs },
        MaterialParams { pipeline_params: opaque, uniforms: u, ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("ocean shader: {e:?}"));
    let lit_fs = lit_fs();
    let lit = load_material(
        ShaderSource::Glsl { vertex: LIT_VS, fragment: &lit_fs },
        MaterialParams { pipeline_params: opaque, uniforms: sun_cam(), ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("lit shader: {e:?}"));
    let fx = |fs: &str, pp: PipelineParams, what: &str| {
        load_material(ShaderSource::Glsl { vertex: FX_VS, fragment: fs }, MaterialParams { pipeline_params: pp, ..Default::default() })
            .unwrap_or_else(|e| panic!("{what} shader: {e:?}"))
    };
    Materials {
        sky,
        ocean,
        lit,
        glow: fx(GLOW_FS, additive, "glow"),
        line: fx(LINE_FS, additive, "line"),
        puff: fx(PUFF_FS, alpha, "puff"),
        flat: fx(FLAT_FS, alpha, "flat"),
        decal: fx(FLAT_FS, decal, "decal"),
    }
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

fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::new(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t, a.a + (b.a - a.a) * t)
}

/// Rotation matrix (columns = body X, Y, Z in world) of a quaternion.
fn mat_of(q: Quat) -> Mat3 {
    Mat3::from_cols(g(q.fwd()), g(q.left()), g(q.up()))
}

/// Accumulates triangles and flushes them as macroquad meshes.
struct Batch {
    v: Vec<Vertex>,
    i: Vec<u16>,
}

const BATCH_VERTS: usize = 8000;

impl Batch {
    fn new() -> Self {
        Self { v: Vec::with_capacity(BATCH_VERTS + 16), i: Vec::with_capacity(BATCH_VERTS * 3) }
    }
    fn ensure(&mut self, nv: usize) {
        if self.v.len() + nv > BATCH_VERTS {
            self.flush();
        }
    }
    fn flush(&mut self) {
        if !self.v.is_empty() {
            let mesh = Mesh { vertices: std::mem::take(&mut self.v), indices: std::mem::take(&mut self.i), texture: None };
            draw_mesh(&mesh);
            self.v.reserve(BATCH_VERTS + 16);
            self.i.reserve(BATCH_VERTS * 3);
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
    /// Flat quad (a, b, c, d) with one colour (fx materials).
    fn quad(&mut self, a: Vec3, b: Vec3, c: Vec3, d: Vec3, col: Color) {
        self.ensure(4);
        let base = self.base();
        for (p, uv) in [(a, vec2(0.0, 0.0)), (b, vec2(1.0, 0.0)), (c, vec2(1.0, 1.0)), (d, vec2(0.0, 1.0))] {
            self.vert(p, uv, col, Vec4::ZERO);
        }
        self.quad_idx(base);
    }
}

/// Camera-facing quad (glow / puff materials).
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

/// Billboard rotated by `rot` radians in the view plane.
fn billboard_rot(batch: &mut Batch, cam: &CamView, p: Vec3, size: f32, rot: f32, col: Color) {
    batch.ensure(4);
    let (s, c) = rot.sin_cos();
    let r = (cam.right * c + cam.up * s) * size;
    let u = (cam.up * c - cam.right * s) * size;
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
        let (pa, pb) = if closed { (pts[(i + n - 1) % n], pts[(i + 1) % n]) } else { (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)]) };
        let t = (pb - pa).normalize_or_zero();
        let to_cam = cam.pos - p;
        let w = cam.px_world * px * to_cam.length() * 0.5;
        let side = t.cross(to_cam).normalize_or_zero() * w;
        if batch.v.len() + 4 > BATCH_VERTS {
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
// Models (from `sim_demo::models`), animated per part

/// Direction *towards* the sun.
fn sun_dir() -> Vec3 {
    vec3(-0.45, 0.62, 0.42).normalize()
}

/// One part of a model, ready to draw (vertices in part space).
struct GPart {
    name: &'static str,
    parent: Option<usize>,
    pivot: Vec3,
    hinge: Option<Vec3>,
    pos: Vec<Vec3>,
    nrm: Vec<Vec3>,
    col: Vec<Color>,
    gloss: Vec<f32>,
    idx: Vec<u32>,
}

/// A model prepared for rendering, with its named points.
struct GModel {
    parts: Vec<GPart>,
    points: Vec<(&'static str, Vec3)>,
    radius: f32,
    tris: usize,
}

fn srgb(c: u8) -> f32 {
    c as f32 / 255.0
}

/// A model part converted for drawing (glass becomes dark glossy paint).
fn gpart(p: &models::Part) -> GPart {
    let mut col = Vec::with_capacity(p.colors.len());
    let mut gloss = Vec::with_capacity(p.colors.len());
    for c in &p.colors {
        if c[3] < 255 {
            col.push(rgba(srgb(c[0]) * 0.35 + 0.02, srgb(c[1]) * 0.4 + 0.04, srgb(c[2]) * 0.5 + 0.07, 1.0));
            gloss.push(1.0);
        } else {
            col.push(rgba(srgb(c[0]), srgb(c[1]), srgb(c[2]), 1.0));
            gloss.push(0.2);
        }
    }
    GPart {
        name: p.name,
        parent: p.parent,
        pivot: Vec3::from_array(p.pivot),
        hinge: p.hinge.map(Vec3::from_array),
        pos: p.positions.iter().map(|&v| Vec3::from_array(v)).collect(),
        nrm: p.normals.iter().map(|&v| Vec3::from_array(v)).collect(),
        col,
        gloss,
        idx: p.indices.clone(),
    }
}

impl GModel {
    fn from(m: &models::Model) -> GModel {
        GModel {
            parts: m.parts.iter().map(gpart).collect(),
            points: m.points.iter().map(|(n, p)| (*n, Vec3::from_array(*p))).collect(),
            radius: m.bounds_radius,
            tris: m.tris(),
        }
    }

    fn point(&self, name: &str) -> Option<Vec3> {
        self.points.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
    }

    /// All points whose name starts with `prefix`, in name order.
    fn points_with(&self, prefix: &str) -> Vec<Vec3> {
        let mut v: Vec<_> = self.points.iter().filter(|(n, _)| n.starts_with(prefix)).collect();
        v.sort_by_key(|(n, _)| *n);
        v.into_iter().map(|(_, p)| *p).collect()
    }
}

/// Per-part hinge angles for one draw.
#[derive(Clone, Copy, Default)]
struct Pose3 {
    /// Smoothed stick: roll (+ right), pitch (+ nose up), yaw (+ right), -1..1.
    aileron: f32,
    elevator: f32,
    rudder: f32,
    prop: f32,
    /// Propeller disc instead of blades (high rpm).
    disc: bool,
    /// Bomber dorsal turret yaw (rad).
    turret: f32,
    /// Ship AA mount yaw offsets from their rest direction (rad).
    aa: [f32; 8],
    radar: f32,
    /// Mix towards black (burnt) and towards white (hit flash).
    burn: f32,
    flash: f32,
}

/// Hinge angle of a part by name (models.rs hinge conventions).
fn part_angle(name: &str, p: &Pose3) -> f32 {
    let max_ail = 20f32.to_radians();
    let max_elev = 22f32.to_radians();
    let max_rud = 25f32.to_radians();
    match name {
        // roll right: left aileron trailing edge down (+), right one up (-)
        "aileron_l" => p.aileron * max_ail,
        "aileron_r" => -p.aileron * max_ail,
        // nose up: elevator trailing edge up (negative)
        "elevator" => -p.elevator * max_elev,
        // yaw right: rudder trailing edge to the right (negative)
        "rudder" => -p.rudder * max_rud,
        "radar" => p.radar,
        "turret" => p.turret,
        n if n.starts_with("propeller") || n.starts_with("spinner") => p.prop,
        n if n.starts_with("aa_turret_") => n[10..].parse::<usize>().ok().and_then(|k| p.aa.get(k).copied()).unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Model-space transform of each part for a pose.
fn part_transforms(m: &GModel, pose: &Pose3) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = Vec::with_capacity(m.parts.len());
    for p in &m.parts {
        let parent = p.parent.map(|i| out[i]).unwrap_or(Mat4::IDENTITY);
        let mut t = parent * Mat4::from_translation(p.pivot);
        if let Some(h) = p.hinge {
            let a = part_angle(p.name, pose);
            if a != 0.0 {
                t *= Mat4::from_axis_angle(h.normalize_or_zero(), a);
            }
        }
        out.push(t);
    }
    out
}

fn shade(c: Color, pose: &Pose3) -> Color {
    let mut c = c;
    if pose.burn > 0.0 {
        c = mix(c, rgba(0.06, 0.05, 0.05, 1.0), pose.burn);
    }
    if pose.flash > 0.0 {
        c = mix(c, rgba(1.0, 0.9, 0.7, 1.0), pose.flash);
    }
    c
}

/// Append a model at `pos` with rotation `rot` and uniform `scale`.
fn draw_model(batch: &mut Batch, m: &GModel, pos: Vec3, rot: Mat3, scale: f32, pose: &Pose3) {
    let xf = part_transforms(m, pose);
    let world = Mat4::from_translation(pos) * Mat4::from_mat3(rot) * Mat4::from_scale(Vec3::splat(scale));
    for (k, p) in m.parts.iter().enumerate() {
        if pose.disc && p.name.starts_with("propeller") {
            continue;
        }
        let t = world * xf[k];
        let nm = Mat3::from_mat4(t);
        let nv = p.pos.len();
        if nv == 0 {
            continue;
        }
        if nv > BATCH_VERTS {
            // a very large part: emit it as a triangle soup in chunks
            for tri in p.idx.chunks(3 * 2000) {
                batch.ensure(tri.len());
                for &i in tri {
                    let i = i as usize;
                    let b = batch.base();
                    batch.vert(t.transform_point3(p.pos[i]), vec2(p.gloss[i], 1.0), shade(p.col[i], pose), (nm * p.nrm[i]).normalize_or_zero().extend(0.0));
                    batch.i.push(b);
                }
            }
            continue;
        }
        batch.ensure(nv);
        let base = batch.base();
        for i in 0..nv {
            batch.vert(t.transform_point3(p.pos[i]), vec2(p.gloss[i], 1.0), shade(p.col[i], pose), (nm * p.nrm[i]).normalize_or_zero().extend(0.0));
        }
        batch.i.extend(p.idx.iter().map(|&i| base + i as u16));
    }
}

/// A translucent propeller disc at `hub` (flat alpha pass).
fn draw_disc(batch: &mut Batch, disc: &GPart, hub: Vec3, rot: Mat3, alpha: f32) {
    batch.ensure(disc.pos.len());
    let base = batch.base();
    for i in 0..disc.pos.len() {
        let c = disc.col[i];
        batch.vert(hub + rot * disc.pos[i], Vec2::ZERO, rgba(c.r * 0.5 + 0.25, c.g * 0.5 + 0.25, c.b * 0.5 + 0.25, alpha * disc.gloss[i].max(0.4)), Vec4::ZERO);
    }
    batch.i.extend(disc.idx.iter().map(|&i| base + i as u16));
}

// ---------------------------------------------------------------------------
// Rendering

struct Gfx {
    mats: Materials,
    batch: Batch,
    player: GModel,
    enemy: GModel,
    bomber: GModel,
    carrier: GModel,
    destroyer: GModel,
    disc_fighter: GPart,
    disc_bomber: GPart,
    bomb: SimpleMesh,
    islands: IslandMesh,
    clouds: Vec<Cloud>,
}

/// Rest yaw of the AA mounts in `models::carrier()` / `models::destroyer()`.
const CARRIER_AA_REST: [f32; 8] = [0.7, 1.2, 1.9, 2.4, -0.7, -1.2, -1.9, -2.4];
const DESTROYER_AA_REST: [f32; 2] = [0.9, -0.9];

fn make_gfx() -> Gfx {
    Gfx {
        mats: load_materials(),
        batch: Batch::new(),
        player: GModel::from(&models::player_fighter()),
        enemy: GModel::from(&models::enemy_fighter()),
        bomber: GModel::from(&models::enemy_bomber()),
        carrier: GModel::from(&models::carrier()),
        destroyer: GModel::from(&models::destroyer()),
        disc_fighter: gpart(&models::propeller_disc(1.6)),
        disc_bomber: gpart(&models::propeller_disc(1.55)),
        bomb: bomb_mesh(),
        islands: build_islands(),
        clouds: build_clouds(),
    }
}

impl Gfx {
    fn model_of(&self, k: CraftKind) -> &GModel {
        match k {
            CraftKind::Player => &self.player,
            CraftKind::Fighter => &self.enemy,
            CraftKind::Bomber => &self.bomber,
        }
    }
}

/// Animation pose of an aircraft.
fn craft_pose(c: &Craft, toward: V3) -> Pose3 {
    let p = &c.plane;
    let falling = c.ai == Ai::Falling || c.hp <= 0.0;
    let local = p.att.unrotate(toward - p.pos);
    Pose3 {
        aileron: p.aileron as f32,
        elevator: p.elevator as f32,
        rudder: p.rudder as f32,
        prop: p.prop_angle as f32,
        disc: p.rpm > 0.3,
        turret: local.y.atan2(local.x) as f32,
        burn: if falling { 0.55 } else if c.smoking() { 0.2 } else { 0.0 },
        flash: if c.since_hit < 0.06 && !falling { 0.45 } else { 0.0 },
        ..Default::default()
    }
}

fn ship_pose(s: &Ship, target: V3, t: f32) -> Pose3 {
    let mut pose = Pose3 { radar: t * 1.3 + s.id as f32, ..Default::default() };
    let rest: &[f32] = if s.kind == ShipKind::Carrier { &CARRIER_AA_REST } else { &DESTROYER_AA_REST };
    let local = s.local(target);
    let near = (target - s.pos).norm() < battle::FLAK_RANGE * 1.2 && s.alive();
    for (k, gp) in s.layout.guns.iter().enumerate().take(8) {
        if near {
            let d = local - *gp;
            let want = d.y.atan2(d.x) as f32;
            let mut a = want - rest.get(k).copied().unwrap_or(0.0);
            while a > PI {
                a -= 2.0 * PI;
            }
            while a < -PI {
                a += 2.0 * PI;
            }
            pose.aa[k] = a;
        }
    }
    if s.sinking.is_some() {
        pose.burn = 0.45;
    } else if s.since_hit < 0.08 {
        pose.flash = 0.25;
    }
    pose
}

/// Alpha billboard to be sorted.
struct Sprite {
    pos: Vec3,
    size: f32,
    rot: f32,
    col: Color,
    dist: f32,
}

fn draw_play(gfx: &mut Gfx, app: &App, cam: &CamView) {
    let (mp, me, mb) = (&gfx.player, &gfx.enemy, &gfx.bomber);
    let model_of = |k: CraftKind| match k {
        CraftKind::Player => mp,
        CraftKind::Fighter => me,
        CraftKind::Bomber => mb,
    };
    let t = app.time;
    let game = &app.game;
    set_camera(&camera3d(cam));
    draw_sky(&gfx.mats, &mut gfx.batch, cam);
    draw_ocean(&gfx.mats, &mut gfx.batch, cam, t);

    // --- sea decals: shallows, wakes, bow waves
    gl_use_material(&gfx.mats.decal);
    draw_shallows(&mut gfx.batch, t);
    for s in &game.ships {
        let Some(w) = app.wakes.get(&s.id) else { continue };
        let beam = s.layout.half.1 as f32;
        let mut pts: Vec<(Vec3, f32)> = w.pts.iter().copied().collect();
        let st = s.world(V3::new(-s.layout.half.0 * 0.9, 0.0, 0.0));
        pts.push((vec3(st.x as f32, st.y as f32, 0.0), 0.0));
        for k in 1..pts.len() {
            let (a, aa) = pts[k - 1];
            let (b, ba) = pts[k];
            let dir = (b - a).normalize_or_zero();
            let side = vec3(-dir.y, dir.x, 0.0);
            let wa = beam * 0.8 + aa * 1.6;
            let wb = beam * 0.8 + ba * 1.6;
            let ca = rgba(0.93, 0.96, 0.98, 0.55 * (1.0 - aa / 70.0).max(0.0));
            let cb = rgba(0.93, 0.96, 0.98, 0.55 * (1.0 - ba / 70.0).max(0.0));
            gfx.batch.ensure(4);
            let base = gfx.batch.base();
            gfx.batch.vert(a - side * wa, Vec2::ZERO, ca, Vec4::ZERO);
            gfx.batch.vert(b - side * wb, Vec2::ZERO, cb, Vec4::ZERO);
            gfx.batch.vert(b + side * wb, Vec2::ZERO, cb, Vec4::ZERO);
            gfx.batch.vert(a + side * wa, Vec2::ZERO, ca, Vec4::ZERO);
            gfx.batch.quad_idx(base);
        }
        if s.alive() {
            // bow wave and the foam along the hull
            let (hx, hy, _) = s.layout.half;
            let p = |x: f64, y: f64| {
                let w = s.world(V3::new(x, y, 0.0));
                vec3(w.x as f32, w.y as f32, 0.0)
            };
            let foam = rgba(0.95, 0.97, 1.0, 0.7);
            let clear = rgba(0.95, 0.97, 1.0, 0.0);
            for sgn in [-1.0, 1.0] {
                gfx.batch.ensure(4);
                let base = gfx.batch.base();
                gfx.batch.vert(p(hx * 1.02, 0.0), Vec2::ZERO, foam, Vec4::ZERO);
                gfx.batch.vert(p(hx * 0.5, sgn * hy * 1.05), Vec2::ZERO, foam, Vec4::ZERO);
                gfx.batch.vert(p(hx * 0.3, sgn * hy * 2.6), Vec2::ZERO, clear, Vec4::ZERO);
                gfx.batch.vert(p(hx * 1.1, sgn * hy * 0.6), Vec2::ZERO, clear, Vec4::ZERO);
                gfx.batch.quad_idx(base);
                gfx.batch.ensure(4);
                let base = gfx.batch.base();
                gfx.batch.vert(p(hx * 0.5, sgn * hy * 1.0), Vec2::ZERO, rgba(0.95, 0.97, 1.0, 0.35), Vec4::ZERO);
                gfx.batch.vert(p(-hx * 0.9, sgn * hy * 1.0), Vec2::ZERO, rgba(0.95, 0.97, 1.0, 0.45), Vec4::ZERO);
                gfx.batch.vert(p(-hx * 0.9, sgn * hy * 1.6), Vec2::ZERO, clear, Vec4::ZERO);
                gfx.batch.vert(p(hx * 0.5, sgn * hy * 1.6), Vec2::ZERO, clear, Vec4::ZERO);
                gfx.batch.quad_idx(base);
            }
        }
    }
    gfx.batch.flush();

    // --- lit geometry
    let lit = &gfx.mats.lit;
    lit.set_uniform("CamPos", cam.pos);
    lit.set_uniform("SunDir", sun_dir());
    gl_use_material(lit);
    draw_islands(&mut gfx.batch, &gfx.islands);
    let pp = game.player.plane.pos;
    for s in &game.ships {
        let m = if s.kind == ShipKind::Carrier { &gfx.carrier } else { &gfx.destroyer };
        let pose = ship_pose(s, pp, t);
        draw_model(&mut gfx.batch, m, g(s.pos), mat_of(s.attitude()), 1.0, &pose);
    }
    let cockpit = app.rig.eased() < 0.02 && app.screen == Screen::Playing && game.player.plane.pos.z > 0.5;
    let crafts: Vec<&Craft> = std::iter::once(&game.player).chain(game.enemies.iter()).collect();
    for c in &crafts {
        if c.kind == CraftKind::Player && cockpit {
            continue;
        }
        let m = model_of(c.kind);
        let pose = craft_pose(c, pp);
        let rot = mat_of(c.plane.att);
        draw_model(&mut gfx.batch, m, g(c.plane.pos), rot, 1.0, &pose);
    }
    // bombs on the rack and falling
    if game.alive() && !cockpit {
        let pl = &game.player;
        if let Some(rack) = gfx.player.point("bomb_rack") {
            let rot = mat_of(pl.plane.att);
            for k in 0..game.bombs {
                let off = vec3(0.0, if k == 0 { 0.0 } else { 0.0 }, -0.42 * k as f32);
                draw_simple(&mut gfx.batch, &gfx.bomb, g(pl.plane.pos) + rot * (rack + off), rot, 1.0);
            }
        }
    }
    for b in &game.bombs_falling {
        let f = g(b.vel).normalize_or_zero();
        let side = f.cross(Vec3::Z).normalize_or_zero();
        let up = side.cross(f);
        draw_simple(&mut gfx.batch, &gfx.bomb, g(b.pos), Mat3::from_cols(f, -side, up), 1.0);
    }
    gfx.batch.flush();

    // --- translucent propeller discs
    gl_use_material(&gfx.mats.flat);
    for c in &crafts {
        if (c.kind == CraftKind::Player && cockpit) || c.plane.rpm <= 0.3 {
            continue;
        }
        let m = model_of(c.kind);
        let rot = mat_of(c.plane.att);
        let (disc, hubs) = if c.kind == CraftKind::Bomber {
            (&gfx.disc_bomber, vec![m.point("prop_hub_l"), m.point("prop_hub_r")])
        } else {
            (&gfx.disc_fighter, vec![m.point("prop_hub")])
        };
        let alpha = 0.55 * (c.plane.rpm as f32).min(1.0);
        for h in hubs.into_iter().flatten() {
            draw_disc(&mut gfx.batch, disc, g(c.plane.pos) + rot * (h + vec3(0.05, 0.0, 0.0)), rot, alpha);
        }
    }
    gfx.batch.flush();

    // --- additive glows: fire, sparks, flashes, exhaust, muzzle flashes
    gl_use_material(&gfx.mats.glow);
    for p in &app.particles {
        if p.kind == PKind::Glow {
            let k = 1.0 - p.age / p.life;
            billboard(&mut gfx.batch, cam, p.pos, p.size * (0.6 + 0.4 * k), with_a(p.col, p.col.a * k));
        }
    }
    let flick = |seed: f32| 0.75 + 0.25 * (t * 53.0 + seed * 12.9).sin() * (t * 31.0 + seed).cos();
    for c in &crafts {
        if c.plane.vel.norm() < 1.0 {
            continue;
        }
        let m = model_of(c.kind);
        let rot = mat_of(c.plane.att);
        let pos = g(c.plane.pos);
        let falling = c.ai == Ai::Falling;
        if !(c.kind == CraftKind::Player && cockpit) && !falling {
            let thr = c.plane.throttle as f32 * c.plane.power_factor as f32;
            for e in ["exhaust_l", "exhaust_r"] {
                if let Some(ep) = m.point(e) {
                    let s = (0.35 + 0.45 * thr) * flick(ep.y);
                    let w = pos + rot * ep;
                    billboard(&mut gfx.batch, cam, w, s, rgba(0.55, 0.65, 1.0, 0.7));
                    billboard(&mut gfx.batch, cam, w + rot * vec3(-0.3, 0.0, 0.0), s * 0.8, rgba(1.0, 0.55, 0.2, 0.5 * thr));
                }
            }
        }
        let firing = if c.kind == CraftKind::Player { app.controls.fire && game.ammo > 0 && game.alive() } else { c.firing };
        if firing && !(c.kind == CraftKind::Player && cockpit) {
            for gp in m.points_with("gun_") {
                let w = pos + rot * (gp + vec3(0.6, 0.0, 0.0));
                let f = flick(gp.y * 3.0);
                billboard_rot(&mut gfx.batch, cam, w, 1.1 * f, t * 40.0, rgba(1.0, 0.8, 0.4, 0.9));
            }
        }
        if c.kind == CraftKind::Bomber {
            for (k, name) in ["turret_top", "turret_tail"].iter().enumerate() {
                if c.turret_firing[k] {
                    if let Some(tp) = m.point(name) {
                        billboard(&mut gfx.batch, cam, pos + rot * tp, 1.2 * flick(k as f32), rgba(1.0, 0.75, 0.4, 0.9));
                    }
                }
            }
        }
    }
    for s in &game.ships {
        for (k, gp) in s.layout.guns.iter().enumerate() {
            let f = s.gun_flash.get(k).copied().unwrap_or(0.0) as f32;
            if f > 0.0 {
                let w = g(s.world(*gp + V3::new(0.0, 0.0, 1.5)));
                billboard(&mut gfx.batch, cam, w, 6.0 * f.min(1.0), rgba(1.0, 0.75, 0.4, 1.0));
            }
        }
    }
    gfx.batch.flush();

    // --- alpha puffs (smoke, spray, clouds), back to front
    let mut sprites: Vec<Sprite> = Vec::with_capacity(app.particles.len() + 900);
    for p in &app.particles {
        if p.kind != PKind::Puff {
            continue;
        }
        let k = p.age / p.life;
        let a = p.col.a * (1.0 - k).powf(0.8) * (k * 12.0).min(1.0);
        let d = (p.pos - cam.pos).length();
        if (p.pos - cam.pos).dot(cam.fwd) < -p.size {
            continue;
        }
        sprites.push(Sprite { pos: p.pos, size: p.size, rot: p.rot + p.age * 0.15, col: fog(with_a(p.col, a), d), dist: d });
    }
    cloud_sprites(gfx, cam, &mut sprites);
    sprites.sort_by(|a, b| b.dist.total_cmp(&a.dist));
    gl_use_material(&gfx.mats.puff);
    for s in &sprites {
        billboard_rot(&mut gfx.batch, cam, s.pos, s.size, s.rot, s.col);
    }
    gfx.batch.flush();

    // --- additive lines: tracers, wingtip vortices, bomb impact marker
    gl_use_material(&gfx.mats.line);
    for b in &game.bullets {
        if !b.tracer {
            continue;
        }
        let p = g(b.pos);
        let v = g(b.vel);
        let col = if b.owner == battle::Owner::Player { TRACER_P } else { TRACER_E };
        let tail = p - v.normalize_or_zero() * 16.0;
        ribbon(&mut gfx.batch, cam, &[tail, p], 2.6, false, |i| if i == 0 { with_a(col, 0.0) } else { col });
    }
    for tr in app.trails.values() {
        if tr.pts.iter().all(|p| p.2 <= 0.01) || tr.pts.len() < 2 {
            continue;
        }
        let n = tr.pts.len();
        for side in 0..2 {
            let pts: Vec<Vec3> = tr.pts.iter().map(|p| if side == 0 { p.0 } else { p.1 }).collect();
            ribbon(&mut gfx.batch, cam, &pts, 2.0, false, |i| {
                let age = (n - 1 - i) as f32 / n as f32;
                // fade where the trail passes close to the camera
                let near = (((pts[i] - cam.pos).length() - 8.0) / 25.0).clamp(0.0, 1.0);
                rgba(0.9, 0.95, 1.0, 0.45 * tr.pts[i].2 * (1.0 - age) * near)
            });
        }
    }
    if let Some((imp, _)) = bomb_marker(app) {
        let c = g(imp) + vec3(0.0, 0.0, 0.8);
        let r = battle::BOMB_RADIUS as f32;
        let ring: Vec<Vec3> = (0..48).map(|k| c + vec3((k as f32 / 48.0 * 2.0 * PI).cos() * r, (k as f32 / 48.0 * 2.0 * PI).sin() * r, 0.0)).collect();
        let pulse = 0.7 + 0.3 * (t * 6.0).sin();
        ribbon(&mut gfx.batch, cam, &ring, 3.0, true, |_| rgba(1.0, 0.7, 0.2, pulse));
        for (a, b) in [(vec3(-r * 0.4, 0.0, 0.0), vec3(r * 0.4, 0.0, 0.0)), (vec3(0.0, -r * 0.4, 0.0), vec3(0.0, r * 0.4, 0.0))] {
            ribbon(&mut gfx.batch, cam, &[c + a, c + b], 2.0, false, |_| rgba(1.0, 0.7, 0.2, pulse));
        }
    }
    gfx.batch.flush();
    gl_use_default_material();
    set_default_camera();
}

/// Bomb impact forecast, shown while bombs remain and ships are about.
fn bomb_marker(app: &App) -> Option<(V3, f64)> {
    let game = &app.game;
    if !game.alive() || game.bombs == 0 || game.ships.iter().all(|s| !s.alive()) || app.screen != Screen::Playing {
        return None;
    }
    game.bomb_forecast()
}

// ---------------------------------------------------------------------------
// Text and UI helpers

static UI_FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/NotoSansSC-UI.ttf");

/// Every character used by the UI is in this source file, so pre-cache from it.
const UI_TEXT_CHARS: &str = include_str!("ocean-aces.rs");

thread_local! {
    /// (base size, font) pairs, smallest first; each has its own glyph atlas.
    static UI_FONTS: std::cell::RefCell<Vec<(u16, Font)>> = const { std::cell::RefCell::new(Vec::new()) };
}

const TITLE: &str = "怒海长空";
const TITLE_SIZE: u16 = 120;
/// Glyphs are rasterised at a few base sizes and scaled; each base size has
/// its own atlas (macroquad 0.4's atlas misbehaves with thousands of glyphs).
const BASE_SIZES: [u16; 3] = [16, 24, 44];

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
    let p = TextParams { font: Some(&font), font_size: base, font_scale: scale, color: rgba(0.0, 0.0, 0.0, 0.7 * col.a), ..Default::default() };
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

fn panel(x: f32, y: f32, w: f32, h: f32) {
    draw_rectangle(x, y, w, h, rgba(0.03, 0.06, 0.05, 0.6));
    draw_rectangle_lines(x, y, w, h, 1.5, rgba(0.5, 0.9, 0.6, 0.3));
    draw_rectangle(x, y, 3.0, h, rgba(0.55, 1.0, 0.62, 0.8));
}

fn overlay_box(lines: &[(&str, f32, Color)], sw: f32, sh: f32) {
    let h: f32 = lines.iter().map(|l| l.1 * 1.35).sum::<f32>() + 40.0;
    let w = 660.0f32.min(sw - 40.0);
    let x = (sw - w) / 2.0;
    let y = (sh - h) / 2.0 - 60.0;
    draw_rectangle(0.0, 0.0, sw, sh, rgba(0.0, 0.02, 0.04, 0.35));
    panel(x, y, w, h);
    let mut cy = y + 26.0;
    for (s, size, col) in lines {
        cy += size * 1.0;
        text_centered(s, sw / 2.0, cy, *size, *col);
        cy += size * 0.35;
    }
}

fn bar(x: f32, y: f32, w: f32, label: &str, frac: f32, col: Color, value: &str) {
    text(label, x, y + 13.0, 16.0, HUD_DIM);
    let bx = x + 52.0;
    let bw = w - 52.0 - 54.0;
    draw_rectangle(bx, y + 1.0, bw, 14.0, rgba(0.05, 0.09, 0.07, 0.9));
    draw_rectangle(bx, y + 1.0, bw * frac.clamp(0.0, 1.0), 14.0, col);
    for k in 1..10 {
        let xx = bx + bw * k as f32 / 10.0;
        draw_line(xx, y + 1.0, xx, y + 15.0, 1.0, rgba(0.0, 0.0, 0.0, 0.35));
    }
    draw_rectangle_lines(bx, y + 1.0, bw, 14.0, 1.0, rgba(0.6, 0.9, 0.7, 0.45));
    text_right(value, x + w, y + 13.0, 16.0, WHITE);
}

fn death_text(c: DeathCause) -> &'static str {
    match c {
        DeathCause::ShotDown => "你被敌机击落",
        DeathCause::Flak => "你被高射炮火击落",
        DeathCause::CrashSea => "坠海",
        DeathCause::CrashShip => "撞上了敌舰",
        DeathCause::CrashIsland => "撞上了岛屿",
        DeathCause::LeftZone => "脱离战区，任务失败",
    }
}

// ---------------------------------------------------------------------------
// HUD

/// Height of the cockpit instrument panel (logical px).
fn dash_h(sw: f32, sh: f32) -> f32 {
    (sh * 0.2).clamp(120.0, 175.0).min(sw * 0.18)
}

/// A round dial: value 0..1 maps to 300 degrees of travel.
fn gauge(cx: f32, cy: f32, r: f32, frac: f32, label: &str, value: &str, alpha: f32, warn: bool) {
    draw_circle(cx, cy, r + 3.0, rgba(0.30, 0.30, 0.26, alpha));
    draw_circle(cx, cy, r, rgba(0.04, 0.045, 0.04, alpha));
    for k in 0..=10 {
        let a = (210.0 - 300.0 * k as f32 / 10.0).to_radians();
        let (s, c) = a.sin_cos();
        let r0 = if k % 5 == 0 { r * 0.72 } else { r * 0.82 };
        draw_line(cx + c * r0, cy - s * r0, cx + c * r * 0.92, cy - s * r * 0.92, 1.5, rgba(0.85, 0.88, 0.8, alpha));
    }
    let a = (210.0 - 300.0 * frac.clamp(0.0, 1.0)).to_radians();
    let (s, c) = a.sin_cos();
    draw_line(cx, cy, cx + c * r * 0.8, cy - s * r * 0.8, 2.5, if warn { with_a(RED, alpha) } else { rgba(0.95, 0.92, 0.75, alpha) });
    draw_circle(cx, cy, 3.0, rgba(0.6, 0.6, 0.55, alpha));
    text_centered(label, cx, cy + r * 0.45, 12.0, rgba(0.75, 0.8, 0.7, alpha));
    text_centered(value, cx, cy + r + 18.0, 15.0, if warn { with_a(RED, alpha) } else { with_a(WHITE, alpha) });
}

/// 2D cockpit: canopy frame, gun-sight housing and instrument panel.
fn draw_cockpit(app: &App, sw: f32, sh: f32, shake: Vec2, alpha: f32) {
    if alpha <= 0.01 {
        return;
    }
    let o = shake;
    let frame = rgba(0.10, 0.12, 0.09, 0.98 * alpha);
    let edge = rgba(0.30, 0.34, 0.26, 0.9 * alpha);
    let dh = dash_h(sw, sh);
    let top = sh - dh + o.y;
    // canopy bow along the top and the windscreen posts
    let bow = sh * 0.06;
    draw_rectangle(0.0, 0.0, sw, bow + o.y, frame);
    draw_line(0.0, bow + o.y, sw, bow + o.y, 2.0, edge);
    let post_w = sw * 0.035;
    for sgn in [-1.0f32, 1.0] {
        let x0 = sw / 2.0 + sgn * sw * 0.30 + o.x;
        let x1 = sw / 2.0 + sgn * sw * 0.20 + o.x;
        draw_triangle(vec2(x0 - post_w / 2.0, top), vec2(x0 + post_w / 2.0, top), vec2(x1 + post_w / 3.0, bow + o.y), frame);
        draw_triangle(vec2(x0 - post_w / 2.0, top), vec2(x1 + post_w / 3.0, bow + o.y), vec2(x1 - post_w / 3.0, bow + o.y), frame);
        draw_line(x0 - sgn * post_w / 2.0, top, x1 - sgn * post_w / 3.0, bow + o.y, 1.5, edge);
    }
    // instrument panel with a curved coaming
    draw_rectangle(0.0, top, sw, dh + 20.0, rgba(0.12, 0.14, 0.11, 0.98 * alpha));
    let n = 40;
    for k in 0..n {
        let x0 = k as f32 / n as f32 * sw;
        let x1 = (k + 1) as f32 / n as f32 * sw;
        let h = |x: f32| top - 22.0 * (1.0 - ((x - sw / 2.0) / (sw / 2.0)).powi(2)).max(0.0);
        draw_triangle(vec2(x0, top + 1.0), vec2(x1, top + 1.0), vec2(x1, h(x1)), frame);
        draw_triangle(vec2(x0, top + 1.0), vec2(x1, h(x1)), vec2(x0, h(x0)), frame);
    }
    // reflector sight housing
    let sx = sw / 2.0 + o.x;
    draw_rectangle(sx - 34.0, top - 46.0, 68.0, 34.0, rgba(0.07, 0.08, 0.06, alpha));
    draw_rectangle_lines(sx - 34.0, top - 46.0, 68.0, 34.0, 1.5, edge);
    draw_line(sx - 30.0, top - 46.0, sx - 22.0, top - 100.0, 2.0, rgba(0.6, 0.75, 0.8, 0.35 * alpha));
    draw_line(sx + 30.0, top - 46.0, sx + 22.0, top - 100.0, 2.0, rgba(0.6, 0.75, 0.8, 0.35 * alpha));
    draw_line(sx - 22.0, top - 100.0, sx + 22.0, top - 100.0, 1.0, rgba(0.6, 0.75, 0.8, 0.25 * alpha));

    // gauges
    let pl = &app.game.player.plane;
    let r = (dh * 0.3).clamp(30.0, 46.0);
    let cy = top + dh * 0.42;
    let spacing = r * 2.6;
    let kmh = (pl.speed() * 3.6) as f32;
    let alt = pl.altitude() as f32;
    let vs = pl.vario() as f32;
    let temp = pl.engine_temp as f32;
    let load = pl.load as f32;
    let stall = pl.stalled;
    let items: [(f32, &str, String, bool); 6] = [
        (kmh / 750.0, "空速", format!("{kmh:.0} km/h"), stall),
        ((alt / 3000.0).fract(), "高度", format!("{alt:.0} m"), alt < 150.0),
        (0.5 + vs / 60.0, "升降", format!("{vs:+.0} m/s"), false),
        (pl.throttle as f32 * if pl.wep { 1.15 } else { 1.0 } / 1.15, "油门", format!("{:.0}%{}", pl.throttle * 100.0, if pl.wep { " 加力" } else { "" }), pl.overheated),
        (temp / 1.1, "水温", format!("{:.0}°C", 60.0 + temp * 60.0), temp > 0.9),
        ((load + 2.0) / 12.0, "过载", format!("{load:.1} g"), load > 7.0),
    ];
    let x0 = sw / 2.0 - spacing * 2.5 + o.x;
    for (k, (f, l, v, w)) in items.iter().enumerate() {
        let mut x = x0 + spacing * k as f32;
        if k >= 3 {
            x += spacing * 0.6;
        } else {
            x -= spacing * 0.6;
        }
        gauge(x, cy, r, *f, l, v, alpha, *w);
    }
}

/// Edge arrow pointing at an off-screen target.
/// Returns the arrow position; `taken` holds earlier arrows (labels of
/// arrows that bunch up are drawn once).
fn edge_arrow(sw: f32, sh: f32, s: Vec2, front: bool, col: Color, label: &str, top_inset: f32, bottom_inset: f32, taken: &mut Vec<Vec2>) {
    let c = vec2(sw / 2.0, sh / 2.0);
    let mut d = s - c;
    if !front {
        d = -d;
        if d.length_squared() < 1.0 {
            d = vec2(0.0, 1.0);
        }
    }
    let d = d.normalize_or_zero();
    let hw = sw / 2.0 - 40.0;
    let hh_top = sh / 2.0 - 40.0 - top_inset;
    let hh_bot = sh / 2.0 - 40.0 - bottom_inset;
    let hh = if d.y < 0.0 { hh_top } else { hh_bot };
    let k = (hw / d.x.abs().max(1e-4)).min(hh / d.y.abs().max(1e-4));
    let p = c + d * k;
    let n = vec2(-d.y, d.x);
    draw_triangle(p + d * 14.0, p - d * 6.0 + n * 9.0, p - d * 6.0 - n * 9.0, col);
    if !label.is_empty() && taken.iter().all(|q| (*q - p).length() > 48.0) {
        text_centered(label, p.x - d.x * 26.0, p.y - d.y * 26.0 + 5.0, 13.0, col);
    }
    taken.push(p);
}

fn corner_brackets(c: Vec2, r: f32, col: Color, th: f32) {
    let l = r * 0.45;
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let p = c + vec2(sx * r, sy * r);
        draw_line(p.x, p.y, p.x - sx * l, p.y, th, col);
        draw_line(p.x, p.y, p.x, p.y - sy * l, th, col);
    }
}

/// Radar / map: heading-up, 5 km range; islands, ships, aircraft, zone edge.
fn draw_radar(game: &Game, cx: f32, cy: f32, r: f32) {
    let range = 5000.0f32;
    draw_circle(cx, cy, r + 4.0, rgba(0.02, 0.06, 0.05, 0.7));
    draw_circle_lines(cx, cy, r, 1.5, rgba(0.5, 0.95, 0.6, 0.5));
    draw_circle_lines(cx, cy, r * 0.5, 1.0, rgba(0.5, 0.95, 0.6, 0.2));
    let pl = &game.player.plane;
    let h = pl.heading() as f32;
    let pp = vec2(pl.pos.x as f32, pl.pos.y as f32);
    // world (x, y) -> screen, heading up (right of the nose = screen right)
    let (sh_, ch_) = h.sin_cos();
    let to = |w: Vec2| -> Vec2 {
        let d = w - pp;
        let right = d.x * sh_ - d.y * ch_;
        let ahead = d.x * ch_ + d.y * sh_;
        vec2(cx + right / range * r, cy - ahead / range * r)
    };
    let inside = |p: Vec2| (p - vec2(cx, cy)).length() <= r - 2.0;
    // zone edge
    let mut prev: Option<Vec2> = None;
    for k in 0..=96 {
        let a = k as f32 / 96.0 * 2.0 * PI;
        let p = to(vec2(a.cos(), a.sin()) * ZONE_RADIUS as f32);
        if let Some(q) = prev {
            if inside(p) && inside(q) {
                draw_line(q.x, q.y, p.x, p.y, 1.5, rgba(1.0, 0.4, 0.3, 0.6));
            }
        }
        prev = Some(p);
    }
    for isl in ISLANDS.iter() {
        let p = to(vec2(isl.x as f32, isl.y as f32));
        let rr = isl.radius as f32 / range * r;
        if (p - vec2(cx, cy)).length() < r - rr {
            draw_circle(p.x, p.y, rr.max(2.0), rgba(0.45, 0.6, 0.35, 0.6));
        }
    }
    for s in &game.ships {
        let p = to(vec2(s.pos.x as f32, s.pos.y as f32));
        if inside(p) {
            let col = if s.alive() { rgba(1.0, 0.55, 0.3, 0.95) } else { rgba(0.5, 0.5, 0.5, 0.6) };
            let len = if s.kind == ShipKind::Carrier { 7.0 } else { 4.5 };
            let dir = vec2(s.heading.cos() as f32, s.heading.sin() as f32);
            let d = (to(pp + dir * 100.0) - to(pp)).normalize_or_zero();
            draw_line(p.x - d.x * len, p.y - d.y * len, p.x + d.x * len, p.y + d.y * len, 4.0, col);
        }
    }
    for e in &game.enemies {
        let p = to(vec2(e.plane.pos.x as f32, e.plane.pos.y as f32));
        if !inside(p) {
            continue;
        }
        let col = if !e.alive() {
            rgba(0.5, 0.5, 0.5, 0.6)
        } else if e.kind == CraftKind::Bomber {
            AMBER
        } else {
            RED
        };
        draw_circle(p.x, p.y, if e.kind == CraftKind::Bomber { 4.0 } else { 3.0 }, col);
    }
    draw_triangle(vec2(cx, cy - 7.0), vec2(cx - 5.0, cy + 5.0), vec2(cx + 5.0, cy + 5.0), WHITE);
    text_centered("北", to(pp + vec2(0.0, range * 0.85)).x, to(pp + vec2(0.0, range * 0.85)).y + 5.0, 13.0, rgba(0.7, 0.9, 0.75, 0.7));
}

/// The aircraft the guns are most likely meant for: close and near the nose.
fn gun_target(game: &Game) -> Option<&Craft> {
    let pl = &game.player.plane;
    game.enemies
        .iter()
        .filter(|e| e.alive() && !e.launching())
        .filter_map(|e| {
            let d = e.plane.pos - pl.pos;
            let dist = d.norm();
            let ang = flight::angle_between(d, pl.fwd());
            (dist < 1500.0 && ang < 0.6).then_some((e, dist + 1500.0 * ang))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
}

fn draw_hud(app: &App, cam: &CamView) {
    let sw = screen_width();
    let sh = screen_height();
    let game = &app.game;
    let pl = &game.player.plane;
    let alive = game.alive();
    let t = app.time;
    let cockpit_a = (1.0 - app.rig.eased() as f32 * 2.0).clamp(0.0, 1.0);
    let shake = vec2((t * 47.0).sin(), (t * 39.0).cos()) * app.shake * 6.0;
    let dh = if cockpit_a > 0.5 { dash_h(sw, sh) } else { 0.0 };
    // keep edge arrows clear of the bottom panels
    let arrow_bottom = if cockpit_a > 0.5 { dh + 30.0 } else { 150.0 };
    let mut arrows: Vec<Vec2> = Vec::new();

    // damage vignette
    if app.damage_flash > 0.02 {
        let a = app.damage_flash * 0.5;
        for k in 0..8 {
            let w = 18.0 * (k + 1) as f32;
            let c = rgba(0.8, 0.05, 0.02, a * (1.0 - k as f32 / 8.0) * 0.35);
            draw_rectangle(0.0, 0.0, sw, w, c);
            draw_rectangle(0.0, sh - w, sw, w, c);
            draw_rectangle(0.0, 0.0, w, sh, c);
            draw_rectangle(sw - w, 0.0, w, sh, c);
        }
    }

    // --- world-space markers (behind the cockpit frame)
    let ppos = g(pl.pos);
    if alive && matches!(game.phase, Phase::Combat) {
        // other aircraft: brackets near the centre, arrows off screen
        for e in &game.enemies {
            if !e.alive() {
                continue;
            }
            let ep = g(e.plane.pos);
            let (s, front) = project(cam, ep);
            let dist = (ep - ppos).length();
            let col = if e.kind == CraftKind::Bomber { AMBER } else { RED };
            if front && on_screen(s, 30.0) && s.y < sh - dh - 10.0 {
                let r = (1400.0 / dist.max(1.0) * 8.0).clamp(9.0, 30.0);
                corner_brackets(s, r, with_a(col, 0.85), 1.5);
                if dist < 3000.0 {
                    text_centered(&format!("{:.0}", dist), s.x, s.y + r + 16.0, 13.0, with_a(col, 0.85));
                }
                let frac = (e.hp / e.kind.max_hp()) as f32;
                draw_rectangle(s.x - r, s.y - r - 7.0, 2.0 * r, 3.0, rgba(0.0, 0.0, 0.0, 0.5));
                draw_rectangle(s.x - r, s.y - r - 7.0, 2.0 * r * frac, 3.0, col);
            } else {
                let label = if dist < 10_000.0 { format!("{:.1}km", dist / 1000.0) } else { String::new() };
                edge_arrow(sw, sh, s, front, with_a(col, 0.9), &label, 60.0, arrow_bottom, &mut arrows);
            }
        }
        for s in &game.ships {
            if !s.alive() {
                continue;
            }
            let sp = g(s.pos) + vec3(0.0, 0.0, 20.0);
            let (p, front) = project(cam, sp);
            let dist = (sp - ppos).length();
            let name = if s.kind == ShipKind::Carrier { "航母" } else { "驱逐舰" };
            if front && on_screen(p, 30.0) && p.y < sh - dh - 10.0 {
                draw_rectangle_lines(p.x - 14.0, p.y - 8.0, 28.0, 16.0, 1.5, with_a(AMBER, 0.8));
                text_centered(&format!("{name} {:.1}km", dist / 1000.0), p.x, p.y - 14.0, 13.0, with_a(AMBER, 0.85));
                let frac = (s.hp / s.max_hp) as f32;
                draw_rectangle(p.x - 20.0, p.y + 12.0, 40.0, 3.0, rgba(0.0, 0.0, 0.0, 0.5));
                draw_rectangle(p.x - 20.0, p.y + 12.0, 40.0 * frac, 3.0, AMBER);
            } else {
                edge_arrow(sw, sh, p, front, with_a(AMBER, 0.9), name, 60.0, arrow_bottom, &mut arrows);
            }
        }
        // lead indicator for the gun target
        if let Some(e) = gun_target(game) {
            let (lead, tof) = battle::lead_point_acc(pl.pos, pl.vel, e.plane.pos, e.plane.vel, e.accel, MUZZLE_SPEED);
            let (s, front) = project(cam, g(lead));
            if front && tof < 2.5 {
                let dist = (e.plane.pos - pl.pos).norm();
                let in_range = dist < battle::BULLET_RANGE;
                let col = if in_range { rgba(1.0, 0.95, 0.4, 1.0) } else { rgba(1.0, 0.95, 0.4, 0.55) };
                let r = 9.0;
                draw_circle_lines(s.x, s.y, r, 2.0, col);
                draw_line(s.x - r - 5.0, s.y, s.x - r + 2.0, s.y, 2.0, col);
                draw_line(s.x + r - 2.0, s.y, s.x + r + 5.0, s.y, 2.0, col);
                draw_circle(s.x, s.y, 1.8, col);
                let (es, ef) = project(cam, g(e.plane.pos));
                if ef {
                    draw_line(es.x, es.y, s.x, s.y, 1.0, with_a(col, 0.35));
                }
            }
        }
        // bomb impact time
        if let Some((imp, tf)) = bomb_marker(app) {
            let (s, front) = project(cam, g(imp));
            if front && on_screen(s, 10.0) {
                text_centered(&format!("炸弹落点 {tf:.1}s"), s.x, s.y - 22.0, 14.0, AMBER);
            }
        }
        // popups
        for p in &app.popups {
            let (s, front) = project(cam, p.pos);
            if front {
                let a = (1.0 - p.age / 1.8).clamp(0.0, 1.0);
                text_centered(&p.text, s.x, s.y - 30.0 - p.age * 30.0, 22.0, with_a(AMBER, a));
            }
        }
    }

    // --- cockpit frame and instruments
    draw_cockpit(app, sw, sh, shake, cockpit_a);

    // --- sights
    if alive && matches!(game.phase, Phase::Combat) {
        let bore = g(pl.pos + pl.fwd() * CONVERGENCE);
        let (b, bf) = project(cam, bore);
        if bf {
            if cockpit_a > 0.5 {
                // reflector sight: amber ring, centre dot, range ticks
                let r = 0.6 * sh * (0.05 / (cam.fovy * 0.5).tan());
                let col = with_a(SIGHT, 0.9);
                draw_circle_lines(b.x, b.y, r, 1.8, col);
                draw_circle_lines(b.x, b.y, r * 0.18, 1.2, col);
                draw_circle(b.x, b.y, 2.0, col);
                for k in 0..4 {
                    let a = k as f32 * PI / 2.0;
                    let d = vec2(a.cos(), a.sin());
                    draw_line(b.x + d.x * r * 1.04, b.y + d.y * r * 1.04, b.x + d.x * r * 1.3, b.y + d.y * r * 1.3, 1.8, col);
                }
            } else {
                draw_circle_lines(b.x, b.y, 11.0, 1.8, with_a(HUD, 0.9));
                draw_line(b.x - 20.0, b.y, b.x - 6.0, b.y, 1.8, HUD);
                draw_line(b.x + 6.0, b.y, b.x + 20.0, b.y, 1.8, HUD);
                draw_line(b.x, b.y + 6.0, b.x, b.y + 14.0, 1.8, HUD);
            }
            if app.hit_marker > 0.1 {
                let col = with_a(WHITE, app.hit_marker);
                for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    draw_line(b.x + sx * 14.0, b.y + sy * 14.0, b.x + sx * 22.0, b.y + sy * 22.0, 2.0, col);
                }
            }
        }
        // mouse-aim point
        if !app.demo || app.scene.is_none() {
            let (a, af) = project(cam, g(pl.pos + app.aim * 2000.0));
            if af {
                draw_circle_lines(a.x, a.y, 6.0, 1.6, rgba(1.0, 1.0, 1.0, 0.85));
                draw_circle(a.x, a.y, 1.5, rgba(1.0, 1.0, 1.0, 0.85));
            }
        }
    }

    // --- status panels
    let lh = 22.0;
    panel(14.0, 14.0, 230.0, 4.0 * lh + 16.0);
    text(&format!("第 {} 波 / {}", game.wave, battle::WAVES), 26.0, 14.0 + lh, 20.0, WHITE);
    text(&format!("得分  {}", game.score), 26.0, 14.0 + 2.0 * lh, 18.0, AMBER);
    let planes = game.enemies.iter().filter(|e| e.alive()).count();
    let ships = game.ships.iter().filter(|s| s.alive()).count();
    let left = if ships > 0 { format!("敌机 {planes}   敌舰 {ships}") } else { format!("剩余敌机  {planes}") };
    text(&left, 26.0, 14.0 + 3.0 * lh, 16.0, HUD_DIM);
    text(&format!("击落  {}", game.kills), 26.0, 14.0 + 4.0 * lh, 16.0, HUD_DIM);
    draw_radar(game, sw - 108.0, 108.0, 90.0);

    // flight data / weapons
    let kmh = pl.speed() * 3.6;
    if cockpit_a < 0.5 {
        let x = 14.0;
        let y = sh - 150.0;
        panel(x, y, 290.0, 136.0);
        text(&format!("空速 {:>4.0} km/h", kmh), x + 12.0, y + 22.0, 18.0, if pl.stalled { RED } else { WHITE });
        text(&format!("高度 {:>4.0} m", pl.altitude()), x + 160.0, y + 22.0, 18.0, if pl.altitude() < 150.0 { RED } else { WHITE });
        text(&format!("升降 {:+.0} m/s   过载 {:.1} g   坡度 {:.0}°", pl.vario(), pl.load, pl.bank().to_degrees()), x + 12.0, y + 44.0, 15.0, HUD_DIM);
        let thr_col = if pl.wep { AMBER } else { HUD };
        bar(x + 12.0, y + 54.0, 266.0, "油门", pl.throttle as f32, thr_col, &format!("{:.0}%{}", pl.throttle * 100.0, if pl.wep { "+" } else { "" }));
        let temp_col = if pl.engine_temp > 0.9 { RED } else { rgba(0.9, 0.6, 0.3, 1.0) };
        bar(x + 12.0, y + 76.0, 266.0, "水温", (pl.engine_temp / 1.1) as f32, temp_col, &format!("{:.0}°C", 60.0 + pl.engine_temp * 60.0));
        let hp = (game.player.hp / PLAYER_HP).max(0.0) as f32;
        bar(x + 12.0, y + 98.0, 266.0, "机体", hp, if hp < 0.3 { RED } else { HUD }, &format!("{:.0}", game.player.hp.max(0.0)));
    }
    {
        let w = 210.0;
        let x = sw - w - 14.0;
        let y = if cockpit_a > 0.5 { sh - dh - 96.0 } else { sh - 106.0 };
        panel(x, y, w, 92.0);
        bar(x + 12.0, y + 8.0, w - 24.0, "弹药", game.ammo as f32 / AMMO as f32, if game.ammo < 200 { RED } else { HUD }, &format!("{}", game.ammo));
        text(&format!("炸弹  {}", "■ ".repeat(game.bombs as usize)), x + 12.0, y + 48.0, 16.0, if game.bombs > 0 { AMBER } else { HUD_DIM });
        if let Some((_, tf)) = bomb_marker(app) {
            text_right(&format!("落点 {tf:.1}s"), x + w - 12.0, y + 48.0, 15.0, AMBER);
        }
        if cockpit_a > 0.5 {
            let hp = (game.player.hp / PLAYER_HP).max(0.0) as f32;
            bar(x + 12.0, y + 60.0, w - 24.0, "机体", hp, if hp < 0.3 { RED } else { HUD }, &format!("{:.0}", game.player.hp.max(0.0)));
        } else {
            text(if app.rig.mode == ViewMode::Chase { "视角：第三人称 (V)" } else { "视角：驾驶舱 (V)" }, x + 12.0, y + 78.0, 14.0, HUD_DIM);
        }
    }

    // --- warnings
    if alive && matches!(game.phase, Phase::Combat) {
        let mut warns: Vec<(String, Color)> = Vec::new();
        let blink = (t * 4.0).fract() < 0.6;
        let near_stall = pl.alpha > pl.frame.alpha_stall - 2f64.to_radians() || pl.stalled;
        if near_stall {
            warns.push(("失速！".into(), RED));
        }
        let ground = battle::terrain_height(pl.pos.x, pl.pos.y);
        let agl = pl.pos.z - ground;
        let vz = pl.vel.z;
        if (vz < -5.0 && agl / -vz < 5.0) || agl < 60.0 {
            warns.push(("拉起！".into(), RED));
        }
        if pl.overheated {
            warns.push(("发动机过热 — 功率下降".into(), RED));
        } else if pl.engine_temp > 0.88 {
            warns.push(("发动机温度过高".into(), AMBER));
        }
        if game.out_timer > 0.0 {
            warns.push((format!("离开战区！{:.0} 秒内返回", (ZONE_GRACE - game.out_timer).max(0.0).ceil()), RED));
        } else if pl.pos.x.hypot(pl.pos.y) > ZONE_RADIUS * 0.9 {
            warns.push(("接近战区边界".into(), AMBER));
        }
        if game.player.hp < 25.0 {
            warns.push(("机体严重受损".into(), RED));
        }
        let mut y = sh * 0.28;
        for (w, c) in warns {
            if blink || c != RED {
                text_centered(&w, sw / 2.0, y, 30.0, c);
            }
            y += 36.0;
        }
    }

    // toasts
    let mut y = 130.0;
    for tst in &app.toasts {
        let a = (1.0 - (tst.age - 3.5).max(0.0)).clamp(0.0, 1.0) * (tst.age * 5.0).min(1.0);
        text_centered(&tst.text, sw / 2.0, y, 20.0, with_a(tst.col, a));
        y += 28.0;
    }
    if app.shows_muted() {
        text_right("静音 (N)", sw - 16.0, 222.0, 15.0, HUD_DIM);
    }
    if !app.demo && app.released && matches!(game.phase, Phase::Combat) && !app.paused {
        text_centered("鼠标已释放 — 点击窗口继续驾驶（Tab）", sw / 2.0, sh * 0.62, 18.0, AMBER);
    }
    if app.demo {
        let task = match app.task {
            PilotTask::Dogfight => "缠斗",
            PilotTask::BombRun => "轰炸航路",
            PilotTask::Strafe => "扫射",
            PilotTask::Climb => "爬升",
            PilotTask::Idle => "—",
        };
        text(&format!("演示：自动驾驶（{task}）"), 260.0, 36.0, 15.0, HUD_DIM);
    }

    // --- overlays
    let lines_owned: Vec<(String, f32, Color)> = if app.paused {
        vec![
            ("暂停".into(), 40.0, WHITE),
            ("P / Esc 继续    R 重新开始本波".into(), 18.0, HUD_DIM),
            ("鼠标 瞄准   W/S 油门   Shift 加力   A/D 横滚   Q/E 方向舵".into(), 16.0, HUD_DIM),
            ("左键 机枪   右键/B 投弹   V 视角   Alt/中键 自由视角   滚轮 缩放".into(), 16.0, HUD_DIM),
            ("N 静音   Tab 释放鼠标   M 鼠标模式   [ / ] 转向灵敏度".into(), 16.0, HUD_DIM),
        ]
    } else {
        match game.phase {
            Phase::WaveClear { wave, bonus } => vec![
                (format!("第 {wave} 波 肃清！"), 40.0, AMBER),
                (format!("机体完好奖励 +{bonus}    总分 {}", game.score), 20.0, WHITE),
                ("按 Enter 迎击下一波".into(), 18.0, HUD),
            ],
            Phase::Victory { score } => vec![
                ("胜利！敌航母已被击沉".into(), 40.0, AMBER),
                (format!("最终得分 {score}    击落 {}", game.kills), 22.0, WHITE),
                ("按 Enter 返回标题".into(), 18.0, HUD),
            ],
            Phase::Dead(cause) if app.death_t > 1.2 => vec![
                ("任务失败".into(), 40.0, RED),
                (death_text(cause).into(), 22.0, WHITE),
                (format!("得分 {}", game.score), 18.0, AMBER),
                ("按 R 或 Enter 重新开始本波".into(), 18.0, HUD),
            ],
            _ => Vec::new(),
        }
    };
    if !lines_owned.is_empty() {
        let lines: Vec<(&str, f32, Color)> = lines_owned.iter().map(|(s, z, c)| (s.as_str(), *z, *c)).collect();
        overlay_box(&lines, sw, sh);
    }
}

/// Cloud puffs in view (alpha sprites; very close puffs fade out).
fn cloud_sprites(gfx: &Gfx, cam: &CamView, sprites: &mut Vec<Sprite>) {
    for (ci, c) in gfx.clouds.iter().enumerate() {
        for (k, &(p, size)) in c.puffs.iter().enumerate() {
            let rel = p - cam.pos;
            let d = rel.length();
            if rel.dot(cam.fwd) < -size || d > 30_000.0 {
                continue;
            }
            let near = ((d - size * 0.5) / (size * 1.5)).clamp(0.0, 1.0);
            let seed = ((ci * 13 + k) as f32 * 0.618).fract();
            let base = rgba(0.97, 0.97, 0.98, 0.82 * near + seed * 0.001);
            sprites.push(Sprite { pos: p, size, rot: seed * 6.0, col: fog(base, d * 0.7), dist: d });
        }
    }
}

/// Sky, sea, islands and clouds plus one showcase aircraft (title, icon).
fn draw_showcase(gfx: &mut Gfx, cam: &CamView, t: f32, craft: &Craft, clouds: bool) {
    set_camera(&camera3d(cam));
    draw_sky(&gfx.mats, &mut gfx.batch, cam);
    draw_ocean(&gfx.mats, &mut gfx.batch, cam, t);
    gl_use_material(&gfx.mats.decal);
    draw_shallows(&mut gfx.batch, t);
    gfx.batch.flush();
    let lit = &gfx.mats.lit;
    lit.set_uniform("CamPos", cam.pos);
    lit.set_uniform("SunDir", sun_dir());
    gl_use_material(lit);
    draw_islands(&mut gfx.batch, &gfx.islands);
    let pose = craft_pose(craft, craft.plane.pos + craft.plane.fwd() * 100.0);
    let rot = mat_of(craft.plane.att);
    let pos = g(craft.plane.pos);
    draw_model(&mut gfx.batch, &gfx.player, pos, rot, 1.0, &pose);
    gfx.batch.flush();
    gl_use_material(&gfx.mats.flat);
    if let Some(h) = gfx.player.point("prop_hub") {
        draw_disc(&mut gfx.batch, &gfx.disc_fighter, pos + rot * (h + vec3(0.05, 0.0, 0.0)), rot, 0.5);
    }
    gfx.batch.flush();
    gl_use_material(&gfx.mats.glow);
    for e in ["exhaust_l", "exhaust_r"] {
        if let Some(ep) = gfx.player.point(e) {
            billboard(&mut gfx.batch, cam, pos + rot * ep, 0.6 + 0.1 * (t * 50.0 + ep.y).sin(), rgba(0.55, 0.65, 1.0, 0.7));
        }
    }
    gfx.batch.flush();
    if clouds {
        let mut sprites = Vec::new();
        cloud_sprites(gfx, cam, &mut sprites);
        sprites.sort_by(|a, b| b.dist.total_cmp(&a.dist));
        gl_use_material(&gfx.mats.puff);
        for s in &sprites {
            billboard_rot(&mut gfx.batch, cam, s.pos, s.size, s.rot, s.col);
        }
        gfx.batch.flush();
    }
    gl_use_default_material();
    set_default_camera();
}

/// The fighter flying a banked circle (title backdrop / icon).
fn showcase_craft(t: f32, bank_deg: f64) -> Craft {
    let centre = V3::new(1500.0, 1300.0, 420.0);
    let r = 500.0;
    let phi = t as f64 * 0.16;
    let pos = centre + V3::new(phi.cos() * r, phi.sin() * r, (t as f64 * 0.4).sin() * 6.0);
    let h = phi + PI as f64 / 2.0;
    let mut c = Craft::new(0, CraftKind::Player, pos, h, 90.0);
    c.plane.att = Quat::from_euler(h, 4f64.to_radians(), -bank_deg.to_radians());
    c.plane.prop_angle = (t as f64 * 120.0) % (2.0 * PI as f64);
    c.plane.rpm = 1.0;
    c.plane.throttle = 0.9;
    c.plane.aileron = -0.15;
    c.plane.elevator = 0.45;
    c.plane.rudder = -0.1;
    c
}

fn draw_title(gfx: &mut Gfx, app: &App) {
    let t = app.title_t + 8.0;
    let craft = showcase_craft(t, 52.0);
    let p = g(craft.plane.pos);
    let att = craft.plane.att;
    // the camera rides alongside, slowly swinging round
    let side = (t * 0.12).sin() * 0.9;
    let off = g(att.fwd()) * (-16.0 + 6.0 * side) + g(flight::heading_dir(craft.plane.heading() + PI as f64 / 2.0)) * (13.0 * (1.0 + side * 0.3)) + vec3(0.0, 0.0, 4.5);
    let cam = view_basis(p + off, g(att.fwd()) * 6.0 - off, Vec3::Z, FOVY_CHASE);
    draw_showcase(gfx, &cam, t, &craft, true);

    let sw = screen_width();
    let sh = screen_height();
    // title and subtitle on a soft dark band
    for k in 0..12 {
        let a = 0.045 * (1.0 - k as f32 / 12.0);
        draw_rectangle(0.0, sh * 0.06 + k as f32 * 4.0, sw, sh * 0.26 - k as f32 * 8.0, rgba(0.0, 0.02, 0.05, a));
    }
    let ts = (sw / 7.5).clamp(70.0, TITLE_SIZE as f32);
    text_centered(TITLE, sw / 2.0, sh * 0.19, ts, rgba(1.0, 0.96, 0.88, 1.0));
    text_centered("OCEAN  ACES", sw / 2.0, sh * 0.19 + 44.0, 26.0, rgba(1.0, 0.8, 0.4, 1.0));
    text_centered("1942 · 太平洋  —  驾驶战斗机，迎击敌机编队，击沉敌航空母舰", sw / 2.0, sh * 0.19 + 76.0, 18.0, WHITE);

    let lines = [
        "鼠标  瞄准（飞行助手自动压坡度转弯）",
        "W / S  油门      Shift  加力（会过热）",
        "A / D  横滚      Q / E  方向舵",
        "左键  机枪      右键 / B  投弹",
        "V  驾驶舱 / 第三人称      Alt / 中键  自由视角",
        "P / Esc  暂停      R  重新开始本波      N  静音",
    ];
    let w = 520.0f32.min(sw - 40.0);
    let h = lines.len() as f32 * 26.0 + 24.0;
    let x = (sw - w) / 2.0;
    let y = sh * 0.56;
    panel(x, y, w, h);
    for (k, l) in lines.iter().enumerate() {
        text(l, x + 22.0, y + 30.0 + k as f32 * 26.0, 17.0, HUD_DIM);
    }
    if (app.title_t * 1.6).fract() < 0.7 {
        text_centered("按 Enter 起飞", sw / 2.0, y + h + 46.0, 28.0, AMBER);
    }
    let wave = if app.start_wave > 1 { format!("（从第 {} 波开始）", app.start_wave) } else { String::new() };
    text_centered(&wave, sw / 2.0, y + h + 74.0, 15.0, HUD_DIM);
    if app.shows_muted() {
        text_right("静音 (N)", sw - 16.0, 26.0, 15.0, HUD_DIM);
    }
}

// ---------------------------------------------------------------------------
// Audio

static AUDIO_FAILED: AtomicBool = AtomicBool::new(false);
/// Whether the user asked for sound (decides if the failure is reported).
static AUDIO_WANTED: AtomicBool = AtomicBool::new(false);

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
                eprintln!("ocean-aces: audio unavailable ({msg}); running silently");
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

/// Loops: engine (idle / full power crossfade), wind, guns, stall horn, alarm.
const LOOPS: [Sfx; 6] = [Sfx::EngineLo, Sfx::EngineHi, Sfx::Wind, Sfx::Guns, Sfx::StallHorn, Sfx::Alarm];

struct Audio {
    sounds: Vec<Sound>,
    voices: Vec<sfx::Voices>,
    level: [f32; LOOPS.len()],
    sent: [f32; LOOPS.len()],
    clock: f64,
    enemy_gun_t: f32,
}

impl Audio {
    async fn new(mode: SoundMode) -> Self {
        let mut a = Audio {
            sounds: Vec::new(),
            voices: vec![sfx::Voices::default(); Sfx::ALL.len()],
            level: [0.0; LOOPS.len()],
            sent: [0.0; LOOPS.len()],
            clock: 0.0,
            enemy_gun_t: 0.0,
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
                    eprintln!("ocean-aces: could not load a sound ({e:?}); running silently");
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
        let playing = app.screen == Screen::Playing && !app.paused;
        let game = &app.game;
        let alive = playing && game.alive();
        let pl = &game.player.plane;
        let power = if alive { (pl.throttle * pl.power_factor) as f32 } else if playing && pl.pos.z > 1.0 { 0.15 } else { 0.0 };
        let (elo, ehi) = sfx::crossfade(power.clamp(0.0, 1.0));
        let engine = if playing { 0.55 + 0.45 * power } else if app.screen == Screen::Title { 0.35 } else { 0.0 };
        let wind = if playing { ((pl.speed() as f32 - 60.0) / 140.0).clamp(0.0, 1.0) } else { 0.0 };
        let guns = alive && app.controls.fire && game.ammo > 0;
        let stall = alive && (pl.stalled || pl.alpha > pl.frame.alpha_stall - 1.5f64.to_radians());
        let alarm = alive && game.player.hp < 25.0 && matches!(game.phase, Phase::Combat);
        let targets = [engine * elo, engine * ehi, wind, guns as i32 as f32, stall as i32 as f32, alarm as i32 as f32];
        let taus = [(0.15, 0.3), (0.15, 0.3), (0.3, 0.5), (0.02, 0.05), (0.05, 0.1), (0.05, 0.1)];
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
        if muted || !playing {
            return;
        }
        // enemy guns: bursts from the nearest firing aircraft
        self.enemy_gun_t -= dt;
        if self.enemy_gun_t <= 0.0 {
            let near = game
                .enemies
                .iter()
                .filter(|e| e.firing || e.turret_firing.iter().any(|&f| f))
                .map(|e| (e.plane.pos - pl.pos).norm())
                .min_by(|a, b| a.total_cmp(b));
            if let Some(d) = near {
                self.play(Sfx::EnemyGuns, sfx::attenuation(d, 500.0));
                self.enemy_gun_t = Sfx::EnemyGuns.duration() * 0.8;
            }
        }
        // pull-up / zone warning beeps
        let agl = pl.pos.z - battle::terrain_height(pl.pos.x, pl.pos.y);
        let warn = alive && (game.out_timer > 0.0 || (pl.vel.z < -5.0 && agl / -pl.vel.z < 5.0) || pl.overheated);
        app.warn_t -= dt;
        if warn && app.warn_t <= 0.0 {
            self.play(Sfx::WarnBeep, 1.0);
            app.warn_t = 0.8;
        } else if !warn {
            app.warn_t = 0.0;
        }
    }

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
// Screenshots and the app icon

fn read_pixels() -> (i32, i32, Vec<u8>) {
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
    (w, h, buf)
}

fn write_png(path: &str, w: i32, h: i32, data: &[u8], color: png::ColorType) -> Result<(u32, u32), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{path}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(color);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(data).map_err(|e| e.to_string())?;
    Ok((w as u32, h as u32))
}

fn save_screenshot(path: &str) -> Result<(u32, u32), String> {
    let (w, h, buf) = read_pixels();
    // GL rows are bottom-up: flip vertically, drop alpha.
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in (0..h).rev() {
        let row = &buf[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        for px in row.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
    }
    write_png(path, w, h, &rgb, png::ColorType::Rgb)
}

/// Logical size of the square icon window (2x physical pixels on Retina).
const ICON_SIZE: i32 = 1024;

/// The icon: a rounded square (macOS template proportions) with a soft
/// shadow, masked from the rendered hero shot.
fn save_icon(path: &str) -> Result<(u32, u32), String> {
    let (w, h, buf) = read_pixels();
    let s = w.min(h) as f32 / 1024.0;
    let (half, radius) = (412.0 * s, 185.0 * s);
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let sdf = |x: f32, y: f32| -> f32 {
        let qx = (x - cx).abs() - (half - radius);
        let qy = (y - cy).abs() - (half - radius);
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        outside + qx.max(qy).min(0.0) - radius
    };
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in (0..h).rev() {
        for x in 0..w {
            let i = ((row * w + x) * 4) as usize;
            let (px, py) = (x as f32 + 0.5, (h - 1 - row) as f32 + 0.5);
            let d = sdf(px, py);
            let cover = (0.5 - d / s.max(1.0)).clamp(0.0, 1.0);
            let ds = sdf(px, py - 10.0 * s);
            let shadow = 0.45 * (1.0 - (ds / (24.0 * s)).clamp(0.0, 1.0)).powi(2);
            let rim = (1.0 - ((d + 3.0 * s).abs() / (2.0 * s)).min(1.0)) * 0.3;
            let mut c = [buf[i] as f32, buf[i + 1] as f32, buf[i + 2] as f32];
            for v in c.iter_mut() {
                *v += (255.0 - *v).max(0.0) * rim;
            }
            let a = cover + shadow * (1.0 - cover);
            let rgb = c.map(|v| if a > 0.0 { (v * cover / a).round().clamp(0.0, 255.0) as u8 } else { 0 });
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], (a * 255.0).round() as u8]);
        }
    }
    write_png(path, w, h, &out, png::ColorType::Rgba)
}

/// Hero shot: the fighter banking hard over the sunlit sea, seen from ahead
/// and below its wing so the planform and roundels show.
fn draw_icon(gfx: &mut Gfx) {
    let t = 30.0;
    let craft = showcase_craft(t, 48.0);
    let p = g(craft.plane.pos);
    let att = craft.plane.att;
    let f = g(att.fwd());
    let side = g(flight::heading_dir(craft.plane.heading() + PI as f64 / 2.0));
    let eye = p + f * 9.5 + side * 7.5 + vec3(0.0, 0.0, 3.2);
    let look = p + f * 1.0 - vec3(0.0, 0.0, 1.0);
    let cam = view_basis(eye, look - eye, Vec3::Z, 50f32.to_radians());
    draw_showcase(gfx, &cam, t, &craft, true);
}

async fn run_icon(path: String) {
    let mut gfx = make_gfx();
    for frame in 0..6 {
        clear_background(HAZE);
        draw_icon(&mut gfx);
        if frame == 5 {
            match save_icon(&path) {
                Ok((w, h)) => {
                    println!("ocean-aces: icon {path} ({w}x{h})");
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
// Main loop

impl App {
    fn camera(&self) -> CamView {
        let pose = self.pose.unwrap_or(Pose { pos: self.game.player.plane.pos, fwd: self.game.player.plane.fwd(), up: V3::Z });
        let s = self.rig.eased() as f32;
        let fovy = FOVY_COCKPIT + (FOVY_CHASE - FOVY_COCKPIT) * s;
        let mut pos = g(pose.pos);
        if self.shake > 0.01 {
            let t = self.time;
            pos += vec3((t * 51.0).sin(), (t * 43.0).cos(), (t * 37.0).sin()) * self.shake * 0.25;
        }
        // never look from under the sea
        pos.z = pos.z.max(1.5);
        view_basis(pos, g(pose.fwd), g(pose.up), fovy)
    }
}

async fn run(args: Args) {
    init_ui_font();
    prevent_quit(); // Esc pauses; closing the window is handled below
    let mut gfx = make_gfx();
    let mut app = App::new(&args);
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
        // fixed timestep in demo / screenshot runs keeps captures deterministic
        let dt = if args.frames.is_some() { 1.0 / 60.0 } else { get_frame_time().min(0.05) };
        app.update(dt, &gfx);
        audio.frame(&mut app, dt);

        clear_background(HAZE);
        match app.screen {
            Screen::Title => draw_title(&mut gfx, &app),
            Screen::Playing => {
                let cam = app.camera();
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
                print_status(&app, &gfx, &shot);
                std::process::exit(0);
            }
        }
        next_frame().await;
    }
}

fn print_status(app: &App, gfx: &Gfx, shot: &str) {
    let gm = &app.game;
    let pl = &gm.player.plane;
    let phase = match gm.phase {
        Phase::Combat => "combat".to_string(),
        Phase::WaveClear { wave, bonus } => format!("wave {wave} cleared (bonus {bonus})"),
        Phase::Victory { score } => format!("victory ({score})"),
        Phase::Dead(c) => format!("dead ({c:?})"),
    };
    let screen = if app.screen == Screen::Title { "title" } else { "playing" };
    let view = if app.rig.mode == ViewMode::Chase { "chase" } else { "cockpit" };
    println!(
        "ocean-aces: models fighter {} / enemy {} / bomber {} / carrier {} / destroyer {} tris (radius {:.1} m)",
        gfx.player.tris,
        gfx.enemy.tris,
        gfx.bomber.tris,
        gfx.carrier.tris,
        gfx.destroyer.tris,
        gfx.player.radius
    );
    println!(
        "ocean-aces: screen {screen}, view {view}, wave {}, phase {phase}, score {}, kills {}, enemies left {}, ships {}, hp {:.0}, ammo {}, bombs {}, speed {:.0} km/h, alt {:.0} m, bank {:.0} deg, load {:.1} g, particles {}, flak bursts {}, frames {}, {shot}",
        gm.wave,
        gm.score,
        gm.kills,
        gm.enemies_left(),
        gm.ships.iter().filter(|s| s.alive()).count(),
        gm.player.hp.max(0.0),
        gm.ammo,
        gm.bombs,
        pl.speed() * 3.6,
        pl.altitude(),
        pl.bank().to_degrees(),
        pl.load,
        app.particles.len(),
        app.flak_bursts,
        app.frame,
    );
}

/// A small lit mesh built in code (bombs).
struct SimpleMesh {
    pos: Vec<Vec3>,
    nrm: Vec<Vec3>,
    col: Vec<Color>,
}

/// A 250 kg bomb: tapered octagonal body with a nose cone and cruciform fins
/// (2.2 m long, along +X).
fn bomb_mesh() -> SimpleMesh {
    let mut m = SimpleMesh { pos: Vec::new(), nrm: Vec::new(), col: Vec::new() };
    let body = rgba(0.20, 0.22, 0.18, 1.0);
    let band = rgba(0.75, 0.62, 0.20, 1.0);
    // profile: (x, radius)
    let prof = [(1.1, 0.0), (0.95, 0.12), (0.7, 0.2), (0.2, 0.21), (-0.5, 0.19), (-0.9, 0.1), (-1.1, 0.08)];
    let n = 8;
    let mut tri = |a: Vec3, b: Vec3, c: Vec3, col: Color| {
        let nn = (b - a).cross(c - a).normalize_or_zero();
        for p in [a, b, c] {
            m.pos.push(p);
            m.nrm.push(nn);
            m.col.push(col);
        }
    };
    for w in prof.windows(2) {
        let (x0, r0): (f32, f32) = w[0];
        let (x1, r1): (f32, f32) = w[1];
        for k in 0..n {
            let a0 = k as f32 / n as f32 * 2.0 * PI;
            let a1 = (k + 1) as f32 / n as f32 * 2.0 * PI;
            let p = |x: f32, r: f32, a: f32| vec3(x, r * a.cos(), r * a.sin());
            let col = if (x0 - 0.7).abs() < 0.01 { band } else { body };
            tri(p(x0, r0, a0), p(x1, r1, a1), p(x1, r1, a0), col);
            tri(p(x0, r0, a0), p(x0, r0, a1), p(x1, r1, a1), col);
        }
    }
    for k in 0..4 {
        let a = k as f32 * PI / 2.0 + PI / 4.0;
        let d = vec3(0.0, a.cos(), a.sin());
        let s = vec3(0.0, -a.sin(), a.cos()) * 0.01;
        let (p0, p1, p2) = (vec3(-0.6, 0.0, 0.0) + d * 0.15, vec3(-1.15, 0.0, 0.0) + d * 0.32, vec3(-1.15, 0.0, 0.0) + d * 0.08);
        tri(p0 + s, p1 + s, p2 + s, body);
        tri(p0 - s, p2 - s, p1 - s, body);
    }
    m
}

fn draw_simple(batch: &mut Batch, m: &SimpleMesh, pos: Vec3, rot: Mat3, scale: f32) {
    batch.ensure(m.pos.len());
    let base = batch.base();
    for i in 0..m.pos.len() {
        batch.vert(pos + rot * (m.pos[i] * scale), vec2(0.3, 1.0), m.col[i], (rot * m.nrm[i]).extend(0.0));
        batch.i.push(base + i as u16);
    }
}

// ---------------------------------------------------------------------------
// Camera

struct CamView {
    pos: Vec3,
    fwd: Vec3,
    right: Vec3,
    up: Vec3,
    /// World size of one logical pixel at unit distance.
    px_world: f32,
    fovy: f32,
    vp: Mat4,
}

const FOVY_CHASE: f32 = 60.0 * PI / 180.0;
const FOVY_COCKPIT: f32 = 68.0 * PI / 180.0;
const Z_NEAR: f32 = 0.4;
const Z_FAR: f32 = 60_000.0;

fn view_basis(pos: Vec3, fwd: Vec3, up_hint: Vec3, fovy: f32) -> CamView {
    let fwd = fwd.normalize_or_zero();
    let mut right = fwd.cross(up_hint);
    if right.length_squared() < 1e-8 {
        right = fwd.cross(Vec3::X);
    }
    let right = right.normalize();
    let up = right.cross(fwd);
    let px_world = 2.0 * (fovy * 0.5).tan() / screen_height().max(1.0);
    let mut v = CamView { pos, fwd, right, up, px_world, fovy, vp: Mat4::IDENTITY };
    v.vp = camera3d(&v).matrix();
    v
}

fn camera3d(v: &CamView) -> Camera3D {
    Camera3D { position: v.pos, target: v.pos + v.fwd, up: v.up, fovy: v.fovy, z_near: Z_NEAR, z_far: Z_FAR, ..Default::default() }
}

/// Project a world point to logical screen pixels. Returns (pos, in_front).
fn project(cam: &CamView, p: Vec3) -> (Vec2, bool) {
    let c = cam.vp * p.extend(1.0);
    let front = c.w > 1e-4;
    let w = if front { c.w } else { -c.w.abs().max(1e-4) };
    let ndc = vec2(c.x / w, c.y / w);
    (vec2((ndc.x + 1.0) * 0.5 * screen_width(), (1.0 - ndc.y) * 0.5 * screen_height()), front)
}

fn on_screen(p: Vec2, margin: f32) -> bool {
    p.x > margin && p.y > margin && p.x < screen_width() - margin && p.y < screen_height() - margin
}

// ---------------------------------------------------------------------------
// The world: ocean, sky, islands, clouds

const HAZE: Color = Color { r: 0.74, g: 0.82, b: 0.90, a: 1.0 };

/// Fade a billboard colour into the haze with distance (matches the shaders).
fn fog(c: Color, dist: f32) -> Color {
    let f = (1.0 - (-dist / 14000.0).exp()).min(0.95);
    Color::new(c.r + (HAZE.r - c.r) * f, c.g + (HAZE.g - c.g) * f, c.b + (HAZE.b - c.b) * f, c.a)
}

/// Sky box around the camera (the shader colours it by view direction).
fn draw_sky(mats: &Materials, b: &mut Batch, cam: &CamView) {
    let m = &mats.sky;
    m.set_uniform("CamPos", cam.pos);
    m.set_uniform("SunDir", sun_dir());
    gl_use_material(m);
    let s = 20_000.0;
    let c = cam.pos;
    let p = |x: f32, y: f32, z: f32| c + vec3(x, y, z) * s;
    let w = WHITE;
    b.quad(p(-1., -1., -1.), p(1., -1., -1.), p(1., 1., -1.), p(-1., 1., -1.), w);
    b.quad(p(-1., -1., 1.), p(1., -1., 1.), p(1., 1., 1.), p(-1., 1., 1.), w);
    b.quad(p(-1., -1., -1.), p(1., -1., -1.), p(1., -1., 1.), p(-1., -1., 1.), w);
    b.quad(p(-1., 1., -1.), p(1., 1., -1.), p(1., 1., 1.), p(-1., 1., 1.), w);
    b.quad(p(-1., -1., -1.), p(-1., 1., -1.), p(-1., 1., 1.), p(-1., -1., 1.), w);
    b.quad(p(1., -1., -1.), p(1., 1., -1.), p(1., 1., 1.), p(1., -1., 1.), w);
    b.flush();
}

/// The sea: a polar grid around the camera at z = 0, shaded per pixel.
fn draw_ocean(mats: &Materials, b: &mut Batch, cam: &CamView, t: f32) {
    let m = &mats.ocean;
    m.set_uniform("CamPos", cam.pos);
    m.set_uniform("SunDir", sun_dir());
    m.set_uniform("Time", t);
    gl_use_material(m);
    let c = vec2(cam.pos.x, cam.pos.y);
    let segs = 48;
    let mut radii = vec![0.0f32];
    let mut r = 20.0f32;
    while r < 45_000.0 {
        radii.push(r);
        r *= 1.6;
    }
    radii.push(45_000.0);
    for w in radii.windows(2) {
        for k in 0..segs {
            let a0 = k as f32 / segs as f32 * 2.0 * PI;
            let a1 = (k + 1) as f32 / segs as f32 * 2.0 * PI;
            let p = |r: f32, a: f32| vec3(c.x + r * a.cos(), c.y + r * a.sin(), 0.0);
            b.quad(p(w[0], a0), p(w[1], a0), p(w[1], a1), p(w[0], a1), WHITE);
        }
    }
    b.flush();
}

/// Island terrain (flat-shaded triangles, built once).
struct IslandMesh {
    pos: Vec<Vec3>,
    nrm: Vec<Vec3>,
    col: Vec<Color>,
}

fn hash2(x: f32, y: f32) -> f32 {
    let h = (x * 127.1 + y * 311.7).sin() * 43_758.547;
    h - h.floor()
}

fn value_noise(x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (xf, yf) = (x - xi, y - yi);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let a = hash2(xi, yi);
    let b = hash2(xi + 1.0, yi);
    let c = hash2(xi, yi + 1.0);
    let d = hash2(xi + 1.0, yi + 1.0);
    let u = s(xf);
    let v = s(yf);
    a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v
}

fn build_islands() -> IslandMesh {
    let mut m = IslandMesh { pos: Vec::new(), nrm: Vec::new(), col: Vec::new() };
    for (ii, isl) in ISLANDS.iter().enumerate() {
        let rings = 26;
        let segs = 72;
        let (cx, cy, rad) = (isl.x as f32, isl.y as f32, isl.radius as f32);
        let seed = ii as f32 * 17.0;
        let vert = |i: usize, k: usize| -> Vec3 {
            let d = i as f32 / rings as f32 * 1.02;
            let a = k as f32 / segs as f32 * 2.0 * PI;
            let x = cx + d * rad * a.cos();
            let y = cy + d * rad * a.sin();
            let h0 = isl.height_at(x as f64, y as f64) as f32;
            let bump = value_noise(x / 90.0 + seed, y / 90.0) * 0.18 + value_noise(x / 35.0, y / 35.0 + seed) * 0.06;
            let h = if h0 > 1.0 { h0 * (0.9 + bump) } else { h0 };
            vec3(x, y, h)
        };
        for i in 0..rings {
            for k in 0..segs {
                let a = vert(i, k);
                let b = vert(i + 1, k);
                let c = vert(i + 1, k + 1);
                let d = vert(i, k + 1);
                for (p, q, r) in [(a, b, c), (a, c, d)] {
                    let n = (q - p).cross(r - p).normalize_or_zero();
                    if n.length_squared() < 0.5 {
                        continue;
                    }
                    let mid = (p + q + r) / 3.0;
                    let h = mid.z;
                    let rel = h / isl.height as f32;
                    let nz = value_noise(mid.x / 40.0, mid.y / 40.0);
                    let col = if h < 3.0 {
                        mix(rgba(0.78, 0.72, 0.55, 1.0), rgba(0.86, 0.80, 0.62, 1.0), nz)
                    } else if n.z < 0.72 || rel > 0.82 {
                        mix(rgba(0.40, 0.38, 0.33, 1.0), rgba(0.52, 0.48, 0.40, 1.0), nz)
                    } else {
                        mix(rgba(0.16, 0.30, 0.12, 1.0), rgba(0.30, 0.42, 0.18, 1.0), nz * (1.0 - rel * 0.5))
                    };
                    for v in [p, q, r] {
                        m.pos.push(v);
                        m.nrm.push(n);
                        m.col.push(col);
                    }
                }
            }
        }
    }
    m
}

fn draw_islands(batch: &mut Batch, m: &IslandMesh) {
    let n = m.pos.len();
    let mut i = 0;
    while i < n {
        let end = (i + 6000).min(n);
        batch.ensure(end - i);
        for k in i..end {
            let b = batch.base();
            batch.vert(m.pos[k], vec2(0.05, 1.0), m.col[k], m.nrm[k].extend(0.0));
            batch.i.push(b);
        }
        i = end;
    }
}

/// Turquoise shallows and a line of surf around each island (sea decal).
fn draw_shallows(batch: &mut Batch, t: f32) {
    for isl in ISLANDS.iter() {
        let (cx, cy, r) = (isl.x as f32, isl.y as f32, isl.radius as f32);
        let segs = 72;
        for k in 0..segs {
            let a0 = k as f32 / segs as f32 * 2.0 * PI;
            let a1 = (k + 1) as f32 / segs as f32 * 2.0 * PI;
            let p = |rr: f32, a: f32| vec3(cx + rr * a.cos(), cy + rr * a.sin(), 0.0);
            let shallow = rgba(0.25, 0.75, 0.72, 0.55);
            let clear = rgba(0.20, 0.60, 0.65, 0.0);
            batch.ensure(4);
            let b = batch.base();
            for (pp, c) in [(p(r * 0.9, a0), shallow), (p(r * 1.45, a0), clear), (p(r * 1.45, a1), clear), (p(r * 0.9, a1), shallow)] {
                batch.vert(pp, Vec2::ZERO, c, Vec4::ZERO);
            }
            batch.quad_idx(b);
            let surf = 0.35 + 0.25 * (t * 1.3 + a0 * 7.0).sin();
            batch.quad(p(r * 0.97 - 4.0, a0), p(r * 0.97 + 6.0, a0), p(r * 0.97 + 6.0, a1), p(r * 0.97 - 4.0, a1), rgba(0.95, 0.98, 1.0, surf));
        }
    }
}

struct Cloud {
    puffs: Vec<(Vec3, f32)>,
}

fn build_clouds() -> Vec<Cloud> {
    let mut rng = Rng(0xC10D_5EED_1234_0042);
    let mut out = Vec::new();
    for _ in 0..70 {
        let c = vec3(rng.range(-14_000.0, 14_000.0), rng.range(-14_000.0, 14_000.0), rng.range(1500.0, 2500.0));
        let n = 6 + (rng.next() * 9.0) as usize;
        let span = rng.range(250.0, 600.0);
        let mut puffs = Vec::new();
        for _ in 0..n {
            let o = vec3(rng.range(-1.0, 1.0) * span, rng.range(-1.0, 1.0) * span * 0.7, rng.range(-0.2, 0.6) * span * 0.35);
            puffs.push((c + o, rng.range(120.0, 260.0)));
        }
        out.push(Cloud { puffs });
    }
    out
}

// ---------------------------------------------------------------------------
// Effects

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PKind {
    /// Alpha puffs: smoke, spray, flak smoke.
    Puff,
    /// Additive glows: fire, sparks, flashes.
    Glow,
}

#[derive(Clone, Copy, Debug)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    age: f32,
    life: f32,
    size: f32,
    /// Size growth per second.
    grow: f32,
    col: Color,
    kind: PKind,
    rot: f32,
    /// Velocity damping (1/s) and gravity (m/s^2, + = down).
    drag: f32,
    gravity: f32,
}

impl Particle {
    fn puff(pos: Vec3, vel: Vec3, life: f32, size: f32, grow: f32, col: Color) -> Particle {
        Particle { pos, vel, age: 0.0, life, size, grow, col, kind: PKind::Puff, rot: 0.0, drag: 0.6, gravity: 0.0 }
    }
    fn glow(pos: Vec3, vel: Vec3, life: f32, size: f32, col: Color) -> Particle {
        Particle { pos, vel, age: 0.0, life, size, grow: 0.0, col, kind: PKind::Glow, rot: 0.0, drag: 1.0, gravity: 0.0 }
    }
}

/// Wingtip vortex trail of one aircraft: recent tip positions and strength.
#[derive(Default)]
struct Trail {
    pts: std::collections::VecDeque<(Vec3, Vec3, f32)>,
    t: f32,
}

/// Wake of one ship: stern positions with their age.
#[derive(Default)]
struct Wake {
    pts: std::collections::VecDeque<(Vec3, f32)>,
    t: f32,
}

struct Popup {
    pos: Vec3,
    text: String,
    age: f32,
}

struct Toast {
    text: String,
    col: Color,
    age: f32,
}

// ---------------------------------------------------------------------------
// Front-end state

const HUD: Color = Color { r: 0.55, g: 1.0, b: 0.62, a: 1.0 };
const HUD_DIM: Color = Color { r: 0.80, g: 0.90, b: 0.82, a: 1.0 };
const WHITE: Color = Color { r: 0.96, g: 0.97, b: 0.95, a: 1.0 };
const RED: Color = Color { r: 1.0, g: 0.30, b: 0.22, a: 1.0 };
const AMBER: Color = Color { r: 1.0, g: 0.76, b: 0.25, a: 1.0 };
const SIGHT: Color = Color { r: 1.0, g: 0.55, b: 0.18, a: 1.0 };
const TRACER_P: Color = Color { r: 1.0, g: 0.85, b: 0.45, a: 1.0 };
const TRACER_E: Color = Color { r: 1.0, g: 0.45, b: 0.25, a: 1.0 };

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Title,
    Playing,
}

#[derive(Clone, Copy, PartialEq)]
enum MouseMode {
    /// Cursor grabbed, relative motion moves the aim point.
    Locked,
    /// Fallback: the cursor's offset from the screen centre deflects the aim
    /// from the nose (a virtual stick).
    Stick,
}

/// Radians of aim travel per half-screen-width of mouse motion.
const MOUSE_SENS: f32 = 0.8;
/// Furthest the aim point may lead the nose.
const AIM_MAX_OFF: f64 = 1.25;
/// Virtual stick: aim offset from the nose at full deflection.
const STICK_AIM: f64 = 0.6;
const FREE_LOOK_SENS: f32 = 2.6;
/// Player sensitivity multiplier range and step ([ / ] keys).
const SENS_MIN: f32 = 0.3;
const SENS_MAX: f32 = 2.0;
const SENS_STEP: f32 = 0.1;

/// Flight assistant for interactive play: gentler than the AI's / demo's so
/// the plane eases into a turn instead of snapping onto the mouse. All gains
/// scale with the player's sensitivity setting.
fn player_assistant(sens: f32) -> flight::Assistant {
    let k = sens as f64;
    flight::Assistant {
        max_g: (6.0 * k.sqrt()).clamp(4.0, 7.0),
        turn_gain: 2.0 * k,
        roll_gain: 1.7 * k.sqrt(),
        ..flight::Assistant::default()
    }
}
/// Throttle change per second for W/S.
const THROTTLE_RATE: f64 = 0.6;
/// Side / height offset of the demo's chase camera (radians) so the bank shows.
const DEMO_CHASE_YAW: f64 = 0.38;
const DEMO_CHASE_PITCH: f64 = 0.10;

struct SfxCue {
    sfx: Sfx,
    vol: f32,
}

struct App {
    screen: Screen,
    game: Game,
    start_wave: usize,
    paused: bool,
    demo: bool,
    scene: Option<Scene>,
    frame: u64,
    time: f32,
    title_t: f32,
    // input
    mouse_mode: MouseMode,
    released: bool,
    grabbed: bool,
    grab_settle: u32,
    grab_time: f32,
    grab_motion_seen: bool,
    /// Steering sensitivity multiplier ([ / ] keys), 1.0 = default.
    sens: f32,
    /// Mouse-aim direction (world, unit).
    aim: V3,
    throttle: f64,
    controls: Controls,
    task: PilotTask,
    // effects
    rng: Rng,
    particles: Vec<Particle>,
    trails: std::collections::HashMap<u32, Trail>,
    wakes: std::collections::HashMap<u32, Wake>,
    popups: Vec<Popup>,
    toasts: Vec<Toast>,
    emit_t: f32,
    damage_flash: f32,
    shake: f32,
    hit_marker: f32,
    death_t: f32,
    // camera
    rig: CameraRig,
    pose: Option<Pose>,
    free_held: bool,
    // sound
    sound: SoundMode,
    muted: bool,
    sfx: Vec<SfxCue>,
    warn_t: f32,
    flak_bursts: u32,
}

impl App {
    fn new(args: &Args) -> Self {
        let game = Game::new(args.level);
        let mut rig = CameraRig::new(if args.scene.is_some() { ViewMode::Chase } else { args.view });
        if let Some(z) = args.zoom {
            rig.zoom = z;
        }
        let aim = game.player.plane.fwd();
        let mut a = Self {
            screen: if args.demo { Screen::Playing } else { Screen::Title },
            start_wave: args.level,
            paused: false,
            demo: args.demo,
            scene: args.scene,
            frame: 0,
            time: 0.0,
            title_t: 0.0,
            mouse_mode: MouseMode::Locked,
            released: false,
            grabbed: false,
            grab_settle: 0,
            grab_time: 0.0,
            grab_motion_seen: false,
            sens: 1.0,
            aim,
            throttle: game.player.plane.throttle,
            controls: Controls::default(),
            task: PilotTask::Idle,
            rng: Rng(0x1234_5678_9ABC_DEF1),
            particles: Vec::new(),
            trails: Default::default(),
            wakes: Default::default(),
            popups: Vec::new(),
            toasts: Vec::new(),
            emit_t: 0.0,
            damage_flash: 0.0,
            shake: 0.0,
            hit_marker: 0.0,
            death_t: 0.0,
            rig,
            pose: None,
            free_held: false,
            sound: if !args.wants_sound() {
                SoundMode::Off
            } else if AUDIO_FAILED.load(Ordering::Relaxed) {
                SoundMode::Unavailable
            } else {
                SoundMode::On
            },
            muted: false,
            sfx: Vec::new(),
            warn_t: 0.0,
            flak_bursts: 0,
            game,
        };
        a.setup_scene();
        a
    }

    /// Screenshot aids: arrange the start of a `--scene`.
    fn setup_scene(&mut self) {
        let Some(scene) = self.scene else { return };
        let wave = match scene {
            Scene::Turn | Scene::Kill => 1,
            Scene::Flak | Scene::Bomb => 3,
        };
        if self.game.wave != wave {
            self.game = Game::new(wave);
        }
        self.game.invulnerable = true;
    }

    fn shows_muted(&self) -> bool {
        self.sound == SoundMode::Unavailable || (self.sound == SoundMode::On && self.muted)
    }

    fn cue(&mut self, sfx: Sfx, vol: f32) {
        self.sfx.push(SfxCue { sfx, vol });
    }

    /// A sound at a world position, attenuated by its distance to the player
    /// (`reach` = distance of half volume, metres).
    fn cue_at(&mut self, sfx: Sfx, pos: V3, reach: f64, vol: f32) {
        let d = (pos - self.game.player.plane.pos).norm();
        self.cue(sfx, vol * sfx::attenuation(d, reach));
    }

    fn toast(&mut self, text: String, col: Color) {
        self.toasts.push(Toast { text, col, age: 0.0 });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn reset_view(&mut self) {
        self.paused = false;
        self.particles.clear();
        self.trails.clear();
        self.wakes.clear();
        self.popups.clear();
        self.damage_flash = 0.0;
        self.shake = 0.0;
        self.death_t = 0.0;
        self.aim = self.game.player.plane.fwd();
        self.throttle = self.game.player.plane.throttle;
        self.rig.reset();
    }

    fn new_game(&mut self, wave: usize) {
        self.game = Game::new(wave);
        self.toasts.clear();
        self.reset_view();
    }

    fn wants_grab(&self) -> bool {
        self.screen == Screen::Playing
            && !self.demo
            && !self.paused
            && !self.released
            && self.mouse_mode == MouseMode::Locked
            && matches!(self.game.phase, Phase::Combat)
    }

    fn update(&mut self, dt: f32, gfx: &Gfx) {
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
                if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
                    self.screen = Screen::Playing;
                    self.released = false;
                    self.new_game(self.start_wave);
                    self.cue(Sfx::UiClick, 1.0);
                }
            }
            Screen::Playing => self.update_play(dt),
        }
        self.update_grab(dt);
        self.update_effects(dt, gfx);
        if self.screen == Screen::Playing {
            if self.demo && self.rig.mode == ViewMode::Chase {
                let (yaw, pitch) = match self.scene {
                    Some(Scene::Turn) => (0.22, 0.16),
                    Some(Scene::Flak) => (2.5, 0.12),
                    Some(Scene::Bomb) => (0.9, 0.5),
                    Some(Scene::Kill) => (0.12, 0.04),
                    None => (DEMO_CHASE_YAW, DEMO_CHASE_PITCH),
                };
                self.rig.free_yaw = yaw;
                self.rig.free_pitch = pitch;
                self.free_held = true;
            }
            let pl = &self.game.player.plane;
            self.pose = Some(self.rig.update(dt as f64, pl.pos, pl.att, self.free_held));
        }
    }

    fn update_grab(&mut self, dt: f32) {
        let want = self.wants_grab();
        if want != self.grabbed {
            set_cursor_grab(want);
            show_mouse(!want);
            self.grabbed = want;
            self.grab_settle = 2;
        }
        if self.grabbed {
            self.grab_time += dt;
            // Some systems refuse the grab (or deliver no raw motion): use the stick.
            if !self.grab_motion_seen && self.grab_time > 4.0 && is_mouse_button_down(MouseButton::Left) {
                self.mouse_mode = MouseMode::Stick;
                self.toast("未检测到鼠标锁定：已切换为虚拟摇杆模式（M 切换）".into(), AMBER);
            }
        }
        if self.mouse_mode == MouseMode::Stick && !self.demo {
            show_mouse(true);
        }
    }

    fn update_play(&mut self, dt: f32) {
        let alive = self.game.alive();
        if (is_key_pressed(KeyCode::P) || is_key_pressed(KeyCode::Escape)) && alive && matches!(self.game.phase, Phase::Combat) {
            self.paused = !self.paused;
            self.cue(Sfx::UiPause, 1.0);
        }
        if is_key_pressed(KeyCode::R) {
            self.game.restart_wave();
            self.reset_view();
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
        let wheel = mouse_wheel().1;
        if wheel != 0.0 && !self.demo {
            self.rig.zoom_by(0.88f64.powf(wheel.clamp(-5.0, 5.0) as f64));
        }
        self.free_held = !self.demo
            && self.rig.mode == ViewMode::Chase
            && (is_key_down(KeyCode::LeftAlt) || is_key_down(KeyCode::RightAlt) || is_mouse_button_down(MouseButton::Middle));
        let dsens = (is_key_pressed(KeyCode::RightBracket) || is_key_pressed(KeyCode::Equal)) as i32
            - (is_key_pressed(KeyCode::LeftBracket) || is_key_pressed(KeyCode::Minus)) as i32;
        if dsens != 0 {
            self.sens = (self.sens + dsens as f32 * SENS_STEP).clamp(SENS_MIN, SENS_MAX);
            self.sens = (self.sens * 10.0).round() / 10.0;
            self.toast(format!("转向灵敏度 {:.0}%", self.sens * 100.0), HUD);
        }
        if !self.demo {
            self.game.assistant = player_assistant(self.sens);
        }
        if is_key_pressed(KeyCode::M) {
            self.mouse_mode = if self.mouse_mode == MouseMode::Locked { MouseMode::Stick } else { MouseMode::Locked };
            self.released = false;
            self.grab_time = 0.0;
            self.grab_motion_seen = self.mouse_mode == MouseMode::Locked;
            let msg = if self.mouse_mode == MouseMode::Stick { "鼠标：虚拟摇杆模式" } else { "鼠标：锁定瞄准模式" };
            self.toast(msg.into(), HUD);
        }
        if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
            match self.game.phase {
                Phase::WaveClear { .. } => {
                    self.game.next_wave();
                    self.reset_view();
                    self.cue(Sfx::UiClick, 1.0);
                }
                Phase::Victory { .. } => {
                    self.screen = Screen::Title;
                    self.title_t = 0.0;
                    self.cue(Sfx::UiClick, 1.0);
                    return;
                }
                Phase::Dead(_) => {
                    self.game.restart_wave();
                    self.reset_view();
                    self.cue(Sfx::UiClick, 1.0);
                    return;
                }
                Phase::Combat => {}
            }
        }
        if self.released && is_mouse_button_pressed(MouseButton::Left) && !self.paused {
            self.released = false;
        }
        if self.paused {
            return;
        }

        // --- controls
        let mut c = Controls { throttle: self.throttle, ..Controls::default() };
        if self.demo {
            if alive {
                let (ac, task) = autopilot(&self.game);
                c = ac;
                self.task = task;
                // the demo pilot fires in bursts so the fight lasts long enough to watch
                let cyc = self.game.time % 1.5;
                c.fire &= cyc < 1.0 || self.scene == Some(Scene::Kill);
                self.scene_controls(&mut c);
                self.aim = c.aim;
                self.throttle = c.throttle;
            }
        } else if alive {
            self.mouse_aim();
            let key = |k: KeyCode| is_key_down(k) as i32 as f64;
            let dthr = key(KeyCode::W) - key(KeyCode::S);
            self.throttle = (self.throttle + dthr * THROTTLE_RATE * dt as f64).clamp(0.0, 1.0);
            let roll = key(KeyCode::D) - key(KeyCode::A);
            let input_live = !self.released || self.mouse_mode == MouseMode::Stick;
            c = Controls {
                aim: self.aim,
                roll: (roll != 0.0).then_some(roll),
                yaw: key(KeyCode::E) - key(KeyCode::Q),
                throttle: self.throttle,
                wep: is_key_down(KeyCode::LeftShift) || is_key_down(KeyCode::RightShift),
                fire: input_live && is_mouse_button_down(MouseButton::Left),
                bomb: (input_live && is_mouse_button_pressed(MouseButton::Right)) || is_key_pressed(KeyCode::B),
            };
        }
        self.controls = c;
        self.game.advance(dt as f64, &c);
        if let Phase::Dead(_) = self.game.phase {
            self.death_t += dt;
        }
        self.handle_events();
    }

    /// `--scene` adjustments to the autopilot's controls.
    fn scene_controls(&mut self, c: &mut Controls) {
        let Some(scene) = self.scene else { return };
        let p = &self.game.player.plane;
        match scene {
            Scene::Turn => {
                // a hard level turn to the left: aim 100 degrees off the nose
                let h = p.heading() + 100f64.to_radians();
                c.aim = flight::dir_from(h, 0.02);
                c.fire = false;
                c.bomb = false;
                c.throttle = 1.0;
            }
            Scene::Bomb => {
                // one bomb only, so the impact marker stays up for the second
                if self.game.bombs < BOMBS {
                    c.bomb = false;
                }
            }
            Scene::Flak | Scene::Kill => {}
        }
    }

    /// Mouse: move the aim point (locked) or deflect it from the nose (stick).
    fn mouse_aim(&mut self) {
        let sw = screen_width();
        let sh = screen_height();
        let fwd = self.game.player.plane.fwd();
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
                // delta = last - current: moving right gives d.x < 0
                let right = -d.x * MOUSE_SENS * self.sens;
                let up = d.y * MOUSE_SENS * self.sens * (sh / sw);
                if self.free_held {
                    let k = FREE_LOOK_SENS / (MOUSE_SENS * self.sens);
                    self.rig.free_look((right * k) as f64, (up * k) as f64);
                    return;
                }
                if right != 0.0 || up != 0.0 {
                    let a = self.aim;
                    let h = a.y.atan2(a.x) - right as f64;
                    let e = (a.z.clamp(-1.0, 1.0).asin() + up as f64).clamp(-1.45, 1.45);
                    self.aim = flight::dir_from(h, e);
                }
            }
            MouseMode::Stick => {
                let (mx, my) = mouse_position();
                let r = sw.min(sh) * 0.5;
                let mut o = vec2((mx - sw / 2.0) / r, (my - sh / 2.0) / r);
                let len = o.length();
                if len < 0.04 {
                    o = Vec2::ZERO;
                } else {
                    o = o / len * ((len - 0.04) / 0.96).min(1.0);
                }
                if self.free_held {
                    self.rig.free_look(o.x as f64 * 0.05, -o.y as f64 * 0.05);
                    return;
                }
                // deflect from the nose in the level frame (screen right = turn right)
                let p = &self.game.player.plane;
                let stick_aim = STICK_AIM * self.sens as f64;
                let h = p.heading() - o.x as f64 * stick_aim;
                let e = (p.fwd().z.clamp(-1.0, 1.0).asin() - o.y as f64 * stick_aim).clamp(-1.45, 1.45);
                self.aim = flight::dir_from(h, e);
            }
        }
        // keep the aim point within reach of the nose
        let off = flight::angle_between(self.aim, fwd);
        if off > AIM_MAX_OFF {
            self.aim = flight::lerp(fwd, self.aim, AIM_MAX_OFF / off).normalized();
        }
    }
}

/// World position of a model point on an aircraft.
fn craft_point(c: &Craft, p: Vec3) -> Vec3 {
    g(c.plane.pos) + mat_of(c.plane.att) * p
}

impl App {
    fn handle_events(&mut self) {
        let events = std::mem::take(&mut self.game.events);
        for e in events {
            match e {
                Event::BulletHit { pos, on_player } => {
                    let p = g(pos);
                    for _ in 0..5 {
                        let v = self.rng.unit() * self.rng.range(8.0, 30.0);
                        self.particles.push(Particle::glow(p, v, 0.25, 0.9, rgba(1.0, 0.75, 0.35, 1.0)));
                    }
                    if on_player {
                        self.cue(Sfx::BulletHit, 1.0);
                    } else {
                        self.hit_marker = 1.0;
                        self.cue_at(Sfx::HitTick, pos, 400.0, 0.8);
                    }
                }
                Event::Splash { pos, size } => self.splash(g(pos), size),
                Event::PlayerHit { damage } => {
                    self.damage_flash = (self.damage_flash + damage as f32 / 12.0).min(1.0);
                    self.shake = (self.shake + damage as f32 / 10.0).min(1.0);
                }
                Event::PlaneDown { kind, pos, vel, score, .. } => {
                    self.explosion(g(pos), g(vel) * 0.5, if kind == CraftKind::Bomber { 1.6 } else { 1.0 });
                    self.cue_at(Sfx::PlaneExplode, pos, 900.0, 1.0);
                    if score > 0 {
                        self.popups.push(Popup { pos: g(pos), text: format!("+{score}"), age: 0.0 });
                        let name = if kind == CraftKind::Bomber { "击落敌轰炸机" } else { "击落敌战斗机" };
                        self.toast(format!("{name}  +{score}"), AMBER);
                    }
                }
                Event::PlaneCrashed { pos } => {
                    self.explosion(g(pos) + vec3(0.0, 0.0, 3.0), Vec3::ZERO, 1.2);
                    self.cue_at(Sfx::Splash, pos, 900.0, 1.0);
                }
                Event::FlakFired { .. } => {}
                Event::FlakBurst { pos } => {
                    self.flak_bursts += 1;
                    let p = g(pos);
                    self.particles.push(Particle::glow(p, Vec3::ZERO, 0.18, 14.0, rgba(1.0, 0.7, 0.35, 1.0)));
                    for _ in 0..7 {
                        let o = self.rng.unit() * 5.0;
                        let mut q = Particle::puff(p + o, o * 2.5, self.rng.range(6.0, 9.0), 9.0, 3.0, rgba(0.08, 0.075, 0.07, 0.85));
                        q.rot = self.rng.range(0.0, 6.0);
                        q.drag = 1.5;
                        self.particles.push(q);
                    }
                    for _ in 0..6 {
                        let v = self.rng.unit() * self.rng.range(40.0, 90.0);
                        self.particles.push(Particle::glow(p, v, 0.35, 1.0, rgba(1.0, 0.6, 0.25, 1.0)));
                    }
                    let d = (pos - self.game.player.plane.pos).norm();
                    if d < 120.0 {
                        self.shake = (self.shake + (1.0 - d as f32 / 120.0) * 0.6).min(1.0);
                    }
                    self.cue_at(Sfx::FlakBurst, pos, 500.0, 1.0);
                }
                Event::BombDropped { pos } => {
                    self.cue_at(Sfx::BombRelease, pos, 200.0, 1.0);
                    self.cue_at(Sfx::BombWhistle, pos, 400.0, 0.7);
                }
                Event::BombExploded { pos, water, hit_ship } => {
                    let p = g(pos);
                    if !water || hit_ship {
                        self.explosion(p + vec3(0.0, 0.0, 4.0), Vec3::ZERO, 2.2);
                    }
                    self.splash(p, 2);
                    self.cue_at(Sfx::BombBlast, pos, 1500.0, 1.0);
                    let d = (pos - self.game.player.plane.pos).norm();
                    self.shake = (self.shake + (1.0 - (d as f32 / 600.0).min(1.0)) * 0.5).min(1.0);
                }
                Event::ShipHit { pos, .. } => {
                    let p = g(pos);
                    for _ in 0..3 {
                        let v = self.rng.unit() * 15.0 + vec3(0.0, 0.0, 10.0);
                        self.particles.push(Particle::glow(p, v, 0.3, 1.2, rgba(1.0, 0.7, 0.3, 1.0)));
                    }
                }
                Event::ShipDestroyed { kind, pos, score, .. } => {
                    self.explosion(g(pos) + vec3(0.0, 0.0, 15.0), Vec3::ZERO, 4.0);
                    self.cue_at(Sfx::ShipExplode, pos, 3000.0, 1.0);
                    self.cue_at(Sfx::ShipSinking, pos, 3000.0, 0.8);
                    self.popups.push(Popup { pos: g(pos) + vec3(0.0, 0.0, 40.0), text: format!("+{score}"), age: 0.0 });
                    let name = if kind == ShipKind::Carrier { "击沉敌航空母舰！" } else { "击沉敌驱逐舰" };
                    self.toast(format!("{name}  +{score}"), AMBER);
                }
                Event::ShipBoom { pos } => {
                    self.explosion(g(pos), Vec3::ZERO, 2.0);
                    self.cue_at(Sfx::PlaneExplode, pos, 2000.0, 0.8);
                }
                Event::CarrierLaunch { pos } => {
                    self.cue_at(Sfx::Catapult, pos, 1500.0, 1.0);
                    self.toast("敌航母弹射起飞一架战斗机".into(), AMBER);
                }
                Event::WaveStarted { wave } => {
                    let what = match wave {
                        1 => "第 1 波：拦截 4 架敌战斗机",
                        2 => "第 2 波：敌轰炸机编队来袭，3 架护航",
                        _ => "第 3 波：攻击敌航母编队！",
                    };
                    self.toast(what.into(), AMBER);
                }
                Event::WaveCleared { .. } | Event::Victory { .. } => self.cue(Sfx::Fanfare, 1.0),
                Event::Died { .. } => self.cue(Sfx::DeathSting, 1.0),
                Event::OutOfZone => self.toast("即将离开战区！请掉头".into(), RED),
            }
        }
    }

    fn explosion(&mut self, p: Vec3, v: Vec3, size: f32) {
        self.particles.push(Particle::glow(p, v, 0.35, 22.0 * size, rgba(1.0, 0.85, 0.55, 1.0)));
        for _ in 0..(10.0 * size) as usize {
            let d = self.rng.unit();
            let mut f = Particle::glow(p + d * 3.0 * size, v + d * self.rng.range(10.0, 40.0) * size, self.rng.range(0.5, 1.1), 7.0 * size, rgba(1.0, 0.5, 0.15, 1.0));
            f.grow = 6.0 * size;
            f.drag = 2.5;
            self.particles.push(f);
        }
        for _ in 0..(8.0 * size) as usize {
            let d = self.rng.unit();
            let mut s = Particle::puff(p + d * 4.0 * size, v * 0.5 + d * self.rng.range(5.0, 18.0) * size, self.rng.range(4.0, 8.0), 6.0 * size, 3.0 * size, rgba(0.10, 0.09, 0.08, 0.8));
            s.rot = self.rng.range(0.0, 6.0);
            s.drag = 1.2;
            self.particles.push(s);
        }
        for _ in 0..(12.0 * size) as usize {
            let d = self.rng.unit();
            let mut s = Particle::glow(p, v + d * self.rng.range(30.0, 90.0), self.rng.range(0.6, 1.6), 0.8, rgba(1.0, 0.65, 0.3, 1.0));
            s.gravity = 9.8;
            s.drag = 0.4;
            self.particles.push(s);
        }
    }

    fn splash(&mut self, p: Vec3, size: u8) {
        let p = vec3(p.x, p.y, 0.5);
        let (n, h, w, life) = match size {
            1 => (2, 6.0, 1.2, 1.2),
            2 => (26, 45.0, 6.0, 4.5),
            _ => (16, 25.0, 4.5, 3.5),
        };
        for k in 0..n {
            let d = self.rng.unit();
            let up = self.rng.range(0.5, 1.0) * h * if k % 3 == 0 { 1.0 } else { 0.6 };
            let v = vec3(d.x * w, d.y * w, up);
            let mut q = Particle::puff(p + vec3(d.x, d.y, 0.0) * w * 0.4, v, life * self.rng.range(0.7, 1.0), w * 0.9, w * 0.7, rgba(0.92, 0.95, 0.97, 0.9));
            q.gravity = 9.8;
            q.drag = 0.3;
            q.rot = self.rng.range(0.0, 6.0);
            self.particles.push(q);
        }
        if size >= 2 {
            for _ in 0..8 {
                let d = self.rng.unit();
                let mut q = Particle::puff(p + vec3(d.x, d.y, 0.0) * w * 2.0, vec3(d.x, d.y, 0.0) * 4.0, 7.0, w * 2.0, w * 0.8, rgba(0.85, 0.9, 0.92, 0.55));
                q.rot = self.rng.range(0.0, 6.0);
                self.particles.push(q);
            }
        }
    }

    fn update_effects(&mut self, dt: f32, gfx: &Gfx) {
        for t in &mut self.toasts {
            t.age += dt;
        }
        self.toasts.retain(|t| t.age < 4.5);
        for p in &mut self.popups {
            p.age += dt;
        }
        self.popups.retain(|p| p.age < 1.8);
        self.damage_flash *= (-dt * 3.0).exp();
        self.shake *= (-dt * 4.0).exp();
        self.hit_marker *= (-dt * 8.0).exp();
        if self.screen != Screen::Playing || self.paused {
            return;
        }
        for p in &mut self.particles {
            p.vel *= (-p.drag * dt).exp();
            p.vel.z -= p.gravity * dt;
            p.pos += p.vel * dt;
            if p.pos.z < 0.3 && p.gravity > 0.0 {
                p.pos.z = 0.3;
                p.vel = Vec3::ZERO;
                p.gravity = 0.0;
            }
            p.size += p.grow * dt;
            p.age += dt;
        }
        self.particles.retain(|p| p.age < p.life);
        if self.particles.len() > 5000 {
            let n = self.particles.len() - 5000;
            self.particles.drain(0..n);
        }

        // --- emitters at 30 Hz
        self.emit_t += dt;
        let mut emits = 0;
        while self.emit_t > 1.0 / 30.0 {
            self.emit_t -= 1.0 / 30.0;
            emits += 1;
        }
        let game = &self.game;
        let mut new: Vec<Particle> = Vec::new();
        let rng = &mut self.rng;
        for _ in 0..emits {
            for c in std::iter::once(&game.player).chain(game.enemies.iter()) {
                if c.plane.vel.norm() < 1.0 {
                    continue;
                }
                let m = gfx.model_of(c.kind);
                let falling = c.ai == Ai::Falling;
                if falling || c.smoking() {
                    let sp = m.point("smoke").unwrap_or(vec3(-1.0, 0.0, 0.0));
                    let p = craft_point(c, sp);
                    let dark = if falling { 0.05 } else { 0.18 };
                    let mut q = Particle::puff(p, g(c.plane.vel) * 0.15 + rng.unit() * 1.5, if falling { 6.0 } else { 3.5 }, 2.0, if falling { 4.0 } else { 2.5 }, rgba(dark, dark, dark * 0.95, 0.75));
                    q.rot = rng.range(0.0, 6.0);
                    q.drag = 0.8;
                    new.push(q);
                    if falling {
                        let mut f = Particle::glow(p + rng.unit() * 0.6, g(c.plane.vel) * 0.3, 0.35, 3.5, rgba(1.0, 0.55, 0.15, 1.0));
                        f.drag = 3.0;
                        new.push(f);
                    }
                }
                // wingtip vortices: visible condensation under load
                let tl = craft_point(c, m.point("wingtip_l").unwrap_or(vec3(0.0, 5.5, 0.0)));
                let tr = craft_point(c, m.point("wingtip_r").unwrap_or(vec3(0.0, -5.5, 0.0)));
                let s = ((c.plane.load as f32 - 2.6) / 3.0).clamp(0.0, 1.0);
                let trail = self.trails.entry(c.id).or_default();
                trail.pts.push_back((tl, tr, s));
                while trail.pts.len() > 18 {
                    trail.pts.pop_front();
                }
                trail.t = 0.0;
            }
            for s in &game.ships {
                let funnel = g(s.world(s.layout.funnel));
                if s.pos.z > -25.0 {
                    let mut q = Particle::puff(funnel, vec3(0.0, 0.0, 3.0) + rng.unit(), 9.0, 4.0, 2.5, rgba(0.42, 0.42, 0.42, 0.45));
                    q.rot = rng.range(0.0, 6.0);
                    q.drag = 0.2;
                    new.push(q);
                }
                let damaged = s.hp < 0.5 * s.max_hp || s.sinking.is_some();
                if damaged && s.pos.z > -30.0 {
                    let (hx, hy, hz) = s.layout.half;
                    let fires = if s.sinking.is_some() { 3 } else { 1 };
                    for k in 0..fires {
                        let x = ((k as f64 * 0.37 + s.id as f64 * 0.21 + rng.next() as f64 * 0.2).fract() - 0.5) * hx * 1.4;
                        let lp = V3::new(x, (rng.next() as f64 - 0.5) * hy, hz);
                        let p = g(s.world(lp));
                        let mut q = Particle::puff(p, vec3(2.0, 1.0, 7.0) + rng.unit() * 2.0, 10.0, 8.0, 5.0, rgba(0.06, 0.055, 0.05, 0.8));
                        q.rot = rng.range(0.0, 6.0);
                        q.drag = 0.1;
                        new.push(q);
                        let mut f = Particle::glow(p + rng.unit() * 2.0, vec3(0.0, 0.0, 6.0), 0.5, 7.0, rgba(1.0, 0.5, 0.15, 1.0));
                        f.drag = 0.5;
                        new.push(f);
                    }
                }
            }
        }
        for t in self.trails.values_mut() {
            t.t += dt;
        }
        self.trails.retain(|_, t| t.t < 0.5);
        self.particles.extend(new);
        // ship wakes: stern positions every 0.5 s
        for s in &self.game.ships {
            let w = self.wakes.entry(s.id).or_default();
            w.t += dt;
            for p in &mut w.pts {
                p.1 += dt;
            }
            if w.t > 0.5 && s.alive() {
                w.t = 0.0;
                let st = s.world(V3::new(-s.layout.half.0 * 0.9, 0.0, 0.0));
                w.pts.push_back((vec3(st.x as f32, st.y as f32, 0.0), 0.0));
            }
            while w.pts.front().is_some_and(|p| p.1 > 70.0) {
                w.pts.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod feel_tests {
    use super::player_assistant;
    use sim_demo::flight::{angle_between, deg, heading_dir, kmh, Assistant, Plane, DT, FIGHTER, G};
    use sim_demo::vec3::Vec3;

    /// 90° turn at 400 km/h: (seconds to within 2°, peak roll rate °/s, peak g).
    fn turn(a: Assistant) -> (f64, f64, f64) {
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1500.0), 0.0, kmh(400.0));
        let aim = heading_dir(deg(-90.0));
        let (mut roll_rate, mut g, mut prev_bank, mut prev_vel) = (0.0f64, 0.0f64, p.bank(), p.vel);
        for i in 0..(15.0 / DT) as usize {
            let s = a.fly(&p, aim, 1.0, false).stick;
            p.step(&s, DT);
            roll_rate = roll_rate.max(((p.bank() - prev_bank) / DT).abs().to_degrees());
            let acc = (p.vel - prev_vel) * (1.0 / DT) + Vec3::Z * G;
            g = g.max(acc.norm() / G);
            prev_bank = p.bank();
            prev_vel = p.vel;
            if angle_between(heading_dir(p.heading()), aim) < deg(2.0) {
                return (i as f64 * DT, roll_rate, g);
            }
        }
        (f64::INFINITY, roll_rate, g)
    }

    #[test]
    fn player_turn_is_gentler_than_the_ai_but_still_turns() {
        let ai = turn(Assistant { max_g: 7.0, ..Assistant::default() });
        let me = turn(player_assistant(1.0));
        let lo = turn(player_assistant(0.3));
        let hi = turn(player_assistant(2.0));
        println!("90° turn @400 km/h  (time s, peak roll °/s, peak g)\n  AI {ai:.1?}\n  player 100% {me:.1?}\n  player 30% {lo:.1?}\n  player 200% {hi:.1?}");
        assert!(me.1 < ai.1 && me.2 <= ai.2 + 0.1, "player should roll/pull less hard than the AI");
        assert!(me.0 < 8.0, "a 90° turn must still complete: {:.1} s", me.0);
        assert!(lo.0 < 15.0 && lo.1 < me.1, "30% is gentler still");
        assert!(hi.0 <= me.0, "200% is quicker");
    }
}
