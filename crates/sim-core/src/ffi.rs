//! The C ABI the browser calls into.
//!
//! No wasm-bindgen and no generated glue: every export takes and returns plain
//! numbers, and anything larger than a number travels through a buffer of
//! `f64`s in the module's own memory. JavaScript allocates the buffer with
//! [`sc_alloc`], writes into a `Float64Array` over it and passes the pointer.
//!
//! The order of the fields in those buffers is not written down twice. The
//! module carries it as text — [`sc_config_layout`] and [`sc_state_layout`]
//! return a pointer and length to a comma-separated list of the TypeScript
//! field names — and the bridge in `src/lib/rust/simCore.ts` builds its packers
//! from that, so a field added here cannot be read in the wrong slot there.
//!
//! One aircraft or many: [`sc_fw_step_many`] steps a whole fleet laid out back
//! to back, which is how the engine would hand it over — one call per frame,
//! not one per aircraft per physics step.

use crate::flight::aero;
use crate::flight::atmosphere::{air_density, SEA_LEVEL_DENSITY};
use crate::flight::config::AeroConfig;
use crate::flight::dynamics::{step_fixed_wing, Damage, FixedWingState, FlightEnvironment, FlightInput};
use crate::geo::wgs84::{ecef_to_geodetic, geodetic_to_ecef};
use crate::math::rng::Rng;
use crate::math::{Quat, Vec3};
use crate::render::display_budget::{display_budget, RenderScaleChoice};

/// `AircraftConfig` fields, in buffer order. `idleThrust` is 0 when absent.
pub const CONFIG_LAYOUT: &str = "mass,inertiaRoll,inertiaPitch,inertiaYaw,wingArea,wingSpan,chord,maxThrust,propPitchSpeed,throttleLag,idleThrust,cl0,clAlpha,stallAngle,stallBlend,cd0,inducedDragFactor,cyBeta,cm0,cmAlpha,cmQ,cmElevator,clAileron,clP,clBeta,cnBeta,cnR,cnRudder,cnAileron";
pub const CONFIG_LEN: usize = 29;

/// `AircraftState` fields, in buffer order. Vectors are `.x,.y,.z`;
/// booleans are 0 or 1; `damage.*` and `plantThrustFactor` are inputs only.
pub const STATE_LAYOUT: &str = "position.x,position.y,position.z,velocity.x,velocity.y,velocity.z,orientation.x,orientation.y,orientation.z,orientation.w,angularVelocity.x,angularVelocity.y,angularVelocity.z,throttleCommand,throttle,airworthy,damage.liftFactor,damage.dragFactor,damage.thrustFactor,damage.rollAuthority,damage.pitchAuthority,damage.yawAuthority,damage.rollBias,damage.yawBias,plantThrustFactor,airspeed,groundSpeed,angleOfAttack,sideslip,loadFactor,stalled,propAngle,elevonLeft,elevonRight";
pub const STATE_LEN: usize = 34;

/// Pilot input: pitch, roll, yaw, throttle.
pub const INPUT_LEN: usize = 4;
/// Environment: wind.x, wind.y, wind.z, originHeight.
pub const ENV_LEN: usize = 4;

pub fn config_from_slice(c: &[f64]) -> AeroConfig {
    AeroConfig {
        mass: c[0],
        inertia_roll: c[1],
        inertia_pitch: c[2],
        inertia_yaw: c[3],
        wing_area: c[4],
        wing_span: c[5],
        chord: c[6],
        max_thrust: c[7],
        prop_pitch_speed: c[8],
        throttle_lag: c[9],
        idle_thrust: c[10],
        cl0: c[11],
        cl_alpha: c[12],
        stall_angle: c[13],
        stall_blend: c[14],
        cd0: c[15],
        induced_drag_factor: c[16],
        cy_beta: c[17],
        cm0: c[18],
        cm_alpha: c[19],
        cm_q: c[20],
        cm_elevator: c[21],
        cl_aileron: c[22],
        cl_p: c[23],
        cl_beta: c[24],
        cn_beta: c[25],
        cn_r: c[26],
        cn_rudder: c[27],
        cn_aileron: c[28],
    }
}

pub fn state_from_slice(s: &[f64]) -> FixedWingState {
    FixedWingState {
        position: Vec3::new(s[0], s[1], s[2]),
        velocity: Vec3::new(s[3], s[4], s[5]),
        orientation: Quat::new(s[6], s[7], s[8], s[9]),
        angular_velocity: Vec3::new(s[10], s[11], s[12]),
        throttle_command: s[13],
        throttle: s[14],
        airworthy: s[15] != 0.0,
        damage: Damage {
            lift_factor: s[16],
            drag_factor: s[17],
            thrust_factor: s[18],
            roll_authority: s[19],
            pitch_authority: s[20],
            yaw_authority: s[21],
            roll_bias: s[22],
            yaw_bias: s[23],
        },
        plant_thrust_factor: s[24],
        airspeed: s[25],
        ground_speed: s[26],
        angle_of_attack: s[27],
        sideslip: s[28],
        load_factor: s[29],
        stalled: s[30] != 0.0,
        prop_angle: s[31],
        elevon_left: s[32],
        elevon_right: s[33],
    }
}

