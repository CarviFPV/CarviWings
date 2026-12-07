//! Solar position.
//!
//! Ported from `src/sim/environment/solar.ts`.
//!
//! The simulation needs to know how much daylight there is: it drives
//! detection ranges, exposure and whether the stars are out. Cesium computes
//! its own sun for rendering, but the gameplay side must not have to ask a
//! renderer what time it is, so the elevation is computed here from first
//! principles.
//!
//! Low-precision NOAA solar position — accurate to a fraction of a degree,
//! which is far better than a visibility model needs.

use crate::math::scalar::{clamp, DEG_TO_RAD, RAD_TO_DEG};
use crate::time::Instant;

/// Days since the J2000.0 epoch for a UTC instant.
pub fn julian_centuries_since_j2000(instant: Instant) -> f64 {
    instant.unix_ms() as f64 / 86_400_000.0 + 2_440_587.5 - 2_451_545.0
}

/// Where the sun is, in the three numbers the scene and the detection model
/// ask for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolarPosition {
    /// Degrees above the horizon; negative when the sun has set.
    pub elevation: f64,
    /// Compass degrees, 0 = north.
    pub azimuth: f64,
    /// Solar declination in degrees.
    pub declination: f64,
}

pub fn solar_position(latitude: f64, longitude: f64, instant: Instant) -> SolarPosition {
    let n = julian_centuries_since_j2000(instant);

    // Mean longitude and mean anomaly of the sun. JavaScript's `%` keeps the
    // dividend's sign, and Rust's remainder does the same, so a date either
    // side of the epoch lands on the same numbers in both.
    let mean_longitude = (280.46 + 0.985_647_4 * n) % 360.0;
    let mean_anomaly = ((357.528 + 0.985_600_3 * n) % 360.0) * DEG_TO_RAD;

    // Ecliptic longitude, corrected for the equation of centre.
    let ecliptic_longitude =
        (mean_longitude + 1.915 * mean_anomaly.sin() + 0.02 * (2.0 * mean_anomaly).sin())
            * DEG_TO_RAD;

    let obliquity = (23.439 - 0.000_000_4 * n) * DEG_TO_RAD;

    let declination = (obliquity.sin() * ecliptic_longitude.sin()).asin();
    let right_ascension =
        (obliquity.cos() * ecliptic_longitude.sin()).atan2(ecliptic_longitude.cos());

    // Greenwich mean sidereal time, then the local hour angle.
    let gmst_hours = (18.697_374_558 + 24.065_709_824_419_08 * n) % 24.0;
    let local_sidereal_degrees = gmst_hours * 15.0 + longitude;
    let mut hour_angle = (local_sidereal_degrees - right_ascension * RAD_TO_DEG) % 360.0;
    if hour_angle > 180.0 {
        hour_angle -= 360.0;
    }
    if hour_angle < -180.0 {
        hour_angle += 360.0;
    }
    let hour_angle_rad = hour_angle * DEG_TO_RAD;

    let lat = latitude * DEG_TO_RAD;
    let sin_elevation =
        lat.sin() * declination.sin() + lat.cos() * declination.cos() * hour_angle_rad.cos();
    let elevation = clamp(sin_elevation, -1.0, 1.0).asin();

    let azimuth = (-hour_angle_rad.sin())
        .atan2(declination.tan() * lat.cos() - lat.sin() * hour_angle_rad.cos());

    SolarPosition {
        elevation: elevation * RAD_TO_DEG,
        azimuth: (azimuth * RAD_TO_DEG + 360.0) % 360.0,
        declination: declination * RAD_TO_DEG,
    }
}

/// Daylight as a 0..1 factor.
///
/// Ramps across the civil twilight band rather than switching at the horizon,
/// so exposure and detection ranges change smoothly through dawn and dusk.
pub fn daylight_factor(elevation_degrees: f64) -> f64 {
    clamp((elevation_degrees + 6.0) / 12.0, 0.0, 1.0)
}

