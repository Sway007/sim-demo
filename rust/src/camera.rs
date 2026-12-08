//! Camera rig of `ocean-aces`: cockpit (first person) and third-person chase
//! view with a 0.4 s smooth transition between them (V), a lagging chase
//! camera that follows only part of the aircraft's roll (so the bank shows on
//! screen while the horizon stays steady, design §7), Alt / middle-mouse free
//! look that eases back, and wheel zoom. Pure math (no rendering), unit-tested.

use crate::flight::{bank_of, lerp, perp, smoothstep, Quat};
use crate::vec3::Vec3;

/// Length of the player's fighter (m): the zoom unit.
pub const PLANE_LENGTH: f64 = 9.5;
/// Duration of the cockpit <-> chase transition (s).
pub const TRANSITION: f64 = 0.4;
/// Chase distance limits and default, in aircraft lengths.
pub const ZOOM_MIN: f64 = 1.4;
pub const ZOOM_MAX: f64 = 12.0;
pub const ZOOM_DEFAULT: f64 = 2.5;
/// How fast the chase camera follows the aircraft's heading (1/s).
pub const LAG_RATE: f64 = 5.0;
/// How fast a released free look eases back behind the aircraft (1/s).
pub const FREE_RETURN_RATE: f64 = 4.0;
/// Height of the chase camera above the flight line, relative to the distance.
pub const CHASE_RISE: f64 = 0.24;
/// Share of the aircraft's bank the chase camera rolls with.
pub const ROLL_FOLLOW: f64 = 0.3;
/// Pilot's eye in the body frame (behind the CG, above the fuselage line).
pub const COCKPIT_EYE: Vec3 = Vec3::new(-0.6, 0.0, 1.05);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    Cockpit,
    Chase,
}

/// A camera pose: position plus orthonormal forward / up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: Vec3,
    pub fwd: Vec3,
    pub up: Vec3,
}

#[derive(Clone, Debug)]
pub struct CameraRig {
    pub mode: ViewMode,
    /// Transition progress: 0 = cockpit, 1 = chase.
    pub blend: f64,
    /// Chase distance in aircraft lengths.
    pub zoom: f64,
    /// Free-look orbit angles around the aircraft (radians).
    pub free_yaw: f64,
    pub free_pitch: f64,
    /// Pilot's eye (body frame) for the cockpit view.
    pub eye: Vec3,
    lag_fwd: Option<Vec3>,
    lag_bank: f64,
}

/// Rotate `v` about the unit axis `k` by `a` radians (Rodrigues).
pub fn rotate_about(v: Vec3, k: Vec3, a: f64) -> Vec3 {
    let (s, c) = a.sin_cos();
    v * c + k.cross(v) * s + k * (k.dot(v) * (1.0 - c))
}

fn smooth01(x: f64) -> f64 {
    smoothstep(0.0, 1.0, x)
}

impl CameraRig {
    pub fn new(mode: ViewMode) -> Self {
        let blend = if mode == ViewMode::Chase { 1.0 } else { 0.0 };
        Self { mode, blend, zoom: ZOOM_DEFAULT, free_yaw: 0.0, free_pitch: 0.0, eye: COCKPIT_EYE, lag_fwd: None, lag_bank: 0.0 }
    }

    pub fn toggle(&mut self) {
        self.mode = if self.mode == ViewMode::Cockpit { ViewMode::Chase } else { ViewMode::Cockpit };
    }

    /// Eased transition amount (0 cockpit .. 1 chase).
    pub fn eased(&self) -> f64 {
        smooth01(self.blend)
    }

