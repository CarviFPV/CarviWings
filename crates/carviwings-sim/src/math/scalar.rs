//! Scalar helpers shared across the simulation.
//!
//! Ported from `src/sim/math/scalar.ts`.

use std::f64::consts::PI;

pub const DEG_TO_RAD: f64 = PI / 180.0;
pub const RAD_TO_DEG: f64 = 180.0 / PI;

pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

/// Clamp to the range accepted by `asin` / `acos`.
pub fn clamp_unit(value: f64) -> f64 {
    clamp(value, -1.0, 1.0)
}

pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Frame-rate independent exponential smoothing.
///
/// `smoothing` is the fraction of the remaining error left after one second,
/// so 0.01 means "99% of the way there after one second".
pub fn damp(current: f64, target: f64, smoothing: f64, dt: f64) -> f64 {
    lerp(target, current, smoothing.powf(dt))
}

/// Wrap an angle in degrees into `[0, 360)`.
pub fn normalize_degrees(degrees: f64) -> f64 {
    let wrapped = degrees % 360.0;
    if wrapped < 0.0 {
        wrapped + 360.0
    } else {
        wrapped
    }
}

/// JavaScript's `Math.round`: the nearest integer, with halves going toward
/// positive infinity. Rust's [`f64::round`] breaks the tie the other way, and
/// anything that mirrors a JS number — a zone offset, a temperature group —
/// hits the half eventually.
pub fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// Move `current` toward `target` by at most `max_delta`.
pub fn move_toward(current: f64, target: f64, max_delta: f64) -> f64 {
    let delta = target - current;
    if delta.abs() <= max_delta {
        return target;
    }
    current + delta.signum() * max_delta
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    #[test]
    fn damp_leaves_the_target_alone_after_one_second_of_fraction() {
        // After 1 s the remaining error is exactly `smoothing`.
        assert_close(damp(0.0, 1.0, 0.01, 1.0), 0.99, 1e-12, "one second");
        // And it composes: two seconds leave smoothing^2.
        assert_close(damp(0.0, 1.0, 0.01, 2.0), 0.999_9, 1e-12, "two seconds");
    }

    #[test]
    fn normalize_degrees_wraps_both_ways() {
        assert_close(normalize_degrees(370.0), 10.0, 1e-12, "past a full turn");
        assert_close(normalize_degrees(-10.0), 350.0, 1e-12, "negative");
        assert_close(normalize_degrees(0.0), 0.0, 1e-12, "zero");
    }

    #[test]
    fn move_toward_steps_and_lands() {
        assert_close(move_toward(0.0, 10.0, 4.0), 4.0, 1e-12, "one step");
        assert_close(move_toward(8.0, 10.0, 4.0), 10.0, 1e-12, "lands on target");
        assert_close(
            move_toward(0.0, -3.0, 1.0),
            -1.0,
            1e-12,
            "negative direction",
        );
    }

    #[test]
    fn clamp_unit_bounds_trig_inputs() {
        assert_close(clamp_unit(1.5), 1.0, 0.0, "above one");
        assert_close(clamp_unit(-1.5), -1.0, 0.0, "below minus one");
        assert_close(clamp_unit(0.5), 0.5, 0.0, "inside");
    }

    #[test]
    fn js_round_breaks_halves_the_javascript_way() {
        // Toward positive infinity, which is *not* how `f64::round` breaks
        // them: it sends negatives away from zero.
        assert_close(js_round(2.5), 3.0, 0.0, "positive half up");
        assert_close(js_round(2.4), 2.0, 0.0, "below the half");
        assert_close(js_round(-0.5), 0.0, 0.0, "negative half lands on zero");
        assert_close(js_round(-1.5), -1.0, 0.0, "and not one further down");
        assert_close(js_round(-2.5), -2.0, 0.0, "same again");
        // And the divergence this exists to prevent, spelled out:
        assert_ne!(js_round(-1.5), (-1.5f64).round(), "the two disagree here");
    }
}
