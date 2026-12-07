//! Camera rig of `orbit-game`: cockpit (first person) and free third-person
//! chase view, with a smooth transition between them, a lagging chase camera,
//! Alt / middle-mouse free look that eases back, and zoom. Pure math (no
//! rendering) so the state machine is unit-tested.

use crate::combat::{rotate_about, Attitude};
use crate::vec3::Vec3;

/// Rough length of the player's ship (nose to nozzles), simulation units.
pub const SHIP_LENGTH: f64 = 0.56;
/// Duration of the cockpit <-> chase transition (real seconds).
pub const TRANSITION: f64 = 0.4;
/// Chase distance limits and default, in ship lengths.
pub const ZOOM_MIN: f64 = 1.5;
pub const ZOOM_MAX: f64 = 12.0;
pub const ZOOM_DEFAULT: f64 = 3.2;
/// How fast the chase camera follows the ship's orientation (1/s).
pub const LAG_RATE: f64 = 7.0;
/// How fast a released free look eases back behind the ship (1/s).
pub const FREE_RETURN_RATE: f64 = 4.0;
/// Height of the chase camera above the ship's axis, relative to the distance.
pub const CHASE_RISE: f64 = 0.28;
/// Distance ahead of the nose where the laser beams converge (crosshair point).
pub const CONVERGE: f64 = 8.0;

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
    /// Chase distance in ship lengths.
    pub zoom: f64,
    /// Free-look orbit angles around the ship (radians).
    pub free_yaw: f64,
    pub free_pitch: f64,
    lag: Option<Attitude>,
}

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

impl CameraRig {
    pub fn new(mode: ViewMode) -> Self {
        let blend = if mode == ViewMode::Chase { 1.0 } else { 0.0 };
        Self { mode, blend, zoom: ZOOM_DEFAULT, free_yaw: 0.0, free_pitch: 0.0, lag: None }
    }

    pub fn toggle(&mut self) {
        self.mode = if self.mode == ViewMode::Cockpit { ViewMode::Chase } else { ViewMode::Cockpit };
    }

    /// Eased transition amount (0 cockpit .. 1 chase).
    pub fn eased(&self) -> f64 {
        smoothstep(self.blend)
    }

