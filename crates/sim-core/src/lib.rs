//! The CarviWings simulation core, in Rust.
//!
//! A faithful port of `src/sim` from the TypeScript application, module by
//! module, with the same conventions — local ENU world frame (X east, Y north,
//! Z up), body frame X forward / Y left / Z up, quaternions rotating body into
//! world — and the same arithmetic in the same order, so that a step taken here
//! and a step taken there agree to the last few bits. `scripts/rust-parity.mjs`
//! holds them to that.
//!
//! Framework-free and allocation-free in the step functions, like the
//! TypeScript it came from. Rendering stays with CesiumJS: there is no Rust
//! renderer that streams Cesium World Terrain, ion imagery and Google's
//! photorealistic 3D tiles, and replacing one that does with one that does not
//! would cost the world the simulator is flown over.
//!
//! Ported so far — see `crates/sim-core/README.md` for the rest:
//!
//! - `math`: scalar helpers, `Vec3`, `Quat`, the seeded mission RNG
//! - `geo`: WGS84 ⇄ ECEF, the local ENU frame
//! - `flight`: ISA atmosphere, the fixed-wing aerodynamic model and its
//!   force-and-moment integrator
//! - `render`: the display budget that keeps ultrawide screens at frame rate

pub mod ffi;
pub mod flight;
pub mod geo;
pub mod math;
pub mod render;
