//! Quaternion maths for aircraft attitude. Mirrors `math/quat.ts`.
//!
//! World frame is local ENU (X east, Y north, Z up); body frame is X forward,
//! Y left (port wing), Z up. A quaternion rotates body-frame vectors into the
//! world frame, so +X rotation rolls right, +Y pitches down and +Z yaws left.
//! `angular_velocity_from_commands` is the one place pilot-facing commands are
//! turned into that convention.

use super::scalar::{clamp_unit, DEG_TO_RAD, RAD_TO_DEG};
use super::vec3::{Vec3, UP};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub w: f64,
}

impl Default for Quat {
    fn default() -> Self {
        Quat::IDENTITY
    }
}

const BODY_X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
const BODY_Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
const BODY_Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

/// Heading, pitch and roll in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttitudeAngles {
    /// Compass heading, 0 = north, 90 = east, in [0, 360).
    pub heading_deg: f64,
    /// Nose-up positive, in [-90, 90].
    pub pitch_deg: f64,
    /// Right bank positive, in (-180, 180].
    pub roll_deg: f64,
}

impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };

    #[inline]
    pub const fn new(x: f64, y: f64, z: f64, w: f64) -> Self {
        Quat { x, y, z, w }
    }

    #[inline]
    pub fn normalize(self) -> Quat {
        let len_sq = self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w;
        if len_sq < 1e-12 {
            return Quat::IDENTITY;
        }
        let inv = 1.0 / len_sq.sqrt();
        Quat::new(self.x * inv, self.y * inv, self.z * inv, self.w * inv)
    }

    /// Component-wise blend, renormalised; takes the short way round.
    pub fn nlerp(self, b: Quat, t: f64) -> Quat {
        let a = self;
        let sign = if a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w < 0.0 {
            -1.0
        } else {
            1.0
        };
        Quat::new(
            a.x + (b.x * sign - a.x) * t,
            a.y + (b.y * sign - a.y) * t,
            a.z + (b.z * sign - a.z) * t,
            a.w + (b.w * sign - a.w) * t,
        )
        .normalize()
    }

    #[inline]
    pub fn conjugate(self) -> Quat {
        Quat::new(-self.x, -self.y, -self.z, self.w)
    }

    /// `self * b`: apply `b` first, then `self`.
    #[inline]
    pub fn multiply(self, b: Quat) -> Quat {
        let a = self;
        Quat {
            x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
            w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
        }
    }

    /// Body-frame vector into the world frame.
    #[inline]
    pub fn rotate(self, v: Vec3) -> Vec3 {
        let q = self;
        let tx = 2.0 * (q.y * v.z - q.z * v.y);
        let ty = 2.0 * (q.z * v.x - q.x * v.z);
        let tz = 2.0 * (q.x * v.y - q.y * v.x);
        Vec3 {
            x: v.x + q.w * tx + (q.y * tz - q.z * ty),
            y: v.y + q.w * ty + (q.z * tx - q.x * tz),
            z: v.z + q.w * tz + (q.x * ty - q.y * tx),
        }
    }

    /// World-frame vector into the body frame.
    #[inline]
    pub fn rotate_inverse(self, v: Vec3) -> Vec3 {
        let q = self;
        let tx = 2.0 * (-q.y * v.z + q.z * v.y);
        let ty = 2.0 * (-q.z * v.x + q.x * v.z);
        let tz = 2.0 * (-q.x * v.y + q.y * v.x);
        Vec3 {
            x: v.x + q.w * tx + (-q.y * tz + q.z * ty),
            y: v.y + q.w * ty + (-q.z * tx + q.x * tz),
            z: v.z + q.w * tz + (-q.x * ty + q.y * tx),
        }
    }

    pub fn from_axis_angle(axis: Vec3, radians: f64) -> Quat {
        let half = radians * 0.5;
        let s = half.sin();
        Quat::new(axis.x * s, axis.y * s, axis.z * s, half.cos()).normalize()
    }

    /// Attitude from a right-handed orthonormal body basis in world axes.
    pub fn from_basis(forward: Vec3, left: Vec3, up: Vec3) -> Quat {
        let (m00, m10, m20) = (forward.x, forward.y, forward.z);
        let (m01, m11, m21) = (left.x, left.y, left.z);
        let (m02, m12, m22) = (up.x, up.y, up.z);

        let trace = m00 + m11 + m22;
        let q = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            Quat::new((m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s)
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            Quat::new(0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s)
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            Quat::new((m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s)
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            Quat::new((m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s)
        };
        q.normalize()
    }

    /// Attitude from aviation angles in degrees: heading from north, nose-up
    /// pitch, right-wing-down roll.
    pub fn from_heading_pitch_roll(heading_deg: f64, pitch_deg: f64, roll_deg: f64) -> Quat {
        let h = heading_deg * DEG_TO_RAD;
        let p = pitch_deg * DEG_TO_RAD;
        let r = roll_deg * DEG_TO_RAD;

        let cp = p.cos();
        let fwd = Vec3::new(h.sin() * cp, h.cos() * cp, p.sin()).normalize();

        let mut ref_right = fwd.cross(UP);
        if ref_right.length_squared() < 1e-8 {
            ref_right = Vec3::new(h.cos(), -h.sin(), 0.0);
        }
        let ref_right = ref_right.normalize();
        let ref_up = ref_right.cross(fwd).normalize();

        let cr = r.cos();
        let sr = r.sin();
        let up = Vec3::new(
            ref_up.x * cr + ref_right.x * sr,
            ref_up.y * cr + ref_right.y * sr,
            ref_up.z * cr + ref_right.z * sr,
        );
        let right = Vec3::new(
            ref_right.x * cr - ref_up.x * sr,
            ref_right.y * cr - ref_up.y * sr,
            ref_right.z * cr - ref_up.z * sr,
        );
        let left = right * -1.0;
        Quat::from_basis(fwd, left, up)
    }

    #[inline]
    pub fn forward_axis(self) -> Vec3 {
        self.rotate(BODY_X)
    }

    #[inline]
    pub fn left_axis(self) -> Vec3 {
        self.rotate(BODY_Y)
    }

    #[inline]
    pub fn up_axis(self) -> Vec3 {
        self.rotate(BODY_Z)
    }

    #[inline]
    pub fn right_axis(self) -> Vec3 {
        self.rotate(BODY_Y) * -1.0
    }

    pub fn to_heading_pitch_roll(self) -> AttitudeAngles {
        let fwd = self.forward_axis();
        let up = self.up_axis();

        let heading_deg = (fwd.x.atan2(fwd.y) * RAD_TO_DEG + 360.0) % 360.0;
        let pitch_deg = clamp_unit(fwd.z).asin() * RAD_TO_DEG;

        let ref_right = fwd.cross(UP);
        if ref_right.length_squared() < 1e-8 {
            return AttitudeAngles { heading_deg, pitch_deg, roll_deg: 0.0 };
        }
        let ref_right = ref_right.normalize();
        let ref_up = ref_right.cross(fwd).normalize();
        let roll_deg = up.dot(ref_right).atan2(up.dot(ref_up)) * RAD_TO_DEG;
        AttitudeAngles { heading_deg, pitch_deg, roll_deg }
    }

    /// Integrates a body-frame angular velocity (rad/s) with the exact
    /// exponential map.
    pub fn integrate_angular_velocity(self, omega_body: Vec3, dt: f64) -> Quat {
        let rate = omega_body.length();
        let angle = rate * dt;
        if angle < 1e-9 {
            return self;
        }
        let half = angle * 0.5;
        let s = half.sin() / rate;
        let delta = Quat::new(omega_body.x * s, omega_body.y * s, omega_body.z * s, half.cos());
        self.multiply(delta).normalize()
    }
}

/// Pilot-facing rates (roll right, pitch up, yaw right) into body axes.
#[inline]
pub fn angular_velocity_from_commands(roll_right: f64, pitch_up: f64, yaw_right: f64) -> Vec3 {
    Vec3::new(roll_right, -pitch_up, -yaw_right)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn heading_pitch_roll_round_trip() {
        for &(h, p, r) in &[(0.0, 0.0, 0.0), (90.0, 10.0, -30.0), (215.0, -45.0, 120.0), (359.0, 80.0, 5.0)] {
            let q = Quat::from_heading_pitch_roll(h, p, r);
            let a = q.to_heading_pitch_roll();
            assert!(close(a.heading_deg, h, 1e-9), "heading {h} -> {}", a.heading_deg);
            assert!(close(a.pitch_deg, p, 1e-9));
            assert!(close(a.roll_deg, r, 1e-9));
        }
    }

    #[test]
    fn north_is_plus_y_and_roll_right_drops_the_right_wing() {
        let q = Quat::from_heading_pitch_roll(0.0, 0.0, 0.0);
        let f = q.forward_axis();
        assert!(close(f.y, 1.0, 1e-12));
        let banked = Quat::from_heading_pitch_roll(0.0, 0.0, 30.0);
        assert!(banked.right_axis().z < 0.0);
    }

    #[test]
    fn rotate_and_inverse_cancel() {
        let q = Quat::from_heading_pitch_roll(33.0, 12.0, -48.0);
        let v = Vec3::new(1.5, -2.0, 0.25);
        let back = q.rotate_inverse(q.rotate(v));
        assert!(close(back.x, v.x, 1e-12) && close(back.y, v.y, 1e-12) && close(back.z, v.z, 1e-12));
    }

    #[test]
    fn integrating_a_roll_rate_rolls_right() {
        let q = Quat::IDENTITY.integrate_angular_velocity(angular_velocity_from_commands(1.0, 0.0, 0.0), 0.5);
        let len = (q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w).sqrt();
        assert!(close(len, 1.0, 1e-12));
        assert!(q.x > 0.0);
    }
}
