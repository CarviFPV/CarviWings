//! Foundational maths shared by every simulation module.
//!
//! Ported from `src/sim/math`. The TypeScript original is a hand-rolled,
//! allocation-free vector library; in Rust the vector and quaternion types
//! come from [`glam`] (64-bit variants, `DVec3`/`DQuat`) and this module adds
//! only what the simulation actually needs on top: the ENU up axis, aviation
//! attitude helpers, scalar smoothing, and the deterministic mission RNG.

pub mod quat;
pub mod rng;
pub mod scalar;
pub mod vec3;

pub use quat::{
    angular_velocity_from_commands, from_basis, from_heading_pitch_roll,
    integrate_angular_velocity, nlerp_quat, normalize_quat, to_heading_pitch_roll, AttitudeAngles,
    Quat,
};
pub use rng::{hash_seed, Rng};
pub use scalar::{
    clamp, clamp_unit, damp, lerp, move_toward, normalize_degrees, DEG_TO_RAD, RAD_TO_DEG,
};
pub use vec3::{add_scaled, is_finite, Vec3, UP};
