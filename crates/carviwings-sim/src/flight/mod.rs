//! Flight models: the airframe, its state, and the equations that fly it.
//!
//! Ported from `src/sim/flight` and `src/sim/physics`. Module map:
//!
//! * [`atmosphere`] — ISA air density.
//! * [`config`] — the airframe description types; [`config_data`] the
//!   airframes themselves (generated from the TypeScript original — see
//!   `scripts/port-flight-config.mjs`).
//! * [`state`] — where an aircraft is and what it is doing; the single source
//!   of truth the renderer reads and never writes.
//! * [`damage`] — what a contact did to an airframe, and the warhead.
//! * [`powerplant`] — motor, ESC, propeller and battery — or engine and tank.
//! * [`multirotor`] — the rotorcraft model, sharing the powerplant and damage.
//! * [`physics`] — fixed-wing dynamics, and the one door every aircraft comes
//!   through ([`physics::step_flight_dynamics`]).
//! * [`rates`] — stick rates in the Betaflight vocabulary.
//! * [`uav`] — the hangar: every aircraft the pilot can fly, its rates, its
//!   paint and the hardware that fits it; [`builds`] the setups saved under a
//!   name.
//!
//! [`config_data`]: crate::flight::config_data

pub mod atmosphere;
pub mod builds;
pub mod config;
pub mod config_data;
pub mod damage;
pub mod flight_controller;
pub mod flight_modes;
pub mod ground;
pub mod launch;
pub mod livery;
pub mod multirotor;
pub mod physics;
pub mod powerplant;
pub mod rates;
pub mod state;
pub mod telemetry;
pub mod uav;
pub(crate) mod uav_data;
