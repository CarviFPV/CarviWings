//! WGS84 geodetic ⇄ ECEF. Mirrors `geo/wgs84.ts`.

use crate::math::scalar::{DEG_TO_RAD, RAD_TO_DEG};
use crate::math::Vec3;

pub const WGS84_A: f64 = 6378137.0;
pub const WGS84_F: f64 = 1.0 / 298.257223563;
pub const WGS84_B: f64 = WGS84_A * (1.0 - WGS84_F);
pub const WGS84_E2: f64 = WGS84_F * (2.0 - WGS84_F);
pub const WGS84_EP2: f64 = (WGS84_A * WGS84_A - WGS84_B * WGS84_B) / (WGS84_B * WGS84_B);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geodetic {
    /// Degrees, positive north.
    pub latitude: f64,
    /// Degrees, positive east.
    pub longitude: f64,
    /// Metres above the ellipsoid.
    pub height: f64,
}

pub fn geodetic_to_ecef(latitude_deg: f64, longitude_deg: f64, height: f64) -> Vec3 {
    let lat = latitude_deg * DEG_TO_RAD;
    let lon = longitude_deg * DEG_TO_RAD;
    let sin_lat = lat.sin();
    let cos_lat = lat.cos();
    let sin_lon = lon.sin();
    let cos_lon = lon.cos();
    let n = WGS84_A / (1.0 - WGS84_E2 * sin_lat * sin_lat).sqrt();
    Vec3 {
        x: (n + height) * cos_lat * cos_lon,
        y: (n + height) * cos_lat * sin_lon,
        z: (n * (1.0 - WGS84_E2) + height) * sin_lat,
    }
}

/// Bowring's closed form; sub-millimetre at any altitude a model reaches.
pub fn ecef_to_geodetic(ecef: Vec3) -> Geodetic {
    let Vec3 { x, y, z } = ecef;
    let p = (x * x + y * y).sqrt();
    let longitude = y.atan2(x) * RAD_TO_DEG;

    if p < 1e-9 {
        let sign = if z >= 0.0 { 1.0 } else { -1.0 };
        return Geodetic { latitude: sign * 90.0, longitude, height: z.abs() - WGS84_B };
    }

    let theta = (z * WGS84_A).atan2(p * WGS84_B);
    let sin_theta = theta.sin();
    let cos_theta = theta.cos();
    let lat = (z + WGS84_EP2 * WGS84_B * sin_theta * sin_theta * sin_theta)
        .atan2(p - WGS84_E2 * WGS84_A * cos_theta * cos_theta * cos_theta);
    let sin_lat = lat.sin();
    let n = WGS84_A / (1.0 - WGS84_E2 * sin_lat * sin_lat).sqrt();
    let cos_lat = lat.cos();
    let height = if cos_lat.abs() > 0.2 {
        p / cos_lat - n
    } else {
        z / sin_lat - n * (1.0 - WGS84_E2)
    };
    Geodetic { latitude: lat * RAD_TO_DEG, longitude, height }
}

/// Great-circle distance on the mean sphere, metres.
pub fn haversine_metres(lat_a: f64, lon_a: f64, lat_b: f64, lon_b: f64) -> f64 {
    const R: f64 = 6371008.8;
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

    #[test]
    fn round_trips() {
        for &(lat, lon, h) in &[(46.5, 7.9, 2100.0), (-33.9, 151.2, 12.0), (89.99, 10.0, 500.0), (0.0, -179.0, 0.0)] {
            let g = ecef_to_geodetic(geodetic_to_ecef(lat, lon, h));
            assert!((g.latitude - lat).abs() < 1e-9);
            assert!((g.longitude - lon).abs() < 1e-9);
            assert!((g.height - h).abs() < 1e-3);
        }
    }

    #[test]
    fn a_degree_of_latitude_is_about_111_km() {
        let d = haversine_metres(0.0, 0.0, 1.0, 0.0);
        assert!((d - 111_195.0).abs() < 5.0);
    }
}
