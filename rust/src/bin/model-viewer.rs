//! model-viewer — dev tool for the procedural models in `sim_demo::models`
//! (docs/GAME_DESIGN.md §9).
//!
//! `model-viewer --model player|enemy|bomber|carrier|destroyer [--yaw DEG] [--pitch DEG]
//!  [--dist M] [--bank DEG] [--frames N] [--screenshot out.png]`
//! Extras: `--deflect DEG` (static control-surface deflection instead of the sine
//! sweep), `--prop-disc` (show the blurred disc instead of blades), `--cull`
//! (back-face culling, to spot inverted faces), `--water` (translucent sea plane).
//!
//! Camera orbits the model origin: yaw 0 looks at the nose (camera on +X),
//! yaw 90 from the left (+Y), pitch > 0 from above. Interactive: drag to orbit,
//! wheel to zoom.

use macroquad::miniquad::{self, BlendFactor, BlendState, BlendValue, Equation};
use macroquad::prelude::*;
use sim_demo::models::{self, Model, Part};

const LIT_VS: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
attribute vec4 normal;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;
varying mediump vec2 v_uv;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    vec4 wp = Model * vec4(position, 1.0);
    gl_Position = Projection * wp;
    v_color = color0 / 255.0;
    v_normal = normal.xyz;
    v_pos = wp.xyz;
    v_uv = texcoord;
}"#;

/// Lambert sun + Blinn-Phong specular + rim, hemispherical sky/sea ambient.
/// `uv.x` = gloss (0..1).
const LIT_FS: &str = r#"#version 100
precision mediump float;

varying lowp vec4 v_color;
varying mediump vec3 v_normal;
varying mediump vec3 v_pos;
varying mediump vec2 v_uv;

uniform vec3 LightDir;
uniform vec3 CamPos;

void main() {
    vec3 n = normalize(v_normal);
    vec3 l = normalize(LightDir);
    vec3 v = normalize(CamPos - v_pos);
    float gloss = v_uv.x;
    vec3 base = v_color.rgb;
    float diff = max(dot(n, l), 0.0);
    vec3 h = normalize(l + v);
    float spec = diff > 0.0 ? pow(max(dot(n, h), 0.0), 18.0 + 110.0 * gloss) * (0.10 + 0.9 * gloss) : 0.0;
    float rim = pow(1.0 - max(dot(n, v), 0.0), 3.0);
    vec3 sky = vec3(0.52, 0.68, 0.88);
    vec3 sea = vec3(0.12, 0.22, 0.30);
    vec3 amb = mix(sea, sky, n.z * 0.5 + 0.5) * 0.6 + vec3(0.04);
    vec3 sun = vec3(1.0, 0.95, 0.86);
    vec3 col = base * (amb + sun * diff * 0.85) + sun * spec + sky * rim * (0.18 + 0.25 * diff);
    gl_FragColor = vec4(col, v_color.a);
}"#;

struct Args {
    model: String,
    yaw: f32,
    pitch: f32,
    dist: Option<f32>,
    bank: f32,
    frames: Option<u64>,
    screenshot: Option<String>,
    deflect: Option<f32>,
    prop_disc: bool,
    cull: bool,
    water: bool,
}

fn usage() -> ! {
    eprintln!(
        "usage: model-viewer --model player|enemy|bomber|carrier|destroyer [--yaw DEG] [--pitch DEG] [--dist M] \
         [--bank DEG] [--frames N] [--screenshot out.png] [--deflect DEG] [--prop-disc] [--cull] [--water]"
    );
    std::process::exit(2);
}

fn parse_args() -> Args {
    let mut a = Args {
        model: "player".into(),
        yaw: 35.0,
        pitch: 18.0,
        dist: None,
        bank: 0.0,
        frames: None,
        screenshot: None,
        deflect: None,
        prop_disc: false,
        cull: false,
        water: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| usage());
        let num = |s: String| s.parse::<f32>().unwrap_or_else(|_| usage());
        match k.as_str() {
            "--model" => a.model = val(),
            "--yaw" => a.yaw = num(val()),
            "--pitch" => a.pitch = num(val()),
            "--dist" => a.dist = Some(num(val())),
            "--bank" => a.bank = num(val()),
            "--frames" => a.frames = Some(val().parse().unwrap_or_else(|_| usage())),
            "--screenshot" => a.screenshot = Some(val()),
            "--deflect" => a.deflect = Some(num(val())),
            "--prop-disc" => a.prop_disc = true,
            "--cull" => a.cull = true,
            "--water" => a.water = true,
            "-h" | "--help" => usage(),
            _ => usage(),
        }
    }
    if a.screenshot.is_some() && a.frames.is_none() {
        a.frames = Some(30);
    }
    a
}

