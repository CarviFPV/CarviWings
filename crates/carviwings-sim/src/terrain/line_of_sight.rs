//! Straight-line terrain occlusion.
//!
//! Ported from `src/sim/terrain/lineOfSight.ts`.
//!
//! Shared by everything that has to know whether one point can see another: the
//! visibility model the pilot and the enemy AI look through, and the video link
//! the picture comes back over. Sampled from the cached elevation field, so it
//! performs no I/O and can be called freely from the simulation.
//!
//! Columns with no sampled terrain count as clear. Missing data is missing
//! data, not a mountain — the same rule collision works under.

use crate::math::vec3::Vec3;
use crate::terrain::TerrainSampler;

/// Points sampled along a sight line when testing terrain.
pub const LINE_OF_SIGHT_SAMPLES: usize = 14;

/// True when terrain does not block the straight line between two points.
pub fn has_line_of_sight(terrain: &dyn TerrainSampler, from: Vec3, to: Vec3) -> bool {
    let delta = to - from;
    if delta.length() < 1.0 {
        return true;
    }

    for i in 1..LINE_OF_SIGHT_SAMPLES {
        let t = i as f64 / LINE_OF_SIGHT_SAMPLES as f64;
        let point = from + delta * t;
        if !terrain.has_coverage(point.x, point.y) {
            continue;
        }
        if terrain.height_at(point.x, point.y) > point.z {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::vec3::Vec3;

    /// A ridge running east-west at y = 500, everything else at sea level.
    struct Ridge;

    impl TerrainSampler for Ridge {
        fn ready(&self) -> bool {
            true
        }
        fn height_at(&self, _: f64, y: f64) -> f64 {
            if (y - 500.0).abs() < 150.0 {
                900.0
            } else {
                0.0
            }
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            true
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    /// Terrain that is nowhere at all.
    struct Void;

    impl TerrainSampler for Void {
        fn ready(&self) -> bool {
            false
        }
        fn height_at(&self, _: f64, _: f64) -> f64 {
            0.0
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            false
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    #[test]
    fn a_ridge_blocks_what_stands_behind_it() {
        let terrain = Ridge;
        // Two points on the near side, level with each other: clear.
        assert!(has_line_of_sight(
            &terrain,
            Vec3::new(0.0, 0.0, 100.0),
            Vec3::new(0.0, 300.0, 100.0)
        ));
        // One on each side of the ridge, low down: blocked by 900 m of hill.
        assert!(!has_line_of_sight(
            &terrain,
            Vec3::new(0.0, 0.0, 100.0),
            Vec3::new(0.0, 800.0, 100.0)
        ));
        // The same pair, high above the ridge: clear again.
        assert!(has_line_of_sight(
            &terrain,
            Vec3::new(0.0, 0.0, 1000.0),
            Vec3::new(0.0, 800.0, 1000.0)
        ));
    }

    #[test]
    fn missing_data_is_not_a_mountain() {
        // Columns with no sampled terrain count as clear, so a sight line over
        // unsampled ground is never blocked by data that is not there.
        assert!(has_line_of_sight(
            &Void,
            Vec3::new(0.0, 0.0, 100.0),
            Vec3::new(0.0, 800.0, 10.0)
        ));
    }

    #[test]
    fn points_close_enough_together_are_trivially_clear() {
        // Under a metre apart there is nothing to occlude — even standing
        // right on the ridge.
        assert!(has_line_of_sight(
            &Ridge,
            Vec3::new(0.0, 499.0, 100.0),
            Vec3::new(0.5, 499.3, 100.2)
        ));
    }
}