pub fn state_to_slice(state: &FixedWingState, s: &mut [f64]) {
    let st = state;
    let values = [
        st.position.x,
        st.position.y,
        st.position.z,
        st.velocity.x,
        st.velocity.y,
        st.velocity.z,
        st.orientation.x,
        st.orientation.y,
        st.orientation.z,
        st.orientation.w,
        st.angular_velocity.x,
        st.angular_velocity.y,
        st.angular_velocity.z,
        st.throttle_command,
        st.throttle,
        if st.airworthy { 1.0 } else { 0.0 },
        st.damage.lift_factor,
        st.damage.drag_factor,
        st.damage.thrust_factor,
        st.damage.roll_authority,
        st.damage.pitch_authority,
        st.damage.yaw_authority,
        st.damage.roll_bias,
        st.damage.yaw_bias,
        st.plant_thrust_factor,
        st.airspeed,
        st.ground_speed,
        st.angle_of_attack,
        st.sideslip,
        st.load_factor,
        if st.stalled { 1.0 } else { 0.0 },
        st.prop_angle,
        st.elevon_left,
        st.elevon_right,
    ];
    s[..STATE_LEN].copy_from_slice(&values);
}

/// Steps `count` aircraft `steps` times each. Returns the index of the first
/// one that diverged, or -1; a diverged aircraft is left at its last finite
/// state and the rest are still stepped.
///
/// # Safety
/// Each pointer must address `count` back-to-back records of its layout's
/// length, inside this module's memory.
#[no_mangle]
pub unsafe extern "C" fn sc_fw_step_many(
    count: u32,
    configs: *const f64,
    states: *mut f64,
    inputs: *const f64,
    envs: *const f64,
    dt: f64,
    steps: u32,
) -> i32 {
    let n = count as usize;
    let configs = std::slice::from_raw_parts(configs, n * CONFIG_LEN);
    let states = std::slice::from_raw_parts_mut(states, n * STATE_LEN);
    let inputs = std::slice::from_raw_parts(inputs, n * INPUT_LEN);
    let envs = std::slice::from_raw_parts(envs, n * ENV_LEN);
    let mut first_bad = -1;
    for i in 0..n {
        let config = config_from_slice(&configs[i * CONFIG_LEN..]);
        let slot = &mut states[i * STATE_LEN..(i + 1) * STATE_LEN];
        let mut state = state_from_slice(slot);
        let inp = &inputs[i * INPUT_LEN..];
        let input = FlightInput { pitch: inp[0], roll: inp[1], yaw: inp[2], throttle: inp[3] };
        let e = &envs[i * ENV_LEN..];
        let env = FlightEnvironment { wind: Vec3::new(e[0], e[1], e[2]), origin_height: e[3] };
        for _ in 0..steps {
            let before = state;
            if step_fixed_wing(&mut state, &config, &input, &env, dt).is_err() {
                state = before;
                if first_bad < 0 {
                    first_bad = i as i32;
                }
                break;
            }
        }
        state_to_slice(&state, slot);
    }
    first_bad
}

/// Steps one aircraft. See [`sc_fw_step_many`].
///
/// # Safety
/// As for [`sc_fw_step_many`] with a count of one.
#[no_mangle]
pub unsafe extern "C" fn sc_fw_step(
    config: *const f64,
    state: *mut f64,
    input: *const f64,
    env: *const f64,
    dt: f64,
    steps: u32,
) -> i32 {
    sc_fw_step_many(1, config, state, input, env, dt, steps)
}

/// Allocates `len` zeroed `f64`s and returns their address.
#[no_mangle]
pub extern "C" fn sc_alloc(len: u32) -> *mut f64 {
    let mut buffer = vec![0.0f64; len as usize].into_boxed_slice();
    let ptr = buffer.as_mut_ptr();
    std::mem::forget(buffer);
    ptr
}

/// Frees what [`sc_alloc`] handed out, given the same length.
///
/// # Safety
/// `ptr` and `len` must be exactly what one `sc_alloc` call returned and took.
#[no_mangle]
pub unsafe extern "C" fn sc_free(ptr: *mut f64, len: u32) {
    if ptr.is_null() {
        return;
    }
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len as usize)));
}

