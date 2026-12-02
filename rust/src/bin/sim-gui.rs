//! Interactive GUI for the N-body simulation (eframe/egui, glow renderer).
//!
//! Controls: left-drag on the canvas launches a body (slingshot), right/middle-drag pans,
//! scroll/pinch zooms around the cursor, Space plays/pauses, R resets the view.
//!
//! Headless smoke test: `sim-gui --frames 120 --screenshot out.png`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, ColorImage, FontId, Key, PointerButton, Pos2, Rect, Sense, Stroke, Vec2 as EVec2,
};
use egui_plot::{Line, Plot, PlotPoints};
use sim_demo::sim::{self, Body, World};
use sim_demo::vec2::Vec2;

const DEFAULT_DT: f64 = 0.0005;
const DEFAULT_SPEED: u32 = 20;
/// Sim-time spacing of trail samples (independent of dt and speed).
const TRAIL_DT: f64 = 0.02;
/// Energy-plot samples are taken at most this often in sim time.
const PLOT_DT: f64 = 0.02;
const PLOT_MAX_POINTS: usize = 3000;
/// Launch velocity per world unit of drag.
const SLINGSHOT_GAIN: f64 = 2.0;
const PROBE_MASS: f64 = 0.5;
/// Radius of Jupiter's orbit; the initial view fits it.
const FIT_RADIUS: f64 = 26.0;

// ---------------------------------------------------------------------------
// Command line

struct Args {
    frames: Option<u64>,
    screenshot: Option<String>,
}

const USAGE: &str = "\
Usage: sim-gui [--frames N] [--screenshot out.png]

Interactive N-body solar system (Velocity Verlet) with egui.

Options:
  --frames N           Run N frames with the simulation playing, then exit
                       (headless smoke test; trails are pre-warmed).
  --screenshot PATH    Capture the window after the last frame as PNG
                       (implies --frames 60 if --frames is not given).
  -h, --help           Print this help.

Mouse/keys: left-drag = launch body, right/middle-drag = pan,
scroll/pinch = zoom, Space = play/pause, R = reset view.";

fn parse_args() -> Args {
    let mut a = Args { frames: None, screenshot: None };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || {
            it.next().unwrap_or_else(|| {
                eprintln!("missing value for {arg}\n\n{USAGE}");
                std::process::exit(2)
            })
        };
        match arg.as_str() {
            "--frames" => {
                let v = val();
                a.frames = Some(v.parse().unwrap_or_else(|_| {
                    eprintln!("--frames expects a positive integer, got {v:?}");
                    std::process::exit(2)
                }))
            }
            "--screenshot" => a.screenshot = Some(val()),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}\n\n{USAGE}");
                std::process::exit(2)
            }
        }
    }
    if a.screenshot.is_some() && a.frames.is_none() {
        a.frames = Some(60);
    }
    a
}

// ---------------------------------------------------------------------------
// Appearance helpers

fn body_color(index: usize, name: &str) -> Color32 {
    match name {
        "Sun" => Color32::from_rgb(255, 204, 64),
        "Mercury" => Color32::from_rgb(170, 170, 170),
        "Venus" => Color32::from_rgb(236, 170, 90),
        "Earth" => Color32::from_rgb(80, 150, 255),
        "Mars" => Color32::from_rgb(230, 85, 60),
        "Jupiter" => Color32::from_rgb(214, 180, 140),
        _ => {
            const PALETTE: [Color32; 5] = [
                Color32::from_rgb(80, 230, 200),
                Color32::from_rgb(240, 110, 220),
                Color32::from_rgb(150, 230, 90),
                Color32::from_rgb(120, 200, 255),
                Color32::from_rgb(255, 150, 90),
            ];
            PALETTE[index % PALETTE.len()]
        }
    }
}

/// On-screen radius in points: logarithmic in mass, so the Sun is largest but planets stay visible.
fn body_radius(mass: f64) -> f32 {
    (2.5 + 2.0 * (1.0 + mass.max(0.0)).ln()) as f32
}

// ---------------------------------------------------------------------------
// Camera

struct Camera {
    center: Vec2, // world point at the canvas centre
    scale: f64,   // points per world unit
}

impl Camera {
    fn to_screen(&self, p: Vec2, rect: Rect) -> Pos2 {
        let c = rect.center();
        Pos2::new(
            c.x + ((p.x - self.center.x) * self.scale) as f32,
            c.y - ((p.y - self.center.y) * self.scale) as f32,
        )
    }
    fn to_world(&self, s: Pos2, rect: Rect) -> Vec2 {
        let c = rect.center();
        Vec2::new(
            self.center.x + (s.x - c.x) as f64 / self.scale,
            self.center.y - (s.y - c.y) as f64 / self.scale,
        )
    }
    fn fit(rect: Rect, radius: f64) -> Self {
        let half = 0.5 * rect.width().min(rect.height()) as f64;
        Camera { center: Vec2::default(), scale: (half / (radius * 1.12)).max(1e-3) }
    }
}

