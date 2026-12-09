//! Fixed-wing flight dynamics. Mirrors `stepFlightDynamics` in
//! `flight/physics.ts` for a wing without a simulated battery: thrust, lift,
//! drag and side force integrated into a velocity, aerodynamic moments through
//! the inertia into a body rate, Euler's equations with the gyroscopic term.
//!
//! Same order of operations as the TypeScript, so the two agree to rounding.
//! What is not here yet — the multirotor equations and the electric/fuel
//! powerplant — is the caller's to route elsewhere until it is ported.

use super::aero::{drag_coefficient, lift_coefficient, throttle_thrust};
use super::atmosphere::air_density;
use super::config::{AeroConfig, GRAVITY};
use crate::math::quat::angular_velocity_from_commands;
use crate::math::scalar::{clamp, clamp_unit, js_sign, move_towards};
use crate::math::{Quat, Vec3};

/// Physics runs at a fixed 240 Hz regardless of render rate.
pub const PHYSICS_TIMESTEP: f64 = 1.0 / 240.0;

const RESIDUAL_ANGULAR_DAMPING: f64 = 0.35;
const ELEVON_MAX_DEFLECTION: f64 = 0.384;
const ELEVON_SERVO_RATE: f64 = 5.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlightInput {
    /// -1 full nose down … +1 full nose up.
    pub pitch: f64,
    /// -1 full left … +1 full right.
    pub roll: f64,
    /// -1 full left … +1 full right.
    pub yaw: f64,
    /// 0 idle … 1 full power.
    pub throttle: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlightEnvironment {
    /// Wind in local ENU m/s.
    pub wind: Vec3,
    /// Ellipsoidal height of the ENU origin, for air density.
    pub origin_height: f64,
}

/// The factors damage applies to the aerodynamics. Mirrors `AircraftDamage`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Damage {
    pub lift_factor: f64,
    pub drag_factor: f64,
    pub thrust_factor: f64,
    pub roll_authority: f64,
    pub pitch_authority: f64,
    pub yaw_authority: f64,
    pub roll_bias: f64,
    pub yaw_bias: f64,
}

impl Default for Damage {
    fn default() -> Self {
        Damage {
            lift_factor: 1.0,
            drag_factor: 1.0,
            thrust_factor: 1.0,
            roll_authority: 1.0,
            pitch_authority: 1.0,
            yaw_authority: 1.0,
            roll_bias: 0.0,
            yaw_bias: 0.0,
        }
    }
}

/// What the flight model reads and writes of an `AircraftState`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixedWingState {
    pub position: Vec3,
    pub velocity: Vec3,
    pub orientation: Quat,
    pub angular_velocity: Vec3,
    pub throttle_command: f64,
    pub throttle: f64,
    /// Flying, sliding, landed or held: there is still a pilot.
    pub airworthy: bool,
    pub damage: Damage,
    /// Thrust factor of the simulated pack or tank; 1 without one.
    pub plant_thrust_factor: f64,
    pub airspeed: f64,
    pub ground_speed: f64,
    pub angle_of_attack: f64,
    pub sideslip: f64,
    pub load_factor: f64,
    pub stalled: bool,
    pub prop_angle: f64,
    pub elevon_left: f64,
    pub elevon_right: f64,
}

impl FixedWingState {
    /// Mirrors `createAircraftState`: trimmed forward flight along the nose.
    pub fn spawn(position: Vec3, heading_deg: f64, pitch_deg: f64, roll_deg: f64, airspeed: f64, throttle: f64) -> Self {
        let heading = (heading_deg * std::f64::consts::PI) / 180.0;
        let pitch = (pitch_deg * std::f64::consts::PI) / 180.0;
        FixedWingState {
            position,
            velocity: Vec3::new(
                heading.sin() * pitch.cos() * airspeed,
                heading.cos() * pitch.cos() * airspeed,
                pitch.sin() * airspeed,
            ),
            orientation: Quat::from_heading_pitch_roll(heading_deg, pitch_deg, roll_deg),
            angular_velocity: Vec3::ZERO,
            throttle_command: throttle,
            throttle,
            airworthy: true,
            damage: Damage::default(),
            plant_thrust_factor: 1.0,
            airspeed,
            ground_speed: airspeed,
            angle_of_attack: 0.0,
            sideslip: 0.0,
            load_factor: 1.0,
            stalled: false,
            prop_angle: 0.0,
            elevon_left: 0.0,
            elevon_right: 0.0,
        }
    }
}

/// The integration produced a non-finite position or velocity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diverged;

