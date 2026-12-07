//! Flight modes, and the parameters a pilot sets them up with.
//!
//! Ported from `src/sim/flight/flightModes.ts`.
//!
//! Everything here is data. It describes what the flight controller is
//! allowed to do — how far it may bank the wing, how fast a stick walks a
//! held course, how a return home decides the height it comes back at — and
//! none of it can move an aircraft on its own.
//!
//! The vocabulary is deliberately the one an INAV wing already uses: manual
//! is the bare airframe, acro holds the rates the sticks ask for, angle
//! self-levels, and RTH brings it home.

use crate::math::scalar::clamp;

/// The basic stick modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlightMode {
    /// The airframe as it is: the sticks are the control surfaces.
    Manual,
    /// The sticks command a rotation rate and the controller holds it, as a
    /// flight controller's acro mode does. Full stick is the aircraft's roll
    /// or pitch rate rather than full elevon.
    Acro,
    /// The sticks command an attitude instead: full roll is the bank limit,
    /// centred sticks level the wing.
    Angle,
}

impl FlightMode {
    /// The modes the interface offers, in order.
    pub const ALL: [FlightMode; 3] = [FlightMode::Manual, FlightMode::Acro, FlightMode::Angle];

    /// The label the interface reads it under.
    pub fn label(self) -> &'static str {
        match self {
            FlightMode::Manual => "Manual",
            FlightMode::Acro => "Acro",
            FlightMode::Angle => "Angle",
        }
    }

    /// Parses a mode name off storage; an unknown name is not a mode.
    pub fn from_name(name: &str) -> Option<FlightMode> {
        match name.to_ascii_uppercase().as_str() {
            "MANUAL" => Some(FlightMode::Manual),
            "ACRO" => Some(FlightMode::Acro),
            "ANGLE" => Some(FlightMode::Angle),
            _ => None,
        }
    }
}

/// How a return home picks the height it comes back at.
///
/// The same four choices INAV offers, and for the same reason: a wing three
/// hundred metres up over a valley and a wing on the deck over a ridge want
/// opposite things from the word "home".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RthAltitudeMode {
    /// Come home at whatever height the return was started at.
    Current,
    /// Climb to the return altitude, but never descend to it.
    AtLeast,
    /// Always fly home at the return altitude, climbing or descending to it.
    Fixed,
    /// Add the return altitude to the height it was at.
    Extra,
}

impl RthAltitudeMode {
    pub const ALL: [RthAltitudeMode; 4] = [
        RthAltitudeMode::AtLeast,
        RthAltitudeMode::Fixed,
        RthAltitudeMode::Current,
        RthAltitudeMode::Extra,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RthAltitudeMode::AtLeast => "At least",
            RthAltitudeMode::Fixed => "Fixed",
            RthAltitudeMode::Current => "Current",
            RthAltitudeMode::Extra => "Extra",
        }
    }

    pub fn from_name(name: &str) -> Option<RthAltitudeMode> {
        match name.to_ascii_uppercase().as_str() {
            "CURRENT" => Some(RthAltitudeMode::Current),
            "AT_LEAST" => Some(RthAltitudeMode::AtLeast),
            "FIXED" => Some(RthAltitudeMode::Fixed),
            "EXTRA" => Some(RthAltitudeMode::Extra),
            _ => None,
        }
    }
}

/// What the aircraft does once it is over home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RthArrival {
    /// Circle overhead and wait for the pilot to take it back.
    Loiter,
    /// Spiral down and put it on the ground.
    Land,
}

impl RthArrival {
    pub const ALL: [RthArrival; 2] = [RthArrival::Loiter, RthArrival::Land];

    pub fn label(self) -> &'static str {
        match self {
            RthArrival::Loiter => "Loiter",
            RthArrival::Land => "Land",
        }
    }

    pub fn from_name(name: &str) -> Option<RthArrival> {
        match name.to_ascii_uppercase().as_str() {
            "LOITER" => Some(RthArrival::Loiter),
            "LAND" => Some(RthArrival::Land),
            _ => None,
        }
    }
}

