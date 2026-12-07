//! Fixed-wing flight dynamics.
//!
//! Ported from `src/sim/flight/physics.ts`.
//!
//! A force-and-moment model, not a scripted arcade approximation: thrust,
//! lift, drag and side force are integrated into a velocity, and aerodynamic
//! moments are integrated into a body-frame angular velocity through the
//! aircraft's inertia. Everything a pilot expects falls out of that —
//! inertia, stall, mushy controls at low airspeed, weathervaning, banking to
//! turn, and losing altitude when slow.
//!
//! [`step_flight_dynamics`] is also the door every aircraft in the simulator
//! comes through, wing or not: an airframe carrying a
//! [`RotorConfig`](crate::flight::config::RotorConfig) is handed to
//! [`crate::flight::multirotor`] here rather than at every call site, so the
//! engine, the missions and the AI step a quadcopter without knowing they
//! are. The performance figures below do the same — a stall speed, a top
//! speed and a cruise endurance all mean something for a multirotor, they
//! are simply worked out differently.
//!
//! Runs entirely in the local ENU frame in metres. It has no knowledge of
//! Cesium, React, or where the aircraft is on Earth beyond an altitude used
//! for air density.
//!
//! The caller must drive this at a small fixed timestep
//! ([`PHYSICS_TIMESTEP`]): the pitch damping derivative is stiff enough that
//! a variable frame-length step would go unstable in a fast dive.

use crate::flight::atmosphere::air_density;
use crate::flight::config::{AircraftConfig, GRAVITY};
use crate::flight::multirotor::{
    rotor_cruise_endurance, rotor_cruise_speed, rotor_level_throttle, rotor_max_level_speed,
    rotor_trim, step_rotor_dynamics,
};
use crate::flight::powerplant::{
    electrical_power, fuel_burn, nominal_voltage, BatterySpec, MotorSpec, AVIONICS_AMPS,
};
use crate::flight::state::AircraftState;
use crate::input::FlightInput;
use crate::math::quat::{
    angular_velocity_from_commands, forward_axis, integrate_angular_velocity, right_axis,
    rotate_vector_inverse,
};
use crate::math::scalar::{clamp, clamp_unit, move_toward};
use crate::math::vec3::{add_scaled, Vec3};

/// Physics runs at a fixed 240 Hz regardless of render rate.
pub const PHYSICS_TIMESTEP: f64 = 1.0 / 240.0;

/// What the flight model needs from the world beyond the aircraft itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightEnvironment {
    /// Wind velocity in local ENU m/s. Airspeed is measured relative to this.
    pub wind: Vec3,
    /// Ellipsoidal height of the ENU frame origin, for air density.
    pub origin_height: f64,
}

/// Residual airframe damping so a dead-stick tumble eventually settles.
const RESIDUAL_ANGULAR_DAMPING: f64 = 0.35;

/// The airspeed below which the wing cannot hold level flight.
///
/// Derived from the same coefficients the flight model uses, so it stays
/// correct if the airframe is retuned. The AI leans on it constantly: an
/// autopilot that does not know where the stall is will fly straight into
/// one.
pub fn stall_speed(config: &AircraftConfig, density: f64, lift_factor: f64) -> f64 {
    // A multirotor has no wing to stall. Zero rather than an exception: every
    // caller of this is asking "how slowly may I fly", and for a quadcopter
    // the honest answer is "stopped".
    if config.rotor.is_some() {
        return 0.0;
    }
    let cl_max = (config.cl0 + config.cl_alpha * config.stall_angle) * lift_factor;
    ((2.0 * config.mass * GRAVITY) / (density * config.wing_area * cl_max)).sqrt()
}

/// Drag in steady level flight at a given airspeed, newtons.
///
/// At a constant height the wing has to make exactly the aircraft's weight,
/// so the lift coefficient is fixed by the speed and everything else follows
/// from the same polar the flight model integrates.
fn level_drag(config: &AircraftConfig, speed: f64, density: f64, lift_factor: f64) -> f64 {
    // A multirotor holds height by leaning, not by making lift, so what it is
    // dragging against comes out of its own trim rather than out of a polar.
    if config.rotor.is_some() {
        return rotor_trim(config, speed, density).drag;
    }
    let dynamic_pressure = 0.5 * density * speed * speed;
    let q_s = dynamic_pressure * config.wing_area;
    if q_s < 1e-6 {
        return 0.0;
    }
    let cl = (config.mass * GRAVITY) / q_s / lift_factor.max(1e-3);
    q_s * (config.cd0 + config.induced_drag_factor * cl * cl)
}

