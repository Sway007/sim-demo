//! 3D N-body world plus a test-particle ship (used by `orbit-game`).
//!
//! Same first principles and integrator as the 2D core (`sim.rs`):
//!   a_i = sum_j G m_j (r_j - r_i) / (|r_j - r_i|^2 + eps^2)^(3/2)
//! integrated with Velocity Verlet. The ship is a test particle: it feels the
//! gravity of every body but does not pull on them; its thrust is an extra
//! acceleration. Crystals move on analytic circular orbits around the origin
//! (the system's centre of mass) and take no part in the N-body integration.

use crate::vec3::Vec3;

pub const G: f64 = 1.0;
pub const SUN_MASS: f64 = 1000.0;
pub const SOFTENING: f64 = 0.01;
/// Fixed physics step.
pub const DT: f64 = 0.0005;
/// Physics steps per rendered frame at 1x time warp.
pub const STEPS_PER_FRAME: usize = 20;
/// Thrust acceleration (units / time^2). Sun's pull at Earth's orbit is ~10.
pub const THRUST_ACCEL: f64 = 15.0;
/// Crystal pick-up radius.
pub const PICKUP_RADIUS: f64 = 0.8;
/// Distance from the Sun beyond which the ship is lost in deep space.
pub const LOST_DISTANCE: f64 = 70.0;

#[derive(Clone, Debug)]
pub struct Body3 {
    pub name: String,
    pub mass: f64,
    /// Collision (and render) radius.
    pub radius: f64,
    pub pos: Vec3,
    pub vel: Vec3,
}

#[derive(Clone, Debug)]
pub struct World3 {
    pub bodies: Vec<Body3>,
    pub g: f64,
    pub softening: f64,
    pub time: f64,
    acc: Vec<Vec3>,
}

impl World3 {
    pub fn new(bodies: Vec<Body3>, g: f64, softening: f64) -> Self {
        let mut w = Self { acc: Vec::new(), bodies, g, softening, time: 0.0 };
        w.acc = w.accelerations();
        w
    }

    fn accelerations(&self) -> Vec<Vec3> {
        let n = self.bodies.len();
        let eps2 = self.softening * self.softening;
        let mut acc = vec![Vec3::ZERO; n];
        for i in 0..n {
            for j in (i + 1)..n {
                let d = self.bodies[j].pos - self.bodies[i].pos;
                let r2 = d.norm2() + eps2;
                let inv_r3 = 1.0 / (r2 * r2.sqrt());
                acc[i] += d * (self.g * self.bodies[j].mass * inv_r3);
                acc[j] -= d * (self.g * self.bodies[i].mass * inv_r3);
            }
        }
        acc
    }

    /// Gravitational acceleration of a massless test particle at `p`.
    pub fn gravity_at(&self, p: Vec3) -> Vec3 {
        let eps2 = self.softening * self.softening;
        let mut a = Vec3::ZERO;
        for b in &self.bodies {
            let d = b.pos - p;
            let r2 = d.norm2() + eps2;
            a += d * (self.g * b.mass / (r2 * r2.sqrt()));
        }
        a
    }

    /// One Velocity Verlet step.
    pub fn step(&mut self, dt: f64) {
        for (b, a) in self.bodies.iter_mut().zip(&self.acc) {
            b.vel += *a * (0.5 * dt);
            b.pos += b.vel * dt;
        }
        self.acc = self.accelerations();
        for (b, a) in self.bodies.iter_mut().zip(&self.acc) {
            b.vel += *a * (0.5 * dt);
        }
        self.time += dt;
    }

    pub fn kinetic_energy(&self) -> f64 {
        self.bodies.iter().map(|b| 0.5 * b.mass * b.vel.norm2()).sum()
    }

    pub fn potential_energy(&self) -> f64 {
        let eps2 = self.softening * self.softening;
        let mut u = 0.0;
        for i in 0..self.bodies.len() {
            for j in (i + 1)..self.bodies.len() {
                let r = ((self.bodies[j].pos - self.bodies[i].pos).norm2() + eps2).sqrt();
                u -= self.g * self.bodies[i].mass * self.bodies[j].mass / r;
            }
        }
        u
    }

    pub fn total_energy(&self) -> f64 {
        self.kinetic_energy() + self.potential_energy()
    }

    pub fn momentum(&self) -> Vec3 {
        self.bodies.iter().fold(Vec3::ZERO, |p, b| p + b.vel * b.mass)
    }

    /// Index of the body whose collision sphere contains `p`, if any.
    pub fn collision(&self, p: Vec3) -> Option<usize> {
        self.bodies.iter().position(|b| (p - b.pos).norm2() < b.radius * b.radius)
    }

    /// Nearest body to `p` measured to its surface: (index, altitude).
    pub fn nearest_surface(&self, p: Vec3) -> (usize, f64) {
        let mut best = (0, f64::INFINITY);
        for (i, b) in self.bodies.iter().enumerate() {
            let alt = (p - b.pos).norm() - b.radius;
            if alt < best.1 {
                best = (i, alt);
            }
        }
        best
    }

