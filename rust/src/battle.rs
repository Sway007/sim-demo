//! Game rules of "怒海长空 Ocean Aces" (docs/GAME_DESIGN.md §4–§6): guns and
//! bombs with real ballistics, enemy fighters / bombers flying the same
//! [`flight`](crate::flight) model under an AI state machine, the enemy
//! carrier and destroyers with predictive flak, carrier launches, waves,
//! scoring, the out-of-zone rule and the demo autopilot. Pure (no rendering),
//! unit-tested; the `ocean-aces` binary renders it and turns input into
//! [`Controls`].
//!
//! World frame: metres, Z up, sea level z = 0, battle zone centred on the
//! origin.

use crate::flight::{
    angle_between, deg, dir_from, heading_dir, kmh, lerp, perp, Airframe, Assistant, Plane, Quat, Stick, BOMBER, DT,
    FIGHTER, G,
};
use crate::vec3::Vec3;
use std::f64::consts::PI;

// ---------------------------------------------------------------------------
// Constants (design §3–§6)

/// Radius of the battle zone (m); beyond it a warning, then the pilot has
/// `ZONE_GRACE` seconds to come back.
pub const ZONE_RADIUS: f64 = 8000.0;
pub const ZONE_GRACE: f64 = 10.0;

/// Player guns: 4 guns, 40 rounds/s together.
pub const GUN_RATE: f64 = 40.0;
pub const MUZZLE_SPEED: f64 = 850.0;
/// Bullets disappear after this distance (m).
pub const BULLET_RANGE: f64 = 800.0;
/// Quadratic air-drag constant of a bullet: a = -k·|v|·v (1/m).
pub const BULLET_DRAG: f64 = 5.0e-5;
pub const GUN_DAMAGE: f64 = 6.0;
pub const AMMO: u32 = 1600;
/// Every n-th round is a tracer.
pub const TRACER_EVERY: u32 = 4;
/// Gun muzzles (body frame: X forward, Y left, Z up) of the player's fighter,
/// harmonised on the boresight at `CONVERGENCE` metres.
pub const GUN_PORTS: [(f64, f64, f64); 4] = [(1.3, 2.45, -0.35), (1.2, 2.95, -0.38), (1.3, -2.45, -0.35), (1.2, -2.95, -0.38)];
pub const CONVERGENCE: f64 = 300.0;

/// Bombs per wave, their drag (terminal velocity ~250 m/s), blast radius and damage.
pub const BOMBS: u32 = 2;
pub const BOMB_DRAG: f64 = G / (250.0 * 250.0);
pub const BOMB_RADIUS: f64 = 30.0;
pub const BOMB_DAMAGE: f64 = 900.0;
/// Bomb rack under the fuselage (body frame).
pub const BOMB_RACK: (f64, f64, f64) = (0.2, 0.0, -1.0);

pub const PLAYER_HP: f64 = 100.0;
pub const FIGHTER_HP: f64 = 100.0;
pub const BOMBER_HP: f64 = 350.0;
pub const CARRIER_HP: f64 = 3000.0;
pub const DESTROYER_HP: f64 = 800.0;

pub const SCORE_FIGHTER: u32 = 100;
pub const SCORE_BOMBER: u32 = 300;
pub const SCORE_DESTROYER: u32 = 800;
pub const SCORE_CARRIER: u32 = 2000;

/// Enemy fighter guns.
pub const ENEMY_GUN_RATE: f64 = 16.0;
pub const ENEMY_GUN_DAMAGE: f64 = 1.5;
pub const ENEMY_FIRE_CONE: f64 = 3.0 * PI / 180.0;
pub const ENEMY_FIRE_RANGE: f64 = 600.0;
/// Bomber turret guns.
pub const TURRET_RATE: f64 = 5.0;
pub const TURRET_DAMAGE: f64 = 1.0;
pub const TURRET_RANGE: f64 = 600.0;
/// Bomber turret positions (body frame): dorsal, tail.
pub const TURRETS: [(f64, f64, f64); 2] = [(1.5, 0.0, 1.9), (-8.6, 0.0, 1.0)];

/// Flak: shell speed, reach, burst radius, damage at the centre / edge.
pub const FLAK_SPEED: f64 = 650.0;
pub const FLAK_RANGE: f64 = 3200.0;
pub const FLAK_RADIUS: f64 = 25.0;
pub const FLAK_DAMAGE: (f64, f64) = (18.0, 4.0);
/// Seconds between shots of one AA mount.
pub const FLAK_INTERVAL: f64 = 4.0;
/// Carrier launch interval (s).
pub const LAUNCH_INTERVAL: f64 = 25.0;
/// Most enemy aircraft alive at once (launches pause at the cap).
pub const MAX_ENEMY_PLANES: usize = 8;
/// Enemy aircraft keep at least this altitude (m).
pub const AI_FLOOR: f64 = 150.0;

pub const WAVES: usize = 3;

// ---------------------------------------------------------------------------
// Small helpers

/// Deterministic xorshift RNG.
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.next()
    }
    /// Approximately normal (sum of uniforms), unit variance.
    pub fn gauss(&mut self) -> f64 {
        (0..4).map(|_| self.next()).sum::<f64>() * 1.732 - 3.464
    }
}

fn body_point(p: &Plane, o: (f64, f64, f64)) -> Vec3 {
    p.pos + p.att.rotate(Vec3::new(o.0, o.1, o.2))
}

/// Distance a bullet travels in `t` seconds under quadratic drag from speed `u`.
pub fn bullet_distance(u: f64, t: f64) -> f64 {
    (1.0 + BULLET_DRAG * u * t).ln() / BULLET_DRAG
}

/// Time a bullet needs to travel `s` metres from speed `u`.
pub fn bullet_time(u: f64, s: f64) -> f64 {
    ((BULLET_DRAG * s).exp() - 1.0) / (BULLET_DRAG * u)
}

/// Ballistic drop (m) of a bullet after `s` metres (no-drag vertical, drag-slowed time).
pub fn bullet_drop(u: f64, s: f64) -> f64 {
    let t = bullet_time(u, s);
    0.5 * G * t * t
}

/// Where the guns must point to hit a target: returns the aim point (world)
/// and the time of flight. Bullets inherit the shooter's velocity, fly at
/// `u` relative to it, slow down with drag and drop under gravity.
pub fn lead_point(shooter: Vec3, shooter_vel: Vec3, target: Vec3, target_vel: Vec3, u: f64) -> (Vec3, f64) {
    lead_point_acc(shooter, shooter_vel, target, target_vel, Vec3::ZERO, u)
}

/// [`lead_point`] for a target that is also accelerating (turning) with `target_acc`.
pub fn lead_point_acc(shooter: Vec3, shooter_vel: Vec3, target: Vec3, target_vel: Vec3, target_acc: Vec3, u: f64) -> (Vec3, f64) {
    let mut t = (target - shooter).norm() / u;
    let mut rel = target - shooter;
    for _ in 0..6 {
        rel = target - shooter + (target_vel - shooter_vel) * t + target_acc * (0.5 * t * t) + Vec3::new(0.0, 0.0, 0.5 * G * t * t);
        t = bullet_time(u, rel.norm()).min(3.0);
    }
    (shooter + rel, t)
}

/// One bullet-like step with quadratic drag and gravity (semi-implicit Euler).
fn ballistic_step(pos: &mut Vec3, vel: &mut Vec3, drag: f64, dt: f64) {
    let a = Vec3::new(0.0, 0.0, -G) - *vel * (drag * vel.norm());
    *vel += a * dt;
    *pos += *vel * dt;
}

