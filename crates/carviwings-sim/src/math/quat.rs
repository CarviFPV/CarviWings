//! Quaternion maths for aircraft attitude.
//!
//! Ported from `src/sim/math/quat.ts`. Conventions are documented at the top
//! of [`crate`] and repeated here because they are the part everybody gets
//! wrong at first:
//!
//! * World frame — local ENU, right-handed: `X = East, Y = North, Z = Up`.
//! * Body frame — right-handed, so that `X x Y = Z`:
//!   `X = forward (nose), Y = left (port wing), Z = up (canopy)`.
//! * A quaternion `q` rotates **body-frame vectors into the world (ENU)
//!   frame**, so the columns of its rotation matrix are the world-space
//!   forward, left and up axes of the aircraft.
//! * Rotations follow the right-hand rule about the body axes:
//!   `+X` rotation -> left wing rises -> **roll right**;
//!   `+Y` rotation -> nose drops -> **pitch down**;
//!   `+Z` rotation -> nose swings left -> **yaw left**.
//!
//! [`angular_velocity_from_commands`] is the single place that converts
//! pilot-facing commands (pitch up / roll right / yaw right positive) into
//! this convention.

use glam::DQuat;

use crate::math::scalar::{clamp_unit, DEG_TO_RAD, RAD_TO_DEG};
use crate::math::vec3::{self, Vec3};

/// An attitude quaternion: rotates body-frame vectors into the world frame.
pub type Quat = DQuat;

/// The identity attitude: level, heading north.
#[inline]
pub fn identity() -> Quat {
    Quat::IDENTITY
}

/// Normalise, falling back to the identity for a degenerate quaternion —
/// the exact behaviour of the TypeScript original.
pub fn normalize_quat(q: Quat) -> Quat {
    if q.length_squared() < 1e-12 {
        Quat::IDENTITY
    } else {
        q.normalize()
    }
}

/// Blend `t` of the way from `a` to `b`, normalised.
///
/// Not a true slerp: the interpolation is linear in the components and only
/// the result is renormalised, so the angular rate is not constant across the
/// arc. For the per-step nudges this is used for — easing an attitude toward
/// one the ground is holding it in — the two are indistinguishable, and this
/// costs a square root rather than two trigonometric calls in the physics
/// loop.
///
/// Quaternions double-cover rotations: without the hemisphere correction
/// below the blend can take the long way round and flip the aircraft over on
/// its back.
pub fn nlerp_quat(a: Quat, b: Quat, t: f64) -> Quat {
    let sign = if a.dot(b) < 0.0 { -1.0 } else { 1.0 };
    normalize_quat(Quat::from_xyzw(
        a.x + (b.x * sign - a.x) * t,
        a.y + (b.y * sign - a.y) * t,
        a.z + (b.z * sign - a.z) * t,
        a.w + (b.w * sign - a.w) * t,
    ))
}

/// Conjugate — for unit quaternions, the inverse rotation.
#[inline]
pub fn conjugate(q: Quat) -> Quat {
    q.conjugate()
}

/// Rotate a body-frame vector into the world frame: `q * v * q^-1`.
///
/// This is plain [`glam`] quaternion-times-vector multiplication; the name is
/// kept so ports of the remaining modules read like the TypeScript originals.
#[inline]
pub fn rotate_vector(q: Quat, v: Vec3) -> Vec3 {
    q * v
}

/// Rotate a world-frame vector into the body frame: `q^-1 * v * q`.
#[inline]
pub fn rotate_vector_inverse(q: Quat, v: Vec3) -> Vec3 {
    q.conjugate() * v
}

/// Rotation of `radians` about `axis` (assumed normalised).
#[inline]
pub fn from_axis_angle(axis: Vec3, radians: f64) -> Quat {
    Quat::from_axis_angle(axis, radians)
}

