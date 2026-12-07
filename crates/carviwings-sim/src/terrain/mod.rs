//! Terrain sampling — the contract the flight side consumes.
//!
//! Types ported from `src/sim/terrain/types.ts`, and
//! [`line_of_sight`] with them: the sight line the visibility model and the
//! video link share. The terrain *field* itself (grid, cache, settling) is
//! still to come in phase 3; what lives here is the interface the ground model
//! and the collision gating are written against, so those modules can be
//! ported now and filled in later.
//!
//! The implementation is injected: in the browser it wraps the Cesium-backed
//! probe, in the native app it wraps whatever streams tiles. The simulation
//! core never performs I/O itself.

pub mod line_of_sight;

pub use line_of_sight::has_line_of_sight;

use crate::math::vec3::Vec3;

/// A local ENU column to sample terrain elevation for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainQuery {
    pub x: f64,
    pub y: f64,
}

/// Terrain elevation for one aircraft's world.
///
/// Cached, synchronous, allocation-free on the hot path: never performs I/O,
/// and never called from a context that could block a frame.
pub trait TerrainSampler {
    /// True once enough terrain is known to fly over.
    fn ready(&self) -> bool;

    /// Terrain elevation at a local ENU column, metres above the ellipsoid —
    /// the same `z` the aircraft uses, so the hot path never has to run a
    /// geodetic conversion.
    fn height_at(&self, local_x: f64, local_y: f64) -> f64;

    /// True when every grid corner around this column has a real sample.
    ///
    /// Terrain collision is gated on this: a missing sample must never be
    /// mistaken for ground and destroy the aircraft.
    fn has_coverage(&self, local_x: f64, local_y: f64) -> bool;

    /// Refreshes the cache around a position. Cheap; call on a timer, not
    /// per frame.
    fn refresh(&mut self, centre: Vec3, velocity: Vec3, dt: f64);

    /// Number of cells currently cached — surfaced in the debug overlay.
    fn cached_cells(&self) -> usize;
}
