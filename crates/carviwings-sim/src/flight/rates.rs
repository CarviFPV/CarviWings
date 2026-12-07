//! Stick rates: how fast an airframe answers the sticks.
//!
//! Ported from `src/sim/flight/rates.ts`.
//!
//! The same idea Betaflight and INAV are set up with, and deliberately the
//! same vocabulary. A rate is the rotation the aircraft is asked for at full
//! stick, in degrees per second, and the expo is how much of the stick's
//! travel is spent being gentle around centre. Nothing here is aerodynamics:
//! the numbers describe what the pilot is asking for, and the flight
//! controller's rate loop is what goes and gets it out of the airframe.

use crate::math::scalar::clamp;

/// How an airframe answers the sticks, in the Betaflight vocabulary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlRates {
    /// Roll rate commanded at full stick, degrees per second.
    pub roll_rate: f64,
    /// Pitch rate commanded at full stick, degrees per second.
    pub pitch_rate: f64,
    /// How much of the roll stick is spent being gentle around centre, 0..1.
    pub roll_expo: f64,
    /// The same for pitch.
    pub pitch_expo: f64,
}

/// Bounds every rate is held inside.
///
/// The sliders read them so the interface cannot offer a setting the flight
/// controller would refuse, and [`normalise_rates`] applies the same numbers
/// to anything that arrives from storage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateLimits {
    pub rate_min: f64,
    pub rate_max: f64,
    pub expo_min: f64,
    pub expo_max: f64,
}

pub const RATE_LIMITS: RateLimits = RateLimits {
    rate_min: 30.0,
    rate_max: 720.0,
    expo_min: 0.0,
    expo_max: 0.9,
};

/// The rotation a stick position is asking for, degrees per second.
///
/// Betaflight's curve: a cubic blended against the straight line by the expo,
/// so the ends of the travel are untouched — full stick is always exactly the
/// rate — and only the middle is softened.
pub fn rate_command(stick: f64, rate: f64, expo: f64) -> f64 {
    let x = clamp(stick, -1.0, 1.0);
    let shaped = expo * x * x * x + (1.0 - expo) * x;
    shaped * rate
}

/// Repairs rates loaded from storage, falling back to an aircraft's own.
///
/// The TypeScript original takes `unknown` here and picks apart whatever came
/// out of a save file; the Rust side takes already-parsed optionals, because
/// deserialisation is the storage layer's job, not the simulation's.
pub fn normalise_rates(
    stored_roll_rate: Option<f64>,
    stored_pitch_rate: Option<f64>,
    stored_roll_expo: Option<f64>,
    stored_pitch_expo: Option<f64>,
    defaults: ControlRates,
) -> ControlRates {
    let number = |value: Option<f64>, fallback: f64, min: f64, max: f64| {
        value
            .filter(|v| v.is_finite())
            .map_or(fallback, |v| clamp(v, min, max))
    };
    ControlRates {
        roll_rate: number(
            stored_roll_rate,
            defaults.roll_rate,
            RATE_LIMITS.rate_min,
            RATE_LIMITS.rate_max,
        ),
        pitch_rate: number(
            stored_pitch_rate,
            defaults.pitch_rate,
            RATE_LIMITS.rate_min,
            RATE_LIMITS.rate_max,
        ),
        roll_expo: number(
            stored_roll_expo,
            defaults.roll_expo,
            RATE_LIMITS.expo_min,
            RATE_LIMITS.expo_max,
        ),
        pitch_expo: number(
            stored_pitch_expo,
            defaults.pitch_expo,
            RATE_LIMITS.expo_min,
            RATE_LIMITS.expo_max,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_stick_is_always_the_rate() {
        // The ends of the travel are untouched by the expo.
        assert!((rate_command(1.0, 400.0, 0.5) - 400.0).abs() < 1e-12);
        assert!((rate_command(-1.0, 400.0, 0.9) + 400.0).abs() < 1e-12);
        // The middle is softened: half stick with expo asks for less than half
        // the rate, and without expo exactly half.
        assert!((rate_command(0.5, 400.0, 0.0) - 200.0).abs() < 1e-12);
        assert!(rate_command(0.5, 400.0, 0.5) < 200.0);
    }

    #[test]
    fn sticks_past_the_ends_are_clamped() {
        assert!((rate_command(3.0, 400.0, 0.0) - 400.0).abs() < 1e-12);
        assert!((rate_command(-7.0, 400.0, 0.0) + 400.0).abs() < 1e-12);
    }

    #[test]
    fn stored_rates_are_repaired_into_bounds() {
        let defaults = ControlRates {
            roll_rate: 400.0,
            pitch_rate: 300.0,
            roll_expo: 0.25,
            pitch_expo: 0.25,
        };
        let repaired = normalise_rates(Some(5000.0), None, Some(f64::NAN), Some(-1.0), defaults);
        assert_eq!(repaired.roll_rate, RATE_LIMITS.rate_max, "clamped high");
        assert_eq!(repaired.pitch_rate, 300.0, "missing falls back");
        assert_eq!(repaired.roll_expo, 0.25, "NaN falls back");
        assert_eq!(repaired.pitch_expo, RATE_LIMITS.expo_min, "clamped low");
    }
}