/// Predicted impact point (on the sea, z = `ground`) and fall time of a bomb
/// released at `pos` with velocity `vel` (coarser integration than the game's).
pub fn predict_bomb(pos: Vec3, vel: Vec3, ground: f64) -> Option<(Vec3, f64)> {
    let (mut p, mut v) = (pos, vel);
    let dt = 0.02;
    let mut t = 0.0;
    if p.z <= ground {
        return Some((p, 0.0));
    }
    while t < 120.0 {
        let prev = p;
        ballistic_step(&mut p, &mut v, BOMB_DRAG, dt);
        t += dt;
        if p.z <= ground {
            let f = (prev.z - ground) / (prev.z - p.z);
            return Some((lerp(prev, p, f), t - dt + f * dt));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Islands

/// A low island (cone with a sandy rim): centre, radius, peak height.
#[derive(Clone, Copy, Debug)]
pub struct Island {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub height: f64,
}

pub const ISLANDS: [Island; 4] = [
    Island { x: 2600.0, y: 2400.0, radius: 420.0, height: 120.0 },
    Island { x: -2900.0, y: -2700.0, radius: 560.0, height: 170.0 },
    Island { x: 4300.0, y: -2100.0, radius: 300.0, height: 75.0 },
    Island { x: -1200.0, y: 4600.0, radius: 380.0, height: 95.0 },
];

impl Island {
    /// Terrain height (m) at a horizontal position (0 off the island).
    pub fn height_at(&self, x: f64, y: f64) -> f64 {
        let d = ((x - self.x).powi(2) + (y - self.y).powi(2)).sqrt() / self.radius;
        if d >= 1.0 {
            return 0.0;
        }
        // flat beach outside 0.8, a rounded hill inside
        let k = ((1.0 - d) / 0.85).min(1.0);
        self.height * k * k * (3.0 - 2.0 * k) - 2.0 * (d - 0.85).max(0.0) / 0.15
    }
}

pub fn terrain_height(x: f64, y: f64) -> f64 {
    ISLANDS.iter().map(|i| i.height_at(x, y)).fold(0.0, f64::max)
}

// ---------------------------------------------------------------------------
// Aircraft

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CraftKind {
    Player,
    Fighter,
    Bomber,
}

impl CraftKind {
    pub fn max_hp(self) -> f64 {
        match self {
            CraftKind::Player => PLAYER_HP,
            CraftKind::Fighter => FIGHTER_HP,
            CraftKind::Bomber => BOMBER_HP,
        }
    }
    /// Hit-sphere radius (m).
    pub fn radius(self) -> f64 {
        match self {
            CraftKind::Bomber => 9.5,
            _ => 5.0,
        }
    }
    pub fn score(self) -> u32 {
        match self {
            CraftKind::Bomber => SCORE_BOMBER,
            _ => SCORE_FIGHTER,
        }
    }
    pub fn airframe(self) -> Airframe {
        match self {
            CraftKind::Bomber => BOMBER,
            _ => FIGHTER,
        }
    }
}

/// AI state machine (design §6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ai {
    /// Circle a point until the player comes close.
    Patrol,
    /// Stay with the bombers until the player comes close.
    Escort,
    /// Pursue the player with lead; fire inside the cone.
    Chase,
    /// Break away (too close / hit): fly `dir` for `t` more seconds.
    Evade { t: f64, dir: Vec3 },
    /// Bombers: fly the formation heading.
    Formation,
    /// Catapult run along the carrier deck (`s` metres travelled).
    Launching { ship: usize, s: f64, v: f64 },
    /// Shot down: burning, spinning, falling.
    Falling,
    /// Player (not AI).
    Pilot,
}

#[derive(Clone, Debug)]
pub struct Craft {
    pub id: u32,
    pub kind: CraftKind,
    pub plane: Plane,
    pub hp: f64,
    pub ai: Ai,
    /// Seconds since the last hit taken, and damage taken recently.
    pub since_hit: f64,
    pub recent_damage: f64,
    /// Guns firing this frame (for muzzle flashes / sound).
    pub firing: bool,
    pub turret_firing: [bool; 2],
    gun_cd: f64,
    turret_cd: [f64; 2],
    burst: f64,
    break_cd: f64,
    /// Formation slot (bombers / escorts), relative to the leader in its heading frame.
    pub slot: Vec3,
    /// Current aim direction (diagnostics).
    pub aim: Vec3,
    /// Smoothed acceleration (for lead computing against turning targets).
    pub accel: Vec3,
    /// Patrol centre and altitude.
    pub home: Vec3,
    pub spin: f64,
    phase: f64,
}

impl Craft {
    pub fn new(id: u32, kind: CraftKind, pos: Vec3, heading: f64, speed: f64) -> Craft {
        let mut plane = Plane::new(kind.airframe(), pos, heading, speed);
        plane.seed = plane.seed.wrapping_add(id as u64 * 7919);
        Craft {
            id,
            kind,
            plane,
            hp: kind.max_hp(),
            ai: if kind == CraftKind::Player { Ai::Pilot } else { Ai::Chase },
            since_hit: 99.0,
            recent_damage: 0.0,
            firing: false,
            turret_firing: [false; 2],
            gun_cd: 0.0,
            turret_cd: [0.3, 0.9],
            burst: 0.0,
            break_cd: 4.0 + id as f64 % 5.0,
            slot: Vec3::ZERO,
            aim: heading_dir(heading),
            accel: Vec3::ZERO,
            home: pos,
            spin: 0.0,
            phase: id as f64 * 1.37,
        }
    }
    pub fn alive(&self) -> bool {
        self.hp > 0.0 && self.ai != Ai::Falling
    }
    /// Damaged below 40%: trails black smoke.
    pub fn smoking(&self) -> bool {
        self.hp < 0.4 * self.kind.max_hp()
    }
    pub fn launching(&self) -> bool {
        matches!(self.ai, Ai::Launching { .. })
    }
}

// ---------------------------------------------------------------------------
// Ships

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShipKind {
    Carrier,
    Destroyer,
}

/// Hull box, AA mounts and catapult of a ship type (ship frame: X bow, Y
/// port/left, Z up, origin at the waterline amidships).
#[derive(Clone, Debug)]
pub struct ShipLayout {
    /// Half length, half beam, hull height above the waterline (deck).
    pub half: (f64, f64, f64),
    /// Superstructure box: centre and half sizes (island / bridge).
    pub tower: (Vec3, Vec3),
    pub guns: Vec<Vec3>,
    /// Catapult start and the deck end (launch direction = +X).
    pub catapult: Vec3,
    pub funnel: Vec3,
}

impl ShipLayout {
    /// Matches `models::carrier()`: AA mounts at its `aa_0..7` points, flight
    /// deck at z = 17, island on the starboard side.
    pub fn carrier() -> ShipLayout {
        let guns = [(92.0, 1.0), (40.0, 1.0), (-40.0, 1.0), (-92.0, 1.0), (92.0, -1.0), (50.0, -1.0), (-40.0, -1.0), (-92.0, -1.0)]
            .iter()
            .map(|&(x, s)| Vec3::new(x, s * 16.6, 17.0))
            .collect();
        ShipLayout {
            half: (125.0, 15.0, 17.0),
            tower: (Vec3::new(18.0, -14.5, 27.0), Vec3::new(16.0, 3.0, 10.0)),
            guns,
            // fighters run the length of the flight deck to the bow
            catapult: Vec3::new(-40.0, 6.5, 18.6),
            funnel: Vec3::new(8.0, -16.2, 38.4),
        }
    }
    /// Matches `models::destroyer()` (AA mounts `aa_0`, `aa_1`).
    pub fn destroyer() -> ShipLayout {
        ShipLayout {
            half: (55.0, 5.5, 7.0),
            tower: (Vec3::new(18.0, 0.0, 10.0), Vec3::new(6.0, 3.0, 4.0)),
            guns: vec![Vec3::new(-24.5, 2.1, 8.4), Vec3::new(-24.5, -2.1, 8.4)],
            catapult: Vec3::ZERO,
            funnel: Vec3::new(2.4, 0.0, 13.4),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Ship {
    pub id: u32,
    pub kind: ShipKind,
    pub layout: ShipLayout,
    /// Waterline centre (z = sinking offset).
    pub pos: Vec3,
    pub heading: f64,
    pub speed: f64,
    /// Turn rate (rad/s): the ships steam in a wide circle inside the zone.
    pub turn_rate: f64,
    pub hp: f64,
    pub max_hp: f64,
    gun_cd: Vec<f64>,
    /// Muzzle flash timers of the AA mounts (front end).
    pub gun_flash: Vec<f64>,
    pub launch_timer: f64,
    /// Seconds since hp reached 0.
    pub sinking: Option<f64>,
    pub since_hit: f64,
    boom_cd: f64,
}

impl Ship {
    pub fn new(id: u32, kind: ShipKind, pos: Vec3, heading: f64, speed: f64, turn_rate: f64) -> Ship {
        let layout = if kind == ShipKind::Carrier { ShipLayout::carrier() } else { ShipLayout::destroyer() };
        let n = layout.guns.len();
        let hp = if kind == ShipKind::Carrier { CARRIER_HP } else { DESTROYER_HP };
        Ship {
            id,
            kind,
            layout,
            pos,
            heading,
            speed,
            turn_rate,
            hp,
            max_hp: hp,
            gun_cd: (0..n).map(|k| 0.6 + k as f64 * FLAK_INTERVAL / n as f64).collect(),
            gun_flash: vec![0.0; n],
            launch_timer: LAUNCH_INTERVAL,
            sinking: None,
            since_hit: 99.0,
            boom_cd: 0.0,
        }
    }

    pub fn alive(&self) -> bool {
        self.sinking.is_none()
    }

    /// Ship attitude: heading, plus list and bow-down trim while sinking.
    pub fn attitude(&self) -> Quat {
        let (list, trim) = match self.sinking {
            Some(t) => ((t * 1.6).min(28.0).to_radians(), (t * 0.35).min(6.0).to_radians()),
            None => (0.0, 0.0),
        };
        Quat::from_euler(self.heading, -trim, list)
    }

    /// World position of a point in the ship frame.
    pub fn world(&self, local: Vec3) -> Vec3 {
        self.pos + self.attitude().rotate(local)
    }

    pub fn velocity(&self) -> Vec3 {
        if self.sinking.is_some() {
            return heading_dir(self.heading) * (self.speed * 0.3);
        }
        heading_dir(self.heading) * self.speed
    }

    /// Point in the ship frame (ignoring list).
    pub fn local(&self, p: Vec3) -> Vec3 {
        self.attitude().unrotate(p - self.pos)
    }

    /// Distance from a world point to the hull box (0 inside).
    pub fn hull_distance(&self, p: Vec3) -> f64 {
        let l = self.local(p);
        let (hx, hy, hz) = self.layout.half;
        let dx = (l.x.abs() - hx).max(0.0);
        let dy = (l.y.abs() - hy).max(0.0);
        let dz = if l.z > hz { l.z - hz } else if l.z < -8.0 { -8.0 - l.z } else { 0.0 };
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    /// Whether a world point is inside the hull or the superstructure.
    pub fn contains(&self, p: Vec3) -> bool {
        let l = self.local(p);
        let (hx, hy, hz) = self.layout.half;
        if l.x.abs() <= hx && l.y.abs() <= hy && l.z <= hz && l.z > -10.0 {
            return true;
        }
        let (c, h) = self.layout.tower;
        let d = l - c;
        d.x.abs() <= h.x && d.y.abs() <= h.y && d.z.abs() <= h.z
    }
}

// ---------------------------------------------------------------------------
// Projectiles

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Player,
    Enemy,
}

#[derive(Clone, Copy, Debug)]
pub struct Bullet {
    pub pos: Vec3,
    pub vel: Vec3,
    pub owner: Owner,
    pub tracer: bool,
    pub travelled: f64,
    pub damage: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Bomb {
    pub pos: Vec3,
    pub vel: Vec3,
    pub age: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct FlakShell {
    pub pos: Vec3,
    pub vel: Vec3,
    pub fuse: f64,
}

// ---------------------------------------------------------------------------
// Events, phases, controls

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeathCause {
    ShotDown,
    Flak,
    CrashSea,
    CrashShip,
    CrashIsland,
    LeftZone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Combat,
    WaveClear { wave: usize, bonus: u32 },
    Victory { score: u32 },
    Dead(DeathCause),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// A bullet hit an aircraft or a ship (spark).
    BulletHit { pos: Vec3, on_player: bool },
    /// Something hit the water: size 1 = bullet, 2 = bomb, 3 = crash.
    Splash { pos: Vec3, size: u8 },
    PlayerHit { damage: f64 },
    PlaneDown { id: u32, kind: CraftKind, pos: Vec3, vel: Vec3, score: u32 },
    /// A falling plane hit the sea (explosion + big splash).
    PlaneCrashed { pos: Vec3 },
    FlakFired { pos: Vec3 },
    FlakBurst { pos: Vec3 },
    BombDropped { pos: Vec3 },
    BombExploded { pos: Vec3, water: bool, hit_ship: bool },
    ShipHit { id: u32, pos: Vec3 },
    ShipDestroyed { id: u32, kind: ShipKind, pos: Vec3, score: u32 },
    /// Secondary explosion on a sinking ship.
    ShipBoom { pos: Vec3 },
    CarrierLaunch { pos: Vec3 },
    WaveStarted { wave: usize },
    WaveCleared { wave: usize, bonus: u32 },
    Victory { score: u32 },
    Died { cause: DeathCause },
    OutOfZone,
}

/// What the pilot asks for this frame.
#[derive(Clone, Copy, Debug)]
pub struct Controls {
    /// Mouse-aim direction (world, unit); the flight assistant steers to it.
    pub aim: Vec3,
    /// Direct roll (A/D) overriding the assistant's roll, -1..1 (+ = right).
    pub roll: Option<f64>,
    /// Rudder (Q/E), -1..1 (+ = right), added to the assistant's.
    pub yaw: f64,
    pub throttle: f64,
    pub wep: bool,
    pub fire: bool,
    /// Release a bomb (one shot).
    pub bomb: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Controls { aim: Vec3::X, roll: None, yaw: 0.0, throttle: 0.85, wep: false, fire: false, bomb: false }
    }
}

// ---------------------------------------------------------------------------
// The game

pub struct Game {
    pub wave: usize,
    pub phase: Phase,
    pub time: f64,
    pub player: Craft,
    pub ammo: u32,
    pub bombs: u32,
    pub enemies: Vec<Craft>,
    pub ships: Vec<Ship>,
    pub bullets: Vec<Bullet>,
    pub bombs_falling: Vec<Bomb>,
    pub flak: Vec<FlakShell>,
    pub events: Vec<Event>,
    pub score: u32,
    pub wave_start_score: u32,
    pub kills: u32,
    /// Seconds spent outside the zone (0 inside).
    pub out_timer: f64,
    /// Formation heading of the bomber group.
    pub formation_heading: f64,
    /// Flak aim error scale: 1 = normal (σ = 12 m + 2% of the range per
    /// axis), 0 = perfect prediction.
    pub flak_spread: f64,
    /// Test aid: the player takes no damage and cannot crash.
    pub invulnerable: bool,
    pub assistant: Assistant,
    shots: u32,
    next_id: u32,
    rng: Rng,
    victory_timer: Option<f64>,
}

/// Player start of every wave.
pub const PLAYER_START: Vec3 = Vec3::new(-2300.0, -150.0, 1100.0);
pub const PLAYER_START_SPEED: f64 = 420.0 / 3.6;

impl Game {
    pub fn new(wave: usize) -> Game {
        let mut g = Game {
            wave: wave.clamp(1, WAVES),
            phase: Phase::Combat,
            time: 0.0,
            player: Craft::new(0, CraftKind::Player, PLAYER_START, 0.0, PLAYER_START_SPEED),
            ammo: AMMO,
            bombs: BOMBS,
            enemies: Vec::new(),
            ships: Vec::new(),
            bullets: Vec::new(),
            bombs_falling: Vec::new(),
            flak: Vec::new(),
            events: Vec::new(),
            score: 0,
            wave_start_score: 0,
            kills: 0,
            out_timer: 0.0,
            formation_heading: PI,
            flak_spread: 1.0,
            invulnerable: false,
            assistant: Assistant { max_g: 7.0, ..Assistant::default() },
            shots: 0,
            next_id: 1,
            rng: Rng(0x0CEA_4ACE_5EED_0001),
            victory_timer: None,
        };
        g.start_wave(g.wave);
        g
    }

    fn id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    /// Reset the world to the start of wave `k` (player repaired and re-armed).
    pub fn start_wave(&mut self, k: usize) {
        self.wave = k.clamp(1, WAVES);
        self.phase = Phase::Combat;
        // wave 3 starts closer: the carrier's flak reaches out at once
        let start = if self.wave == 3 { Vec3::new(-1100.0, -500.0, 950.0) } else { PLAYER_START };
        self.player = Craft::new(0, CraftKind::Player, start, 0.0, PLAYER_START_SPEED);
        self.player.plane.throttle = 0.85;
        self.ammo = AMMO;
        self.bombs = BOMBS;
        self.enemies.clear();
        self.ships.clear();
        self.bullets.clear();
        self.bombs_falling.clear();
        self.flak.clear();
        self.out_timer = 0.0;
        self.victory_timer = None;
        self.wave_start_score = self.score;
        match self.wave {
            1 => {
                // four fighters in two pairs, head-on
                for (k, (y, z)) in [(-120.0, 1300.0), (60.0, 1380.0), (420.0, 1500.0), (600.0, 1430.0)].iter().enumerate() {
                    let id = self.id();
                    let mut c = Craft::new(id, CraftKind::Fighter, Vec3::new(300.0 + 140.0 * k as f64, *y, *z), PI, kmh(430.0));
                    c.ai = Ai::Chase;
                    self.enemies.push(c);
                }
            }
            2 => {
                self.formation_heading = PI * 0.92;
                let lead = Vec3::new(700.0, 300.0, 1700.0);
                let slots = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(-70.0, 60.0, -15.0), Vec3::new(-70.0, -60.0, 15.0)];
                let h = self.formation_heading;
                for s in slots {
                    let id = self.id();
                    let p = lead + Quat::from_euler(h, 0.0, 0.0).rotate(s);
                    let mut c = Craft::new(id, CraftKind::Bomber, p, h, kmh(380.0));
                    c.ai = Ai::Formation;
                    c.slot = s;
                    self.enemies.push(c);
                }
                for (k, s) in [Vec3::new(-150.0, 160.0, 250.0), Vec3::new(-150.0, -160.0, 250.0), Vec3::new(-300.0, 0.0, 400.0)].iter().enumerate() {
                    let id = self.id();
                    let p = lead + Quat::from_euler(h, 0.0, 0.0).rotate(*s);
                    let mut c = Craft::new(id, CraftKind::Fighter, p, h, kmh(400.0));
                    c.ai = Ai::Escort;
                    c.slot = *s;
                    c.phase += k as f64;
                    self.enemies.push(c);
                }
            }
            _ => {
                // the carrier steams counter-clockwise on a 1.2 km circle around
                // the zone centre, two destroyers escort it
                let w = 10.0 / 1200.0;
                for (kind, r, a) in [(ShipKind::Carrier, 1200.0, 0.0), (ShipKind::Destroyer, 1650.0, 0.28), (ShipKind::Destroyer, 800.0, -0.35)] {
                    let id = self.id();
                    let pos = Vec3::new(r * f64::cos(a), r * f64::sin(a), 0.0);
                    let speed = w * r;
                    self.ships.push(Ship::new(id, kind, pos, a + PI / 2.0, speed, w));
                }
                for (k, p) in [Vec3::new(600.0, -500.0, 1200.0), Vec3::new(900.0, 700.0, 1500.0)].iter().enumerate() {
                    let id = self.id();
                    let mut c = Craft::new(id, CraftKind::Fighter, *p, PI * (0.8 + 0.4 * k as f64), kmh(400.0));
                    c.ai = Ai::Patrol;
                    c.home = Vec3::new(1200.0, 0.0, 1300.0);
                    self.enemies.push(c);
                }
            }
        }
        self.events.push(Event::WaveStarted { wave: self.wave });
    }

    /// Enter: the next wave after a cleared one.
    pub fn next_wave(&mut self) {
        if let Phase::WaveClear { wave, .. } = self.phase {
            self.start_wave(wave + 1);
        }
    }

    /// R: restart the current wave (the wave's points are taken back).
    pub fn restart_wave(&mut self) {
        self.score = self.wave_start_score;
        let w = self.wave;
        self.start_wave(w);
    }

    pub fn alive(&self) -> bool {
        !matches!(self.phase, Phase::Dead(_)) && self.player.hp > 0.0 && self.player.ai != Ai::Falling
    }

    /// Enemy aircraft still fighting (not shot down).
    pub fn enemies_left(&self) -> usize {
        self.enemies.iter().filter(|e| e.alive()).count()
    }

    pub fn carrier(&self) -> Option<&Ship> {
        self.ships.iter().find(|s| s.kind == ShipKind::Carrier)
    }

    /// Advance by `dt` seconds of real time (fixed sub-steps).
    pub fn advance(&mut self, dt: f64, c: &Controls) {
        let n = crate::flight::steps_for(dt);
        for k in 0..n {
            let mut cc = *c;
            cc.bomb = c.bomb && k == 0;
            self.step(&cc);
        }
    }

    fn step(&mut self, c: &Controls) {
        let dt = DT;
        self.time += dt;
        self.step_player(c, dt);
        self.step_enemies(dt);
        self.step_ships(dt);
        self.step_bullets(dt);
        self.step_bombs(dt);
        self.step_flak(dt);
        self.check_wave(dt);
    }

    // --- player

    fn step_player(&mut self, c: &Controls, dt: f64) {
        let alive = self.alive();
        let assistant = self.assistant;
        let p = &mut self.player;
        p.since_hit += dt;
        p.recent_damage *= (-dt / 1.5).exp();
        if p.ai == Ai::Falling {
            fall_step(p, dt);
            if p.plane.pos.z <= terrain_height(p.plane.pos.x, p.plane.pos.y) {
                let pos = Vec3::new(p.plane.pos.x, p.plane.pos.y, 0.0);
                self.events.push(Event::PlaneCrashed { pos });
                self.events.push(Event::Splash { pos, size: 3 });
                p.ai = Ai::Pilot;
                p.hp = 0.0;
                p.plane.vel = Vec3::ZERO;
            }
            return;
        }
        if !alive {
            return;
        }
        let out = assistant.fly(&p.plane, c.aim, c.throttle, c.wep);
        let mut stick = out.stick;
        if let Some(r) = c.roll {
            stick.roll = r.clamp(-1.0, 1.0);
        }
        stick.yaw = (stick.yaw + c.yaw).clamp(-1.0, 1.0);
        stick.throttle = c.throttle;
        stick.wep = c.wep;
        p.aim = c.aim;
        let v0 = p.plane.vel;
        p.plane.step(&stick, dt);
        track_accel(p, v0, dt);

        // guns
        p.firing = false;
        p.gun_cd -= dt;
        if c.fire && self.ammo > 0 {
            p.firing = true;
            while p.gun_cd <= 0.0 && self.ammo > 0 {
                p.gun_cd += 1.0 / GUN_RATE;
                let port = GUN_PORTS[(self.shots % 4) as usize];
                self.shots += 1;
                self.ammo -= 1;
                let muzzle = body_point(&p.plane, port);
                let conv = p.plane.pos + p.plane.fwd() * CONVERGENCE;
                let dir = (conv - muzzle).normalized();
                self.bullets.push(Bullet {
                    pos: muzzle,
                    vel: p.plane.vel + dir * MUZZLE_SPEED,
                    owner: Owner::Player,
                    tracer: self.shots % TRACER_EVERY == 0,
                    travelled: 0.0,
                    damage: GUN_DAMAGE,
                });
            }
        } else if p.gun_cd < 0.0 {
            p.gun_cd = 0.0;
        }
        // bombs
        if c.bomb && self.bombs > 0 {
            self.bombs -= 1;
            let pos = body_point(&p.plane, BOMB_RACK);
            self.bombs_falling.push(Bomb { pos, vel: p.plane.vel - p.plane.up() * 1.5, age: 0.0 });
            self.events.push(Event::BombDropped { pos });
        }

        // crashes and the zone
        let pos = p.plane.pos;
        if !self.invulnerable {
            let ground = terrain_height(pos.x, pos.y);
            if pos.z <= ground.max(0.0) + 0.5 {
                let cause = if ground > 0.5 { DeathCause::CrashIsland } else { DeathCause::CrashSea };
                let at = Vec3::new(pos.x, pos.y, ground.max(0.0));
                self.events.push(Event::Splash { pos: at, size: if ground > 0.5 { 0 } else { 3 } });
                self.events.push(Event::PlaneCrashed { pos: at });
                self.die(cause);
                return;
            }
            if self.ships.iter().any(|s| s.contains(pos)) {
                self.events.push(Event::PlaneCrashed { pos });
                self.die(DeathCause::CrashShip);
                return;
            }
        }
        let r = (pos.x * pos.x + pos.y * pos.y).sqrt();
        if r > ZONE_RADIUS && !matches!(self.phase, Phase::Victory { .. }) {
            if self.out_timer == 0.0 {
                self.events.push(Event::OutOfZone);
            }
            self.out_timer += dt;
            if self.out_timer > ZONE_GRACE && !self.invulnerable {
                self.die(DeathCause::LeftZone);
            }
        } else {
            self.out_timer = 0.0;
        }
    }

    fn die(&mut self, cause: DeathCause) {
        if matches!(self.phase, Phase::Dead(_)) {
            return;
        }
        self.phase = Phase::Dead(cause);
        self.events.push(Event::Died { cause });
        match cause {
            DeathCause::ShotDown | DeathCause::Flak => {
                self.player.ai = Ai::Falling;
                self.player.hp = 0.0;
            }
            _ => {
                self.player.hp = 0.0;
                self.player.plane.vel = Vec3::ZERO;
            }
        }
    }

    fn damage_player(&mut self, dmg: f64, cause: DeathCause) {
        if self.invulnerable || !self.alive() {
            return;
        }
        self.player.hp -= dmg;
        self.player.since_hit = 0.0;
        self.player.recent_damage += dmg;
        self.events.push(Event::PlayerHit { damage: dmg });
        if self.player.hp <= 0.0 {
            self.player.hp = 0.0;
            self.die(cause);
        }
    }

    // --- enemies

    fn step_enemies(&mut self, dt: f64) {
        let player_alive = self.alive();
        let pp = self.player.plane.pos;
        let pv = self.player.plane.vel;
        let player_acc = self.player.accel;
        // bomber formation turns back towards the centre at the zone edge
        if let Some(lead) = self.enemies.iter().find(|e| e.kind == CraftKind::Bomber && e.alive()) {
            let p = lead.plane.pos;
            let r = (p.x * p.x + p.y * p.y).sqrt();
            let outward = heading_dir(self.formation_heading).dot(Vec3::new(p.x, p.y, 0.0)) > 0.0;
            if r > 5200.0 && outward {
                self.formation_heading = (-p.y).atan2(-p.x) + 0.5;
            }
        }
        let formation = self.formation_heading;
        let lead_pos = self
            .enemies
            .iter()
            .find(|e| e.kind == CraftKind::Bomber && e.alive())
            .map(|e| (e.plane.pos, e.plane.vel));
        let mut new_bullets = Vec::new();
        let mut crashed = Vec::new();
        let ships = &self.ships;
        for (idx, e) in self.enemies.iter_mut().enumerate() {
            e.since_hit += dt;
            e.recent_damage *= (-dt / 1.5).exp();
            e.firing = false;
            e.turret_firing = [false; 2];
            e.gun_cd -= dt;
            e.turret_cd[0] -= dt;
            e.turret_cd[1] -= dt;
            if e.ai == Ai::Falling {
                fall_step(e, dt);
                if e.plane.pos.z <= terrain_height(e.plane.pos.x, e.plane.pos.y) || ships.iter().any(|s| s.contains(e.plane.pos)) {
                    crashed.push(idx);
                }
                continue;
            }
            if let Ai::Launching { ship, s, v } = e.ai {
                if let Some(sh) = ships.get(ship) {
                    let v2 = v + 14.0 * dt;
                    let s2 = s + v2 * dt;
                    let start = sh.layout.catapult;
                    let lp = start + Vec3::X * s2;
                    let att = sh.attitude() * Quat::from_euler(0.0, deg(2.0), 0.0);
                    e.plane.pos = sh.world(lp);
                    e.plane.att = att;
                    e.plane.vel = sh.velocity() + att.fwd() * v2;
                    e.plane.throttle = 1.0;
                    e.plane.rpm = 1.0;
                    e.plane.prop_angle = (e.plane.prop_angle + 0.5).rem_euclid(2.0 * PI);
                    if lp.x > sh.layout.half.0 {
                        // off the bow: fly
                        let h = sh.heading;
                        let mut pl = Plane::new(FIGHTER, e.plane.pos, h, e.plane.vel.norm());
                        pl.seed = e.plane.seed;
                        pl.att = Quat::from_euler(h, deg(9.0), 0.0);
                        pl.throttle = 1.0;
                        e.plane = pl;
                        e.ai = Ai::Chase;
                    } else {
                        e.ai = Ai::Launching { ship, s: s2, v: v2 };
                    }
                    continue;
                }
                e.ai = Ai::Chase;
            }
            let pl = &e.plane;
            let pos = pl.pos;
            let to_player = pp - pos;
            let dist = to_player.norm();
            let wobble = Vec3::new((self.time * 0.7 + e.phase).sin(), (self.time * 0.53 + e.phase * 2.1).cos(), (self.time * 0.61 + e.phase).sin() * 0.6) * 0.018;
            let mut throttle = 1.0;
            let mut fire = false;
            let mut aim;
            match e.ai {
                Ai::Patrol => {
                    let a = self.time * 0.08 + e.phase;
                    let target = e.home + Vec3::new(a.cos(), a.sin(), 0.0) * 900.0;
                    aim = (target - pos).normalized();
                    throttle = 0.8;
                    if player_alive && dist < 3500.0 {
                        e.ai = Ai::Chase;
                    }
                }
                Ai::Escort => {
                    let (lp, lv) = lead_pos.unwrap_or((pos, pl.vel));
                    let slot = lp + Quat::from_euler(formation, 0.0, 0.0).rotate(e.slot) + lv * 2.0;
                    aim = (slot - pos).normalized();
                    let gap = (slot - pos).norm();
                    throttle = (0.6 + gap / 600.0).clamp(0.5, 1.0);
                    if player_alive && (dist < 2200.0 || lead_pos.is_none()) {
                        e.ai = Ai::Chase;
                    }
                }
                Ai::Formation => {
                    let climb = ((1700.0 + e.slot.z - pos.z) / 600.0).clamp(-0.15, 0.15);
                    let lateral = if let Some((lp, _)) = lead_pos {
                        let want = lp + Quat::from_euler(formation, 0.0, 0.0).rotate(e.slot);
                        perp(want - pos, heading_dir(formation)) * (1.0 / 400.0)
                    } else {
                        Vec3::ZERO
                    };
                    aim = (dir_from(formation, climb) + lateral).normalized();
                    throttle = 0.85;
                }
                Ai::Chase => {
                    throttle = 0.92;
                    if !player_alive {
                        e.ai = Ai::Patrol;
                        e.home = Vec3::new(pos.x, pos.y, 1300.0);
                    }
                    let (lp, _) = lead_point_acc(pos, pl.vel, pp, pv, player_acc * 0.6, MUZZLE_SPEED);
                    aim = (lp - pos).normalized();
                    let off = angle_between(pl.fwd(), aim);
                    // fire in bursts inside the cone
                    if off < ENEMY_FIRE_CONE && dist < ENEMY_FIRE_RANGE && player_alive {
                        e.burst += dt;
                        fire = e.burst < 1.4;
                        if e.burst > 2.0 {
                            e.burst = 0.0;
                        }
                    } else {
                        e.burst = (e.burst - dt).max(0.0);
                    }
                    // the player sitting on our tail with the nose on us
                    let tailed = dist < 300.0 && to_player.dot(pl.fwd()) < 0.0 && angle_between(pv, -to_player) < deg(20.0);
                    e.break_cd -= dt;
                    if dist < 110.0 || e.recent_damage > 25.0 || (tailed && e.break_cd <= 0.0) {
                        e.break_cd = 9.0;
                        // break: hard turn away, rolling, nose a little down
                        let side = if (e.id + (self.time as u32 / 7)) % 2 == 0 { 1.0 } else { -1.0 };
                        let away = perp(-to_player, Vec3::Z).normalized();
                        let lateral = Vec3::Z.cross(pl.fwd()).normalized() * side;
                        let dir = (away * 0.6 + lateral + Vec3::new(0.0, 0.0, -0.15)).normalized();
                        e.ai = Ai::Evade { t: 2.0 + (e.id % 3) as f64 * 0.6, dir };
                        e.recent_damage = 0.0;
                    }
                }
                Ai::Evade { t, dir } => {
                    aim = dir;
                    let t = t - dt;
                    e.ai = if t <= 0.0 { Ai::Chase } else { Ai::Evade { t, dir } };
                }
                _ => {
                    aim = pl.fwd();
                }
            }
            if e.kind == CraftKind::Fighter {
                aim = (aim + wobble).normalized();
                // too slow: unload and dive a little to get the speed back
                let v = pl.speed();
                if v < kmh(270.0) && pos.z > AI_FLOOR + 300.0 {
                    let k = ((kmh(270.0) - v) / kmh(60.0)).clamp(0.0, 1.0);
                    aim = lerp(aim, dir_from(pl.heading(), deg(-12.0)), k).normalized();
                }
            }
            // altitude floor: pull up well before the sea
            let floor = AI_FLOOR + terrain_height(pos.x, pos.y);
            let predicted = pos.z + pl.vel.z * 4.0;
            if pos.z < floor + 80.0 || predicted < floor + 30.0 {
                let climb = if pl.speed() > 90.0 { deg(22.0) } else { deg(8.0) };
                let level = heading_dir(pl.heading());
                let up_aim = dir_from(pl.heading(), climb);
                aim = if aim.z > up_aim.z { aim } else { (level * 0.2 + up_aim).normalized() };
            }
            // stay inside the battle zone
            let r = (pos.x * pos.x + pos.y * pos.y).sqrt();
            if r > ZONE_RADIUS - 1200.0 && aim.dot(Vec3::new(pos.x, pos.y, 0.0)) > 0.0 {
                aim = (lerp(aim, Vec3::new(-pos.x, -pos.y, 0.0).normalized(), 0.7)).normalized();
            }
            e.aim = aim;
            let assist = match e.kind {
                CraftKind::Bomber => Assistant { max_g: 2.0, turn_gain: 0.6, ..Assistant::default() },
                _ => Assistant { max_g: 5.0, ..Assistant::default() },
            };
            let mut stick: Stick = assist.fly(&e.plane, aim, throttle, false).stick;
            stick.throttle = throttle;
            let v0 = e.plane.vel;
            e.plane.step(&stick, dt);
            track_accel(e, v0, dt);
            // guns
            if fire && e.kind == CraftKind::Fighter {
                e.firing = true;
                if e.gun_cd <= 0.0 {
                    e.gun_cd = 1.0 / ENEMY_GUN_RATE;
                    let k = (self.shots + e.id) % 4;
                    self.shots = self.shots.wrapping_add(1);
                    let port = GUN_PORTS[k as usize];
                    let muzzle = body_point(&e.plane, port);
                    let conv = e.plane.pos + e.plane.fwd() * CONVERGENCE;
                    let spread = Vec3::new(self.rng.gauss(), self.rng.gauss(), self.rng.gauss()) * 0.012;
                    let dir = ((conv - muzzle).normalized() + spread).normalized();
                    new_bullets.push(Bullet {
                        pos: muzzle,
                        vel: e.plane.vel + dir * MUZZLE_SPEED,
                        owner: Owner::Enemy,
                        tracer: k % 2 == 0,
                        travelled: 0.0,
                        damage: ENEMY_GUN_DAMAGE,
                    });
                }
            }
            // bomber turrets
            if e.kind == CraftKind::Bomber && player_alive {
                for (t, &tp) in TURRETS.iter().enumerate() {
                    let muzzle = body_point(&e.plane, tp);
                    let rel = pp - muzzle;
                    let d = rel.norm();
                    if d > TURRET_RANGE {
                        continue;
                    }
                    let local = e.plane.att.unrotate(rel * (1.0 / d));
                    let in_arc = if t == 0 { local.z > -0.15 } else { local.x < 0.2 };
                    if !in_arc {
                        continue;
                    }
                    e.turret_firing[t] = true;
                    if e.turret_cd[t] <= 0.0 {
                        e.turret_cd[t] = 1.0 / TURRET_RATE;
                        let (lp, _) = lead_point(muzzle, e.plane.vel, pp, pv, MUZZLE_SPEED * 0.9);
                        let spread = Vec3::new(self.rng.gauss(), self.rng.gauss(), self.rng.gauss()) * 0.035;
                        let dir = ((lp - muzzle).normalized() + spread).normalized();
                        new_bullets.push(Bullet {
                            pos: muzzle,
                            vel: e.plane.vel + dir * MUZZLE_SPEED * 0.9,
                            owner: Owner::Enemy,
                            tracer: true,
                            travelled: 0.0,
                            damage: TURRET_DAMAGE,
                        });
                    }
                }
            }
            // an AI that still hits the sea (or a ship) is lost
            if e.plane.pos.z <= terrain_height(e.plane.pos.x, e.plane.pos.y) || ships.iter().any(|s| s.contains(e.plane.pos)) {
                crashed.push(idx);
            }
        }
        self.bullets.extend(new_bullets);
        for &idx in crashed.iter().rev() {
            let e = self.enemies.remove(idx);
            let pos = Vec3::new(e.plane.pos.x, e.plane.pos.y, 0.0);
            self.events.push(Event::PlaneCrashed { pos });
            self.events.push(Event::Splash { pos, size: 3 });
            if e.ai != Ai::Falling {
                // crashed on its own: still counts as a kill
                self.score += e.kind.score();
                self.kills += 1;
                self.events.push(Event::PlaneDown { id: e.id, kind: e.kind, pos: e.plane.pos, vel: e.plane.vel, score: e.kind.score() });
            }
        }
    }

    fn hit_enemy(&mut self, idx: usize, dmg: f64, pos: Vec3) {
        let e = &mut self.enemies[idx];
        if !e.alive() {
            return;
        }
        e.hp -= dmg;
        e.since_hit = 0.0;
        e.recent_damage += dmg;
        self.events.push(Event::BulletHit { pos, on_player: false });
        if e.hp <= 0.0 {
            e.hp = 0.0;
            e.ai = Ai::Falling;
            e.spin = if e.id % 2 == 0 { 1.0 } else { -1.0 };
            let score = e.kind.score();
            self.score += score;
            self.kills += 1;
            self.events.push(Event::PlaneDown { id: e.id, kind: e.kind, pos: e.plane.pos, vel: e.plane.vel, score });
        }
    }

    // --- ships

    fn step_ships(&mut self, dt: f64) {
        let player_alive = self.alive();
        let pp = self.player.plane.pos;
        let pv = self.player.plane.vel;
        let planes_alive = self.enemies.iter().filter(|e| e.alive()).count();
        let mut launches = Vec::new();
        for (si, s) in self.ships.iter_mut().enumerate() {
            s.since_hit += dt;
            for f in s.gun_flash.iter_mut() {
                *f = (*f - dt).max(0.0);
            }
            if let Some(t) = s.sinking.as_mut() {
                *t += dt;
                let t = *t;
                s.pos.z = -(t * t * 0.06).min(40.0);
                s.heading += s.turn_rate * 0.3 * dt;
                s.pos += heading_dir(s.heading) * (s.speed * 0.3 * dt);
                s.boom_cd -= dt;
                if s.boom_cd <= 0.0 && t < 14.0 {
                    s.boom_cd = self.rng.range(0.5, 1.6);
                    let (hx, hy, hz) = s.layout.half;
                    let l = Vec3::new(self.rng.range(-hx, hx) * 0.8, self.rng.range(-hy, hy), hz);
                    self.events.push(Event::ShipBoom { pos: s.world(l) });
                }
                continue;
            }
            s.heading += s.turn_rate * dt;
            s.pos += heading_dir(s.heading) * (s.speed * dt);
            // AA
            for k in 0..s.layout.guns.len() {
                s.gun_cd[k] -= dt;
                if s.gun_cd[k] > 0.0 || !player_alive {
                    continue;
                }
                let gun = s.world(s.layout.guns[k]);
                let rel = pp - gun;
                if rel.norm() > FLAK_RANGE || pp.z < 60.0 {
                    s.gun_cd[k] = 0.25;
                    continue;
                }
                s.gun_cd[k] = FLAK_INTERVAL * self.rng.range(0.85, 1.15);
                if let Some(t) = intercept(gun, pp, pv, FLAK_SPEED) {
                    let sigma = (12.0 + 0.02 * rel.norm()) * self.flak_spread;
                    let jitter = Vec3::new(self.rng.gauss(), self.rng.gauss(), self.rng.gauss()) * sigma;
                    let at = pp + pv * t + jitter;
                    let vel = (at - gun) * (1.0 / t);
                    self.flak.push(FlakShell { pos: gun, vel, fuse: t });
                    s.gun_flash[k] = 0.12;
                    self.events.push(Event::FlakFired { pos: gun });
                }
            }
            // carrier launches
            if s.kind == ShipKind::Carrier {
                s.launch_timer -= dt;
                if s.launch_timer <= 0.0 {
                    s.launch_timer += LAUNCH_INTERVAL;
                    if planes_alive + launches.len() < MAX_ENEMY_PLANES {
                        launches.push(si);
                    }
                }
            }
        }
        for si in launches {
            let id = self.id();
            let s = &self.ships[si];
            let pos = s.world(s.layout.catapult);
            let mut c = Craft::new(id, CraftKind::Fighter, pos, s.heading, 15.0);
            c.ai = Ai::Launching { ship: si, s: 0.0, v: 15.0 };
            c.plane.att = s.attitude();
            self.enemies.push(c);
            self.events.push(Event::CarrierLaunch { pos });
        }
    }

    fn damage_ship(&mut self, si: usize, dmg: f64, pos: Vec3) {
        let s = &mut self.ships[si];
        if !s.alive() {
            return;
        }
        s.hp -= dmg;
        s.since_hit = 0.0;
        self.events.push(Event::ShipHit { id: s.id, pos });
        if s.hp <= 0.0 {
            s.hp = 0.0;
            s.sinking = Some(0.0);
            let score = if s.kind == ShipKind::Carrier { SCORE_CARRIER } else { SCORE_DESTROYER };
            self.score += score;
            self.events.push(Event::ShipDestroyed { id: s.id, kind: s.kind, pos: s.pos, score });
        }
    }

    // --- projectiles

    fn step_bullets(&mut self, dt: f64) {
        let mut bullets = std::mem::take(&mut self.bullets);
        let mut keep = Vec::with_capacity(bullets.len());
        let pp = self.player.plane.pos;
        for mut b in bullets.drain(..) {
            let p0 = b.pos;
            ballistic_step(&mut b.pos, &mut b.vel, BULLET_DRAG, dt);
            b.travelled += (b.pos - p0).norm();
            let mut done = false;
            match b.owner {
                Owner::Player => {
                    for i in 0..self.enemies.len() {
                        let e = &self.enemies[i];
                        if e.ai == Ai::Falling {
                            continue;
                        }
                        if let Some(hit) = segment_sphere(p0, b.pos, e.plane.pos, e.kind.radius()) {
                            self.hit_enemy(i, b.damage, hit);
                            done = true;
                            break;
                        }
                    }
                    if !done {
                        for si in 0..self.ships.len() {
                            if self.ships[si].alive() && self.ships[si].contains(b.pos) {
                                self.damage_ship(si, b.damage, b.pos);
                                self.events.push(Event::BulletHit { pos: b.pos, on_player: false });
                                done = true;
                                break;
                            }
                        }
                    }
                }
                Owner::Enemy => {
                    if self.alive() {
                        if let Some(hit) = segment_sphere(p0, b.pos, pp, CraftKind::Player.radius() * 0.8) {
                            self.events.push(Event::BulletHit { pos: hit, on_player: true });
                            self.damage_player(b.damage, DeathCause::ShotDown);
                            done = true;
                        }
                    }
                }
            }
            if !done && b.pos.z <= 0.0 {
                if b.tracer || b.owner == Owner::Player {
                    self.events.push(Event::Splash { pos: Vec3::new(b.pos.x, b.pos.y, 0.0), size: 1 });
                }
                done = true;
            }
            if !done && b.travelled < BULLET_RANGE {
                keep.push(b);
            }
        }
        self.bullets = keep;
    }

    fn step_bombs(&mut self, dt: f64) {
        let mut i = 0;
        while i < self.bombs_falling.len() {
            let mut b = self.bombs_falling[i];
            ballistic_step(&mut b.pos, &mut b.vel, BOMB_DRAG, dt);
            b.age += dt;
            self.bombs_falling[i] = b;
            let ship_hit = self.ships.iter().position(|s| s.alive() && s.contains(b.pos));
            if ship_hit.is_some() || b.pos.z <= 0.0 {
                self.bombs_falling.remove(i);
                let water = ship_hit.is_none();
                let pos = if water { Vec3::new(b.pos.x, b.pos.y, 0.0) } else { b.pos };
                self.events.push(Event::BombExploded { pos, water, hit_ship: ship_hit.is_some() });
                if water {
                    self.events.push(Event::Splash { pos, size: 2 });
                }
                for si in 0..self.ships.len() {
                    let d = if Some(si) == ship_hit { 0.0 } else { self.ships[si].hull_distance(pos) };
                    if d < BOMB_RADIUS {
                        let dmg = BOMB_DAMAGE * (1.0 - d / BOMB_RADIUS);
                        self.damage_ship(si, dmg, pos);
                    }
                }
                continue;
            }
            i += 1;
        }
    }

    fn step_flak(&mut self, dt: f64) {
        let pp = self.player.plane.pos;
        let mut bursts = Vec::new();
        self.flak.retain_mut(|f| {
            let step = dt.min(f.fuse);
            f.pos += f.vel * step;
            f.fuse -= dt;
            if f.fuse <= 0.0 {
                bursts.push(f.pos);
                false
            } else {
                true
            }
        });
        for pos in bursts {
            self.events.push(Event::FlakBurst { pos });
            let d = (pos - pp).norm();
            if d < FLAK_RADIUS {
                let k = d / FLAK_RADIUS;
                let dmg = FLAK_DAMAGE.0 + (FLAK_DAMAGE.1 - FLAK_DAMAGE.0) * k;
                self.damage_player(dmg, DeathCause::Flak);
            }
        }
    }

    // --- waves

    fn check_wave(&mut self, dt: f64) {
        // forget wrecks that sank
        self.ships.retain(|s| s.sinking.is_none_or(|t| t < 30.0));
        if self.phase != Phase::Combat {
            return;
        }
        let won = match self.wave {
            3 => {
                if let Some(t) = self.victory_timer.as_mut() {
                    *t += dt;
                    *t > 6.0
                } else {
                    if self.ships.iter().any(|s| s.kind == ShipKind::Carrier && s.sinking.is_some()) {
                        self.victory_timer = Some(0.0);
                    }
                    false
                }
            }
            _ => self.enemies.iter().all(|e| !e.alive()),
        };
        if won {
            let bonus = (self.player.hp.max(0.0) * 2.0).round() as u32;
            self.score += bonus;
            self.events.push(Event::WaveCleared { wave: self.wave, bonus });
            if self.wave >= WAVES {
                self.phase = Phase::Victory { score: self.score };
                self.events.push(Event::Victory { score: self.score });
            } else {
                self.phase = Phase::WaveClear { wave: self.wave, bonus };
                // repaired for the next wave
                self.player.hp = PLAYER_HP;
            }
        }
    }

    /// Where a bomb released now would hit the sea.
    pub fn bomb_forecast(&self) -> Option<(Vec3, f64)> {
        let p = &self.player.plane;
        predict_bomb(body_point(p, BOMB_RACK), p.vel - p.up() * 1.5, 0.0)
    }
}

fn track_accel(c: &mut Craft, v0: Vec3, dt: f64) {
    let a = (c.plane.vel - v0) * (1.0 / dt);
    c.accel = lerp(c.accel, a, (dt / 0.25).min(1.0));
}

/// Spiral down out of control (shot-down aircraft).
fn fall_step(c: &mut Craft, dt: f64) {
    let stick = Stick { roll: 0.7 * c.spin, pitch: -0.25, yaw: 0.4 * c.spin, throttle: 0.0, wep: false };
    c.plane.power_factor = 0.0;
    c.plane.step(&stick, dt);
    c.firing = false;
}

/// Time for a projectile from `from` at `speed` (straight line) to meet a
/// target at `p` moving with `v`.
pub fn intercept(from: Vec3, p: Vec3, v: Vec3, speed: f64) -> Option<f64> {
    let r = p - from;
    let a = v.norm2() - speed * speed;
    let b = 2.0 * r.dot(v);
    let c = r.norm2();
    let t = if a.abs() < 1e-9 {
        -c / b
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let s = disc.sqrt();
        let (t1, t2) = ((-b - s) / (2.0 * a), (-b + s) / (2.0 * a));
        let t = t1.min(t2);
        if t > 0.0 {
            t
        } else {
            t1.max(t2)
        }
    };
    (t > 0.0 && t.is_finite()).then_some(t)
}

/// First point where the segment a→b enters the sphere (c, r).
pub fn segment_sphere(a: Vec3, b: Vec3, c: Vec3, r: f64) -> Option<Vec3> {
    let d = b - a;
    let len2 = d.norm2();
    if len2 < 1e-12 {
        return ((a - c).norm() <= r).then_some(a);
    }
    let t = ((c - a).dot(d) / len2).clamp(0.0, 1.0);
    let q = a + d * t;
    ((q - c).norm() <= r).then_some(q)
}

// ---------------------------------------------------------------------------
// Demo autopilot (also the headless bot)

/// What the autopilot is doing (for the demo's camera / screenshots).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PilotTask {
    Dogfight,
    BombRun,
    Strafe,
    Climb,
    Idle,
}

/// The demo pilot: dogfights the nearest enemy aircraft with lead, fires in
/// the cone; with ships about and bombs left it flies a level bombing run on
/// the carrier (or nearest ship) and releases when the predicted impact
/// covers the ship's predicted position; stays above the sea and in the zone.
pub fn autopilot(g: &Game) -> (Controls, PilotTask) {
    let mut c = Controls { throttle: 1.0, ..Controls::default() };
    if !g.alive() {
        return (c, PilotTask::Idle);
    }
    let p = &g.player.plane;
    let pos = p.pos;
    let mut task = PilotTask::Dogfight;
    let fighters_near = g.enemies.iter().any(|e| e.alive() && !e.launching() && e.kind == CraftKind::Fighter && (e.plane.pos - pos).norm() < 900.0);
    // dogfight target: the easiest shot (close and near the nose); bombers
    // when no fighter is close
    let target = g.enemies.iter().filter(|e| e.alive() && !e.launching()).min_by(|a, b| {
        let cost = |e: &Craft| {
            let rel = e.plane.pos - pos;
            let mut k = rel.norm() + 700.0 * angle_between(p.fwd(), rel);
            if e.kind == CraftKind::Bomber && !fighters_near {
                k -= 800.0;
            }
            k
        };
        cost(a).total_cmp(&cost(b))
    });
    let ship = g
        .ships
        .iter()
        .filter(|s| s.alive())
        .min_by_key(|s| (s.kind != ShipKind::Carrier, ((s.pos - pos).norm()) as i64));
    c.aim = heading_dir(p.heading());
    match (ship, g.bombs > 0, target) {
        (Some(s), true, _) => {
            task = PilotTask::BombRun;
            let alt = 650.0;
            let (impact, t) = g.bomb_forecast().unwrap_or((pos, 0.0));
            let future = s.pos + s.velocity() * t;
            let miss = Vec3::new(future.x - impact.x, future.y - impact.y, 0.0);
            let along = heading_dir(p.heading());
            // steer the impact point onto the ship; far away fly at the ship
            let to_ship = Vec3::new(future.x - pos.x, future.y - pos.y, 0.0);
            let dir = if miss.dot(along) > 0.0 && miss.norm() < to_ship.norm() { miss } else { to_ship };
            let climb = ((alt - pos.z) / 500.0).clamp(-0.25, 0.25);
            let h = dir.y.atan2(dir.x);
            c.aim = dir_from(h, climb);
            let local = s.local(Vec3::new(impact.x, impact.y, 0.0) - s.velocity() * t);
            let (hx, hy, _) = s.layout.half;
            c.bomb = local.x.abs() < hx * 0.8 && local.y.abs() < hy + 6.0 && p.pos.z > 200.0;
        }
        (_, _, Some(t)) if ship.is_none() || fighters_near => {
            let (lp, _) = lead_point_acc(pos, p.vel, t.plane.pos, t.plane.vel, t.accel, MUZZLE_SPEED);
            c.aim = (lp - pos).normalized();
        }
        (Some(s), false, _) => {
            task = PilotTask::Strafe;
            let tgt = s.world(Vec3::new(0.0, 0.0, s.layout.half.2));
            let (lp, _) = lead_point(pos, p.vel, tgt, s.velocity(), MUZZLE_SPEED);
            c.aim = (lp - pos).normalized();
            let d = (tgt - pos).norm();
            // dive in from a distance, pull out low
            if d > 2500.0 && pos.z < 700.0 {
                c.aim = dir_from(c.aim.y.atan2(c.aim.x), deg(8.0));
            }
            c.fire = angle_between(p.fwd(), c.aim) < deg(2.5) && d < 800.0;
        }
        (None, _, Some(t)) => {
            c.aim = (t.plane.pos - pos).normalized();
        }
        _ => {}
    }
    // energy: when slow and nothing is in the sight, unload to regain speed
    if p.speed() < kmh(280.0) && !c.fire && pos.z > 500.0 && task == PilotTask::Dogfight {
        let k = ((kmh(280.0) - p.speed()) / kmh(70.0)).clamp(0.0, 1.0);
        c.aim = lerp(c.aim, dir_from(p.heading(), deg(-15.0)), k).normalized();
    }
    // fire at anything that drifts into the gunsight
    for e in g.enemies.iter().filter(|e| e.alive() && !e.launching()) {
        let d = (e.plane.pos - pos).norm();
        if d < 750.0 {
            let (lp, _) = lead_point_acc(pos, p.vel, e.plane.pos, e.plane.vel, e.accel, MUZZLE_SPEED);
            let tol = deg(1.2) + (e.kind.radius() / d).atan();
            if angle_between(p.fwd(), lp - pos) < tol {
                c.fire = true;
            }
        }
    }
    // stay above the sea: pull up before it is too late
    let floor = 260.0 + crate::battle::terrain_height(pos.x, pos.y);
    let predicted = pos.z + p.vel.z * 5.0;
    if pos.z < floor || predicted < floor - 60.0 {
        let up = dir_from(p.heading(), deg(20.0));
        if c.aim.z < up.z {
            c.aim = up;
            task = PilotTask::Climb;
        }
        if task != PilotTask::Strafe {
            c.fire = false;
        }
    }
    // keep inside the zone
    let r = (pos.x * pos.x + pos.y * pos.y).sqrt();
    if r > ZONE_RADIUS - 1500.0 && c.aim.dot(Vec3::new(pos.x, pos.y, 0.0)) > 0.0 {
        c.aim = lerp(c.aim, Vec3::new(-pos.x, -pos.y, 0.0).normalized(), 0.8).normalized();
    }
    (c, task)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bullet_drop_matches_the_ballistic_formula() {
        // a static gun fires horizontally
        let mut pos = Vec3::new(0.0, 0.0, 1000.0);
        let mut vel = Vec3::new(MUZZLE_SPEED, 0.0, 0.0);
        let mut t = 0.0;
        while pos.x < 600.0 {
            ballistic_step(&mut pos, &mut vel, BULLET_DRAG, DT);
            t += DT;
        }
        let drop = 1000.0 - pos.z;
        let expect = 0.5 * G * t * t;
        assert!((drop - expect).abs() / expect < 0.05, "drop {drop:.3} vs ½gt² {expect:.3}");
        // range-time relation with drag and the HUD's drop estimate
        assert!((bullet_time(MUZZLE_SPEED, pos.x) - t).abs() < 0.01, "time {t} vs {}", bullet_time(MUZZLE_SPEED, pos.x));
        assert!((bullet_drop(MUZZLE_SPEED, pos.x) - drop).abs() / drop < 0.06);
        assert!((bullet_distance(MUZZLE_SPEED, t) - pos.x).abs() < 5.0);
        // drop at 600 m is a few metres: lead is needed
        assert!(drop > 1.5 && drop < 4.0, "{drop}");
    }

    #[test]
    fn lead_point_hits_a_crossing_target() {
        // shooter at rest, target crossing at 120 m/s, 400 m away
        let shooter = Vec3::new(0.0, 0.0, 1000.0);
        let target = Vec3::new(400.0, 0.0, 1000.0);
        let tv = Vec3::new(0.0, 120.0, 0.0);
        let (aim, tof) = lead_point(shooter, Vec3::ZERO, target, tv, MUZZLE_SPEED);
        let dir = (aim - shooter).normalized();
        let mut pos = shooter;
        let mut vel = dir * MUZZLE_SPEED;
        let mut t = 0.0;
        let mut best = f64::MAX;
        while t < 1.5 {
            ballistic_step(&mut pos, &mut vel, BULLET_DRAG, DT);
            t += DT;
            best = best.min((pos - (target + tv * t)).norm());
        }
        assert!(best < 2.0, "miss distance {best:.2} m (tof {tof:.3})");
    }

    #[test]
    fn bomb_predictor_matches_the_simulated_fall() {
        let mut g = Game::new(1);
        g.invulnerable = true;
        g.enemies.clear();
        g.player.plane = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1000.0), 0.3, kmh(400.0));
        let (pred, t) = g.bomb_forecast().unwrap();
        let c = Controls { aim: heading_dir(0.3), throttle: 0.8, bomb: true, ..Controls::default() };
        g.advance(DT, &c);
        let c = Controls { bomb: false, ..c };
        let mut impact = None;
        for _ in 0..(30.0 / DT) as usize {
            g.advance(DT, &c);
            if let Some(Event::BombExploded { pos, .. }) = g.events.iter().find(|e| matches!(e, Event::BombExploded { .. })) {
                impact = Some(*pos);
                break;
            }
            g.events.clear();
        }
        let impact = impact.expect("bomb never landed");
        let d = Vec3::new(impact.x - pred.x, impact.y - pred.y, 0.0).norm();
        assert!(d < 5.0, "predicted {pred:?} vs actual {impact:?} ({d:.2} m), fall {t:.1} s");
        assert!(t > 12.0 && t < 16.0, "fall time {t}");
        assert_eq!(g.bombs, BOMBS - 1);
    }

    #[test]
    fn guns_fire_40_rounds_per_second_with_tracers() {
        let mut g = Game::new(1);
        g.enemies.clear();
        let c = Controls { aim: Vec3::X, fire: true, throttle: 0.8, ..Controls::default() };
        for _ in 0..60 {
            g.advance(1.0 / 60.0, &c);
        }
        let fired = AMMO - g.ammo;
        assert!((39..=41).contains(&fired), "{fired} rounds in 1 s");
        let tracers = g.bullets.iter().filter(|b| b.tracer).count();
        assert!(tracers * 4 >= g.bullets.len() - 4 && tracers * 4 <= g.bullets.len() + 4);
        // bullets vanish after ~800 m
        for _ in 0..90 {
            g.advance(1.0 / 60.0, &Controls { fire: false, ..c });
        }
        assert!(g.bullets.is_empty());
    }

    #[test]
    fn enemy_fighters_keep_their_altitude_while_chasing() {
        let mut g = Game::new(1);
        g.invulnerable = true;
        // the player circles low over the sea to drag them down
        g.player.plane = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 260.0), 0.0, kmh(400.0));
        let mut min_alt = f64::MAX;
        let mut chase_time = 0.0;
        for i in 0..(180.0 * 60.0) as usize {
            let h = i as f64 / 60.0 * 0.25;
            let c = Controls { aim: dir_from(h + 0.9, 0.0), throttle: 0.9, ..Controls::default() };
            g.advance(1.0 / 60.0, &c);
            for e in &g.enemies {
                min_alt = min_alt.min(e.plane.pos.z);
                if e.ai == Ai::Chase {
                    chase_time += 1.0 / 60.0 / g.enemies.len() as f64;
                }
            }
            assert!(!g.events.iter().any(|e| matches!(e, Event::PlaneCrashed { .. })), "an enemy crashed at {:.1} s", i as f64 / 60.0);
            g.events.clear();
        }
        assert_eq!(g.enemies.len(), 4);
        assert!(min_alt > 100.0, "lowest enemy altitude {min_alt:.0} m");
        assert!(chase_time > 90.0, "chasing only {chase_time:.0} s");
    }

    #[test]
    fn carrier_flak_predicts_a_straight_flying_target() {
        let mut g = Game::new(3);
        g.invulnerable = true;
        g.flak_spread = 0.0;
        g.enemies.clear();
        let cpos = g.carrier().unwrap().pos;
        // fly straight and level past the carrier, 1.5 km abeam
        g.player.plane = Plane::new(FIGHTER, cpos + Vec3::new(-2500.0, 1500.0, 1000.0), 0.0, kmh(400.0));
        let aim = Vec3::X;
        let mut bursts = 0;
        let mut worst: f64 = 0.0;
        for _ in 0..(25.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls { aim, throttle: 0.8, ..Controls::default() });
            for e in &g.events {
                if let Event::FlakBurst { pos } = e {
                    bursts += 1;
                    worst = worst.max((*pos - g.player.plane.pos).norm());
                }
            }
            g.events.clear();
        }
        assert!(bursts > 20, "only {bursts} bursts");
        assert!(worst < FLAK_RADIUS, "a burst {worst:.1} m away");
        // with the normal dispersion they still bracket the target and hurt
        let mut g2 = Game::new(3);
        g2.enemies.clear();
        g2.player.plane = Plane::new(FIGHTER, cpos + Vec3::new(-2500.0, 1500.0, 1000.0), 0.0, kmh(400.0));
        for _ in 0..(15.0 * 60.0) as usize {
            g2.advance(1.0 / 60.0, &Controls { aim, throttle: 0.8, ..Controls::default() });
            g2.events.clear();
        }
        assert!(g2.player.hp < PLAYER_HP);
    }

    #[test]
    fn carrier_launches_a_fighter_every_25_s() {
        let mut g = Game::new(3);
        g.invulnerable = true;
        g.enemies.clear();
        g.player.plane = Plane::new(FIGHTER, Vec3::new(-5000.0, 0.0, 3000.0), PI / 2.0, kmh(300.0));
        let mut launches = Vec::new();
        let mut flown = 0;
        for i in 0..(101.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls { aim: dir_from(PI / 2.0 + i as f64 * 0.0003, 0.0), throttle: 0.6, ..Controls::default() });
            for e in &g.events {
                if let Event::CarrierLaunch { .. } = e {
                    launches.push(g.time);
                }
            }
            g.events.clear();
            flown = flown.max(g.enemies.iter().filter(|e| e.ai != Ai::Patrol && !e.launching() && e.plane.pos.z > 80.0).count());
        }
        assert_eq!(launches.len(), 4, "{launches:?}");
        for w in launches.windows(2) {
            assert!((w[1] - w[0] - LAUNCH_INTERVAL).abs() < 0.05);
        }
        assert!((launches[0] - LAUNCH_INTERVAL).abs() < 0.05);
        // the launched fighters got airborne and climbed away from the deck
        assert!(flown >= 3, "{flown} airborne");
        assert!(g.enemies.iter().all(|e| e.plane.pos.z > 0.0));
    }

    #[test]
    fn carrier_sinks_and_the_wave_is_won() {
        let mut g = Game::new(3);
        g.invulnerable = true;
        let ci = g.ships.iter().position(|s| s.kind == ShipKind::Carrier).unwrap();
        let before = g.score;
        g.damage_ship(ci, 2500.0, g.ships[ci].pos);
        assert!(g.ships[ci].alive());
        g.damage_ship(ci, BOMB_DAMAGE, g.ships[ci].pos);
        assert!(!g.ships[ci].alive());
        assert_eq!(g.score, before + SCORE_CARRIER);
        let z0 = g.ships[ci].pos.z;
        for _ in 0..(8.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls::default());
        }
        assert!(g.ships[ci].pos.z < z0 - 2.0, "sinking");
        assert!(g.ships[ci].attitude().up().z < 0.99, "listing");
        assert!(matches!(g.phase, Phase::Victory { .. }), "{:?}", g.phase);
        assert!(g.events.iter().any(|e| matches!(e, Event::Victory { .. })));
    }

    #[test]
    fn bombs_sink_destroyers_and_count() {
        let mut g = Game::new(3);
        g.invulnerable = true;
        let di = g.ships.iter().position(|s| s.kind == ShipKind::Destroyer).unwrap();
        let s = g.ships[di].clone();
        // a bomb dropped straight onto the deck
        g.bombs_falling.push(Bomb { pos: s.world(Vec3::new(0.0, 0.0, 60.0)), vel: s.velocity() + Vec3::new(0.0, 0.0, -100.0), age: 0.0 });
        let before = g.score;
        for _ in 0..60 {
            g.advance(1.0 / 60.0, &Controls::default());
        }
        assert!(!g.ships[di].alive());
        assert_eq!(g.score, before + SCORE_DESTROYER);
        // a near miss in the water still hurts, a far one does nothing
        let ci = g.ships.iter().position(|s| s.kind == ShipKind::Carrier).unwrap();
        let c = g.ships[ci].clone();
        g.bombs_falling.push(Bomb { pos: c.world(Vec3::new(0.0, 16.0 + 12.0, 30.0)), vel: c.velocity() + Vec3::new(0.0, 0.0, -100.0), age: 0.0 });
        g.bombs_falling.push(Bomb { pos: c.world(Vec3::new(0.0, 16.0 + 200.0, 30.0)), vel: c.velocity() + Vec3::new(0.0, 0.0, -100.0), age: 0.0 });
        for _ in 0..60 {
            g.advance(1.0 / 60.0, &Controls::default());
        }
        let lost = CARRIER_HP - g.ships[ci].hp;
        assert!(lost > 300.0 && lost < 700.0, "near miss damage {lost}");
    }

    #[test]
    fn waves_and_scoring() {
        let mut g = Game::new(1);
        g.invulnerable = true;
        assert_eq!(g.enemies.len(), 4);
        for i in 0..g.enemies.len() {
            let p = g.enemies[i].plane.pos;
            g.hit_enemy(i, FIGHTER_HP, p);
        }
        assert_eq!(g.score, 4 * SCORE_FIGHTER);
        g.player.hp = 70.0;
        g.advance(1.0 / 60.0, &Controls::default());
        assert_eq!(g.phase, Phase::WaveClear { wave: 1, bonus: 140 });
        assert_eq!(g.score, 4 * SCORE_FIGHTER + 140);
        assert_eq!(g.player.hp, PLAYER_HP);
        g.next_wave();
        assert_eq!(g.wave, 2);
        assert_eq!(g.enemies.iter().filter(|e| e.kind == CraftKind::Bomber).count(), 3);
        assert_eq!(g.enemies.iter().filter(|e| e.kind == CraftKind::Fighter).count(), 3);
        assert_eq!((g.ammo, g.bombs), (AMMO, BOMBS));
        assert_eq!(BOMBER_HP, 350.0);
        let s2 = g.score;
        let p = g.enemies[0].plane.pos;
        g.hit_enemy(0, BOMBER_HP, p);
        assert_eq!(g.score, s2 + SCORE_BOMBER);
        // restarting the wave takes its points back
        g.restart_wave();
        assert_eq!(g.score, s2);
        assert_eq!(g.wave, 2);
        g.start_wave(3);
        assert_eq!(g.ships.iter().filter(|s| s.kind == ShipKind::Carrier).count(), 1);
        assert_eq!(g.ships.iter().filter(|s| s.kind == ShipKind::Destroyer).count(), 2);
        assert_eq!(g.enemies.len(), 2);
        assert_eq!(g.carrier().unwrap().layout.guns.len(), 8);
    }

    #[test]
    fn crash_and_zone_rules() {
        // into the sea
        let mut g = Game::new(1);
        g.enemies.clear();
        g.player.plane = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 150.0), 0.0, kmh(400.0));
        for _ in 0..(20.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls { aim: dir_from(0.0, deg(-30.0)), throttle: 1.0, ..Controls::default() });
            if !g.alive() {
                break;
            }
        }
        assert_eq!(g.phase, Phase::Dead(DeathCause::CrashSea));
        // into an island
        let mut g = Game::new(1);
        g.enemies.clear();
        let isl = ISLANDS[1];
        g.player.plane = Plane::new(FIGHTER, Vec3::new(isl.x - 900.0, isl.y, 80.0), 0.0, kmh(400.0));
        for _ in 0..(20.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls { aim: Vec3::X, throttle: 1.0, ..Controls::default() });
            if !g.alive() {
                break;
            }
        }
        assert_eq!(g.phase, Phase::Dead(DeathCause::CrashIsland));
        // out of the zone: warned, then lost after the grace period
        let mut g = Game::new(1);
        g.enemies.clear();
        g.player.plane = Plane::new(FIGHTER, Vec3::new(ZONE_RADIUS - 200.0, 0.0, 1000.0), 0.0, kmh(400.0));
        let mut warned = false;
        for _ in 0..(20.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls { aim: Vec3::X, throttle: 1.0, ..Controls::default() });
            warned |= g.events.contains(&Event::OutOfZone);
            g.events.clear();
            if !g.alive() {
                break;
            }
        }
        assert!(warned);
        assert_eq!(g.phase, Phase::Dead(DeathCause::LeftZone));
        // into a ship
        let mut g = Game::new(3);
        g.enemies.clear();
        let s = g.ships[0].clone();
        g.player.plane = Plane::new(FIGHTER, s.world(Vec3::new(-400.0, 0.0, 10.0)), s.heading, kmh(300.0));
        for _ in 0..(10.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls { aim: heading_dir(g.ships[0].heading), throttle: 1.0, ..Controls::default() });
            if !g.alive() {
                break;
            }
        }
        assert!(matches!(g.phase, Phase::Dead(DeathCause::CrashShip) | Phase::Dead(DeathCause::CrashSea)), "{:?}", g.phase);
    }

    #[test]
    fn player_is_shot_down_and_falls() {
        let mut g = Game::new(1);
        let pos = g.player.plane.pos;
        for _ in 0..30 {
            g.damage_player(4.0, DeathCause::ShotDown);
        }
        assert_eq!(g.phase, Phase::Dead(DeathCause::ShotDown));
        assert!(g.events.iter().any(|e| matches!(e, Event::Died { cause: DeathCause::ShotDown })));
        for _ in 0..(10.0 * 60.0) as usize {
            g.advance(1.0 / 60.0, &Controls::default());
        }
        assert!(g.player.plane.pos.z < pos.z - 200.0, "the wreck falls");
        let _ = pos;
    }

    #[test]
    fn demo_bot_shoots_down_a_wave_1_fighter() {
        let mut g = Game::new(1);
        let mut first_kill = None;
        for i in 0..(150.0 * 60.0) as usize {
            let (c, _) = autopilot(&g);
            g.advance(1.0 / 60.0, &c);
            g.events.clear();
            assert!(g.alive(), "bot died at {:.1} s: {:?}, hp {:.0}", i as f64 / 60.0, g.phase, g.player.hp);
            if g.kills >= 1 && first_kill.is_none() {
                first_kill = Some(g.time);
                break;
            }
        }
        let t = first_kill.expect("no kill in 150 s");
        assert!(t < 150.0);
    }

    #[test]
    fn demo_bot_bombs_the_carrier() {
        let mut g = Game::new(3);
        g.invulnerable = true;
        g.enemies.clear();
        let mut hit = false;
        for _ in 0..(120.0 * 60.0) as usize {
            let (c, _) = autopilot(&g);
            g.advance(1.0 / 60.0, &c);
            g.enemies.retain(|e| e.launching());
            hit |= g.events.iter().any(|e| matches!(e, Event::BombExploded { hit_ship: true, .. }));
            hit |= g.events.iter().any(|e| matches!(e, Event::ShipHit { .. })) && g.bombs < BOMBS;
            g.events.clear();
            if g.bombs == 0 && g.bombs_falling.is_empty() {
                break;
            }
        }
        assert_eq!(g.bombs, 0, "the bot never released");
        assert!(hit, "both bombs missed");
    }
}
