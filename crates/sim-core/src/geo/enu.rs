//! Local East-North-Up frame. Mirrors `geo/enuFrame.ts`: the whole simulation
//! runs in metres around one mission origin, and only the renderer sees ECEF.

use super::wgs84::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};
use crate::math::scalar::DEG_TO_RAD;
use crate::math::Vec3;

#[derive(Clone, Copy, Debug)]
pub struct EnuFrame {
    pub origin: Geodetic,
    pub origin_ecef: Vec3,
    pub east: Vec3,
    pub north: Vec3,
    pub up: Vec3,
}

impl EnuFrame {
    pub fn new(latitude: f64, longitude: f64, height: f64) -> Self {
        let lat = latitude * DEG_TO_RAD;
        let lon = longitude * DEG_TO_RAD;
        let (sin_lat, cos_lat) = (lat.sin(), lat.cos());
        let (sin_lon, cos_lon) = (lon.sin(), lon.cos());
        EnuFrame {
            origin: Geodetic { latitude, longitude, height },
            origin_ecef: geodetic_to_ecef(latitude, longitude, height),
            east: Vec3::new(-sin_lon, cos_lon, 0.0),
            north: Vec3::new(-sin_lat * cos_lon, -sin_lat * sin_lon, cos_lat),
            up: Vec3::new(cos_lat * cos_lon, cos_lat * sin_lon, sin_lat),
        }
    }

    pub fn enu_vector_to_ecef(&self, local: Vec3) -> Vec3 {
        Vec3 {
            x: self.east.x * local.x + self.north.x * local.y + self.up.x * local.z,
            y: self.east.y * local.x + self.north.y * local.y + self.up.y * local.z,
            z: self.east.z * local.x + self.north.z * local.y + self.up.z * local.z,
        }
    }

    pub fn ecef_vector_to_enu(&self, ecef: Vec3) -> Vec3 {
        Vec3::new(self.east.dot(ecef), self.north.dot(ecef), self.up.dot(ecef))
    }

    pub fn local_to_ecef(&self, local: Vec3) -> Vec3 {
        let v = self.enu_vector_to_ecef(local);
        Vec3::new(v.x + self.origin_ecef.x, v.y + self.origin_ecef.y, v.z + self.origin_ecef.z)
    }

    pub fn ecef_to_local(&self, ecef: Vec3) -> Vec3 {
        self.ecef_vector_to_enu(Vec3::new(
            ecef.x - self.origin_ecef.x,
            ecef.y - self.origin_ecef.y,
            ecef.z - self.origin_ecef.z,
        ))
    }

    pub fn geographic_to_local(&self, latitude: f64, longitude: f64, height: f64) -> Vec3 {
        self.ecef_to_local(geodetic_to_ecef(latitude, longitude, height))
    }

    pub fn local_to_geographic(&self, local: Vec3) -> Geodetic {
        ecef_to_geodetic(self.local_to_ecef(local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_is_zero_and_up_is_up() {
        let frame = EnuFrame::new(46.0, 8.0, 1000.0);
        let o = frame.geographic_to_local(46.0, 8.0, 1000.0);
        assert!(o.length() < 1e-6);
        let above = frame.geographic_to_local(46.0, 8.0, 1100.0);
        assert!((above.z - 100.0).abs() < 1e-6);
        let g = frame.local_to_geographic(Vec3::new(5000.0, -3000.0, 250.0));
        let back = frame.geographic_to_local(g.latitude, g.longitude, g.height);
        assert!((back - Vec3::new(5000.0, -3000.0, 250.0)).length() < 1e-4);
    }
}
