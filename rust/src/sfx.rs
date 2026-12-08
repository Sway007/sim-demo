//! Procedural sound effects of "怒海长空 Ocean Aces" (docs/GAME_DESIGN.md §8).
//!
//! Every sound is synthesised in code at start-up (no audio files): pure,
//! deterministic functions (fixed seeds) return 16-bit mono PCM at 44.1 kHz,
//! and [`wav_bytes`] wraps it in an in-memory WAV file for the audio backend.
//!
//! The building blocks are sines with exact phase (loops hold a whole number of
//! cycles so they repeat without a seam), white noise through gentle one-pole
//! and state-variable filters (filtered "circularly" for loops), short
//! attack / exponential decay envelopes and a soft `tanh` limiter. The mixer
//! cannot change pitch, so the radial engine comes as an idle and a full-power
//! loop that the game cross-fades with the throttle ([`crossfade`]); the wind
//! loop is faded with the airspeed.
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

/// All sound effects. Loops: `EngineLo/Hi`, `Wind`, `Guns`, `StallHorn`, `Alarm`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sfx {
    /// Nine-cylinder radial at idle, ~1320 rpm (loop).
    EngineLo,
    /// The radial at full power, ~2640 rpm, with propeller beat (loop).
    EngineHi,
    /// Wind / airframe rush, faded in with the airspeed (loop).
    Wind,
    /// The player's four machine guns firing, 40 rounds/s (loop).
    Guns,
    /// Stall-warning horn (loop).
    StallHorn,
    /// Low-health alarm, two beeps per 0.8 s (loop).
    Alarm,
    /// Distant enemy machine-gun burst.
    EnemyGuns,
    /// Bullets hitting the player's airframe: metallic clank.
    BulletHit,
    /// Our bullets hitting an enemy: short tick.
    HitTick,
    /// An aircraft explodes in the air.
    PlaneExplode,
    /// A crash into the sea: thump and a long "sploosh".
    Splash,
    /// Flak shell bursting: sharp crack and a dull boom.
    FlakBurst,
    /// Bomb release: rack clunk.
    BombRelease,
    /// Falling bomb whistle.
    BombWhistle,
    /// Bomb detonation (with a water column).
    BombBlast,
    /// A ship blows up.
    ShipExplode,
    /// A sinking ship: groaning steel and bubbling.
    ShipSinking,
    /// Catapult launch on the carrier.
    Catapult,
    /// Pull-up / out-of-zone / overheat warning beeps.
    WarnBeep,
    /// Wave cleared: short brass arpeggio.
    Fanfare,
    /// Shot down / crashed.
    DeathSting,
    /// UI click (Enter, toggles).
    UiClick,
    /// Pause / resume click.
    UiPause,
}

