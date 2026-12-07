//! Local East-North-Up frame.
//!
//! Ported from `src/sim/geo/enuFrame.ts`.
//!
//! ## Why this exists
//!
//! Cesium works in Earth-centred, Earth-fixed (ECEF) metres — coordinates in
//! the millions with the interesting digits at the far end of a double.
//! Running a flight model there loses precision and makes every force
//! calculation awkward.
//!
//! Instead each mission builds one ENU frame around its origin, and the
//! entire simulation runs in local metres relative to it:
//!
//! ```text
//! Earth -> Cesium Cartesian (ECEF) -> Local ENU -> Physics
//!
//! X = East, Y = North, Z = Up
//! ```
//!
//! so an aircraft sits at, say, `(350, -120, 280)` rather than
//! `(4331000, 567000, 4633000)`.
//!
//! ## Accuracy note
//!
//! The frame is a true rigid transform, not a flat-Earth approximation:
//! [`EnuFrame::local_to_geographic`] round-trips through ECEF, so latitude,
//! longitude and altitude stay correct out to any mission radius. What *is*
//! approximated is the physics assumption that gravity points along local
//! `-Z` everywhere in the frame; at the 50 km mission radius that is a 0.45
//! degree error, which is far below the fidelity of the aerodynamic model and
//! is the standard trade-off for a local-frame flight simulation.

use crate::geo::wgs84::{ecef_to_geodetic, geodetic_to_ecef, Geodetic};
use crate::math::scalar::DEG_TO_RAD;
use crate::math::vec3::Vec3;

/// Where the local frame is anchored: geographic degrees plus the ellipsoidal
/// height of the origin in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnuFrameOrigin {
    pub latitude: f64,
    pub longitude: f64,
    /// Ellipsoidal height of the frame origin in metres.
    pub height: f64,
}

/// A rigid East-North-Up frame around one mission origin.
#[derive(Debug, Clone, Copy)]
pub struct EnuFrame {
    origin: EnuFrameOrigin,
    /// Frame origin in ECEF metres.
    origin_ecef: Vec3,
    /// ECEF direction of local +X.
    east: Vec3,
    /// ECEF direction of local +Y.
    north: Vec3,
    /// ECEF direction of local +Z.
    up: Vec3,
}

impl EnuFrame {
    pub fn new(origin: EnuFrameOrigin) -> Self {
        let lat = origin.latitude * DEG_TO_RAD;
        let lon = origin.longitude * DEG_TO_RAD;
        let sin_lat = lat.sin();
        let cos_lat = lat.cos();
        let sin_lon = lon.sin();
        let cos_lon = lon.cos();

        Self {
            origin,
            origin_ecef: geodetic_to_ecef(origin.latitude, origin.longitude, origin.height),
            east: Vec3::new(-sin_lon, cos_lon, 0.0),
            north: Vec3::new(-sin_lat * cos_lon, -sin_lat * sin_lon, cos_lat),
            up: Vec3::new(cos_lat * cos_lon, cos_lat * sin_lon, sin_lat),
        }
    }

    pub fn origin(&self) -> EnuFrameOrigin {
        self.origin
    }

    /// Frame origin in ECEF metres.
    pub fn origin_ecef(&self) -> Vec3 {
        self.origin_ecef
    }

    /// ECEF direction of local +X.
    pub fn east(&self) -> Vec3 {
        self.east
    }

    /// ECEF direction of local +Y.
    pub fn north(&self) -> Vec3 {
        self.north
    }

    /// ECEF direction of local +Z.
    pub fn up(&self) -> Vec3 {
        self.up
    }

    /// Rotate a local ENU *direction* into ECEF (no translation).
    pub fn enu_vector_to_ecef(&self, local: Vec3) -> Vec3 {
        self.east * local.x + self.north * local.y + self.up * local.z
    }

    /// Rotate an ECEF *direction* into the local ENU frame (no translation).
    pub fn ecef_vector_to_enu(&self, ecef: Vec3) -> Vec3 {
        Vec3::new(self.east.dot(ecef), self.north.dot(ecef), self.up.dot(ecef))
    }

    /// Local ENU position (metres) to an ECEF position — Cesium's Cartesian3.
    pub fn local_to_ecef(&self, local: Vec3) -> Vec3 {
        self.enu_vector_to_ecef(local) + self.origin_ecef
    }

    /// ECEF position to local ENU metres.
    pub fn ecef_to_local(&self, ecef: Vec3) -> Vec3 {
        self.ecef_vector_to_enu(ecef - self.origin_ecef)
    }

