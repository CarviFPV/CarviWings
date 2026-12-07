//! How a flight begins.
//!
//! Ported from `src/sim/flight/launch.ts`.
//!
//! Two ways, and the difference between them is where the pilot is standing.
//!
//! Every mission starts the aircraft already flying, some hundreds of metres
//! over the start point, because the mission is what is being flown and the
//! launch is not part of it. The RC ground view is the other way round: the
//! pilot is on the field with the aircraft, so the flight starts where a real
//! one does — nothing moving, the pilot holding a transmitter, and whoever is
//! holding the wing waiting to be told.
//!
//! A launch is not an event, it is a handshake. The throttle comes up first
//! and the wing goes second: a wing thrown at a motor that is not running is
//! a wing in the grass, every time. So a flight on a field opens with the
//! aircraft held — motionless, at head height, nose up, waiting — and
//! [`HAND_LAUNCH_THROTTLE`] on the pilot's own stick is what lets go of it.
//! A multirotor waits the same way and does not need throwing: it sits on the
//! grass until the throttle picks it up off its own rotors.
//!
//! An aeroplane on wheels is the third case, and it is the only one nobody
//! touches: it starts on the surface and the ground model and the pilot do
//! the rest between them — throttle open, roll, rotate, fly.

use crate::flight::atmosphere::SEA_LEVEL_DENSITY;
use crate::flight::config::AircraftConfig;
use crate::flight::ground::ground_contact_for;
use crate::flight::multirotor::hover_throttle;
use crate::flight::physics::stall_speed;
use crate::flight::state::{AircraftState, FlightStatus};
use crate::math::quat::forward_axis;
use crate::math::scalar::{clamp, DEG_TO_RAD};
use crate::math::vec3::Vec3;

/// Height above the ground a wing leaves the launcher's hand, metres.
pub const HAND_LAUNCH_AGL: f64 = 2.0;

/// The climb it is thrown at, degrees.
pub const HAND_LAUNCH_PITCH_DEG: f64 = 20.0;

/// How hard it is thrown, m/s.
///
/// A hand launch is somebody taking two steps and letting go, which is around
/// eleven metres a second whatever is being launched — but a wing that leaves
/// the hand below its stall drops out of the throw instead of climbing away
/// from it, so a heavier airframe gets thrown harder.
pub const HAND_LAUNCH_SPEED: f64 = 11.0;

/// Margin over the stall a wing has to leave the hand with.
const HAND_LAUNCH_STALL_MARGIN: f64 = 1.2;

/// How far up the throttle has to come before the launcher lets go, 0..1.
///
/// Not full: a stick is a physical thing and a pilot who means "go" does not
/// always arrive at the stop. Three quarters is unambiguously power on and is
/// nowhere near anything a pilot does by accident.
pub const HAND_LAUNCH_THROTTLE: f64 = 0.75;

/// Airspeed a mission's aircraft is already flying at when it appears, m/s.
pub const AIRBORNE_LAUNCH_SPEED: f64 = 25.0;

/// The throttle it is holding when it does, 0..1.
pub const AIRBORNE_LAUNCH_THROTTLE: f64 = 0.65;

/// Where a standing pilot's eyes are above the ground under them, metres.
pub const PILOT_EYE_HEIGHT: f64 = 1.7;

/// How far behind the launch point the pilot stands, metres. Not on it:
/// somebody else is holding the aircraft, and the pilot is the one behind
/// them with the transmitter.
pub const PILOT_STANDOFF: f64 = 4.0;

/// The state an airframe is handed the flight in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Launch {
    /// Height above the surface it starts at, metres.
    pub altitude_agl: f64,
    /// Attitude it starts in, degrees, positive nose up.
    pub pitch_deg: f64,
    /// Airspeed it starts with, m/s.
    pub airspeed: f64,
    /// Throttle it starts on, 0..1. This is also where the stick begins.
    pub throttle: f64,
    /// True when it begins resting on the ground rather than flying. An
    /// aircraft that starts on its belly has landed rather than arrived.
    pub grounded: bool,
    /// True when it begins in the launcher's hand rather than in the air.
    /// Not the same as resting on the ground: nothing is under it, and
    /// nothing about it moves until the pilot opens the throttle.
    pub held: bool,
}