/// Which part of the return the aircraft is flying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RthStage {
    /// Climbing to the return altitude on the heading it was engaged on.
    Climb,
    /// Pointed at home, holding the return altitude.
    Cruise,
    /// Circling over home.
    Loiter,
    /// Spiralling down onto home.
    Land,
}

impl RthStage {
    pub fn label(self) -> &'static str {
        match self {
            RthStage::Climb => "Climb",
            RthStage::Cruise => "Home",
            RthStage::Loiter => "Loiter",
            RthStage::Land => "Land",
        }
    }
}

/// How the return home is flown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RthSettings {
    pub altitude_mode: RthAltitudeMode,
    /// Return altitude above the ground at home, metres.
    pub altitude_metres: f64,
    /// Climb to the return altitude before turning back. Off, the wing turns
    /// for home immediately and climbs on the way; on, it goes up first —
    /// the only safe answer when the thing between the aircraft and home is a
    /// ridge.
    pub climb_first: bool,
    pub arrival: RthArrival,
    /// Radius of the circle held over home, metres.
    pub loiter_radius_metres: f64,
    /// Airspeed to come home at, m/s.
    pub cruise_speed: f64,
    /// Moving a stick hands the aircraft straight back to the pilot.
    pub allow_stick_override: bool,
}

pub const DEFAULT_RTH_SETTINGS: RthSettings = RthSettings {
    altitude_mode: RthAltitudeMode::AtLeast,
    altitude_metres: 120.0,
    climb_first: true,
    arrival: RthArrival::Loiter,
    loiter_radius_metres: 120.0,
    cruise_speed: 22.0,
    allow_stick_override: true,
};

/// What the pilot has set the flight controller up to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightModeSettings {
    /// The mode a flight starts in.
    pub default_mode: FlightMode,
    /// Hardest bank angle mode and course hold will command, degrees.
    pub max_bank_deg: f64,
    /// Steepest attitude angle mode will command, degrees.
    pub max_pitch_deg: f64,
    /// How fast the roll stick walks a held course, degrees per second.
    pub course_trim_rate: f64,
    /// How fast the pitch stick walks a held altitude, metres per second.
    pub altitude_trim_rate: f64,
    pub rth: RthSettings,
}

pub const DEFAULT_FLIGHT_MODE_SETTINGS: FlightModeSettings = FlightModeSettings {
    default_mode: FlightMode::Acro,
    max_bank_deg: 45.0,
    max_pitch_deg: 25.0,
    course_trim_rate: 45.0,
    altitude_trim_rate: 4.0,
    rth: DEFAULT_RTH_SETTINGS,
};

/// Bounds every parameter is held inside.
///
/// The interface reads them so a slider cannot offer a setting the flight
/// controller would refuse, and [`normalise_flight_mode_settings`] applies
/// the same numbers to anything that arrives from storage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightModeLimits {
    pub max_bank_deg_min: f64,
    pub max_bank_deg_max: f64,
    pub max_pitch_deg_min: f64,
    pub max_pitch_deg_max: f64,
    pub course_trim_rate_min: f64,
    pub course_trim_rate_max: f64,
    pub altitude_trim_rate_min: f64,
    pub altitude_trim_rate_max: f64,
    pub rth_altitude_metres_min: f64,
    pub rth_altitude_metres_max: f64,
    pub rth_loiter_radius_metres_min: f64,
    pub rth_loiter_radius_metres_max: f64,
    pub rth_cruise_speed_min: f64,
    pub rth_cruise_speed_max: f64,
}

pub const FLIGHT_MODE_LIMITS: FlightModeLimits = FlightModeLimits {
    max_bank_deg_min: 15.0,
    max_bank_deg_max: 75.0,
    max_pitch_deg_min: 10.0,
    max_pitch_deg_max: 45.0,
    course_trim_rate_min: 10.0,
    course_trim_rate_max: 120.0,
    altitude_trim_rate_min: 1.0,
    altitude_trim_rate_max: 12.0,
    rth_altitude_metres_min: 20.0,
    rth_altitude_metres_max: 500.0,
    rth_loiter_radius_metres_min: 50.0,
    rth_loiter_radius_metres_max: 500.0,
    rth_cruise_speed_min: 14.0,
    rth_cruise_speed_max: 34.0,
};