/// Full-throttle thrust at a given airspeed, newtons.
fn full_thrust(config: &AircraftConfig, speed: f64, thrust_factor: f64) -> f64 {
    config.max_thrust
        * clamp(1.0 - speed.max(0.0) / config.prop_pitch_speed, 0.0, 1.0)
        * thrust_factor
}

/// Thrust the aircraft is still making with the throttle shut, newtons.
///
/// Nothing at all on anything electric — a stopped propeller pushes nothing —
/// and on an aeroplane with an engine it is what the engine makes at its
/// idle. It falls away with speed far sooner than full throttle does: an
/// idling propeller is turning at a quarter of its peaking rpm, so `idle
/// thrust` is the square of that same ratio.
pub fn idle_thrust(config: &AircraftConfig, speed: f64, thrust_factor: f64) -> f64 {
    let share = config.idle_thrust.unwrap_or(0.0);
    if share <= 0.0 {
        return 0.0;
    }
    let idle_pitch_speed = config.prop_pitch_speed * share.sqrt();
    if idle_pitch_speed <= 1e-6 {
        return 0.0;
    }
    config.max_thrust
        * share
        * clamp(1.0 - speed.max(0.0) / idle_pitch_speed, 0.0, 1.0)
        * thrust_factor
}

/// Thrust at a throttle setting and an airspeed, newtons.
///
/// A straight line between the two ends of the lever, which is what a
/// throttle is: shut is the idle and open is everything the propeller has.
pub fn throttle_thrust(
    config: &AircraftConfig,
    throttle: f64,
    speed: f64,
    thrust_factor: f64,
) -> f64 {
    let idle = idle_thrust(config, speed, thrust_factor);
    let full = full_thrust(config, speed, thrust_factor);
    idle + clamp(throttle, 0.0, 1.0) * (full - idle)
}