// ---------------------------------------------------------------------------
// Headless smoke-test state

struct Headless {
    frames: u64,
    screenshot: Option<String>,
    requested_at: Option<u64>,
    shot: Arc<Mutex<Option<Arc<ColorImage>>>>,
}

fn write_png(path: &str, img: &ColorImage) -> Result<(), String> {
    let (w, h) = (img.width() as u32, img.height() as u32);
    let mut data = Vec::with_capacity(img.pixels().len() * 4);
    for c in img.pixels() {
        data.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
    }
    let file = std::fs::File::create(path).map_err(|e| format!("create {path}: {e}"))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&data).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// App

struct SimApp {
    world: World,
    e0: f64,
    dt: f64,
    steps_per_frame: u32,
    playing: bool,

    trails: Vec<VecDeque<Vec2>>,
    trail_len: usize,
    last_trail_t: f64,
    show_trails: bool,
    show_labels: bool,

    energy_hist: VecDeque<[f64; 2]>,
    last_plot_t: f64,

    camera: Option<Camera>, // None = fit on next frame
    launch_start: Option<Vec2>,
    probes_launched: usize,

    // Performance counters.
    frame_counter: u64,
    perf_t0: Instant,
    perf_frames: u32,
    perf_steps: u64,
    fps: f64,
    steps_per_sec: f64,

    headless: Option<Headless>,
}

impl SimApp {
    fn new(headless: Option<Headless>) -> Self {
        let mut app = SimApp {
            world: sim::solar_system(),
            e0: 0.0,
            dt: DEFAULT_DT,
            steps_per_frame: DEFAULT_SPEED,
            playing: true,
            trails: Vec::new(),
            trail_len: 400,
            last_trail_t: 0.0,
            show_trails: true,
            show_labels: true,
            energy_hist: VecDeque::new(),
            last_plot_t: f64::NEG_INFINITY,
            camera: None,
            launch_start: None,
            probes_launched: 0,
            frame_counter: 0,
            perf_t0: Instant::now(),
            perf_frames: 0,
            perf_steps: 0,
            fps: 0.0,
            steps_per_sec: 0.0,
            headless,
        };
        app.reset_sim();
        if app.headless.is_some() {
            // Pre-warm so the smoke-test screenshot shows trails and an energy history.
            let steps = (16.0 / app.dt) as usize;
            for _ in 0..steps {
                app.physics_step();
            }
        }
        app
    }

    fn reset_sim(&mut self) {
        self.world = sim::solar_system();
        self.e0 = self.world.total_energy();
        self.trails = self.world.bodies.iter().map(|b| VecDeque::from([b.pos])).collect();
        self.last_trail_t = 0.0;
        self.energy_hist.clear();
        self.last_plot_t = f64::NEG_INFINITY;
        self.probes_launched = 0;
        self.launch_start = None;
        self.sample_energy();
    }

    fn rel_drift(&self) -> f64 {
        (self.world.total_energy() - self.e0) / self.e0
    }

    fn sample_energy(&mut self) {
        if self.world.time - self.last_plot_t < PLOT_DT {
            return;
        }
        self.last_plot_t = self.world.time;
        let drift = self.rel_drift().abs();
        if drift < 1e-15 {
            return; // at/after a (re)baseline the drift is exactly 0: log10 would spike
        }
        self.energy_hist.push_back([self.world.time, drift.log10()]);
        while self.energy_hist.len() > PLOT_MAX_POINTS {
            self.energy_hist.pop_front();
        }
    }

    fn physics_step(&mut self) {
        self.world.step(self.dt);
        self.perf_steps += 1;
        if self.world.time - self.last_trail_t >= TRAIL_DT {
            self.last_trail_t = self.world.time;
            for (trail, b) in self.trails.iter_mut().zip(&self.world.bodies) {
                trail.push_back(b.pos);
                while trail.len() > self.trail_len {
                    trail.pop_front();
                }
            }
        }
        self.sample_energy();
    }

    fn launch(&mut self, from: Vec2, to: Vec2) {
        self.probes_launched += 1;
        let body = Body {
            name: format!("Probe {}", self.probes_launched),
            mass: PROBE_MASS,
            pos: from,
            vel: (to - from) * SLINGSHOT_GAIN,
            glyph: '*',
        };
        self.trails.push(VecDeque::from([body.pos]));
        self.world.add_body(body);
        // New energy baseline: the launch adds energy by construction.
        self.e0 = self.world.total_energy();
        self.energy_hist.clear();
        self.last_plot_t = f64::NEG_INFINITY;
        self.sample_energy();
    }

