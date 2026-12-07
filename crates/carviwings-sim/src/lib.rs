//! The CarviWings simulation core, in Rust.
//!
//! This crate is the target of the staged rewrite described in
//! `docs/rust-rewrite.md`: every module of `src/sim` that is free of browser
//! and Cesium dependencies is being ported here, one module at a time, with
//! the TypeScript test suite mirrored as Rust unit tests.
//!
//! # Conventions (identical to the TypeScript original)
//!
//! * **World frame** — local East-North-Up, right-handed:
//!   `X = East, Y = North, Z = Up`. Every mission builds one [`geo::EnuFrame`]
//!   around its origin and the whole simulation runs in local metres, never in
//!   Earth-centred coordinates.
//! * **Body frame** — right-handed, `X x Y = Z`:
//!   `X = forward (nose), Y = left (port wing), Z = up (canopy)`.
//! * **Attitude quaternions** rotate body-frame vectors *into* the world
//!   frame. Rotations follow the right-hand rule about the body axes, which
//!   gives the documented sign flips: `+X` roll-right, `+Y` pitch-down,
//!   `+Z` yaw-left. [`math::quat::angular_velocity_from_commands`] is the one
//!   place that converts pilot-facing commands into that convention.
//! * **Units** — metres, metres per second, radians per second internally;
//!   degrees only at the boundaries the pilot touches.
//! * **Determinism** — everything that affects gameplay draws from
//!   [`math::rng::Rng`], never from the system clock or OS entropy, so a
//!   mission seed reproduces exactly.
//!
//! All maths runs in 64-bit floats (`glam::DVec3` / `glam::DQuat`) to match
//! the JavaScript original bit for bit; the TypeScript test tolerances
//! (down to 1e-12) are kept as Rust assertions.

pub mod ai;
pub mod environment;
pub mod flight;
pub mod geo;
pub mod input;
pub mod math;
pub mod terrain;
pub mod time;