fn build(name: &str) -> Model {
    match name {
        "player" => models::player_fighter(),
        "enemy" => models::enemy_fighter(),
        "bomber" => models::enemy_bomber(),
        "carrier" => models::carrier(),
        "destroyer" => models::destroyer(),
        _ => usage(),
    }
}

fn window_conf() -> macroquad::conf::Conf {
    let mq = miniquad::conf::Conf {
        window_title: "model-viewer".to_owned(),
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

/// Read the back buffer (physical pixels), flip rows and save as RGB PNG.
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

/// Accumulates triangles and flushes them as macroquad meshes.
struct Batch {
    v: Vec<Vertex>,
    i: Vec<u16>,
}

impl Batch {
    fn new() -> Self {
        Batch { v: Vec::with_capacity(9000), i: Vec::with_capacity(9000) }
    }
    fn tri(&mut self, p: [Vec3; 3], n: Vec3, c: [[u8; 4]; 3], gloss: f32) {
        if self.v.len() + 3 > 8000 {
            self.flush();
        }
        let b = self.v.len() as u16;
        for k in 0..3 {
            self.v.push(Vertex { position: p[k], uv: vec2(gloss, 0.0), color: c[k], normal: n.extend(0.0) });
        }
        self.i.extend_from_slice(&[b, b + 1, b + 2]);
    }
    fn flush(&mut self) {
        if !self.v.is_empty() {
            let mesh = Mesh { vertices: std::mem::take(&mut self.v), indices: std::mem::take(&mut self.i), texture: None };
            draw_mesh(&mesh);
        }
    }
}

struct Tri {
    p: [Vec3; 3],
    n: Vec3,
    c: [[u8; 4]; 3],
    depth: f32,
}

fn v3(a: [f32; 3]) -> Vec3 {
    vec3(a[0], a[1], a[2])
}

/// Hinge angle for a part at time t.
fn part_angle(part: &Part, t: f32, deflect: Option<f32>) -> f32 {
    let n = part.name;
    let sweep = |phase: f32, amp: f32| match deflect {
        Some(d) => d.to_radians() * amp.signum(),
        None => (t * 1.6 + phase).sin() * amp.abs().to_radians(),
    };
    if n.starts_with("propeller") || n.starts_with("spinner") {
        t * 9.0
    } else if n == "aileron_l" {
        sweep(0.0, 18.0)
    } else if n == "aileron_r" {
        sweep(0.0, -18.0)
    } else if n == "elevator" {
        sweep(1.1, 20.0)
    } else if n == "rudder" {
        sweep(2.2, 22.0)
    } else if n == "radar" {
        t * 0.8
    } else if n.starts_with("aa_turret") || n.starts_with("turret") || n.starts_with("gun_turret") {
        (t * 0.5).sin() * 0.5
    } else {
        0.0
    }
}

fn world_transforms(m: &Model, root: Mat4, t: f32, deflect: Option<f32>) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = Vec::with_capacity(m.parts.len());
    for part in &m.parts {
        let mut local = Mat4::from_translation(v3(part.pivot));
        if let Some(h) = part.hinge {
            local *= Mat4::from_quat(Quat::from_axis_angle(v3(h), part_angle(part, t, deflect)));
        }
        let parent = part.parent.map(|i| out[i]).unwrap_or(root);
        out.push(parent * local);
    }
    out
}

fn draw_background() {
    let (w, h) = (screen_width(), screen_height());
    let stops: [(f32, [u8; 4]); 5] = [
        (0.0, [70, 118, 182, 255]),
        (0.52, [176, 204, 228, 255]),
        (0.56, [58, 104, 138, 255]),
        (0.75, [30, 70, 102, 255]),
        (1.0, [14, 38, 60, 255]),
    ];
    let mut verts = Vec::new();
    let mut idx: Vec<u16> = Vec::new();
    for (k, &(t, c)) in stops.iter().enumerate() {
        let y = t * h;
        verts.push(Vertex { position: vec3(0.0, y, 0.0), uv: vec2(0.0, 0.0), color: c, normal: Vec4::ZERO });
        verts.push(Vertex { position: vec3(w, y, 0.0), uv: vec2(0.0, 0.0), color: c, normal: Vec4::ZERO });
        if k > 0 {
            let b = (k as u16 - 1) * 2;
            idx.extend_from_slice(&[b, b + 1, b + 3, b, b + 3, b + 2]);
        }
    }
    draw_mesh(&Mesh { vertices: verts, indices: idx, texture: None });
}

fn main() {
    // No audio device (CI / Xvfb): macroquad's audio thread panics; keep it quiet.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let from_audio = info.location().is_some_and(|l| l.file().contains("quad-snd") || l.file().contains("quad_snd"));
        if !(from_audio && std::thread::current().name() != Some("main")) {
            default_hook(info);
        }
    }));
    let args = parse_args();
    macroquad::Window::from_config(window_conf(), run(args));
}

