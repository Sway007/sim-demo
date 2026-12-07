//! Procedural sound effects for the `orbit-game` front end ("Orbit Hunter").
//!
//! Every sound is synthesised in code at start-up (no audio files): pure,
//! deterministic functions (fixed seeds) return 16-bit mono PCM at 44.1 kHz,
//! and [`wav_bytes`] wraps it in an in-memory WAV file for the audio backend.
//!
//! The building blocks are sines with exact phase (loops hold a whole number of
//! cycles so they repeat without a seam), white noise through gentle one-pole
//! and state-variable filters (filtered "circularly" for loops), short
//! attack / exponential decay envelopes and a soft `tanh` limiter. The game
//! side has no pitch control (the mixer only plays and sets volumes), so the
//! engine and laser loops come in a low and a high variant that are
//! cross-faded ([`crossfade`]).
//!
//! Also here: the small mixing helpers the game uses (distance attenuation,
//! voice limiting, smoothing), so they can be unit tested.

use std::f32::consts::{PI, TAU};

/// Sample rate of every sound (the rate the backend mixes at, so no resampling).
pub const RATE: u32 = 44_100;
const SR: f32 = RATE as f32;
/// Peak level every sound is normalised to (-1 dBFS); mix levels are applied
/// at playback ([`Sfx::volume`]).
pub const PEAK: f32 = 0.89;

/// All sound effects. Loops: `LaserLo/Hi`, `EngineLo/Hi`, `Alarm`, `Ambient`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sfx {
    /// Laser hum while firing, cool barrel (loop).
    LaserLo,
    /// Laser hum, hot barrel: a little higher and buzzier (loop).
    LaserHi,
    /// Main engine at low thrust (loop).
    EngineLo,
    /// Main engine at full thrust (loop).
    EngineHi,
    /// Low-hull alarm, two beeps per 0.8 s (loop).
    Alarm,
    /// Quiet ambient space pad (loop).
    Ambient,
    /// Laser onset transient.
    LaserZap,
    /// Laser overheat warning.
    Overheat,
    /// Laser cool-down hiss (lasts the 2 s overheat lock-out).
    CoolHiss,
    /// Torpedo launch: thump + whoosh.
    TorpedoLaunch,
    /// Torpedo detonation: deep boom.
    TorpedoBoom,
    /// Drone destroyed.
    ExplosionSmall,
    /// Gunship destroyed / the player's ship blown up.
    ExplosionBig,
    /// Debris crackle after a kill.
    Crackle,
    /// Enemy plasma bolt fired ("distant pew").
    Bolt,
    /// Bolt absorbed by the shield: electric zap.
    ShieldHit,
    /// Bolt hit the hull: metallic clang.
    HullHit,
    /// Short RCS thruster puff.
    RcsPuff,
    /// Pick-up chimes (one per kind).
    PickupHull,
    PickupTorpedoes,
    PickupFuel,
    /// Wave cleared: short arpeggio.
    Fanfare,
    /// Death sting.
    DeathSting,
    /// Impact / deep-space warning beep.
    WarnBeep,
    /// UI click (Enter, toggles).
    UiClick,
    /// Pause / resume click.
    UiPause,
}

impl Sfx {
    pub const ALL: [Sfx; 26] = [
        Sfx::LaserLo,
        Sfx::LaserHi,
        Sfx::EngineLo,
        Sfx::EngineHi,
        Sfx::Alarm,
        Sfx::Ambient,
        Sfx::LaserZap,
        Sfx::Overheat,
        Sfx::CoolHiss,
        Sfx::TorpedoLaunch,
        Sfx::TorpedoBoom,
        Sfx::ExplosionSmall,
        Sfx::ExplosionBig,
        Sfx::Crackle,
        Sfx::Bolt,
        Sfx::ShieldHit,
        Sfx::HullHit,
        Sfx::RcsPuff,
        Sfx::PickupHull,
        Sfx::PickupTorpedoes,
        Sfx::PickupFuel,
        Sfx::Fanfare,
        Sfx::DeathSting,
        Sfx::WarnBeep,
        Sfx::UiClick,
        Sfx::UiPause,
    ];

    /// Position in [`Sfx::ALL`].
    pub fn index(self) -> usize {
        self as usize
    }

