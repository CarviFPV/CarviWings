//! Aircraft simulation state.
//!
//! Ported from `src/sim/flight/state.ts`.
//!
//! This is the single source of truth for where an aircraft is and what it is
//! doing. The renderer reads it; it never writes to it. Player and enemy
//! aircraft use the identical structure so they can share one flight model.

use crate::flight::config::AircraftConfig;
use crate::flight::damage::{create_damage, AircraftDamage, Warhead};
use crate::flight::powerplant::Powerplant;
use crate::math::quat::{from_heading_pitch_roll, Quat};
use crate::math::rng::Rng;
use crate::math::vec3::Vec3;

/// What an aircraft is doing right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlightStatus {
    Flying,
    /// On its belly and still moving: a landing run, or a take-off roll.
    Sliding,
    /// Down, intact and stopped. The pilot can open the throttle and go
    /// again.
    Landed,
    /// In the launcher's hand, waiting for the throttle.
    ///
    /// A wing has no undercarriage, so it cannot begin a flight by rolling:
    /// it begins one by being thrown, and nobody throws it until the pilot
    /// has the motor running. Until they do it is simply held — nothing
    /// about the airframe moves, and nothing can go wrong with it.
    Held,
    /// Wrecked in the air and on its way down.
    ///
    /// The airframe has lost too much to fly but is still a physical object:
    /// the flight model keeps integrating it, without a pilot and without
    /// control, until it reaches the ground.
    Disabled,
    Crashing,
    Crashed,
    Destroyed,
}

impl FlightStatus {
    /// True while the pilot still has an aircraft: airborne, sliding to a
    /// stop, or sitting on the ground with the motor available.
    ///
    /// The distinction that matters nearly everywhere is "is there still
    /// something to fly", not "are the wheels off" — a wing that has landed
    /// is not a wreck, and the throttle, the control surfaces and the sound
    /// all keep working.
    pub fn is_airworthy(self) -> bool {
        matches!(
            self,
            Self::Flying | Self::Sliding | Self::Landed | Self::Held
        )
    }

    /// True while the aircraft has not started flying: on the ground
    /// undamaged, or still in the hand it is about to be thrown out of.
    ///
    /// What every caller wants from it is the same either way — there is
    /// nothing to stabilise, no attitude to hold and no approach to judge.
    pub fn is_grounded(self) -> bool {
        matches!(self, Self::Sliding | Self::Landed | Self::Held)
    }

    /// True only for the wing waiting in the launcher's hand.
    pub fn is_held(self) -> bool {
        matches!(self, Self::Held)
    }

    /// True once the airframe is gone: a wreck, or destroyed outright.
    pub fn is_wrecked(self) -> bool {
        matches!(
            self,
            Self::Disabled | Self::Crashing | Self::Crashed | Self::Destroyed
        )
    }
}

/// Who an aircraft in the mission is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AircraftRole {
    Player,
    Enemy,
    /// The aircraft a formation is flown on. There is at most one.
    Lead,
    /// Another aircraft holding a slot in the same formation.
    Wingman,
    /// A rival flying the same gate course as the player.
    Racer,
    /// Somebody else's aircraft, sharing the sky over a festival field.
    Festival,
}

/// Where an aircraft is and what it is doing.
#[derive(Debug, Clone)]
pub struct AircraftState {
    pub id: String,
    pub role: AircraftRole,
    pub config: AircraftConfig,

    /// Position in local ENU metres.
    pub position: Vec3,
    /// Ground velocity in local ENU m/s (includes any wind carried by the
    /// air).
    pub velocity: Vec3,
    /// Attitude: rotates body-frame vectors into the local ENU frame.
    pub orientation: Quat,
    /// Angular velocity in the body frame, rad/s.
    pub angular_velocity: Vec3,

    /// Commanded throttle, 0..1.
    pub throttle_command: f64,
    /// Actual motor output after spool lag, 0..1.
    pub throttle: f64,

    pub status: FlightStatus,
    /// Seconds spent in the [`FlightStatus::Crashing`] state.
    pub crash_timer: f64,

    /// What is left of the airframe after the contacts it has taken. Read
    /// every step by the flight model, so a damaged aircraft flies badly
    /// because its aerodynamics are worse rather than because anything is
    /// fighting the pilot.
    pub damage: AircraftDamage,
    /// The motor and the pack, if this aircraft is flying a simulated one.
    ///
    /// [`None`] is not "no motor": it is an aircraft whose electrics are not
    /// being simulated at all, which is every AI contact in the sky and the
    /// player's own wing whenever the pilot has taken the range limit off.
    /// Such an aircraft flies on the thrust its configuration quotes, for as
    /// long as the mission lasts.
    pub powerplant: Option<Powerplant>,
    /// Where this individual airframe's drag acts, in body metres from the
    /// centre of gravity — forward, left and up. Read by the multirotor
    /// model; the axis part is the airframe's, the two across it are this
    /// one aircraft's millimetre of build asymmetry.
    pub drag_centre: Vec3,
    /// The charge on the wing, if this aircraft is carrying one. Mission
    /// equipment rather than an airframe property.
    pub warhead: Option<Warhead>,

