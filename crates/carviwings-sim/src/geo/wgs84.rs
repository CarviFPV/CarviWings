//! WGS84 geodetic <-> ECEF conversions.
//!
//! Ported from `src/sim/geo/wgs84.ts`.

use crate::math::scalar::{DEG_TO_RAD, RAD_TO_DEG};
use crate::math::vec3::Vec3;

/// Semi-major axis in metres.
pub const WGS84_A: f64 = 6_378_137.0;
/// Flattening.
pub const WGS84_F: f64 = 1.0 / 298.257_223_563;
/// Semi-minor axis in metres.
pub const WGS84_B: f64 = WGS84_A * (1.0 - WGS84_F);
/// First eccentricity squared.
pub const WGS84_E2: f64 = WGS84_F * (2.0 - WGS84_F);
/// Second eccentricity squared.
pub const WGS84_EP2: f64 = (WGS84_A * WGS84_A - WGS84_B * WGS84_B) / (WGS84_B * WGS84_B);

/// A position on the ellipsoid: degrees of latitude and longitude, metres of
/// height above the WGS84 surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geodetic {
    /// Degrees, positive north.
    pub latitude: f64,
    /// Degrees, positive east.
    pub longitude: f64,
    /// Metres above the WGS84 ellipsoid.
    pub height: f64,
}

/// Geodetic (degrees, metres) to Earth-centred Earth-fixed metres.
pub fn geodetic_to_ecef(latitude_deg: f64, longitude_deg: f64, height: f64) -> Vec3 {
    let lat = latitude_deg * DEG_TO_RAD;
    let lon = longitude_deg * DEG_TO_RAD;
    let sin_lat = lat.sin();
    let cos_lat = lat.cos();
    let sin_lon = lon.sin();
    let cos_lon = lon.cos();

    // Radius of curvature in the prime vertical.
    let n = WGS84_A / (1.0 - WGS84_E2 * sin_lat * sin_lat).sqrt();

    Vec3::new(
        (n + height) * cos_lat * cos_lon,
        (n + height) * cos_lat * sin_lon,
        (n * (1.0 - WGS84_E2) + height) * sin_lat,
    )
}

/// ECEF metres to geodetic degrees/metres using Bowring's closed-form
/// solution, which is accurate to well under a millimetre for any altitude a
/// light aircraft will reach.
pub fn ecef_to_geodetic(ecef: Vec3) -> Geodetic {
    let Vec3 { x, y, z } = ecef;
    let p = (x * x + y * y).sqrt();
    let longitude = y.atan2(x) * RAD_TO_DEG;

    if p < 1e-9 {
        // On the polar axis.
        let sign = if z >= 0.0 { 1.0 } else { -1.0 };
        return Geodetic {
            latitude: sign * 90.0,
            longitude,
            height: z.abs() - WGS84_B,
        };
    }

    let theta = (z * WGS84_A).atan2(p * WGS84_B);
    let sin_theta = theta.sin();
    let cos_theta = theta.cos();

    let lat = (z + WGS84_EP2 * WGS84_B * sin_theta * sin_theta * sin_theta)
        .atan2(p - WGS84_E2 * WGS84_A * cos_theta * cos_theta * cos_theta);
    let sin_lat = lat.sin();
    let n = WGS84_A / (1.0 - WGS84_E2 * sin_lat * sin_lat).sqrt();

    // Near the poles `cos(lat)` collapses, so switch to the z-based form.
    let cos_lat = lat.cos();
    let height = if cos_lat.abs() > 0.2 {
        p / cos_lat - n
    } else {
        z / sin_lat - n * (1.0 - WGS84_E2)
    };

    Geodetic {
        latitude: lat * RAD_TO_DEG,
        longitude,
        height,
    }
}

/// Great-circle distance in metres between two geographic points, using the
/// mean Earth radius. Used for map/minimap scale and range readouts where
/// ellipsoidal precision is irrelevant.
pub fn haversine_metres(lat_a: f64, lon_a: f64, lat_b: f64, lon_b: f64) -> f64 {
    const R: f64 = 6_371_008.8;
    let d_lat = (lat_b - lat_a) * DEG_TO_RAD;
    let d_lon = (lon_b - lon_a) * DEG_TO_RAD;
    let a = (d_lat / 2.0).sin() * (d_lat / 2.0).sin()
        + (lat_a * DEG_TO_RAD).cos()
            * (lat_b * DEG_TO_RAD).cos()
            * (d_lon / 2.0).sin()
            * (d_lon / 2.0).sin();
    2.0 * R * a.sqrt().min(1.0).asin()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::locations::LOCATION_PRESETS;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    #[test]
    fn wgs84() {
        // Reference: a point on the equator at the prime meridian sits on the
        // semi-major axis.
        let equator = geodetic_to_ecef(0.0, 0.0, 0.0);
        assert_close(equator.x, 6_378_137.0, 1e-6, "equator/prime meridian x = a");
        assert_close(equator.y, 0.0, 1e-6, "equator/prime meridian y = 0");
        assert_close(equator.z, 0.0, 1e-6, "equator/prime meridian z = 0");

        // North pole sits on the semi-minor axis.
        let pole = geodetic_to_ecef(90.0, 0.0, 0.0);
        assert_close(pole.z, 6_356_752.314_245, 1e-4, "north pole z = b");

        for preset in LOCATION_PRESETS {
            let height = preset.approximate_terrain_height;
            let ecef = geodetic_to_ecef(preset.latitude, preset.longitude, height);
            let back = ecef_to_geodetic(ecef);
            assert_close(
                back.latitude,
                preset.latitude,
                1e-8,
                &format!("{} latitude round-trip", preset.name),
            );
            assert_close(
                back.longitude,
                preset.longitude,
                1e-8,
                &format!("{} longitude round-trip", preset.name),
            );
            assert_close(
                back.height,
                height,
                1e-4,
                &format!("{} height round-trip", preset.name),
            );
        }
    }

    #[test]
    fn haversine_measures_ground_distance() {
        // One degree of latitude is about 111 km on the mean sphere.
        let d = haversine_metres(0.0, 0.0, 1.0, 0.0);
        assert_close(d, 111_194.9, 100.0, "one degree of latitude");
        // Same point twice is zero.
        assert_close(
            haversine_metres(47.0, 8.0, 47.0, 8.0),
            0.0,
            1e-9,
            "zero distance",
        );
    }
}
