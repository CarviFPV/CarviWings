//! Scalar helpers shared across the simulation. Mirrors `math/scalar.ts`.

pub const DEG_TO_RAD: f64 = std::f64::consts::PI / 180.0;
pub const RAD_TO_DEG: f64 = 180.0 / std::f64::consts::PI;

#[inline]
pub fn clamp(value: f64, min: f64, max: f64) -> f64 {
    // Written as the TypeScript is, not as `f64::clamp`: that panics on an
    // inverted range and treats NaN differently.
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

/// Clamp to the range accepted by `asin` / `acos`.
#[inline]
pub fn clamp_unit(value: f64) -> f64 {
    clamp(value, -1.0, 1.0)
}

#[inline]
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Frame-rate independent exponential smoothing; `smoothing` is the fraction
/// of the remaining error left after one second.
#[inline]
pub fn damp(current: f64, target: f64, smoothing: f64, dt: f64) -> f64 {
    lerp(target, current, smoothing.powf(dt))
}

/// Wrap an angle in degrees into [0, 360).
#[inline]
pub fn normalize_degrees(degrees: f64) -> f64 {
    let wrapped = degrees % 360.0;
    if wrapped < 0.0 {
        wrapped + 360.0
    } else {
        wrapped
    }
}

/// Move `current` toward `target` by at most `max_delta`.
#[inline]
pub fn move_towards(current: f64, target: f64, max_delta: f64) -> f64 {
    let delta = target - current;
    if delta.abs() <= max_delta {
        return target;
    }
    current + js_sign(delta) * max_delta
}

/// JavaScript's `Math.sign`: zero for either zero, NaN for NaN.
///
/// Not `f64::signum`, which answers 1 for +0 — and the flight model asks this
/// of an angle of attack that is exactly zero on the first step of every
/// flight.
#[inline]
pub fn js_sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_and_wraps() {
        assert_eq!(clamp(5.0, 0.0, 1.0), 1.0);
        assert_eq!(clamp(-5.0, 0.0, 1.0), 0.0);
        assert_eq!(normalize_degrees(-90.0), 270.0);
        assert_eq!(normalize_degrees(720.0), 0.0);
        assert_eq!(move_towards(0.0, 10.0, 3.0), 3.0);
        assert_eq!(move_towards(0.0, -10.0, 3.0), -3.0);
        assert_eq!(move_towards(9.0, 10.0, 3.0), 10.0);
        assert_eq!(js_sign(0.0), 0.0);
        assert!(js_sign(f64::NAN).is_nan());
        assert!((damp(0.0, 1.0, 0.01, 1.0) - 0.99).abs() < 1e-12);
    }
}
