//! The flying half of the AI, and the contracts it needs.
//!
//! [`autopilot`] is ported from `src/sim/ai/autopilot.ts`: the fly-to-point
//! cascade the enemy AI and the pilot's own return home are both flown by.
//! The rest of `src/sim/ai` (perception, patrol routes, the enemy state
//! machine, terrain avoidance proper) is phase 3; what lives here besides
//! the autopilot is the *contract* terrain avoidance offers, so the flight
//! controller's return home can be written now and filled in later.

pub mod autopilot;

/// What terrain avoidance is asking the aircraft to do, on this step.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AvoidanceCommand {
    /// True while avoidance is actively steering.
    pub active: bool,
    /// Additional climb demand, m/s.
    pub climb_demand: f64,
    /// Heading offset in degrees, steered around the obstacle.
    pub heading_offset: f64,
}

impl AvoidanceCommand {
    pub fn neutral() -> Self {
        Self::default()
    }
}

/// Keeps an aircraft off the ground it is pointed at.
///
/// The implementation (`TerrainAvoidanceSystem`, phase 3) probes rising
/// terrain along the path; the flight controller only ever sees this trait,
/// so RTH can be flown — and tested — before the probe exists.
pub trait TerrainAvoidance {
    /// Evaluates the path ahead and fills `command`.
    fn evaluate(
        &self,
        state: &crate::flight::state::AircraftState,
        margin: f64,
        command: &mut AvoidanceCommand,
    );
}
