//! Multirotor flight dynamics.
//!
//! Ported from `src/sim/flight/multirotor.ts`.
//!
//! The same kind of model as [`crate::flight::physics`] — forces and moments
//! integrated through a mass and an inertia — for an aircraft that works
//! nothing like a wing:
//!
//!   - **it hovers.** Thrust equals weight and the aircraft simply stays
//!     there, which no wing here can do, and which is why a quadcopter has no
//!     stall speed and no glide: cut the power and it is a falling object.
//!   - **it goes somewhere by leaning over.** The rotors tilt with the
//!     airframe, so the horizontal part of the thrust is what accelerates it
//!     and the vertical part is what is left to hold it up.
//!   - **it is stopped by its own shape.** No polar, only bluff-body drag,
//!     and at speed the aircraft is leaning so far over that the air arrives
//!     on its belly rather than its nose.
//!   - **it is controlled by thrust, not by air.** Roll, pitch and yaw are
//!     differential rotor thrust, so authority follows the pack and the
//!     throttle rather than the airspeed — exactly as controllable hovering
//!     as at 130 km/h, and completely uncontrollable with a flat pack.
//!   - **and with nothing left it tumbles.** The drag couple of a few
//!     millimetres of build error is absorbed by four turning discs while
//!     the rotors carry the aircraft; let the thrust go and a dead
//!     quadcopter rolls off and goes over.
//!
//! A body built along the rotor axis with fins on the tail is flown by these
//! same equations, but two numbers change what comes out: it weathervanes
//! (the drag couple is a tail on a six-centimetre arm, and nearly all of it
//! reaches the airframe), and the pilot is not looking down its roll axis
//! (the [`RotorConfig::stick_mix_deg`] rotation lives in the flight
//! controller, not here).
//!
//! Runs in the same local ENU frame, at the same fixed timestep, and shares
//! the powerplant, the pack and the damage model with the wings.

use crate::flight::config::{AircraftConfig, RotorConfig, GRAVITY};
use crate::flight::state::AircraftState;
use crate::input::FlightInput;
use crate::math::quat::{
    angular_velocity_from_commands, forward_axis, integrate_angular_velocity, left_axis,
    rotate_vector_inverse, up_axis,
};
use crate::math::scalar::{clamp, clamp_unit};
use crate::math::vec3::Vec3;

use crate::flight::atmosphere::{air_density, SEA_LEVEL_DENSITY};
use crate::flight::powerplant::{
    electrical_power, nominal_voltage, BatterySpec, MotorSpec, AVIONICS_AMPS,
};

/// Residual airframe damping so a tumbling wreck eventually settles.
const RESIDUAL_ANGULAR_DAMPING: f64 = 0.35;

/// Couple four turning rotors hold out on their own, as a fraction of the
/// thrust they are making times the arm they are on.
///
/// A disc meeting the air at an angle pushes back on it, and that is what
/// absorbs the drag couple of an ordinary multirotor without the pilot ever
/// knowing it is there. What they cannot swallow is a tail: a fin set on a
/// six-centimetre arm at ninety metres a second is two orders of magnitude
/// more, and a rotor disc has nothing to say about it.
const ROTOR_DISC_COUPLE: f64 = 0.05;

/// True for an airframe flown by this model rather than by the wing one.
#[inline]
pub fn is_rotorcraft(config: &AircraftConfig) -> bool {
    config.rotor.is_some()
}

/// Drag area the airframe presents to air arriving from a given direction,
/// `Cd * A` in m^2.
///
/// The body components are the whole of it: a quadcopter is roughly the same
/// shape from the nose and from a side, and quite a different one from
/// underneath, so two numbers describe it. `speed` is the length of the same
/// vector, passed in because every caller already has it.
pub fn rotor_drag_area(
    rotor: &RotorConfig,
    forward_component: f64,
    left_component: f64,
    up_component: f64,
    speed: f64,
) -> f64 {
    if speed <= 1e-6 {
        return rotor.frontal_area;
    }
    let across = forward_component * forward_component + left_component * left_component;
    let along = up_component * up_component;
    (rotor.frontal_area * across + rotor.axial_area * along) / (speed * speed)
}