    /// Geographic degrees / ellipsoidal metres to local ENU metres.
    pub fn geographic_to_local(&self, latitude: f64, longitude: f64, height: f64) -> Vec3 {
        self.ecef_to_local(geodetic_to_ecef(latitude, longitude, height))
    }

    /// Local ENU metres to geographic degrees / ellipsoidal metres.
    pub fn local_to_geographic(&self, local: Vec3) -> Geodetic {
        ecef_to_geodetic(self.local_to_ecef(local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::locations::LOCATION_PRESETS;
    use crate::math::vec3;
    use crate::math::vec3::Vec3;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    #[test]
    fn local_enu_frame() {
        let preset = LOCATION_PRESETS[0];
        let frame = EnuFrame::new(EnuFrameOrigin {
            latitude: preset.latitude,
            longitude: preset.longitude,
            height: preset.approximate_terrain_height,
        });

        let origin_local = frame.geographic_to_local(
            preset.latitude,
            preset.longitude,
            preset.approximate_terrain_height,
        );
        assert_close(
            origin_local.length(),
            0.0,
            1e-6,
            "frame origin maps to (0,0,0)",
        );

        // Basis vectors must be orthonormal and right-handed.
        assert_close(frame.east().length(), 1.0, 1e-12, "east is unit length");
        assert_close(frame.north().length(), 1.0, 1e-12, "north is unit length");
        assert_close(frame.up().length(), 1.0, 1e-12, "up is unit length");
        assert_close(
            frame.east().dot(frame.north()),
            0.0,
            1e-12,
            "east . north = 0",
        );
        assert_close(frame.north().dot(frame.up()), 0.0, 1e-12, "north . up = 0");
        let cross = frame.east().cross(frame.north());
        assert_close(
            (cross - frame.up()).length(),
            0.0,
            1e-12,
            "east x north = up",
        );

        // Round-trips across the full 50 km mission radius, including altitude.
        for point in [
            Vec3::new(0.0, 0.0, 500.0),
            Vec3::new(1000.0, -2500.0, 320.0),
            Vec3::new(-35000.0, 12000.0, 4200.0),
            Vec3::new(50000.0, 50000.0, 0.0),
        ] {
            let geo = frame.local_to_geographic(point);
            let back = frame.geographic_to_local(geo.latitude, geo.longitude, geo.height);
            assert_close(
                (point - back).length(),
                0.0,
                1e-6,
                &format!("ENU round-trip at {},{}", point.x, point.y),
            );
        }

        // 1 km east must move longitude, not latitude.
        let east1km = frame.local_to_geographic(Vec3::new(1000.0, 0.0, 0.0));
        assert!(
            east1km.longitude > preset.longitude,
            "moving east increases longitude"
        );
        assert_close(
            east1km.latitude,
            preset.latitude,
            2e-3,
            "moving east barely changes latitude",
        );
        let measured = crate::geo::wgs84::haversine_metres(
            preset.latitude,
            preset.longitude,
            east1km.latitude,
            east1km.longitude,
        );
        // Haversine uses a mean sphere, so it disagrees with the ellipsoid by ~0.3%.
        assert_close(
            measured,
            1000.0,
            5.0,
            "1 km east measures 1 km on the ground",
        );

        // 1 km north must move latitude by roughly 0.009 degrees.
        let north1km = frame.local_to_geographic(Vec3::new(0.0, 1000.0, 0.0));
        assert_close(
            north1km.latitude - preset.latitude,
            0.008993,
            1e-4,
            "1 km north latitude delta",
        );

        // The tangent plane is not flat Earth: a point 50 km out and level in
        // the local frame must sit measurably *above* the ellipsoid because
        // the Earth curves away underneath it.
        let far = frame.local_to_geographic(Vec3::new(50000.0, 0.0, 0.0));
        let drop = far.height - preset.approximate_terrain_height;
        assert!(
            drop > 150.0 && drop < 250.0,
            "50 km tangent-plane curvature accounted for ({drop:.1} m)"
        );

        // Direction rotation must preserve length and be the inverse of itself.
        let dir = vec3::normalize(Vec3::new(0.3, -0.5, 0.81));
        let ecef_dir = frame.enu_vector_to_ecef(dir);
        assert_close(
            ecef_dir.length(),
            1.0,
            1e-12,
            "direction rotation preserves length",
        );
        let back_dir = frame.ecef_vector_to_enu(ecef_dir);
        assert_close(
            (dir - back_dir).length(),
            0.0,
            1e-12,
            "direction rotation round-trips",
        );
    }
}
