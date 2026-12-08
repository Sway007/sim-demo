//! Flight model of "怒海长空 Ocean Aces" (shared by the player and the AI):
//! a rigid-body point-mass aeroplane whose lift is perpendicular to the wing,
//! so it has to *bank* to turn (docs/GAME_DESIGN.md §1, §3). Pure math, no
//! rendering, unit-tested.
//!
//! World frame: metres, Z up, sea level z = 0. Body frame: X forward (nose),
//! Y left, Z up (right-handed). Attitude is a unit quaternion mapping body to
//! world vectors.
//!
//! Forces: propeller thrust `η·P/max(v, 30)`, lift `½ρv²S·C_L(α)` along the
//! wing's normal (perpendicular to the airflow), drag `½ρv²S·(C_D0 + k·C_L²)`
//! against the airflow, a side force from sideslip and gravity. The stick
//! commands body rotation *rates* (roll / pitch / yaw) whose limits shrink with
//! dynamic pressure; the airframe weathervanes into the airflow. Beyond the
//! stall angle lift collapses, the nose drops and a wing drops.
//!
//! [`Assistant`] is the mouse-aim "instructor": given a world direction it
//! computes the stick that rolls the lift vector towards it and pulls — a real
//! coordinated, banked turn for large corrections, rudder for fine ones.

use crate::vec3::Vec3;
use std::f64::consts::PI;

/// Gravity (m/s²).
pub const G: f64 = 9.81;
/// Fixed physics step (s).
pub const DT: f64 = 1.0 / 240.0;
/// Sea-level air density (kg/m³) and scale height (m).
pub const RHO0: f64 = 1.225;
pub const SCALE_HEIGHT: f64 = 8500.0;

/// Air density at altitude `h` metres.
pub fn air_density(h: f64) -> f64 {
    RHO0 * (-h.max(0.0) / SCALE_HEIGHT).exp()
}

pub fn deg(x: f64) -> f64 {
    x.to_radians()
}

pub fn kmh(v: f64) -> f64 {
    v / 3.6
}

/// Number of fixed steps for a frame of `dt` seconds (at least one).
pub fn steps_for(dt: f64) -> usize {
    ((dt / DT).round() as usize).clamp(1, 60)
}

// ---------------------------------------------------------------------------
// Small vector helpers (on top of `vec3::Vec3`)

pub fn lerp(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    a + (b - a) * t
}

/// Component of `v` perpendicular to the unit vector `n`.
pub fn perp(v: Vec3, n: Vec3) -> Vec3 {
    v - n * v.dot(n)
}

/// Angle between two vectors (radians, 0..π).
pub fn angle_between(a: Vec3, b: Vec3) -> f64 {
    let (a, b) = (a.normalized(), b.normalized());
    a.cross(b).norm().atan2(a.dot(b))
}

/// Horizontal unit direction for a compass heading (radians, 0 = +X, π/2 = +Y).
pub fn heading_dir(h: f64) -> Vec3 {
    Vec3::new(h.cos(), h.sin(), 0.0)
}

/// Unit direction for heading `h` and elevation `e` (radians).
pub fn dir_from(h: f64, e: f64) -> Vec3 {
    Vec3::new(e.cos() * h.cos(), e.cos() * h.sin(), e.sin())
}

pub fn wrap_pi(a: f64) -> f64 {
    let mut a = a.rem_euclid(2.0 * PI);
    if a > PI {
        a -= 2.0 * PI;
    }
    a
}

pub fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// ---------------------------------------------------------------------------
// Quaternion

