//! The aerodynamic and mass properties a fixed wing is flown from.
//!
//! The subset of `AircraftConfig` (`flight/config.ts`) that the fixed-wing
//! model reads. The TypeScript remains where the airframes are defined; it
//! hands their numbers across rather than this keeping a second copy of the
//! fleet — see `ffi::CONFIG_LAYOUT`.

pub const GRAVITY: f64 = 9.80665;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AeroConfig {
    pub mass: f64,
    pub inertia_roll: f64,
    pub inertia_pitch: f64,
    pub inertia_yaw: f64,
    pub wing_area: f64,
    pub wing_span: f64,
    pub chord: f64,
    pub max_thrust: f64,
    pub prop_pitch_speed: f64,
    pub throttle_lag: f64,
    /// Share of full thrust an engine makes at idle; zero for electric.
    pub idle_thrust: f64,
    pub cl0: f64,
    pub cl_alpha: f64,
    pub stall_angle: f64,
    pub stall_blend: f64,
    pub cd0: f64,
    pub induced_drag_factor: f64,
    pub cy_beta: f64,
    pub cm0: f64,
    pub cm_alpha: f64,
    pub cm_q: f64,
    pub cm_elevator: f64,
    pub cl_aileron: f64,
    pub cl_p: f64,
    pub cl_beta: f64,
    pub cn_beta: f64,
    pub cn_r: f64,
    pub cn_rudder: f64,
    pub cn_aileron: f64,
}

/// The default interceptor wing, as `PLAYER_WING` defines it.
pub const PLAYER_WING: AeroConfig = AeroConfig {
    mass: 2.2,
    inertia_roll: 0.36,
    inertia_pitch: 0.05,
    inertia_yaw: 0.4,
    wing_area: 0.42,
    wing_span: 1.4,
    chord: 0.3,
    max_thrust: 30.0,
    prop_pitch_speed: 38.0,
    throttle_lag: 0.18,
    idle_thrust: 0.0,
    cl0: 0.05,
    cl_alpha: 4.4,
    stall_angle: 0.209,
    stall_blend: 0.14,
    cd0: 0.045,
    induced_drag_factor: 0.08,
    cy_beta: -0.25,
    cm0: 0.007,
    cm_alpha: -0.35,
    cm_q: -12.0,
    cm_elevator: 0.18,
    cl_aileron: 0.1,
    cl_p: -0.5,
    cl_beta: -0.06,
    cn_beta: 0.04,
    cn_r: -0.06,
    cn_rudder: 0.03,
    cn_aileron: -0.012,
};