    /// File-name friendly name.
    pub fn name(self) -> &'static str {
        match self {
            Sfx::LaserLo => "laser-lo",
            Sfx::LaserHi => "laser-hi",
            Sfx::EngineLo => "engine-lo",
            Sfx::EngineHi => "engine-hi",
            Sfx::Alarm => "alarm",
            Sfx::Ambient => "ambient",
            Sfx::LaserZap => "laser-zap",
            Sfx::Overheat => "overheat",
            Sfx::CoolHiss => "cool-hiss",
            Sfx::TorpedoLaunch => "torpedo-launch",
            Sfx::TorpedoBoom => "torpedo-boom",
            Sfx::ExplosionSmall => "explosion-small",
            Sfx::ExplosionBig => "explosion-big",
            Sfx::Crackle => "crackle",
            Sfx::Bolt => "bolt",
            Sfx::ShieldHit => "shield-hit",
            Sfx::HullHit => "hull-hit",
            Sfx::RcsPuff => "rcs-puff",
            Sfx::PickupHull => "pickup-hull",
            Sfx::PickupTorpedoes => "pickup-torpedoes",
            Sfx::PickupFuel => "pickup-fuel",
            Sfx::Fanfare => "fanfare",
            Sfx::DeathSting => "death-sting",
            Sfx::WarnBeep => "warn-beep",
            Sfx::UiClick => "ui-click",
            Sfx::UiPause => "ui-pause",
        }
    }

    pub fn looped(self) -> bool {
        matches!(self, Sfx::LaserLo | Sfx::LaserHi | Sfx::EngineLo | Sfx::EngineHi | Sfx::Alarm | Sfx::Ambient)
    }

    /// Length in samples.
    pub fn sample_count(self) -> usize {
        (self.duration() * SR).round() as usize
    }

    /// Length in seconds (loops: one period).
    pub fn duration(self) -> f32 {
        match self {
            Sfx::LaserLo | Sfx::LaserHi => 1.0,
            Sfx::EngineLo | Sfx::EngineHi => 2.0,
            Sfx::Alarm => 0.8,
            Sfx::Ambient => 8.0,
            Sfx::LaserZap => 0.14,
            Sfx::Overheat => 0.62,
            Sfx::CoolHiss => 2.2,
            Sfx::TorpedoLaunch => 0.9,
            Sfx::TorpedoBoom => 2.2,
            Sfx::ExplosionSmall => 1.5,
            Sfx::ExplosionBig => 3.2,
            Sfx::Crackle => 1.3,
            Sfx::Bolt => 0.28,
            Sfx::ShieldHit => 0.4,
            Sfx::HullHit => 0.9,
            Sfx::RcsPuff => 0.18,
            Sfx::PickupHull => 0.8,
            Sfx::PickupTorpedoes => 0.8,
            Sfx::PickupFuel => 0.8,
            Sfx::Fanfare => 1.7,
            Sfx::DeathSting => 2.6,
            Sfx::WarnBeep => 0.32,
            Sfx::UiClick => 0.07,
            Sfx::UiPause => 0.16,
        }
    }

    /// Mix level (0..1) before the game's master volume.
    pub fn volume(self) -> f32 {
        match self {
            Sfx::LaserLo | Sfx::LaserHi => 0.22,
            Sfx::EngineLo | Sfx::EngineHi => 0.36,
            Sfx::Alarm => 0.22,
            Sfx::Ambient => 0.10,
            Sfx::LaserZap => 0.28,
            Sfx::Overheat => 0.42,
            Sfx::CoolHiss => 0.18,
            Sfx::TorpedoLaunch => 0.6,
            Sfx::TorpedoBoom => 0.75,
            Sfx::ExplosionSmall => 0.65,
            Sfx::ExplosionBig => 0.85,
            Sfx::Crackle => 0.25,
            Sfx::Bolt => 0.32,
            Sfx::ShieldHit => 0.45,
            Sfx::HullHit => 0.55,
            Sfx::RcsPuff => 0.16,
            Sfx::PickupHull | Sfx::PickupTorpedoes | Sfx::PickupFuel => 0.42,
            Sfx::Fanfare => 0.42,
            Sfx::DeathSting => 0.55,
            Sfx::WarnBeep => 0.2,
            Sfx::UiClick | Sfx::UiPause => 0.32,
        }
    }

    /// Sounds that share one voice limit (all explosions together).
    pub fn voice_group(self) -> Sfx {
        match self {
            Sfx::TorpedoBoom | Sfx::ExplosionSmall | Sfx::ExplosionBig => Sfx::TorpedoBoom,
            Sfx::PickupHull | Sfx::PickupTorpedoes | Sfx::PickupFuel => Sfx::PickupHull,
            Sfx::ShieldHit | Sfx::HullHit => Sfx::ShieldHit,
            other => other,
        }
    }

    /// Maximum simultaneous instances of the sound's voice group.
    pub fn max_voices(self) -> usize {
        match self.voice_group() {
            Sfx::TorpedoBoom => 4,
            Sfx::Bolt => 4,
            Sfx::Crackle | Sfx::ShieldHit | Sfx::RcsPuff | Sfx::PickupHull => 2,
            _ => 1,
        }
    }

    /// Synthesise the sound (deterministic).
    pub fn synth(self) -> Vec<i16> {
        let seed = 0x000B_17A1_u64 ^ (self.index() as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rng = Rng(seed);
        let n = self.sample_count();
        let buf = match self {
            Sfx::LaserLo => laser(180, &mut rng),
            Sfx::LaserHi => laser(214, &mut rng),
            Sfx::EngineLo => engine(55.0, 170.0, 330.0, 1100.0, &mut rng),
            Sfx::EngineHi => engine(73.0, 260.0, 560.0, 1500.0, &mut rng),
            Sfx::Alarm => alarm(n),
            Sfx::Ambient => ambient(&mut rng),
            Sfx::LaserZap => laser_zap(n, &mut rng),
            Sfx::Overheat => overheat(n, &mut rng),
            Sfx::CoolHiss => cool_hiss(n, &mut rng),
            Sfx::TorpedoLaunch => torpedo_launch(n, &mut rng),
            Sfx::TorpedoBoom => torpedo_boom(n, &mut rng),
            Sfx::ExplosionSmall => explosion_small(n, &mut rng),
            Sfx::ExplosionBig => explosion_big(n, &mut rng),
            Sfx::Crackle => crackle(n, &mut rng, 1.0),
            Sfx::Bolt => bolt(n, &mut rng),
            Sfx::ShieldHit => shield_hit(n, &mut rng),
            Sfx::HullHit => hull_hit(n, &mut rng),
            Sfx::RcsPuff => rcs_puff(n, &mut rng),
            Sfx::PickupHull => chimes(n, &[(0.0, 1046.5), (0.07, 1318.5), (0.14, 1568.0)]),
            Sfx::PickupTorpedoes => chimes(n, &[(0.0, 784.0), (0.09, 1174.7)]),
            Sfx::PickupFuel => chimes(n, &[(0.0, 880.0), (0.045, 1108.7), (0.09, 1318.5), (0.135, 1760.0)]),
            Sfx::Fanfare => fanfare(n),
            Sfx::DeathSting => death_sting(n),
            Sfx::WarnBeep => beeps(n, &[(0.0, 0.11, 1318.5), (0.15, 0.11, 988.0)]),
            Sfx::UiClick => ui_click(n, &[(0.0, 1900.0)], &mut rng),
            Sfx::UiPause => ui_click(n, &[(0.0, 1500.0), (0.07, 1000.0)], &mut rng),
        };
        debug_assert_eq!(buf.len(), n, "{}", self.name());
        if self.looped() {
            finish_loop(buf)
        } else {
            finish_oneshot(buf)
        }
    }

    /// The sound as an in-memory WAV file.
    pub fn wav(self) -> Vec<u8> {
        wav_bytes(&self.synth())
    }
}