/// Unit quaternion (body -> world rotation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Quat {
    pub const IDENTITY: Quat = Quat { w: 1.0, x: 0.0, y: 0.0, z: 0.0 };

    pub fn from_axis_angle(axis: Vec3, angle: f64) -> Quat {
        let a = axis.normalized();
        let (s, c) = (angle * 0.5).sin_cos();
        Quat { w: c, x: a.x * s, y: a.y * s, z: a.z * s }
    }

    /// Rotation whose body X / Y / Z axes map to the given orthonormal
    /// forward / left / up world vectors.
    pub fn from_basis(fwd: Vec3, left: Vec3, up: Vec3) -> Quat {
        // rotation matrix columns = images of the body axes
        let (m00, m01, m02) = (fwd.x, left.x, up.x);
        let (m10, m11, m12) = (fwd.y, left.y, up.y);
        let (m20, m21, m22) = (fwd.z, left.z, up.z);
        let tr = m00 + m11 + m22;
        let q = if tr > 0.0 {
            let s = (tr + 1.0).sqrt() * 2.0;
            Quat { w: 0.25 * s, x: (m21 - m12) / s, y: (m02 - m20) / s, z: (m10 - m01) / s }
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            Quat { w: (m21 - m12) / s, x: 0.25 * s, y: (m01 + m10) / s, z: (m02 + m20) / s }
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            Quat { w: (m02 - m20) / s, x: (m01 + m10) / s, y: 0.25 * s, z: (m12 + m21) / s }
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            Quat { w: (m10 - m01) / s, x: (m02 + m20) / s, y: (m12 + m21) / s, z: 0.25 * s }
        };
        q.normalized()
    }

    /// Level attitude with the nose at heading `h`, pitched up by `pitch` and
    /// rolled right by `roll` (radians).
    pub fn from_euler(h: f64, pitch: f64, roll: f64) -> Quat {
        Quat::from_axis_angle(Vec3::Z, h) * Quat::from_axis_angle(Vec3::Y, -pitch) * Quat::from_axis_angle(Vec3::X, roll)
    }

    pub fn conj(self) -> Quat {
        Quat { w: self.w, x: -self.x, y: -self.y, z: -self.z }
    }

    pub fn normalized(self) -> Quat {
        let n = (self.w * self.w + self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        if n == 0.0 {
            return Quat::IDENTITY;
        }
        Quat { w: self.w / n, x: self.x / n, y: self.y / n, z: self.z / n }
    }

    /// Rotate a vector (body -> world).
    pub fn rotate(self, v: Vec3) -> Vec3 {
        let u = Vec3::new(self.x, self.y, self.z);
        let t = u.cross(v) * 2.0;
        v + t * self.w + u.cross(t)
    }

    /// Inverse rotation (world -> body).
    pub fn unrotate(self, v: Vec3) -> Vec3 {
        self.conj().rotate(v)
    }

    pub fn fwd(self) -> Vec3 {
        self.rotate(Vec3::X)
    }
    pub fn left(self) -> Vec3 {
        self.rotate(Vec3::Y)
    }
    pub fn up(self) -> Vec3 {
        self.rotate(Vec3::Z)
    }

    /// Integrate body-frame angular velocity `w` (rad/s) over `dt`.
    pub fn integrate(self, w: Vec3, dt: f64) -> Quat {
        let ang = w.norm() * dt;
        if ang < 1e-12 {
            return self;
        }
        (self * Quat::from_axis_angle(w, ang)).normalized()
    }

    /// Spherical interpolation.
    pub fn slerp(self, mut b: Quat, t: f64) -> Quat {
        let mut d = self.w * b.w + self.x * b.x + self.y * b.y + self.z * b.z;
        if d < 0.0 {
            b = Quat { w: -b.w, x: -b.x, y: -b.y, z: -b.z };
            d = -d;
        }
        if d > 0.9995 {
            return Quat {
                w: self.w + (b.w - self.w) * t,
                x: self.x + (b.x - self.x) * t,
                y: self.y + (b.y - self.y) * t,
                z: self.z + (b.z - self.z) * t,
            }
            .normalized();
        }
        let th = d.clamp(-1.0, 1.0).acos();
        let s = th.sin();
        let (ka, kb) = (((1.0 - t) * th).sin() / s, (t * th).sin() / s);
        Quat { w: self.w * ka + b.w * kb, x: self.x * ka + b.x * kb, y: self.y * ka + b.y * kb, z: self.z * ka + b.z * kb }
    }
}

impl std::ops::Mul for Quat {
    type Output = Quat;
    fn mul(self, o: Quat) -> Quat {
        Quat {
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
        }
    }
}

// ---------------------------------------------------------------------------
// Airframe

/// Aerodynamic and engine constants of one aeroplane type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Airframe {
    /// kg
    pub mass: f64,
    /// Wing area S (m²).
    pub wing_area: f64,
    /// Engine power at full throttle (W).
    pub power: f64,
    /// Propeller efficiency η.
    pub prop_eta: f64,
    /// Power factor of war emergency power (Shift).
    pub wep_factor: f64,
    /// Lift slope dC_L/dα (per radian).
    pub cl_alpha: f64,
    /// Stall angle of attack (rad).
    pub alpha_stall: f64,
    /// Zero-lift drag coefficient.
    pub cd0: f64,
    /// Induced drag factor k (C_D = C_D0 + k·C_L²).
    pub k_induced: f64,
    /// Side-force coefficient per radian of sideslip.
    pub cy_beta: f64,
    /// Weathervane (directional stability) yaw rate per radian of sideslip at full authority (1/s).
    pub weathervane: f64,
    /// Rate limits (rad/s) at full authority.
    pub max_roll_rate: f64,
    pub max_pitch_rate: f64,
    pub max_yaw_rate: f64,
    /// Structural load-factor limit (g).
    pub g_limit: f64,
    /// Dynamic pressure (Pa) at which the controls reach full authority.
    pub q_full: f64,
    /// Rate-response time constants (s): roll, pitch, yaw.
    pub tau: [f64; 3],
}