    /// Multiply the chase distance (wheel), clamped to the zoom range.
    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    }

    pub fn distance(&self) -> f64 {
        self.zoom * SHIP_LENGTH
    }

    /// Free look: orbit the camera around the ship (does not steer the ship).
    pub fn free_look(&mut self, dyaw: f64, dpitch: f64) {
        self.free_yaw = (self.free_yaw + dyaw).rem_euclid(std::f64::consts::TAU);
        if self.free_yaw > std::f64::consts::PI {
            self.free_yaw -= std::f64::consts::TAU;
        }
        self.free_pitch = (self.free_pitch + dpitch).clamp(-1.45, 1.45);
    }

    /// Advance by `dt` real seconds and return the camera pose. `free_held`:
    /// free look is active (Alt / middle mouse), otherwise it eases back.
    pub fn update(&mut self, dt: f64, ship: Vec3, att: &Attitude, free_held: bool) -> Pose {
        let target = if self.mode == ViewMode::Chase { 1.0 } else { 0.0 };
        let step = dt / TRANSITION;
        self.blend = if self.blend < target { (self.blend + step).min(target) } else { (self.blend - step).max(target) };
        if !free_held {
            let k = (-FREE_RETURN_RATE * dt).exp();
            self.free_yaw *= k;
            self.free_pitch *= k;
        }
        // lagging orientation for the chase camera
        let lag = match self.lag {
            None => *att,
            Some(l) => {
                let k = 1.0 - (-LAG_RATE * dt).exp();
                Attitude::new(l.fwd + (att.fwd - l.fwd) * k, l.up + (att.up - l.up) * k)
            }
        };
        self.lag = Some(lag);
        let cockpit = Pose { pos: ship, fwd: att.fwd, up: att.up };
        let chase = self.chase_pose(ship, &lag);
        let s = self.eased();
        if s <= 0.0 {
            return cockpit;
        }
        if s >= 1.0 {
            return chase;
        }
        let fwd = (cockpit.fwd * (1.0 - s) + chase.fwd * s).normalized();
        let a = Attitude::new(fwd, cockpit.up * (1.0 - s) + chase.up * s);
        Pose { pos: cockpit.pos * (1.0 - s) + chase.pos * s, fwd: a.fwd, up: a.up }
    }

    fn chase_pose(&self, ship: Vec3, lag: &Attitude) -> Pose {
        let d = self.distance();
        let back = (-lag.fwd + lag.up * CHASE_RISE).normalized();
        let mut off = rotate_about(back, lag.up, self.free_yaw);
        let side = off.cross(lag.up).normalized();
        if side != Vec3::ZERO {
            off = rotate_about(off, side, self.free_pitch);
        }
        let pos = ship + off * d;
        // look a little ahead of the ship so the crosshair sits near the centre;
        // while orbiting freely look at the ship itself
        let free = ((self.free_yaw.abs() + self.free_pitch.abs()) / 0.5).min(1.0);
        let look = ship + lag.fwd * (d * 0.55 * (1.0 - free));
        let fwd = (look - pos).normalized();
        let up_hint = if free > 0.5 { rotate_about(lag.up, side, self.free_pitch) } else { lag.up };
        let a = Attitude::new(fwd, up_hint);
        Pose { pos, fwd: a.fwd, up: a.up }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att() -> Attitude {
        Attitude::new(Vec3::X, Vec3::Z)
    }

    #[test]
    fn cockpit_pose_is_the_ship() {
        let mut r = CameraRig::new(ViewMode::Cockpit);
        let p = r.update(0.016, Vec3::new(1.0, 2.0, 3.0), &att(), false);
        assert_eq!(p.pos, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(p.fwd, Vec3::X);
    }

    #[test]
    fn toggle_transitions_smoothly_in_0_4_s() {
        let mut r = CameraRig::new(ViewMode::Cockpit);
        let ship = Vec3::ZERO;
        r.update(0.1, ship, &att(), false);
        r.toggle();
        assert_eq!(r.mode, ViewMode::Chase);
        let mut last = 0.0f64;
        let mut t = 0.0f64;
        while t < 0.4 - 1e-9 {
            let p = r.update(0.05, ship, &att(), false);
            t += 0.05;
            let behind = -p.pos.dot(Vec3::X);
            assert!(behind >= last - 1e-12, "camera must move back monotonically");
            last = behind;
            if (t - 0.2).abs() < 1e-9 {
                assert!(r.blend > 0.4 && r.blend < 0.6, "half way at 0.2 s: {}", r.blend);
            }
        }
        assert!((r.blend - 1.0).abs() < 1e-9);
        let p = r.update(0.05, ship, &att(), false);
        let d = r.distance();
        assert!((p.pos.norm() - d).abs() < 1e-9);
        assert!(p.pos.x < -0.9 * d / (1.0 + CHASE_RISE * CHASE_RISE).sqrt() && p.pos.z > 0.0, "behind and above: {:?}", p.pos);
        // back to the cockpit
        r.toggle();
        for _ in 0..8 {
            r.update(0.05, ship, &att(), false);
        }
        assert_eq!(r.blend, 0.0);
        assert_eq!(r.update(0.05, ship, &att(), false).pos, ship);
    }

    #[test]
    fn free_look_orbits_and_eases_back() {
        let mut r = CameraRig::new(ViewMode::Chase);
        let ship = Vec3::ZERO;
        r.update(0.016, ship, &att(), false);
        r.free_look(std::f64::consts::PI, 0.0); // look at the ship from the front
        let p = r.update(0.016, ship, &att(), true);
        assert!(p.pos.x > 0.0, "camera in front of the ship: {:?}", p.pos);
        assert!(p.fwd.dot(-p.pos.normalized()) > 0.99, "looks at the ship");
        r.free_look(0.0, -1.2); // below
        let p = r.update(0.016, ship, &att(), true);
        assert!(p.pos.z < 0.0, "camera below: {:?}", p.pos);
        // released: eases back behind within about a second
        for _ in 0..90 {
            r.update(0.016, ship, &att(), false);
        }
        let p = r.update(0.016, ship, &att(), false);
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
        assert!((r.distance() - ZOOM_MIN * SHIP_LENGTH).abs() < 1e-12);
    }

    #[test]
    fn chase_camera_lags_behind_turns() {
        let mut r = CameraRig::new(ViewMode::Chase);
        let ship = Vec3::ZERO;
        r.update(0.016, ship, &att(), false);
        let turned = Attitude::new(Vec3::Y, Vec3::Z);
        let p = r.update(0.016, ship, &turned, false);
        // after one frame the camera has not swung fully behind the new heading
        assert!(p.pos.normalized().dot(-Vec3::Y) < 0.9);
        for _ in 0..200 {
            r.update(0.016, ship, &turned, false);
        }
        let p = r.update(0.016, ship, &turned, false);
        assert!(p.pos.normalized().dot(-Vec3::Y) > 0.95, "{:?}", p.pos);
    }
}
