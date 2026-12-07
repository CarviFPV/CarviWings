//! Fly-to-point autopilot.
//!
//! Ported from `src/sim/ai/autopilot.ts`.
//!
//! The AI's hands. Given "get to that point at that speed", it produces the
//! same normalised [`FlightInput`] a pilot's keyboard does — nothing here can
//! move an aircraft, only ask the flight model to.
//!
//! Three channels, each built as a cascade — the way a real autopilot is — so
//! every loop is closed on a rate the airframe can actually deliver rather
//! than on a position it can only overshoot:
//!
//!   - **roll** — heading error commands a turn rate, the turn rate commands
//!     the bank that flies it, and the bank commands a roll rate the ailerons
//!     hold
//!   - **pitch** — altitude error commands a climb rate, the climb rate
//!     commands an elevator position damped on pitch rate, with back pressure
//!     added for the bank
//!   - **throttle** — a straight speed controller
//!
//! The cascade is what keeps an AI aircraft steady: each loop is several
//! times slower than the one inside it, and the innermost one is closed on
//! the rate gyros. The whole thing is bounded by the airframe rather than by
//! the AI's wishes — it will not command a bank it lacks the airspeed for,
//! and it stops pulling and pushes the nose down when it approaches the
//! stall.

use crate::flight::config::{AircraftConfig, GRAVITY};
use crate::flight::multirotor::{tilt_angle, tilted_hover_throttle};
use crate::flight::physics::stall_speed;
use crate::flight::state::AircraftState;
use crate::input::FlightInput;
use crate::math::quat::to_heading_pitch_roll;
use crate::math::scalar::{clamp, normalize_degrees, DEG_TO_RAD, RAD_TO_DEG};
use crate::math::vec3::Vec3;

/// How the vertical channel is flown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AimMode {
    /// Holds the target's height, which is what navigating wants.
    #[default]
    Altitude,
    /// Points the velocity vector straight at the target, which is what
    /// arriving at it wants: on a ramming pass the last two seconds need a
    /// flight path angle, and a climb-rate loop clamped to a sane cruise
    /// figure cannot produce one.
    Direct,
}

/// Where the autopilot is sending the aircraft.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutopilotGoal {
    /// Where to fly, in local ENU metres.
    pub target: Vec3,
    /// Desired airspeed, m/s.
    pub speed: f64,
    /// Nominal throttle before the speed correction.
    pub throttle: f64,
    /// Hardest bank to command, degrees.
    pub max_bank: f64,
    /// Additional climb demand, m/s. Terrain avoidance pushes this up.
    pub climb_bias: f64,
    /// Heading offset in degrees. Terrain avoidance steers with this.
    pub heading_bias: f64,
    pub aim_mode: AimMode,
}

impl AutopilotGoal {
    /// A goal to a point at the airframe's own cruise — the shape every
    /// caller starts from and then edits.
    pub fn to(target: Vec3, speed: f64) -> Self {
        Self {
            target,
            speed,
            throttle: 0.6,
            max_bank: 45.0,
            climb_bias: 0.0,
            heading_bias: 0.0,
            aim_mode: AimMode::Altitude,
        }
    }
}

/// Control gains.
///
/// Tuned against the actual airframe rather than guessed, and spaced so the
/// cascade is stable on it: the heading loop settles in a couple of seconds,
/// the bank loop inside it in well under one, and the aileron loop inside
/// that is closed on a roll rate the wing reaches almost at once. Each is
/// roughly three to four times faster than the one outside it, which is what
/// stops them fighting each other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutopilotGains {
    /// Seconds the heading loop takes to null a heading error.
    pub heading_time_constant: f64,
    /// Fastest turn the heading loop will ask for, degrees per second.
    pub max_turn_rate: f64,
    /// Roll rate demanded per degree of bank error, per second.
    pub bank_to_roll_rate: f64,
    /// Fastest roll the loop will ask for, degrees per second.
    pub max_roll_rate: f64,
    /// Aileron per degree per second of roll-rate error.
    pub roll_rate_gain: f64,
    /// Climb demand in m/s per metre of altitude error.
    pub altitude_gain: f64,
    /// Largest climb and descent the autopilot will ask for, m/s.
    pub max_climb: f64,
    pub max_sink: f64,
    /// Steepest climb the autopilot will fly, degrees of flight path.
    pub max_climb_angle: f64,
    /// Pitch command per m/s of vertical speed error.
    pub climb_gain: f64,
    /// Elevator damping per degree per second of pitch rate.
    pub pitch_rate_damping: f64,
    /// Climb given up per m/s the aircraft is short of its commanded speed.
    pub climb_speed_trade: f64,
    /// Back pressure added for the load factor a bank costs.
    pub bank_compensation: f64,
    /// Throttle per m/s of speed error.
    pub speed_gain: f64,
    /// Yaw command per degree of sideslip, to keep the turn coordinated.
    pub yaw_coordination: f64,
    /// Airspeed margin over the stall the autopilot protects, as a multiplier.
    pub stall_margin: f64,
    /// Airspeed band above the guard over which back pressure is given up,
    /// m/s. Blended rather than switched: a loop that snaps between pulling
    /// and pushing as the airspeed crosses one number oscillates around it.
    pub stall_blend_band: f64,
    /// Pitch command per degree of flight-path-angle error, when aiming direct.
    pub flight_path_gain: f64,
}

