//! 2D N-body gravity simulation.
//!
//! First principles:
//!   F_ij = G * m_i * m_j * (r_j - r_i) / (|r_j - r_i|^2 + eps^2)^(3/2)
//!   a_i  = sum_j F_ij / m_i
//! Integrated with Velocity Verlet (symplectic, 2nd order), so total energy
//! oscillates but does not drift — which is what the energy check verifies.

use crate::vec2::Vec2;

#[derive(Clone, Debug)]
pub struct Body {
    pub name: String,
    pub mass: f64,
    pub pos: Vec2,
    pub vel: Vec2,
    pub glyph: char,
}

#[derive(Clone)]
pub struct World {
    pub bodies: Vec<Body>,
    pub g: f64,
    pub softening: f64,
    pub time: f64,
    acc: Vec<Vec2>,
}

impl World {
    pub fn new(bodies: Vec<Body>, g: f64, softening: f64) -> Self {
        let mut w = Self { acc: vec![Vec2::default(); bodies.len()], bodies, g, softening, time: 0.0 };
        w.acc = w.accelerations();
        w
    }

    /// Add a body to the world and refresh the cached accelerations, so the next
    /// Velocity Verlet step sees the new body's gravity (and the forces on it).
    pub fn add_body(&mut self, body: Body) {
        self.bodies.push(body);
        self.acc = self.accelerations();
    }

    fn accelerations(&self) -> Vec<Vec2> {
        let n = self.bodies.len();
        let eps2 = self.softening * self.softening;
        let mut acc = vec![Vec2::default(); n];
        for i in 0..n {
            for j in (i + 1)..n {
                let d = self.bodies[j].pos - self.bodies[i].pos;
                let r2 = d.norm2() + eps2;
                let inv_r3 = 1.0 / (r2 * r2.sqrt());
                acc[i] += d * (self.g * self.bodies[j].mass * inv_r3);
                acc[j] += d * (-self.g * self.bodies[i].mass * inv_r3);
            }
        }
        acc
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

    pub fn momentum(&self) -> Vec2 {
        self.bodies.iter().fold(Vec2::default(), |p, b| p + b.vel * b.mass)
    }
}

/// A toy solar system in normalized units (G = 1, sun mass = 1000).
pub fn solar_system() -> World {
    let g = 1.0;
    let sun_m = 1000.0;
    let orbit = |name: &str, r: f64, m, glyph| Body {
        name: name.to_string(),
        mass: m,
        pos: Vec2::new(r, 0.0),
        vel: Vec2::new(0.0, (g * sun_m / r).sqrt()), // circular orbit speed
        glyph,
    };
    let mut bodies = vec![
        Body { name: "Sun".into(), mass: sun_m, pos: Vec2::default(), vel: Vec2::default(), glyph: '@' },
        orbit("Mercury", 4.0, 0.05, 'm'),
        orbit("Venus", 7.0, 0.8, 'v'),
        orbit("Earth", 10.0, 1.0, 'e'),
        orbit("Mars", 15.0, 0.1, 'r'),
        orbit("Jupiter", 26.0, 30.0, 'J'),
    ];
    // Remove net momentum so the system's centre of mass stays put.
    let p = bodies.iter().fold(Vec2::default(), |p, b| p + b.vel * b.mass);
    let total_m: f64 = bodies.iter().map(|b| b.mass).sum();
    for b in &mut bodies {
        b.vel = b.vel - p * (1.0 / total_m);
    }
    World::new(bodies, g, 0.01)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn energy_is_conserved() {
        let mut w = solar_system();
        let e0 = w.total_energy();
        for _ in 0..20_000 {
            w.step(0.001);
        }
        let rel = ((w.total_energy() - e0) / e0).abs();
        assert!(rel < 1e-5, "relative energy drift too large: {rel:e}");
    }

    #[test]
    fn momentum_is_conserved() {
        let mut w = solar_system();
        for _ in 0..5_000 {
            w.step(0.001);
        }
        assert!(w.momentum().norm() < 1e-9, "momentum = {:?}", w.momentum());
    }

    #[test]
    fn two_body_circular_orbit_keeps_radius() {
        let g = 1.0;
        let bodies = vec![
            Body { name: "A".into(), mass: 1e6, pos: Vec2::default(), vel: Vec2::default(), glyph: 'A' },
            Body { name: "B".into(), mass: 1e-6, pos: Vec2::new(10.0, 0.0), vel: Vec2::new(0.0, (1e6f64 / 10.0).sqrt()), glyph: 'B' },
        ];
        let mut w = World::new(bodies, g, 0.0);
        for _ in 0..10_000 {
            w.step(1e-5);
        }
        let r = (w.bodies[1].pos - w.bodies[0].pos).norm();
        assert!((r - 10.0).abs() < 1e-3, "radius drifted to {r}");
    }

    #[test]
    fn add_body_updates_forces() {
        let mut w = solar_system();
        let n = w.bodies.len();
        let probe = Body { name: "Probe".into(), mass: 0.5, pos: Vec2::new(0.0, 12.0), vel: Vec2::new(-9.0, 0.0), glyph: '*' };
        w.add_body(probe);
        assert_eq!(w.bodies.len(), n + 1);
        // Cached accelerations must match a fresh computation, including the new body.
        let fresh = w.accelerations();
        assert_eq!(w.acc.len(), n + 1);
        for (a, b) in w.acc.iter().zip(&fresh) {
            assert!((*a - *b).norm() < 1e-12);
        }
        // The probe is pulled towards the Sun (mostly -y).
        assert!(w.acc[n].y < -1.0, "probe acceleration {:?}", w.acc[n]);
        // Energy is still conserved with the extra body.
        let e0 = w.total_energy();
        for _ in 0..10_000 {
            w.step(0.0005);
        }
        let rel = ((w.total_energy() - e0) / e0).abs();
        assert!(rel < 1e-5, "relative energy drift too large: {rel:e}");
    }
}