/// Build an attitude quaternion from an orthonormal body basis expressed in
/// world coordinates. The basis must be right-handed: forward x left = up.
pub fn from_basis(forward: Vec3, left: Vec3, up: Vec3) -> Quat {
    // Rotation matrix columns are the world-space images of the body axes.
    let m00 = forward.x;
    let m10 = forward.y;
    let m20 = forward.z;
    let m01 = left.x;
    let m11 = left.y;
    let m21 = left.z;
    let m02 = up.x;
    let m12 = up.y;
    let m22 = up.z;

    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        Quat::from_xyzw((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        Quat::from_xyzw(0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        Quat::from_xyzw((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        Quat::from_xyzw((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
    };
    normalize_quat(q)
}

/// Build an attitude from aviation angles.
///
/// * `heading_deg` — compass heading in degrees, 0 = North, 90 = East.
/// * `pitch_deg` — nose-up positive.
/// * `roll_deg` — right-wing-down (right bank) positive.
pub fn from_heading_pitch_roll(heading_deg: f64, pitch_deg: f64, roll_deg: f64) -> Quat {
    let h = heading_deg * DEG_TO_RAD;
    let p = pitch_deg * DEG_TO_RAD;
    let r = roll_deg * DEG_TO_RAD;

    let cp = p.cos();
    let forward = vec3::normalize(Vec3::new(h.sin() * cp, h.cos() * cp, p.sin()));

    // Zero-roll reference axes: right = forward x up(world), up = right x forward.
    let mut ref_right = forward.cross(vec3::UP);
    if ref_right.length_squared() < 1e-8 {
        // Pointing straight up or down: pick an arbitrary but stable reference.
        ref_right = Vec3::new(h.cos(), -h.sin(), 0.0);
    }
    let ref_right = vec3::normalize(ref_right);
    let ref_up = vec3::normalize(ref_right.cross(forward));

    let cr = r.cos();
    let sr = r.sin();
    // Rolling right tilts the body-up axis toward the right wing.
    let up = ref_up * cr + ref_right * sr;
    let right = ref_right * cr - ref_up * sr;
    let left = right * -1.0;

    from_basis(forward, left, up)
}

/// An attitude decomposed into aviation angles, in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttitudeAngles {
    /// Compass heading in degrees, 0 = North, 90 = East, range `[0, 360)`.
    pub heading_deg: f64,
    /// Nose-up positive, range `[-90, 90]`.
    pub pitch_deg: f64,
    /// Right bank positive, range `(-180, 180]`.
    pub roll_deg: f64,
}

/// Decompose an attitude quaternion into heading / pitch / roll in degrees.
pub fn to_heading_pitch_roll(q: Quat) -> AttitudeAngles {
    let forward = forward_axis(q);
    let up = up_axis(q);

    let heading_deg = (forward.x.atan2(forward.y) * RAD_TO_DEG + 360.0) % 360.0;
    let pitch_deg = clamp_unit(forward.z).asin() * RAD_TO_DEG;

    let ref_right = forward.cross(vec3::UP);
    if ref_right.length_squared() < 1e-8 {
        // Vertical flight: roll is degenerate against a world reference.
        return AttitudeAngles {
            heading_deg,
            pitch_deg,
            roll_deg: 0.0,
        };
    }
    let ref_right = vec3::normalize(ref_right);
    let ref_up = vec3::normalize(ref_right.cross(forward));

    let roll_deg = up.dot(ref_right).atan2(up.dot(ref_up)) * RAD_TO_DEG;
    AttitudeAngles {
        heading_deg,
        pitch_deg,
        roll_deg,
    }
}

/// The world-space forward (nose) axis.
#[inline]
pub fn forward_axis(q: Quat) -> Vec3 {
    rotate_vector(q, Vec3::X)
}

/// The world-space left (port wing) axis.
#[inline]
pub fn left_axis(q: Quat) -> Vec3 {
    rotate_vector(q, Vec3::Y)
}

/// The world-space up (canopy) axis.
#[inline]
pub fn up_axis(q: Quat) -> Vec3 {
    rotate_vector(q, Vec3::Z)
}

/// The world-space right (starboard wing) axis.
#[inline]
pub fn right_axis(q: Quat) -> Vec3 {
    left_axis(q) * -1.0
}

/// Integrate an attitude by a body-frame angular velocity (rad/s).
///
/// Uses the exact exponential map rather than the linearised
/// `q += 0.5 * q * w * dt` so that large rates over a long frame stay
/// accurate and never inflate the quaternion norm.
pub fn integrate_angular_velocity(q: Quat, omega_body: Vec3, dt: f64) -> Quat {
    let rate = omega_body.length();
    let angle = rate * dt;
    if angle < 1e-9 {
        return q;
    }

    let half = angle * 0.5;
    // axis * sin(half) == omega * (sin(half) / rate), avoiding a normalise step.
    let s = half.sin() / rate;
    let delta = Quat::from_xyzw(
        omega_body.x * s,
        omega_body.y * s,
        omega_body.z * s,
        half.cos(),
    );

    // Body-frame rate: the incremental rotation is applied on the right.
    normalize_quat(q * delta)
}

/// Convert pilot-facing control rates into a body-frame angular velocity.
///
/// Inputs are in the intuitive sense (positive = pitch **up**, roll
/// **right**, yaw **right**); the sign flips encode the body-axis conventions
/// documented at the top of this file.
#[inline]
pub fn angular_velocity_from_commands(roll_right: f64, pitch_up: f64, yaw_right: f64) -> Vec3 {
    Vec3::new(roll_right, -pitch_up, -yaw_right)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    #[test]
    fn quaternion_attitude() {
        // Level flight heading north.
        let q = from_heading_pitch_roll(0.0, 0.0, 0.0);
        let fwd = forward_axis(q);
        assert_close(
            fwd.x,
            0.0,
            1e-9,
            "heading 000 forward has no east component",
        );
        assert_close(fwd.y, 1.0, 1e-9, "heading 000 forward points north");
        assert_close(fwd.z, 0.0, 1e-9, "heading 000 forward is level");

        let q = from_heading_pitch_roll(90.0, 0.0, 0.0);
        let fwd = forward_axis(q);
        assert_close(fwd.x, 1.0, 1e-9, "heading 090 forward points east");

        let q = from_heading_pitch_roll(0.0, 30.0, 0.0);
        let fwd = forward_axis(q);
        assert_close(fwd.z, (30.0 * PI / 180.0).sin(), 1e-9, "pitch 30 climbs");

        // Right bank puts the body-up axis over the right wing (east when
        // flying north).
        let q = from_heading_pitch_roll(0.0, 0.0, 45.0);
        let up = up_axis(q);
        assert!(
            up.x > 0.7 && up.z > 0.7,
            "right bank tilts body up toward the east"
        );
        let right = right_axis(q);
        assert!(right.z < -0.7, "right bank drops the right wing");

        for (h, p, r) in [
            (0.0, 0.0, 0.0),
            (37.0, 12.0, -25.0),
            (190.0, -40.0, 120.0),
            (359.0, 80.0, 179.0),
            (275.0, -75.0, -160.0),
        ] {
            let q = from_heading_pitch_roll(h, p, r);
            let angles = to_heading_pitch_roll(q);
            assert_close(
                angles.heading_deg,
                (h + 360.0) % 360.0,
                1e-6,
                &format!("heading round-trip {h}"),
            );
            assert_close(angles.pitch_deg, p, 1e-6, &format!("pitch round-trip {p}"));
            // Compare wrapped so 180 and -180 are the same attitude.
            let roll_error = (((angles.roll_deg - r + 540.0) % 360.0) - 180.0).abs();
            assert_close(roll_error, 0.0, 1e-6, &format!("roll round-trip {r}"));
        }
    }

    #[test]
    fn angular_integration() {
        let dt = 1.0 / 480.0;

        // A positive body-X rate must roll right; integrate 90 degrees in 1 s.
        let mut q = from_heading_pitch_roll(0.0, 0.0, 0.0);
        let omega = Vec3::new(PI / 2.0, 0.0, 0.0);
        for _ in 0..480 {
            q = integrate_angular_velocity(q, omega, dt);
        }
        let angles = to_heading_pitch_roll(q);
        assert_close(
            angles.roll_deg,
            90.0,
            0.05,
            "body +X rate integrates to right roll",
        );
        assert_close(angles.pitch_deg, 0.0, 0.05, "pure roll leaves pitch alone");

        // Pitch-up command must raise the nose.
        let mut q = from_heading_pitch_roll(0.0, 0.0, 0.0);
        let cmd = angular_velocity_from_commands(0.0, PI / 4.0, 0.0);
        for _ in 0..480 {
            q = integrate_angular_velocity(q, cmd, dt);
        }
        assert_close(
            to_heading_pitch_roll(q).pitch_deg,
            45.0,
            0.05,
            "pitch-up command integrates to nose up",
        );

        // Yaw-right command must increase heading.
        let mut q = from_heading_pitch_roll(0.0, 0.0, 0.0);
        let cmd = angular_velocity_from_commands(0.0, 0.0, PI / 4.0);
        for _ in 0..480 {
            q = integrate_angular_velocity(q, cmd, dt);
        }
        assert_close(
            to_heading_pitch_roll(q).heading_deg,
            45.0,
            0.05,
            "yaw-right command increases heading",
        );

        assert_close(q.length(), 1.0, 1e-9, "attitude stays normalised");
    }

    #[test]
    fn nlerp_honours_the_double_cover() {
        // `q` and `-q` are the same rotation. Without the hemisphere
        // correction the blend would run through zero and snap to the
        // identity — an inverted or re-headed attitude out of nowhere.
        let a = from_heading_pitch_roll(37.0, 12.0, -5.0);
        let neg_a = Quat::from_xyzw(-a.x, -a.y, -a.z, -a.w);
        let mid = nlerp_quat(a, neg_a, 0.5);
        assert_close(
            (mid - a).length(),
            0.0,
            1e-12,
            "blending a rotation with its twin stays put",
        );

        // And an ordinary blend between two distinct attitudes moves toward
        // the other one.
        let b = from_heading_pitch_roll(90.0, 0.0, 0.0);
        let quarter = nlerp_quat(a, b, 0.25);
        assert!(
            quarter.dot(a) > a.dot(b),
            "a quarter of the way is closer to a than to b"
        );
    }

    #[test]
    fn rotate_vector_round_trips_through_the_inverse() {
        let q = from_heading_pitch_roll(45.0, 10.0, -20.0);
        let v = Vec3::new(1.0, 2.0, 3.0);
        let world = rotate_vector(q, v);
        let body = rotate_vector_inverse(q, world);
        assert_close(
            (body - v).length(),
            0.0,
            1e-12,
            "body/world rotation round-trips",
        );
    }
}
