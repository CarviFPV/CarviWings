//! Instrument readout for one aircraft.
//!
//! Ported from `src/sim/flight/telemetry.ts`.
//!
//! This is the only shape the HUD ever sees, which keeps the interface
//! entirely insulated from simulation internals. A snapshot is built at HUD
//! refresh rate (a few times a second), never per physics step.

use crate::flight::flight_modes::{FlightMode, RthStage};

/// Everything the instruments and the OSD read, in one plain snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct FlightTelemetry {
    /// True airspeed, m/s.
    pub airspeed: f64,
    /// Speed over the ground, m/s. Differs from airspeed whenever wind blows.
    pub ground_speed: f64,
    /// Altitude above the WGS84 ellipsoid, metres.
    pub altitude: f64,
    /// Height above the terrain directly below, metres.
    pub altitude_agl: f64,
    /// Positive is climbing, m/s.
    pub vertical_speed: f64,
    /// 0..1.
    pub throttle: f64,

    /// Compass degrees, 0 = north.
    pub heading: f64,
    /// Nose-up positive, degrees.
    pub pitch: f64,
    /// Right bank positive, degrees.
    pub roll: f64,

    pub latitude: f64,
    pub longitude: f64,
    /// Terrain elevation below the aircraft, metres above the ellipsoid.
    pub terrain_height: f64,

    /// Wind speed at the aircraft's height, m/s.
    pub wind_speed: f64,
    /// Compass direction the wind blows *from*, degrees.
    pub wind_direction: f64,

    /// True while the video link is range-limited by a transmitter power.
    pub video_link_enabled: bool,
    /// Picture quality on the goggles, 1 clean to 0 snow.
    pub video_quality: f64,
    /// Range at which the picture goes, metres. Infinite when not simulated.
    pub video_range: f64,
    /// Slant range from the ground station to the aircraft, metres.
    pub video_distance: f64,
    /// How long the picture has been gone, seconds.
    pub video_lost_seconds: f64,
    /// How long it may stay gone before the airframe is written off, s.
    pub video_loss_timeout: f64,

    /// Metres to the selected target, when one is selected.
    pub target_distance: Option<f64>,
    /// Compass bearing to the selected target, degrees.
    pub target_bearing: Option<f64>,
    /// How clearly the target can be seen through the weather, 0..1.
    pub target_visibility: Option<f64>,

    // --- Power system ---------------------------------------------------------
    /// True while a pack is being simulated. False is an unlimited flight.
    pub battery_enabled: bool,
    /// Charge remaining, 1 full to 0 flat.
    pub battery_charge: f64,
    /// Pack voltage at the terminals, volts.
    pub battery_voltage: f64,
    /// The same per cell, which is the number a pilot actually reads.
    pub battery_cell_voltage: f64,
    /// What the aircraft is drawing, amps.
    pub battery_current: f64,
    /// Drawn out of the pack so far, mAh.
    pub battery_consumed_mah: f64,
    /// What the pack holds, mAh.
    pub battery_capacity_mah: f64,
    /// Flight left at the present draw, seconds.
    pub battery_endurance_seconds: f64,
    /// True once low voltage has stopped the motor and the wing is a glider.
    pub battery_cut: bool,
    /// True when what is running down is a tank of petrol rather than a pack.
    ///
    /// The gauge is the same gauge — [`battery_charge`](Self::battery_charge)
    /// is how full it is either way — but three of the readings beside it are
    /// electrical and an engine has none of them. The OSD shows litres and
    /// litres an hour in their place, and this is what tells it to.
    pub fuelled: bool,
    /// Petrol left in the tank, litres. Zero on anything electric.
    pub fuel_litres: f64,
    /// What the tank holds, litres.
    pub fuel_capacity_litres: f64,
    /// What the engine is drinking, litres per hour.
    pub fuel_burn_litres_per_hour: f64,

    /// Load factor in g.
    pub load_factor: f64,
    /// True while the wing is past its stall angle.
    pub stalled: bool,

    /// What is left of the airframe after the contacts it has taken, 0..1.
    pub integrity: f64,
    /// True once a mid-air has left a mark the pilot can feel.
    pub damaged: bool,
    /// How much of the control the elevons still have, 0..1.
    pub control_authority: f64,
    /// True once the airframe has stopped flying and is only falling.
    pub disabled: bool,
    /// True while the airframe has not started flying: on its belly sliding
    /// or stopped, or held ready to be thrown.
    pub grounded: bool,
    /// True while a wing is waiting in the launcher's hand for the throttle.
    pub held: bool,
    /// True once it has stopped moving, with the airframe intact.
    pub landed: bool,
    /// Horizontal distance from the mission origin, metres.
    pub distance_from_origin: f64,
    /// True once the aircraft leaves the mission radius.
    pub outside_mission_area: bool,

    // --- Flight controller ----------------------------------------------------
    /// Which stabilisation the sticks are being flown through.
    pub flight_mode: FlightMode,
    /// True while the flight controller is flying the roll axis to a heading.
    pub course_hold: bool,
    /// True while it is flying the pitch axis to a height.
    pub altitude_hold: bool,
    /// True while it is bringing the aircraft home on its own.
    pub return_home: bool,
    /// Which part of the return is being flown, or [`None`] when none is.
    pub rth_stage: Option<RthStage>,
    /// The course being held, degrees. Meaningless unless [`course_hold`].
    pub held_course: f64,
    /// The height being held, metres above the ellipsoid — the same datum as
    /// [`altitude`](Self::altitude), so the two can be read against each
    /// other. Meaningless unless [`altitude_hold`](Self::altitude_hold).
    pub held_altitude: f64,
    /// Horizontal distance back to the launch point, metres.
    pub home_distance: f64,
    /// Compass bearing back to the launch point, degrees.
    pub home_bearing: f64,
}