// ---------------------------------------------------------------------------
// WAV and statistics

/// Wrap 16-bit mono PCM at [`RATE`] in a canonical 44-byte-header WAV file.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVE");
    w.extend_from_slice(b"fmt ");
    w.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    w.extend_from_slice(&2u16.to_le_bytes()); // block align
    w.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// (duration s, peak dBFS, RMS dBFS) of a sound.
pub fn stats(samples: &[i16]) -> (f32, f32, f32) {
    let peak = samples.iter().map(|&s| (s as f32).abs()).fold(0.0, f32::max) / 32768.0;
    let rms = (samples.iter().map(|&s| (s as f64 / 32768.0).powi(2)).sum::<f64>() / samples.len().max(1) as f64).sqrt() as f32;
    let db = |x: f32| 20.0 * x.max(1e-9).log10();
    (samples.len() as f32 / SR, db(peak), db(rms))
}

// ---------------------------------------------------------------------------
// Mixing helpers for the game

/// Gain for a sound `dist` units away; `reach` is the distance of half gain.
pub fn attenuation(dist: f64, reach: f64) -> f32 {
    (reach / (reach + dist.max(0.0))) as f32
}

/// Equal-power cross-fade weights (low, high) for `x` in 0..1.
pub fn crossfade(x: f32) -> (f32, f32) {
    let a = x.clamp(0.0, 1.0) * PI * 0.5;
    (a.cos(), a.sin())
}

/// Exponential approach of `current` to `target` with time constant `tau` (s).
pub fn smooth(current: f32, target: f32, dt: f32, tau: f32) -> f32 {
    current + (target - current) * (1.0 - (-dt / tau.max(1e-4)).exp())
}

/// Book-keeping of the one-shot instances still playing (the mixer reports
/// nothing back, so the end times are tracked here).
#[derive(Clone, Debug, Default)]
pub struct Voices {
    ends: Vec<f64>,
}

impl Voices {
    /// Instances still playing at `now`.
    pub fn active(&mut self, now: f64) -> usize {
        self.ends.retain(|&e| e > now);
        self.ends.len()
    }

    /// Start an instance of length `dur` if fewer than `cap` play; returns how
    /// many were already playing (for ducking), or `None` when the cap is hit.
    pub fn start(&mut self, now: f64, dur: f64, cap: usize) -> Option<usize> {
        let n = self.active(now);
        if n >= cap {
            return None;
        }
        self.ends.push(now + dur);
        Some(n)
    }
}

// ---------------------------------------------------------------------------
// Synthesis primitives

/// xorshift64* noise source (deterministic).
struct Rng(u64);

impl Rng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
    /// Uniform in [0, 1).
    fn unit(&mut self) -> f32 {
        self.next_u32() as f32 / 4_294_967_296.0
    }
    /// Uniform white noise in [-1, 1).
    fn white(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
    fn noise(&mut self, n: usize) -> Vec<f32> {
        (0..n).map(|_| self.white()).collect()
    }
}

/// One-pole low-pass (6 dB/oct): gentle, never resonant.
#[derive(Default)]
struct Lp(f32);

impl Lp {
    fn run(&mut self, x: f32, fc: f32) -> f32 {
        let a = 1.0 - (-TAU * fc / SR).exp();
        self.0 += a * (x - self.0);
        self.0
    }
}

/// Topology-preserving state-variable filter (Zavalishin); stable under
/// modulation. `run` returns (low-pass, unity-peak band-pass, high-pass).
#[derive(Default)]
struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    fn run(&mut self, x: f32, fc: f32, q: f32) -> (f32, f32, f32) {
        let g = (PI * fc.clamp(10.0, SR * 0.45) / SR).tan();
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, k * v1, x - k * v1 - v2)
    }
}

/// Time of sample `i` in seconds.
fn t_of(i: usize) -> f32 {
    i as f32 / SR
}

/// Attack (linear-ish ramp of `a` s) then exponential decay with time constant `tau`.
fn ad(t: f32, a: f32, tau: f32) -> f32 {
    if t < 0.0 {
        0.0
    } else if t < a {
        let x = t / a;
        x * x * (3.0 - 2.0 * x)
    } else {
        (-(t - a) / tau).exp()
    }
}