/// A flight that begins in the air, which is every mission.
///
/// A wing arrives at a cruise it could have climbed to; a multirotor arrives
/// hanging on its own rotors, because one let go at 25 m/s would be a
/// quadcopter thrown across a field.
pub fn airborne_launch(config: &AircraftConfig, altitude_agl: f64) -> Launch {
    if config.rotor.is_some() {
        return Launch {
            altitude_agl,
            pitch_deg: 0.0,
            airspeed: 0.0,
            throttle: hover_throttle(config, 1.0),
            grounded: false,
            held: false,
        };
    }
    Launch {
        altitude_agl,
        pitch_deg: 0.0,
        airspeed: AIRBORNE_LAUNCH_SPEED,
        throttle: AIRBORNE_LAUNCH_THROTTLE,
        grounded: false,
        held: false,
    }
}

/// A flight that begins on the field the pilot is standing on.
///
/// No airframe is going anywhere until the pilot asks it to, and all of them
/// wait with the throttle where the pilot's stick actually is — which, on a
/// field, is shut.
pub fn ground_launch(config: &AircraftConfig) -> Launch {
    if config.undercarriage.is_some() {
        let contact = ground_contact_for(config);
        return Launch {
            // Standing on its own gear, and nose-up on it: the height and the
            // attitude are the undercarriage's, so the first frame is already
            // the frame it would settle into.
            altitude_agl: contact.rest_height,
            pitch_deg: contact.rest_pitch / DEG_TO_RAD,
            airspeed: 0.0,
            // Shut, which on an aeroplane with an engine is not stopped: it is
            // running, the propeller is turning, and the only reason it is not
            // already moving is that the wheels have not been asked to.
            throttle: 0.0,
            grounded: true,
            held: false,
        };
    }
    if config.rotor.is_some() {
        let contact = ground_contact_for(config);
        return Launch {
            // Resting on its arms rather than hovering over them.
            altitude_agl: contact.rest_height,
            pitch_deg: 0.0,
            airspeed: 0.0,
            throttle: 0.0,
            grounded: true,
            held: false,
        };
    }
    Launch {
        altitude_agl: HAND_LAUNCH_AGL,
        pitch_deg: HAND_LAUNCH_PITCH_DEG,
        // Still in the hand: it has no speed of its own until the throw gives
        // it one, and the throttle is wherever the pilot is holding it.
        airspeed: 0.0,
        throttle: 0.0,
        grounded: false,
        held: true,
    }
}

/// How hard this airframe has to be thrown to fly out of the throw, m/s.
pub fn hand_launch_speed(config: &AircraftConfig) -> f64 {
    (stall_speed(config, SEA_LEVEL_DENSITY, 1.0) * HAND_LAUNCH_STALL_MARGIN).max(HAND_LAUNCH_SPEED)
}

/// One step of a wing waiting in the launcher's hand.
///
/// Nothing about the airframe moves, because somebody is holding it: no
/// aerodynamics, no weight, nothing to fly into and nothing to be blown off
/// by. The motor is the exception, and it is the whole point of the wait — it
/// answers the pilot's stick and spools exactly as it would in the air.
///
/// The height is re-taken from the ground every step rather than remembered:
/// the terrain under a launch point can still be settling while the pilot is
/// getting ready.
///
/// Returns true once the throttle is open enough to be thrown on.
pub fn step_hand_launch(
    state: &mut AircraftState,
    throttle: f64,
    terrain_height: f64,
    dt: f64,
) -> bool {
    state.throttle_command = clamp(throttle, 0.0, 1.0);
    let spool = 1.0 - (-dt / state.config.throttle_lag.max(1e-3)).exp();
    state.throttle += (state.throttle_command - state.throttle) * spool;
    // Cosmetic, and the one moving part on a wing that is being held: a pilot
    // opening the throttle expects to see the propeller answer.
    state.prop_angle =
        (state.prop_angle + state.throttle * 260.0 * dt) % (std::f64::consts::PI * 2.0);

    state.velocity = Vec3::ZERO;
    state.angular_velocity = Vec3::ZERO;
    state.terrain_height = terrain_height;
    state.position.z = terrain_height + HAND_LAUNCH_AGL;
    state.altitude_agl = HAND_LAUNCH_AGL;
    state.airspeed = 0.0;
    state.ground_speed = 0.0;
    state.load_factor = 1.0;
    state.stalled = false;

    state.throttle_command >= HAND_LAUNCH_THROTTLE
}