pub const AUTOPILOT_GAINS: AutopilotGains = AutopilotGains {
    heading_time_constant: 2.2,
    max_turn_rate: 30.0,
    bank_to_roll_rate: 2.2,
    max_roll_rate: 130.0,
    roll_rate_gain: 0.012,
    altitude_gain: 0.11,
    max_climb: 9.0,
    max_sink: -9.0,
    max_climb_angle: 16.0,
    climb_gain: 0.2,
    pitch_rate_damping: 0.011,
    climb_speed_trade: 0.7,
    bank_compensation: 0.16,
    speed_gain: 0.09,
    yaw_coordination: 0.035,
    stall_margin: 1.32,
    stall_blend_band: 3.5,
    flight_path_gain: 0.055,
};

/// Working margin over the guard that a commanded cruise is held to. The
/// guard is where the autopilot stops flying the aeroplane and starts saving
/// it; asked for a speed sitting on top of it, the loops spend their whole
/// time in the protection instead of in the navigation.
const COMMANDED_SPEED_MARGIN: f64 = 1.25;

use crate::flight::atmosphere::SEA_LEVEL_DENSITY;

/// The slowest airspeed it is worth asking this autopilot to hold, m/s.
///
/// Every AI that flies deliberately slowly floors its speed here, so no
/// pilot can ask for a cruise the stall protection would have to fly for it.
pub fn minimum_commanded_speed(config: &AircraftConfig, lift_factor: f64) -> f64 {
    stall_speed(config, SEA_LEVEL_DENSITY, lift_factor)
        * AUTOPILOT_GAINS.stall_margin
        * COMMANDED_SPEED_MARGIN
}

/// The cruise a pilot may actually ask this aeroplane to hold, m/s.
///
/// `want` is what the mission would like; it is held to what is in front of
/// the pilot: never faster than `reference` allows, and never slower than
/// the stall protection would have to fly for it.
pub fn commanded_speed(config: &AircraftConfig, want: f64, reference: Option<f64>) -> f64 {
    let held = reference.map_or(want, |r| want.min(r));
    held.max(minimum_commanded_speed(config, 1.0))
}

/// Turn rate a coordinated bank produces at a given airspeed, degrees per
/// second.
pub fn turn_rate_for_bank(bank_deg: f64, airspeed: f64) -> f64 {
    let speed = airspeed.max(1.0);
    (GRAVITY * (bank_deg * DEG_TO_RAD).tan() * RAD_TO_DEG) / speed
}

/// The standing heading error a sustained bank costs the heading loop,
/// degrees. The inverse of the loop, and the reason it is worth having: a
/// formation holding a turn needs to know how far the autopilot will point
/// outside it.
pub fn heading_error_for_bank(bank_deg: f64, airspeed: f64) -> f64 {
    turn_rate_for_bank(bank_deg, airspeed).clamp(
        -AUTOPILOT_GAINS.max_turn_rate,
        AUTOPILOT_GAINS.max_turn_rate,
    ) * AUTOPILOT_GAINS.heading_time_constant
}