/// Single-engine fighter (player and enemy fighters), design §3.
///
/// C_D0: the design lists 0.025, but with η·P = 880 kW and S = 22 m² that
/// gives a top speed of only ~496 km/h, below the design's own expected
/// 560–600 km/h. 0.0165 (a clean WWII fighter, P-51 class) yields ~575 km/h
/// with every other constant exactly as specified.
pub const FIGHTER: Airframe = Airframe {
    mass: 3500.0,
    wing_area: 22.0,
    power: 1_100_000.0,
    prop_eta: 0.8,
    wep_factor: 1.15,
    cl_alpha: 5.0,
    alpha_stall: 16.0 * PI / 180.0,
    cd0: 0.0165,
    k_induced: 0.055,
    cy_beta: 0.9,
    weathervane: 3.5,
    max_roll_rate: 200.0 * PI / 180.0,
    max_pitch_rate: 70.0 * PI / 180.0,
    max_yaw_rate: 25.0 * PI / 180.0,
    g_limit: 8.0,
    // ½·1.225·(95 m/s)²: full authority above ~340 km/h
    q_full: 5528.0,
    tau: [0.08, 0.12, 0.25],
};

/// Twin-engine bomber (enemy wave 2): heavier, slower, sluggish.
pub const BOMBER: Airframe = Airframe {
    mass: 11_000.0,
    wing_area: 58.0,
    power: 2.0 * 1_050_000.0,
    prop_eta: 0.8,
    wep_factor: 1.0,
    cl_alpha: 5.0,
    alpha_stall: 15.0 * PI / 180.0,
    cd0: 0.024,
    k_induced: 0.05,
    cy_beta: 0.9,
    weathervane: 2.5,
    max_roll_rate: 45.0 * PI / 180.0,
    max_pitch_rate: 18.0 * PI / 180.0,
    max_yaw_rate: 10.0 * PI / 180.0,
    g_limit: 3.0,
    q_full: 5528.0,
    tau: [0.35, 0.4, 0.5],
};

impl Airframe {
    /// Lift coefficient for angle of attack `alpha` (rad): linear up to the
    /// stall angle, then collapsing quickly to a flat-plate floor.
    pub fn cl(&self, alpha: f64) -> f64 {
        let a = alpha.abs();
        let cl = if a <= self.alpha_stall {
            self.cl_alpha * a
        } else {
            let peak = self.cl_alpha * self.alpha_stall;
            let post = peak - 7.0 * (a - self.alpha_stall);
            post.max(0.55 * peak * (2.0 * a).sin().abs().min(1.0)).max(0.35)
        };
        cl * alpha.signum()
    }

    pub fn cl_max(&self) -> f64 {
        self.cl_alpha * self.alpha_stall
    }

    pub fn cd(&self, cl: f64) -> f64 {
        self.cd0 + self.k_induced * cl * cl
    }

    /// Level-flight stall speed (m/s) at altitude `h`.
    pub fn stall_speed(&self, h: f64) -> f64 {
        (2.0 * self.mass * G / (air_density(h) * self.wing_area * self.cl_max())).sqrt()
    }

    /// Thrust (N) at airspeed `v` for a throttle and power factor.
    pub fn thrust(&self, v: f64, throttle: f64, power_factor: f64) -> f64 {
        self.prop_eta * self.power * throttle.clamp(0.0, 1.0) * power_factor / v.max(30.0)
    }

    /// Angle of attack and throttle for steady level flight at speed `v`,
    /// altitude `h` (throttle may exceed 1 when the speed is unreachable).
    pub fn trim(&self, v: f64, h: f64) -> (f64, f64) {
        let q = 0.5 * air_density(h) * v * v;
        let cl = self.mass * G / (q * self.wing_area);
        let alpha = cl / self.cl_alpha;
        let drag = q * self.wing_area * self.cd(cl);
        // thrust along the nose: T cos α = D (plus a tiny lift share, ignored)
        let thr = drag / alpha.cos() * v.max(30.0) / (self.prop_eta * self.power);
        (alpha, thr)
    }

    /// Control authority (0.12..1) at dynamic pressure `q`: soft at low speed.
    pub fn authority(&self, q: f64) -> f64 {
        (q / self.q_full).clamp(0.12, 1.0)
    }
}

// ---------------------------------------------------------------------------
// Aeroplane state

/// Pilot inputs, each -1..1 (throttle 0..1): roll right, pitch up (nose up),
/// yaw right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stick {
    pub roll: f64,
    pub pitch: f64,
    pub yaw: f64,
    pub throttle: f64,
    pub wep: bool,
}

/// Engine temperature (0..1+): above `OVERHEAT` the engine loses power and
/// WEP is unavailable until it cools to `COOLED`.
pub const OVERHEAT: f64 = 1.0;
pub const COOLED: f64 = 0.75;

#[derive(Clone, Debug, PartialEq)]
pub struct Plane {
    pub frame: Airframe,
    pub pos: Vec3,
    pub vel: Vec3,
    pub att: Quat,
    /// Pilot-sense body rates (rad/s): roll right, pitch up, yaw right.
    pub rates: Vec3,
    pub throttle: f64,
    pub wep: bool,
    pub engine_temp: f64,
    pub overheated: bool,
    /// Smoothed control-surface deflections (-1..1) for the animation:
    /// aileron (+ = roll right), elevator (+ = nose up), rudder (+ = yaw right).
    pub aileron: f64,
    pub elevator: f64,
    pub rudder: f64,
    /// Propeller angle (rad) and engine speed (0..1 of max rpm).
    pub prop_angle: f64,
    pub rpm: f64,
    /// Diagnostics of the last step.
    pub alpha: f64,
    pub beta: f64,
    /// Load factor (lift / weight).
    pub load: f64,
    pub stalled: bool,
    /// Engine power multiplier (damage); 1 = healthy.
    pub power_factor: f64,
    /// Seed of the stall wing-drop noise.
    pub seed: u64,
    pub time: f64,
}