impl Sfx {
    pub const ALL: [Sfx; 23] = [
        Sfx::EngineLo,
        Sfx::EngineHi,
        Sfx::Wind,
        Sfx::Guns,
        Sfx::StallHorn,
        Sfx::Alarm,
        Sfx::EnemyGuns,
        Sfx::BulletHit,
        Sfx::HitTick,
        Sfx::PlaneExplode,
        Sfx::Splash,
        Sfx::FlakBurst,
        Sfx::BombRelease,
        Sfx::BombWhistle,
        Sfx::BombBlast,
        Sfx::ShipExplode,
        Sfx::ShipSinking,
        Sfx::Catapult,
        Sfx::WarnBeep,
        Sfx::Fanfare,
        Sfx::DeathSting,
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
            Sfx::EngineLo => "engine-lo",
            Sfx::EngineHi => "engine-hi",
            Sfx::Wind => "wind",
            Sfx::Guns => "guns",
            Sfx::StallHorn => "stall-horn",
            Sfx::Alarm => "alarm",
            Sfx::EnemyGuns => "enemy-guns",
            Sfx::BulletHit => "bullet-hit",
            Sfx::HitTick => "hit-tick",
            Sfx::PlaneExplode => "plane-explode",
            Sfx::Splash => "splash",
            Sfx::FlakBurst => "flak-burst",
            Sfx::BombRelease => "bomb-release",
            Sfx::BombWhistle => "bomb-whistle",
            Sfx::BombBlast => "bomb-blast",
            Sfx::ShipExplode => "ship-explode",
            Sfx::ShipSinking => "ship-sinking",
            Sfx::Catapult => "catapult",
            Sfx::WarnBeep => "warn-beep",
            Sfx::Fanfare => "fanfare",
            Sfx::DeathSting => "death-sting",
            Sfx::UiClick => "ui-click",
            Sfx::UiPause => "ui-pause",
        }
    }

    pub fn looped(self) -> bool {
        matches!(self, Sfx::EngineLo | Sfx::EngineHi | Sfx::Wind | Sfx::Guns | Sfx::StallHorn | Sfx::Alarm)
    }

    /// Length in samples.
    pub fn sample_count(self) -> usize {
        (self.duration() * SR).round() as usize
    }

    /// Length in seconds (loops: one period).
    pub fn duration(self) -> f32 {
        match self {
            Sfx::EngineLo | Sfx::EngineHi => 2.0,
            Sfx::Wind => 4.0,
            Sfx::Guns => 0.5,
            Sfx::StallHorn => 1.0,
            Sfx::Alarm => 0.8,
            Sfx::EnemyGuns => 0.45,
            Sfx::BulletHit => 0.5,
            Sfx::HitTick => 0.09,
            Sfx::PlaneExplode => 1.8,
            Sfx::Splash => 2.2,
            Sfx::FlakBurst => 1.4,
            Sfx::BombRelease => 0.3,
            Sfx::BombWhistle => 2.6,
            Sfx::BombBlast => 2.8,
            Sfx::ShipExplode => 3.6,
            Sfx::ShipSinking => 4.5,
            Sfx::Catapult => 1.6,
            Sfx::WarnBeep => 0.32,
            Sfx::Fanfare => 1.7,
            Sfx::DeathSting => 2.6,
            Sfx::UiClick => 0.07,
            Sfx::UiPause => 0.16,
        }
    }

    /// Mix level (0..1) before the game's master volume.
    pub fn volume(self) -> f32 {
        match self {
            Sfx::EngineLo | Sfx::EngineHi => 0.42,
            Sfx::Wind => 0.22,
            Sfx::Guns => 0.34,
            Sfx::StallHorn => 0.18,
            Sfx::Alarm => 0.2,
            Sfx::EnemyGuns => 0.3,
            Sfx::BulletHit => 0.5,
            Sfx::HitTick => 0.22,
            Sfx::PlaneExplode => 0.7,
            Sfx::Splash => 0.6,
            Sfx::FlakBurst => 0.55,
            Sfx::BombRelease => 0.45,
            Sfx::BombWhistle => 0.3,
            Sfx::BombBlast => 0.8,
            Sfx::ShipExplode => 0.9,
            Sfx::ShipSinking => 0.5,
            Sfx::Catapult => 0.35,
            Sfx::WarnBeep => 0.22,
            Sfx::Fanfare => 0.42,
            Sfx::DeathSting => 0.55,
            Sfx::UiClick | Sfx::UiPause => 0.32,
        }
    }

    /// Sounds that share one voice limit (all explosions together).
    pub fn voice_group(self) -> Sfx {
        match self {
            Sfx::PlaneExplode | Sfx::BombBlast | Sfx::ShipExplode => Sfx::PlaneExplode,
            other => other,
        }
    }

    /// Maximum simultaneous instances of the sound's voice group.
    pub fn max_voices(self) -> usize {
        match self.voice_group() {
            Sfx::PlaneExplode => 4,
            Sfx::FlakBurst => 5,
            Sfx::EnemyGuns | Sfx::Splash => 3,
            Sfx::BulletHit | Sfx::HitTick | Sfx::BombWhistle => 2,
            _ => 1,
        }
    }

    /// Synthesise the sound (deterministic).
    pub fn synth(self) -> Vec<i16> {
        let seed = 0x0CEA_A5E5_u64 ^ (self.index() as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rng = Rng(seed);
        let n = self.sample_count();
        let buf = match self {
            Sfx::EngineLo => radial(44, 0.55, &mut rng),
            Sfx::EngineHi => radial(88, 1.0, &mut rng),
            Sfx::Wind => wind(&mut rng),
            Sfx::Guns => guns_loop(&mut rng),
            Sfx::StallHorn => stall_horn(),
            Sfx::Alarm => beeps(n, &[(0.0, 0.11, 1046.5), (0.17, 0.11, 880.0)]),
            Sfx::EnemyGuns => enemy_guns(n, &mut rng),
            Sfx::BulletHit => hull_hit(n, &mut rng),
            Sfx::HitTick => hit_tick(n, &mut rng),
            Sfx::PlaneExplode => plane_explode(n, &mut rng),
            Sfx::Splash => splash(n, &mut rng),
            Sfx::FlakBurst => flak_burst(n, &mut rng),
            Sfx::BombRelease => bomb_release(n, &mut rng),
            Sfx::BombWhistle => bomb_whistle(n, &mut rng),
            Sfx::BombBlast => bomb_blast(n, &mut rng),
            Sfx::ShipExplode => ship_explode(n, &mut rng),
            Sfx::ShipSinking => ship_sinking(n, &mut rng),
            Sfx::Catapult => catapult(n, &mut rng),
            Sfx::WarnBeep => beeps(n, &[(0.0, 0.11, 1318.5), (0.15, 0.11, 988.0)]),
            Sfx::Fanfare => fanfare(n),
            Sfx::DeathSting => death_sting(n),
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
// Shared recipes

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

// ---------------------------------------------------------------------------
// The sounds

/// Add `src` into the loop `dst` starting at sample `at`, wrapping around.
fn add_wrapped(dst: &mut [f32], src: &[f32], at: usize, gain: f32) {
    let n = dst.len();
    for (k, s) in src.iter().enumerate() {
        dst[(at + k) % n] += s * gain;
    }
}

/// Nine-cylinder four-stroke radial: 4.5 firing pulses per revolution, `revs`
/// revolutions per 2 s loop. Each pulse is a short burst of filtered noise
/// plus a low "pop"; the cylinders differ a little (a periodic pattern per
/// two revolutions), the three-blade propeller adds a beat at blade-pass
/// frequency, and the whole loop goes through circular filters.
fn radial(revs: u64, power: f32, rng: &mut Rng) -> Vec<f32> {
    let len = 2 * RATE as usize;
    let pulses = (revs * 9 / 2) as usize; // integer for even revs
    let mut raw = vec![0.0f32; len];
    let plen = (0.012 * SR) as usize;
    let cyl = [1.0f32, 0.86, 1.08, 0.93, 1.02, 0.81, 1.1, 0.9, 0.97];
    for i in 0..pulses {
        let at = i * len / pulses;
        let amp = cyl[i % 9] * (0.85 + 0.3 * rng.unit());
        let burst: Vec<f32> = (0..plen)
            .map(|k| {
                let t = t_of(k);
                let pop = (TAU * 70.0 * t).sin() * ad(t, 0.0006, 0.004);
                (rng.white() * 0.7 + pop) * ad(t, 0.0004, 0.0028 + 0.002 * power)
            })
            .collect();
        add_wrapped(&mut raw, &burst, at, amp);
    }
    let (mut l1, mut l2) = (Lp::default(), Lp::default());
    let fc = 700.0 + 900.0 * power;
    let body = norm(circular(&raw, |_, x| l2.run(l1.run(x, fc), fc * 1.4)));
    let mut bp = Svf::default();
    let bark = norm(circular(&raw, |_, x| bp.run(x, 1800.0 + 600.0 * power, 1.1).1));
    let noise = rng.noise(len);
    let mut lpn = Lp::default();
    let rumble = norm(circular(&noise, |_, x| lpn.run(x, 90.0)));
    let blades = revs * 3; // blade passes per loop
    (0..len)
        .map(|i| {
            let prop = 1.0 + 0.18 * power * lsin(blades, i, len);
            let tone = 0.25 * lsin(revs * 9 / 2, i, len) + 0.12 * lsin(revs * 9, i, len);
            (0.75 * body[i] + 0.22 * power * bark[i] + 0.35 * rumble[i] + tone) * prop
        })
        .collect()
}

/// Wind and airframe rush: noise through a slowly swept band-pass plus a
/// low buffeting rumble (4 s loop, whole-cycle LFOs).
fn wind(rng: &mut Rng) -> Vec<f32> {
    let len = 4 * RATE as usize;
    let noise = rng.noise(len);
    let mut svf = Svf::default();
    let hiss = norm(circular(&noise, |i, x| svf.run(x, 700.0 + 500.0 * (0.5 + 0.5 * lsin(1, i, len)), 0.8).1));
    let (mut l1, mut l2) = (Lp::default(), Lp::default());
    let buffet = norm(circular(&noise, |_, x| l2.run(l1.run(x, 160.0), 160.0)));
    (0..len).map(|i| 0.7 * hiss[i] * (0.8 + 0.2 * lsin(3, i, len)) + 0.5 * buffet[i]).collect()
}

/// One machine-gun report: crack, a little body, low thump.
fn gun_shot(rng: &mut Rng, len: usize, dark: f32) -> Vec<f32> {
    let (mut bp, mut hp, mut lp) = (Svf::default(), Lp::default(), Lp::default());
    let mut osc = Osc::default();
    (0..len)
        .map(|k| {
            let t = t_of(k);
            let x = rng.white();
            let crack = (x - hp.run(x, 2500.0 * dark)) * ad(t, 0.0002, 0.004);
            let body = bp.run(x, 900.0 * dark, 1.3).1 * ad(t, 0.0005, 0.018);
            let thump = osc.step(110.0 + 90.0 * (-t / 0.01).exp()).sin() * ad(t, 0.0008, 0.022);
            lp.run(0.9 * crack + 1.1 * body + 0.9 * thump, 7000.0 * dark)
        })
        .collect()
}

/// The player's guns: 20 reports per 0.5 s loop (four guns, slightly uneven).
fn guns_loop(rng: &mut Rng) -> Vec<f32> {
    let len = (0.5 * SR) as usize;
    let mut v = vec![0.0f32; len];
    let shot_len = (0.06 * SR) as usize;
    for i in 0..20 {
        let jitter = ((i * 7) % 5) as f32 * 0.0007;
        let at = ((i as f32 * 0.025 + jitter) * SR) as usize;
        let s = gun_shot(rng, shot_len, 1.0);
        add_wrapped(&mut v, &s, at, 0.8 + 0.2 * ((i % 4) as f32 / 3.0));
    }
    v.into_iter().map(|x| soft(x, 1.4)).collect()
}

/// Stall horn: a buzzy 420 Hz tone with a 6 Hz warble (1 s loop).
fn stall_horn() -> Vec<f32> {
    let len = RATE as usize;
    (0..len)
        .map(|i| {
            let ph = lphase(420, i, len);
            let s = soft_square(ph) + 0.25 * lsin(840, i, len);
            s * (0.75 + 0.25 * lsin(6, i, len))
        })
        .collect()
}

/// A distant enemy burst: five dull reports.
fn enemy_guns(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = vec![0.0f32; n];
    let shot_len = (0.07 * SR) as usize;
    for i in 0..6 {
        let at = (i as f32 * 0.062 * SR) as usize;
        let s = gun_shot(rng, shot_len, 0.45);
        for (k, x) in s.iter().enumerate() {
            if at + k < n {
                v[at + k] += x * (1.0 - i as f32 * 0.06);
            }
        }
    }
    v
}

fn hit_tick(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut bp = Svf::default();
    (0..n)
        .map(|i| {
            let t = t_of(i);
            (TAU * 2400.0 * t).sin() * ad(t, 0.0005, 0.01) + bp.run(rng.white(), 3500.0, 2.0).1 * ad(t, 0.0003, 0.006) * 2.0
        })
        .collect()
}

fn plane_explode(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 320.0, 4000.0, 0.07, 0.35, 48.0, 120.0, 0.4);
    mix_into(&mut v, &crackle(n, rng, 0.9), 0.3);
    mix_into(&mut v, &rumble(n, rng, 150.0, 0.05, 0.6), 0.35);
    v.into_iter().map(|x| soft(x, 1.4)).collect()
}

/// Crash into the sea: a heavy thump, then a long falling "sploosh" of
/// band-passed noise and fizzing spray.
fn splash(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut osc = Osc::default();
    let (mut bp, mut hp, mut lp) = (Svf::default(), Lp::default(), Lp::default());
    let v: Vec<f32> = (0..n)
        .map(|i| {
            let t = t_of(i);
            let x = rng.white();
            let thump = osc.step(45.0 + 60.0 * (-t / 0.05).exp()).sin() * ad(t, 0.003, 0.18);
            let fc = 300.0 + 1400.0 * (-t / 0.5).exp();
            let wash = bp.run(x, fc, 0.7).1 * ad(t, 0.02, 0.55);
            let spray = (x - hp.run(x, 3000.0)) * ad(t - 0.05, 0.1, 0.5) * 0.35;
            lp.run(1.1 * thump + 1.2 * wash + spray, 6000.0)
        })
        .collect();
    v.into_iter().map(|x| soft(x, 1.3)).collect()
}

/// Flak: a sharp crack with a short boom and a little rumble.
fn flak_burst(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 450.0, 5000.0, 0.03, 0.18, 60.0, 110.0, 0.22);
    mix_into(&mut v, &rumble(n, rng, 140.0, 0.04, 0.45), 0.3);
    v.into_iter().map(|x| soft(x, 1.8)).collect()
}

fn bomb_release(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut osc = Osc::default();
    let mut bp = Svf::default();
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let clunk = osc.step(160.0 + 120.0 * (-t / 0.01).exp()).sin() * ad(t, 0.001, 0.04);
            let latch = bp.run(rng.white(), 1800.0, 2.5).1 * ad(t, 0.0005, 0.012) * 1.5;
            let ring = (TAU * 640.0 * t).sin() * ad(t, 0.002, 0.06) * 0.25;
            clunk + latch + ring
        })
        .collect()
}