impl FlightTelemetry {
    /// A telemetry snapshot with nothing flown yet: full pack, clean video,
    /// one g, acro mode.
    pub fn new() -> Self {
        Self {
            airspeed: 0.0,
            ground_speed: 0.0,
            altitude: 0.0,
            altitude_agl: 0.0,
            vertical_speed: 0.0,
            throttle: 0.0,
            heading: 0.0,
            pitch: 0.0,
            roll: 0.0,
            latitude: 0.0,
            longitude: 0.0,
            terrain_height: 0.0,
            wind_speed: 0.0,
            wind_direction: 0.0,
            video_link_enabled: false,
            video_quality: 1.0,
            video_range: f64::INFINITY,
            video_distance: 0.0,
            video_lost_seconds: 0.0,
            video_loss_timeout: 0.0,
            target_distance: None,
            target_bearing: None,
            target_visibility: None,
            battery_enabled: false,
            battery_charge: 1.0,
            battery_voltage: 0.0,
            battery_cell_voltage: 0.0,
            battery_current: 0.0,
            battery_consumed_mah: 0.0,
            battery_capacity_mah: 0.0,
            battery_endurance_seconds: f64::INFINITY,
            battery_cut: false,
            fuelled: false,
            fuel_litres: 0.0,
            fuel_capacity_litres: 0.0,
            fuel_burn_litres_per_hour: 0.0,
            load_factor: 1.0,
            stalled: false,
            integrity: 1.0,
            damaged: false,
            control_authority: 1.0,
            disabled: false,
            grounded: false,
            held: false,
            landed: false,
            distance_from_origin: 0.0,
            outside_mission_area: false,
            flight_mode: FlightMode::Acro,
            course_hold: false,
            altitude_hold: false,
            return_home: false,
            rth_stage: None,
            held_course: 0.0,
            held_altitude: 0.0,
            home_distance: 0.0,
            home_bearing: 0.0,
        }
    }
}

impl Default for FlightTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

/// Cumulative mission statistics, shown on the debrief screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FlightStatistics {
    pub flight_time: f64,
    pub distance_flown: f64,
    pub max_altitude: f64,
    pub max_altitude_agl: f64,
    pub max_airspeed: f64,
    pub average_airspeed: f64,
    pub enemies_destroyed: u32,
    pub collisions: u32,
    pub crashes: u32,
    /// Times the airframe was put down on the ground and survived it.
    pub landings: u32,
}

pub const MS_TO_KMH: f64 = 3.6;

/// A duration as a clock reads it: `mm:ss`.
pub fn format_duration(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as i64;
    let minutes = total / 60;
    let rest = total % 60;
    format!("{minutes:02}:{rest:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_snapshot_reads_like_a_parked_aircraft() {
        let t = FlightTelemetry::new();
        assert_eq!(t.battery_charge, 1.0);
        assert_eq!(t.load_factor, 1.0);
        assert_eq!(t.integrity, 1.0);
        assert_eq!(t.flight_mode, FlightMode::Acro);
        assert_eq!(t.video_range, f64::INFINITY);
        assert!(t.target_distance.is_none());
        assert!(t.rth_stage.is_none());
    }

    #[test]
    fn durations_read_as_clocks() {
        assert_eq!(format_duration(0.0), "00:00");
        assert_eq!(format_duration(5.9), "00:05", "truncated, not rounded");
        assert_eq!(format_duration(65.0), "01:05");
        assert_eq!(format_duration(-3.0), "00:00", "never negative");
        assert_eq!(format_duration(600.0), "10:00");
    }

    #[test]
    fn speeds_convert_the_way_the_osd_shows_them() {
        assert!((10.0 * MS_TO_KMH - 36.0).abs() < 1e-12);
        assert!((25.0 * MS_TO_KMH - 90.0).abs() < 1e-12);
    }
}