/// How an airframe sits in steady level flight at one airspeed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotorTrim {
    /// How far the airframe leans out of the horizontal, radians.
    pub tilt: f64,
    /// Thrust it takes to hold that, newtons.
    pub thrust: f64,
    /// Drag it is holding against, newtons.
    pub drag: f64,
    /// Air arriving down the rotor axis at that lean, m/s.
    pub inflow: f64,
}

/// Steepest lean the trim solve will look at. A hair short of on its nose.
const MAX_TRIM_TILT: f64 = std::f64::consts::FRAC_PI_2 - 1e-6;

/// The lean, thrust and drag of steady level flight at an airspeed.
///
/// Solved rather than written down: the drag depends on how far the airframe
/// is leaning, and how far it is leaning depends on the drag. Level flight is
/// the lean where the two agree — where the drag at that lean is exactly the
/// sideways part of the thrust holding it, `W tan(tilt)`.
///
/// Bisected rather than iterated. Feeding the drag back in as a new lean is a
/// contraction only while the airframe is roughly the same shape from every
/// direction, which is true of a quadcopter and emphatically not true of a
/// rocket-bodied one; the residual, on the other hand, runs from negative at
/// level to positive on its nose whatever the airframe is shaped like, so
/// halving the interval always finds the crossing.
pub fn rotor_trim(config: &AircraftConfig, speed: f64, density: f64) -> RotorTrim {
    let weight = config.mass * GRAVITY;
    let Some(rotor) = config.rotor else {
        return RotorTrim {
            tilt: 0.0,
            thrust: weight,
            drag: 0.0,
            inflow: 0.0,
        };
    };
    // (`speed > 0` is false for NaN too, and a NaN airspeed must not reach
    // the solver — the guard is written the way the TypeScript original has
    // it, in positive form.)
    if speed <= 0.0 || speed.is_nan() {
        return RotorTrim {
            tilt: 0.0,
            thrust: weight,
            drag: 0.0,
            inflow: 0.0,
        };
    }

    let dynamic_pressure = 0.5 * density * speed * speed;
    let drag_at = |tilt: f64| {
        let cos = tilt.cos();
        let sin = tilt.sin();
        dynamic_pressure * (rotor.frontal_area * cos * cos + rotor.axial_area * sin * sin)
    };

    // Level flight needs some lean at any speed at all, and a lean short of
    // straight down always asks for more sideways thrust than the drag there
    // is, so the crossing is between the two.
    let mut low = 0.0;
    let mut high = MAX_TRIM_TILT;
    for _ in 0..32 {
        let mid = (low + high) / 2.0;
        if weight * mid.tan() < drag_at(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }

    let tilt = (low + high) / 2.0;
    let drag = drag_at(tilt);
    RotorTrim {
        tilt,
        thrust: weight.hypot(drag),
        drag,
        inflow: speed * tilt.sin(),
    }
}

/// Thrust a throttle position is worth, as a fraction of the rotors' full.
///
/// Square, not straight. A speed controller turns its stick into rpm and a
/// propeller turns rpm into thrust as the square of it, and on a multirotor
/// that is not a detail: it is the reason an airframe pulling seven times its
/// own weight hovers at a bit over a third of the stick.
#[inline]
pub fn rotor_thrust_fraction(throttle: f64) -> f64 {
    let t = clamp(throttle, 0.0, 1.0);
    t * t
}

/// Thrust the rotors can still make at a given lean and airspeed, newtons.
fn available_thrust(config: &AircraftConfig, inflow: f64, thrust_factor: f64) -> f64 {
    config.max_thrust
        * clamp(1.0 - inflow.max(0.0) / config.prop_pitch_speed, 0.0, 1.0)
        * thrust_factor
}

/// Fastest the airframe holds in level flight at full throttle, m/s.
///
/// Bisected on whether the rotors can still make the thrust the lean needs.
/// Leaning further to beat the drag costs thrust to the propeller's pitch
/// speed, and needing more thrust means leaning further; somewhere between
/// the two the aircraft runs out, and that crossing is the top speed.
pub fn rotor_max_level_speed(config: &AircraftConfig, density: f64, thrust_factor: f64) -> f64 {
    let reachable = |speed: f64| {
        let trim = rotor_trim(config, speed, density);
        available_thrust(config, trim.inflow, thrust_factor) >= trim.thrust
    };
    // Hovering is the one speed a multirotor can always hold, if it can hold
    // anything: an airframe that cannot even do that has no level flight.
    if !reachable(0.0) {
        return 0.0;
    }

    let mut low = 0.0;
    let mut high = config.prop_pitch_speed;
    for _ in 0..48 {
        let mid = (low + high) / 2.0;
        if reachable(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) / 2.0
}

/// Cruising airspeed, m/s: what a multirotor is actually flown between places
/// at.
pub fn rotor_cruise_speed(config: &AircraftConfig, density: f64) -> f64 {
    let fraction = config.rotor.map_or(0.55, |rotor| rotor.cruise_fraction);
    rotor_max_level_speed(config, density, 1.0) * fraction
}

/// Throttle that holds a given airspeed in steady level flight, 0..1.
///
/// Returns 1 for a speed the airframe cannot sustain, exactly as the wing's
/// version does.
pub fn rotor_level_throttle(
    config: &AircraftConfig,
    speed: f64,
    density: f64,
    thrust_factor: f64,
) -> f64 {
    let trim = rotor_trim(config, speed, density);
    let available = available_thrust(config, trim.inflow, thrust_factor);
    if available <= 1e-6 {
        return 1.0;
    }
    // The inverse of the throttle curve, so asking for a thrust and asking
    // for the stick that makes it agree instead of being out by its square.
    (trim.thrust / available).clamp(0.0, 1.0).sqrt()
}

/// Throttle that holds a hover. The first number a multirotor pilot learns.
pub fn hover_throttle(config: &AircraftConfig, thrust_factor: f64) -> f64 {
    rotor_level_throttle(config, 0.0, SEA_LEVEL_DENSITY, thrust_factor)
}

/// Throttle that holds height while the airframe is leaning over, 0..1.
///
/// Only the upright part of the thrust is holding the aircraft up, so a lean
/// has to be paid for with power or it is paid for with altitude.
pub fn tilted_hover_throttle(
    config: &AircraftConfig,
    tilt_radians: f64,
    thrust_factor: f64,
) -> f64 {
    let upright = tilt_radians.cos().max(0.2);
    // Throttle goes as the square root of thrust, and the thrust needed goes
    // as one over the cosine of the lean.
    clamp(
        hover_throttle(config, thrust_factor) / upright.sqrt(),
        0.0,
        1.0,
    )
}

/// How far out of the horizontal an attitude is leaning, radians.
pub fn tilt_angle(pitch_deg: f64, roll_deg: f64) -> f64 {
    let upright = (pitch_deg * std::f64::consts::PI / 180.0).cos()
        * (roll_deg * std::f64::consts::PI / 180.0).cos();
    upright.clamp(-1.0, 1.0).acos()
}

/// How long a pack holds a steady cruise, seconds.
///
/// The same chain as the wing's, with the airframe's own trim in place of the
/// polar: the lean says what thrust it takes to sit at that speed, the
/// propeller says what that thrust costs in watts at the air arriving down
/// its axis, and the pack says how many of those watt-hours it is carrying.
pub fn rotor_cruise_endurance(
    config: &AircraftConfig,
    motor: &MotorSpec,
    battery: &BatterySpec,
    density: f64,
) -> f64 {
    let speed = rotor_cruise_speed(config, density);
    let trim = rotor_trim(config, speed, density);
    let volts = nominal_voltage(battery);
    let amps = electrical_power(motor, trim.thrust, trim.inflow, density) / volts + AVIONICS_AMPS;
    if amps <= 1e-6 {
        return f64::INFINITY;
    }
    (battery.capacity_mah / 1000.0 / amps) * 3600.0
}

/// Advance one multirotor by exactly `dt` seconds.
///
/// Called by [`crate::flight::physics::step_flight_dynamics`] for any airframe
/// carrying a [`RotorConfig`], so the engine, the missions and the AI never
/// have to know which kind of aircraft they are stepping.
pub fn step_rotor_dynamics(
    state: &mut AircraftState,
    input: &FlightInput,
    environment: &crate::flight::physics::FlightEnvironment,
    dt: f64,
) {
    let Some(rotor) = state.config.rotor else {
        return;
    };
    let config = state.config;
    let damage = state.damage;
    // A quadcopter sitting on the ground is still a quadcopter: the motors
    // answer the throttle, which is the whole of what taking off is. Only a
    // wreck stops flying.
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
    let air_velocity = state.velocity - environment.wind;
    let airspeed = air_velocity.length();
    state.airspeed = airspeed;
    state.ground_speed = state.velocity.length();

    let forward = forward_axis(state.orientation);
    let left = left_axis(state.orientation);
    let up = up_axis(state.orientation);

    // Air velocity in body axes: (forward, left, up).
    let body_air = rotate_vector_inverse(state.orientation, air_velocity);
    let vf = body_air.x;
    let vl = body_air.y;
    let vu = body_air.z;

    let mut force = Vec3::new(0.0, 0.0, -config.mass * GRAVITY);

    // --- Rotor thrust --------------------------------------------------------
    // Air arriving down the rotor axis, which on a leaning airframe is most
    // of its own airspeed. Positive is the discs climbing into it, and that
    // is what takes the thrust away.
    let inflow = vu.max(0.0);
    let prop_falloff = clamp(1.0 - inflow / config.prop_pitch_speed, 0.0, 1.0);
    let pack_factor = state
        .powerplant
        .as_ref()
        .map_or(1.0, |plant| plant.thrust_factor);
    let thrust = rotor_thrust_fraction(state.throttle)
        * config.max_thrust
        * prop_falloff
        * damage.thrust_factor
        * pack_factor;
    force += up * thrust;

    // --- Body drag -----------------------------------------------------------
    // Quadratic and taken per body axis, so the airframe presents its small
    // face to the air when it is flying nose-first and its large one when it
    // has leaned over to go quickly. Which of the two it is doing is not a
    // mode: it falls out of the attitude, every step.
    let mut body_drag = Vec3::ZERO;
    if airspeed > 1e-4 {
        let q = 0.5 * rho * airspeed * damage.drag_factor;
        body_drag = Vec3::new(
            -q * rotor.frontal_area * vf,
            -q * rotor.frontal_area * vl,
            -q * rotor.axial_area * vu,
        );
        force += forward * body_drag.x + left * body_drag.y + up * body_drag.z;
    }

    // --- Moments -------------------------------------------------------------
    // Differential thrust and nothing else. What the mixer has to push apart
    // is the thrust the rotors are making, so the authority follows the pack
    // and the throttle rather than the airspeed.
    let authority = if airworthy { 1.0 } else { 0.0 };
    let mixer = clamp(
        state.throttle / rotor.authority_throttle.max(1e-3),
        0.0,
        1.0,
    );
    let headroom = config.max_thrust
        * damage.thrust_factor
        * pack_factor
        * rotor.arm_length
        * (0.35 + 0.65 * mixer);

    let roll_cmd = clamp_unit(input.roll) * damage.roll_authority * authority;
    let pitch_cmd = clamp_unit(input.pitch) * damage.pitch_authority * authority;
    let yaw_cmd = clamp_unit(input.yaw) * damage.yaw_authority * authority;

    // Rates in the pilot-facing sense: roll right, pitch up, yaw right.
    let roll_rate = state.angular_velocity.x;
    let pitch_rate = -state.angular_velocity.y;
    let yaw_rate = -state.angular_velocity.z;

    // A tail resists being rotated, and the faster the air is arriving the
    // harder it resists. Zero on anything without a tail, which is every
    // ordinary multirotor. It is not control and it does not need a pilot or
    // a pack — a dead finned body is damped in exactly the same way.
    let fin_damping = rotor.fin_damping * airspeed * (rho / SEA_LEVEL_DENSITY);

    let roll_moment = headroom * rotor.roll_authority * roll_cmd
        - (rotor.roll_damping + fin_damping) * roll_rate
        + damage.roll_bias * headroom;
    let pitch_moment = headroom * rotor.pitch_authority * pitch_cmd
        - (rotor.pitch_damping + fin_damping) * pitch_rate;
    let yaw_moment = headroom * rotor.yaw_authority * yaw_cmd - rotor.yaw_damping * yaw_rate
        + damage.yaw_bias * headroom;

    let mut moment_body = angular_velocity_from_commands(roll_moment, pitch_moment, yaw_moment);

    // --- The couple the drag makes on its own ---------------------------------
    // The air does not push through the centre of gravity, so the drag on the
    // airframe is a torque about it as well as a force, `r x F` and nothing
    // more. On a quadcopter `r` is a few millimetres of build error and four
    // turning discs swallow it whole; on a finned body it is the tail, and
    // nearly all of the couple reaches the airframe — which is what a
    // weathercock is.
    let disc_couple = thrust * rotor.arm_length * ROTOR_DISC_COUPLE;
    let drag_couple = state.drag_centre.cross(body_drag);
    let couple_size = drag_couple.length();
    if couple_size > disc_couple {
        moment_body += drag_couple * (1.0 - disc_couple / couple_size);
    }

    // The pack pays for the thrust that was actually made, at the speed the
    // air is arriving down the rotor axis — which for a quadcopter hanging in
    // a hover is nothing at all, and that is exactly why hovering is
    // expensive.
    if let Some(plant) = state.powerplant.as_mut() {
        plant.step(thrust, inflow, rho, dt);
    }

    // Angle of attack and sideslip are the airflow in the airframe's own
    // frame, measured the same way a wing's are so the instruments read the
    // same. On a multirotor they describe how it is meeting the air rather
    // than how much lift it is making, and it never stalls, because there is
    // no wing to.
    state.angle_of_attack = if airspeed > 0.25 {
        (-vu).atan2(vf.hypot(vl).max(1e-3))
    } else {
        0.0
    };
    state.sideslip = if airspeed > 0.25 {
        (-vl).atan2(vf.hypot(vu).max(1e-3))
    } else {
        0.0
    };
    state.stalled = false;
    state.load_factor = thrust / (config.mass * GRAVITY);

    // --- Rigid-body rotation -------------------------------------------------
    // Euler's equations: I w' = M - w x (I w).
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

    // --- Propellers ----------------------------------------------------------
    // Purely cosmetic: drives the rendered discs.
    state.prop_angle =
        (state.prop_angle + state.throttle * 420.0 * dt + if airworthy { 20.0 * dt } else { 0.0 })
            % (std::f64::consts::PI * 2.0);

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
    use crate::flight::config::{CA35_160, PLAYER_WING};
    use crate::flight::physics::{FlightEnvironment, PHYSICS_TIMESTEP};
    use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    fn quad_spawn(throttle: f64) -> AircraftState {
        create_aircraft_state(&AircraftSpawn {
            id: "test".to_string(),
            role: AircraftRole::Player,
            config: CA35_160,
            position: Vec3::ZERO,
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed: 0.0,
            throttle,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        })
    }

    #[test]
    fn only_rotor_airframes_are_rotorcraft() {
        assert!(is_rotorcraft(&CA35_160));
        assert!(!is_rotorcraft(&PLAYER_WING));
    }

    #[test]
    fn hover_is_thrust_equals_weight() {
        let weight = CA35_160.mass * GRAVITY;
        // 21.5 N of rotor for 2.87 N of aircraft: seven and a bit times the
        // weight, so the hover lives at a bit over a third of the stick — the
        // square of the throttle, not the throttle itself.
        let hover = hover_throttle(&CA35_160, 1.0);
        assert!(hover > 0.35 && hover < 0.38, "hover throttle: {hover}");
        assert_close(
            rotor_thrust_fraction(hover) * CA35_160.max_thrust,
            weight,
            0.01,
            "hover thrust",
        );
        // The curve is square and clamped at both ends.
        assert_close(rotor_thrust_fraction(0.0), 0.0, 1e-12, "shut");
        assert_close(rotor_thrust_fraction(0.5), 0.25, 1e-12, "half stick");
        assert_close(rotor_thrust_fraction(1.0), 1.0, 1e-12, "full stick");
        assert_close(rotor_thrust_fraction(2.0), 1.0, 1e-12, "clamped above");
        assert_close(rotor_thrust_fraction(-1.0), 0.0, 1e-12, "clamped below");
    }

    #[test]
    fn trim_solves_where_lean_and_drag_agree() {
        // Standing still: no lean, thrust is exactly the weight.
        let still = rotor_trim(&CA35_160, 0.0, SEA_LEVEL_DENSITY);
        assert_close(still.tilt, 0.0, 1e-12, "no lean at rest");
        assert_close(
            still.thrust,
            CA35_160.mass * GRAVITY,
            1e-9,
            "thrust is the weight",
        );
        assert_close(still.drag, 0.0, 1e-12, "no drag at rest");

        // At speed the airframe leans until the sideways part of the thrust is
        // exactly the drag there is — the crossing the bisection finds.
        let speed = 20.0;
        let trim = rotor_trim(&CA35_160, speed, SEA_LEVEL_DENSITY);
        assert!(trim.tilt > 0.0, "some lean at 20 m/s: {}", trim.tilt);
        let weight = CA35_160.mass * GRAVITY;
        assert_close(
            weight * trim.tilt.tan(),
            trim.drag,
            0.01,
            "lean and drag agree",
        );
        assert_close(
            trim.thrust,
            weight.hypot(trim.drag),
            1e-9,
            "thrust holds weight and drag together",
        );
        assert_close(
            trim.inflow,
            speed * trim.tilt.sin(),
            1e-9,
            "inflow down the rotor axis",
        );
        // Leaning further asks for more than the drag there is.
        let deeper = rotor_trim(&CA35_160, speed, SEA_LEVEL_DENSITY);
        assert!(
            deeper.tilt < std::f64::consts::FRAC_PI_2,
            "never on its nose"
        );
    }

    #[test]
    fn tilt_reads_off_the_attitude() {
        assert_close(tilt_angle(0.0, 0.0), 0.0, 1e-12, "level");
        assert_close(
            tilt_angle(90.0, 0.0),
            std::f64::consts::FRAC_PI_2,
            1e-12,
            "on its nose",
        );
        assert_close(
            tilt_angle(0.0, 90.0),
            std::f64::consts::FRAC_PI_2,
            1e-12,
            "on its side",
        );
        assert_close(
            tilt_angle(60.0, 0.0),
            std::f64::consts::FRAC_PI_3,
            1e-12,
            "sixty degrees of pitch",
        );
    }

    #[test]
    fn a_lean_is_paid_for_with_power() {
        let hover = hover_throttle(&CA35_160, 1.0);
        // Level: the hover, exactly.
        assert_close(
            tilted_hover_throttle(&CA35_160, 0.0, 1.0),
            hover,
            1e-12,
            "level hover",
        );
        // Sixty degrees of lean: the upright part is half, so the thrust goes
        // up four thirds and the stick up by its square root.
        let leaned = tilted_hover_throttle(&CA35_160, 60.0_f64.to_radians(), 1.0);
        assert_close(
            leaned,
            hover / 0.5_f64.sqrt(),
            1e-9,
            "sixty degrees of lean",
        );
    }

    #[test]
    fn the_envelope_matches_the_airframe_as_sold() {
        // "A little over 130 km/h" is what the CA35-160 is sold at; the solve
        // has to land in that country.
        let top = rotor_max_level_speed(&CA35_160, SEA_LEVEL_DENSITY, 1.0);
        assert!(top > 33.0 && top < 41.0, "top speed: {top} m/s");
        // Cruising is the fraction of it the airframe is actually flown at.
        let cruise = rotor_cruise_speed(&CA35_160, SEA_LEVEL_DENSITY);
        assert_close(
            cruise,
            top * CA35_160.rotor.unwrap().cruise_fraction,
            1e-9,
            "cruise fraction",
        );
        // And the throttle solve agrees with the speed solve at the one point
        // they share, exactly as the wing's does.
        let throttle = rotor_level_throttle(&CA35_160, top, SEA_LEVEL_DENSITY, 1.0);
        assert_close(throttle, 1.0, 0.02, "top speed needs all of the lever");
        // A speed it cannot hold asks for all of it anyway.
        assert_close(
            rotor_level_throttle(&CA35_160, 200.0, SEA_LEVEL_DENSITY, 1.0),
            1.0,
            1e-12,
            "beyond the envelope",
        );
    }

    #[test]
    fn a_quad_at_its_hover_throttle_actually_hovers() {
        // The whole point of the model, flown: thrust at the hover throttle
        // equals the weight, so five seconds of hands-off flight must not go
        // anywhere. This is the check that no wing in the hangar can pass.
        let hover = hover_throttle(&CA35_160, 1.0);
        let mut state = quad_spawn(hover);
        let environment = FlightEnvironment {
            wind: Vec3::ZERO,
            origin_height: 0.0,
        };
        // The hover lives on the throttle stick: a neutral stick is a cut
        // motor, and a cut motor is a falling object.
        let input = FlightInput {
            throttle: hover,
            ..FlightInput::neutral()
        };
        let steps = (5.0 / PHYSICS_TIMESTEP).round() as usize;
        for _ in 0..steps {
            step_rotor_dynamics(&mut state, &input, &environment, PHYSICS_TIMESTEP);
        }
        assert!(
            state.position.z.abs() < 0.5,
            "hover holds altitude: drifted {:.3} m",
            state.position.z
        );
        assert!(
            state.velocity.length() < 0.5,
            "hover holds position: drifting at {:.3} m/s",
            state.velocity.length()
        );
        assert!(
            state.angular_velocity.length().to_degrees() < 5.0,
            "hover holds attitude: rates {:.3} deg/s",
            state.angular_velocity.length().to_degrees()
        );
        // And a wing cannot: cut the same throttle and it is a falling object.
        let mut wing = create_aircraft_state(&AircraftSpawn {
            id: "glider".to_string(),
            role: AircraftRole::Player,
            config: PLAYER_WING,
            position: Vec3::new(0.0, 0.0, 300.0),
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed: 22.0,
            throttle: 0.0,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        });
        let start = wing.position.z;
        let cut = FlightInput::neutral();
        for _ in 0..steps {
            crate::flight::physics::step_flight_dynamics(
                &mut wing,
                &cut,
                &environment,
                PHYSICS_TIMESTEP,
            );
        }
        assert!(wing.position.z < start, "the wing descends without power");
    }
}