    /// Predicted path of a body launched from `from` with drag end `to` (for the drag preview).
    fn predict(&self, from: Vec2, to: Vec2) -> Vec<Vec2> {
        let mut w = self.world.clone();
        w.add_body(Body { name: String::new(), mass: PROBE_MASS, pos: from, vel: (to - from) * SLINGSHOT_GAIN, glyph: '*' });
        let idx = w.bodies.len() - 1;
        let dt = self.dt.max(0.001);
        let mut pts = vec![from];
        for i in 0..3000 {
            w.step(dt);
            if i % 10 == 0 {
                pts.push(w.bodies[idx].pos);
            }
        }
        pts
    }

    fn update_perf(&mut self) {
        self.perf_frames += 1;
        let el = self.perf_t0.elapsed().as_secs_f64();
        if el >= 0.5 {
            self.fps = self.perf_frames as f64 / el;
            self.steps_per_sec = self.perf_steps as f64 / el;
            self.perf_frames = 0;
            self.perf_steps = 0;
            self.perf_t0 = Instant::now();
        }
    }

    // ---------------------------------------------------------------- panel

    fn controls_ui(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading("N-body solar system");
        ui.label(egui::RichText::new("Velocity Verlet · G = 1 · Sun mass 1000").weak());
        ui.separator();

        ui.horizontal(|ui| {
            let label = if self.playing { "Pause" } else { "Play" };
            if ui.add(egui::Button::new(label).min_size(EVec2::new(80.0, 0.0))).on_hover_text("Space").clicked() {
                self.playing = !self.playing;
            }
            if ui.add_enabled(!self.playing, egui::Button::new("Step")).on_hover_text("Advance one physics step").clicked() {
                self.physics_step();
            }
            if ui.button("Reset sim").clicked() {
                self.reset_sim();
            }
        });
        if ui.button("Reset view (R)").clicked() {
            self.camera = None;
        }

        ui.add_space(4.0);
        egui::Grid::new("sliders").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label("Speed");
            ui.add(egui::Slider::new(&mut self.steps_per_frame, 1..=500).logarithmic(true).suffix(" steps/frame"));
            ui.end_row();
            ui.label("dt");
            ui.add(
                egui::Slider::new(&mut self.dt, 1e-4..=5e-3)
                    .logarithmic(true)
                    .custom_formatter(|v, _| format!("{v:.1e}"))
                    .custom_parser(|s| s.trim().parse().ok()),
            );
            ui.end_row();
            ui.label("Trail length");
            ui.add(egui::Slider::new(&mut self.trail_len, 20..=3000).logarithmic(true).suffix(" pts"));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.show_trails, "Trails");
            ui.checkbox(&mut self.show_labels, "Labels");
        });
        for t in &mut self.trails {
            while t.len() > self.trail_len {
                t.pop_front();
            }
        }

        ui.separator();
        ui.strong("Statistics");
        let e = self.world.total_energy();
        let mono = |s: String| egui::RichText::new(s).monospace();
        egui::Grid::new("stats").num_columns(2).spacing([12.0, 3.0]).striped(true).show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                ui.label(k);
                ui.label(mono(v));
                ui.end_row();
            };
            row("Sim time", format!("{:.3}", self.world.time));
            row("FPS", format!("{:.0}", self.fps));
            row("Physics steps/s", format!("{:.0}", self.steps_per_sec));
            row("Energy E", format!("{e:.6}"));
            row("|dE/E0|", format!("{:.3e}", self.rel_drift().abs()));
            row("|momentum|", format!("{:.3e}", self.world.momentum().norm()));
            row("Bodies", format!("{}", self.world.bodies.len()));
        });

        ui.separator();
        ui.strong("Energy drift  log10|dE/E0|");
        let pts: PlotPoints = self.energy_hist.iter().copied().collect();
        Plot::new("energy_plot")
            .height(170.0)
            .allow_drag(false)
            .allow_zoom(false)
            .allow_scroll(false)
            .allow_boxed_zoom(false)
            .allow_double_click_reset(false)
            .show_x(true)
            .show_y(true)
            .x_axis_label("sim time")
            .y_axis_min_width(34.0)
            .y_axis_formatter(|mark, _| {
                let v = mark.value;
                if (v - v.round()).abs() < 1e-9 { format!("{v:.0}") } else { format!("{v:.1}") }
            })
            .show(ui, |pui| {
                pui.line(Line::new("log10|dE/E0|", pts).color(Color32::from_rgb(120, 200, 255)).width(1.5));
            });

        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "Left-drag on the canvas: launch a body\nRight/middle-drag: pan · Scroll/pinch: zoom\nSpace: play/pause · R: reset view",
            )
            .size(12.0)
            .weak(),
        );
    }

    // --------------------------------------------------------------- canvas

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = response.rect;
        painter.rect_filled(rect, 0.0, Color32::from_rgb(7, 9, 15));

        let cam = self.camera.get_or_insert_with(|| Camera::fit(rect, FIT_RADIUS));

        // Zoom around the cursor (scroll wheel / trackpad scroll / pinch / ctrl+scroll).
        if let Some(hp) = response.hover_pos() {
            let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta().y));
            let factor = zoom as f64 * (scroll as f64 * 0.002).exp();
            if (factor - 1.0).abs() > 1e-6 {
                let before = cam.to_world(hp, rect);
                cam.scale = (cam.scale * factor).clamp(0.05, 1.0e5);
                let after = cam.to_world(hp, rect);
                cam.center = cam.center + (before - after);
            }
        }
        // Pan with right or middle drag.
        if response.dragged_by(PointerButton::Secondary) || response.dragged_by(PointerButton::Middle) {
            let d = response.drag_delta();
            cam.center = cam.center + Vec2::new(-d.x as f64 / cam.scale, d.y as f64 / cam.scale);
        }

        // Slingshot with left drag.
        if response.drag_started_by(PointerButton::Primary) {
            self.launch_start = response.interact_pointer_pos().map(|p| cam.to_world(p, rect));
        }
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        let mut launch: Option<(Vec2, Vec2)> = None;
        if response.drag_stopped_by(PointerButton::Primary) {
            if let (Some(start), Some(p)) = (self.launch_start.take(), pointer) {
                launch = Some((start, cam.to_world(p, rect)));
            }
        }
        let cam = self.camera.as_ref().unwrap();

        // Trails.
        if self.show_trails {
            for (i, (trail, b)) in self.trails.iter().zip(&self.world.bodies).enumerate() {
                let n = trail.len();
                if n < 2 {
                    continue;
                }
                let col = body_color(i, &b.name);
                let pts: Vec<Pos2> =
                    trail.iter().copied().chain(std::iter::once(b.pos)).map(|p| cam.to_screen(p, rect)).collect();
                const CHUNK: usize = 12;
                let mut start = 0;
                while start + 1 < pts.len() {
                    let end = (start + CHUNK).min(pts.len() - 1);
                    let age = end as f32 / (pts.len() - 1) as f32; // 0 = oldest, 1 = newest
                    let alpha = 0.05 + 0.75 * age * age;
                    painter.line(pts[start..=end].to_vec(), Stroke::new(1.4, col.gamma_multiply(alpha)));
                    start = end;
                }
            }
        }

        // Bodies (heaviest first so small bodies stay on top).
        let mut order: Vec<usize> = (0..self.world.bodies.len()).collect();
        order.sort_by(|&a, &b| self.world.bodies[b].mass.total_cmp(&self.world.bodies[a].mass));
        for i in order {
            let b = &self.world.bodies[i];
            let p = cam.to_screen(b.pos, rect);
            if !rect.expand(40.0).contains(p) {
                continue;
            }
            let col = body_color(i, &b.name);
            let r = body_radius(b.mass);
            if b.name == "Sun" {
                painter.circle_filled(p, r * 1.9, col.gamma_multiply(0.10));
                painter.circle_filled(p, r * 1.35, col.gamma_multiply(0.18));
            }
            painter.circle_filled(p, r, col);
            if self.show_labels {
                painter.text(
                    p + EVec2::new(r + 4.0, -r - 2.0),
                    Align2::LEFT_BOTTOM,
                    &b.name,
                    FontId::proportional(13.0),
                    Color32::from_gray(210),
                );
            }
        }

        // Slingshot preview: arrow plus predicted path.
        if let (Some(start), true) = (self.launch_start, response.dragged_by(PointerButton::Primary)) {
            if let Some(p) = pointer {
                let end = cam.to_world(p, rect);
                let path = self.predict(start, end);
                let spts: Vec<Pos2> = path.iter().map(|&q| cam.to_screen(q, rect)).collect();
                painter.add(egui::Shape::dashed_line(&spts, Stroke::new(1.0, Color32::from_gray(150)), 6.0, 5.0));
                let s0 = cam.to_screen(start, rect);
                painter.circle_filled(s0, body_radius(PROBE_MASS), Color32::WHITE);
                painter.arrow(s0, p - s0, Stroke::new(2.0, Color32::from_rgb(255, 220, 90)));
                let v = (end - start) * SLINGSHOT_GAIN;
                painter.text(
                    p + EVec2::new(10.0, 10.0),
                    Align2::LEFT_TOP,
                    format!("|v| = {:.2}", v.norm()),
                    FontId::monospace(13.0),
                    Color32::from_rgb(255, 220, 90),
                );
            }
        }

        // HUD (on a translucent backing so bodies passing underneath don't hurt legibility).
        let hud_text = format!(
            "t = {:9.3}   dE/E0 = {:+.3e}   {}",
            self.world.time,
            self.rel_drift(),
            if self.playing { "running" } else { "paused" }
        );
        let text_col = Color32::from_gray(220);
        let galley = painter.layout_no_wrap(hud_text, FontId::monospace(14.0), text_col);
        let hud_pos = rect.left_top() + EVec2::new(12.0, 10.0);
        painter.rect_filled(Rect::from_min_size(hud_pos, galley.size()).expand(5.0), 4.0, Color32::from_black_alpha(160));
        painter.galley(hud_pos, galley, text_col);
        // Scale bar.
        let bar_world = nice_length(120.0 / cam.scale);
        let bar_px = (bar_world * cam.scale) as f32;
        let y = rect.bottom() - 18.0;
        let x0 = rect.left() + 16.0;
        let bar_col = Color32::from_gray(170);
        painter.line_segment([Pos2::new(x0, y), Pos2::new(x0 + bar_px, y)], Stroke::new(1.5, bar_col));
        for x in [x0, x0 + bar_px] {
            painter.line_segment([Pos2::new(x, y - 4.0), Pos2::new(x, y + 4.0)], Stroke::new(1.5, bar_col));
        }
        painter.text(
            Pos2::new(x0 + bar_px + 8.0, y),
            Align2::LEFT_CENTER,
            format!("{bar_world} units"),
            FontId::proportional(12.0),
            bar_col,
        );

        if let Some((from, to)) = launch {
            self.launch(from, to);
        }
    }

    fn headless_tick(&mut self, ctx: &egui::Context) {
        let frame = self.frame_counter;
        let Some(h) = self.headless.as_mut() else { return };
        if frame < h.frames {
            return;
        }
        match &h.screenshot {
            None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(path) => {
                if h.requested_at.is_none() {
                    let slot = h.shot.clone();
                    ctx.request_screenshot(move |img| *slot.lock().unwrap() = Some(img));
                    h.requested_at = Some(frame);
                }
                let img = h.shot.lock().unwrap().take();
                if let Some(img) = img {
                    match write_png(path, &img) {
                        Ok(()) => println!("Screenshot {}x{} written to {path}", img.width(), img.height()),
                        Err(e) => {
                            eprintln!("failed to write screenshot: {e}");
                            std::process::exit(1);
                        }
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else if frame > h.requested_at.unwrap_or(frame) + 300 {
                    eprintln!("screenshot was not delivered within 300 frames");
                    std::process::exit(1);
                }
            }
        }
    }
}

/// Round to 1, 2 or 5 times a power of ten (for the scale bar).
fn nice_length(x: f64) -> f64 {
    let p = 10f64.powf(x.log10().floor());
    let m = x / p;
    let n = if m < 1.5 {
        1.0
    } else if m < 3.5 {
        2.0
    } else if m < 7.5 {
        5.0
    } else {
        10.0
    };
    n * p
}

impl eframe::App for SimApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_counter += 1;

        // Keyboard shortcuts (ignored while a text field has focus).
        if ctx.memory(|m| m.focused().is_none()) {
            let (space, r) = ui.input(|i| (i.key_pressed(Key::Space), i.key_pressed(Key::R)));
            if space {
                self.playing = !self.playing;
            }
            if r {
                self.camera = None;
            }
        }

        if self.playing {
            for _ in 0..self.steps_per_frame {
                self.physics_step();
            }
        }
        self.update_perf();

        egui::Panel::right("controls").exact_size(330.0).resizable(false).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.controls_ui(ui));
        });
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas_ui(ui));

        self.headless_tick(&ctx);
        if self.playing || self.headless.is_some() {
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result {
    let args = parse_args();
    let headless = args.frames.map(|frames| Headless {
        frames,
        screenshot: args.screenshot.clone(),
        requested_at: None,
        shot: Arc::new(Mutex::new(None)),
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("N-body solar system")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([800.0, 500.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "sim-gui",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            Ok(Box::new(SimApp::new(headless)))
        }),
    )
}