/// Produces the control input that flies `state` toward `goal`.
pub fn fly_to(state: &AircraftState, goal: &AutopilotGoal) -> FlightInput {
    let g = &AUTOPILOT_GAINS;
    let angles = to_heading_pitch_roll(state.orientation);
    let airspeed = state.airspeed;

    // Everything the autopilot is allowed to do is bounded by how much margin
    // it has over the stall — and a wing that has been torn has to be flown
    // faster to make the same weight, so the guard follows the damage on it.
    let guard =
        stall_speed(&state.config, SEA_LEVEL_DENSITY, state.damage.lift_factor) * g.stall_margin;
    let margin = clamp((airspeed - guard) / 8.0, 0.0, 1.0);

    // --- Roll: point the nose at the target ----------------------------------
    let dx = goal.target.x - state.position.x;
    let dy = goal.target.y - state.position.y;
    let horizontal = dx.hypot(dy);

    let mut heading_error = 0.0;
    if horizontal > 1.0 {
        let desired_heading = normalize_degrees(dx.atan2(dy) * RAD_TO_DEG + goal.heading_bias);
        heading_error = ((desired_heading - angles.heading_deg + 540.0) % 360.0) - 180.0;
    }

    // A slow aircraft cannot hold a hard bank without descending or stalling,
    // so the commanded bank is scaled by the margin rather than by wishful
    // thinking.
    let bank_limit = goal.max_bank * (0.35 + 0.65 * margin);

    // Heading error asks for a turn rate, and the turn rate asks for the bank
    // that flies it. Going through the rate rather than straight to an angle
    // is what makes the loop behave the same at every speed.
    let desired_turn_rate = clamp(
        heading_error / g.heading_time_constant,
        -g.max_turn_rate,
        g.max_turn_rate,
    );
    let desired_bank = clamp(
        ((desired_turn_rate * DEG_TO_RAD * airspeed.max(1.0)) / GRAVITY).atan() * RAD_TO_DEG,
        -bank_limit,
        bank_limit,
    );

    // Bank error asks for a roll rate, and the ailerons hold that. The rate is
    // what the wing can be held to; the angle is only what it ends up at.
    let roll_rate_deg = state.angular_velocity.x * RAD_TO_DEG;
    let desired_roll_rate = clamp(
        (desired_bank - angles.roll_deg) * g.bank_to_roll_rate,
        -g.max_roll_rate,
        g.max_roll_rate,
    );
    let mut out = FlightInput {
        roll: clamp(
            (desired_roll_rate - roll_rate_deg) * g.roll_rate_gain,
            -1.0,
            1.0,
        ),
        ..FlightInput::neutral()
    };

    // --- Pitch: get to the target's height, or point straight at it ----------
    let altitude_error = goal.target.z - state.position.z;
    let mut desired_climb = clamp(altitude_error * g.altitude_gain, g.max_sink, g.max_climb);
    desired_climb = clamp(desired_climb + goal.climb_bias, -12.0, 14.0);

    // Energy, not wishes. A wing short of the speed it was asked for has
    // nothing to climb with. Terrain is not traded away for speed — a ridge
    // does not care about the energy budget — so the trade is floored at what
    // avoidance is asking for.
    let speed_shortfall = (goal.speed - airspeed).max(0.0);
    desired_climb = (desired_climb - speed_shortfall * g.climb_speed_trade)
        .max(desired_climb.min(goal.climb_bias));
    // And whatever survives that, the steepest flight path allowed at this
    // speed has the last word over every demand above it, terrain's included.
    desired_climb = desired_climb.min(airspeed.max(1.0) * (g.max_climb_angle * DEG_TO_RAD).sin());

    let mut pitch;
    if goal.aim_mode == AimMode::Direct {
        // Fly the velocity vector at the target rather than at its altitude.
        let ground_speed = state.velocity.x.hypot(state.velocity.y).max(0.5);
        let desired_angle = altitude_error.atan2(horizontal.max(1.0)) * RAD_TO_DEG;
        let current_angle = state.velocity.z.atan2(ground_speed) * RAD_TO_DEG;
        pitch = (desired_angle - current_angle) * g.flight_path_gain;
        // Terrain still gets a say, even on a firing pass.
        if goal.climb_bias > 0.0 {
            pitch = pitch.max((goal.climb_bias - state.velocity.z) * g.climb_gain);
        }
    } else {
        pitch = (desired_climb - state.velocity.z) * g.climb_gain;
    }

    // A banked wing has to pull harder just to hold height.
    let load_factor = 1.0 / (angles.roll_deg * DEG_TO_RAD).cos().max(0.25);
    pitch += (load_factor - 1.0) * g.bank_compensation;

    // Stall protection: give up the back pressure across a band above the
    // guard, then push over below it. Blended rather than switched.
    let stall_blend = clamp((airspeed - guard) / g.stall_blend_band, 0.0, 1.0);
    if pitch > 0.0 {
        pitch *= stall_blend;
    }
    if airspeed < guard {
        pitch -= (guard - airspeed) * 0.09;
    }

    // Damped on the rate gyro, the same as the roll loop.
    let pitch_rate_deg = -state.angular_velocity.y * RAD_TO_DEG;
    out.pitch = clamp(pitch - pitch_rate_deg * g.pitch_rate_damping, -1.0, 1.0);

    // --- Throttle: hold the target speed -------------------------------------
    let speed_error = goal.speed - airspeed;
    out.throttle = clamp(
        goal.throttle + speed_error * g.speed_gain + desired_climb.max(0.0) * 0.02,
        0.0,
        1.0,
    );

    // --- Yaw: keep the turn coordinated --------------------------------------
    out.yaw = clamp(state.sideslip * RAD_TO_DEG * g.yaw_coordination, -0.5, 0.5);

    out
}