impl Plane {
    /// Trimmed level flight at `pos`, heading `h` (rad) and speed `v` (m/s).
    pub fn new(frame: Airframe, pos: Vec3, h: f64, v: f64) -> Plane {
        let (alpha, thr) = frame.trim(v, pos.z);
        Plane {
            frame,
            pos,
            vel: heading_dir(h) * v,
            att: Quat::from_euler(h, alpha, 0.0),
            rates: Vec3::ZERO,
            throttle: thr.clamp(0.0, 1.0),
            wep: false,
            engine_temp: 0.4 + 0.4 * thr.clamp(0.0, 1.0),
            overheated: false,
            aileron: 0.0,
            elevator: 0.0,
            rudder: 0.0,
            prop_angle: 0.0,
            rpm: 0.4 + 0.6 * thr.clamp(0.0, 1.0),
            alpha,
            beta: 0.0,
            load: 1.0,
            stalled: false,
            power_factor: 1.0,
            seed: 0x5EED_1234_ABCD_0001,
            time: 0.0,
        }
    }

    pub fn speed(&self) -> f64 {
        self.vel.norm()
    }
    pub fn altitude(&self) -> f64 {
        self.pos.z
    }
    pub fn fwd(&self) -> Vec3 {
        self.att.fwd()
    }
    pub fn up(&self) -> Vec3 {
        self.att.up()
    }
    pub fn left(&self) -> Vec3 {
        self.att.left()
    }
    /// Compass heading of the nose (rad, 0 = +X, counter-clockwise).
    pub fn heading(&self) -> f64 {
        let f = self.fwd();
        f.y.atan2(f.x)
    }
    /// Pitch of the nose above the horizon (rad).
    pub fn pitch(&self) -> f64 {
        self.fwd().z.clamp(-1.0, 1.0).asin()
    }
    /// Bank angle (rad, + = right wing down), measured about the nose.
    pub fn bank(&self) -> f64 {
        bank_of(self.att)
    }
    pub fn dynamic_pressure(&self) -> f64 {
        0.5 * air_density(self.pos.z) * self.vel.norm2()
    }
    /// Climb rate (m/s).
    pub fn vario(&self) -> f64 {
        self.vel.z
    }
    /// Effective engine power factor (WEP, overheating, damage).
    pub fn power_now(&self) -> f64 {
        let mut p = self.power_factor;
        if self.overheated {
            p *= 0.6;
        } else if self.wep {
            p *= self.frame.wep_factor;
        }
        p
    }

    /// Aerodynamic + thrust + gravity acceleration (world) for the current
    /// state; also returns (α, β, load factor, stalled).
    pub fn acceleration(&self) -> (Vec3, f64, f64, f64, bool) {
        let fr = &self.frame;
        let v = self.vel.norm();
        let rho = air_density(self.pos.z);
        let mut acc = Vec3::new(0.0, 0.0, -G);
        let thrust = fr.thrust(v, self.throttle, self.power_now());
        acc += self.fwd() * (thrust / fr.mass);
        if v < 0.5 {
            return (acc, 0.0, 0.0, 0.0, false);
        }
        let vb = self.att.unrotate(self.vel);
        // α: nose above the airflow -> airflow has a negative body-z component
        let alpha = (-vb.z).atan2(vb.x);
        let beta = vb.y.atan2((vb.x * vb.x + vb.z * vb.z).sqrt());
        let q = 0.5 * rho * v * v;
        let cl = fr.cl(alpha);
        let vhat = self.vel * (1.0 / v);
        // lift: perpendicular to the airflow, in the plane of symmetry
        let lift_dir = vhat.cross(self.left()).normalized();
        let lift = q * fr.wing_area * cl;
        let drag = q * fr.wing_area * (fr.cd(cl) + 0.3 * beta * beta);
        // side force pushes against the sideslip (body Y)
        let side = -q * fr.wing_area * fr.cy_beta * beta;
        acc += lift_dir * (lift / fr.mass);
        acc += vhat * (-drag / fr.mass);
        acc += perp(self.left(), vhat).normalized() * (side / fr.mass);
        let stalled = alpha.abs() > fr.alpha_stall;
        (acc, alpha, beta, lift / (fr.mass * G), stalled)
    }