/// Sine holding exactly `cycles` periods over a loop of `len` samples
/// (integer phase arithmetic: no drift, seamless repeat).
fn lsin(cycles: u64, i: usize, len: usize) -> f32 {
    let ph = (cycles * i as u64) % len as u64;
    (TAU as f64 * ph as f64 / len as f64).sin() as f32
}

/// Phase (radians, wrapped) of the same loop-exact oscillator.
fn lphase(cycles: u64, i: usize, len: usize) -> f32 {
    let ph = (cycles * i as u64) % len as u64;
    (TAU as f64 * ph as f64 / len as f64) as f32
}

/// Run a (possibly time-varying, `len`-periodic) filter over a loop twice and
/// keep the second pass, so the output wraps around without a seam.
fn circular(input: &[f32], mut f: impl FnMut(usize, f32) -> f32) -> Vec<f32> {
    for (i, &x) in input.iter().enumerate() {
        f(i, x);
    }
    input.iter().enumerate().map(|(i, &x)| f(i, x)).collect()
}

/// Scale so the peak is 1 (silence stays silence).
fn norm(mut v: Vec<f32>) -> Vec<f32> {
    let m = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    if m > 0.0 {
        v.iter_mut().for_each(|x| *x /= m);
    }
    v
}

/// Oscillator with a time-varying frequency (phase accumulator).
#[derive(Default)]
struct Osc(f32);

impl Osc {
    fn step(&mut self, f: f32) -> f32 {
        let p = self.0;
        self.0 = (self.0 + TAU * f / SR) % TAU;
        p
    }
}

/// Soft saturation normalised to keep unity at 1.
fn soft(x: f32, drive: f32) -> f32 {
    (x * drive).tanh() / drive.tanh()
}

/// Remove DC (one-pole high-pass ~15 Hz), fade the last 8 ms, normalise, quantise.
fn finish_oneshot(mut v: Vec<f32>) -> Vec<i16> {
    let mut lp = Lp::default();
    for x in v.iter_mut() {
        let l = lp.run(*x, 15.0);
        *x -= l;
    }
    let n = v.len();
    let fade = ((0.008 * SR) as usize).min(n);
    for k in 0..fade {
        let g = 0.5 - 0.5 * (PI * k as f32 / fade as f32).cos();
        v[n - 1 - k] *= g;
    }
    let fin = ((0.0008 * SR) as usize).min(n);
    for (k, x) in v.iter_mut().take(fin).enumerate() {
        *x *= k as f32 / fin as f32;
    }
    quantise(v)
}

/// Remove DC (mean) and normalise; no fades, the loop must stay seamless.
fn finish_loop(mut v: Vec<f32>) -> Vec<i16> {
    let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    quantise(v)
}

fn quantise(v: Vec<f32>) -> Vec<i16> {
    let v = norm(v);
    v.iter().map(|x| (x * PEAK * 32767.0).round().clamp(-32767.0, 32767.0) as i16).collect()
}

// ---------------------------------------------------------------------------
// The sounds

/// Laser hum: soft saw-like harmonic stack on `f0` Hz (1 s loop: integer Hz are
/// loop-exact) with a slight vibrato, a 30 Hz "zap" flutter, a chorus partial
/// beating at 1 Hz and band-passed sizzle.
fn laser(f0: u64, rng: &mut Rng) -> Vec<f32> {
    let len = RATE as usize;
    let noise = rng.noise(len);
    let (mut bp, mut lp) = (Svf::default(), Lp::default());
    let sizzle = norm(circular(&noise, |_, x| lp.run(bp.run(x, 3200.0, 0.9).1, 6500.0)));
    (0..len)
        .map(|i| {
            let vib = 0.25 * lsin(7, i, len);
            let mut s = 0.0;
            for n in 1..=7u64 {
                s += (lphase(n * f0, i, len) + n as f32 * vib * 0.15).sin() / (n as f32).powf(1.5);
            }
            s += 0.22 * lsin(3 * f0 + 1, i, len);
            let flutter = 1.0 - 0.28 * (0.5 + 0.5 * lsin(30, i, len));
            let fizz = 0.16 * sizzle[i] * (0.6 + 0.4 * lsin(60, i, len));
            (s * 0.55 + fizz) * flutter
        })
        .collect()
}

/// Main engine: low-passed rumble and a band-passed roar (both noise, filtered
/// circularly), combustion flutter, low harmonic tones and a faint turbine
/// whine. 2 s loop: frequencies are multiples of 0.5 Hz.
fn engine(f0: f32, rumble_fc: f32, roar_fc: f32, whine: f32, rng: &mut Rng) -> Vec<f32> {
    let len = 2 * RATE as usize;
    let cyc = |hz: f32| (hz * 2.0).round() as u64;
    let noise = rng.noise(len);
    let (mut l1, mut l2) = (Lp::default(), Lp::default());
    let rumble = norm(circular(&noise, |_, x| l2.run(l1.run(x, rumble_fc), rumble_fc)));
    let mut bp = Svf::default();
    let roar = norm(circular(&noise, |_, x| bp.run(x, roar_fc, 0.9).1));
    (0..len)
        .map(|i| {
            let flutter = 1.0 + 0.15 * lsin(22, i, len) + 0.08 * lsin(14, i, len);
            let tones = lsin(cyc(f0), i, len) + 0.5 * lsin(cyc(2.0 * f0), i, len) + 0.25 * lsin(cyc(3.0 * f0), i, len);
            let wh = lsin(cyc(whine), i, len) + lsin(cyc(whine) + 1, i, len);
            0.5 * rumble[i] * flutter + 0.45 * roar[i] * flutter + 0.2 * tones + 0.025 * wh
        })
        .collect()
}

