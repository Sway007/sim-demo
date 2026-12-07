//! The Kronos system: the battlefield of "Orbit Hunter" (`orbit-game`).
//!
//! A gas giant (Kronos, mass 200) with two moons is integrated as a real N-body
//! system with Velocity Verlet (`sim3d::World3`). Everything else — the player's
//! ship, enemy drones, plasma bolts, torpedoes and pick-ups — is a *test
//! particle*: it feels the gravity of every body but pulls on nothing. Test
//! particles are advanced in lock-step with the bodies (kick, drift, world step,
//! kick), so a predicted trajectory computed on a copy of the world reproduces
//! the real flight exactly. Spec: docs/GAME_DESIGN.md §2.

use crate::sim3d::{circular_state, Body3, World3};
use crate::vec3::Vec3;

pub const G: f64 = 1.0;
pub const SOFTENING: f64 = 0.01;
/// Fixed physics step (simulation time units).
pub const DT: f64 = 0.0005;
/// Simulation time units per real second. The design's starting value is 0.15;
/// 0.25 makes combat manoeuvres take seconds instead of tens of seconds while a
/// low orbit (r = 4.5, period ≈ 4.2) still takes ≈ 17 s, so the curvature of
/// every trajectory stays obvious.
pub const TIME_SCALE: f64 = 0.25;
/// Real seconds represented by one physics step.
pub const REAL_PER_STEP: f64 = DT / TIME_SCALE;

pub const KRONOS_MASS: f64 = 200.0;
pub const KRONOS_RADIUS: f64 = 2.0;
/// Body indices in the world.
pub const KRONOS: usize = 0;
pub const EOS: usize = 1;
pub const TALOS: usize = 2;

/// Player start: circular orbit of this radius around Kronos, in its equator.
pub const START_RADIUS: f64 = 4.5;
/// Start phase; the moons start at 0° (Eos) and 140° (Talos), well away.
pub const START_PHASE_DEG: f64 = 215.0;
/// Beyond this distance from Kronos the "lost in deep space" countdown runs.
pub const LOST_RADIUS: f64 = 40.0;
/// Real seconds beyond `LOST_RADIUS` before the ship counts as lost.
pub const LOST_GRACE: f64 = 5.0;

pub struct MoonDef {
    pub name: &'static str,
    pub mass: f64,
    pub radius: f64,
    pub orbit_radius: f64,
    pub incl_deg: f64,
    pub node_deg: f64,
    pub phase_deg: f64,
}

pub const MOONS: [MoonDef; 2] = [
    MoonDef { name: "Eos", mass: 1.0, radius: 0.35, orbit_radius: 7.0, incl_deg: 0.0, node_deg: 0.0, phase_deg: 0.0 },
    MoonDef { name: "Talos", mass: 0.5, radius: 0.25, orbit_radius: 11.0, incl_deg: 8.0, node_deg: 30.0, phase_deg: 140.0 },
];

/// Kronos at the origin plus its moons on circular orbits, net momentum removed.
pub fn kronos_system() -> World3 {
    let mut bodies =
        vec![Body3 { name: "Kronos".into(), mass: KRONOS_MASS, radius: KRONOS_RADIUS, pos: Vec3::ZERO, vel: Vec3::ZERO }];
    for m in &MOONS {
        let (pos, vel) = circular_state(
            KRONOS_MASS + m.mass,
            m.orbit_radius,
            m.incl_deg.to_radians(),
            m.node_deg.to_radians(),
            m.phase_deg.to_radians(),
        );
        bodies.push(Body3 { name: m.name.into(), mass: m.mass, radius: m.radius, pos, vel });
    }
    let p = bodies.iter().fold(Vec3::ZERO, |p, b| p + b.vel * b.mass);
    let total: f64 = bodies.iter().map(|b| b.mass).sum();
    for b in &mut bodies {
        b.vel -= p / total;
    }
    World3::new(bodies, G, SOFTENING)
}

/// A massless particle moved by gravity plus an optional own acceleration.
#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub pos: Vec3,
    pub vel: Vec3,
    /// Gravitational acceleration at `pos` (cached for Velocity Verlet).
    pub grav: Vec3,
}