    pub fn sun(&self) -> &Body3 {
        &self.bodies[0]
    }
}

/// Orthonormal basis (node direction, in-plane perpendicular) of an orbital
/// plane with inclination `incl` and longitude of ascending node `node` (radians).
/// The plane normal is `n × m`; for incl = 0 it is +z (prograde = counter-clockwise).
pub fn plane_basis(incl: f64, node: f64) -> (Vec3, Vec3) {
    let n = Vec3::new(node.cos(), node.sin(), 0.0);
    let m = Vec3::new(-node.sin() * incl.cos(), node.cos() * incl.cos(), incl.sin());
    (n, m)
}

/// Position and velocity on a circular orbit of radius `r` around a mass `m`
/// at argument of latitude `u`, in the plane (`incl`, `node`).
pub fn circular_state(m: f64, r: f64, incl: f64, node: f64, u: f64) -> (Vec3, Vec3) {
    let (n, p) = plane_basis(incl, node);
    let v = (G * m / r).sqrt();
    (n * (r * u.cos()) + p * (r * u.sin()), (n * -u.sin() + p * u.cos()) * v)
}

/// Static description of a planet in the 3D toy solar system.
pub struct PlanetDef {
    pub name: &'static str,
    pub mass: f64,
    pub orbit_radius: f64,
    pub radius: f64,
    pub incl_deg: f64,
    pub node_deg: f64,
    /// Initial argument of latitude (phase along the orbit).
    pub phase_deg: f64,
}

pub const SUN_RADIUS: f64 = 1.6;

/// Masses and orbit radii as in the 2D `solar_system()`; small inclinations.
pub const PLANETS: [PlanetDef; 5] = [
    PlanetDef { name: "Mercury", mass: 0.05, orbit_radius: 4.0, radius: 0.25, incl_deg: 7.0, node_deg: 48.0, phase_deg: 0.0 },
    PlanetDef { name: "Venus", mass: 0.8, orbit_radius: 7.0, radius: 0.45, incl_deg: 3.4, node_deg: 76.0, phase_deg: 120.0 },
    PlanetDef { name: "Earth", mass: 1.0, orbit_radius: 10.0, radius: 0.5, incl_deg: 0.0, node_deg: 0.0, phase_deg: 0.0 },
    PlanetDef { name: "Mars", mass: 0.1, orbit_radius: 15.0, radius: 0.4, incl_deg: 1.9, node_deg: 49.0, phase_deg: 200.0 },
    PlanetDef { name: "Jupiter", mass: 30.0, orbit_radius: 26.0, radius: 0.9, incl_deg: 1.3, node_deg: 100.0, phase_deg: 160.0 },
];

/// Index of Earth in the world's body list (Sun is 0).
pub const EARTH: usize = 3;

/// The 3D toy solar system: Sun + 5 planets on slightly inclined circular
/// orbits, with the net momentum removed so the centre of mass stays put.
pub fn solar_system_3d() -> World3 {
    let mut bodies =
        vec![Body3 { name: "Sun".into(), mass: SUN_MASS, radius: SUN_RADIUS, pos: Vec3::ZERO, vel: Vec3::ZERO }];
    for p in &PLANETS {
        let (pos, vel) = circular_state(
            SUN_MASS,
            p.orbit_radius,
            p.incl_deg.to_radians(),
            p.node_deg.to_radians(),
            p.phase_deg.to_radians(),
        );
        bodies.push(Body3 { name: p.name.into(), mass: p.mass, radius: p.radius, pos, vel });
    }
    let p = bodies.iter().fold(Vec3::ZERO, |p, b| p + b.vel * b.mass);
    let total_m: f64 = bodies.iter().map(|b| b.mass).sum();
    for b in &mut bodies {
        b.vel -= p / total_m;
    }
    World3::new(bodies, G, SOFTENING)
}

/// Massless ship.
#[derive(Clone, Copy, Debug)]
pub struct Ship {
    pub pos: Vec3,
    pub vel: Vec3,
    /// Gravitational acceleration at `pos` (cached for Velocity Verlet).
    pub grav: Vec3,
}

/// The N-body world together with the test-particle ship, advanced in lock-step.
#[derive(Clone, Debug)]
pub struct Space {
    pub world: World3,
    pub ship: Ship,
}

impl Space {
    pub fn new(world: World3, pos: Vec3, vel: Vec3) -> Self {
        let grav = world.gravity_at(pos);
        Self { world, ship: Ship { pos, vel, grav } }
    }

    /// One synchronous Velocity Verlet step; `thrust` is an extra acceleration on
    /// the ship, held constant over the step.
    pub fn step(&mut self, dt: f64, thrust: Vec3) {
        let s = &mut self.ship;
        s.vel += (s.grav + thrust) * (0.5 * dt);
        s.pos += s.vel * dt;
        self.world.step(dt);
        s.grav = self.world.gravity_at(s.pos);
        s.vel += (s.grav + thrust) * (0.5 * dt);
    }