/// The UTC instant at which a given local solar hour occurs on a date.
///
/// Uses the longitude offset rather than a civil timezone: the simulator
/// cares where the sun is, not what a clock on the ground would say.
pub fn utc_for_local_solar_hour(longitude: f64, local_hour: f64, reference: Instant) -> Instant {
    let (year, month, day) = reference.calendar_date();
    let midnight = Instant::from_calendar(year, month, day);
    let utc_hour = local_hour - longitude / 15.0;
    midnight.plus_hours(utc_hour)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn instant(year: i32, month: u32, day: u32, hour: f64) -> Instant {
        Instant::from_calendar(year, month, day).plus_hours(hour)
    }

    #[test]
    fn the_sun_stands_where_the_season_and_the_hour_put_it() {
        // On the equinox the sun stands almost overhead at the equator at noon.
        let overhead = solar_position(0.0, 0.0, instant(2025, 3, 20, 12.0));
        assert!(
            overhead.elevation > 85.0,
            "equinox noon at the equator is near vertical ({:.1} deg)",
            overhead.elevation
        );
        assert!(
            (overhead.declination).abs() < 1.0,
            "equinox declination is near zero"
        );

        let midnight = solar_position(0.0, 0.0, instant(2025, 3, 20, 0.0));
        assert!(
            midnight.elevation < -85.0,
            "equinox midnight is the far side of the Earth ({:.1} deg)",
            midnight.elevation
        );

        // Solstice declinations bracket the tropics.
        assert!(
            (solar_position(0.0, 0.0, instant(2025, 6, 21, 12.0)).declination - 23.4).abs() < 0.4,
            "June solstice declination"
        );
        assert!(
            (solar_position(0.0, 0.0, instant(2025, 12, 21, 12.0)).declination + 23.4).abs() < 0.4,
            "December solstice declination"
        );

        // Midnight sun and polar night, which only come out right if the hour
        // angle and declination are both correct.
        assert!(
            solar_position(78.0, 15.0, instant(2025, 6, 21, 23.0)).elevation > 0.0,
            "the sun is up at midnight over Svalbard in June"
        );
        assert!(
            solar_position(-78.0, 15.0, instant(2025, 6, 21, 12.0)).elevation < 0.0,
            "and down at noon in the Antarctic in June"
        );
    }

    #[test]
    fn longitude_and_the_clock_agree() {
        // Moving 15 degrees east is worth exactly one hour.
        let at_greenwich = solar_position(45.0, 0.0, instant(2025, 3, 20, 12.0));
        let east_an_hour_earlier = solar_position(45.0, 15.0, instant(2025, 3, 20, 11.0));
        assert!(
            (east_an_hour_earlier.elevation - at_greenwich.elevation).abs() < 0.2,
            "15 degrees of longitude equals one hour of rotation"
        );

        // Local solar noon really is the peak of the day.
        let noon = utc_for_local_solar_hour(7.9625, 12.0, instant(2025, 3, 20, 12.0));
        let peak = solar_position(46.5375, 7.9625, noon).elevation;
        for offset_hours in [-3.0, -1.0, 1.0, 3.0] {
            let other = solar_position(46.5375, 7.9625, noon.plus_hours(offset_hours)).elevation;
            assert!(
                other < peak,
                "the sun is lower {offset_hours}h from local solar noon"
            );
        }

        assert_eq!(
            utc_for_local_solar_hour(0.0, 12.0, instant(2025, 3, 20, 12.0))
                .hour_minute()
                .0,
            12,
            "local solar noon at Greenwich is 12:00 UTC"
        );
        assert_eq!(
            utc_for_local_solar_hour(15.0, 12.0, instant(2025, 3, 20, 12.0))
                .hour_minute()
                .0,
            11,
            "local solar noon 15 degrees east is 11:00 UTC"
        );
    }

    #[test]
    fn daylight_ramps_across_the_twilight_band() {
        assert!(
            (daylight_factor(20.0) - 1.0).abs() < 1e-9,
            "high sun is full daylight"
        );
        assert!(
            (daylight_factor(-20.0)).abs() < 1e-9,
            "well below the horizon is night"
        );
        assert!(
            (daylight_factor(0.0) - 0.5).abs() < 1e-9,
            "the horizon is halfway"
        );
        let twilight = daylight_factor(-3.0);
        assert!(
            twilight > 0.0 && twilight < 0.5,
            "civil twilight is partial light"
        );
    }
}