/// Soft square-ish tone (odd harmonics, rolled off).
fn soft_square(ph: f32) -> f32 {
    ph.sin() + 0.2 * (3.0 * ph).sin() + 0.06 * (5.0 * ph).sin()
}

/// Gate with a short attack and release for a note from `t0` lasting `dur`.
fn gate(t: f32, t0: f32, dur: f32, att: f32, rel: f32) -> f32 {
    let x = t - t0;
    if x < 0.0 || x > dur {
        return 0.0;
    }
    let a = (x / att).min(1.0);
    let r = ((dur - x) / rel).min(1.0);
    let s = a.min(r);
    s * s * (3.0 - 2.0 * s)
}

/// Beeps: (start s, length s, frequency Hz).
fn beeps(n: usize, notes: &[(f32, f32, f32)]) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = t_of(i);
            notes.iter().map(|&(t0, d, f)| soft_square(TAU * f * (t - t0)) * gate(t, t0, d, 0.004, 0.03)).sum()
        })
        .collect()
}

/// Low-hull alarm: two beeps then silence (the seam lies in the silence).
fn alarm(n: usize) -> Vec<f32> {
    beeps(n, &[(0.0, 0.11, 1046.5), (0.17, 0.11, 880.0)])
}

/// Ambient pad: a slowly breathing A-major-ish chord of detuned sine pairs
/// plus wind (noise through a slowly swept low-pass). 8 s loop: frequencies
/// are multiples of 1/8 Hz, all LFOs whole cycles per loop.
fn ambient(rng: &mut Rng) -> Vec<f32> {
    let len = 8 * RATE as usize;
    // (cycles per 8 s, weight, lfo cycles, lfo phase in samples)
    let voices: [(u64, f32, u64, usize); 5] = [(440, 1.0, 1, 0), (660, 0.7, 2, 50_000), (880, 0.55, 1, 170_000), (1109, 0.35, 3, 90_000), (1318, 0.3, 2, 230_000)];
    let noise = rng.noise(len);
    let mut svf = Svf::default();
    let wind = norm(circular(&noise, |i, x| svf.run(x, 260.0 + 340.0 * (0.5 + 0.5 * lsin(1, i, len)), 0.7).0));
    (0..len)
        .map(|i| {
            let mut s = 0.0;
            for &(c, w, lc, lp) in &voices {
                let lfo = 0.6 + 0.4 * lsin(lc, (i + lp) % len, len);
                s += w * lfo * (lsin(c, i, len) + lsin(c + 1, i, len) + 0.2 * lsin(2 * c, i, len));
            }
            0.12 * s + 0.35 * wind[i] * (0.7 + 0.3 * lsin(2, i, len))
        })
        .collect()
}

fn laser_zap(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut osc = Osc::default();
    let mut lp = Lp::default();
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let ph = osc.step(700.0 + 2600.0 * (-t / 0.025).exp());
            let tone = (ph.sin() + 0.3 * (2.0 * ph).sin()) * ad(t, 0.002, 0.04);
            let x = rng.white();
            let hiss = (x - lp.run(x, 3000.0)) * ad(t, 0.001, 0.012) * 0.35;
            tone + hiss
        })
        .collect()
}

/// Overheat: three descending warning tones and a sizzle burst.
fn overheat(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut bp = Svf::default();
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let mut s = 0.0;
            for (k, f) in [1175.0f32, 932.0, 740.0].iter().enumerate() {
                let t0 = k as f32 * 0.15;
                let ph = TAU * f * (t - t0) + 0.15 * (TAU * 9.0 * t).sin();
                s += (ph.sin() + (3.0 * ph).sin() / 9.0) * gate(t, t0, 0.12, 0.004, 0.035);
            }
            s + 0.3 * bp.run(rng.white(), 4200.0, 1.2).1 * ad(t, 0.004, 0.15)
        })
        .collect()
}

/// Cool-down hiss: steam-like band-limited noise, slow swell and fade.
fn cool_hiss(n: usize, rng: &mut Rng) -> Vec<f32> {
    let (mut hp, mut l1, mut l2) = (Svf::default(), Lp::default(), Lp::default());
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let x = l2.run(l1.run(hp.run(rng.white(), 1100.0, 0.7).2, 4500.0), 4500.0);
            let env = ad(t, 0.25, 0.75) * (1.0 + 0.15 * (TAU * 3.0 * t).sin());
            x * env
        })
        .collect()
}

/// Torpedo launch: a low "thump" (sine falling to 48 Hz), a click and a
/// band-passed whoosh whose centre rises and falls.
fn torpedo_launch(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut osc = Osc::default();
    let (mut lp, mut bp) = (Lp::default(), Svf::default());
    let v = (0..n)
        .map(|i| {
            let t = t_of(i);
            let thump = osc.step(48.0 + 120.0 * (-t / 0.035).exp()).sin() * ad(t, 0.002, 0.11);
            let x = rng.white();
            let click = lp.run(x, 3000.0) * ad(t, 0.0005, 0.006) * 1.2;
            let fc = 500.0 + 2200.0 * (1.0 - (-t / 0.12).exp()) * (-t / 0.6).exp();
            let whoosh = bp.run(x, fc, 1.2).1 * ad(t - 0.02, 0.06, 0.28) * 0.75;
            thump + click + whoosh
        })
        .collect::<Vec<_>>();
    v.into_iter().map(|x| soft(x, 1.3)).collect()
}