impl Particle {
    pub fn new(world: &World3, pos: Vec3, vel: Vec3) -> Self {
        Self { pos, vel, grav: world.gravity_at(pos) }
    }
    /// First half of a Velocity Verlet step (half kick + drift), before the world steps.
    pub fn pre(&mut self, dt: f64, accel: Vec3) {
        self.vel += (self.grav + accel) * (0.5 * dt);
        self.pos += self.vel * dt;
    }
    /// Second half (new gravity + half kick), after the world has stepped.
    pub fn post(&mut self, world: &World3, dt: f64, accel: Vec3) {
        self.grav = world.gravity_at(self.pos);
        self.vel += (self.grav + accel) * (0.5 * dt);
    }
}

/// One coasting lock-step of the world and a single particle.
pub fn step_with(world: &mut World3, p: &mut Particle, dt: f64) {
    p.pre(dt, Vec3::ZERO);
    world.step(dt);
    p.post(world, dt, Vec3::ZERO);
}

/// Specific orbital energy of a particle relative to body `b` (two-body approximation).
pub fn orbital_energy(world: &World3, b: usize, pos: Vec3, vel: Vec3) -> f64 {
    let body = &world.bodies[b];
    0.5 * (vel - body.vel).norm2() - world.g * body.mass / (pos - body.pos).norm()
}

/// Body whose gravity dominates at `p`: a moon inside its Hill sphere, else Kronos.
pub fn dominant_body(world: &World3, p: Vec3) -> usize {
    let k = &world.bodies[KRONOS];
    for (i, m) in world.bodies.iter().enumerate().skip(1) {
        let a = (m.pos - k.pos).norm();
        let hill = a * (m.mass / (3.0 * k.mass)).cbrt();
        if (p - m.pos).norm() < hill {
            return i;
        }
    }
    KRONOS
}

/// Velocity of a circular orbit around body `b` through `pos`, in the plane of
/// the current relative motion (used by the X brake).
pub fn circular_velocity(world: &World3, b: usize, pos: Vec3, vel: Vec3) -> Vec3 {
    let body = &world.bodies[b];
    let r = pos - body.pos;
    let v = vel - body.vel;
    let rn = r.norm().max(1e-9);
    let mut h = r.cross(v);
    if h.norm() < 1e-9 {
        h = r.cross(Vec3::Z);
        if h.norm() < 1e-9 {
            h = r.cross(Vec3::X);
        }
    }
    let dir = h.cross(r).normalized();
    body.vel + dir * (world.g * body.mass / rn).sqrt()
}

/// Player start state: circular equatorial orbit of radius `START_RADIUS`.
pub fn start_state(world: &World3) -> (Vec3, Vec3) {
    let k = &world.bodies[KRONOS];
    let (p, v) = circular_state(k.mass, START_RADIUS, 0.0, 0.0, START_PHASE_DEG.to_radians());
    (k.pos + p, k.vel + v)
}

/// A predicted ballistic trajectory.
#[derive(Clone, Debug, Default)]
pub struct Path {
    /// Sampled positions (first = start).
    pub points: Vec<Vec3>,
    /// Impact point and body, if the particle hits a body within the horizon.
    pub impact: Option<(Vec3, usize)>,
}

/// Predict a coasting particle `steps` steps ahead on a copy of the world (the
/// bodies move too), sampling every `every` steps.
pub fn predict_path(world: &World3, start: Particle, steps: usize, every: usize) -> Path {
    let mut w = world.clone();
    let mut p = start;
    let mut points = vec![p.pos];
    for k in 1..=steps {
        step_with(&mut w, &mut p, DT);
        if let Some(b) = w.collision(p.pos) {
            points.push(p.pos);
            return Path { points, impact: Some((p.pos, b)) };
        }
        if k % every.max(1) == 0 {
            points.push(p.pos);
        }
    }
    Path { points, impact: None }
}

