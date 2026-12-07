//! How rain looks from the cockpit.
//!
//! Ported from `src/sim/environment/precipitation.ts`.
//!
//! Rain drawn as a field of evenly spaced, slowly falling streaks reads as
//! snow no matter what colour it is given. What makes rain look like rain from
//! an aircraft is that the drops are moving *relative to the camera*, and at
//! flight speed that relative motion is almost entirely the aircraft's own: the
//! streaks lean into the flight path, radiate out of the point being flown at,
//! and are shortest near that point and longest at the edges of the frame.
//!
//! All of that follows from a single vector — the velocity of a drop as seen
//! from the camera — so it is worked out here, in plain maths with no renderer
//! attached, and handed to the rain shader as a handful of uniforms. Standing
//! still in calm air the same maths degenerates to near-vertical streaks, which
//! is exactly what rain does when nobody is moving.

use crate::math::scalar::clamp;
use crate::math::vec3::Vec3;

/// What the rain shader needs to know about the motion.
#[derive(Debug, Clone, Copy)]
pub struct RainStreakInput {
    /// Camera axes, in whatever frame the velocities below are given in.
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    /// Camera velocity, m/s.
    pub camera_velocity: Vec3,
    /// Air movement, m/s.
    pub wind: Vec3,
    /// Unit vector pointing down.
    pub down: Vec3,
    /// Terminal fall speed of a drop, m/s.
    pub fall_speed: f64,
    /// Tangent of half the vertical field of view.
    pub tan_half_fov_y: f64,
}

/// The screen-space geometry of the rain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RainStreakField {
    /// Where the streaks converge, in screen units: y spans -1..1 top to
    /// bottom of the frame and x is scaled by the aspect ratio, which is the
    /// space the rain shader works in.
    pub focus_x: f64,
    pub focus_y: f64,
    /// How much of the streak direction comes from the vanishing point rather
    /// than from the fallback axis, -1..1. The sign is the direction of
    /// travel: positive means the drops stream away from the point, negative
    /// that they close on it.
    pub radial: f64,
    /// Streak direction where there is no usable vanishing point; unit length.
    pub axis_x: f64,
    pub axis_y: f64,
    /// Speed of a drop relative to the camera, m/s.
    pub speed: f64,
}

/// Past this far off screen a vanishing point stops being one: the streaks it
/// implies are parallel to within a pixel, and the fallback axis says the same
/// thing without the numerical trouble.
const FOCUS_LIMIT: f64 = 8.0;
/// Inside this radius the vanishing point governs the field completely.
const FOCUS_NEAR: f64 = 2.0;

