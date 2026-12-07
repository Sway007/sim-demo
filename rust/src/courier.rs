//! Game rules of "Orbit Courier" (levels, fuel, pick-ups, crashes, trajectory
//! prediction), independent of any rendering so they can be unit-tested.

use crate::sim3d::{
    solar_system_3d, CrystalOrbit, Space, DT, EARTH, LOST_DISTANCE, PICKUP_RADIUS, SUN_MASS, THRUST_ACCEL,
};
use crate::vec3::Vec3;

pub const CRYSTAL_SCORE: u32 = 100;
pub const FUEL_BONUS_PER_UNIT: f64 = 10.0;
/// Start orbit radius and phase offset relative to Earth.
///
/// The ship starts 40 degrees *behind* Earth. Earth's inner orbit is faster, so it
/// pulls away and the first close approach (about 1.5 units) only happens after
/// ~45 time units. Starting 40 degrees ahead would let Earth overtake the ship at
/// ~1 unit after ~5 time units, which kicks it into an orbit that hits Earth at
/// t = 33 (see `start_orbit_is_stable_for_60_time_units`).
pub const START_RADIUS: f64 = 11.0;
pub const START_LEAD_DEG: f64 = -40.0;
/// How far ahead the predicted trajectory looks (time units).
pub const PREDICT_HORIZON: f64 = 4.0;

pub struct LevelDef {
    pub name: &'static str,
    pub crystals: Vec<CrystalOrbit>,
    pub fuel: f64,
}

/// The three levels, in order.
pub fn levels() -> Vec<LevelDef> {
    vec![
        LevelDef {
            name: "First Orbit",
            // r 9-13, flat, spread in phase. The ship starts at phase -40 deg, r = 11:
            // the first two can be reached by coasting or a tiny burn, the rest need
            // proper transfers (Hohmann 11 -> 13 costs only ~0.8 dv).
            crystals: vec![
                CrystalOrbit::deg(11.5, 0.0, 0.0, 350.0),
                CrystalOrbit::deg(10.5, 0.0, 0.0, 280.0),
                CrystalOrbit::deg(12.3, 0.0, 0.0, 60.0),
                CrystalOrbit::deg(13.0, 0.0, 0.0, 120.0),
                CrystalOrbit::deg(9.0, 0.0, 0.0, 200.0),
            ],
            fuel: 40.0,
        },
        LevelDef {
            name: "Slingshot",
            // r 20-27 near Jupiter's orbit, small inclinations.
            crystals: vec![
                CrystalOrbit::deg(20.0, 2.0, 30.0, 100.0),
                CrystalOrbit::deg(23.0, 3.0, 120.0, 200.0),
                CrystalOrbit::deg(24.5, 1.5, 60.0, 300.0),
                CrystalOrbit::deg(27.0, 2.5, 200.0, 20.0),
            ],
            fuel: 45.0,
        },
        LevelDef {
            name: "Inclination",
            // inclinations 10-25 deg; two close to Mercury / the Sun (r 5-6).
            crystals: vec![
                CrystalOrbit::deg(5.5, 15.0, 30.0, 90.0),
                CrystalOrbit::deg(6.0, 20.0, 200.0, 250.0),
                CrystalOrbit::deg(11.0, 10.0, 40.0, 120.0),
                CrystalOrbit::deg(13.0, 25.0, 300.0, 0.0),
                CrystalOrbit::deg(9.0, 18.0, 120.0, 200.0),
            ],
            fuel: 50.0,
        },
    ]
}

/// Start state: circular orbit of radius 11 around the Sun, in the ecliptic,
/// 40 degrees behind Earth (prograde, same sense as the planets).
pub fn start_space() -> Space {
    let world = solar_system_3d();
    let sun = world.sun().clone();
    let e = world.bodies[EARTH].pos - sun.pos;
    let lon = e.y.atan2(e.x) + START_LEAD_DEG.to_radians();
    let dir = Vec3::new(lon.cos(), lon.sin(), 0.0);
    let tangent = Vec3::new(-lon.sin(), lon.cos(), 0.0);
    let v = (SUN_MASS * world.g / START_RADIUS).sqrt();
    Space::new(world, sun.pos + dir * START_RADIUS, sun.vel + tangent * v)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Flying,
    /// Crashed into the named body.
    Crashed(String),
    /// Drifted beyond `LOST_DISTANCE` from the Sun.
    Lost,
    /// All crystals collected.
    Complete,
}

#[derive(Clone)]
pub struct Mission {
    pub level: usize,
    pub name: &'static str,
    pub space: Space,
    pub crystals: Vec<CrystalOrbit>,
    pub collected: Vec<bool>,
    pub fuel: f64,
    pub fuel_max: f64,
    /// Points earned in this level from crystals (bonus is added on completion).
    pub crystal_points: u32,
    pub status: Status,
}