/// Falling bomb: a whistle gliding down with a breathy edge, fading in.
fn bomb_whistle(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut osc = Osc::default();
    let mut bp = Svf::default();
    let dur = n as f32 / SR;
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let f = 1500.0 - 900.0 * (t / dur);
            let ph = osc.step(f);
            let env = (t / 0.6).min(1.0) * (1.0 - (t / dur).powi(8));
            (ph.sin() * 0.8 + bp.run(rng.white(), f, 6.0).1 * 0.6) * env
        })
        .collect()
}

fn bomb_blast(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 200.0, 2800.0, 0.12, 0.55, 36.0, 100.0, 0.7);
    mix_into(&mut v, &rumble(n, rng, 110.0, 0.1, 1.0), 0.45);
    mix_into(&mut v, &splash(n, rng), 0.35);
    v.into_iter().map(|x| soft(x, 1.6)).collect()
}

fn ship_explode(n: usize, rng: &mut Rng) -> Vec<f32> {
    let mut v = blast(n, rng, 0.0, 240.0, 3000.0, 0.15, 0.7, 32.0, 90.0, 0.9);
    mix_into(&mut v, &blast(n, rng, 0.3, 180.0, 1500.0, 0.2, 0.9, 38.0, 50.0, 0.6), 0.7);
    mix_into(&mut v, &rumble(n, rng, 100.0, 0.2, 1.4), 0.55);
    mix_into(&mut v, &crackle(n, rng, 1.2), 0.22);
    v.into_iter().map(|x| soft(x, 1.6)).collect()
}

