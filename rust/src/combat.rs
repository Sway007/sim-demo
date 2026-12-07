//! Game rules of "Orbit Hunter" (`orbit-game`): the player's ship, weapons,
//! enemies, waves, damage, pick-ups and the autopilot used by `--demo`.
//! No rendering here, so everything is unit-tested. Spec: docs/GAME_DESIGN.md.
//!
//! Units: distances and speeds are simulation units; durations given in the
//! design as "秒" are *real* seconds and are converted with
//! `arena::REAL_PER_STEP`; plasma and torpedo lifetimes are simulation time.

use crate::arena::{self, Particle, Path, DT, KRONOS, LOST_GRACE, LOST_RADIUS, REAL_PER_STEP};
use crate::sim3d::World3;
use crate::vec3::Vec3;

// --- player ----------------------------------------------------------------
pub const MAIN_THRUST: f64 = 12.0;
pub const REVERSE_THRUST: f64 = 6.0;
pub const RCS_THRUST: f64 = 6.0;
pub const FUEL_MAX: f64 = 80.0;
pub const SHIELD_MAX: f64 = 50.0;
pub const HULL_MAX: f64 = 100.0;
/// Real seconds after a hit before the shield regenerates.
pub const SHIELD_DELAY: f64 = 2.0;
/// Shield points per real second.
pub const SHIELD_REGEN: f64 = 15.0;
pub const PLAYER_HIT_RADIUS: f64 = 0.25;

// --- laser -----------------------------------------------------------------
/// Damage per real second.
pub const LASER_DPS: f64 = 60.0;
pub const LASER_RANGE: f64 = 25.0;
/// Heat gained per real second of firing (overheats after 2.5 s).
pub const HEAT_RATE: f64 = 0.4;
/// Heat lost per real second when not firing.
pub const COOL_RATE: f64 = 0.3;
/// Lock-out after overheating (real seconds); heat drains to 0 meanwhile.
pub const OVERHEAT_TIME: f64 = 2.0;

// --- torpedo ---------------------------------------------------------------
pub const TORPEDO_DAMAGE: f64 = 120.0;
pub const BLAST_RADIUS: f64 = 0.6;
pub const TORPEDOES_START: u32 = 6;
/// Launch speed relative to the ship, along the nose.
pub const TORPEDO_SPEED: f64 = 8.0;
/// Lifetime in simulation time.
pub const TORPEDO_LIFE: f64 = 3.0;
/// Real seconds between launches.
pub const TORPEDO_RELOAD: f64 = 0.8;
/// Steps shown by the prediction arc (1.5 simulation time units = 6 s real).
pub const TORPEDO_PREDICT_STEPS: usize = 3000;
/// Launch point offset in the ship frame (forward, up): the belly bay under the
/// nose of the ship model (also just below the crosshair in the cockpit).
pub const TORPEDO_PORT: (f64, f64) = (0.30, -0.06);
/// Laser gun barrel muzzles in the ship frame (forward, right, up); the beams
/// start here in the third-person view.
pub const GUN_PORTS: [(f64, f64, f64); 2] = [(0.21, -0.125, -0.012), (0.21, 0.125, -0.012)];
/// Gunship turret muzzles, sideways offsets of the three barrels (one per burst shot).
pub const GUNSHIP_BARRELS: [f64; 3] = [-0.28, 0.0, 0.28];

// --- enemies ---------------------------------------------------------------
pub const BOLT_SPEED: f64 = 6.0;
pub const BOLT_DAMAGE: f64 = 12.0;
/// Plasma lifetime in simulation time.
pub const BOLT_LIFE: f64 = 3.0;
pub const DRONE_FIRE_INTERVAL: f64 = 1.5;
pub const DRONE_HOLD: f64 = 3.0;
pub const DRONE_ENGAGE: f64 = 6.0;
/// Thrust multiplier for enemies more than 12 units from the player (catch-up).
pub const BOOST: f64 = 2.0;
pub const FIRE_RANGE: f64 = 9.0;
/// Enemies never pick a station-keeping point lower than this above a surface.
pub const HOLD_MIN_ALTITUDE: f64 = 1.5;
/// Enemies circularise when their orbit's periapsis is below this altitude.
pub const SAFE_PERIAPSIS: f64 = 0.9;

/// If `p` is descending on an orbit (around its dominant body) whose periapsis
/// is less than `altitude` above the surface, the index of that body.
pub fn low_periapsis(world: &World3, p: &Particle, altitude: f64) -> Option<usize> {
    let b = arena::dominant_body(world, p.pos);
    let body = &world.bodies[b];
    let r = p.pos - body.pos;
    let v = p.vel - body.vel;
    if r.dot(v) >= 0.0 {
        return None;
    }
    let mu = world.g * body.mass;
    let rn = r.norm();
    let h2 = r.cross(v).norm2();
    let energy = 0.5 * v.norm2() - mu / rn;
    let e = (1.0 + 2.0 * energy * h2 / (mu * mu)).max(0.0).sqrt();
    let rp = h2 / mu / (1.0 + e);
    (rp < body.radius + altitude).then_some(b)
}
pub const GUNSHIP_BURST_INTERVAL: f64 = 2.5;
pub const GUNSHIP_BURST_GAP: f64 = 0.18;
/// Random aim error of enemy shots (radians).
pub const ENEMY_SPREAD: f64 = 0.035;

// --- pick-ups / scoring ----------------------------------------------------
pub const PICKUP_RADIUS: f64 = 0.5;
pub const PICKUP_HULL: f64 = 30.0;
pub const PICKUP_TORPEDOES: u32 = 2;
pub const PICKUP_FUEL: f64 = 20.0;
pub const WAVE_BONUS_PER_HULL: u32 = 2;
pub const WAVES: usize = 3;
/// Real seconds before the next wave starts on its own.
pub const WAVE_CLEAR_DELAY: f64 = 3.0;

/// Autopilot turn rate (rad per real second), also a sensible keyboard rate.
pub const AUTOPILOT_TURN_RATE: f64 = 2.2;

/// Rotate `v` about the unit axis `k` by `angle` (Rodrigues).
pub fn rotate_about(v: Vec3, k: Vec3, angle: f64) -> Vec3 {
    let (s, c) = angle.sin_cos();
    v * c + k.cross(v) * s + k * (k.dot(v) * (1.0 - c))
}

/// Ship orientation: an orthonormal frame (forward, up); right = forward × up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attitude {
    pub fwd: Vec3,
    pub up: Vec3,
}

impl Attitude {
    pub fn new(fwd: Vec3, up_hint: Vec3) -> Self {
        let f = fwd.normalized();
        let mut u = up_hint - f * up_hint.dot(f);
        if u.norm() < 1e-9 {
            u = f.cross(Vec3::X).cross(f);
            if u.norm() < 1e-9 {
                u = f.cross(Vec3::Y).cross(f);
            }
        }
        Self { fwd: f, up: u.normalized() }
    }
    pub fn right(&self) -> Vec3 {
        self.fwd.cross(self.up)
    }
    /// Pitch > 0 nose up, yaw > 0 nose right, roll > 0 right wing down (radians).
    pub fn rotate(&mut self, pitch: f64, yaw: f64, roll: f64) {
        let r = self.right();
        let (mut f, mut u) = (self.fwd, self.up);
        if pitch != 0.0 {
            f = rotate_about(f, r, pitch);
            u = rotate_about(u, r, pitch);
        }
        if yaw != 0.0 {
            f = rotate_about(f, u, -yaw);
        }
        if roll != 0.0 {
            u = rotate_about(u, f, roll);
        }
        *self = Attitude::new(f, u);
    }
    /// Turn the nose towards `dir` by at most `max_angle`; returns the remaining angle.
    pub fn turn_towards(&mut self, dir: Vec3, max_angle: f64) -> f64 {
        let t = dir.normalized();
        if t == Vec3::ZERO {
            return 0.0;
        }
        let ang = self.fwd.dot(t).clamp(-1.0, 1.0).acos();
        if ang < 1e-9 {
            return 0.0;
        }
        let mut axis = self.fwd.cross(t);
        if axis.norm() < 1e-9 {
            axis = self.up;
        }
        let axis = axis.normalized();
        let a = ang.min(max_angle);
        let f = rotate_about(self.fwd, axis, a);
        let u = rotate_about(self.up, axis, a);
        *self = Attitude::new(f, u);
        ang - a
    }
    /// Ship-local (forward, right, up) components to a world vector.
    pub fn to_world(&self, local: Vec3) -> Vec3 {
        self.fwd * local.x + self.right() * local.y + self.up * local.z
    }
    /// World vector to ship-local (forward, right, up) components.
    pub fn to_local(&self, w: Vec3) -> Vec3 {
        Vec3::new(w.dot(self.fwd), w.dot(self.right()), w.dot(self.up))
    }
}

