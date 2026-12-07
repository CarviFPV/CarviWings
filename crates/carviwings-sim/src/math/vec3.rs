//! Minimal 3-component vector maths.
//!
//! Ported from `src/sim/math/vec3.ts`.
//!
//! The TypeScript original hand-rolls every operation with an explicit output
//! vector so the hot loop never allocates. In Rust the vector type itself is
//! a plain aggregate (`glam::DVec3`, passed and returned by value), so the
//! out-parameter pattern disappears and the operations that were free
//! functions become the type's own methods: `dot`, `cross`, `length`,
//! `normalize_or_zero`, and `Lerp::lerp`. What is left here is the piece the
//! simulation adds on top of a generic vector library.

use glam::DVec3;

/// A 3-component vector in the simulation's local ENU frame.
///
/// 64-bit components, matching the JavaScript original's doubles exactly.
pub type Vec3 = DVec3;

/// ENU up axis: the world frame's `+Z`.
pub const UP: Vec3 = Vec3::Z;

/// `a + b * s` — the one blended operation the flight loop reaches for often
/// enough to be worth naming (acceleration along a direction, velocity plus a
/// drift, and so on).
#[inline]
pub fn add_scaled(a: Vec3, b: Vec3, s: f64) -> Vec3 {
    a + b * s
}

/// True when every component is finite — the same NaN/inf guard the
/// TypeScript original runs before trusting a computed state.
#[inline]
pub fn is_finite(v: Vec3) -> bool {
    v.is_finite()
}

/// Linear blend between two vectors, `t = 0` gives `a`, `t = 1` gives `b`.
#[inline]
pub fn lerp_vec3(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    a.lerp(b, t)
}

/// Normalise, leaving a zero-length vector as `(0, 0, 0)` — the exact
/// behaviour of the TypeScript original's `normalize`.
#[inline]
pub fn normalize(v: Vec3) -> Vec3 {
    v.normalize_or_zero()
}

/// Squared distance — the comparison-heavy half of `distance`, for range
/// checks that never need the square root.
#[inline]
pub fn distance_squared(a: Vec3, b: Vec3) -> f64 {
    (a - b).length_squared()
}

/// Distance between two points.
#[inline]
pub fn distance(a: Vec3, b: Vec3) -> f64 {
    (a - b).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    #[test]
    fn up_is_the_world_z_axis() {
        assert_eq!(UP, Vec3::new(0.0, 0.0, 1.0));
    }

    #[test]
    fn add_scaled_blends() {
        let v = add_scaled(Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0), 2.0);
        assert_eq!(v, Vec3::new(9.0, 12.0, 15.0));
    }

    #[test]
    fn normalize_leaves_zero_alone() {
        let z = normalize(Vec3::ZERO);
        assert_eq!(z, Vec3::ZERO);
        let n = normalize(Vec3::new(3.0, 0.0, 4.0));
        assert_close(n.length(), 1.0, 1e-12, "unit length");
        assert_close(n.x, 0.6, 1e-12, "x component");
        assert_close(n.y, 0.0, 1e-12, "y component");
        assert_close(n.z, 0.8, 1e-12, "z component");
    }

    #[test]
    fn finite_guard_rejects_nan_and_infinity() {
        assert!(is_finite(Vec3::new(1.0, f64::MAX, -0.0)));
        assert!(!is_finite(Vec3::new(f64::NAN, 0.0, 0.0)));
        assert!(!is_finite(Vec3::new(0.0, f64::INFINITY, 0.0)));
    }

    #[test]
    fn distances_match_the_original() {
        let a = Vec3::new(1.0, 2.0, 3.0);
        let b = Vec3::new(4.0, 6.0, 8.0);
        // Offsets are 3, 4, 5 — the squared length is 50.
        assert_close(
            distance(a, b),
            50.0_f64.sqrt(),
            1e-12,
            "3-4-5 in three dims",
        );
        assert_close(distance_squared(a, b), 50.0, 1e-12, "squared distance");
    }
}
