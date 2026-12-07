//! Real-world flight locations.
//!
//! Ported from `src/sim/geo/locations.ts`. Every coordinate below is an
//! actual place on Earth — Cesium streams the imagery and terrain, nothing
//! here is generated.

/// One selectable flight location.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocationPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub region: &'static str,
    pub latitude: f64,
    pub longitude: f64,
    /// Rough terrain elevation at the origin, used only to size the
    /// loading-time altitude guess before the real terrain sample comes back
    /// from Cesium.
    pub approximate_terrain_height: f64,
    pub description: &'static str,
}

pub const LOCATION_PRESETS: &[LocationPreset] = &[
    LocationPreset {
        id: "swiss-alps",
        name: "Swiss Alps",
        region: "Switzerland",
        // Jungfrau / Lauterbrunnen valley.
        latitude: 46.5375,
        longitude: 7.9625,
        approximate_terrain_height: 2400.0,
        description: "High alpine ridges, deep valleys and glacier walls.",
    },
    LocationPreset {
        id: "zurich",
        name: "Zurich",
        region: "Switzerland",
        latitude: 47.3769,
        longitude: 8.5417,
        approximate_terrain_height: 410.0,
        description: "Dense city core along the lake, rolling hills beyond.",
    },
    LocationPreset {
        id: "bern",
        name: "Bern",
        region: "Switzerland",
        latitude: 46.948,
        longitude: 7.4474,
        approximate_terrain_height: 540.0,
        description: "The Aare loop, old town rooftops and open farmland.",
    },
    LocationPreset {
        id: "porto",
        name: "Porto",
        region: "Portugal",
        latitude: 41.1496,
        longitude: -8.6109,
        approximate_terrain_height: 90.0,
        description: "Douro river mouth, bridges and Atlantic coastline.",
    },
    LocationPreset {
        id: "norway-fjords",
        name: "Norway",
        region: "Geiranger",
        latitude: 62.1,
        longitude: 7.2058,
        approximate_terrain_height: 900.0,
        description: "Fjord walls dropping straight into black water.",
    },
    LocationPreset {
        id: "rocky-mountains",
        name: "Rocky Mountains",
        region: "Colorado, USA",
        latitude: 39.1178,
        longitude: -106.4453,
        approximate_terrain_height: 3200.0,
        description: "Wide alpine basins above the tree line.",
    },
    LocationPreset {
        id: "new-york",
        name: "New York",
        region: "USA",
        latitude: 40.7128,
        longitude: -74.006,
        approximate_terrain_height: 10.0,
        description: "Manhattan skyline, rivers and harbour approaches.",
    },
];

/// How far the flight area reaches from the mission origin, metres.
///
/// A range rather than a handful of presets: the area is one number the pilot
/// turns up or down, and half a kilometre either way is a real difference to
/// a course laid out inside it. The floor is a field rather than a region — a
/// model flown line of sight never leaves a 500 m bubble — and the default is
/// the couple of kilometres a normal flight actually covers, so the boundary
/// warning on the OSD means something instead of never arriving.
pub const MIN_MISSION_RADIUS: f64 = 500.0;
pub const MAX_MISSION_RADIUS: f64 = 50_000.0;
pub const MISSION_RADIUS_STEP: f64 = 500.0;
pub const DEFAULT_MISSION_RADIUS: f64 = 2000.0;

/// The mission-radius invariants, checked at compile time. (The TypeScript
/// suite asserts the same things at runtime; in Rust a const assertion is
/// stronger — the crate does not build if they ever stop holding.)
const _: () = {
    // The area a normal flight actually covers, and a floor small enough for
    // a field flown line of sight.
    assert!(DEFAULT_MISSION_RADIUS == 2000.0, "default mission radius");
    assert!(MIN_MISSION_RADIUS == 500.0, "minimum mission radius");
    assert!(
        MIN_MISSION_RADIUS < DEFAULT_MISSION_RADIUS,
        "default sits inside the range"
    );
    assert!(
        DEFAULT_MISSION_RADIUS < MAX_MISSION_RADIUS,
        "default sits inside the range"
    );
    // Every value the slider can reach is a whole step off the floor.
    assert!(
        (DEFAULT_MISSION_RADIUS - MIN_MISSION_RADIUS) % MISSION_RADIUS_STEP == 0.0,
        "the default is a whole number of steps above the minimum"
    );
    assert!(
        (MAX_MISSION_RADIUS - MIN_MISSION_RADIUS) % MISSION_RADIUS_STEP == 0.0,
        "the maximum is a whole number of steps above the minimum"
    );
};

pub fn is_valid_latitude(value: f64) -> bool {
    value.is_finite() && (-90.0..=90.0).contains(&value)
}

pub fn is_valid_longitude(value: f64) -> bool {
    value.is_finite() && (-180.0..=180.0).contains(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinate_validators_reject_out_of_range() {
        assert!(is_valid_latitude(46.5375));
        assert!(is_valid_latitude(-90.0));
        assert!(is_valid_latitude(90.0));
        assert!(!is_valid_latitude(90.1));
        assert!(!is_valid_latitude(f64::NAN));

        assert!(is_valid_longitude(-180.0));
        assert!(is_valid_longitude(180.0));
        assert!(!is_valid_longitude(180.1));
        assert!(!is_valid_longitude(f64::INFINITY));
    }

    #[test]
    fn presets_have_unique_ids_and_sane_coordinates() {
        let mut ids: Vec<&str> = Vec::new();
        for preset in LOCATION_PRESETS {
            assert!(
                !ids.contains(&preset.id),
                "duplicate preset id {}",
                preset.id
            );
            ids.push(preset.id);
            assert!(is_valid_latitude(preset.latitude));
            assert!(is_valid_longitude(preset.longitude));
        }
    }
}