    /// Advance by one fixed step `dt` with the pilot's stick.
    pub fn step(&mut self, stick: &Stick, dt: f64) {
        self.time += dt;
        let fr = self.frame;
        // --- engine
        self.throttle = stick.throttle.clamp(0.0, 1.0);
        self.wep = stick.wep && !self.overheated && fr.wep_factor > 1.0;
        let target_temp = 0.35 + 0.45 * self.throttle + if self.wep { 0.4 } else { 0.0 };
        self.engine_temp += (target_temp - self.engine_temp) * (1.0 - (-dt / 30.0).exp());
        if self.engine_temp > OVERHEAT {
            self.overheated = true;
        } else if self.overheated && self.engine_temp < COOLED {
            self.overheated = false;
        }
        let rpm_target = 0.35 + 0.65 * self.throttle * if self.wep { 1.05 } else { 1.0 };
        self.rpm += (rpm_target - self.rpm) * (1.0 - (-dt / 0.6).exp());
        // 2600 rpm at full power, x(3 blades)? no: the angle is the shaft angle
        self.prop_angle = (self.prop_angle + self.rpm * 2600.0 / 60.0 * 2.0 * PI * dt).rem_euclid(2.0 * PI);

        // --- aerodynamics (state at the start of the step)
        let (acc, alpha, beta, load, stalled) = self.acceleration();
        self.alpha = alpha;
        self.beta = beta;
        self.load = load;
        self.stalled = stalled;

        // --- rotation: rate command with authority scaled by dynamic pressure
        let q = self.dynamic_pressure();
        let auth = fr.authority(q);
        let mut tgt = Vec3::new(
            stick.roll.clamp(-1.0, 1.0) * fr.max_roll_rate * auth,
            stick.pitch.clamp(-1.0, 1.0) * fr.max_pitch_rate * auth,
            stick.yaw.clamp(-1.0, 1.0) * fr.max_yaw_rate * auth,
        );
        // structural g limit: back off the pull before exceeding it
        let n_lim = fr.g_limit;
        if load > n_lim * 0.92 && tgt.y > 0.0 {
            tgt.y -= (load - n_lim * 0.92) * 0.5;
        } else if load < -0.5 * n_lim && tgt.y < 0.0 {
            tgt.y += (-0.5 * n_lim - load) * 0.5;
        }
        // directional stability: the nose weathervanes into the airflow
        // (yaw right when the air comes from the right: beta < 0)
        tgt.z += -beta * fr.weathervane * auth.max(0.3);
        if stalled {
            // stall: the nose drops, a wing drops (deterministic noise)
            let s = self.stall_noise();
            let depth = ((alpha.abs() - fr.alpha_stall) / deg(6.0)).clamp(0.0, 1.0);
            tgt.y = tgt.y * 0.35 - alpha.signum() * deg(45.0) * (0.4 + 0.6 * depth);
            tgt.x = tgt.x * 0.6 + s * deg(70.0) * (0.3 + 0.7 * depth);
        }
        for (k, (r, t)) in [(&mut self.rates.x, tgt.x), (&mut self.rates.y, tgt.y), (&mut self.rates.z, tgt.z)].into_iter().enumerate() {
            let tau = fr.tau[k] / auth.max(0.35);
            *r += (t - *r) * (1.0 - (-dt / tau).exp());
        }
        // body angular velocity (body axes: X fwd, Y left, Z up):
        // roll right = +X, nose up = -Y, yaw right = -Z
        let w = Vec3::new(self.rates.x, -self.rates.y, -self.rates.z);
        self.att = self.att.integrate(w, dt);

        // control-surface animation follows the stick
        let k = 1.0 - (-dt / 0.06).exp();
        self.aileron += (stick.roll.clamp(-1.0, 1.0) - self.aileron) * k;
        self.elevator += (stick.pitch.clamp(-1.0, 1.0) - self.elevator) * k;
        self.rudder += (stick.yaw.clamp(-1.0, 1.0) - self.rudder) * k;

        // --- translation (semi-implicit Euler)
        self.vel += acc * dt;
        self.pos += self.vel * dt;
    }

    /// Slowly varying pseudo-random value in -1..1 for the stall wing drop.
    fn stall_noise(&self) -> f64 {
        let s = (self.seed % 1000) as f64 * 0.01;
        let t = self.time;
        ((t * 0.9 + s).sin() * 0.7 + (t * 2.3 + s * 1.7).sin() * 0.3).clamp(-1.0, 1.0)
    }
}

/// Bank angle of an attitude (rad, + = right wing down): the angle about the
/// nose between the wings and the horizon.
pub fn bank_of(att: Quat) -> f64 {
    let f = att.fwd();
    let l = att.left();
    // horizontal left reference perpendicular to the nose
    let mut href = Vec3::Z.cross(f);
    if href.norm2() < 1e-9 {
        return 0.0;
    }
    href = href.normalized();
    // right wing down means the left wing rises towards the nose-relative "up"
    let up0 = f.cross(href);
    l.dot(up0).atan2(l.dot(href))
}

// ---------------------------------------------------------------------------
// Flight assistant (mouse-aim instructor)