/// Result of a trajectory prediction.
pub struct Prediction {
    /// Sampled future ship positions (first = current position).
    pub points: Vec<Vec3>,
    /// Where and into what the ship would crash (None = no crash in horizon).
    pub impact: Option<(Vec3, String)>,
    /// Predicted pick-ups: (crystal index, position).
    pub pickups: Vec<(usize, Vec3)>,
}

impl Mission {
    pub fn new(level: usize) -> Self {
        let def = levels().into_iter().nth(level).expect("level index");
        let n = def.crystals.len();
        Self {
            level,
            name: def.name,
            space: start_space(),
            crystals: def.crystals,
            collected: vec![false; n],
            fuel: def.fuel,
            fuel_max: def.fuel,
            crystal_points: 0,
            status: Status::Flying,
        }
    }

    pub fn time(&self) -> f64 {
        self.space.world.time
    }

    pub fn crystal_pos(&self, i: usize) -> Vec3 {
        self.crystals[i].pos(self.time())
    }

    pub fn collected_count(&self) -> usize {
        self.collected.iter().filter(|c| **c).count()
    }

    /// Bonus for remaining fuel (awarded when the level is completed).
    pub fn fuel_bonus(&self) -> u32 {
        (self.fuel * FUEL_BONUS_PER_UNIT).round() as u32
    }

    /// Advance one physics step. `thrust_dir` (unit vector) fires the engine if
    /// there is fuel left. Returns the indices of crystals picked up this step.
    pub fn step(&mut self, thrust_dir: Option<Vec3>) -> Vec<usize> {
        if self.status != Status::Flying {
            return Vec::new();
        }
        let mut thrust = Vec3::ZERO;
        if let Some(d) = thrust_dir {
            if self.fuel > 0.0 {
                let cost = THRUST_ACCEL * DT;
                let frac = (self.fuel / cost).min(1.0);
                thrust = d.normalized() * (THRUST_ACCEL * frac);
                self.fuel = (self.fuel - cost).max(0.0);
            }
        }
        self.space.step(DT, thrust);
        let p = self.space.ship.pos;
        let mut picked = Vec::new();
        let t = self.time();
        for (i, c) in self.crystals.iter().enumerate() {
            if !self.collected[i] && (c.pos(t) - p).norm2() < PICKUP_RADIUS * PICKUP_RADIUS {
                self.collected[i] = true;
                self.crystal_points += CRYSTAL_SCORE;
                picked.push(i);
            }
        }
        if let Some(b) = self.space.world.collision(p) {
            self.status = Status::Crashed(self.space.world.bodies[b].name.clone());
        } else if self.space.sun_distance() > LOST_DISTANCE {
            self.status = Status::Lost;
        } else if self.collected.iter().all(|c| *c) {
            self.status = Status::Complete;
        }
        picked
    }

    pub fn is_thrust_possible(&self) -> bool {
        self.fuel > 0.0 && self.status == Status::Flying
    }

    /// Predict the coasting trajectory `horizon` time units ahead on a copy of
    /// the world (the bodies move too), sampling every `sample_every` steps.
    pub fn predict(&self, horizon: f64, sample_every: usize) -> Prediction {
        let mut s = self.space.clone();
        let steps = (horizon / DT).round() as usize;
        let mut points = vec![s.ship.pos];
        let mut impact = None;
        let mut pickups = Vec::new();
        let mut taken = self.collected.clone();
        for k in 1..=steps {
            s.step(DT, Vec3::ZERO);
            let p = s.ship.pos;
            if k % 4 == 0 {
                let t = s.world.time;
                for (i, c) in self.crystals.iter().enumerate() {
                    if !taken[i] && (c.pos(t) - p).norm2() < PICKUP_RADIUS * PICKUP_RADIUS {
                        taken[i] = true;
                        pickups.push((i, p));
                    }
                }
            }
            if let Some(b) = s.world.collision(p) {
                points.push(p);
                impact = Some((p, s.world.bodies[b].name.clone()));
                break;
            }
            if s.sun_distance() > LOST_DISTANCE {
                points.push(p);
                break;
            }
            if k % sample_every == 0 {
                points.push(p);
            }
        }
        Prediction { points, impact, pickups }
    }
}

/// Velocity direction of the ship (prograde); falls back to +x when at rest.
pub fn prograde(space: &Space) -> Vec3 {
    let v = space.ship.vel;
    if v.norm2() > 0.0 {
        v.normalized()
    } else {
        Vec3::X
    }
}