/// Shared explosion recipe: noise through two one-pole low-passes whose cutoff
/// falls from `fc0 + fc1` to `fc0` (time constant `fct`), decaying with `tau`;
/// a band-passed "body" around 220 Hz (so the blast still has weight on small
/// laptop speakers); a sub sine dropping from `s0 + s1` Hz to `s0`; a short crack.
#[allow(clippy::too_many_arguments)]
fn blast(n: usize, rng: &mut Rng, delay: f32, fc0: f32, fc1: f32, fct: f32, tau: f32, s0: f32, s1: f32, sub_tau: f32) -> Vec<f32> {
    let (mut l1, mut l2, mut hp) = (Lp::default(), Lp::default(), Lp::default());
    let mut bp = Svf::default();
    let mut osc = Osc::default();
    let mut noise = Vec::with_capacity(n);
    let mut body = Vec::with_capacity(n);
    let mut sub = Vec::with_capacity(n);
    let mut crack = Vec::with_capacity(n);
    for i in 0..n {
        let t = t_of(i) - delay;
        let x = rng.white();
        let fc = fc0 + fc1 * (-t.max(0.0) / fct).exp();
        noise.push(l2.run(l1.run(x, fc), fc) * ad(t, 0.003, tau));
        body.push(bp.run(x, 140.0 + 160.0 * (-t.max(0.0) / (fct * 2.0)).exp(), 0.8).1 * ad(t, 0.004, tau * 0.7));
        sub.push(if t >= 0.0 { osc.step(s0 + s1 * (-t / (sub_tau * 0.3)).exp()).sin() * ad(t, 0.004, sub_tau) } else { 0.0 });
        crack.push((x - hp.run(x, 1500.0)) * ad(t, 0.0005, 0.012));
    }
    let (noise, body, sub, crack) = (norm(noise), norm(body), norm(sub), norm(crack));
    (0..n).map(|i| 0.8 * noise[i] + 0.6 * body[i] + 0.5 * sub[i] + 0.22 * crack[i]).collect()
}

/// Deep rumble tail: heavily low-passed noise with a slow swell.
fn rumble(n: usize, rng: &mut Rng, fc: f32, att: f32, tau: f32) -> Vec<f32> {
    let (mut l1, mut l2) = (Lp::default(), Lp::default());
    norm((0..n).map(|i| l2.run(l1.run(rng.white(), fc), fc) * ad(t_of(i), att, tau)).collect())
}

fn mix_into(dst: &mut [f32], src: &[f32], gain: f32) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d += s * gain;
    }
}

fn torpedo_boom(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 220.0, 2600.0, 0.10, 0.45, 40.0, 110.0, 0.55);
    mix_into(&mut v, &rumble(n, rng, 120.0, 0.08, 0.9), 0.35);
    v.into_iter().map(|x| soft(x, 1.5)).collect()
}

fn explosion_small(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 380.0, 4500.0, 0.06, 0.28, 55.0, 130.0, 0.3);
    let mut bp = Svf::default();
    let crunch: Vec<f32> = norm((0..n).map(|i| bp.run(rng.white(), 900.0, 1.0).1 * ad(t_of(i), 0.002, 0.08)).collect());
    mix_into(&mut v, &crunch, 0.4);
    mix_into(&mut v, &crackle(n, rng, 0.6), 0.25);
    v.into_iter().map(|x| soft(x, 1.4)).collect()
}

fn explosion_big(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 240.0, 3000.0, 0.15, 0.7, 34.0, 90.0, 0.9);
    mix_into(&mut v, &blast(n, rng, 0.22, 180.0, 1500.0, 0.2, 0.9, 40.0, 50.0, 0.6), 0.6);
    mix_into(&mut v, &rumble(n, rng, 110.0, 0.15, 1.3), 0.5);
    mix_into(&mut v, &crackle(n, rng, 1.2), 0.22);
    v.into_iter().map(|x| soft(x, 1.6)).collect()
}

/// Debris crackle: sparse random 1-5 ms noise bursts ringing through two
/// band-passes, thinning out over time; soft-limited so the crackles are even.
/// `density` scales the burst rate.
fn crackle(n: usize, rng: &mut Rng, density: f32) -> Vec<f32> {
    let (mut b1, mut b2) = (Svf::default(), Svf::default());
    let (mut left, mut len, mut amp) = (0usize, 1usize, 0.0f32);
    let v: Vec<f32> = (0..n)
        .map(|i| {
            let t = t_of(i);
            let p = density * (0.0012 * (-t / 0.45).exp() + 0.00015);
            if left == 0 && rng.unit() < p {
                len = 40 + (rng.unit() * 180.0) as usize;
                left = len;
                amp = (0.3 + 0.7 * rng.unit()) * (0.4 + 0.6 * (-t / 0.6).exp());
            }
            let burst = if left > 0 {
                left -= 1;
                rng.white() * amp * left as f32 / len as f32
            } else {
                0.0
            };
            let a = b1.run(burst, 2600.0, 1.5).1;
            let b = b2.run(burst, 900.0, 1.2).1;
            (a + 0.6 * b) * ad(t, 0.0005, 0.55)
        })
        .collect();
    norm(norm(v).into_iter().map(|x| soft(x, 3.0)).collect())
}