    /// Multiply the chase distance (wheel), clamped to the zoom range.
    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    }

    pub fn distance(&self) -> f64 {
        self.zoom * PLANE_LENGTH
    }

    /// Forget the lag (after a restart / teleport).
    pub fn reset(&mut self) {
        self.lag_fwd = None;
    }

    /// Free look: orbit the camera around the aircraft (does not steer).
    pub fn free_look(&mut self, dyaw: f64, dpitch: f64) {
        self.free_yaw = (self.free_yaw + dyaw).rem_euclid(std::f64::consts::TAU);
        if self.free_yaw > std::f64::consts::PI {
            self.free_yaw -= std::f64::consts::TAU;
        }
        self.free_pitch = (self.free_pitch + dpitch).clamp(-1.45, 1.45);
    }

    /// Advance by `dt` seconds and return the camera pose for an aircraft at
    /// `pos` with attitude `att`. `free_held`: free look active, else it eases back.
    pub fn update(&mut self, dt: f64, pos: Vec3, att: Quat, free_held: bool) -> Pose {
        let target = if self.mode == ViewMode::Chase { 1.0 } else { 0.0 };
        let step = dt / TRANSITION;
        self.blend = if self.blend < target { (self.blend + step).min(target) } else { (self.blend - step).max(target) };
        if !free_held {
            let k = (-FREE_RETURN_RATE * dt).exp();
            self.free_yaw *= k;
            self.free_pitch *= k;
        }
        let fwd = att.fwd();
        let k = 1.0 - (-LAG_RATE * dt).exp();
        let lag = match self.lag_fwd {
            None => fwd,
            Some(l) => lerp(l, fwd, k).normalized(),
        };
        self.lag_fwd = Some(lag);
        let bank = bank_of(att);
        // follow the bank smoothly; wrap so a roll through 180 degrees does not spin the camera
        let mut d = bank - self.lag_bank;
        if d > std::f64::consts::PI {
            d -= std::f64::consts::TAU;
        } else if d < -std::f64::consts::PI {
            d += std::f64::consts::TAU;
        }
        self.lag_bank += d * (1.0 - (-8.0 * dt).exp());
        // keep it in (-pi, pi]: after a full roll it must not settle on 2 pi
        self.lag_bank = crate::flight::wrap_pi(self.lag_bank);
        let cockpit = Pose { pos: pos + att.rotate(self.eye), fwd, up: att.up() };
        let chase = self.chase_pose(pos, att, lag);
        let s = self.eased();
        if s <= 0.0 {
            return cockpit;
        }
        if s >= 1.0 {
            return chase;
        }
        let f = lerp(cockpit.fwd, chase.fwd, s).normalized();
        let u = perp(lerp(cockpit.up, chase.up, s), f).normalized();
        Pose { pos: lerp(cockpit.pos, chase.pos, s), fwd: f, up: u }
    }

    fn chase_pose(&self, pos: Vec3, att: Quat, lag: Vec3) -> Pose {
        let d = self.distance();
        // a level "up" around the flight line; near the vertical (loops) lean
        // on the aircraft's own up so the camera does not flip
        let w = smoothstep(0.75, 0.97, lag.z.abs());
        let hint = lerp(Vec3::Z, att.up(), w);
        let mut up = perp(hint, lag).normalized();
        if up == Vec3::ZERO {
            up = perp(att.up(), lag).normalized();
        }
        // roll with part of the bank (right wing down rolls the view right)
        let roll = self.lag_bank.clamp(-std::f64::consts::PI, std::f64::consts::PI) * ROLL_FOLLOW * (1.0 - w);
        let up = rotate_about(up, lag, roll);
        let back = (-lag + up * CHASE_RISE).normalized();
        let mut off = rotate_about(back, up, self.free_yaw);
        let side = off.cross(up).normalized();
        if side != Vec3::ZERO {
            off = rotate_about(off, side, self.free_pitch);
        }
        let cam = pos + off * d;
        // look a little ahead of the aircraft (it sits below the centre);
        // while orbiting freely look at the aircraft itself
        let free = ((self.free_yaw.abs() + self.free_pitch.abs()) / 0.5).min(1.0);
        let look = pos + lag * (d * 0.6 * (1.0 - free));
        let f = (look - cam).normalized();
        let up_hint = if free > 0.5 { rotate_about(up, side, self.free_pitch) } else { up };
        let u = perp(up_hint, f).normalized();
        Pose { pos: cam, fwd: f, up: u }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::deg;

    fn level() -> Quat {
        Quat::from_euler(0.0, 0.0, 0.0)
    }

    #[test]
    fn cockpit_pose_is_the_pilots_eye() {
        let mut r = CameraRig::new(ViewMode::Cockpit);
        let p = r.update(0.016, Vec3::new(1.0, 2.0, 3.0), level(), false);
        assert!((p.pos - (Vec3::new(1.0, 2.0, 3.0) + COCKPIT_EYE)).norm() < 1e-9);
        assert!((p.fwd - Vec3::X).norm() < 1e-9);
        // banked: the cockpit view rolls fully with the aircraft
        let banked = Quat::from_euler(0.0, 0.0, deg(60.0));
        let p = r.update(0.016, Vec3::ZERO, banked, false);
        assert!((p.up.dot(Vec3::Z) - deg(60.0).cos()).abs() < 1e-6);
    }

    #[test]
    fn toggle_transitions_smoothly_in_0_4_s() {
        let mut r = CameraRig::new(ViewMode::Cockpit);
        let ship = Vec3::ZERO;
        r.update(0.1, ship, level(), false);
        r.toggle();
        assert_eq!(r.mode, ViewMode::Chase);
        let mut last = f64::MIN;
        let mut t = 0.0f64;
        while t < 0.4 - 1e-9 {
            let p = r.update(0.05, ship, level(), false);
            t += 0.05;
            let behind = -p.pos.dot(Vec3::X);
            assert!(behind >= last - 1e-9, "camera must move back monotonically");
            last = behind;
            if (t - 0.2).abs() < 1e-9 {
                assert!(r.blend > 0.4 && r.blend < 0.6, "half way at 0.2 s: {}", r.blend);
            }
        }
        assert!((r.blend - 1.0).abs() < 1e-9);
        let p = r.update(0.05, ship, level(), false);
        let d = r.distance();
        assert!((p.pos.norm() - d).abs() < 1e-6);
        assert!(p.pos.x < -0.9 * d / (1.0 + CHASE_RISE * CHASE_RISE).sqrt() && p.pos.z > 0.0, "behind and above: {:?}", p.pos);
        r.toggle();
        for _ in 0..8 {
            r.update(0.05, ship, level(), false);
        }
        assert_eq!(r.blend, 0.0);
    }

    #[test]
    fn chase_camera_rolls_with_30_percent_of_the_bank() {
        let mut r = CameraRig::new(ViewMode::Chase);
        let banked = Quat::from_euler(0.0, 0.0, deg(70.0));
        let mut p = r.update(0.016, Vec3::ZERO, banked, false);
        for _ in 0..200 {
            p = r.update(0.016, Vec3::ZERO, banked, false);
        }
        // camera roll about its forward axis, + = right
        let right = p.fwd.cross(p.up);
        let roll = (-right.z).atan2(p.up.z);
        assert!((roll - deg(70.0) * ROLL_FOLLOW).abs() < deg(2.0), "camera roll {:.1}", roll.to_degrees());
        // so the aircraft appears banked by the remaining ~70 percent on screen
        let wing = banked.left();
        let on_screen = (wing.dot(p.up)).atan2(-wing.dot(right));
        assert!(on_screen > deg(40.0), "bank on screen {:.1}", on_screen.to_degrees());
    }

    #[test]
    fn free_look_orbits_and_eases_back() {
        let mut r = CameraRig::new(ViewMode::Chase);
        let ship = Vec3::ZERO;
        r.update(0.016, ship, level(), false);
        r.free_look(std::f64::consts::PI, 0.0);
        let p = r.update(0.016, ship, level(), true);
        assert!(p.pos.x > 0.0, "camera in front: {:?}", p.pos);
        assert!(p.fwd.dot(-p.pos.normalized()) > 0.99, "looks at the aircraft");
        for _ in 0..90 {
            r.update(0.016, ship, level(), false);
        }
        let p = r.update(0.016, ship, level(), false);
        assert!(p.pos.x < 0.0 && r.free_yaw.abs() < 0.1, "{:?} yaw {}", p.pos, r.free_yaw);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut r = CameraRig::new(ViewMode::Chase);
        for _ in 0..50 {
            r.zoom_by(1.3);
        }
        assert_eq!(r.zoom, ZOOM_MAX);
        for _ in 0..50 {
            r.zoom_by(0.7);
        }
        assert_eq!(r.zoom, ZOOM_MIN);
    }

    #[test]
    fn chase_camera_lags_behind_turns_and_survives_a_loop() {
        let mut r = CameraRig::new(ViewMode::Chase);
        r.update(0.016, Vec3::ZERO, level(), false);
        let turned = Quat::from_euler(std::f64::consts::FRAC_PI_2, 0.0, 0.0);
        let p = r.update(0.016, Vec3::ZERO, turned, false);
        assert!(p.pos.normalized().dot(-Vec3::Y) < 0.9);
        for _ in 0..300 {
            r.update(0.016, Vec3::ZERO, turned, false);
        }
        let p = r.update(0.016, Vec3::ZERO, turned, false);
        assert!(p.pos.normalized().dot(-Vec3::Y) > 0.95, "{:?}", p.pos);
        // pitch through a full loop: the pose stays finite and orthonormal
        for k in 0..360 {
            let att = Quat::from_euler(0.0, deg(k as f64), 0.0);
            let p = r.update(0.016, Vec3::ZERO, att, false);
            assert!(p.fwd.norm().is_finite() && (p.fwd.norm() - 1.0).abs() < 1e-6 && p.fwd.dot(p.up).abs() < 1e-6, "{k}: {p:?}");
        }
    }

    #[test]
    fn chase_camera_is_level_again_after_full_rolls() {
        let mut r = CameraRig::new(ViewMode::Chase);
        // two full aileron rolls to the right at 200 deg/s, then level flight
        let mut a = 0.0;
        for _ in 0..(3.6 / 0.01) as usize {
            a += deg(200.0) * 0.01;
            r.update(0.01, Vec3::ZERO, Quat::from_euler(0.0, 0.0, a), false);
        }
        let mut p = r.update(0.01, Vec3::ZERO, level(), false);
        for _ in 0..200 {
            p = r.update(0.01, Vec3::ZERO, level(), false);
        }
        let side = p.fwd.cross(p.up);
        assert!(side.z.abs() < 1e-3, "camera still rolled: side {side:?}");
    }
}