/// Advances one fixed wing by exactly `dt` seconds (normally
/// [`PHYSICS_TIMESTEP`]).
pub fn step_fixed_wing(
    state: &mut FixedWingState,
    config: &AeroConfig,
    input: &FlightInput,
    environment: &FlightEnvironment,
    dt: f64,
) -> Result<(), Diverged> {
    let damage = state.damage;
    let airworthy = state.airworthy;

    // --- Motor spool ---------------------------------------------------------
    state.throttle_command = clamp(input.throttle, 0.0, 1.0);
    let target = if airworthy { state.throttle_command } else { 0.0 };
    let spool = 1.0 - (-dt / config.throttle_lag.max(1e-3)).exp();
    state.throttle += (target - state.throttle) * spool;

    let altitude = environment.origin_height + state.position.z;
    let rho = air_density(altitude);

    // --- Air-relative velocity ----------------------------------------------
    let air_velocity = state.velocity - environment.wind;
    let airspeed = air_velocity.length();
    state.airspeed = airspeed;
    state.ground_speed = state.velocity.length();

    let forward = state.orientation.forward_axis();
    let right = state.orientation.right_axis();

    let mut force = Vec3::new(0.0, 0.0, -config.mass * GRAVITY);

    let mut alpha = 0.0;
    let mut beta = 0.0;
    let mut lift = 0.0;
    let mut inflow = 0.0;
    let moment_body;

    if airspeed > 0.25 {
        let air_dir = air_velocity * (1.0 / airspeed);

        let body_air = state.orientation.rotate_inverse(air_velocity);
        let (vf, vl, vu) = (body_air.x, body_air.y, body_air.z);

        alpha = (-vu).atan2(if vf.abs() < 1e-3 { 1e-3 } else { vf });
        let lateral = (vf * vf + vu * vu).sqrt();
        // `|| 1e-3`: zero and NaN both fall back.
        beta = (-vl).atan2(if lateral == 0.0 || lateral.is_nan() { 1e-3 } else { lateral });

        if vf < 0.0 {
            alpha = js_sign(alpha) * (std::f64::consts::PI - alpha.abs());
        }

        let dynamic_pressure = 0.5 * rho * airspeed * airspeed;
        let qs = dynamic_pressure * config.wing_area;

        let cl = lift_coefficient(config, alpha) * damage.lift_factor;
        let cd = drag_coefficient(config, alpha, cl) * damage.drag_factor;
        let cy = config.cy_beta * beta;

        let lift_dir = right.cross(air_dir);
        let lift_dir_length = lift_dir.length();
        if lift_dir_length > 1e-6 {
            let lift_dir = lift_dir * (1.0 / lift_dir_length);
            lift = qs * cl;
            force = force.add_scaled(lift_dir, lift);
        }

        force = force.add_scaled(air_dir, -qs * cd);
        force = force.add_scaled(right, qs * cy);

        // --- Aerodynamic moments ----------------------------------------------
        let authority = if airworthy { 1.0 } else { 0.0 };

        let roll_rate = state.angular_velocity.x;
        let pitch_rate = -state.angular_velocity.y;
        let yaw_rate = -state.angular_velocity.z;

        let half_span_over_v = config.wing_span / (2.0 * airspeed.max(1.0));
        let half_chord_over_v = config.chord / (2.0 * airspeed.max(1.0));
        let p_hat = roll_rate * half_span_over_v;
        let q_hat = pitch_rate * half_chord_over_v;
        let r_hat = yaw_rate * half_span_over_v;

        let roll_cmd = clamp_unit(input.roll) * damage.roll_authority * authority;
        let pitch_cmd = clamp_unit(input.pitch) * damage.pitch_authority * authority;
        let yaw_cmd = clamp_unit(input.yaw) * damage.yaw_authority * authority;

        let cl_moment = config.cl_aileron * roll_cmd
            + config.cl_p * p_hat
            + config.cl_beta * beta
            + damage.roll_bias;
        let cm_moment = config.cm0
            + config.cm_alpha * alpha
            + config.cm_q * q_hat
            + config.cm_elevator * pitch_cmd;
        let cn_moment = config.cn_beta * beta
            + config.cn_r * r_hat
            + config.cn_rudder * yaw_cmd
            + config.cn_aileron * roll_cmd
            + damage.yaw_bias;

        let roll_moment = qs * config.wing_span * cl_moment;
        let pitch_moment = qs * config.chord * cm_moment;
        let yaw_moment = qs * config.wing_span * cn_moment;

        moment_body = angular_velocity_from_commands(roll_moment, pitch_moment, yaw_moment);
        inflow = vf.max(0.0);
    } else {
        moment_body = Vec3::ZERO;
    }

    // --- Thrust --------------------------------------------------------------
    let thrust = throttle_thrust(
        config,
        state.throttle,
        inflow,
        damage.thrust_factor * state.plant_thrust_factor,
    );
    force = force.add_scaled(forward, thrust);

    state.angle_of_attack = alpha;
    state.sideslip = beta;
    state.stalled = airworthy && alpha.abs() > config.stall_angle;
    state.load_factor = lift / (config.mass * GRAVITY);

    // --- Rigid-body rotation -------------------------------------------------
    let omega = state.angular_velocity;
    let inertia_omega = Vec3::new(
        config.inertia_roll * omega.x,
        config.inertia_pitch * omega.y,
        config.inertia_yaw * omega.z,
    );
    let gyro = omega.cross(inertia_omega);
    let omega_dot = Vec3::new(
        (moment_body.x - gyro.x) / config.inertia_roll,
        (moment_body.y - gyro.y) / config.inertia_pitch,
        (moment_body.z - gyro.z) / config.inertia_yaw,
    );
    let omega = omega.add_scaled(omega_dot, dt);
    let residual = (-RESIDUAL_ANGULAR_DAMPING * dt).exp();
    let omega = omega * residual;
    state.angular_velocity = omega;
    state.orientation = state.orientation.integrate_angular_velocity(omega, dt);

    // --- Linear motion -------------------------------------------------------
    let term = force * (1.0 / config.mass);
    state.velocity = state.velocity.add_scaled(term, dt);
    state.position = state.position.add_scaled(state.velocity, dt);

    // --- Propeller and surfaces (cosmetic) -----------------------------------
    state.prop_angle = (state.prop_angle
        + state.throttle * 260.0 * dt
        + if airworthy { 4.0 * dt } else { 0.0 })
        % (std::f64::consts::PI * 2.0);

    let pitch_deflection = if airworthy { clamp_unit(input.pitch) * damage.pitch_authority } else { 0.0 };
    let roll_deflection = if airworthy { clamp_unit(input.roll) * damage.roll_authority } else { 0.0 };
    let travel = ELEVON_MAX_DEFLECTION * dt * ELEVON_SERVO_RATE;
    state.elevon_left = move_towards(
        state.elevon_left,
        clamp(
            (pitch_deflection - roll_deflection) * ELEVON_MAX_DEFLECTION,
            -ELEVON_MAX_DEFLECTION,
            ELEVON_MAX_DEFLECTION,
        ),
        travel,
    );
    state.elevon_right = move_towards(
        state.elevon_right,
        clamp(
            (pitch_deflection + roll_deflection) * ELEVON_MAX_DEFLECTION,
            -ELEVON_MAX_DEFLECTION,
            ELEVON_MAX_DEFLECTION,
        ),
        travel,
    );

    if !state.position.is_finite() || !state.velocity.is_finite() {
        return Err(Diverged);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::PLAYER_WING;

    const CALM: FlightEnvironment = FlightEnvironment { wind: Vec3::ZERO, origin_height: 500.0 };

    fn hold(state: &mut FixedWingState, input: FlightInput, seconds: f64) {
        let steps = (seconds / PHYSICS_TIMESTEP).round() as usize;
        for _ in 0..steps {
            step_fixed_wing(state, &PLAYER_WING, &input, &CALM, PHYSICS_TIMESTEP).unwrap();
        }
    }

    #[test]
    fn hands_off_it_keeps_flying() {
        let mut s = FixedWingState::spawn(Vec3::new(0.0, 0.0, 400.0), 0.0, 0.0, 0.0, 24.0, 0.6);
        hold(&mut s, FlightInput { throttle: 0.6, ..Default::default() }, 10.0);
        assert!(s.position.z > 300.0, "lost {} m", 400.0 - s.position.z);
        assert!(s.airspeed > 12.0 && s.airspeed < 40.0);
        assert!(s.position.y > 150.0, "flew north");
    }

    #[test]
    fn right_stick_banks_right_and_up_stick_climbs() {
        let mut s = FixedWingState::spawn(Vec3::new(0.0, 0.0, 400.0), 0.0, 0.0, 0.0, 24.0, 0.6);
        hold(&mut s, FlightInput { roll: 0.5, throttle: 0.6, ..Default::default() }, 0.5);
        assert!(s.orientation.to_heading_pitch_roll().roll_deg > 10.0);

        let mut c = FixedWingState::spawn(Vec3::new(0.0, 0.0, 400.0), 0.0, 0.0, 0.0, 24.0, 0.8);
        hold(&mut c, FlightInput { pitch: 0.4, throttle: 0.8, ..Default::default() }, 1.0);
        assert!(c.orientation.to_heading_pitch_roll().pitch_deg > 5.0);
    }

    #[test]
    fn a_wreck_has_no_motor() {
        let mut s = FixedWingState::spawn(Vec3::new(0.0, 0.0, 400.0), 0.0, 0.0, 0.0, 24.0, 1.0);
        s.airworthy = false;
        hold(&mut s, FlightInput { throttle: 1.0, ..Default::default() }, 2.0);
        assert!(s.throttle < 0.01);
        assert!(!s.stalled);
    }
}