/// Distance along a ray (unit `dir`) to a sphere, if hit (0 when starting inside).
pub fn ray_sphere(origin: Vec3, dir: Vec3, center: Vec3, radius: f64) -> Option<f64> {
    let oc = origin - center;
    let c = oc.norm2() - radius * radius;
    if c <= 0.0 {
        return Some(0.0);
    }
    let b = oc.dot(dir);
    if b > 0.0 {
        return None;
    }
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    Some(-b - disc.sqrt())
}

/// Direction (unit) and time to hit a target with a projectile of `speed`,
/// given target position / velocity relative to the shooter (straight lines).
pub fn intercept(rel_pos: Vec3, rel_vel: Vec3, speed: f64) -> Option<(Vec3, f64)> {
    let a = rel_vel.norm2() - speed * speed;
    let b = 2.0 * rel_pos.dot(rel_vel);
    let c = rel_pos.norm2();
    let t = if a.abs() < 1e-9 {
        if b >= 0.0 {
            return None;
        }
        -c / b
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let s = disc.sqrt();
        let (t1, t2) = ((-b - s) / (2.0 * a), (-b + s) / (2.0 * a));
        let (lo, hi) = (t1.min(t2), t1.max(t2));
        if lo > 0.0 {
            lo
        } else if hi > 0.0 {
            hi
        } else {
            return None;
        }
    };
    Some(((rel_pos + rel_vel * t).normalized(), t))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyKind {
    Drone,
    Gunship,
}

impl EnemyKind {
    pub fn radius(self) -> f64 {
        match self {
            EnemyKind::Drone => 0.3,
            EnemyKind::Gunship => 0.6,
        }
    }
    pub fn max_hp(self) -> f64 {
        match self {
            EnemyKind::Drone => 40.0,
            EnemyKind::Gunship => 200.0,
        }
    }
    pub fn score(self) -> u32 {
        match self {
            EnemyKind::Drone => 100,
            EnemyKind::Gunship => 500,
        }
    }
    pub fn accel(self) -> f64 {
        match self {
            EnemyKind::Drone => 5.0,
            EnemyKind::Gunship => 3.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Enemy {
    pub id: u32,
    pub kind: EnemyKind,
    pub body: Particle,
    pub hp: f64,
    /// Real seconds until the next shot / burst.
    pub cooldown: f64,
    pub burst_left: u32,
    /// Axis the drone slowly circles the player around (keeps it moving).
    pub circle_axis: Vec3,
    /// Real seconds since the last laser / blast hit (for a hit flash).
    pub since_hit: f64,
    /// Last own acceleration (for engine glow).
    pub thrust: Vec3,
    /// False = no manoeuvres and no fire (used by tests).
    pub active: bool,
}

#[derive(Clone, Debug)]
pub struct Bolt {
    pub body: Particle,
    pub age: f64,
    pub heavy: bool,
}

#[derive(Clone, Debug)]
pub struct Torpedo {
    pub body: Particle,
    pub age: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickupKind {
    Hull,
    Torpedoes,
    Fuel,
}

#[derive(Clone, Debug)]
pub struct Pickup {
    pub body: Particle,
    pub kind: PickupKind,
    pub age: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeathCause {
    /// Crashed into the named body.
    Crash(String),
    HullDestroyed,
    Lost,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Combat,
    /// Wave cleared; `timer` real seconds until the next wave starts on its own.
    WaveClear { timer: f64, bonus: u32 },
    Victory { bonus: u32 },
    Dead(DeathCause),
}

/// Things that happened during a step, for effects and sounds in the front end.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Explosion { pos: Vec3, vel: Vec3, big: bool },
    LaserSpark { pos: Vec3 },
    PlayerHit { damage: f64 },
    Kill { pos: Vec3, kind: EnemyKind, score: u32 },
    Picked { pos: Vec3, kind: PickupKind },
    TorpedoLaunched,
    Overheated,
    EnemyFired { pos: Vec3 },
    WaveCleared { wave: usize, bonus: u32 },
    WaveStarted { wave: usize },
    Died,
}

#[derive(Clone, Debug)]
pub struct Player {
    pub body: Particle,
    pub att: Attitude,
    pub shield: f64,
    pub hull: f64,
    pub heat: f64,
    /// Remaining overheat lock-out (real seconds).
    pub overheat: f64,
    pub torpedoes: u32,
    pub fuel: f64,
    /// Real seconds since the last hit.
    pub since_hit: f64,
    pub reload: f64,
    /// Last own acceleration (world), for effects.
    pub thrust: Vec3,
    pub braking: bool,
}

/// Inputs held during a step. `thrust` is ship-local (forward, right, up), each in -1..1.
#[derive(Clone, Copy, Debug, Default)]
pub struct Controls {
    pub thrust: Vec3,
    pub brake: bool,
    pub laser: bool,
    pub fire_torpedo: bool,
    /// Turn the nose towards this world direction at `AUTOPILOT_TURN_RATE`.
    pub aim: Option<Vec3>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LaserState {
    pub firing: bool,
    pub end: Vec3,
    pub hit_enemy: Option<u32>,
    pub hit_body: Option<usize>,
}

/// Torpedo arc forecast: the path plus the predicted hit on an enemy (which is
/// assumed to coast), if the torpedo would pass within its blast radius.
#[derive(Clone, Debug, Default)]
pub struct Forecast {
    /// Inertial (world-frame) torpedo path.
    pub path: Path,
    /// Simulation time of each path point.
    pub times: Vec<f64>,
    /// Positions of the coasting player at the same times.
    pub ship: Vec<Vec3>,
    /// (enemy id, predicted position of the detonation, simulation time to it,
    /// position of the coasting player at that time).
    pub hit: Option<(u32, Vec3, f64, Vec3)>,
    /// Rotation rate of the pilot's view frame (zero without attitude hold).
    pub omega: Vec3,
}

impl Forecast {
    /// The path as the pilot will see it: relative to the (coasting) ship and in
    /// the view frame, which turns with the orbit while attitude hold is on —
    /// so a drone keeping station appears fixed and the arc is what the torpedo
    /// will visibly do. `origin` is where the arc is drawn from (the ship now).
    pub fn pilot_view(&self, origin: Vec3) -> Vec<Vec3> {
        self.path.points.iter().zip(&self.ship).zip(&self.times).map(|((p, s), t)| self.to_view(origin, *p, *s, *t)).collect()
    }

    /// Map one world point at time `t` (with the coasting ship at `ship`) to the pilot view.
    pub fn to_view(&self, origin: Vec3, p: Vec3, ship: Vec3, t: f64) -> Vec3 {
        let w = self.omega.norm();
        let rel = p - ship;
        let rel = if w > 0.0 { rotate_about(rel, self.omega / w, -w * t) } else { rel };
        origin + rel
    }
}

/// Small deterministic RNG (xorshift64*).
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next_f64()
    }
    pub fn unit(&mut self) -> Vec3 {
        let z = self.range(-1.0, 1.0);
        let a = self.range(0.0, std::f64::consts::TAU);
        let r = (1.0 - z * z).sqrt();
        Vec3::new(r * a.cos(), r * a.sin(), z)
    }
}

#[derive(Clone, Debug)]
pub struct Game {
    pub world: World3,
    pub player: Player,
    pub enemies: Vec<Enemy>,
    pub bolts: Vec<Bolt>,
    pub torpedoes: Vec<Torpedo>,
    pub pickups: Vec<Pickup>,
    /// Current wave, 1-based.
    pub wave: usize,
    pub phase: Phase,
    pub score: u32,
    pub kills: u32,
    /// Real seconds of play.
    pub time: f64,
    /// Real seconds spent beyond `LOST_RADIUS`.
    pub lost_timer: f64,
    pub laser: LaserState,
    /// Turn the ship with its local orbital frame (flight assist): targets that
    /// share the orbit stay put on screen instead of sweeping past at ~20°/s.
    pub attitude_hold: bool,
    pub events: Vec<Event>,
    pub rng: Rng,
    next_id: u32,
    step_acc: f64,
}

impl Game {
    /// New game starting at `wave` (1..=3) with the player on the start orbit.
    pub fn new(wave: usize) -> Self {
        let world = arena::kronos_system();
        let (pos, vel) = arena::start_state(&world);
        let normal = (pos - world.bodies[KRONOS].pos).cross(vel - world.bodies[KRONOS].vel).normalized();
        let player = Player {
            body: Particle::new(&world, pos, vel),
            att: Attitude::new(vel - world.bodies[KRONOS].vel, normal),
            shield: SHIELD_MAX,
            hull: HULL_MAX,
            heat: 0.0,
            overheat: 0.0,
            torpedoes: TORPEDOES_START,
            fuel: FUEL_MAX,
            since_hit: 1e9,
            reload: 0.0,
            thrust: Vec3::ZERO,
            braking: false,
        };
        let mut g = Self {
            world,
            player,
            enemies: Vec::new(),
            bolts: Vec::new(),
            torpedoes: Vec::new(),
            pickups: Vec::new(),
            wave: wave.clamp(1, WAVES),
            phase: Phase::Combat,
            score: 0,
            kills: 0,
            time: 0.0,
            lost_timer: 0.0,
            laser: LaserState::default(),
            attitude_hold: true,
            events: Vec::new(),
            rng: Rng(0x5DEE_CE66_D1CE_4E5B ^ wave as u64),
            next_id: 1,
            step_acc: 0.0,
        };
        g.spawn_wave(g.wave);
        g
    }

    pub fn alive(&self) -> bool {
        !matches!(self.phase, Phase::Dead(_))
    }

    /// Distance of the player from Kronos.
    pub fn kronos_distance(&self) -> f64 {
        (self.player.body.pos - self.world.bodies[KRONOS].pos).norm()
    }

    pub fn enemy(&self, id: u32) -> Option<&Enemy> {
        self.enemies.iter().find(|e| e.id == id)
    }

    /// Enemy counts that a wave spawns: (drones, gunships).
    pub fn wave_composition(wave: usize) -> (usize, usize) {
        match wave {
            1 => (3, 0),
            2 => (5, 0),
            _ => (4, 1),
        }
    }

    /// Spawn the enemies of `wave` near the player's current orbit.
    pub fn spawn_wave(&mut self, wave: usize) {
        let k = &self.world.bodies[KRONOS];
        let (kp, kv) = (k.pos, k.vel);
        let p = self.player.body.pos - kp;
        let v = self.player.body.vel - kv;
        let r = p.norm().max(KRONOS_SAFE);
        let mut n = p.cross(v).normalized();
        if n == Vec3::ZERO {
            n = Vec3::Z;
        }
        // (along-track distance, inclination of the orbit plane in degrees, kind)
        let plan: Vec<(f64, f64, EnemyKind)> = match wave {
            1 => vec![(3.5, 0.0, EnemyKind::Drone), (-4.0, 0.0, EnemyKind::Drone), (4.8, 0.0, EnemyKind::Drone)],
            2 => vec![
                (3.4, 14.0, EnemyKind::Drone),
                (-3.6, -16.0, EnemyKind::Drone),
                (4.4, -22.0, EnemyKind::Drone),
                (-4.6, 20.0, EnemyKind::Drone),
                (5.0, 9.0, EnemyKind::Drone),
            ],
            _ => vec![
                (3.4, 10.0, EnemyKind::Drone),
                (-3.5, -12.0, EnemyKind::Drone),
                (4.4, -15.0, EnemyKind::Drone),
                (-4.6, 8.0, EnemyKind::Drone),
                (5.0, 0.0, EnemyKind::Gunship),
            ],
        };
        for (s, incl, kind) in plan {
            let theta = s / r;
            let mut pos = rotate_about(p, n, theta);
            let mut vel = rotate_about(v, n, theta);
            let radial = pos.normalized();
            // a little scatter so they do not sit exactly on the player's orbit
            pos += radial * self.rng.range(-0.25, 0.25) + n * self.rng.range(-0.35, 0.35);
            if kind == EnemyKind::Gunship {
                pos += n * 0.6;
            }
            if incl != 0.0 {
                vel = rotate_about(vel, radial, incl.to_radians());
            }
            let mut wp = kp + pos;
            while self.world.collision(wp).is_some() {
                wp += (wp - kp).normalized() * 0.5;
            }
            let cooldown = match kind {
                EnemyKind::Drone => self.rng.range(0.8, DRONE_FIRE_INTERVAL + 0.8),
                EnemyKind::Gunship => 1.5,
            };
            let axis = self.rng.unit();
            self.enemies.push(Enemy {
                id: self.next_id,
                kind,
                body: Particle::new(&self.world, wp, kv + vel),
                hp: kind.max_hp(),
                cooldown,
                burst_left: 0,
                circle_axis: axis,
                since_hit: 1e9,
                thrust: Vec3::ZERO,
                active: true,
            });
            self.next_id += 1;
        }
        self.events.push(Event::WaveStarted { wave });
    }

    /// Start the next wave after a wave-clear (Enter or timeout).
    pub fn next_wave(&mut self) {
        if let Phase::WaveClear { .. } = self.phase {
            self.wave += 1;
            self.phase = Phase::Combat;
            self.bolts.clear();
            self.spawn_wave(self.wave);
        }
    }

    /// Torpedo launch position and velocity for the current ship state.
    pub fn torpedo_launch(&self) -> (Vec3, Vec3) {
        let pl = &self.player;
        let pos = pl.body.pos + pl.att.fwd * TORPEDO_PORT.0 + pl.att.up * TORPEDO_PORT.1;
        (pos, pl.body.vel + pl.att.fwd * TORPEDO_SPEED)
    }

    /// Predict the arc of a torpedo launched now, and whether it would hit a
    /// (coasting) enemy within the blast radius.
    pub fn torpedo_forecast(&self, steps: usize, every: usize) -> Forecast {
        let (p0, v0) = self.torpedo_launch();
        let mut w = self.world.clone();
        let mut t = Particle::new(&w, p0, v0);
        let mut ship = self.player.body;
        let mut es: Vec<(u32, f64, Particle)> =
            self.enemies.iter().map(|e| (e.id, e.kind.radius(), e.body)).collect();
        let mut points = vec![t.pos];
        let mut times = vec![0.0];
        let mut ships = vec![ship.pos];
        let mut hit = None;
        let mut impact = None;
        for k in 1..=steps {
            t.pre(DT, Vec3::ZERO);
            ship.pre(DT, Vec3::ZERO);
            for e in &mut es {
                e.2.pre(DT, Vec3::ZERO);
            }
            w.step(DT);
            t.post(&w, DT, Vec3::ZERO);
            ship.post(&w, DT, Vec3::ZERO);
            for e in &mut es {
                e.2.post(&w, DT, Vec3::ZERO);
            }
            let time = k as f64 * DT;
            if hit.is_none() {
                if let Some(e) = es.iter().find(|e| (e.2.pos - t.pos).norm() - e.1 < BLAST_RADIUS * 0.8) {
                    hit = Some((e.0, t.pos, time, ship.pos));
                }
            }
            let crashed = w.collision(t.pos);
            if crashed.is_some() || k % every.max(1) == 0 {
                points.push(t.pos);
                times.push(time);
                ships.push(ship.pos);
            }
            if let Some(b) = crashed {
                impact = Some((t.pos, b));
                break;
            }
        }
        Forecast { path: Path { points, impact }, times, ship: ships, hit, omega: self.view_rotation() }
    }

    /// Angular velocity of the player's local orbital frame around its dominant
    /// body (zero when attitude hold is off): the rate at which the view turns.
    pub fn view_rotation(&self) -> Vec3 {
        if !self.attitude_hold {
            return Vec3::ZERO;
        }
        let pl = &self.player.body;
        let b = &self.world.bodies[arena::dominant_body(&self.world, pl.pos)];
        let r = pl.pos - b.pos;
        r.cross(pl.vel - b.vel) / r.norm2().max(1e-9)
    }

    /// Damage to the player: the shield absorbs first, then the hull.
    pub fn damage_player(&mut self, dmg: f64) {
        if !self.alive() {
            return;
        }
        let pl = &mut self.player;
        let absorbed = dmg.min(pl.shield);
        pl.shield -= absorbed;
        pl.hull = (pl.hull - (dmg - absorbed)).max(0.0);
        pl.since_hit = 0.0;
        self.events.push(Event::PlayerHit { damage: dmg });
        if pl.hull <= 0.0 {
            self.die(DeathCause::HullDestroyed);
        }
    }

    fn die(&mut self, cause: DeathCause) {
        if self.alive() {
            self.phase = Phase::Dead(cause);
            self.laser.firing = false;
            let b = self.player.body;
            self.events.push(Event::Explosion { pos: b.pos, vel: b.vel, big: true });
            self.events.push(Event::Died);
        }
    }

    /// Advance `real_dt` seconds with fixed physics steps (accumulated); the
    /// torpedo trigger only applies to the first step. Returns the step count.
    pub fn advance(&mut self, real_dt: f64, c: &Controls) -> usize {
        self.step_acc += real_dt;
        let mut n = 0;
        let mut ctl = *c;
        while self.step_acc >= REAL_PER_STEP * 0.5 && n < 400 {
            self.step_acc -= REAL_PER_STEP;
            self.step(&ctl);
            ctl.fire_torpedo = false;
            n += 1;
        }
        n
    }

    /// One fixed physics step (`arena::DT` simulation time, `REAL_PER_STEP` real time).
    pub fn step(&mut self, c: &Controls) {
        if !self.alive() {
            return;
        }
        let rs = REAL_PER_STEP;
        self.time += rs;

        // ---- player: attitude, thrust, brake, fuel
        if let Some(aim) = c.aim {
            self.player.att.turn_towards(aim, AUTOPILOT_TURN_RATE * rs);
        }
        let mut acc = Vec3::ZERO;
        {
            let t = c.thrust;
            let fwd = if t.x >= 0.0 { t.x.min(1.0) * MAIN_THRUST } else { t.x.max(-1.0) * REVERSE_THRUST };
            let local = Vec3::new(fwd, t.y.clamp(-1.0, 1.0) * RCS_THRUST, t.z.clamp(-1.0, 1.0) * RCS_THRUST);
            acc += self.player.att.to_world(local);
        }
        self.player.braking = false;
        if c.brake {
            let b = arena::dominant_body(&self.world, self.player.body.pos);
            let target = arena::circular_velocity(&self.world, b, self.player.body.pos, self.player.body.vel);
            let dv = target - (self.player.body.vel + acc * DT);
            // reach the target velocity, at most main-engine acceleration
            let want = dv / DT;
            let a = if want.norm() > MAIN_THRUST { want.normalized() * MAIN_THRUST } else { want };
            acc += a;
            self.player.braking = dv.norm() > 1e-3;
        }
        let cost = acc.norm() * DT;
        if cost > 0.0 {
            if self.player.fuel <= 0.0 {
                acc = Vec3::ZERO;
                self.player.braking = false;
            } else {
                if cost > self.player.fuel {
                    acc = acc * (self.player.fuel / cost);
                }
                self.player.fuel = (self.player.fuel - cost).max(0.0);
            }
        }
        self.player.thrust = acc;

        // ---- laser
        self.update_laser(c.laser);

        // ---- torpedo launch
        self.player.reload = (self.player.reload - rs).max(0.0);
        if c.fire_torpedo && self.player.torpedoes > 0 && self.player.reload <= 0.0 {
            let (p, v) = self.torpedo_launch();
            self.torpedoes.push(Torpedo { body: Particle::new(&self.world, p, v), age: 0.0 });
            self.player.torpedoes -= 1;
            self.player.reload = TORPEDO_RELOAD;
            self.events.push(Event::TorpedoLaunched);
        }

        // ---- attitude hold: turn with the local orbital frame (after the
        // launch, so a torpedo leaves exactly as forecast)
        let omega = self.view_rotation();
        let wn = omega.norm();
        if wn > 0.0 {
            let axis = omega / wn;
            let att = &mut self.player.att;
            *att = Attitude::new(rotate_about(att.fwd, axis, wn * DT), rotate_about(att.up, axis, wn * DT));
        }

        // ---- enemy AI and fire
        let accels = self.enemy_ai();

        // ---- integrate everything in lock-step with the bodies
        self.player.body.pre(DT, acc);
        for (e, a) in self.enemies.iter_mut().zip(&accels) {
            e.body.pre(DT, *a);
        }
        for b in &mut self.bolts {
            b.body.pre(DT, Vec3::ZERO);
        }
        for t in &mut self.torpedoes {
            t.body.pre(DT, Vec3::ZERO);
        }
        for p in &mut self.pickups {
            p.body.pre(DT, Vec3::ZERO);
        }
        self.world.step(DT);
        let w = &self.world;
        self.player.body.post(w, DT, acc);
        for (e, a) in self.enemies.iter_mut().zip(&accels) {
            e.body.post(w, DT, *a);
        }
        for b in &mut self.bolts {
            b.body.post(w, DT, Vec3::ZERO);
            b.age += DT;
        }
        for t in &mut self.torpedoes {
            t.body.post(w, DT, Vec3::ZERO);
            t.age += DT;
        }
        for p in &mut self.pickups {
            p.body.post(w, DT, Vec3::ZERO);
            p.age += DT;
        }

        self.resolve_collisions();
        if !self.alive() {
            return;
        }

        // ---- timers: shield regeneration, lost-in-space countdown
        let pl = &mut self.player;
        pl.since_hit += rs;
        if pl.since_hit >= SHIELD_DELAY {
            pl.shield = (pl.shield + SHIELD_REGEN * rs).min(SHIELD_MAX);
        }
        if self.kronos_distance() > LOST_RADIUS {
            self.lost_timer += rs;
            if self.lost_timer >= LOST_GRACE - 1e-9 {
                self.die(DeathCause::Lost);
                return;
            }
        } else {
            self.lost_timer = 0.0;
        }

        // ---- wave progression
        match self.phase {
            Phase::Combat if self.enemies.is_empty() => {
                let bonus = self.player.hull.round() as u32 * WAVE_BONUS_PER_HULL;
                self.score += bonus;
                self.events.push(Event::WaveCleared { wave: self.wave, bonus });
                self.phase = if self.wave >= WAVES {
                    Phase::Victory { bonus }
                } else {
                    Phase::WaveClear { timer: WAVE_CLEAR_DELAY, bonus }
                };
            }
            Phase::WaveClear { timer, bonus } => {
                let t = timer - rs;
                if t <= 1e-9 {
                    self.next_wave();
                } else {
                    self.phase = Phase::WaveClear { timer: t, bonus };
                }
            }
            _ => {}
        }
    }

    fn update_laser(&mut self, trigger: bool) {
        let rs = REAL_PER_STEP;
        let pl = &mut self.player;
        let mut firing = false;
        if pl.overheat > 0.0 {
            pl.overheat = (pl.overheat - rs).max(0.0);
            pl.heat = pl.overheat / OVERHEAT_TIME;
        } else if trigger {
            firing = true;
            pl.heat += HEAT_RATE * rs;
            if pl.heat >= 1.0 {
                pl.heat = 1.0;
                pl.overheat = OVERHEAT_TIME;
                self.events.push(Event::Overheated);
            }
        } else {
            pl.heat = (pl.heat - COOL_RATE * rs).max(0.0);
        }
        self.laser = LaserState { firing, ..Default::default() };
        if !firing {
            return;
        }
        let o = self.player.body.pos;
        let d = self.player.att.fwd;
        let mut best = LASER_RANGE;
        let mut hit_body = None;
        for (i, b) in self.world.bodies.iter().enumerate() {
            if let Some(t) = ray_sphere(o, d, b.pos, b.radius) {
                if t < best {
                    best = t;
                    hit_body = Some(i);
                }
            }
        }
        let mut hit_enemy = None;
        for e in &self.enemies {
            if let Some(t) = ray_sphere(o, d, e.body.pos, e.kind.radius()) {
                if t < best {
                    best = t;
                    hit_enemy = Some(e.id);
                }
            }
        }
        let end = o + d * best;
        if let Some(id) = hit_enemy {
            hit_body = None;
            if let Some(e) = self.enemies.iter_mut().find(|e| e.id == id) {
                e.hp -= LASER_DPS * rs;
                e.since_hit = 0.0;
            }
            // a spark every ~0.05 s of contact keeps the event stream small
            if (self.time / 0.05).fract() < rs / 0.05 {
                self.events.push(Event::LaserSpark { pos: end });
            }
        }
        self.laser = LaserState { firing, end, hit_enemy, hit_body };
    }

    /// Accelerations of the enemies for this step; also fires their weapons.
    fn enemy_ai(&mut self) -> Vec<Vec3> {
        let rs = REAL_PER_STEP;
        let pp = self.player.body.pos;
        let pv = self.player.body.vel;
        let mut out = Vec::with_capacity(self.enemies.len());
        let mut shots: Vec<(Vec3, Vec3, bool, Vec3)> = Vec::new();
        let player = self.player.body;
        for e in &mut self.enemies {
            e.since_hit += rs;
            let rel = e.body.pos - pp;
            let dist = rel.norm().max(1e-6);
            let dir = rel / dist;
            let mut a = Vec3::ZERO;
            if !e.active {
                e.thrust = a;
                out.push(a);
                continue;
            }
            {
                // hold ~3 units from the player, slowly circling it
                // weave slowly across the line of sight so the drone is no sitting duck
                let tangent = dir.cross(e.circle_axis).normalized();
                let weave = if e.kind == EnemyKind::Drone { 0.6 } else { 0.25 };
                let phase = self.time * 0.7 + e.id as f64 * 1.7;
                let gain = if dist <= DRONE_ENGAGE { 1.0 } else { 0.6 };
                let mut want = hold_offset(&self.world, &player, rel, DRONE_HOLD);
                // never hold station close to a surface (gravity there beats the thrusters)
                let wp = pp + want;
                let (wb, walt) = self.world.nearest_surface(wp);
                if walt < HOLD_MIN_ALTITUDE {
                    let up = (wp - self.world.bodies[wb].pos).normalized();
                    want += up * (HOLD_MIN_ALTITUDE - walt);
                }
                a = station_keep(&self.world, &e.body, &player, want, gain, tangent * (weave * phase.sin()));
            }
            // keep clear of the bodies' surfaces: when the current (osculating)
            // orbit dives too close, circularise instead of chasing — hovering
            // against gravity is impossible this deep in the well
            let emergency = match low_periapsis(&self.world, &e.body, SAFE_PERIAPSIS) {
                Some(b) => {
                    // circular velocity plus a gentle climb
                    let up = (e.body.pos - self.world.bodies[b].pos).normalized();
                    let v_des = arena::circular_velocity(&self.world, b, e.body.pos, e.body.vel) + up * 1.0;
                    a = (v_des - e.body.vel) * 3.0;
                    true
                }
                None => {
                    // close to a surface anyway (e.g. a moon): push straight out
                    let (bi, alt) = self.world.nearest_surface(e.body.pos);
                    let body = &self.world.bodies[bi];
                    let out_dir = (e.body.pos - body.pos).normalized();
                    let vr = (e.body.vel - body.vel).dot(out_dir).min(0.0);
                    let margin = 0.8 + vr * vr / (2.0 * e.kind.accel());
                    if alt < margin {
                        a = a - out_dir * a.dot(out_dir).min(0.0) + out_dir * (e.kind.accel() * 2.0);
                    }
                    alt < margin
                }
            };
            // far behind (or about to hit a surface): boost so a fleeing player
            // cannot simply outrun them
            let amax = if emergency || dist > 2.0 * DRONE_ENGAGE { e.kind.accel() * BOOST } else { e.kind.accel() };
            if a.norm() > amax {
                a = a.normalized() * amax;
            }
            e.thrust = a;
            out.push(a);

            // weapons
            if !matches!(self.phase, Phase::Dead(_)) {
                e.cooldown -= rs;
                let in_range = dist < FIRE_RANGE && !blocked(&self.world, e.body.pos, pp);
                let mut fire = false;
                match e.kind {
                    EnemyKind::Drone => {
                        if e.cooldown <= 0.0 && in_range {
                            fire = true;
                            e.cooldown = DRONE_FIRE_INTERVAL;
                        }
                    }
                    EnemyKind::Gunship => {
                        if e.burst_left > 0 {
                            if e.cooldown <= 0.0 {
                                fire = true;
                                e.burst_left -= 1;
                                e.cooldown =
                                    if e.burst_left > 0 { GUNSHIP_BURST_GAP } else { GUNSHIP_BURST_INTERVAL };
                            }
                        } else if e.cooldown <= 0.0 && in_range {
                            fire = true;
                            e.burst_left = 2;
                            e.cooldown = GUNSHIP_BURST_GAP;
                        }
                    }
                }
                if fire {
                    let aim = intercept(-rel, pv - e.body.vel, BOLT_SPEED).map(|x| x.0).unwrap_or(-dir);
                    let mut origin = e.body.pos + aim * (e.kind.radius() + 0.05);
                    if e.kind == EnemyKind::Gunship {
                        // shot k of the burst leaves turret barrel k
                        let side = aim.cross(Vec3::Z).normalized();
                        origin += side * GUNSHIP_BARRELS[e.burst_left.min(2) as usize];
                    }
                    shots.push((origin, aim, e.kind == EnemyKind::Gunship, e.body.vel));
                }
            }
        }
        for (pos, aim, heavy, src_vel) in shots {
            let jitter = self.rng.unit();
            let aim = (aim + (jitter - aim * jitter.dot(aim)) * ENEMY_SPREAD).normalized();
            self.bolts.push(Bolt { body: Particle::new(&self.world, pos, src_vel + aim * BOLT_SPEED), age: 0.0, heavy });
            self.events.push(Event::EnemyFired { pos });
        }
        out
    }

    fn resolve_collisions(&mut self) {
        let pp = self.player.body.pos;

        // player vs bodies
        if let Some(b) = self.world.collision(pp) {
            let name = self.world.bodies[b].name.clone();
            self.die(DeathCause::Crash(name));
            return;
        }

        // plasma bolts
        let mut dmg = 0.0;
        let world = &self.world;
        self.bolts.retain(|b| {
            if (b.body.pos - pp).norm() < PLAYER_HIT_RADIUS {
                dmg += BOLT_DAMAGE;
                return false;
            }
            b.age < BOLT_LIFE && world.collision(b.body.pos).is_none()
        });
        if dmg > 0.0 {
            self.damage_player(dmg);
            if !self.alive() {
                return;
            }
        }

        // torpedoes: proximity fuse, body impact or end of life -> blast
        let mut blasts = Vec::new();
        let world = &self.world;
        let enemies = &self.enemies;
        self.torpedoes.retain(|t| {
            let near = enemies.iter().any(|e| (e.body.pos - t.body.pos).norm() - e.kind.radius() < BLAST_RADIUS * 0.8);
            if near || t.age >= TORPEDO_LIFE || world.collision(t.body.pos).is_some() {
                blasts.push((t.body.pos, t.body.vel));
                false
            } else {
                true
            }
        });
        for (pos, vel) in blasts {
            self.events.push(Event::Explosion { pos, vel, big: false });
            for e in &mut self.enemies {
                if (e.body.pos - pos).norm() - e.kind.radius() < BLAST_RADIUS {
                    e.hp -= TORPEDO_DAMAGE;
                    e.since_hit = 0.0;
                }
            }
        }

        // enemies: destroyed or crashed
        let mut i = 0;
        while i < self.enemies.len() {
            let e = &self.enemies[i];
            let crashed = self.world.collision(e.body.pos).is_some();
            if e.hp <= 0.0 || crashed {
                let e = self.enemies.remove(i);
                self.events.push(Event::Explosion { pos: e.body.pos, vel: e.body.vel, big: e.kind == EnemyKind::Gunship });
                if !crashed {
                    let score = e.kind.score();
                    self.score += score;
                    self.kills += 1;
                    self.events.push(Event::Kill { pos: e.body.pos, kind: e.kind, score });
                    let kind = match (self.rng.next_f64() * 3.0) as u32 {
                        0 => PickupKind::Hull,
                        1 => PickupKind::Torpedoes,
                        _ => PickupKind::Fuel,
                    };
                    let v = e.body.vel + self.rng.unit() * 0.3;
                    self.pickups.push(Pickup { body: Particle::new(&self.world, e.body.pos, v), kind, age: 0.0 });
                }
            } else {
                i += 1;
            }
        }

        // pick-ups
        let world = &self.world;
        let k = self.world.bodies[KRONOS].pos;
        let mut picked = Vec::new();
        self.pickups.retain(|p| {
            if (p.body.pos - pp).norm() < PICKUP_RADIUS {
                picked.push((p.body.pos, p.kind));
                return false;
            }
            world.collision(p.body.pos).is_none() && (p.body.pos - k).norm() < LOST_RADIUS * 1.5
        });
        for (pos, kind) in picked {
            let pl = &mut self.player;
            match kind {
                PickupKind::Hull => pl.hull = (pl.hull + PICKUP_HULL).min(HULL_MAX),
                PickupKind::Torpedoes => pl.torpedoes += PICKUP_TORPEDOES,
                PickupKind::Fuel => pl.fuel = (pl.fuel + PICKUP_FUEL).min(FUEL_MAX),
            }
            self.events.push(Event::Picked { pos, kind });
        }
    }
}

/// Minimum radius used when building spawn positions (inside Kronos is never used).
const KRONOS_SAFE: f64 = 2.5;

/// Whether the straight segment a→b passes through a body.
fn blocked(world: &World3, a: Vec3, b: Vec3) -> bool {
    let d = b - a;
    let len = d.norm();
    let dir = d / len.max(1e-9);
    world.bodies.iter().any(|body| ray_sphere(a, dir, body.pos, body.radius).is_some_and(|t| t < len))
}

/// Acceleration for `chaser` to sit at `want_rel` from `target` (moving with
/// `extra_vel` on top). Station-keeping happens in the target's rotating orbital
/// frame and feeds forward differential gravity, centripetal and Coriolis terms:
/// at r ≈ 4.5 the tidal acceleration over 3 units exceeds a drone's thrust, so
/// simply matching the inertial velocity would drag it into Kronos.
pub fn station_keep(world: &World3, chaser: &Particle, target: &Particle, want_rel: Vec3, gain: f64, extra_vel: Vec3) -> Vec3 {
    let rel = chaser.pos - target.pos;
    let b = arena::dominant_body(world, target.pos);
    let body = &world.bodies[b];
    let r = target.pos - body.pos;
    // the rotating-frame model only holds nearby: fade it out beyond ~6 units
    let fade = (1.0 - (rel.norm() - 6.0) / 6.0).clamp(0.0, 1.0);
    let omega = r.cross(target.vel - body.vel) / r.norm2().max(1e-9) * fade;
    let mut v_corr = (want_rel - rel) * (0.9 * gain);
    let vmax = (4.0 + 0.3 * (rel.norm() - 6.0)).clamp(4.0, 9.0);
    if v_corr.norm() > vmax {
        v_corr = v_corr.normalized() * vmax;
    }
    let v_des = target.vel + omega.cross(rel) + v_corr + extra_vel;
    let v_rot = (chaser.vel - target.vel) - omega.cross(rel);
    (v_des - chaser.vel) * (2.0 * gain)
        + (target.grav - chaser.grav) * fade
        + omega.cross(omega.cross(rel))
        + omega.cross(v_rot) * 2.0
}

/// Where to hold relative to `target` at `dist`: in the direction of `rel` but
/// mostly along the target's orbit (radial offsets cost the most thrust).
pub fn hold_offset(world: &World3, target: &Particle, rel: Vec3, dist: f64) -> Vec3 {
    let b = arena::dominant_body(world, target.pos);
    let radial = (target.pos - world.bodies[b].pos).normalized();
    let mut d = rel - radial * (rel.dot(radial) * 0.7);
    if d.norm() < 1e-6 {
        d = (target.vel - world.bodies[b].vel).normalized();
    }
    d.normalized() * dist
}

/// The built-in pilot used by `--demo` and the headless bot test: turn to the
/// nearest enemy, hold ~3 units from it, jink sideways, keep clear of the
/// surface and fire the laser when the crosshair is on the target.
pub fn autopilot(g: &Game) -> Controls {
    let mut c = Controls::default();
    if !g.alive() {
        return c;
    }
    let pl = &g.player;
    let pp = pl.body.pos;
    let target = g
        .enemies
        .iter()
        .min_by(|a, b| (a.body.pos - pp).norm2().partial_cmp(&(b.body.pos - pp).norm2()).unwrap());
    let mut want = Vec3::ZERO;
    if let Some(t) = target {
        let rel = t.body.pos - pp;
        let dist = rel.norm();
        let dir = rel / dist.max(1e-9);
        c.aim = Some(dir);
        let off = pl.att.fwd.dot(dir).clamp(-1.0, 1.0).acos();
        let tol = (t.kind.radius() / dist.max(0.1)).atan() * 0.8;
        c.laser = off < tol && dist < LASER_RANGE && pl.overheat <= 0.0;
        // hold ~3 units from the target, jinking sideways so plasma bolts miss
        let jink = pl.att.right() * ((g.time * 1.3).sin() * 0.8) + pl.att.up * ((g.time * 0.9).cos() * 0.5);
        let hold = hold_offset(&g.world, &t.body, -rel, DRONE_HOLD);
        want += station_keep(&g.world, &pl.body, &t.body, hold, 1.2, jink);
    }
    if target.is_none() {
        // nothing to fight: settle into a circular orbit
        c.brake = true;
    }
    // keep clear of the surface, allowing for the stopping distance
    let (bi, alt) = g.world.nearest_surface(pp);
    let b = &g.world.bodies[bi];
    let out = (pp - b.pos).normalized();
    let vr = (pl.body.vel - b.vel).dot(out).min(0.0);
    let margin = 1.2 + vr * vr / (2.0 * 6.0);
    if alt < margin {
        want += out * (8.0 * (margin - alt) - 3.0 * vr);
        c.brake = false;
    }
    let local = pl.att.to_local(want);
    c.thrust = Vec3::new(
        if local.x >= 0.0 { local.x / MAIN_THRUST } else { local.x / REVERSE_THRUST },
        local.y / RCS_THRUST,
        local.z / RCS_THRUST,
    );
    c.thrust = Vec3::new(c.thrust.x.clamp(-1.0, 1.0), c.thrust.y.clamp(-1.0, 1.0), c.thrust.z.clamp(-1.0, 1.0));
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::steps_for;

    fn idle() -> Controls {
        Controls::default()
    }

    /// A game with no enemies (they are removed) and the phase forced to combat.
    fn empty_game() -> Game {
        let mut g = Game::new(1);
        g.enemies.clear();
        g.phase = Phase::Victory { bonus: 0 }; // no wave logic
        g
    }

    #[test]
    fn attitude_rotations_follow_conventions() {
        let mut a = Attitude::new(Vec3::X, Vec3::Z);
        assert!((a.right() - (-Vec3::Y)).norm() < 1e-12);
        a.rotate(0.1, 0.0, 0.0);
        assert!(a.fwd.z > 0.09, "pitch up raises the nose");
        let mut a = Attitude::new(Vec3::X, Vec3::Z);
        a.rotate(0.0, 0.1, 0.0);
        assert!(a.fwd.dot(a.right()).abs() < 1e-12);
        assert!(a.fwd.y < -0.09, "yaw right turns towards the right wing (-y)");
        let mut a = Attitude::new(Vec3::X, Vec3::Z);
        a.rotate(0.0, 0.0, 0.1);
        assert!(a.up.y < -0.09, "roll right tips the up vector to the right");
        let mut a = Attitude::new(Vec3::X, Vec3::Z);
        let rem = a.turn_towards(Vec3::Y, 0.5);
        assert!((rem - (std::f64::consts::FRAC_PI_2 - 0.5)).abs() < 1e-9);
        let rem = a.turn_towards(Vec3::Y, 10.0);
        assert!(rem.abs() < 1e-12 && (a.fwd - Vec3::Y).norm() < 1e-9);
    }

    #[test]
    fn laser_ray_sphere_hit_test() {
        let c = Vec3::new(5.0, 0.0, 0.0);
        assert!((ray_sphere(Vec3::ZERO, Vec3::X, c, 1.0).unwrap() - 4.0).abs() < 1e-12);
        assert!(ray_sphere(Vec3::ZERO, -Vec3::X, c, 1.0).is_none(), "behind");
        assert!(ray_sphere(Vec3::ZERO, Vec3::Y, c, 1.0).is_none(), "miss");
        let grazing = Vec3::new(5.0, 0.99, 0.0).normalized();
        assert!(ray_sphere(Vec3::ZERO, grazing, c, 1.0).is_some());
        assert_eq!(ray_sphere(c, Vec3::Y, c, 1.0), Some(0.0), "inside");

        // In the game: a drone straight ahead takes 60 HP per real second.
        let mut g = empty_game();
        let ahead = g.player.body.pos + g.player.att.fwd * 2.0;
        let mut e = Game::new(1).enemies[0].clone();
        e.body = Particle::new(&g.world, ahead, g.player.body.vel);
        e.hp = 1e6;
        e.cooldown = 1e9;
        g.enemies.push(e);
        let fire = Controls { laser: true, ..idle() };
        let n = steps_for(0.5);
        for _ in 0..n {
            g.step(&fire);
            g.player.att = Attitude::new(g.enemies[0].body.pos - g.player.body.pos, g.player.att.up);
        }
        let dealt = 1e6 - g.enemies[0].hp;
        assert!((dealt - 30.0).abs() < 0.5, "dealt {dealt}");
        assert_eq!(g.laser.hit_enemy, Some(g.enemies[0].id));
        // Kronos blocks the beam.
        let mut g = empty_game();
        let k = g.world.bodies[KRONOS].pos;
        g.player.att = Attitude::new(k - g.player.body.pos, Vec3::Z);
        g.step(&fire);
        assert_eq!(g.laser.hit_body, Some(KRONOS));
        assert!(((g.laser.end - k).norm() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn intercept_leads_moving_target() {
        let (dir, t) = intercept(Vec3::new(10.0, 0.0, 0.0), Vec3::new(0.0, 3.0, 0.0), 5.0).unwrap();
        let target_at = Vec3::new(10.0, 3.0 * t, 0.0);
        assert!((dir * (5.0 * t) - target_at).norm() < 1e-9);
        assert!(intercept(Vec3::new(10.0, 0.0, 0.0), Vec3::new(9.0, 0.0, 0.0), 5.0).is_none());
    }

    #[test]
    fn torpedo_follows_predicted_arc() {
        let mut g = empty_game();
        // Aim off-prograde so the arc is visibly curved.
        g.player.att.rotate(0.3, 0.6, 0.0);
        let f = g.torpedo_forecast(TORPEDO_PREDICT_STEPS, 50);
        assert!(f.path.impact.is_none());
        let fire = Controls { fire_torpedo: true, ..idle() };
        g.step(&fire);
        assert_eq!(g.torpedoes.len(), 1);
        assert_eq!(g.player.torpedoes, TORPEDOES_START - 1);
        for k in 1..=TORPEDO_PREDICT_STEPS {
            if k > 1 {
                g.step(&idle());
            }
            if k % 50 == 0 {
                let p = g.torpedoes[0].body.pos;
                assert!((p - f.path.points[k / 50]).norm() < 1e-9, "step {k}: {p:?} vs {:?}", f.path.points[k / 50]);
            }
        }
        // The arc really bends: the end point is far from the straight line.
        let p0 = f.path.points[0];
        let u = (f.path.points[1] - p0).normalized();
        let end = *f.path.points.last().unwrap() - p0;
        let off_line = (end - u * end.dot(u)).norm();
        println!("torpedo arc: end {off_line:.2} off the launch line over {:.2}", end.norm());
        assert!(off_line > 2.0, "arc deviates only {off_line} from a straight line");
    }

    #[test]
    fn pilot_view_arc_starts_along_the_nose_and_bends() {
        let g = empty_game();
        let f = g.torpedo_forecast(TORPEDO_PREDICT_STEPS, 20);
        let origin = g.player.body.pos;
        let v = f.pilot_view(origin);
        assert_eq!(v.len(), f.path.points.len());
        // starts at the torpedo port, initially along the nose
        let port = g.torpedo_launch().0;
        assert!((v[0] - port).norm() < 1e-12);
        let d1 = (v[1] - v[0]).normalized();
        assert!(d1.dot(g.player.att.fwd) > 0.99, "{d1:?}");
        // ...and visibly bends (tidal + Coriolis in the rotating view frame)
        let end = *v.last().unwrap() - v[0];
        let off = (end - g.player.att.fwd * end.dot(g.player.att.fwd)).norm();
        println!("pilot-view arc: end {off:.2} off the nose line over {:.2}", end.norm());
        assert!(off > 1.0, "pilot-view arc only {off} off the straight line");
    }

    #[test]
    fn attitude_hold_turns_with_the_orbit() {
        let mut g = empty_game();
        let k = g.world.bodies[KRONOS].clone();
        let local = |g: &Game| {
            let r = (g.player.body.pos - k.pos).normalized();
            (g.player.att.fwd.dot(r), g.player.att.up.dot(Vec3::Z))
        };
        let a0 = local(&g);
        for _ in 0..steps_for(4.0) {
            g.step(&idle());
        }
        let a1 = local(&g);
        assert!((a0.0 - a1.0).abs() < 0.02 && (a0.1 - a1.1).abs() < 0.02, "{a0:?} vs {a1:?}");
        // without the hold the nose stays fixed in inertial space
        let mut g = empty_game();
        g.attitude_hold = false;
        let f0 = g.player.att.fwd;
        for _ in 0..steps_for(4.0) {
            g.step(&idle());
        }
        assert_eq!(g.player.att.fwd, f0);
    }

    #[test]
    fn drones_chase_a_fleeing_player() {
        let mut g = Game::new(1);
        for e in &mut g.enemies {
            e.cooldown = 1e9;
        }
        // drop into a lower, faster orbit: the drones must follow
        for _ in 0..steps_for(2.0) {
            g.step(&Controls { brake: false, thrust: Vec3::new(-1.0, 0.0, 0.0), ..idle() });
        }
        for _ in 0..steps_for(4.0) {
            g.step(&Controls { brake: true, ..idle() });
        }
        for _ in 0..steps_for(30.0) {
            g.step(&idle());
        }
        assert!(g.alive());
        for e in &g.enemies {
            let d = (e.body.pos - g.player.body.pos).norm();
            // (without the pursuit logic they end up > 100 units away)
            assert!(d < 14.0, "drone left behind at {d}");
        }
    }

    #[test]
    fn torpedo_blast_kills_drone_and_forecast_predicts_it() {
        let mut g = Game::new(1);
        g.enemies.truncate(1);
        g.enemies[0].active = false;
        let base = Attitude::new(g.enemies[0].body.pos - g.player.body.pos, g.player.att.up);
        // search the aim around the direct line until the forecast reports a hit
        let mut found = None;
        'search: for i in 0..=30 {
            for j in 0..=30 {
                let mut a = base;
                a.rotate((i as f64 - 15.0) * 0.02, (j as f64 - 15.0) * 0.02, 0.0);
                g.player.att = a;
                if let Some(h) = g.torpedo_forecast(TORPEDO_PREDICT_STEPS, 20).hit {
                    found = Some((a, h));
                    break 'search;
                }
            }
        }
        let (aim, (id, at, t_hit, _)) = found.expect("some aim near the drone should hit");
        assert_eq!(id, g.enemies[0].id);
        g.player.att = aim;
        g.step(&Controls { fire_torpedo: true, ..idle() });
        let mut killed_at = None;
        for k in 0..TORPEDO_PREDICT_STEPS {
            g.step(&idle());
            if g.events.iter().any(|e| matches!(e, Event::Kill { kind: EnemyKind::Drone, .. })) {
                killed_at = Some(k + 2);
                break;
            }
        }
        let k = killed_at.expect("torpedo did not kill the drone");
        assert!(((k as f64) * DT - t_hit).abs() < 2.0 * DT, "detonation at step {k}, forecast t {t_hit}");
        let blast = g.events.iter().find_map(|e| match e {
            Event::Explosion { pos, big: false, .. } => Some(*pos),
            _ => None,
        });
        assert!((blast.unwrap() - at).norm() < 1e-6);
        assert_eq!(g.score, 100 + g.player.hull.round() as u32 * 2, "kill + wave bonus");
        assert_eq!(g.pickups.len(), 1);
    }

    #[test]
    fn shield_absorbs_then_hull_and_regenerates_after_delay() {
        let mut g = empty_game();
        g.damage_player(30.0);
        assert_eq!((g.player.shield, g.player.hull), (20.0, 100.0));
        g.damage_player(30.0);
        assert_eq!((g.player.shield, g.player.hull), (0.0, 90.0));
        for _ in 0..steps_for(1.9) {
            g.step(&idle());
        }
        assert_eq!(g.player.shield, 0.0, "no regeneration within 2 s of a hit");
        for _ in 0..steps_for(1.1) {
            g.step(&idle());
        }
        // regenerating for ~1.0 s at 15/s
        assert!((g.player.shield - 15.0).abs() < 0.2, "shield {}", g.player.shield);
        for _ in 0..steps_for(5.0) {
            g.step(&idle());
        }
        assert_eq!(g.player.shield, SHIELD_MAX);
        assert_eq!(g.player.hull, 90.0, "hull does not regenerate");
    }

    #[test]
    fn plasma_bolt_hits_player() {
        let mut g = empty_game();
        let p = g.player.body.pos + g.player.att.fwd * 1.0;
        let v = g.player.body.vel - g.player.att.fwd * BOLT_SPEED;
        g.bolts.push(Bolt { body: Particle::new(&g.world, p, v), age: 0.0, heavy: false });
        for _ in 0..steps_for(1.0) {
            g.step(&idle());
        }
        assert!(g.bolts.is_empty());
        assert_eq!(g.player.shield, SHIELD_MAX - BOLT_DAMAGE);
    }

    #[test]
    fn laser_heat_and_overheat() {
        let mut g = empty_game();
        let fire = Controls { laser: true, ..idle() };
        for _ in 0..steps_for(2.4) {
            g.step(&fire);
        }
        assert!(g.laser.firing && (g.player.heat - 0.96).abs() < 0.01, "heat {}", g.player.heat);
        let mut overheated_at = None;
        for k in 0..steps_for(0.3) {
            g.step(&fire);
            if overheated_at.is_none() && g.player.overheat > 0.0 {
                overheated_at = Some(k);
            }
        }
        assert!(overheated_at.is_some(), "should overheat after 2.5 s of fire");
        assert!(!g.laser.firing);
        for _ in 0..steps_for(1.5) {
            g.step(&fire);
        }
        assert!(!g.laser.firing, "locked out for 2 s");
        for _ in 0..steps_for(0.5) {
            g.step(&fire);
        }
        assert!(g.laser.firing, "fires again after the cool-down");
        // cooling when idle
        let h = g.player.heat;
        for _ in 0..steps_for(0.5) {
            g.step(&idle());
        }
        assert!(g.player.heat < h);
    }

    #[test]
    fn waves_progress_with_spec_counts() {
        let mut g = Game::new(1);
        assert_eq!(g.enemies.len(), 3);
        assert!(g.enemies.iter().all(|e| e.kind == EnemyKind::Drone));
        for e in &g.enemies {
            let d = (e.body.pos - g.player.body.pos).norm();
            assert!((2.8..=5.6).contains(&d), "wave-1 drone at distance {d}");
        }
        for e in &mut g.enemies {
            e.hp = 0.0;
        }
        g.step(&idle());
        assert_eq!(g.kills, 3);
        assert_eq!(g.phase, Phase::WaveClear { timer: WAVE_CLEAR_DELAY, bonus: 200 });
        assert_eq!(g.score, 300 + 200);
        for _ in 0..steps_for(WAVE_CLEAR_DELAY) + 2 {
            g.step(&idle());
        }
        assert_eq!(g.wave, 2);
        assert_eq!(g.phase, Phase::Combat);
        assert_eq!(g.enemies.len(), 5);
        // wave 2: distinct inclinations
        let incl: Vec<f64> = g
            .enemies
            .iter()
            .map(|e| {
                let k = &g.world.bodies[KRONOS];
                let h = (e.body.pos - k.pos).cross(e.body.vel - k.vel);
                (h.z / h.norm()).acos().to_degrees()
            })
            .collect();
        assert!(incl.iter().filter(|i| **i > 5.0).count() >= 4, "{incl:?}");
        for e in &mut g.enemies {
            e.hp = 0.0;
        }
        g.step(&idle());
        g.next_wave(); // Enter skips the delay
        assert_eq!(g.wave, 3);
        let gunships = g.enemies.iter().filter(|e| e.kind == EnemyKind::Gunship).count();
        assert_eq!((g.enemies.len(), gunships), (5, 1));
        assert_eq!(Game::wave_composition(3), (4, 1));
        for e in &mut g.enemies {
            e.hp = 0.0;
        }
        g.step(&idle());
        assert!(matches!(g.phase, Phase::Victory { .. }));
        assert_eq!(g.score, 300 + 200 + 500 + 200 + 400 + 500 + 200);
    }

    #[test]
    fn death_by_crash() {
        let mut g = empty_game();
        let k = g.world.bodies[KRONOS].pos;
        g.player.body = Particle::new(&g.world, k + Vec3::new(0.0, 0.0, 2.3), g.world.bodies[KRONOS].vel);
        for _ in 0..steps_for(10.0) {
            g.step(&idle());
        }
        assert_eq!(g.phase, Phase::Dead(DeathCause::Crash("Kronos".into())));
        assert!(g.events.contains(&Event::Died));
    }

    #[test]
    fn death_by_hull_zero() {
        let mut g = empty_game();
        g.damage_player(SHIELD_MAX + HULL_MAX - 1.0);
        assert!(g.alive());
        assert_eq!(g.player.hull, 1.0);
        g.damage_player(5.0);
        assert_eq!(g.phase, Phase::Dead(DeathCause::HullDestroyed));
    }

    #[test]
    fn lost_after_5_seconds_beyond_40() {
        let mut g = empty_game();
        let k = g.world.bodies[KRONOS].clone();
        // far out, moving outward slowly (escape speed at r=41 is ~3.1)
        g.player.body = Particle::new(&g.world, k.pos + Vec3::new(41.0, 0.0, 0.0), k.vel + Vec3::new(4.0, 0.0, 0.0));
        for _ in 0..steps_for(4.9) {
            g.step(&idle());
        }
        assert!(g.alive(), "still within the grace period");
        assert!(g.lost_timer > 4.8);
        for _ in 0..steps_for(0.2) {
            g.step(&idle());
        }
        assert_eq!(g.phase, Phase::Dead(DeathCause::Lost));
        // Coming back inside 40 resets the countdown.
        let mut g = empty_game();
        g.player.body = Particle::new(&g.world, k.pos + Vec3::new(40.2, 0.0, 0.0), k.vel + Vec3::new(-3.0, 0.0, 0.0));
        for _ in 0..steps_for(6.0) {
            g.step(&idle());
        }
        assert!(g.alive());
        assert_eq!(g.lost_timer, 0.0);
    }

    #[test]
    fn pickups_apply_and_cap() {
        let mut g = empty_game();
        g.player.hull = 50.0;
        g.player.fuel = 70.0;
        for kind in [PickupKind::Hull, PickupKind::Torpedoes, PickupKind::Fuel, PickupKind::Hull, PickupKind::Hull] {
            let b = Particle::new(&g.world, g.player.body.pos, g.player.body.vel);
            g.pickups.push(Pickup { body: b, kind, age: 0.0 });
            g.step(&idle());
        }
        assert!(g.pickups.is_empty());
        assert_eq!(g.player.hull, HULL_MAX);
        assert_eq!(g.player.torpedoes, TORPEDOES_START + 2);
        assert_eq!(g.player.fuel, FUEL_MAX);
        assert_eq!(g.events.iter().filter(|e| matches!(e, Event::Picked { .. })).count(), 5);
    }

    #[test]
    fn thrust_and_brake_use_fuel() {
        let mut g = empty_game();
        let v0 = g.player.body.vel;
        let push = Controls { thrust: Vec3::new(1.0, 0.0, 0.0), ..idle() };
        for _ in 0..1000 {
            g.step(&push);
        }
        assert!((FUEL_MAX - g.player.fuel - MAIN_THRUST * 1000.0 * DT).abs() < 1e-6);
        assert!((g.player.body.vel - v0).norm() > 3.0);
        // The brake brings the orbit back to circular around Kronos.
        for _ in 0..steps_for(10.0) {
            g.step(&Controls { brake: true, ..idle() });
        }
        let vc = arena::circular_velocity(&g.world, KRONOS, g.player.body.pos, g.player.body.vel);
        assert!((g.player.body.vel - vc).norm() < 0.05, "not circular: {:?} vs {vc:?}", g.player.body.vel);
        // empty tank: no more thrust
        g.player.fuel = 0.0;
        let grav_only = {
            let mut c = g.clone();
            c.step(&idle());
            c.player.body.vel
        };
        g.step(&push);
        assert!((g.player.body.vel - grav_only).norm() < 1e-12);
    }

    #[test]
    fn enemies_do_not_crash_while_following_a_breathing_orbit() {
        // The demo pilot's orbit dips towards Kronos and climbs again; enemies
        // following it must circularise instead of falling into the planet.
        let mut g = Game::new(3);
        let n = g.enemies.len();
        for _ in 0..(25.0 * 60.0) as usize {
            let mut c = autopilot(&g);
            c.laser = false;
            g.advance(1.0 / 60.0, &c);
            g.player.hull = HULL_MAX; // keep the target alive for the whole run
        }
        assert!(g.alive(), "{:?}", g.phase);
        assert_eq!(g.enemies.len(), n, "an enemy crashed");
        for e in &g.enemies {
            let (_, alt) = g.world.nearest_surface(e.body.pos);
            assert!(alt > 0.3, "enemy {} skimming the surface: {alt}", e.id);
        }
    }

    #[test]
    fn drone_spawn_orbit_stays_bound() {
        let g = Game::new(2);
        for e in &g.enemies {
            let mut w = g.world.clone();
            let mut p = e.body;
            for _ in 0..(30.0 / DT) as usize {
                arena::step_with(&mut w, &mut p, DT);
                assert!(w.collision(p.pos).is_none(), "drone crashed");
            }
            let en = arena::orbital_energy(&w, KRONOS, p.pos, p.vel);
            let r = (p.pos - w.bodies[KRONOS].pos).norm();
            assert!(en < 0.0 && r < 8.0, "drone unbound: energy {en}, r {r}");
        }
        // ...and a drone under AI keeps near the (coasting) player.
        let mut g = Game::new(1);
        g.enemies.truncate(1);
        for e in &mut g.enemies {
            e.cooldown = 1e9;
        }
        let mut dmax = 0.0f64;
        for k in 0..steps_for(20.0) {
            g.step(&idle());
            assert_eq!(g.enemies.len(), 1, "drone lost after {k} steps: {:?}", g.events);
            let d = (g.enemies[0].body.pos - g.player.body.pos).norm();
            dmax = dmax.max(d);
        }
        let d = (g.enemies[0].body.pos - g.player.body.pos).norm();
        println!("drone hold: final {d:.2}, max {dmax:.2}");
        assert!((1.5..5.0).contains(&d) && dmax < 7.0, "drone at {d} (max {dmax})");
    }

    #[test]
    fn autopilot_bot_kills_a_wave_1_drone_without_dying() {
        let mut g = Game::new(1);
        let limit = steps_for(40.0);
        let mut steps = 0;
        while g.kills == 0 && steps < limit {
            let c = autopilot(&g);
            g.step(&c);
            steps += 1;

            assert!(g.alive(), "bot died: {:?} after {steps} steps", g.phase);
        }
        assert!(g.kills >= 1, "no kill within {limit} steps (hull {}, shield {})", g.player.hull, g.player.shield);
        // keep flying a while longer: still alive
        for _ in 0..steps_for(10.0) {
            let c = autopilot(&g);
            g.step(&c);
        }
        assert!(g.alive(), "{:?}", g.phase);
        println!("bot: first kill after {:.1} s real; after +10 s kills {} hull {:.0}", steps as f64 * REAL_PER_STEP, g.kills, g.player.hull);
    }
}