    // --- Derived values, refreshed once per physics step ----------------------
    /// True airspeed, m/s.
    pub airspeed: f64,
    /// Speed over the ground, m/s.
    pub ground_speed: f64,
    /// Angle of attack, radians.
    pub angle_of_attack: f64,
    /// Sideslip angle, radians.
    pub sideslip: f64,
    /// Load factor in g.
    pub load_factor: f64,
    /// True while the wing is past its stall angle.
    pub stalled: bool,
    /// Terrain elevation directly below, metres above the ellipsoid.
    pub terrain_height: f64,
    /// Height above terrain, metres.
    pub altitude_agl: f64,
    /// Total propeller revolutions, used purely to spin the rendered prop.
    pub prop_angle: f64,
    /// Elevon deflections in radians, positive trailing edge up. Cosmetic,
    /// like `prop_angle`: the aerodynamic moments come from the control input
    /// directly.
    pub elevon_left: f64,
    pub elevon_right: f64,
}

/// Everything needed to put one aircraft into the world.
#[derive(Debug, Clone)]
pub struct AircraftSpawn {
    pub id: String,
    pub role: AircraftRole,
    pub config: AircraftConfig,
    pub position: Vec3,
    pub heading_deg: f64,
    pub pitch_deg: Option<f64>,
    pub roll_deg: Option<f64>,
    pub airspeed: f64,
    pub throttle: f64,
    /// True for an aircraft that begins resting on the ground rather than
    /// flying — a quadcopter put down on the grass is not reported as having
    /// landed the instant the flight begins.
    pub grounded: bool,
    /// True for an aircraft that begins in the launcher's hand: held at head
    /// height, nose up, motionless, until the pilot opens the throttle.
    pub held: bool,
    /// Fitted by missions that arm their aircraft.
    pub warhead: Option<Warhead>,
    /// The pack and combo aboard. Left out, the electrics are not simulated.
    pub powerplant: Option<Powerplant>,
    /// This airframe's build tolerance, in body metres. Left out, one is
    /// worked out from the aircraft's id, so the same aircraft is always
    /// built the same way and no two of them are built alike.
    pub drag_centre: Option<Vec3>,
}

/// How far off centre an airframe's drag is allowed to act, as a fraction of
/// a rotor arm. A couple of percent of eighty millimetres is a millimetre and
/// a half, which is about what a hand-built quadcopter is out by once the
/// pack is strapped on.
const BUILD_TOLERANCE: f64 = 0.02;

/// The drag centre of one individual airframe.
///
/// Deterministic in the aircraft's id rather than random: a flight replayed
/// from the same mission seed has to come out the same way, and this is
/// exactly the sort of tiny asymmetry that decides which way a dying
/// quadcopter rolls off.
fn build_drag_centre(spawn: &AircraftSpawn) -> Vec3 {
    let Some(rotor) = spawn.config.rotor else {
        return Vec3::ZERO;
    };
    let mut rng = Rng::from_seed(&format!("drag-centre:{}", spawn.id));
    let spread = rotor.arm_length * BUILD_TOLERANCE;
    Vec3::new(
        rng.range(-spread, spread),
        rng.range(-spread, spread),
        rotor.drag_centre_offset,
    )
}