    /// Distance of the ship from the Sun.
    pub fn sun_distance(&self) -> f64 {
        (self.ship.pos - self.world.sun().pos).norm()
    }
}

/// A crystal on an analytic circular orbit around the origin.
#[derive(Clone, Copy, Debug)]
pub struct CrystalOrbit {
    pub radius: f64,
    pub incl: f64,
    pub node: f64,
    pub phase0: f64,
}

impl CrystalOrbit {
    /// Construct from degrees.
    pub fn deg(radius: f64, incl_deg: f64, node_deg: f64, phase_deg: f64) -> Self {
        Self { radius, incl: incl_deg.to_radians(), node: node_deg.to_radians(), phase0: phase_deg.to_radians() }
    }
    pub fn angular_speed(&self) -> f64 {
        (G * SUN_MASS / (self.radius * self.radius * self.radius)).sqrt()
    }
    pub fn pos(&self, t: f64) -> Vec3 {
        let (n, m) = plane_basis(self.incl, self.node);
        let u = self.phase0 + self.angular_speed() * t;
        n * (self.radius * u.cos()) + m * (self.radius * u.sin())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_is_conserved_inclined_3d() {
        let mut w = solar_system_3d();
        // The system really is three-dimensional.
        assert!(w.bodies.iter().any(|b| b.pos.z.abs() > 0.1 || b.vel.z.abs() > 0.1));
        let e0 = w.total_energy();
        for _ in 0..40_000 {
            w.step(DT);
        }
        let rel = ((w.total_energy() - e0) / e0).abs();
        assert!(rel < 1e-6, "relative energy drift too large: {rel:e}");
    }

    #[test]
    fn momentum_stays_zero() {
        let mut w = solar_system_3d();
        assert!(w.momentum().norm() < 1e-12);
        for _ in 0..10_000 {
            w.step(DT);
        }
        assert!(w.momentum().norm() < 1e-9, "momentum = {:?}", w.momentum());
    }

    #[test]
    fn ship_circular_orbit_keeps_radius() {
        // Sun alone; ship on an inclined circular orbit.
        let sun = Body3 { name: "Sun".into(), mass: SUN_MASS, radius: SUN_RADIUS, pos: Vec3::ZERO, vel: Vec3::ZERO };
        let world = World3::new(vec![sun], G, SOFTENING);
        let (p, v) = circular_state(SUN_MASS, 11.0, 0.3, 1.0, 0.5);
        let mut s = Space::new(world, p, v);
        let period = 2.0 * std::f64::consts::PI * (11.0f64.powi(3) / SUN_MASS).sqrt();
        let steps = (period / DT) as usize; // about one revolution
        let mut max_err: f64 = 0.0;
        for _ in 0..steps {
            s.step(DT, Vec3::ZERO);
            max_err = max_err.max((s.ship.pos.norm() - 11.0).abs());
        }
        assert!(max_err < 2e-3, "radius error {max_err}");
        // Back near the start after one period (orbit closes).
        assert!((s.ship.pos - p).norm() < 0.05, "orbit did not close: {:?} vs {:?}", s.ship.pos, p);
    }

    #[test]
    fn thrust_adds_delta_v() {
        let world = World3::new(vec![], G, SOFTENING);
        let mut s = Space::new(world, Vec3::ZERO, Vec3::ZERO);
        for _ in 0..1000 {
            s.step(DT, Vec3::X * THRUST_ACCEL);
        }
        assert!((s.ship.vel.x - THRUST_ACCEL * 1000.0 * DT).abs() < 1e-9);
    }

    #[test]
    fn crystal_orbit_radius_constant() {
        let c = CrystalOrbit::deg(12.0, 20.0, 35.0, 80.0);
        let period = 2.0 * std::f64::consts::PI / c.angular_speed();
        for k in 0..100 {
            let t = k as f64 * 0.37;
            assert!((c.pos(t).norm() - 12.0).abs() < 1e-9);
        }
        assert!((c.pos(period) - c.pos(0.0)).norm() < 1e-9);
        // Inclination: max height above the ecliptic = r sin(i).
        let zmax = (0..1000).map(|k| c.pos(k as f64 * period / 1000.0).z).fold(f64::MIN, f64::max);
        assert!((zmax - 12.0 * 20f64.to_radians().sin()).abs() < 1e-3);
    }

    #[test]
    fn collision_detection() {
        let w = solar_system_3d();
        let earth = w.bodies[EARTH].pos;
        assert_eq!(w.collision(earth + Vec3::new(0.3, 0.2, 0.0)), Some(EARTH));
        assert_eq!(w.collision(earth + Vec3::new(0.6, 0.0, 0.0)), None);
        assert_eq!(w.collision(Vec3::new(0.0, 0.0, 1.5)), Some(0));
        assert_eq!(w.collision(Vec3::new(0.0, 0.0, 1.7)), None);
        let (i, alt) = w.nearest_surface(earth + Vec3::new(0.0, 0.0, 2.0));
        assert_eq!(i, EARTH);
        assert!((alt - 1.5).abs() < 1e-9);
    }
}
