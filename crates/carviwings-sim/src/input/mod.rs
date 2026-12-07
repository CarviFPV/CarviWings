//! Normalised flight input.
//!
//! Ported from `src/sim/input/types.ts`.
//!
//! Everything that can fly an aircraft — keyboard, gamepad, RC transmitter or
//! the enemy AI — produces this structure and nothing else. The flight model
//! has no idea which of them is at the controls. Device polling lives in the
//! application layer; this is the contract between them.

/// Pilot commands, all normalised: sticks in `-1..1`, throttle in `0..1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightInput {
    /// -1 = full nose down, +1 = full nose up.
    pub pitch: f64,
    /// -1 = full roll left, +1 = full roll right.
    pub roll: f64,
    /// -1 = full yaw left, +1 = full yaw right.
    pub yaw: f64,
    /// 0 = idle, 1 = full power.
    pub throttle: f64,
}

impl FlightInput {
    /// Sticks centred, throttle shut — what an uncommanded aircraft receives.
    pub fn neutral() -> Self {
        Self {
            pitch: 0.0,
            roll: 0.0,
            yaw: 0.0,
            throttle: 0.0,
        }
    }
}

impl Default for FlightInput {
    fn default() -> Self {
        Self::neutral()
    }
}