/// Enemy bolt: a falling "pew", softened by a low-pass (distance).
fn bolt(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut osc = Osc::default();
    let (mut bp, mut lp) = (Svf::default(), Lp::default());
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let ph = osc.step(320.0 + 1400.0 * (-t / 0.04).exp());
            let tone = (ph.sin() + 0.35 * (2.0 * ph).sin()) * ad(t, 0.002, 0.07);
            let fizz = bp.run(rng.white(), 2000.0, 1.0).1 * ad(t, 0.001, 0.02) * 0.2;
            lp.run(tone + fizz, 2800.0)
        })
        .collect()
}

/// Shield hit: a ring-modulated buzz and a band-passed noise zap sweeping
/// down, with a 45 Hz flutter.
fn shield_hit(n: usize, rng: &mut Rng) -> Vec<f32> {
    let (mut bp, mut lp) = (Svf::default(), Lp::default());
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let th = TAU * 120.0 * t;
            let buzz: f32 = (0..6).map(|k| ((2 * k + 1) as f32 * th).sin() / (2 * k + 1) as f32).sum();
            let ring = buzz * (TAU * 1700.0 * t).sin();
            let zap = bp.run(rng.white(), 1200.0 + 6000.0 * (-t / 0.05).exp(), 3.0).1;
            let flutter = 0.65 + 0.35 * (TAU * 45.0 * t).sin();
            lp.run((0.45 * ring + 0.25 * buzz + 0.9 * zap) * flutter * ad(t, 0.001, 0.085), 7000.0)
        })
        .collect()
}

/// Hull hit: inharmonic metal partials with individual decays, a low thump
/// and an impact click.
fn hull_hit(n: usize, rng: &mut Rng) -> Vec<f32> {
    const PARTIALS: [(f32, f32, f32); 6] = [(220.0, 1.0, 0.35), (563.0, 0.7, 0.25), (1017.0, 0.5, 0.18), (1489.0, 0.35, 0.12), (2219.0, 0.25, 0.08), (3100.0, 0.15, 0.05)];
    let mut osc = Osc::default();
    let mut lp = Lp::default();
    let v: Vec<f32> = (0..n)
        .map(|i| {
            let t = t_of(i);
            let ring: f32 = PARTIALS
                .iter()
                .map(|&(f, a, tau)| a * ((TAU * f * t).sin() + 0.5 * (TAU * f * 1.004 * t).sin()) * ad(t, 0.001, tau))
                .sum();
            let thump = osc.step(55.0 + 25.0 * (-t / 0.03).exp()).sin() * ad(t, 0.002, 0.07);
            let click = lp.run(rng.white(), 1500.0) * ad(t, 0.0005, 0.015) * 3.0;
            0.45 * ring + 0.8 * thump + click
        })
        .collect();
    v.into_iter().map(|x| soft(x, 1.3)).collect()
}

fn rcs_puff(n: usize, rng: &mut Rng) -> Vec<f32> {
    let (mut bp, mut lp) = (Svf::default(), Lp::default());
    (0..n)
        .map(|i| {
            let t = t_of(i);
            lp.run(bp.run(rng.white(), 1400.0, 0.7).1, 5000.0) * ad(t, 0.008, 0.035)
        })
        .collect()
}

/// Bell-like chimes: (start s, frequency Hz).
fn chimes(n: usize, notes: &[(f32, f32)]) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = t_of(i);
            notes
                .iter()
                .map(|&(t0, f)| {
                    let x = t - t0;
                    if x < 0.0 {
                        return 0.0;
                    }
                    let th = TAU * f * x;
                    (th.sin() * ad(x, 0.002, 0.28) + 0.3 * (2.0 * th).sin() * ad(x, 0.002, 0.12) + 0.08 * (3.01 * th).sin() * ad(x, 0.001, 0.06))
                        * 0.8
                })
                .sum()
        })
        .collect()
}

/// Soft brass voice: harmonics 1-6 rolled off, vibrato after the attack.
fn brass(x: f32, f: f32) -> f32 {
    let vib = 1.0 + 0.004 * (TAU * 5.5 * x).sin() * (x / 0.15).min(1.0);
    let th = TAU * f * vib * x;
    (1..=6).map(|k| (k as f32 * th).sin() / (k as f32).powf(1.6)).sum()
}

/// Wave cleared: C-E-G-C arpeggio landing on a held C major chord.
fn fanfare(n: usize) -> Vec<f32> {
    // (start, end, frequency, gain)
    let notes = [
        (0.00, 0.14, 523.25, 1.0),
        (0.12, 0.26, 659.25, 1.0),
        (0.24, 0.38, 783.99, 1.0),
        (0.36, 1.68, 1046.5, 1.0),
        (0.36, 1.68, 783.99, 0.5),
        (0.36, 1.68, 261.63, 0.45),
    ];
    (0..n)
        .map(|i| {
            let t = t_of(i);
            notes
                .iter()
                .map(|&(t0, t1, f, g)| {
                    let x = t - t0;
                    let e = gate(t, t0, t1 - t0, 0.012, 0.06) * (0.55 + 0.45 * (-x.max(0.0) / 0.08).exp()) * if t > 0.9 { (-(t - 0.9) / 0.35).exp() } else { 1.0 };
                    if e > 0.0 { g * e * brass(x, f) } else { 0.0 }
                })
                .sum()
        })
        .collect()
}