/// Settings exactly as storage handed them back: every field optional, mode
/// names unparsed. Settings outlive the version of the simulator that wrote
/// them, and an unknown mode name or a hand-edited kilometre of return
/// altitude has to fall back rather than reach the flight controller.
#[derive(Debug, Clone, Default)]
pub struct StoredFlightModeSettings {
    pub default_mode: Option<String>,
    pub max_bank_deg: Option<f64>,
    pub max_pitch_deg: Option<f64>,
    pub course_trim_rate: Option<f64>,
    pub altitude_trim_rate: Option<f64>,
    pub rth: Option<StoredRthSettings>,
}

#[derive(Debug, Clone, Default)]
pub struct StoredRthSettings {
    pub altitude_mode: Option<String>,
    pub altitude_metres: Option<f64>,
    pub climb_first: Option<bool>,
    pub arrival: Option<String>,
    pub loiter_radius_metres: Option<f64>,
    pub cruise_speed: Option<f64>,
    pub allow_stick_override: Option<bool>,
}

fn number(value: Option<f64>, fallback: f64, min: f64, max: f64) -> f64 {
    value
        .filter(|v| v.is_finite())
        .map_or(fallback, |v| clamp(v, min, max))
}

/// Repairs settings loaded from storage.
pub fn normalise_flight_mode_settings(stored: &StoredFlightModeSettings) -> FlightModeSettings {
    let limits = &FLIGHT_MODE_LIMITS;
    let defaults = &DEFAULT_FLIGHT_MODE_SETTINGS;
    let rth = stored.rth.as_ref();
    let rth_defaults = &defaults.rth;

    FlightModeSettings {
        default_mode: stored
            .default_mode
            .as_deref()
            .and_then(FlightMode::from_name)
            .unwrap_or(defaults.default_mode),
        max_bank_deg: number(
            stored.max_bank_deg,
            defaults.max_bank_deg,
            limits.max_bank_deg_min,
            limits.max_bank_deg_max,
        ),
        max_pitch_deg: number(
            stored.max_pitch_deg,
            defaults.max_pitch_deg,
            limits.max_pitch_deg_min,
            limits.max_pitch_deg_max,
        ),
        course_trim_rate: number(
            stored.course_trim_rate,
            defaults.course_trim_rate,
            limits.course_trim_rate_min,
            limits.course_trim_rate_max,
        ),
        altitude_trim_rate: number(
            stored.altitude_trim_rate,
            defaults.altitude_trim_rate,
            limits.altitude_trim_rate_min,
            limits.altitude_trim_rate_max,
        ),
        rth: RthSettings {
            altitude_mode: rth
                .and_then(|r| r.altitude_mode.as_deref())
                .and_then(RthAltitudeMode::from_name)
                .unwrap_or(rth_defaults.altitude_mode),
            altitude_metres: number(
                rth.and_then(|r| r.altitude_metres),
                rth_defaults.altitude_metres,
                limits.rth_altitude_metres_min,
                limits.rth_altitude_metres_max,
            ),
            climb_first: rth
                .and_then(|r| r.climb_first)
                .unwrap_or(rth_defaults.climb_first),
            arrival: rth
                .and_then(|r| r.arrival.as_deref())
                .and_then(RthArrival::from_name)
                .unwrap_or(rth_defaults.arrival),
            loiter_radius_metres: number(
                rth.and_then(|r| r.loiter_radius_metres),
                rth_defaults.loiter_radius_metres,
                limits.rth_loiter_radius_metres_min,
                limits.rth_loiter_radius_metres_max,
            ),
            cruise_speed: number(
                rth.and_then(|r| r.cruise_speed),
                rth_defaults.cruise_speed,
                limits.rth_cruise_speed_min,
                limits.rth_cruise_speed_max,
            ),
            allow_stick_override: rth
                .and_then(|r| r.allow_stick_override)
                .unwrap_or(rth_defaults.allow_stick_override),
        },
    }
}

