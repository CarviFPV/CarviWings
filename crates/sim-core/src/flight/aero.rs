//! The fixed-wing polar and propeller, and the performance figures solved from
//! them. Mirrors the wing half of `flight/physics.ts`; the multirotor
//! branches stay in TypeScript until `multirotor.ts` is ported.

use super::atmosphere::SEA_LEVEL_DENSITY;
use super::config::{AeroConfig, GRAVITY};
use crate::math::scalar::{clamp, js_sign};

/// Airspeed below which the wing cannot hold level flight.
pub fn stall_speed(config: &AeroConfig, density: f64, lift_factor: f64) -> f64 {
    let cl_max = (config.cl0 + config.cl_alpha * config.stall_angle) * lift_factor;
    ((2.0 * config.mass * GRAVITY) / (density * config.wing_area * cl_max)).sqrt()
}

/// Drag in steady level flight, newtons.
pub fn level_drag(config: &AeroConfig, speed: f64, density: f64, lift_factor: f64) -> f64 {
    let dynamic_pressure = 0.5 * density * speed * speed;
    let qs = dynamic_pressure * config.wing_area;
    if qs < 1e-6 {
        return 0.0;
    }
    let cl = (config.mass * GRAVITY) / qs / lift_factor.max(1e-3);
    qs * (config.cd0 + config.induced_drag_factor * cl * cl)
}

/// Full-throttle thrust at an airspeed, newtons.
pub fn full_thrust(config: &AeroConfig, speed: f64, thrust_factor: f64) -> f64 {
    config.max_thrust * clamp(1.0 - speed.max(0.0) / config.prop_pitch_speed, 0.0, 1.0) * thrust_factor
}

/// Thrust with the throttle shut, newtons; zero on anything electric.
pub fn idle_thrust(config: &AeroConfig, speed: f64, thrust_factor: f64) -> f64 {
    let share = config.idle_thrust;
    if share <= 0.0 {
        return 0.0;
    }
    let idle_pitch_speed = config.prop_pitch_speed * share.sqrt();
    if idle_pitch_speed <= 1e-6 {
        return 0.0;
    }
    config.max_thrust * share * clamp(1.0 - speed.max(0.0) / idle_pitch_speed, 0.0, 1.0) * thrust_factor
}

/// Thrust at a throttle setting and an airspeed, newtons.
pub fn throttle_thrust(config: &AeroConfig, throttle: f64, speed: f64, thrust_factor: f64) -> f64 {
    let idle = idle_thrust(config, speed, thrust_factor);
    let full = full_thrust(config, speed, thrust_factor);
    idle + clamp(throttle, 0.0, 1.0) * (full - idle)
}

/// Fastest level flight at full throttle, m/s, bisected over [stall, pitch speed].
pub fn max_level_speed(config: &AeroConfig, density: f64, thrust_factor: f64, lift_factor: f64) -> f64 {
    let mut low = stall_speed(config, density, lift_factor);
    let mut high = config.prop_pitch_speed;
    if full_thrust(config, low, thrust_factor) <= level_drag(config, low, density, lift_factor) {
        return low;
    }
    for _ in 0..48 {
        let mid = (low + high) / 2.0;
        let excess = full_thrust(config, mid, thrust_factor) - level_drag(config, mid, density, lift_factor);
        if excess > 0.0 {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) / 2.0
}

pub const CRUISE_FRACTION: f64 = 0.85;

pub fn cruise_speed(config: &AeroConfig, density: f64) -> f64 {
    max_level_speed(config, density, 1.0, 1.0) * CRUISE_FRACTION
}

/// Throttle that holds `speed` in level flight, 0..1.
pub fn level_throttle(config: &AeroConfig, speed: f64, density: f64, thrust_factor: f64, lift_factor: f64) -> f64 {
    let available = full_thrust(config, speed, thrust_factor);
    if available <= 1e-6 {
        return 1.0;
    }
    let needed = level_drag(config, speed, density, lift_factor);
    let idle = idle_thrust(config, speed, thrust_factor);
    if needed <= idle {
        return 0.0;
    }
    clamp((needed - idle) / (available - idle), 0.0, 1.0)
}

/// Lift coefficient across the whole angle-of-attack range.
pub fn lift_coefficient(config: &AeroConfig, alpha: f64) -> f64 {
    let magnitude = alpha.abs();
    let linear = config.cl0 + config.cl_alpha * alpha;
    if magnitude <= config.stall_angle {
        return linear;
    }
    let blend = clamp((magnitude - config.stall_angle) / config.stall_blend, 0.0, 1.0);
    let s = js_sign(alpha);
    let sign = if s == 0.0 || s.is_nan() { 1.0 } else { s };
    let peak = config.cl0 * sign + config.cl_alpha * config.stall_angle * sign;
    let flat_plate = 2.0 * alpha.sin() * alpha.cos();
    peak + (flat_plate - peak) * blend
}

/// Drag coefficient, with separation drag past the stall.
pub fn drag_coefficient(config: &AeroConfig, alpha: f64, cl: f64) -> f64 {
    let magnitude = alpha.abs();
    let parasitic = config.cd0 + config.induced_drag_factor * cl * cl;
    if magnitude <= config.stall_angle {
        return parasitic;
    }
    let blend = clamp((magnitude - config.stall_angle) / config.stall_blend, 0.0, 1.0);
    let separated = 2.0 * alpha.sin() * alpha.sin();
    parasitic + separated * blend
}

/// Sea-level shorthand for the common case.
pub fn stall_speed_sea_level(config: &AeroConfig) -> f64 {
    stall_speed(config, SEA_LEVEL_DENSITY, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::PLAYER_WING;

    #[test]
    fn the_envelope_is_sane() {
        let stall = stall_speed_sea_level(&PLAYER_WING);
        let top = max_level_speed(&PLAYER_WING, SEA_LEVEL_DENSITY, 1.0, 1.0);
        assert!(stall > 5.0 && stall < 15.0, "stall {stall}");
        assert!(top > stall && top < PLAYER_WING.prop_pitch_speed, "top {top}");
        let t = level_throttle(&PLAYER_WING, cruise_speed(&PLAYER_WING, SEA_LEVEL_DENSITY), SEA_LEVEL_DENSITY, 1.0, 1.0);
        assert!(t > 0.3 && t < 1.0, "cruise throttle {t}");
        assert_eq!(level_throttle(&PLAYER_WING, PLAYER_WING.prop_pitch_speed, SEA_LEVEL_DENSITY, 1.0, 1.0), 1.0);
    }

    #[test]
    fn lift_falls_away_past_the_stall() {
        let at_stall = lift_coefficient(&PLAYER_WING, PLAYER_WING.stall_angle);
        let deep = lift_coefficient(&PLAYER_WING, PLAYER_WING.stall_angle + 1.0);
        assert!(deep < at_stall);
        assert!(drag_coefficient(&PLAYER_WING, 0.8, 0.5) > drag_coefficient(&PLAYER_WING, 0.05, 0.5));
    }
}