/// Heading error to a point, in degrees, signed left-negative.
pub fn heading_error_to(state: &AircraftState, target: Vec3) -> f64 {
    let dx = target.x - state.position.x;
    let dy = target.y - state.position.y;
    if dx.hypot(dy) < 1e-3 {
        return 0.0;
    }
    let desired = normalize_degrees(dx.atan2(dy) * RAD_TO_DEG);
    let current = to_heading_pitch_roll(state.orientation).heading_deg;
    ((desired - current + 540.0) % 360.0) - 180.0
}

/// Control gains for flying a multirotor to a point.
///
/// A position controller rather than a navigator, because that is what a
/// quadcopter needs and what it makes possible: ask for a velocity toward
/// the target, lean the airframe until it has that velocity, and hold the
/// height on the throttle. A wing has to keep flying and so has to be
/// steered; a quadcopter can simply stop over the place it was sent to,
/// which is why the same loop does the flying, the loitering and the
/// landing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotorAutopilotGains {
    /// Approach speed commanded per metre still to run, m/s.
    pub approach_gain: f64,
    /// Degrees of lean commanded per m/s of velocity error.
    pub velocity_to_tilt: f64,
    /// Roll or pitch command per degree of attitude error.
    pub tilt_gain: f64,
    /// Attitude damping per degree per second of rotation.
    pub tilt_rate_damping: f64,
    /// Yaw command per degree of heading error.
    pub heading_gain: f64,
    /// Yaw damping per degree per second of yaw rate.
    pub yaw_rate_damping: f64,
    /// Climb demand in m/s per metre of altitude error.
    pub altitude_gain: f64,
    pub max_climb: f64,
    pub max_sink: f64,
    /// Throttle per m/s of vertical speed error.
    pub climb_gain: f64,
}

pub const ROTOR_AUTOPILOT_GAINS: RotorAutopilotGains = RotorAutopilotGains {
    approach_gain: 0.35,
    velocity_to_tilt: 2.5,
    tilt_gain: 0.05,
    tilt_rate_damping: 0.006,
    heading_gain: 0.02,
    yaw_rate_damping: 0.0035,
    altitude_gain: 0.45,
    max_climb: 6.0,
    max_sink: -5.0,
    climb_gain: 0.06,
};