/// Number of physics steps for `real_seconds` of real time.
pub fn steps_for(real_seconds: f64) -> usize {
    (real_seconds / REAL_PER_STEP).round() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_layout_matches_spec() {
        let w = kronos_system();
        assert_eq!(w.bodies.len(), 3);
        assert_eq!(w.bodies[KRONOS].mass, 200.0);
        assert_eq!(w.bodies[KRONOS].radius, 2.0);
        assert!(w.momentum().norm() < 1e-12);
        let eos = (w.bodies[EOS].pos - w.bodies[KRONOS].pos).norm();
        let talos = (w.bodies[TALOS].pos - w.bodies[KRONOS].pos).norm();
        assert!((eos - 7.0).abs() < 0.05 && (talos - 11.0).abs() < 0.05, "{eos} {talos}");
        // Talos is inclined by 8 degrees.
        let h = (w.bodies[TALOS].pos - w.bodies[KRONOS].pos).cross(w.bodies[TALOS].vel - w.bodies[KRONOS].vel);
        let incl = (h.z / h.norm()).acos().to_degrees();
        assert!((incl - 8.0).abs() < 0.1, "incl {incl}");
        assert!((REAL_PER_STEP - 0.002).abs() < 1e-12);
    }

    #[test]
    fn arena_is_stable_for_100_time_units() {
        let mut w = kronos_system();
        let (p0, v0) = start_state(&w);
        let mut ship = Particle::new(&w, p0, v0);
        let e0 = w.total_energy();
        let a0: Vec<f64> = (1..3).map(|i| (w.bodies[i].pos - w.bodies[0].pos).norm()).collect();
        let steps = (100.0 / DT) as usize;
        let (mut rmin, mut rmax) = (f64::MAX, 0.0f64);
        for _ in 0..steps {
            step_with(&mut w, &mut ship, DT);
            assert_eq!(w.collision(ship.pos), None, "ship crashed at t = {}", w.time);
            for i in 1..3 {
                let d = (w.bodies[i].pos - w.bodies[0].pos).norm();
                assert!((d - a0[i - 1]).abs() < 0.8, "moon {i} drifted to r = {d}");
            }
            let r = (ship.pos - w.bodies[0].pos).norm();
            rmin = rmin.min(r);
            rmax = rmax.max(r);
        }
        let drift = ((w.total_energy() - e0) / e0).abs();
        assert!(drift < 1e-7, "N-body energy drift {drift:e}");
        // r = 4.5 sits close to the 2:1 resonance with Eos (period ratio 1.94), so
        // the orbit breathes, but it stays well clear of Kronos and bound.
        println!("start orbit over 100 time units: r in {rmin:.2}..{rmax:.2}");
        assert!(rmin > 3.0 && rmax < 6.0, "ship radius range {rmin}..{rmax}");
        assert!(orbital_energy(&w, KRONOS, ship.pos, ship.vel) < 0.0);
    }

    #[test]
    fn prediction_matches_real_flight_and_detects_impact() {
        let w0 = kronos_system();
        let (p0, v0) = start_state(&w0);
        let start = Particle::new(&w0, p0, v0 * 0.9 + p0.normalized() * 0.5);
        let path = predict_path(&w0, start, 4000, 100);
        assert_eq!(path.points.len(), 41);
        let mut w = w0.clone();
        let mut p = start;
        for k in 1..=4000 {
            step_with(&mut w, &mut p, DT);
            if k % 100 == 0 {
                assert_eq!(p.pos, path.points[k / 100], "step {k}");
            }
        }
        // Dropped from rest just above Kronos: falls in.
        let drop = Particle::new(&w0, Vec3::new(0.0, 0.0, 2.5), Vec3::ZERO);
        let path = predict_path(&w0, drop, 4000, 50);
        let (at, b) = path.impact.expect("impact");
        assert_eq!(b, KRONOS);
        assert!(at.norm() < KRONOS_RADIUS + 1e-3);
    }

    #[test]
    fn dominant_body_and_circular_velocity() {
        let w = kronos_system();
        let eos = w.bodies[EOS].pos;
        assert_eq!(dominant_body(&w, eos + Vec3::new(0.5, 0.0, 0.0)), EOS);
        assert_eq!(dominant_body(&w, eos + Vec3::new(1.5, 0.0, 0.0)), KRONOS);
        let (p, v) = start_state(&w);
        let vc = circular_velocity(&w, KRONOS, p, v * 1.3);
        assert!((vc - v).norm() < 1e-3, "{vc:?} vs {v:?}");
    }
}