/// Turns a desired world direction into a stick: rolls the lift vector
/// towards the target and pulls (a coordinated, banked turn), with the rudder
/// for fine corrections and stall / g protection. Shared by the player's
/// mouse aim, the AI and the demo autopilot.
#[derive(Clone, Copy, Debug)]
pub struct Assistant {
    /// Load-factor limit the assistant pulls to (g).
    pub max_g: f64,
    /// Turn-rate gain (1/s per radian of heading error).
    pub turn_gain: f64,
    /// Stay this far below the stall angle (rad).
    pub stall_margin: f64,
    /// Roll gain (1/s).
    pub roll_gain: f64,
    /// Within this angle of the aim the *nose* (gun boresight) is steered onto
    /// it; further out the *flight path* is (so a level aim holds altitude).
    /// 0 = always the flight path.
    pub nose_zone: f64,
}

impl Default for Assistant {
    fn default() -> Self {
        Assistant { max_g: 6.5, turn_gain: 3.5, stall_margin: deg(2.5), roll_gain: 3.2, nose_zone: deg(6.0) }
    }
}

/// What the assistant wants, for diagnostics / HUD.
#[derive(Clone, Copy, Debug, Default)]
pub struct AssistOut {
    pub stick: Stick,
    /// Angle between the nose and the aim (rad).
    pub off: f64,
    /// Roll error (rad).
    pub roll_err: f64,
}

impl Assistant {
    pub fn fly(&self, p: &Plane, aim: Vec3, throttle: f64, wep: bool) -> AssistOut {
        let fr = &p.frame;
        let aim = aim.normalized();
        let v = p.speed().max(20.0);
        let vhat = if p.speed() > 1.0 { p.vel * (1.0 / p.speed()) } else { p.fwd() };
        let fwd = p.fwd();
        let up = p.up();
        // reference direction: the flight path, blending to the nose near the aim
        let w = if self.nose_zone > 0.0 { 1.0 - smoothstep(self.nose_zone, 2.0 * self.nose_zone, angle_between(fwd, aim)) } else { 0.0 };
        let rf = lerp(vhat, fwd, w).normalized();
        let off = angle_between(rf, aim);
        // desired turn of the flight path: towards the aim, saturating
        let mut e = perp(aim, rf);
        if e.norm() < 1e-6 {
            // aim exactly behind: loop over the top
            e = if aim.dot(rf) < 0.0 { up } else { Vec3::ZERO };
        }
        let e = e.normalized();
        let omega = (self.turn_gain * off).min(self.max_g * G / v);
        // fine aim (< ~6 deg) mostly with the rudder, not by banking
        let bank_share = smoothstep(deg(1.5), deg(7.0), off);
        let vert = e * omega * v;
        let a_turn = perp(vert, up) * bank_share + up * vert.dot(up);
        // lift must also carry the weight (its part perpendicular to the path);
        // when the wing cannot give all of it (g limit, stall margin) only the
        // turn part is reduced, so the turn stays level and coordinated
        let g_perp = perp(Vec3::Z * G, vhat);
        let rho = air_density(p.pos.z);
        let qs = 0.5 * rho * v * v * fr.wing_area;
        let alpha_max = fr.alpha_stall - self.stall_margin;
        let n_aero = fr.cl_alpha * alpha_max * qs / (fr.mass * G);
        let lim = self.max_g.min(fr.g_limit).min(n_aero).max(0.3) * G;
        let a_lift = {
            let full = a_turn + g_perp;
            if full.norm() <= lim {
                full
            } else if g_perp.norm() >= lim {
                g_perp.normalized() * lim
            } else {
                let (aa, b, gg) = (a_turn.norm2(), a_turn.dot(g_perp), g_perp.norm2());
                let s = (-b + (b * b - aa * (gg - lim * lim)).max(0.0).sqrt()) / aa.max(1e-9);
                a_turn * s.clamp(0.0, 1.0) + g_perp
            }
        };

        // roll: bring the body's up axis onto the desired lift direction
        let lb = p.att.unrotate(a_lift);
        let mut roll_err = (-lb.y).atan2(lb.z);
        if a_lift.norm() < 0.5 * G {
            roll_err = 0.0; // pushing over: keep the wings as they are
        }
        // don't bother rolling for tiny lift demands
        let roll_rate = self.roll_gain * roll_err;
        let auth = fr.authority(p.dynamic_pressure());
        let mut roll = roll_rate / (fr.max_roll_rate * auth);

        // pitch: angle of attack for the lift we can use along the body's up axis
        let usable = a_lift.dot(up).max(-1.0 * G);
        let alpha_tgt = (usable * fr.mass / (qs * fr.cl_alpha)).clamp(-alpha_max * 0.6, alpha_max);
        // feed-forward: rotation rate of the flight path in the pitch plane
        // (wanted lift plus gravity's component across the path)
        let path_rate = (usable + perp(Vec3::new(0.0, 0.0, -G), vhat).dot(up)) / v;
        let pitch_rate = path_rate + 5.0 * (alpha_tgt - p.alpha);
        let mut pitch = pitch_rate / (fr.max_pitch_rate * auth);
        // rudder: fine lateral aim plus turn coordination
        let (ab, rb) = (p.att.unrotate(aim), p.att.unrotate(rf));
        let az = wrap_pi((-ab.y).atan2(ab.x.max(1e-3)) - (-rb.y).atan2(rb.x));
        let fine = 1.0 - bank_share;
        let yaw_rate = fine * 3.0 * az - 1.5 * p.beta;
        let yaw = yaw_rate / (fr.max_yaw_rate * auth);
        if p.stalled {
            // recover: unload, level the wings
            pitch = pitch.min(-0.3);
            roll *= 0.5;
        }
        AssistOut {
            stick: Stick { roll: roll.clamp(-1.0, 1.0), pitch: pitch.clamp(-1.0, 1.0), yaw: yaw.clamp(-1.0, 1.0), throttle, wep },
            off,
            roll_err,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path_assist() -> Assistant {
        Assistant { nose_zone: 0.0, ..Default::default() }
    }

    fn fly_for(p: &mut Plane, secs: f64, mut f: impl FnMut(&Plane) -> Stick) {
        let n = (secs / DT).round() as usize;
        for _ in 0..n {
            let s = f(p);
            p.step(&s, DT);
        }
    }

    #[test]
    fn quaternion_basics() {
        let q = Quat::from_euler(0.3, 0.2, 0.5);
        let back = Quat::from_basis(q.fwd(), q.left(), q.up());
        let d = (q.fwd() - back.fwd()).norm() + (q.up() - back.up()).norm();
        assert!(d < 1e-9);
        assert!((q.rotate(q.unrotate(Vec3::new(1.0, 2.0, 3.0))) - Vec3::new(1.0, 2.0, 3.0)).norm() < 1e-12);
        let level = Quat::from_euler(1.0, 0.0, 0.0);
        assert!(bank_of(level).abs() < 1e-9);
        let banked = Quat::from_euler(1.0, 0.1, deg(30.0));
        assert!((bank_of(banked) - deg(30.0)).abs() < 1e-6, "{}", bank_of(banked));
        // roll right: the right wing (-Y) goes down
        assert!(banked.left().z > 0.0);
        let p = Quat::from_euler(0.0, deg(20.0), 0.0);
        assert!((p.fwd().z - deg(20.0).sin()).abs() < 1e-12);
    }

    #[test]
    fn trimmed_level_flight_holds_altitude() {
        let v = kmh(400.0);
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1000.0), 0.0, v);
        let thr = p.throttle;
        let mut lo = f64::MAX;
        let mut hi = f64::MIN;
        fly_for(&mut p, 30.0, |pl| {
            lo = lo.min(pl.pos.z);
            hi = hi.max(pl.pos.z);
            Stick { throttle: thr, ..Default::default() }
        });
        assert!(lo > 980.0 && hi < 1020.0, "altitude {lo:.1}..{hi:.1}");
        assert!((p.speed() - v).abs() < 5.0, "speed {:.1}", p.speed() * 3.6);
        assert!(p.bank().abs() < deg(1.0));
    }