/// The throw.
///
/// Two steps and let go, along the nose rather than along the horizon: the
/// wing is already sitting at the angle it is thrown at, so where it is
/// pointed is where it goes. From here it is an aircraft like any other.
pub fn release_hand_launch(state: &mut AircraftState) {
    let speed = hand_launch_speed(&state.config);
    let throw = forward_axis(state.orientation);
    state.velocity = throw * speed;
    state.airspeed = speed;
    state.ground_speed = speed;
    state.status = FlightStatus::Flying;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::{CA35_160, FT_C47, PLAYER_WING};
    use crate::flight::ground::ROTOR_GROUND_CONTACT;
    use crate::flight::state::FlightStatus;
    use crate::math::quat::to_heading_pitch_roll;

    #[test]
    fn missions_start_in_the_air_and_fields_start_on_the_ground() {
        // A wing arrives at a cruise it could have climbed to.
        let wing = airborne_launch(&PLAYER_WING, 250.0);
        assert_eq!(wing.altitude_agl, 250.0);
        assert_eq!(wing.airspeed, AIRBORNE_LAUNCH_SPEED);
        assert_eq!(wing.throttle, AIRBORNE_LAUNCH_THROTTLE);
        assert!(!wing.held && !wing.grounded);

        // A multirotor arrives hanging on its own rotors, because one let go
        // at 25 m/s would be a quadcopter thrown across a field.
        let quad = airborne_launch(&CA35_160, 80.0);
        assert_eq!(quad.airspeed, 0.0);
        assert!((quad.throttle - hover_throttle(&CA35_160, 1.0)).abs() < 1e-12);

        // A wing on a field waits in the hand that is going to throw it.
        let held = ground_launch(&PLAYER_WING);
        assert!(held.held && !held.grounded);
        assert_eq!(held.altitude_agl, HAND_LAUNCH_AGL);
        assert_eq!(held.pitch_deg, HAND_LAUNCH_PITCH_DEG);
        assert_eq!(held.airspeed, 0.0, "it has no speed until the throw");

        // A quadcopter rests on its arms...
        let quad_ground = ground_launch(&CA35_160);
        assert!(quad_ground.grounded && !quad_ground.held);
        assert_eq!(quad_ground.altitude_agl, ROTOR_GROUND_CONTACT.rest_height);

        // ...and an aeroplane stands on its gear, nose-up on it.
        let wheeled = ground_launch(&FT_C47);
        assert!(wheeled.grounded);
        let contact = ground_contact_for(&FT_C47);
        assert_eq!(wheeled.altitude_agl, contact.rest_height);
        assert!((wheeled.pitch_deg - contact.rest_pitch / DEG_TO_RAD).abs() < 1e-12);
    }

    #[test]
    fn a_thrown_wing_leaves_the_hand_flying() {
        let mut state = create_state();
        state.status = FlightStatus::Held;
        // The wait: nothing moves, the motor spools, the prop turns.
        assert!(!step_hand_launch(&mut state, 0.5, 100.0, 1.0 / 240.0));
        assert_eq!(state.velocity, Vec3::ZERO);
        assert_eq!(state.angular_velocity, Vec3::ZERO);
        assert!(
            (state.position.z - 102.0).abs() < 1e-12,
            "held at head height"
        );
        assert!(state.throttle > 0.0, "the motor answers the stick");

        // Past the threshold, the throw.
        assert!(step_hand_launch(&mut state, 0.9, 100.0, 1.0 / 240.0));
        release_hand_launch(&mut state);
        assert_eq!(state.status, FlightStatus::Flying);
        let speed = hand_launch_speed(&PLAYER_WING);
        assert!(state.velocity.length() > speed - 1e-9);
        // Along the nose: the wing is already sitting at the throw angle.
        let angles = to_heading_pitch_roll(state.orientation);
        assert!((angles.pitch_deg - HAND_LAUNCH_PITCH_DEG).abs() < 1e-6);
    }

    #[test]
    fn the_throw_is_as_hard_as_the_wing_needs() {
        // The interceptor's stall is about 9.3 m/s; 1.2x that is just over
        // the baseline eleven, so a heavier airframe is thrown harder.
        let speed = hand_launch_speed(&PLAYER_WING);
        assert!(speed > HAND_LAUNCH_SPEED, "stall margin wins: {speed}");
        assert!(speed < HAND_LAUNCH_SPEED * 1.5);
        // The height the terrain sample gives is re-taken every step, so a
        // settling launch point moves the wing with it.
        let mut state = create_state();
        step_hand_launch(&mut state, 0.0, 250.0, 1.0 / 240.0);
        assert!((state.position.z - 252.0).abs() < 1e-12);
        assert_eq!(state.terrain_height, 250.0);
    }

    fn create_state() -> AircraftState {
        use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};
        create_aircraft_state(&AircraftSpawn {
            id: "test".to_string(),
            role: AircraftRole::Player,
            config: PLAYER_WING,
            position: Vec3::ZERO,
            heading_deg: 0.0,
            pitch_deg: Some(HAND_LAUNCH_PITCH_DEG),
            roll_deg: None,
            airspeed: 0.0,
            throttle: 0.0,
            grounded: false,
            held: true,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        })
    }
}