/// Sinking: low groaning steel (slow inharmonic glides) and bubbling.
fn ship_sinking(n: usize, rng: &mut Rng) -> Vec<f32> {
    let (mut o1, mut o2) = (Osc::default(), Osc::default());
    let (mut bp, mut lp) = (Svf::default(), Lp::default());
    let dur = n as f32 / SR;
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let f1 = 62.0 + 14.0 * (TAU * 0.31 * t).sin();
            let f2 = 97.0 - 20.0 * (t / dur);
            let groan = (o1.step(f1).sin() + 0.6 * o2.step(f2).sin()).powi(3) * 0.5;
            let bubbles = bp.run(rng.white(), 380.0 + 200.0 * (TAU * 5.0 * t).sin().abs(), 3.0).1 * (0.5 + 0.5 * (TAU * 3.3 * t).sin().max(0.0));
            let env = (t / 0.6).min(1.0) * (1.0 - t / dur).max(0.0).sqrt();
            lp.run(groan * 0.9 + bubbles * 0.7, 1200.0) * env
        })
        .collect()
}

/// Catapult: a hiss of steam and a rising engine-ish roar.
fn catapult(n: usize, rng: &mut Rng) -> Vec<f32> {
    let (mut hp, mut bp) = (Lp::default(), Svf::default());
    (0..n)
        .map(|i| {
            let t = t_of(i);
            let x = rng.white();
            let steam = (x - hp.run(x, 1800.0)) * ad(t, 0.05, 0.5);
            let roar = bp.run(x, 300.0 + 500.0 * (t / 1.6), 1.0).1 * ad(t, 0.3, 0.6);
            steam * 0.7 + roar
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
        for s in [Sfx::EngineHi, Sfx::FlakBurst, Sfx::Guns] {
            assert_eq!(s.synth(), s.synth());
        }
    }

    #[test]
    fn one_shots_end_silent_and_loops_wrap_smoothly() {
        for s in Sfx::ALL {
            let v = s.synth();
            let max_step = v.windows(2).map(|w| (w[1] as i32 - w[0] as i32).abs()).max().unwrap();
            if s.looped() {
                let wrap = (v[0] as i32 - v[v.len() - 1] as i32).abs();
                assert!(wrap <= max_step, "{}: seam step {wrap} > max step {max_step}", s.name());
            } else {
                assert!(v[v.len() - 1].abs() < 50, "{} ends with {}", s.name(), v[v.len() - 1]);
                assert!(v[0].abs() < 50, "{} starts with {}", s.name(), v[0]);
            }
        }
    }

    #[test]
    fn engine_pulses_at_the_firing_rate() {
        // the full-power radial fires 4.5 times per revolution at 44 rev/s:
        // its envelope correlates strongly at one firing interval
        let v: Vec<f32> = Sfx::EngineHi.synth().iter().map(|&x| (x as f32).abs()).collect();
        let lag = (SR / (44.0 * 4.5)).round() as usize;
        let corr = |l: usize| -> f32 {
            let n = v.len() - l;
            (0..n).map(|i| v[i] * v[i + l]).sum::<f32>() / n as f32
        };
        assert!(corr(lag) > corr(lag / 2), "pulse rhythm: {} vs {}", corr(lag), corr(lag / 2));
    }

    #[test]
    fn wav_header_is_canonical_pcm() {
        let pcm: Vec<i16> = vec![0, 1000, -1000, 32767, -32767];
        let w = wav_bytes(&pcm);
        assert_eq!(w.len(), 44 + 10);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()), 36 + 10);
        assert_eq!(&w[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(w[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(w[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), RATE);
        assert_eq!(&w[36..40], b"data");
        assert_eq!(i16::from_le_bytes([w[50], w[51]]), 32767);
        assert_eq!(Sfx::UiClick.wav().len(), 44 + 2 * Sfx::UiClick.sample_count());
    }

    #[test]
    fn mixing_helpers() {
        assert!((attenuation(0.0, 3.0) - 1.0).abs() < 1e-6);
        assert!((attenuation(3.0, 3.0) - 0.5).abs() < 1e-6);
        for x in [0.0, 0.3, 0.7, 1.0] {
            let (a, b) = crossfade(x);
            assert!((a * a + b * b - 1.0).abs() < 1e-5);
        }
        let s = smooth(0.0, 1.0, 0.1, 0.1);
        assert!((s - (1.0 - (-1.0f32).exp())).abs() < 1e-6);
        let mut v = Voices::default();
        assert_eq!(v.start(0.0, 1.0, 2), Some(0));
        assert_eq!(v.start(0.1, 1.0, 2), Some(1));
        assert_eq!(v.start(0.2, 1.0, 2), None);
        assert_eq!(v.start(1.05, 1.0, 2), Some(1));
        assert_eq!(v.active(5.0), 0);
    }
}