/// Puts a spawn into the world.
pub fn create_aircraft_state(spawn: &AircraftSpawn) -> AircraftState {
    let orientation = from_heading_pitch_roll(
        spawn.heading_deg,
        spawn.pitch_deg.unwrap_or(0.0),
        spawn.roll_deg.unwrap_or(0.0),
    );

    // Launch along the nose so the aircraft starts in trimmed forward flight.
    let heading = spawn.heading_deg * std::f64::consts::PI / 180.0;
    let pitch = spawn.pitch_deg.unwrap_or(0.0) * std::f64::consts::PI / 180.0;
    let velocity = Vec3::new(
        heading.sin() * pitch.cos() * spawn.airspeed,
        heading.cos() * pitch.cos() * spawn.airspeed,
        pitch.sin() * spawn.airspeed,
    );

    AircraftState {
        id: spawn.id.clone(),
        role: spawn.role,
        config: spawn.config,
        position: spawn.position,
        velocity,
        orientation,
        angular_velocity: Vec3::ZERO,
        throttle_command: spawn.throttle,
        throttle: spawn.throttle,
        status: if spawn.held {
            FlightStatus::Held
        } else if spawn.grounded {
            FlightStatus::Landed
        } else {
            FlightStatus::Flying
        },
        crash_timer: 0.0,
        damage: create_damage(),
        powerplant: spawn.powerplant.clone(),
        drag_centre: spawn
            .drag_centre
            .unwrap_or_else(|| build_drag_centre(spawn)),
        warhead: spawn.warhead,
        airspeed: spawn.airspeed,
        ground_speed: spawn.airspeed,
        angle_of_attack: 0.0,
        sideslip: 0.0,
        load_factor: 1.0,
        stalled: false,
        terrain_height: 0.0,
        altitude_agl: 0.0,
        prop_angle: 0.0,
        elevon_left: 0.0,
        elevon_right: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::CA35_160;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    fn spawn(config: AircraftConfig, id: &str) -> AircraftSpawn {
        AircraftSpawn {
            id: id.to_string(),
            role: AircraftRole::Player,
            config,
            position: Vec3::new(100.0, 200.0, 300.0),
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed: 15.0,
            throttle: 0.6,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        }
    }

    #[test]
    fn status_predicates_answer_the_questions_callers_ask() {
        assert!(FlightStatus::Flying.is_airworthy());
        assert!(FlightStatus::Sliding.is_airworthy());
        assert!(FlightStatus::Landed.is_airworthy());
        assert!(FlightStatus::Held.is_airworthy());
        assert!(!FlightStatus::Disabled.is_airworthy());
        assert!(!FlightStatus::Crashed.is_airworthy());

        assert!(FlightStatus::Sliding.is_grounded());
        assert!(FlightStatus::Landed.is_grounded());
        assert!(FlightStatus::Held.is_grounded());
        assert!(!FlightStatus::Flying.is_grounded());

        assert!(FlightStatus::Held.is_held());
        assert!(!FlightStatus::Landed.is_held());

        assert!(FlightStatus::Disabled.is_wrecked());
        assert!(FlightStatus::Crashing.is_wrecked());
        assert!(FlightStatus::Crashed.is_wrecked());
        assert!(FlightStatus::Destroyed.is_wrecked());
        assert!(!FlightStatus::Flying.is_wrecked());
    }

    #[test]
    fn a_spawn_launches_along_its_nose() {
        // Heading north (0 degrees) at 15 m/s: velocity is straight up the
        // meridian, trimmed for forward flight.
        let state = create_aircraft_state(&spawn(crate::flight::config::PLAYER_WING, "north"));
        assert_close(state.velocity.x, 0.0, 1e-12, "north has no east component");
        assert_close(state.velocity.y, 15.0, 1e-12, "north is the +Y axis");
        assert_close(state.velocity.z, 0.0, 1e-12, "level");
        assert_eq!(state.status, FlightStatus::Flying);
        assert_eq!(state.position, Vec3::new(100.0, 200.0, 300.0));

        // Heading east (90 degrees).
        let mut s = spawn(crate::flight::config::PLAYER_WING, "east");
        s.heading_deg = 90.0;
        let state = create_aircraft_state(&s);
        assert_close(state.velocity.x, 15.0, 1e-12, "east is the +X axis");
        assert_close(state.velocity.y, 0.0, 1e-12, "east has no north component");
    }

    #[test]
    fn held_and_grounded_spawns_start_the_way_they_are_described() {
        let mut s = spawn(crate::flight::config::PLAYER_WING, "hand");
        s.held = true;
        assert_eq!(create_aircraft_state(&s).status, FlightStatus::Held);

        let mut s = spawn(crate::flight::config::PLAYER_WING, "grass");
        s.grounded = true;
        assert_eq!(create_aircraft_state(&s).status, FlightStatus::Landed);
    }

    #[test]
    fn drag_centres_are_deterministic_and_id_seeded() {
        // A wing has no rotor and so no drag centre to speak of.
        let wing = create_aircraft_state(&spawn(crate::flight::config::PLAYER_WING, "w1"));
        assert_eq!(wing.drag_centre, Vec3::ZERO);

        // The same quadcopter id builds the same airframe every time...
        let a = create_aircraft_state(&spawn(CA35_160, "quad-1"));
        let b = create_aircraft_state(&spawn(CA35_160, "quad-1"));
        assert_eq!(a.drag_centre, b.drag_centre, "replays come out the same");

        // ...and no two ids are built alike (the asymmetry is tiny but real).
        let c = create_aircraft_state(&spawn(CA35_160, "quad-2"));
        assert_ne!(a.drag_centre, c.drag_centre, "no two airframes are alike");

        // The across-axis spread stays inside the build tolerance, and the
        // axis part is the airframe's own.
        let spread = CA35_160.rotor.unwrap().arm_length * BUILD_TOLERANCE;
        assert!(a.drag_centre.x.abs() <= spread);
        assert!(a.drag_centre.y.abs() <= spread);
        assert_close(
            a.drag_centre.z,
            CA35_160.rotor.unwrap().drag_centre_offset,
            1e-12,
            "the axis offset is the airframe's",
        );
    }
}