/// Death sting: three falling notes and a dark low chord with a soft boom.
fn death_sting(n: usize) -> Vec<f32> {
    let saw = |th: f32| -> f32 { (1..=8).map(|k| (k as f32 * th).sin() / k as f32).sum() };
    let mut lp = Lp::default();
    let mut osc = Osc::default();
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let mut s = 0.0;
            for (k, f) in [392.0f32, 349.2, 311.1].iter().enumerate() {
                let t0 = k as f32 * 0.26;
                s += saw(TAU * f * (t - t0)) * gate(t, t0, 0.28, 0.01, 0.06) * 0.6;
            }
            let x = t - 0.78;
            if x >= 0.0 {
                let trem = 0.8 + 0.2 * (TAU * 4.0 * x).sin();
                let chord: f32 = [(98.0f32, 0.7), (130.8, 0.6), (155.6, 0.5)].iter().map(|&(f, g)| g * saw(TAU * f * x)).sum();
                s += chord * ad(x, 0.03, 0.8) * trem * 0.55;
                s += osc.step(35.0 + 25.0 * (-x / 0.08).exp()).sin() * ad(x, 0.004, 0.4) * 1.2;
            }
            lp.run(s, 1500.0)
        })
        .collect()
}

/// UI click(s): short high sine ticks with a touch of noise; (start s, Hz).
fn ui_click(n: usize, clicks: &[(f32, f32)], rng: &mut Rng) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let x = rng.white();
            clicks
                .iter()
                .map(|&(t0, f)| {
                    let u = t - t0;
                    if u < 0.0 {
                        return 0.0;
                    }
                    (TAU * f * u).sin() * ad(u, 0.0008, 0.012) + 0.3 * (TAU * 2.0 * f * u).sin() * ad(u, 0.0005, 0.006) + 0.1 * x * ad(u, 0.0003, 0.002)
                })
                .sum()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_has_the_right_length_and_level() {
        for s in Sfx::ALL {
            let v = s.synth();
            assert_eq!(v.len(), s.sample_count(), "{}", s.name());
            assert!(v.len() > 1000, "{} too short", s.name());
            let peak = v.iter().map(|&x| (x as i32).abs()).max().unwrap();
            // normalised to PEAK, so never clipping and never silent
            assert!(peak <= 32767 && v.iter().all(|&x| x != i16::MIN), "{} clips", s.name());
            assert!((peak as f32 - PEAK * 32767.0).abs() < 2.0, "{} peak {peak}", s.name());
            let (dur, _, rms_db) = stats(&v);
            assert!((dur - s.duration()).abs() < 1e-3);
            assert!(rms_db > -40.0, "{} nearly silent ({rms_db:.1} dBFS RMS)", s.name());
        }
    }

    #[test]
    fn all_lists_every_variant_in_index_order() {
        for (k, s) in Sfx::ALL.iter().enumerate() {
            assert_eq!(s.index(), k);
        }
        let mut names: Vec<_> = Sfx::ALL.iter().map(|s| s.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Sfx::ALL.len());
    }

    #[test]
    fn synthesis_is_deterministic() {
        for s in [Sfx::TorpedoBoom, Sfx::EngineLo, Sfx::Crackle] {
            assert_eq!(s.synth(), s.synth());
        }
    }

    #[test]
    fn one_shots_end_silent_and_loops_wrap_smoothly() {
        for s in Sfx::ALL {
            let v = s.synth();
            let max_step = v.windows(2).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap();
            if s.looped() {
                // the wrap-around step is no bigger than the steps inside the loop
                let wrap = (v[0] as i32 - v[v.len() - 1] as i32).abs();
                assert!(wrap <= max_step, "{}: seam step {wrap} > max step {max_step}", s.name());
            } else {
                assert!(v[v.len() - 1].abs() < 50, "{} ends with {}", s.name(), v[v.len() - 1]);
                assert!(v[0].abs() < 50, "{} starts with {}", s.name(), v[0]);
            }
        }
    }

    #[test]
    fn wav_header_is_canonical_pcm() {
        let pcm: Vec<i16> = vec![0, 1000, -1000, 32767, -32767];
        let w = wav_bytes(&pcm);
        assert_eq!(w.len(), 44 + 10);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 10);
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(w[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(w[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(u16::from_le_bytes(w[22..24].try_into().unwrap()), 1); // mono
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), RATE);
        assert_eq!(u32::from_le_bytes(w[28..32].try_into().unwrap()), RATE * 2);
        assert_eq!(u16::from_le_bytes(w[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(w[34..36].try_into().unwrap()), 16);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 10);
        assert_eq!(i16::from_le_bytes([w[50], w[51]]), 32767);
        assert_eq!(Sfx::UiClick.wav().len(), 44 + 2 * Sfx::UiClick.sample_count());
    }

    #[test]
    fn mixing_helpers() {
        assert!((attenuation(0.0, 3.0) - 1.0).abs() < 1e-6);
        assert!((attenuation(3.0, 3.0) - 0.5).abs() < 1e-6);
        assert!(attenuation(30.0, 3.0) < attenuation(10.0, 3.0));
        for x in [0.0, 0.3, 0.7, 1.0] {
            let (a, b) = crossfade(x);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
        assert_eq!(crossfade(0.0), (1.0, 0.0));
        let s = smooth(0.0, 1.0, 0.1, 0.1);
        assert!((s - (1.0 - (-1.0f32).exp())).abs() < 1e-6);
        let mut v = Voices::default();
        assert_eq!(v.start(0.0, 1.0, 2), Some(0));
        assert_eq!(v.start(0.1, 1.0, 2), Some(1));
        assert_eq!(v.start(0.2, 1.0, 2), None);
        assert_eq!(v.start(1.05, 1.0, 2), Some(1)); // the first one ended
        assert_eq!(v.active(5.0), 0);
    }
}
