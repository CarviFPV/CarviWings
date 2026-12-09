//! Flight. Mirrors `src/sim/flight`.

pub mod aero;
pub mod atmosphere;
pub mod config;
pub mod dynamics;

pub use config::{AeroConfig, GRAVITY, PLAYER_WING};
pub use dynamics::{step_fixed_wing, Damage, Diverged, FixedWingState, FlightEnvironment, FlightInput, PHYSICS_TIMESTEP};