async fn run(args: Args) {
    let model = build(&args.model);
    let disc = models::propeller_disc(if args.model == "bomber" { 1.55 } else { 1.6 });
    println!(
        "model-viewer: {} — {} parts, {} tris, bounds radius {:.2} m",
        model.name,
        model.parts.len(),
        model.tris(),
        model.bounds_radius
    );
    for (i, part) in model.parts.iter().enumerate() {
        println!("  part {i:2} {:16} parent {:?} tris {:5} hinge {:?}", part.name, part.parent, part.tris(), part.hinge);
    }
    for (n, p) in &model.points {
        println!("  point {n:16} [{:8.2} {:8.2} {:8.2}]", p[0], p[1], p[2]);
    }

    let cull = if args.cull { miniquad::CullFace::Back } else { miniquad::CullFace::Nothing };
    let opaque = PipelineParams {
        depth_test: Comparison::LessOrEqual,
        depth_write: true,
        cull_face: cull,
        ..Default::default()
    };
    // NB: miniquad 0.4 disables the depth *test* when depth_write is false, so the
    // glass pass keeps depth writes on and relies on back-to-front sorting.
    let alpha = PipelineParams {
        depth_test: Comparison::LessOrEqual,
        depth_write: true,
        color_blend: Some(BlendState::new(
            Equation::Add,
            BlendFactor::Value(BlendValue::SourceAlpha),
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
        )),
        ..Default::default()
    };
    let uniforms =
        || vec![UniformDesc::new("LightDir", UniformType::Float3), UniformDesc::new("CamPos", UniformType::Float3)];
    let lit = load_material(
        ShaderSource::Glsl { vertex: LIT_VS, fragment: LIT_FS },
        MaterialParams { pipeline_params: opaque, uniforms: uniforms(), ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("lit shader: {e:?}"));
    let glass = load_material(
        ShaderSource::Glsl { vertex: LIT_VS, fragment: LIT_FS },
        MaterialParams { pipeline_params: alpha, uniforms: uniforms(), ..Default::default() },
    )
    .unwrap_or_else(|e| panic!("glass shader: {e:?}"));

    let mut yaw = args.yaw;
    let mut pitch = args.pitch;
    let mut dist = args.dist.unwrap_or(model.bounds_radius * 2.4);
    let mut frame: u64 = 0;
    let mut last_mouse = mouse_position();
    let mut batch = Batch::new();
    loop {
        let t = frame as f32 / 60.0;
        // interactive orbit
        if args.frames.is_none() {
            let m = mouse_position();
            if is_mouse_button_down(MouseButton::Left) {
                yaw -= (m.0 - last_mouse.0) * 0.3;
                pitch = (pitch + (m.1 - last_mouse.1) * 0.3).clamp(-89.0, 89.0);
            }
            last_mouse = m;
            let wheel = mouse_wheel().1;
            if wheel != 0.0 {
                dist *= if wheel > 0.0 { 0.9 } else { 1.1 };
            }
        }

        clear_background(Color::new(0.4, 0.6, 0.8, 1.0));
        set_default_camera();
        draw_background();

        let (yr, pr) = (yaw.to_radians(), pitch.to_radians());
        let eye = vec3(pr.cos() * yr.cos(), pr.cos() * yr.sin(), pr.sin()) * dist;
        let fwd = (-eye).normalize();
        let right = fwd.cross(Vec3::Z).normalize_or(Vec3::Y);
        let up = right.cross(fwd);
        let cam = Camera3D {
            position: eye,
            target: Vec3::ZERO,
            up,
            fovy: 32f32.to_radians(),
            z_near: (dist * 0.02).max(0.05),
            z_far: dist * 6.0 + model.bounds_radius * 4.0,
            ..Default::default()
        };
        set_camera(&cam);
        // sun from the upper left of the screen, a little behind the camera
        let light = (-right * 0.5 + up * 0.5 - fwd * 0.7).normalize();
        for mat in [&lit, &glass] {
            mat.set_uniform("LightDir", light);
            mat.set_uniform("CamPos", eye);
        }

        let root = Mat4::from_rotation_x(args.bank.to_radians());
        let xf = world_transforms(&model, root, t, args.deflect);
        let mut translucent: Vec<Tri> = Vec::new();
        gl_use_material(&lit);
        for (pi, part) in model.parts.iter().enumerate() {
            let is_prop = part.name.starts_with("propeller");
            if args.prop_disc && is_prop {
                continue;
            }
            let m = xf[pi];
            for tri in part.indices.chunks_exact(3) {
                let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                let p = ids.map(|i| m.transform_point3(v3(part.positions[i])));
                let n = m.transform_vector3(v3(part.normals[ids[0]])).normalize_or_zero();
                let c = ids.map(|i| part.colors[i]);
                if c.iter().any(|c| c[3] < 255) {
                    let ctr = (p[0] + p[1] + p[2]) / 3.0;
                    translucent.push(Tri { p, n, c, depth: (ctr - eye).length() });
                } else {
                    batch.tri(p, n, c, if is_prop { 0.6 } else { 0.3 });
                }
            }
        }
        batch.flush();
        if args.prop_disc {
            for (pi, part) in model.parts.iter().enumerate() {
                if !part.name.starts_with("propeller") {
                    continue;
                }
                let m = xf[pi] * Mat4::from_translation(vec3(0.12, 0.0, 0.0));
                for tri in disc.indices.chunks_exact(3) {
                    let ids = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
                    let p = ids.map(|i| m.transform_point3(v3(disc.positions[i])));
                    let n = m.transform_vector3(v3(disc.normals[ids[0]])).normalize_or_zero();
                    let ctr = (p[0] + p[1] + p[2]) / 3.0;
                    translucent.push(Tri { p, n, c: ids.map(|i| disc.colors[i]), depth: (ctr - eye).length() });
                }
            }
        }
        if args.water {
            let s = model.bounds_radius * 3.0;
            let c = [[40, 90, 120, 150]; 3];
            let q = [vec3(-s, -s, 0.0), vec3(s, -s, 0.0), vec3(s, s, 0.0), vec3(-s, s, 0.0)];
            for (a, b, cc) in [(0, 1, 2), (0, 2, 3)] {
                translucent.push(Tri { p: [q[a], q[b], q[cc]], n: Vec3::Z, c, depth: dist * 3.0 });
            }
        }
        translucent.sort_by(|a, b| b.depth.partial_cmp(&a.depth).unwrap_or(std::cmp::Ordering::Equal));
        gl_use_material(&glass);
        for tri in &translucent {
            batch.tri(tri.p, tri.n, tri.c, 1.0);
        }
        batch.flush();
        gl_use_default_material();
        set_default_camera();
        if args.frames.is_none() {
            draw_text(format!("{}  {} tris   drag: orbit  wheel: zoom", model.name, model.tris()).as_str(), 12.0, 24.0, 22.0, WHITE);
        }

        frame += 1;
        if let Some(n) = args.frames {
            if frame >= n {
                if let Some(path) = &args.screenshot {
                    match save_screenshot(path) {
                        Ok((w, h)) => println!("model-viewer: screenshot {path} ({w}x{h})"),
                        Err(e) => {
                            eprintln!("model-viewer: failed to write screenshot: {e}");
                            std::process::exit(1);
                        }
                    }
                }
                std::process::exit(0);
            }
        }
        next_frame().await;
    }
}