/// Produces the control input that flies a multirotor toward `goal`.
///
/// The nose is pointed at the target because that is where the camera is,
/// but the aircraft is moved by leaning rather than by turning, so it will
/// crab, slide and back up quite happily — which is exactly what a
/// quadcopter does.
pub fn fly_to_rotor(state: &AircraftState, goal: &AutopilotGoal) -> FlightInput {
    let g = &ROTOR_AUTOPILOT_GAINS;
    let tilt_limit = state.config.rotor.map_or(55.0, |r| r.max_tilt_deg);
    let angles = to_heading_pitch_roll(state.orientation);

    let dx = goal.target.x - state.position.x;
    let dy = goal.target.y - state.position.y;
    let horizontal = dx.hypot(dy);

    // --- Yaw: put the camera on the target -----------------------------------
    let mut heading_error = 0.0;
    if horizontal > 1.0 {
        let desired = normalize_degrees(dx.atan2(dy) * RAD_TO_DEG + goal.heading_bias);
        heading_error = ((desired - angles.heading_deg + 540.0) % 360.0) - 180.0;
    }
    let yaw_rate_deg = -state.angular_velocity.z * RAD_TO_DEG;
    let mut out = FlightInput {
        yaw: clamp(
            heading_error * g.heading_gain - yaw_rate_deg * g.yaw_rate_damping,
            -1.0,
            1.0,
        ),
        ..FlightInput::neutral()
    };

    // --- Lean: chase a velocity rather than a heading -------------------------
    // Slower the closer it gets, so arriving is arriving rather than
    // overshooting and coming back.
    let approach = (horizontal * g.approach_gain).min(goal.speed.max(0.0));
    let bearing = dx.atan2(dy) + goal.heading_bias * std::f64::consts::PI / 180.0;
    let want_x = if horizontal > 1e-3 {
        bearing.sin() * approach
    } else {
        0.0
    };
    let want_y = if horizontal > 1e-3 {
        bearing.cos() * approach
    } else {
        0.0
    };

    let err_x = want_x - state.velocity.x;
    let err_y = want_y - state.velocity.y;
    let heading = angles.heading_deg * DEG_TO_RAD;
    let along = err_x * heading.sin() + err_y * heading.cos();
    let across = err_x * heading.cos() - err_y * heading.sin();

    // Nose down to go forward, right wing down to go right.
    let pitch_target = (-along * g.velocity_to_tilt).clamp(-tilt_limit, tilt_limit);
    let roll_target = (across * g.velocity_to_tilt).clamp(-tilt_limit, tilt_limit);
    let roll_rate_deg = state.angular_velocity.x * RAD_TO_DEG;
    let pitch_rate_deg = -state.angular_velocity.y * RAD_TO_DEG;
    out.roll = clamp(
        (roll_target - angles.roll_deg) * g.tilt_gain - roll_rate_deg * g.tilt_rate_damping,
        -1.0,
        1.0,
    );
    out.pitch = clamp(
        (pitch_target - angles.pitch_deg) * g.tilt_gain - pitch_rate_deg * g.tilt_rate_damping,
        -1.0,
        1.0,
    );

    // --- Throttle: this is the only thing that makes it go up -----------------
    let desired_climb = clamp(
        (goal.target.z - state.position.z) * g.altitude_gain + goal.climb_bias,
        g.max_sink,
        g.max_climb,
    );
    let pack_factor = state
        .powerplant
        .as_ref()
        .map_or(1.0, |plant| plant.thrust_factor);
    let hover = tilted_hover_throttle(
        &state.config,
        tilt_angle(angles.pitch_deg, angles.roll_deg),
        pack_factor * state.damage.thrust_factor,
    );
    out.throttle = clamp(
        hover + (desired_climb - state.velocity.z) * g.climb_gain,
        0.0,
        1.0,
    );

    out
}