/// The height a return home should be flown at, in the local vertical frame.
///
/// `current_z` is where the aircraft was when the return was engaged and
/// `home_ground_z` the terrain height under home, so "at least 120 m" means
/// 120 above the field rather than 120 above wherever the pilot happened to
/// be.
pub fn return_altitude(rth: &RthSettings, current_z: f64, home_ground_z: f64) -> f64 {
    let over_home = home_ground_z + rth.altitude_metres;
    match rth.altitude_mode {
        RthAltitudeMode::Current => current_z,
        RthAltitudeMode::Fixed => over_home,
        RthAltitudeMode::Extra => current_z + rth.altitude_metres,
        RthAltitudeMode::AtLeast => current_z.max(over_home),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_returns_mean_what_they_say() {
        let mut rth = DEFAULT_RTH_SETTINGS;
        // Engaged at 300 m, home field at 100 m, return altitude 120 m.
        assert!(
            (return_altitude(&rth, 300.0, 100.0) - 300.0).abs() < 1e-12,
            "current"
        );
        rth.altitude_mode = RthAltitudeMode::Fixed;
        assert!(
            (return_altitude(&rth, 300.0, 100.0) - 220.0).abs() < 1e-12,
            "fixed"
        );
        rth.altitude_mode = RthAltitudeMode::Extra;
        assert!(
            (return_altitude(&rth, 300.0, 100.0) - 420.0).abs() < 1e-12,
            "extra"
        );
        rth.altitude_mode = RthAltitudeMode::AtLeast;
        // "At least 120" is 120 above the *field*, not above wherever the
        // pilot happened to be: 220 m here, and 300 when already higher.
        assert!(
            (return_altitude(&rth, 50.0, 100.0) - 220.0).abs() < 1e-12,
            "climbs to it"
        );
        assert!(
            (return_altitude(&rth, 300.0, 100.0) - 300.0).abs() < 1e-12,
            "never descends to it"
        );
    }

    #[test]
    fn stored_settings_are_repaired_not_trusted() {
        let stored = StoredFlightModeSettings {
            default_mode: Some("turbo".to_string()),
            max_bank_deg: Some(200.0),
            max_pitch_deg: Some(f64::NAN),
            course_trim_rate: None,
            altitude_trim_rate: Some(-5.0),
            rth: Some(StoredRthSettings {
                altitude_mode: Some("fixed".to_string()),
                altitude_metres: Some(5000.0),
                climb_first: None,
                arrival: Some("land".to_string()),
                ..Default::default()
            }),
        };
        let repaired = normalise_flight_mode_settings(&stored);
        assert_eq!(
            repaired.default_mode,
            FlightMode::Acro,
            "unknown mode is not a mode"
        );
        assert_eq!(repaired.max_bank_deg, FLIGHT_MODE_LIMITS.max_bank_deg_max);
        assert_eq!(
            repaired.max_pitch_deg,
            DEFAULT_FLIGHT_MODE_SETTINGS.max_pitch_deg
        );
        assert_eq!(
            repaired.course_trim_rate,
            DEFAULT_FLIGHT_MODE_SETTINGS.course_trim_rate
        );
        assert_eq!(
            repaired.altitude_trim_rate,
            FLIGHT_MODE_LIMITS.altitude_trim_rate_min
        );
        assert_eq!(
            repaired.rth.altitude_mode,
            RthAltitudeMode::Fixed,
            "case-insensitive"
        );
        assert_eq!(
            repaired.rth.altitude_metres,
            FLIGHT_MODE_LIMITS.rth_altitude_metres_max
        );
        assert_eq!(repaired.rth.arrival, RthArrival::Land);
        assert!(
            repaired.rth.climb_first,
            "missing falls back to the default"
        );
    }

    #[test]
    fn the_interface_reads_its_labels() {
        assert_eq!(FlightMode::Acro.label(), "Acro");
        assert_eq!(RthAltitudeMode::AtLeast.label(), "At least");
        assert_eq!(RthArrival::Loiter.label(), "Loiter");
        // The stage the instruments show while flying home reads "Home".
        assert_eq!(RthStage::Cruise.label(), "Home");
        assert_eq!(FlightMode::ALL.len(), 3);
        assert_eq!(RthAltitudeMode::ALL.len(), 4);
    }
}