/// Fastest the airframe holds in level flight at full throttle, m/s.
///
/// Thrust decays toward the propeller's pitch speed while drag climbs with
/// the square of airspeed, so the two cross at exactly one speed and that
/// crossing *is* the top speed. Bisected over `[stall, propPitchSpeed]`,
/// which is guaranteed to bracket it.
pub fn max_level_speed(
    config: &AircraftConfig,
    density: f64,
    thrust_factor: f64,
    lift_factor: f64,
) -> f64 {
    if config.rotor.is_some() {
        return rotor_max_level_speed(config, density, thrust_factor);
    }
    let mut low = stall_speed(config, density, lift_factor);
    let mut high = config.prop_pitch_speed;
    if full_thrust(config, low, thrust_factor) <= level_drag(config, low, density, lift_factor) {
        // Cannot even hold the stall speed: there is no level flight to speak
        // of.
        return low;
    }
    for _ in 0..48 {
        let mid = (low + high) / 2.0;
        let excess =
            full_thrust(config, mid, thrust_factor) - level_drag(config, mid, density, lift_factor);
        if excess > 0.0 {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) / 2.0
}

/// The speed a wing is actually flown at between the places it is going.
///
/// Not the fastest it will go: a wing held at full throttle is a wing being
/// flown for ten minutes. A little under the top speed is where a pilot
/// leaves it, and it is the honest speed to quote an endurance at.
pub const CRUISE_FRACTION: f64 = 0.85;

/// Cruising airspeed, m/s.
pub fn cruise_speed(config: &AircraftConfig, density: f64) -> f64 {
    if config.rotor.is_some() {
        return rotor_cruise_speed(config, density);
    }
    max_level_speed(config, density, 1.0, 1.0) * CRUISE_FRACTION
}

/// How long a pack holds a steady cruise, seconds.
///
/// The whole chain in one line: the airframe's own polar says what it costs
/// to stay up at that speed, the propeller says what that thrust costs in
/// watts, and the pack says how many of those watt-hours it is carrying.
pub fn cruise_endurance(
    config: &AircraftConfig,
    motor: &MotorSpec,
    battery: &BatterySpec,
    density: f64,
) -> f64 {
    if config.rotor.is_some() {
        return rotor_cruise_endurance(config, motor, battery, density);
    }
    let speed = cruise_speed(config, density);
    let drag = level_drag(config, speed, density, 1.0);
    // Same chain, different currency: an engine's cruise is measured in
    // litres an hour against what is in the tank rather than in amps against
    // what is in the pack, and the aerodynamics either side of it are
    // identical.
    if let Some(fuel) = battery.fuel {
        let burn = fuel_burn(motor, drag, speed, density);
        if burn <= 1e-6 {
            return f64::INFINITY;
        }
        return (fuel.litres / burn) * 3600.0;
    }
    let volts = nominal_voltage(battery);
    let amps = electrical_power(motor, drag, speed, density) / volts + AVIONICS_AMPS;
    if amps <= 1e-6 {
        return f64::INFINITY;
    }
    (battery.capacity_mah / 1000.0 / amps) * 3600.0
}

/// Throttle that holds a given airspeed in steady level flight, 0..1.
///
/// The inverse of [`max_level_speed`] at a single point, and what lets a
/// pilot be given a speed limit rather than a throttle limit. Returns 1 for
/// a speed the airframe cannot sustain.
pub fn level_throttle(
    config: &AircraftConfig,
    speed: f64,
    density: f64,
    thrust_factor: f64,
    lift_factor: f64,
) -> f64 {
    if config.rotor.is_some() {
        return rotor_level_throttle(config, speed, density, thrust_factor);
    }
    let available = full_thrust(config, speed, thrust_factor);
    if available <= 1e-6 {
        return 1.0;
    }
    let needed = level_drag(config, speed, density, lift_factor);
    // An aeroplane that is already making thrust with the stick shut needs
    // less of the lever to hold a speed than one starting from nothing, so
    // the lever is inverted from the idle rather than from zero.
    let idle = idle_thrust(config, speed, thrust_factor);
    if needed <= idle {
        return 0.0;
    }
    clamp((needed - idle) / (available - idle), 0.0, 1.0)
}

/// Lift coefficient across the full angle-of-attack range.
///
/// Below the stall it is the usual linear curve. Past it the wing blends into
/// flat-plate behaviour, so pulling too hard costs lift instead of granting
/// unlimited turn rate.
pub fn lift_coefficient(config: &AircraftConfig, alpha: f64) -> f64 {
    let magnitude = alpha.abs();
    let linear = config.cl0 + config.cl_alpha * alpha;
    if magnitude <= config.stall_angle {
        return linear;
    }

    let blend = clamp(
        (magnitude - config.stall_angle) / config.stall_blend,
        0.0,
        1.0,
    );
    let sign = if alpha >= 0.0 { 1.0 } else { -1.0 };
    let peak = config.cl0 * sign + config.cl_alpha * config.stall_angle * sign;
    let flat_plate = 2.0 * alpha.sin() * alpha.cos();
    peak + (flat_plate - peak) * blend
}

/// Drag coefficient, including the separation drag that appears past the
/// stall.
pub fn drag_coefficient(config: &AircraftConfig, alpha: f64, cl: f64) -> f64 {
    let magnitude = alpha.abs();
    let parasitic = config.cd0 + config.induced_drag_factor * cl * cl;
    if magnitude <= config.stall_angle {
        return parasitic;
    }

    let blend = clamp(
        (magnitude - config.stall_angle) / config.stall_blend,
        0.0,
        1.0,
    );
    let separated = 2.0 * alpha.sin() * alpha.sin();
    parasitic + separated * blend
}

/// Full elevon travel, radians. About 22 degrees, as the servos are set.
const ELEVON_MAX_DEFLECTION: f64 = 0.384;
/// Full travel in a fifth of a second, which is a fast digital servo.
const ELEVON_SERVO_RATE: f64 = 5.0;

/// Advance one aircraft by exactly `dt` seconds.
///
/// `dt` should be [`PHYSICS_TIMESTEP`]; the engine handles accumulating real
/// time into whole steps.
pub fn step_flight_dynamics(
    state: &mut AircraftState,
    input: &FlightInput,
    environment: &FlightEnvironment,
    dt: f64,
) {
    // An airframe with rotors on it is flown by a different set of equations
    // entirely. Dispatching here rather than at every call site is what lets
    // the engine, the missions and the AI step a quadcopter without knowing
    // they are.
    if state.config.rotor.is_some() {
        step_rotor_dynamics(state, input, environment, dt);
        return;
    }
    let config = state.config;
    let damage = state.damage;
    // An aircraft on its belly is still an aircraft: the motor answers the
    // throttle and the elevons still move, which is what makes a take-off
    // roll fall out of the same model as a landing. Only a wreck stops
    // flying.
    let airworthy = state.status.is_airworthy();

    // --- Motor spool ---------------------------------------------------------
    state.throttle_command = clamp(input.throttle, 0.0, 1.0);
    let target = if airworthy {
        state.throttle_command
    } else {
        0.0
    };
    let spool = 1.0 - (-dt / config.throttle_lag.max(1e-3)).exp();
    state.throttle += (target - state.throttle) * spool;

    let altitude = environment.origin_height + state.position.z;
    let rho = air_density(altitude);

    // --- Air-relative velocity ----------------------------------------------
    // Aerodynamics only ever sees this; ground velocity carries the wind,
    // which is exactly why airspeed and ground speed diverge when it is
    // blowing.
    let air_velocity = state.velocity - environment.wind;
    let airspeed = air_velocity.length();
    state.airspeed = airspeed;
    state.ground_speed = state.velocity.length();

    let forward = forward_axis(state.orientation);
    let right = right_axis(state.orientation);

    let mut force = Vec3::new(0.0, 0.0, -config.mass * GRAVITY);

    let mut alpha = 0.0;
    let mut beta = 0.0;
    let mut lift = 0.0;
    // Air arriving down the propeller's axis, m/s. Zero at rest.
    let mut inflow = 0.0;
    let mut moment_body = Vec3::ZERO;

    if airspeed > 0.25 {
        let air_dir = air_velocity / airspeed;

        // Air velocity in body axes: (forward, left, up).
        let body_air = rotate_vector_inverse(state.orientation, air_velocity);
        let vf = body_air.x;
        let vl = body_air.y;
        let vu = body_air.z;

        // Positive alpha = airflow arriving from below the wing.
        alpha = (-vu).atan2(if vf.abs() < 1e-3 { 1e-3 } else { vf });
        // Positive beta = the aircraft is slipping toward its right wing.
        beta = (-vl).atan2(vf.hypot(vu).max(1e-3));

        // Flying backwards through a tumble would otherwise invert the model.
        if vf < 0.0 {
            alpha = alpha.signum() * (std::f64::consts::PI - alpha.abs());
        }

        let dynamic_pressure = 0.5 * rho * airspeed * airspeed;
        let q_s = dynamic_pressure * config.wing_area;

        // Damage is applied to the coefficients rather than to the forces, so
        // a torn wing changes the shape of the whole envelope — the stall
        // speed, the best glide and the top speed all move together, as they
        // would.
        let cl = lift_coefficient(&config, alpha) * damage.lift_factor;
        let cd = drag_coefficient(&config, alpha, cl) * damage.drag_factor;
        let cy = config.cy_beta * beta;

        // Lift acts perpendicular to the relative wind, in the aircraft's own
        // vertical plane: right x airflow points "up" for the airframe.
        let lift_dir_raw = right.cross(air_dir);
        let lift_dir_length = lift_dir_raw.length();
        if lift_dir_length > 1e-6 {
            let lift_dir = lift_dir_raw / lift_dir_length;
            lift = q_s * cl;
            force = add_scaled(force, lift_dir, lift);
        }

        force = add_scaled(force, air_dir, -q_s * cd);
        force = add_scaled(force, right, q_s * cy);

        // --- Aerodynamic moments ----------------------------------------------
        // Stability and damping are physics: they act on anything moving
        // through the air, a wreck included, which is what makes a disabled
        // airframe drop its nose and go down instead of parachuting flat.
        // What a wreck no longer has is a pilot, and that is what `authority`
        // takes away.
        let authority = if airworthy { 1.0 } else { 0.0 };

        // Rates in the pilot-facing sense: roll right, pitch up, yaw right.
        let roll_rate = state.angular_velocity.x;
        let pitch_rate = -state.angular_velocity.y;
        let yaw_rate = -state.angular_velocity.z;

        let half_span_over_v = config.wing_span / (2.0 * airspeed.max(1.0));
        let half_chord_over_v = config.chord / (2.0 * airspeed.max(1.0));
        let p_hat = roll_rate * half_span_over_v;
        let q_hat = pitch_rate * half_chord_over_v;
        let r_hat = yaw_rate * half_span_over_v;

        // Only as much of each command as still reaches the air. A wing with
        // half an elevon left answers half as far, and the pilot finds that
        // out by running out of stick rather than by being told.
        let roll_cmd = clamp_unit(input.roll) * damage.roll_authority * authority;
        let pitch_cmd = clamp_unit(input.pitch) * damage.pitch_authority * authority;
        let yaw_cmd = clamp_unit(input.yaw) * damage.yaw_authority * authority;

        let cl_moment = config.cl_aileron * roll_cmd
            + config.cl_p * p_hat
            + config.cl_beta * beta
            // An airframe that is no longer symmetric drops a wing on its own.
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

        let roll_moment = q_s * config.wing_span * cl_moment;
        let pitch_moment = q_s * config.chord * cm_moment;
        let yaw_moment = q_s * config.wing_span * cn_moment;

        moment_body = angular_velocity_from_commands(roll_moment, pitch_moment, yaw_moment);

        inflow = vf.max(0.0);
    }

    // --- Thrust --------------------------------------------------------------
    // Thrust decays toward the propeller's pitch speed, which is what bounds
    // level-flight top speed without inventing extra drag. It is applied
    // outside the airspeed test above because a propeller standing still is a
    // propeller at its most effective, not its least: static thrust is the
    // whole of what accelerates an aircraft down a take-off roll.
    //
    // What the pack is worth right now. An aircraft flown without a simulated
    // battery is on the thrust its configuration quotes and stays there; one
    // with a pack in it pulls a little harder off the charger, less as the
    // flight goes on, and nothing at all once the ESC has cut the motor.
    let pack_factor = state
        .powerplant
        .as_ref()
        .map_or(1.0, |plant| plant.thrust_factor);
    let thrust = throttle_thrust(
        &config,
        state.throttle,
        inflow,
        damage.thrust_factor * pack_factor,
    );
    force = add_scaled(force, forward, thrust);

    // The pack pays for the thrust that was actually made, at the speed the
    // air is arriving down the propeller: the same stick costs a fraction as
    // much in a dive as it does hanging off the propeller at walking pace.
    if let Some(plant) = state.powerplant.as_mut() {
        plant.step(thrust, inflow, rho, dt);
    }

    state.angle_of_attack = alpha;
    state.sideslip = beta;
    state.stalled = airworthy && alpha.abs() > config.stall_angle;
    state.load_factor = lift / (config.mass * GRAVITY);

    // --- Rigid-body rotation -------------------------------------------------
    // Euler's equations: I w' = M - w x (I w). The gyroscopic term is what
    // makes a hard rolling pull feel coupled rather than like three
    // independent axes.
    let mut omega = state.angular_velocity;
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

    omega += omega_dot * dt;
    omega *= (-RESIDUAL_ANGULAR_DAMPING * dt).exp();
    state.orientation = integrate_angular_velocity(state.orientation, omega, dt);
    state.angular_velocity = omega;

    // --- Linear motion -------------------------------------------------------
    state.velocity += (force / config.mass) * dt;
    state.position += state.velocity * dt;

    // --- Propeller -----------------------------------------------------------
    // Purely cosmetic: drives the rendered prop disc.
    state.prop_angle =
        (state.prop_angle + state.throttle * 260.0 * dt + if airworthy { 4.0 * dt } else { 0.0 })
            % (std::f64::consts::PI * 2.0);

    // --- Control surfaces ----------------------------------------------------
    // Also cosmetic. One surface per side does both jobs on a flying wing:
    // together for pitch, apart for roll. Positive is trailing edge up, which
    // is what commands nose up, so a right roll raises the right surface.
    let pitch_deflection = if airworthy {
        clamp_unit(input.pitch) * damage.pitch_authority
    } else {
        0.0
    };
    let roll_deflection = if airworthy {
        clamp_unit(input.roll) * damage.roll_authority
    } else {
        0.0
    };
    let travel = ELEVON_MAX_DEFLECTION * dt * ELEVON_SERVO_RATE;
    state.elevon_left = move_toward(
        state.elevon_left,
        clamp(
            (pitch_deflection - roll_deflection) * ELEVON_MAX_DEFLECTION,
            -ELEVON_MAX_DEFLECTION,
            ELEVON_MAX_DEFLECTION,
        ),
        travel,
    );
    state.elevon_right = move_toward(
        state.elevon_right,
        clamp(
            (pitch_deflection + roll_deflection) * ELEVON_MAX_DEFLECTION,
            -ELEVON_MAX_DEFLECTION,
            ELEVON_MAX_DEFLECTION,
        ),
        travel,
    );

    if !crate::math::vec3::is_finite(state.position)
        || !crate::math::vec3::is_finite(state.velocity)
    {
        // A NaN would silently freeze the aircraft; fail loudly instead.
        panic!(
            "Flight dynamics diverged for aircraft \"{}\" — check the timestep",
            state.id
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::atmosphere::SEA_LEVEL_DENSITY;
    use crate::flight::config::PLAYER_WING;
    use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};
    use crate::math::quat::to_heading_pitch_roll;
    use crate::math::vec3::is_finite;

    /// Still air, mission origin 500 m above the ellipsoid.
    const CALM: FlightEnvironment = FlightEnvironment {
        wind: Vec3::ZERO,
        origin_height: 500.0,
    };

    fn spawn(airspeed: f64, throttle: f64) -> AircraftState {
        create_aircraft_state(&AircraftSpawn {
            id: "test".to_string(),
            role: AircraftRole::Player,
            config: PLAYER_WING,
            position: Vec3::new(0.0, 0.0, 300.0),
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed,
            throttle,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        })
    }

    fn fly(
        state: &mut AircraftState,
        input: &FlightInput,
        seconds: f64,
        environment: &FlightEnvironment,
    ) {
        let steps = (seconds / PHYSICS_TIMESTEP).round() as usize;
        for _ in 0..steps {
            step_flight_dynamics(state, input, environment, PHYSICS_TIMESTEP);
        }
    }

    fn neutral(throttle: f64) -> FlightInput {
        FlightInput {
            pitch: 0.0,
            roll: 0.0,
            yaw: 0.0,
            throttle,
        }
    }

    /// A minimal altitude-hold autopilot. Doubles as a check that the airframe
    /// is controllable by a feedback loop, which is exactly what the enemy AI
    /// will do.
    fn hold_altitude(state: &AircraftState, target_altitude: f64, throttle: f64) -> FlightInput {
        let altitude_error = target_altitude - state.position.z;
        let desired_climb = (altitude_error * 0.35).clamp(-6.0, 6.0);
        let climb_error = desired_climb - state.velocity.z;
        FlightInput {
            pitch: (climb_error * 0.25).clamp(-1.0, 1.0),
            roll: 0.0,
            yaw: 0.0,
            throttle,
        }
    }

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    fn assert_between(value: f64, min: f64, max: f64, what: &str) {
        assert!((min..=max).contains(&value), "{what}: {value}");
    }

    #[test]
    fn trimmed_flight() {
        let mut state = spawn(24.0, 0.7);
        let start = state.position.z;
        fly(&mut state, &neutral(0.7), 30.0, &CALM);

        assert!(
            state.position.z.is_finite(),
            "altitude stays finite over 30 s"
        );
        assert_between(
            state.position.z - start,
            -120.0,
            120.0,
            "hands-off cruise holds altitude within 120 m over 30 s",
        );
        assert_between(
            state.airspeed,
            16.0,
            30.0,
            "cruise airspeed settles in a sane band",
        );
        let angles = to_heading_pitch_roll(state.orientation);
        assert_between(
            angles.roll_deg.abs(),
            0.0,
            5.0,
            "wings stay level hands-off",
        );
        let heading_error = ((angles.heading_deg + 180.0) % 360.0 - 180.0).abs();
        assert_between(heading_error, 0.0, 8.0, "heading holds hands-off");
        assert!(!state.stalled, "trimmed cruise is not stalled");
    }

    #[test]
    fn throttle_and_top_speed() {
        // Level-flight top speed needs an altitude hold: hands-off, surplus
        // thrust goes into a climb instead of speed, which is correct but
        // untestable.
        let mut fast = spawn(24.0, 1.0);
        let target = fast.position.z;
        let steps = (90.0 / PHYSICS_TIMESTEP).round() as usize;
        for _ in 0..steps {
            let input = hold_altitude(&fast, target, 1.0);
            step_flight_dynamics(&mut fast, &input, &CALM, PHYSICS_TIMESTEP);
        }
        assert_close(
            fast.position.z,
            target,
            40.0,
            "altitude hold keeps the aircraft level",
        );
        assert_between(
            fast.airspeed,
            24.0,
            32.0,
            &format!(
                "full-throttle level top speed is 86-115 km/h ({:.1} km/h)",
                fast.airspeed * 3.6
            ),
        );

        // The AI's speed limits are fractions of a figure solved analytically
        // from the same coefficients rather than flown, so the two have to
        // agree: a solve that drifts from the integrator would hold every
        // contact to a fraction of the wrong number, and nothing else would
        // notice.
        let solved = max_level_speed(&PLAYER_WING, SEA_LEVEL_DENSITY, 1.0, 1.0);
        assert_close(
            solved,
            fast.airspeed,
            1.5,
            &format!(
                "the solved top speed matches the flown one ({solved:.1} vs {:.1} m/s)",
                fast.airspeed
            ),
        );

        // And its inverse agrees with it at the one point they share.
        assert_close(
            level_throttle(&PLAYER_WING, solved, SEA_LEVEL_DENSITY, 1.0, 1.0),
            1.0,
            0.02,
            "and the throttle that holds it is all of it",
        );

        // Hands off, the pitch trim alone should settle near the design cruise.
        let mut trimmed = spawn(18.0, 0.7);
        fly(&mut trimmed, &neutral(0.7), 60.0, &CALM);
        assert_between(
            trimmed.airspeed,
            20.0,
            30.0,
            &format!(
                "hands-off trim speed is the design cruise ({:.1} km/h)",
                trimmed.airspeed * 3.6
            ),
        );

        // Engine off: a glider, not a falling object.
        let mut idle = spawn(22.0, 0.0);
        let start_altitude = idle.position.z;
        fly(&mut idle, &neutral(0.0), 20.0, &CALM);
        assert!(
            idle.position.z < start_altitude,
            "engine-off aircraft descends"
        );
        assert!(
            idle.airspeed > 8.0,
            "engine-off aircraft glides rather than falling out of the sky"
        );
    }

    #[test]
    fn stall_behaviour() {
        let mut state = spawn(22.0, 0.0);
        let hold_up = FlightInput {
            pitch: 1.0,
            roll: 0.0,
            yaw: 0.0,
            throttle: 0.0,
        };
        let mut stalled_at_some_point = false;
        let steps = (14.0 / PHYSICS_TIMESTEP).round() as usize;
        let mut peak_altitude = state.position.z;
        for _ in 0..steps {
            step_flight_dynamics(&mut state, &hold_up, &CALM, PHYSICS_TIMESTEP);
            if state.stalled {
                stalled_at_some_point = true;
            }
            peak_altitude = peak_altitude.max(state.position.z);
        }
        assert!(
            stalled_at_some_point,
            "holding full up elevator with no power stalls the wing"
        );
        assert!(
            state.position.z < peak_altitude - 20.0,
            "a stalled aircraft loses the altitude it zoomed for"
        );
        assert!(state.airspeed.is_finite(), "stall stays numerically stable");
    }

    #[test]
    fn control_response() {
        let mut state = spawn(22.0, 0.6);
        let roll_right = FlightInput {
            pitch: 0.0,
            roll: 1.0,
            yaw: 0.0,
            throttle: 0.6,
        };
        fly(&mut state, &roll_right, 0.6, &CALM);
        let roll_rate = state.angular_velocity.x * 180.0 / std::f64::consts::PI;
        assert_between(
            roll_rate,
            180.0,
            520.0,
            &format!("full aileron reaches {roll_rate:.0} deg/s roll rate"),
        );
        assert!(
            to_heading_pitch_roll(state.orientation).roll_deg > 30.0,
            "aircraft is banked to the right"
        );

        // Banked, hands off the elevator, the aircraft must turn rather than
        // fly straight.
        let mut turning = spawn(24.0, 0.7);
        fly(&mut turning, &roll_right_throttle(0.7), 0.45, &CALM);
        let heading_before = to_heading_pitch_roll(turning.orientation).heading_deg;
        fly(
            &mut turning,
            &FlightInput {
                pitch: 0.45,
                roll: 0.0,
                yaw: 0.0,
                throttle: 0.7,
            },
            4.0,
            &CALM,
        );
        let heading_after = to_heading_pitch_roll(turning.orientation).heading_deg;
        let turned = (heading_after - heading_before + 360.0) % 360.0;
        assert_between(
            turned,
            20.0,
            300.0,
            &format!("banked turn changes heading by {turned:.0} deg"),
        );

        // Pitch authority must fall away with airspeed.
        let mut slow = spawn(8.0, 0.0);
        let full_up = FlightInput {
            pitch: 1.0,
            roll: 0.0,
            yaw: 0.0,
            throttle: 0.0,
        };
        fly(&mut slow, &full_up, 0.4, &CALM);
        let slow_rate = slow.angular_velocity.y.abs();
        let mut fast_aircraft = spawn(30.0, 1.0);
        let full_up_power = FlightInput {
            pitch: 1.0,
            roll: 0.0,
            yaw: 0.0,
            throttle: 1.0,
        };
        fly(&mut fast_aircraft, &full_up_power, 0.4, &CALM);
        let fast_rate = fast_aircraft.angular_velocity.y.abs();
        assert!(slow_rate < fast_rate, "controls are mushier slow than fast");
    }

    fn roll_right_throttle(throttle: f64) -> FlightInput {
        FlightInput {
            pitch: 0.0,
            roll: 1.0,
            yaw: 0.0,
            throttle,
        }
    }

    #[test]
    fn load_factor_and_structure() {
        let mut state = spawn(28.0, 1.0);
        let pull = FlightInput {
            pitch: 1.0,
            roll: 0.0,
            yaw: 0.0,
            throttle: 1.0,
        };
        let mut peak: f64 = 0.0;
        let steps = (6.0 / PHYSICS_TIMESTEP).round() as usize;
        for _ in 0..steps {
            step_flight_dynamics(&mut state, &pull, &CALM, PHYSICS_TIMESTEP);
            peak = peak.max(state.load_factor);
        }
        assert_between(
            peak,
            2.0,
            9.0,
            &format!("hard pull-up peaks at {peak:.1} g"),
        );
    }

    #[test]
    fn wind_separates_airspeed_from_ground_speed() {
        let windy = FlightEnvironment {
            wind: Vec3::new(0.0, 10.0, 0.0),
            origin_height: 500.0,
        };
        let mut state = spawn(22.0, 0.6);
        // Fly north into a 10 m/s tailwind from the south.
        fly(&mut state, &neutral(0.6), 12.0, &windy);
        assert!(
            state.ground_speed > state.airspeed + 5.0,
            "tailwind makes ground speed exceed airspeed ({:.1} vs {:.1})",
            state.ground_speed,
            state.airspeed
        );
    }

    #[test]
    fn numerical_robustness() {
        let mut state = spawn(22.0, 1.0);
        // Thrash the controls for two minutes of simulated time.
        let steps = (120.0 / PHYSICS_TIMESTEP).round() as usize;
        for i in 0..steps {
            let t = i as f64 * PHYSICS_TIMESTEP;
            step_flight_dynamics(
                &mut state,
                &FlightInput {
                    pitch: (t * 3.1).sin(),
                    roll: (t * 1.7).sin(),
                    yaw: (t * 0.9).sin() * 0.5,
                    throttle: 0.5 + 0.5 * (t * 0.4).sin(),
                },
                &CALM,
                PHYSICS_TIMESTEP,
            );
        }
        assert!(
            is_finite(state.position),
            "position stays finite under 2 min of thrashing"
        );
        assert!(
            is_finite(state.velocity),
            "velocity stays finite under 2 min of thrashing"
        );
        assert_close(
            state.orientation.length(),
            1.0,
            1e-6,
            "attitude quaternion stays normalised",
        );
        assert!(
            state.angular_velocity.length() < 40.0,
            "angular rates stay bounded"
        );
    }
}