/// Flies whichever kind of aircraft this is toward `goal`.
pub fn fly_toward(state: &AircraftState, goal: &AutopilotGoal) -> FlightInput {
    if state.config.rotor.is_some() {
        fly_to_rotor(state, goal)
    } else {
        fly_to(state, goal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::{CA35_160, PLAYER_WING};
    use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};

    fn flying_north(airspeed: f64) -> AircraftState {
        create_aircraft_state(&AircraftSpawn {
            id: "test".to_string(),
            role: AircraftRole::Enemy,
            config: PLAYER_WING,
            position: Vec3::ZERO,
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed,
            throttle: 0.6,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        })
    }

    #[test]
    fn a_coordinated_bank_turns_at_the_rate_it_should() {
        // g * tan(bank) / speed, in degrees per second.
        let rate = turn_rate_for_bank(45.0, 20.0);
        assert!((rate - 28.10).abs() < 0.05, "45 degrees at 20 m/s: {rate}");
        // The standing heading error a sustained bank costs the loop is the
        // rate times the loop's time constant — the error the loop needs in
        // order to keep commanding that rate.
        let error = heading_error_for_bank(45.0, 20.0);
        assert!(
            (error - rate * AUTOPILOT_GAINS.heading_time_constant).abs() < 1e-9,
            "the standing error: {error}"
        );
    }

    #[test]
    fn heading_errors_read_off_the_clock() {
        let state = flying_north(22.0);
        assert!(
            (heading_error_to(&state, Vec3::new(100.0, 0.0, 0.0)) - 90.0).abs() < 1e-9,
            "a target to the east is ninety right"
        );
        let behind = heading_error_to(&state, Vec3::new(0.0, -100.0, 0.0));
        assert!(behind.abs() > 179.9, "south is behind: {behind}");
        assert_eq!(
            heading_error_to(&state, Vec3::new(0.0, 0.0, 500.0)),
            0.0,
            "a point straight overhead has no bearing"
        );
    }

    #[test]
    fn commanded_speeds_are_floored_by_the_stall_protection() {
        let floor = minimum_commanded_speed(&PLAYER_WING, 1.0);
        assert!(
            floor > 14.0 && floor < 17.0,
            "the guard times its margins: {floor}"
        );
        assert!((commanded_speed(&PLAYER_WING, 5.0, None) - floor).abs() < 1e-9);
        assert!((commanded_speed(&PLAYER_WING, 50.0, Some(30.0)) - 30.0).abs() < 1e-9);
        assert!((commanded_speed(&PLAYER_WING, 50.0, None) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn flying_to_a_point_east_banks_right_and_holds_the_speed() {
        let state = flying_north(22.0);
        // Level with the aircraft (it sits at z = 0) and five hundred east.
        let goal = AutopilotGoal::to(Vec3::new(500.0, 0.0, 0.0), 22.0);
        let out = fly_to(&state, &goal);
        assert!(
            out.roll > 0.99,
            "a target to the east is a right bank: {}",
            out.roll
        );
        assert!(out.pitch.abs() < 1e-9, "level at level: {}", out.pitch);
        assert!(
            (out.throttle - 0.6).abs() < 1e-9,
            "the speed is already there"
        );
        assert!(out.yaw.abs() < 1e-9, "no sideslip to coordinate");

        // Asked for a speed it has not got: the throttle opens up, and the
        // climb demand it cannot afford is given up rather than pulled for.
        let fast = AutopilotGoal::to(Vec3::new(500.0, 0.0, 0.0), 30.0);
        let out = fly_to(&state, &fast);
        assert!(
            out.throttle > 0.99,
            "the speed deficit is bought with power: {}",
            out.throttle
        );
    }

    #[test]
    fn the_cascade_is_bounded_by_the_airframe_not_by_the_wish() {
        // A goal demanding a climb the airspeed cannot deliver: the climb is
        // traded away for speed instead of being pulled for.
        let state = flying_north(14.0); // barely above the guard
        let climbing = AutopilotGoal {
            climb_bias: 0.0,
            speed: 30.0,
            ..AutopilotGoal::to(Vec3::new(0.0, 500.0, 200.0), 30.0)
        };
        let out = fly_to(&state, &climbing);
        // 200 m of altitude error asks for a climb; the speed shortfall of
        // 16 m/s trades most of it back. The pitch still goes somewhere
        // sensible, and never past what the wing can hold.
        assert!(out.pitch.abs() <= 1.0);
        assert!(out.roll.abs() <= 1.0);
        assert!(out.throttle >= 0.0 && out.throttle <= 1.0);
    }

    #[test]
    fn fly_toward_sends_rotors_to_the_rotor_loop() {
        let quad = create_aircraft_state(&AircraftSpawn {
            id: "quad".to_string(),
            role: AircraftRole::Enemy,
            config: CA35_160,
            position: Vec3::ZERO,
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed: 0.0,
            throttle: 0.4,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        });
        // Ten metres north and five up: it leans nose-down to go, and holds
        // height on the throttle in hover territory.
        let goal = AutopilotGoal::to(Vec3::new(0.0, 10.0, 5.0), 5.0);
        let out = fly_toward(&quad, &goal);
        assert!(out.pitch < 0.0, "nose down to go forward: {}", out.pitch);
        assert!(
            out.throttle > 0.3 && out.throttle < 0.8,
            "hover plus a little climb: {}",
            out.throttle
        );
    }
}