/// Screen-space geometry of the rain, from the motion of one drop.
pub fn rain_streak_field(input: &RainStreakInput) -> RainStreakField {
    // The velocity of a drop as the camera sees it: it falls, it is blown along
    // with the air, and the camera is flying through the middle of all of it.
    let relative = input.wind + input.down * input.fall_speed - input.camera_velocity;

    // Same vector in camera axes: across the frame, up the frame, and into it.
    let across = relative.dot(input.right);
    let vertical = relative.dot(input.up);
    let depth = relative.dot(input.forward);
    let speed = relative.length();

    // At the centre of the frame a drop simply moves the way its velocity
    // points, which is the streak direction everywhere once the vanishing point
    // is too far out to matter.
    let lateral = Vec3::new(across, vertical, 0.0).length();
    let axis_x = if lateral > 1e-6 {
        across / lateral
    } else {
        0.0
    };
    let axis_y = if lateral > 1e-6 {
        vertical / lateral
    } else {
        -1.0
    };

    let mut focus_x = 0.0;
    let mut focus_y = 0.0;
    let mut radial = 0.0;

    if speed > 1e-3 && depth.abs() > 1e-3 {
        // Every drop track projects to a line through this point, so the
        // streaks fan out of it — the whole reason rain seen from a moving
        // aircraft looks nothing like rain seen from the ground.
        let tan = input.tan_half_fov_y.max(1e-3);
        focus_x = across / (depth * tan);
        focus_y = vertical / (depth * tan);

        let magnitude = focus_x.hypot(focus_y);
        if magnitude > FOCUS_LIMIT {
            let pull = FOCUS_LIMIT / magnitude;
            focus_x *= pull;
            focus_y *= pull;
        }

        // Two things weaken the vanishing point: drops crossing the view rather
        // than receding down it, and a point so far off screen that the streaks
        // it implies are parallel anyway.
        let along = depth.abs() / speed;
        let reach = clamp(
            (FOCUS_LIMIT - magnitude) / (FOCUS_LIMIT - FOCUS_NEAR),
            0.0,
            1.0,
        );
        // Drops receding from the camera stream outward; drops closing on it
        // run the other way.
        radial = clamp(along * 2.0, 0.0, 1.0) * reach * if depth < 0.0 { 1.0 } else { -1.0 };
    }

    RainStreakField {
        focus_x,
        focus_y,
        radial,
        axis_x,
        axis_y,
        speed,
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Camera on the nose, looking north, in the local ENU frame.
    fn north() -> RainStreakInput {
        RainStreakInput {
            right: Vec3::new(1.0, 0.0, 0.0),
            up: Vec3::new(0.0, 0.0, 1.0),
            forward: Vec3::new(0.0, 1.0, 0.0),
            camera_velocity: Vec3::ZERO,
            wind: Vec3::ZERO,
            down: Vec3::new(0.0, 0.0, -1.0),
            fall_speed: 7.0,
            tan_half_fov_y: 0.6,
        }
    }

    #[test]
    fn still_air_falls_straight_down_the_frame() {
        let still = rain_streak_field(&north());
        assert!(
            (still.axis_x).abs() < 1e-9,
            "still air puts the streaks vertical"
        );
        assert!(
            (still.axis_y + 1.0).abs() < 1e-9,
            "and pointing down the frame"
        );
        assert!(
            (still.radial).abs() < 1e-9,
            "with no vanishing point to fan out of"
        );
        assert!(
            (still.speed - 7.0).abs() < 1e-9,
            "at the drop's own fall speed"
        );
    }

    #[test]
    fn flying_makes_the_field_radial() {
        // Flying north at 30 m/s: the drops stream backwards past the camera,
        // so they radiate out of a point just above the middle of the frame.
        let mut flying = north();
        flying.camera_velocity = Vec3::new(0.0, 30.0, 0.0);
        let flying = rain_streak_field(&flying);
        assert!(
            flying.radial > 0.9,
            "flying fast makes the field radial ({:.2})",
            flying.radial
        );
        assert!(
            (flying.focus_x).abs() < 1e-9,
            "straight ahead, the focus stays centred"
        );
        assert!(
            flying.focus_y > 0.0,
            "and sits above the centre because the drops also fall ({:.3})",
            flying.focus_y
        );
        let still = rain_streak_field(&north());
        assert!(
            flying.speed > still.speed,
            "and the drops go past faster than they fall"
        );
    }

    #[test]
    fn a_crosswind_leans_without_fanning() {
        // A crosswind with no forward motion leans the streaks without giving
        // them a vanishing point: nothing is receding down the view axis.
        let mut crosswind = north();
        crosswind.wind = Vec3::new(9.0, 0.0, 0.0);
        let crosswind = rain_streak_field(&crosswind);
        assert!(
            crosswind.axis_x > 0.0,
            "a crosswind leans the streaks across the frame"
        );
        assert!(crosswind.axis_y < 0.0, "while they are still falling");
        let axis = crosswind.axis_x.hypot(crosswind.axis_y);
        assert!(
            (axis - 1.0).abs() < 1e-9,
            "and the streak axis stays a unit vector"
        );
        assert!(
            (crosswind.radial).abs() < 1e-9,
            "with no vanishing point on screen"
        );
    }

    #[test]
    fn flying_backwards_reverses_the_flow() {
        // Flying backwards, the drops close on the vanishing point rather than
        // stream out of it, which the sign of `radial` is what carries.
        let mut reversed = north();
        reversed.camera_velocity = Vec3::new(0.0, -30.0, 0.0);
        let reversed = rain_streak_field(&reversed);
        assert!(
            reversed.radial < -0.9,
            "drops closing on the camera reverse the flow ({:.2})",
            reversed.radial
        );
    }

    #[test]
    fn flying_with_the_wind_leaves_only_the_fall() {
        // Wind blowing exactly as fast as the aircraft flies is dead air on the
        // canopy: nothing but the fall is left.
        let mut matched = north();
        matched.camera_velocity = Vec3::new(0.0, 12.0, 0.0);
        matched.wind = Vec3::new(0.0, 12.0, 0.0);
        let matched = rain_streak_field(&matched);
        assert!(
            (matched.speed - 7.0).abs() < 1e-9,
            "flying with the wind leaves only the drop's own fall"
        );
        assert!((matched.radial).abs() < 1e-9, "and no fan to it");
    }
}