    /// Level flight held by the assistant (aim = horizon ahead).
    fn level_aim(p: &Plane) -> Vec3 {
        heading_dir(p.heading())
    }

    #[test]
    fn top_speed_at_sea_level() {
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 100.0), 0.0, kmh(450.0));
        let a = path_assist();
        fly_for(&mut p, 150.0, |pl| a.fly(pl, level_aim(pl), 1.0, false).stick);
        let top = p.speed() * 3.6;
        assert!((540.0..=620.0).contains(&top), "top speed {top:.0} km/h");
        assert!((p.pos.z - 100.0).abs() < 30.0, "altitude {}", p.pos.z);
        // WEP is faster
        let mut w = p.clone();
        fly_for(&mut w, 15.0, |pl| a.fly(pl, level_aim(pl), 1.0, true).stick);
        assert!(!w.overheated);
        assert!(w.speed() > p.speed() + 1.5, "WEP {:.1} vs {:.1} km/h", w.speed() * 3.6, p.speed() * 3.6);
    }

    #[test]
    fn stall_below_about_150_kmh() {
        let vs = FIGHTER.stall_speed(0.0) * 3.6;
        assert!((140.0..=160.0).contains(&vs), "stall speed {vs:.0}");
        // idle, try to hold the altitude: the speed bleeds off until the wing stalls
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1500.0), 0.0, kmh(260.0));
        let a = Assistant { stall_margin: -deg(10.0), ..path_assist() };
        let mut stalled_at = None;
        fly_for(&mut p, 60.0, |pl| {
            if pl.stalled && stalled_at.is_none() {
                stalled_at = Some((pl.speed() * 3.6, pl.load));
            }
            let mut s = a.fly(pl, level_aim(pl), 0.0, false).stick;
            if stalled_at.is_none() {
                s.pitch = s.pitch.max(0.0);
            }
            s
        });
        let (v, load) = stalled_at.expect("never stalled");
        assert!((125.0..=170.0).contains(&v), "stalled at {v:.0} km/h");
        // above the stall the wing could carry the weight; after it, lift collapses
        let mut s = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1500.0), 0.0, kmh(140.0));
        s.att = Quat::from_euler(0.0, deg(22.0), 0.0);
        let (_, alpha, _, n, stalled) = s.acceleration();
        assert!(stalled && alpha > deg(16.0) && n < 0.75, "alpha {} n {n}", alpha.to_degrees());
        let _ = load;
        // sinks while stalled
        assert!(p.vel.z < 0.0 || p.pos.z < 1500.0);
    }

    #[test]
    fn assistant_banks_into_a_coordinated_turn() {
        let v0 = kmh(400.0);
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1500.0), 0.0, v0);
        let a = path_assist();
        let aim = heading_dir(deg(-90.0)); // 90 degrees to the right
        let mut max_bank: f64 = 0.0;
        let mut samples = Vec::new();
        let n = (20.0 / DT) as usize;
        let mut prev_vel = p.vel;
        for i in 0..n {
            let s = a.fly(&p, aim, 1.0, false).stick;
            p.step(&s, DT);
            max_bank = max_bank.max(p.bank());
            // horizontal turn radius from the horizontal acceleration
            let acc = (p.vel - prev_vel) * (1.0 / DT);
            prev_vel = p.vel;
            let vh = Vec3::new(p.vel.x, p.vel.y, 0.0);
            let ah = perp(Vec3::new(acc.x, acc.y, 0.0), vh.normalized());
            let hdg_err = angle_between(vh, aim);
            if i > 60 && hdg_err > deg(25.0) && p.bank() > deg(30.0) {
                let r_meas = vh.norm2() / ah.norm();
                let r_formula = p.vel.norm2() / (G * p.bank().tan());
                samples.push((r_meas, r_formula));
            }
            if hdg_err < deg(1.0) && i > 200 {
                break;
            }
        }
        assert!(max_bank > deg(45.0), "max bank {:.1}", max_bank.to_degrees());
        assert!(samples.len() > 50, "too few turn samples: {}", samples.len());
        let rm: f64 = samples.iter().map(|s| s.0).sum::<f64>() / samples.len() as f64;
        let rf: f64 = samples.iter().map(|s| s.1).sum::<f64>() / samples.len() as f64;
        assert!((rm - rf).abs() / rf < 0.15, "radius measured {rm:.0} m vs v²/(g tanφ) {rf:.0} m");
        // the turn completes and the wings come level again
        fly_for(&mut p, 6.0, |pl| a.fly(pl, aim, 1.0, false).stick);
        assert!(angle_between(heading_dir(p.heading()), aim) < deg(3.0), "heading {}", p.heading().to_degrees());
        assert!(p.bank().abs() < deg(8.0), "bank {}", p.bank().to_degrees());
        assert!((p.pos.z - 1500.0).abs() < 150.0, "altitude {}", p.pos.z);
    }

    #[test]
    fn turn_radius_at_400_kmh_60_deg() {
        // steady 60 degree bank at 400 km/h: R = v²/(g tan 60°) ≈ 726 m
        let v = kmh(400.0);
        let r = v * v / (G * deg(60.0).tan());
        assert!((r - 726.0).abs() < 5.0);
    }

    #[test]
    fn dive_accelerates() {
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 3000.0), 0.0, kmh(400.0));
        let a = path_assist();
        let v0 = p.speed();
        fly_for(&mut p, 12.0, |pl| a.fly(pl, dir_from(0.0, deg(-45.0)), 1.0, false).stick);
        assert!(p.pitch() < deg(-30.0), "pitch {}", p.pitch().to_degrees());
        assert!(p.speed() > v0 + 50.0, "dive speed {:.0} km/h", p.speed() * 3.6);
        assert!(p.speed() * 3.6 > 620.0, "faster than level top speed: {:.0}", p.speed() * 3.6);
    }

    #[test]
    fn engine_overheats_with_wep() {
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1000.0), 0.0, kmh(450.0));
        let a = path_assist();
        let mut hot = false;
        fly_for(&mut p, 120.0, |pl| {
            hot |= pl.overheated;
            a.fly(pl, level_aim(pl), 1.0, true).stick
        });
        assert!(hot, "temp {}", p.engine_temp);
    }

    #[test]
    fn control_surfaces_follow_the_stick() {
        let mut p = Plane::new(FIGHTER, Vec3::new(0.0, 0.0, 1000.0), 0.0, kmh(400.0));
        fly_for(&mut p, 0.5, |_| Stick { roll: 1.0, pitch: -0.5, yaw: 0.3, throttle: 0.8, wep: false });
        assert!(p.aileron > 0.95 && p.elevator < -0.45 && p.rudder > 0.28);
        assert!(p.bank() > deg(40.0), "rolled right: {}", p.bank().to_degrees());
        assert!(p.rates.x > deg(150.0), "roll rate {}", p.rates.x.to_degrees());
    }

    #[test]
    fn low_speed_controls_are_soft() {
        let fast = FIGHTER.authority(0.5 * RHO0 * kmh(450.0).powi(2));
        let slow = FIGHTER.authority(0.5 * RHO0 * kmh(180.0).powi(2));
        assert_eq!(fast, 1.0);
        assert!(slow < 0.3);
    }
}
