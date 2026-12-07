//! Geographic conversions: WGS84 ellipsoid maths and the local ENU frame.
//!
//! Ported from `src/sim/geo`. Implemented here rather than delegated to
//! Cesium so that the whole simulation layer (coordinates, physics, AI) stays
//! free of any browser-only dependency and can be unit-tested like the rest
//! of the core. Cesium consumes the ECEF values produced here; it is never
//! the source of truth for the simulation.

pub mod enu_frame;
pub mod locations;
pub mod place_picker;
pub mod wgs84;

pub use enu_frame::{EnuFrame, EnuFrameOrigin};
pub use locations::{
    is_valid_latitude, is_valid_longitude, LocationPreset, DEFAULT_MISSION_RADIUS,
    LOCATION_PRESETS, MAX_MISSION_RADIUS, MIN_MISSION_RADIUS, MISSION_RADIUS_STEP,
};
pub use place_picker::{
    clamp_latitude, clamp_spawn_altitude, clamp_start_heading, compass_point, format_coordinates,
    format_heading, format_latitude, format_longitude, normalise_heading, normalise_longitude,
    parse_coordinate_query, place_name_for_pick, point_along_heading, ring_around_degrees,
    short_place_name, GeoPoint, NamedPlace, DEFAULT_START_HEADING_DEG, NAMED_PLACE_RADIUS_METRES,
    SPAWN_ALTITUDE_LIMITS, SPAWN_ALTITUDE_PRESETS, START_HEADING_PRESETS,
};
pub use wgs84::{ecef_to_geodetic, geodetic_to_ecef, haversine_metres, Geodetic};