#[no_mangle]
pub extern "C" fn sc_config_layout() -> *const u8 {
    CONFIG_LAYOUT.as_ptr()
}
#[no_mangle]
pub extern "C" fn sc_config_layout_len() -> u32 {
    CONFIG_LAYOUT.len() as u32
}
#[no_mangle]
pub extern "C" fn sc_state_layout() -> *const u8 {
    STATE_LAYOUT.as_ptr()
}
#[no_mangle]
pub extern "C" fn sc_state_layout_len() -> u32 {
    STATE_LAYOUT.len() as u32
}

#[no_mangle]
pub extern "C" fn sc_air_density(altitude: f64) -> f64 {
    air_density(altitude)
}

/// # Safety
/// `config` must address one config record.
#[no_mangle]
pub unsafe extern "C" fn sc_stall_speed(config: *const f64, density: f64) -> f64 {
    let c = config_from_slice(std::slice::from_raw_parts(config, CONFIG_LEN));
    aero::stall_speed(&c, density, 1.0)
}

/// # Safety
/// `config` must address one config record.
#[no_mangle]
pub unsafe extern "C" fn sc_max_level_speed(config: *const f64, density: f64) -> f64 {
    let c = config_from_slice(std::slice::from_raw_parts(config, CONFIG_LEN));
    aero::max_level_speed(&c, density, 1.0, 1.0)
}

/// # Safety
/// `config` must address one config record.
#[no_mangle]
pub unsafe extern "C" fn sc_level_throttle(config: *const f64, speed: f64, density: f64) -> f64 {
    let c = config_from_slice(std::slice::from_raw_parts(config, CONFIG_LEN));
    aero::level_throttle(&c, speed, density, 1.0, 1.0)
}

#[no_mangle]
pub extern "C" fn sc_sea_level_density() -> f64 {
    SEA_LEVEL_DENSITY
}

/// Writes x, y, z.
///
/// # Safety
/// `out` must address three `f64`s.
#[no_mangle]
pub unsafe extern "C" fn sc_geodetic_to_ecef(lat: f64, lon: f64, height: f64, out: *mut f64) {
    let v = geodetic_to_ecef(lat, lon, height);
    let o = std::slice::from_raw_parts_mut(out, 3);
    o.copy_from_slice(&[v.x, v.y, v.z]);
}

/// Writes latitude, longitude, height.
///
/// # Safety
/// `out` must address three `f64`s.
#[no_mangle]
pub unsafe extern "C" fn sc_ecef_to_geodetic(x: f64, y: f64, z: f64, out: *mut f64) {
    let g = ecef_to_geodetic(Vec3::new(x, y, z));
    let o = std::slice::from_raw_parts_mut(out, 3);
    o.copy_from_slice(&[g.latitude, g.longitude, g.height]);
}

/// One mulberry32 draw from `*state`, which is advanced in place.
///
/// # Safety
/// `state` must address one `u32`.
#[no_mangle]
pub unsafe extern "C" fn sc_rng_next(state: *mut u32) -> f64 {
    let mut rng = Rng::from_u32(*state);
    let value = rng.next();
    *state = rng.state();
    value
}

/// `choice` ≤ 0 is `auto`; anything else is the fixed scale. Writes
/// resolutionScale, msaaSamples, detailFactor, renderedPixels.
///
/// # Safety
/// `out` must address four `f64`s.
#[no_mangle]
pub unsafe extern "C" fn sc_display_budget(
    css_width: f64,
    css_height: f64,
    preset_scale: f64,
    msaa_samples: f64,
    choice: f64,
    out: *mut f64,
) {
    let choice = if choice > 0.0 { RenderScaleChoice::Fixed(choice) } else { RenderScaleChoice::Auto };
    let b = display_budget(css_width, css_height, preset_scale, msaa_samples, choice);
    let o = std::slice::from_raw_parts_mut(out, 4);
    o.copy_from_slice(&[b.resolution_scale, f64::from(b.msaa_samples), b.detail_factor, b.rendered_pixels]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_have_the_lengths_the_records_do() {
        assert_eq!(CONFIG_LAYOUT.split(',').count(), CONFIG_LEN);
        assert_eq!(STATE_LAYOUT.split(',').count(), STATE_LEN);
    }

    #[test]
    fn a_state_survives_the_buffer() {
        let state = FixedWingState::spawn(Vec3::new(1.0, 2.0, 3.0), 45.0, 5.0, -10.0, 20.0, 0.5);
        let mut buffer = [0.0; STATE_LEN];
        state_to_slice(&state, &mut buffer);
        assert_eq!(state_from_slice(&buffer), state);
    }
}