/// Helper used by the tests and the in-game autopilot: the world's Sun-relative
/// radial direction of the ship.
pub fn radial_out(space: &Space) -> Vec3 {
    (space.ship.pos - space.world.sun().pos).normalized()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim3d::LOST_DISTANCE;

    #[test]
    fn level_table_matches_spec() {
        let ls = levels();
        assert_eq!(ls.len(), 3);
        assert_eq!((ls[0].crystals.len(), ls[0].fuel), (5, 40.0));
        assert_eq!((ls[1].crystals.len(), ls[1].fuel), (4, 45.0));
        assert_eq!((ls[2].crystals.len(), ls[2].fuel), (5, 50.0));
        for c in &ls[0].crystals {
            assert!((9.0..=13.0).contains(&c.radius) && c.incl == 0.0);
        }
        for c in &ls[1].crystals {
            assert!((20.0..=27.0).contains(&c.radius) && c.incl.to_degrees() < 5.0);
        }
        for c in &ls[2].crystals {
            let i = c.incl.to_degrees();
            assert!((10.0 - 1e-9..=25.0 + 1e-9).contains(&i));
        }
        assert_eq!(ls[2].crystals.iter().filter(|c| (5.0..=6.0).contains(&c.radius)).count(), 2);
        // Level 1 crystals are at distinct phases (>= 30 deg apart).
        let mut ph: Vec<f64> = ls[0].crystals.iter().map(|c| c.phase0.to_degrees()).collect();
        ph.sort_by(|a, b| a.partial_cmp(b).unwrap());
        for w in ph.windows(2) {
            assert!(w[1] - w[0] >= 30.0);
        }
    }

    #[test]
    fn start_is_circular_orbit_behind_earth() {
        let s = start_space();
        let sun = s.world.sun();
        let r = s.ship.pos - sun.pos;
        assert!((r.norm() - START_RADIUS).abs() < 1e-12);
        assert!(r.z.abs() < 1e-12);
        let e = s.world.bodies[EARTH].pos - sun.pos;
        let ang = (r.dot(e) / (r.norm() * e.norm())).acos().to_degrees();
        assert!((ang - 40.0).abs() < 1e-6, "offset angle {ang}");
        // Earth is ahead of the ship (counter-clockwise = direction of motion).
        assert!(r.cross(e).z > 0.0);
        assert!(r.cross(s.ship.vel - sun.vel).z > 0.0);
    }

    #[test]
    fn crystals_do_not_start_inside_bodies_or_pickup() {
        for lvl in 0..3 {
            let m = Mission::new(lvl);
            for i in 0..m.crystals.len() {
                let p = m.crystal_pos(i);
                assert!((p - m.space.ship.pos).norm() > 2.0 * PICKUP_RADIUS, "level {lvl} crystal {i} at start");
                for b in &m.space.world.bodies {
                    assert!((p - b.pos).norm() > b.radius + PICKUP_RADIUS, "level {lvl} crystal {i} in {}", b.name);
                }
            }
        }
    }

    /// Coasting from the start for 60 time units neither crashes nor gets lost,
    /// and the orbit stays roughly at r = 11.
    #[test]
    fn start_orbit_is_stable_for_60_time_units() {
        let mut m = Mission::new(0);
        m.crystals.clear();
        m.collected.clear();
        m.collected.push(false); // keep "Complete" from triggering
        m.crystals.push(crate::sim3d::CrystalOrbit::deg(60.0, 0.0, 0.0, 0.0));
        let steps = (60.0 / DT) as usize;
        let (mut rmin, mut rmax) = (f64::MAX, 0.0f64);
        for k in 0..steps {
            m.step(None);
            assert_eq!(m.status, Status::Flying, "t = {}", m.time());
            // Before Earth's first approach the orbit stays circular.
            if (k as f64) * DT < 30.0 {
                let r = m.space.sun_distance();
                rmin = rmin.min(r);
                rmax = rmax.max(r);
            }
        }
        assert!(rmin > 10.5 && rmax < 11.5, "r in [{rmin}, {rmax}] during the first 30 time units");
        let r = m.space.sun_distance();
        assert!(r > 5.0 && r < 20.0, "r = {r} at t = 60");
    }

    #[test]
    fn fuel_is_consumed_and_thrust_stops_when_empty() {
        let mut m = Mission::new(0);
        let n = (m.fuel / (THRUST_ACCEL * DT)).ceil() as usize;
        for _ in 0..n + 100 {
            let d = prograde(&m.space);
            m.step(Some(d));
            if m.status != Status::Flying {
                break;
            }
        }
        assert_eq!(m.fuel, 0.0);
        assert!(!m.is_thrust_possible());
    }

    #[test]
    fn prediction_matches_real_coast_and_detects_impact() {
        let m = Mission::new(0);
        let pred = m.predict(1.0, 10);
        let mut m2 = m.clone();
        for _ in 0..(1.0 / DT).round() as usize {
            m2.step(None);
        }
        assert!((*pred.points.last().unwrap() - m2.space.ship.pos).norm() < 1e-9);
        assert!(pred.impact.is_none());

        // Kill the orbital velocity: the ship falls into the Sun.
        let mut m3 = Mission::new(0);
        m3.space.ship.vel = m3.space.world.sun().vel;
        let pred = m3.predict(PREDICT_HORIZON, 10);
        let (p, name) = pred.impact.expect("should predict an impact");
        assert_eq!(name, "Sun");
        assert!((p - m3.space.world.sun().pos).norm() < 1.7);
        for _ in 0..(PREDICT_HORIZON / DT) as usize {
            m3.step(None);
        }
        assert_eq!(m3.status, Status::Crashed("Sun".into()));
    }

    #[test]
    fn lost_in_deep_space() {
        let mut m = Mission::new(0);
        m.space.ship.pos = Vec3::new(LOST_DISTANCE + 1.0, 0.0, 0.0);
        m.step(None);
        assert_eq!(m.status, Status::Lost);
    }

    // ---- Winnability: a simple greedy planner must clear the level in budget.

    #[derive(Clone, Copy, Debug)]
    enum Dir {
        Pro,
        Retro,
        Out,
        In,
        North,
        South,
    }

    fn dir_vec(s: &Space, d: Dir) -> Vec3 {
        let v = prograde(s);
        let r = radial_out(s);
        let n = r.cross(v).normalized();
        let out = v.cross(n).normalized(); // radial-out component orthogonal to v
        match d {
            Dir::Pro => v,
            Dir::Retro => -v,
            Dir::Out => out,
            Dir::In => -out,
            Dir::North => n,
            Dir::South => -n,
        }
    }

    /// Coast `wait`, burn along `dir` for `burn` time, then coast up to `horizon`
    /// until some crystal is picked up. Returns the mission at pick-up.
    fn try_plan(m: &Mission, wait_steps: usize, dir: Dir, burn_steps: usize, horizon_steps: usize) -> Option<Mission> {
        let mut m = m.clone();
        let before = m.collected_count();
        for k in 0..horizon_steps {
            let thrust = if k >= wait_steps && k < wait_steps + burn_steps { Some(dir_vec(&m.space, dir)) } else { None };
            m.step(thrust);
            match m.status {
                Status::Flying | Status::Complete => {}
                _ => return None,
            }
            if m.collected_count() > before && k >= wait_steps + burn_steps {
                return Some(m);
            }
        }
        None
    }

    fn greedy_clear(level: usize, dirs: &[Dir], horizon: f64) -> Mission {
        let mut m = Mission::new(level);
        let steps = |t: f64| (t / DT).round() as usize;
        while m.status == Status::Flying {
            let mut best: Option<(f64, Mission)> = None;
            // Free pick-up by coasting?
            if let Some(next) = try_plan(&m, 0, Dir::Pro, 0, steps(horizon)) {
                best = Some((0.0, next));
            }
            if best.is_none() {
                for wait in [0.0, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 5.0, 6.0] {
                    for &d in dirs {
                        for burn in [0.02, 0.04, 0.07, 0.1, 0.15, 0.2, 0.3] {
                            let cost = burn * THRUST_ACCEL;
                            if best.as_ref().is_some_and(|(c, _)| *c <= cost) {
                                continue;
                            }
                            if let Some(next) = try_plan(&m, steps(wait), d, steps(burn), steps(wait + horizon)) {
                                best = Some((cost, next));
                            }
                        }
                    }
                }
            }
            match best {
                Some((_, next)) => m = next,
                None => panic!("planner stuck on level {} with {} crystals collected", level + 1, m.collected_count()),
            }
        }
        m
    }

    #[test]
    fn level_1_is_winnable_within_fuel_budget() {
        let m = greedy_clear(0, &[Dir::Pro, Dir::Retro, Dir::Out, Dir::In], 10.0);
        assert_eq!(m.status, Status::Complete);
        let used = m.fuel_max - m.fuel;
        assert!(used < 0.5 * m.fuel_max, "used {used}");
        println!("level 1 cleared at t = {:.2} using {:.2} of {} fuel", m.time(), used, m.fuel_max);
    }

    #[test]
    fn levels_2_and_3_are_winnable_within_fuel_budget() {
        let all = [Dir::Pro, Dir::Retro, Dir::Out, Dir::In, Dir::North, Dir::South];
        for level in [1, 2] {
            let m = greedy_clear(level, &all, 15.0);
            assert_eq!(m.status, Status::Complete);
            let used = m.fuel_max - m.fuel;
            assert!(used < 0.5 * m.fuel_max, "level {} used {used}", level + 1);
            println!("level {} cleared at t = {:.2} using {:.2} of {} fuel", level + 1, m.time(), used, m.fuel_max);
        }
    }
}
