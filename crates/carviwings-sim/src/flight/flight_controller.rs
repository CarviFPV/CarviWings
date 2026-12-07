//! The flight controller sitting between the sticks and the airframe.
//!
//! Ported from `src/sim/flight/flightController.ts`.
//!
//! The simulator has always flown the wing raw: whatever the pilot asked for
//! went straight to the elevons. That is manual, and it is still here. This
//! is everything else a modern wing carries — the rates a flight controller
//! holds, self-levelling, a course to hold, a height to hold, and a way home
//! — written as one controller that takes the pilot's [`FlightInput`] and
//! hands back the [`FlightInput`] the flight model should actually fly.
//!
//! Nothing here can move an aircraft. Every mode ends in a stick position,
//! so an assisted wing is flown by the same aerodynamics as an unassisted
//! one and can be stalled, over-banked and flown into a hill exactly like
//! one. What the assists buy is a pilot who does not have to.
//!
//! The layering is the one an INAV wing has:
//!
//! ```text
//! manual ──────────────────────────────────────────► sticks through
//! acro ───────────────► rate loops ────────────────► sticks
//! angle ──────────────► attitude loops ────────────► sticks
//! + course hold ──────► heading → bank ────────────► roll
//! + altitude hold ────► height → climb → pitch ────► pitch, throttle
//! RTH ────────────────► navigation, over all of it ► everything
//! ```
//!
//! With one thing underneath all of it on a multirotor: a tailsitter carries
//! its camera looking up its own body, so the rate loops are run in the frame
//! the pilot is looking down and the commands are rotated back into the
//! airframe's on the way out (see [`RotorConfig::stick_mix_deg`]).

use crate::ai::autopilot::{fly_toward, AutopilotGoal};
use crate::ai::{AvoidanceCommand, TerrainAvoidance};
use crate::flight::flight_modes::{
    return_altitude, FlightMode, FlightModeSettings, RthArrival, RthStage,
    DEFAULT_FLIGHT_MODE_SETTINGS,
};
use crate::flight::multirotor::{tilt_angle, tilted_hover_throttle};
use crate::flight::physics::stall_speed;
use crate::flight::rates::{rate_command, ControlRates};
use crate::flight::state::AircraftState;
use crate::input::FlightInput;
use crate::math::quat::to_heading_pitch_roll;
use crate::math::scalar::{clamp, normalize_degrees, DEG_TO_RAD, RAD_TO_DEG};
use crate::math::vec3::Vec3;
use crate::terrain::TerrainSampler;

/// Control gains for the assisted modes.
///
/// Deliberately a little softer than the AI's: an enemy is flown by numbers
/// and a pilot is flown by hand, and a self-levelling mode that snaps is
/// worse to fly than one that settles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightModeGains {
    /// Degrees of bank commanded per degree of heading error.
    pub heading_to_bank: f64,
    /// Roll command per degree of bank error.
    pub bank_gain: f64,
    /// Roll damping per degree per second of roll rate.
    pub roll_rate_damping: f64,
    /// Pitch command per degree of attitude error, in angle mode.
    pub pitch_gain: f64,
    /// Pitch damping per degree per second of pitch rate.
    pub pitch_rate_damping: f64,
    /// Climb demand in m/s per metre of altitude error.
    pub altitude_gain: f64,
    /// Largest climb and descent altitude hold will ask for, m/s.
    pub max_climb: f64,
    pub max_sink: f64,
    /// Pitch command per m/s of vertical speed error.
    pub climb_gain: f64,
    /// Back pressure added for the load factor a bank costs.
    pub bank_compensation: f64,
    /// Yaw command per degree of sideslip, to keep an assisted turn
    /// coordinated.
    pub yaw_coordination: f64,
    /// Airspeed margin over the stall the assists protect, as a multiplier.
    pub stall_margin: f64,
    /// Throttle added per m/s of commanded climb, while holding altitude.
    pub climb_throttle: f64,
    /// Throttle added per m/s the airspeed has fallen below the guard.
    pub speed_guard_gain: f64,
}

pub const FLIGHT_MODE_GAINS: FlightModeGains = FlightModeGains {
    heading_to_bank: 1.6,
    bank_gain: 0.05,
    roll_rate_damping: 0.0065,
    pitch_gain: 0.05,
    pitch_rate_damping: 0.006,
    altitude_gain: 0.12,
    max_climb: 7.0,
    max_sink: -7.0,
    climb_gain: 0.22,
    bank_compensation: 0.16,
    yaw_coordination: 0.035,
    stall_margin: 1.3,
    climb_throttle: 0.03,
    speed_guard_gain: 0.08,
};

/// The rate loop that flies acro, in the same two terms a flight controller
/// uses on this axis.
///
/// Proportional alone always droops: holding a rate takes a steady elevon
/// deflection, and a proportional term can only produce one out of an error,
/// so the wing would settle short of whatever it was asked for. The integral
/// is what removes that. There is no derivative term: the airframe's own
/// damping derivatives are strongly stabilising and the rate being chased is
/// measured, not estimated.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateLoopGains {
    /// Stick per degree per second of rate error.
    pub proportional: f64,
    /// Stick per degree of accumulated error.
    pub integral: f64,
    /// Largest error the integral will carry, degrees. Bounded so an
    /// authority it does not have cannot wind up into a stop it then takes
    /// seconds to come out of.
    pub integral_limit: f64,
}

pub const RATE_LOOP_GAINS: RateLoopGains = RateLoopGains {
    proportional: 0.0025,
    integral: 0.02,
    integral_limit: 60.0,
};

/// Control gains for an assisted multirotor.
///
/// A separate set rather than the wing's with different numbers, because the
/// axes do different jobs: a banked quadcopter slides sideways and keeps
/// pointing where it was, so a course is held on the yaw axis; and it holds
/// height with the throttle, because that is the only thing on it that makes
/// the aircraft go up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotorModeGains {
    /// Yaw command per degree of heading error, holding a course.
    pub heading_gain: f64,
    /// Yaw damping per degree per second of yaw rate.
    pub yaw_rate_damping: f64,
    /// Roll or pitch command per degree of attitude error, in angle mode.
    pub tilt_gain: f64,
    /// Attitude damping per degree per second of rotation.
    pub tilt_rate_damping: f64,
    /// Climb demand in m/s per metre of altitude error.
    pub altitude_gain: f64,
    /// Largest climb and descent altitude hold will ask for, m/s.
    pub max_climb: f64,
    pub max_sink: f64,
    /// Throttle per m/s of vertical speed error.
    pub climb_gain: f64,
}

pub const ROTOR_MODE_GAINS: RotorModeGains = RotorModeGains {
    heading_gain: 0.02,
    yaw_rate_damping: 0.0035,
    tilt_gain: 0.05,
    tilt_rate_damping: 0.006,
    altitude_gain: 0.5,
    max_climb: 6.0,
    max_sink: -5.0,
    climb_gain: 0.06,
};

/// The rate loop for a multirotor: far softer than the wing's, and it has to
/// be. A 293 g quadcopter's rotors can put fifty thousand degrees a second
/// squared into it whatever the airspeed, so a loop tuned for the wing would
/// answer a stick movement with a bounce.
pub const ROTOR_RATE_LOOP_GAINS: RateLoopGains = RateLoopGains {
    proportional: 0.0005,
    integral: 0.005,
    integral_limit: 200.0,
};

/// Which axis a rate loop is flying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateAxis {
    Roll,
    Pitch,
}

/// Stick deflection that counts as the pilot asking for something.
pub const STICK_DEADBAND: f64 = 0.08;
/// Deflection that takes a return home off the pilot's hands and back onto
/// them.
pub const OVERRIDE_DEFLECTION: f64 = 0.25;

/// How close to the return altitude counts as having reached it, metres.
const CLIMB_TOLERANCE: f64 = 8.0;
/// A climb-first leg is abandoned after this long, whatever it reached.
const CLIMB_TIMEOUT: f64 = 45.0;
/// How far ahead the climb-first leg aims, metres.
const CLIMB_LEAD: f64 = 3000.0;
/// How far round the loiter circle the aircraft aims, degrees.
const LOITER_LEAD: f64 = 55.0;
/// Sink rate flown on the way down to a return landing, m/s.
const LAND_SINK: f64 = 2.0;
/// Height above home the descending circle is left at, metres. From here the
/// approach is committed: it stops chasing the field and goes straight ahead,
/// wings level, because a wing that is still turning when it meets the ground
/// puts a tip in first.
const LAND_FINAL_AGL: f64 = 40.0;
/// How far ahead the committed approach aims, metres.
const LAND_RUNOUT: f64 = 1500.0;
/// How far below home the descent is aimed, metres. Aiming exactly at the
/// surface makes the loop flare out and float.
const LAND_UNDERSHOOT: f64 = 2.0;
/// Power left on for the committed approach: enough to hold the return speed
/// all the way down rather than to arrive slowly.
const LAND_THROTTLE: f64 = 0.4;
/// How often the terrain probes are re-run, seconds.
const AVOIDANCE_INTERVAL: f64 = 0.25;
/// Clearance a return home keeps over the ground, metres.
const AVOIDANCE_MARGIN: f64 = 70.0;

/// The interceptor wing's delivered stick rates — the controller's defaults,
/// from the UAV catalogue (`src/sim/flight/uav.ts`).
pub const INTERCEPTOR_DEFAULT_RATES: ControlRates = ControlRates {
    roll_rate: 360.0,
    pitch_rate: 130.0,
    roll_expo: 0.15,
    pitch_expo: 0.2,
};

/// What the flight controller is doing, for the instruments to report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlightModeStatus {
    pub mode: FlightMode,
    pub course_hold: bool,
    pub altitude_hold: bool,
    pub return_home: bool,
    /// Which part of a return is being flown, or [`None`] when none is.
    pub rth_stage: Option<RthStage>,
    /// The course being held, degrees. Meaningless unless [`course_hold`].
    pub held_course: f64,
    /// The height being held, local metres. Meaningless unless
    /// [`altitude_hold`].
    pub held_altitude: f64,
    /// Horizontal distance to home, metres.
    pub home_distance: f64,
    /// Compass bearing to home, degrees.
    pub home_bearing: f64,
}

/// The controller itself: one per aircraft, stepped once per physics step.
///
/// The terrain and avoidance samplers are borrowed, not owned — the
/// application layer owns them and hands them in, exactly as the TypeScript
/// original takes them as options.
pub struct FlightModeController<'a> {
    settings: FlightModeSettings,
    rates: ControlRates,
    terrain: Option<&'a dyn TerrainSampler>,
    avoidance: Option<&'a dyn TerrainAvoidance>,

    /// Accumulated rate error on each axis, degrees.
    roll_error: f64,
    pitch_error: f64,

    mode: FlightMode,
    course_hold: bool,
    altitude_hold: bool,
    return_home: bool,

    /// Latched on the next step rather than at the moment a switch is thrown.
    latch_course: bool,
    latch_altitude: bool,

    held_course: f64,
    held_altitude: f64,

    home: Vec3,
    home_ground: f64,
    home_distance: f64,
    home_bearing: f64,

    rth_stage: RthStage,
    rth_altitude: f64,
    rth_course: f64,
    climb_seconds: f64,
    loiter_sign: f64,
    land_altitude: f64,
    /// Latched when the approach commits; [`None`] until then.
    land_course: Option<f64>,

    avoidance_timer: f64,
    avoidance_command: AvoidanceCommand,

    goal_target: Vec3,
}

impl Default for FlightModeController<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> FlightModeController<'a> {
    /// A controller on the delivered settings and the interceptor's rates,
    /// with no terrain or avoidance plugged in.
    pub fn new() -> Self {
        Self::with_options(
            DEFAULT_FLIGHT_MODE_SETTINGS,
            INTERCEPTOR_DEFAULT_RATES,
            None,
            None,
        )
    }

    /// A controller configured for one airframe.
    pub fn with_options(
        settings: FlightModeSettings,
        rates: ControlRates,
        terrain: Option<&'a dyn TerrainSampler>,
        avoidance: Option<&'a dyn TerrainAvoidance>,
    ) -> Self {
        Self {
            settings,
            rates,
            terrain,
            avoidance,
            roll_error: 0.0,
            pitch_error: 0.0,
            mode: settings.default_mode,
            course_hold: false,
            altitude_hold: false,
            return_home: false,
            latch_course: false,
            latch_altitude: false,
            held_course: 0.0,
            held_altitude: 0.0,
            home: Vec3::ZERO,
            home_ground: 0.0,
            home_distance: 0.0,
            home_bearing: 0.0,
            rth_stage: RthStage::Cruise,
            rth_altitude: f64::NAN,
            rth_course: 0.0,
            climb_seconds: 0.0,
            loiter_sign: 1.0,
            land_altitude: 0.0,
            land_course: None,
            avoidance_timer: 0.0,
            avoidance_command: AvoidanceCommand::neutral(),
            goal_target: Vec3::ZERO,
        }
    }

    // --- Configuration -------------------------------------------------------

    /// Applies a change to the parameters mid-flight.
    ///
    /// The engaged modes are deliberately left alone: a pilot who raises the
    /// bank limit from the pause menu wants a wider turn, not their altitude
    /// hold dropped.
    pub fn set_settings(&mut self, settings: FlightModeSettings) {
        self.settings = settings;
    }

    pub fn parameters(&self) -> FlightModeSettings {
        self.settings
    }

    /// Re-tunes the rates mid-flight.
    ///
    /// The accumulated error goes with them: it was wound on to hold the old
    /// rate, and carrying it across would answer the first stick movement
    /// after the change with the deflection the previous tune had settled at.
    pub fn set_rates(&mut self, rates: ControlRates) {
        self.rates = rates;
        self.roll_error = 0.0;
        self.pitch_error = 0.0;
    }

    pub fn control_rates(&self) -> ControlRates {
        self.rates
    }

    /// Records where home is.
    ///
    /// The launch point, once, for the whole flight — not wherever a
    /// replacement airframe happened to appear.
    pub fn set_home(&mut self, position: Vec3) {
        self.home = position;
        self.home_ground = self.terrain.map_or(position.z, |terrain| {
            terrain.height_at(position.x, position.y)
        });
    }

    pub fn home_point(&self) -> Vec3 {
        self.home
    }

    // --- Switches ------------------------------------------------------------

    pub fn active_mode(&self) -> FlightMode {
        self.mode
    }

    /// Steps to the next stabilisation mode: manual, acro, angle, and round.
    pub fn cycle_mode(&mut self) -> FlightMode {
        let index = FlightMode::ALL
            .iter()
            .position(|m| *m == self.mode)
            .unwrap_or(0);
        let next = FlightMode::ALL[(index + 1) % FlightMode::ALL.len()];
        self.set_mode(next);
        self.mode
    }

    pub fn set_mode(&mut self, mode: FlightMode) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        // Whatever the rate loops had wound on was for the mode being left.
        self.roll_error = 0.0;
        self.pitch_error = 0.0;
    }

    pub fn toggle_course_hold(&mut self) -> bool {
        self.set_course_hold(!self.course_hold);
        self.course_hold
    }

    pub fn set_course_hold(&mut self, on: bool) {
        if on == self.course_hold {
            return;
        }
        self.course_hold = on;
        self.latch_course = on;
    }

    pub fn toggle_altitude_hold(&mut self) -> bool {
        self.set_altitude_hold(!self.altitude_hold);
        self.altitude_hold
    }

    pub fn set_altitude_hold(&mut self, on: bool) {
        if on == self.altitude_hold {
            return;
        }
        self.altitude_hold = on;
        self.latch_altitude = on;
    }

    pub fn toggle_return_home(&mut self) -> bool {
        self.set_return_home(!self.return_home);
        self.return_home
    }

    /// Starts or abandons a return home.
    ///
    /// Coming out of one re-latches whatever holds were engaged underneath
    /// it, so the aircraft picks up the course and height it is on rather
    /// than snapping back to the ones it left ten kilometres ago.
    pub fn set_return_home(&mut self, on: bool) {
        if on == self.return_home {
            return;
        }
        self.return_home = on;
        // A return flies its own loops, so whatever the rate loops were
        // holding is stale by the time the aircraft is handed back.
        self.roll_error = 0.0;
        self.pitch_error = 0.0;
        if on {
            // The stage and the altitude are worked out on the first step,
            // where there is an aircraft to read them from.
            self.rth_stage = RthStage::Climb;
            self.climb_seconds = 0.0;
            self.rth_altitude = f64::NAN;
        } else {
            self.latch_course = self.course_hold;
            self.latch_altitude = self.altitude_hold;
        }
    }

    /// Puts every assist away. Used when the airframe is replaced.
    pub fn reset(&mut self) {
        self.mode = self.settings.default_mode;
        self.course_hold = false;
        self.altitude_hold = false;
        self.return_home = false;
        self.latch_course = false;
        self.latch_altitude = false;
        self.roll_error = 0.0;
        self.pitch_error = 0.0;
    }

    // --- Reporting -----------------------------------------------------------

    /// What the controller is doing.
    pub fn describe(&self) -> FlightModeStatus {
        FlightModeStatus {
            mode: self.mode,
            course_hold: self.course_hold,
            altitude_hold: self.altitude_hold,
            return_home: self.return_home,
            rth_stage: if self.return_home {
                Some(self.rth_stage)
            } else {
                None
            },
            held_course: self.held_course,
            held_altitude: self.held_altitude,
            home_distance: self.home_distance,
            home_bearing: self.home_bearing,
        }
    }
}

impl FlightModeController<'_> {
    // --- Flying --------------------------------------------------------------

    /// Turns the pilot's stick positions into the ones the airframe flies.
    pub fn update(&mut self, state: &AircraftState, pilot: &FlightInput, dt: f64) -> FlightInput {
        let mut out = *pilot;

        let dx = self.home.x - state.position.x;
        let dy = self.home.y - state.position.y;
        self.home_distance = dx.hypot(dy);
        self.home_bearing = normalize_degrees(dx.atan2(dy) * RAD_TO_DEG);

        // There is nothing to stabilise on the ground and nothing to fly in a
        // wreck. Both put the assists away rather than leaving a mode engaged
        // that is quietly doing nothing.
        if !state.status.is_airworthy() || state.status.is_grounded() {
            self.course_hold = false;
            self.altitude_hold = false;
            self.return_home = false;
            // A wing on its belly is not rotating and cannot be made to: the
            // rate loops would spend a take-off roll winding elevon on against
            // a rate the ground is holding at zero, and hand the pilot full
            // stick the moment it flew off.
            self.roll_error = 0.0;
            self.pitch_error = 0.0;
            return out;
        }

        if self.return_home {
            let override_rth = self.settings.rth.allow_stick_override && stick_moved(pilot);
            if override_rth {
                self.set_return_home(false);
            } else {
                return self.fly_home(state, dt);
            }
        }

        self.stabilise(state, pilot, dt, &mut out)
    }

    /// The rate loops, angle mode and the two holds, in overriding order.
    fn stabilise(
        &mut self,
        state: &AircraftState,
        pilot: &FlightInput,
        dt: f64,
        out: &mut FlightInput,
    ) -> FlightInput {
        if state.config.rotor.is_some() {
            self.stabilise_rotor(state, pilot, dt, out)
        } else {
            self.stabilise_wing(state, pilot, dt, out)
        }
    }

    /// The same modes on a multirotor.
    ///
    /// Every one of them means what it means on a quadcopter rather than on
    /// a wing: acro is the rate loops, angle leans the airframe to the stick,
    /// a held course is held on the yaw axis, and a held altitude is held on
    /// the throttle with the pitch stick left to the pilot.
    fn stabilise_rotor(
        &mut self,
        state: &AircraftState,
        pilot: &FlightInput,
        dt: f64,
        out: &mut FlightInput,
    ) -> FlightInput {
        let s = self.settings;
        let g = &ROTOR_MODE_GAINS;
        let angles = to_heading_pitch_roll(state.orientation);
        let roll_rate_deg = state.angular_velocity.x * RAD_TO_DEG;
        let pitch_rate_deg = -state.angular_velocity.y * RAD_TO_DEG;
        let yaw_rate_deg = -state.angular_velocity.z * RAD_TO_DEG;

        // --- The frame the pilot is flying in ---------------------------------
        // Zero on everything with its camera down the nose, which is every
        // multirotor but the tailsitter: there the pair has to be rotated —
        // the rates the loops measure into the frame the pilot sees them in,
        // and the commands they produce back out of it. Pitch is the same
        // axis either way and is left alone.
        let mix = state.config.rotor.map_or(0.0, |rotor| rotor.stick_mix_deg) * DEG_TO_RAD;
        let mix_cos = mix.cos();
        let mix_sin = mix.sin();
        let view_roll_rate = roll_rate_deg * mix_cos - yaw_rate_deg * mix_sin;
        let view_yaw_rate = roll_rate_deg * mix_sin + yaw_rate_deg * mix_cos;

        if self.latch_course {
            self.held_course = angles.heading_deg;
            self.latch_course = false;
        }
        if self.latch_altitude {
            self.held_altitude = state.position.z;
            self.latch_altitude = false;
        }

        let angle = self.mode == FlightMode::Angle;
        let acro = self.mode == FlightMode::Acro;
        // Angle mode is the one that does not get the rotation: it is holding
        // an attitude against the earth, and the earth does not care where
        // the camera is pointing.
        let rotated = mix != 0.0 && !angle;
        if !angle && !acro && !self.course_hold && !self.altitude_hold {
            return if rotated {
                self.to_body_axes(out, mix_cos, mix_sin)
            } else {
                *out
            };
        }

        // --- Roll and pitch -----------------------------------------------------
        let tilt_limit = state.config.rotor.map_or(55.0, |rotor| rotor.max_tilt_deg);
        if angle {
            let bank = clamp(pilot.roll * s.max_bank_deg, -tilt_limit, tilt_limit);
            out.roll = clamp(
                (bank - angles.roll_deg) * g.tilt_gain - roll_rate_deg * g.tilt_rate_damping,
                -1.0,
                1.0,
            );
            let nose = clamp(pilot.pitch * s.max_pitch_deg, -tilt_limit, tilt_limit);
            out.pitch = clamp(
                (nose - angles.pitch_deg) * g.tilt_gain - pitch_rate_deg * g.tilt_rate_damping,
                -1.0,
                1.0,
            );
            self.roll_error = 0.0;
            self.pitch_error = 0.0;
        } else if acro {
            out.roll = self.hold_rate(
                rate_command(pilot.roll, self.rates.roll_rate, self.rates.roll_expo),
                if rotated {
                    view_roll_rate
                } else {
                    roll_rate_deg
                },
                dt,
                RateAxis::Roll,
                &ROTOR_RATE_LOOP_GAINS,
            );
            out.pitch = self.hold_rate(
                rate_command(pilot.pitch, self.rates.pitch_rate, self.rates.pitch_expo),
                pitch_rate_deg,
                dt,
                RateAxis::Pitch,
                &ROTOR_RATE_LOOP_GAINS,
            );
        } else {
            // Manual, under one of the holds: the sticks are the mixer.
            self.roll_error = 0.0;
            self.pitch_error = 0.0;
        }

        // --- Yaw ----------------------------------------------------------------
        // This is where a course is held on a multirotor. Banking one does not
        // turn it, it slides it sideways, so a heading is a yaw problem.
        if self.course_hold {
            if pilot.yaw.abs() > STICK_DEADBAND {
                self.held_course =
                    normalize_degrees(self.held_course + pilot.yaw * s.course_trim_rate * dt);
            }
            let error = ((self.held_course - angles.heading_deg + 540.0) % 360.0) - 180.0;
            out.yaw = clamp(
                error * g.heading_gain
                    - if rotated { view_yaw_rate } else { yaw_rate_deg } * g.yaw_rate_damping,
                -1.0,
                1.0,
            );
        }

        // --- Throttle -----------------------------------------------------------
        if self.altitude_hold {
            if pilot.pitch.abs() > STICK_DEADBAND && !angle && !acro {
                // Nothing else is using the pitch stick, so it walks the height.
                self.held_altitude += pilot.pitch * s.altitude_trim_rate * dt;
            }
            let climb = clamp(
                (self.held_altitude - state.position.z) * g.altitude_gain,
                g.max_sink,
                g.max_climb,
            );
            let pack_factor = state
                .powerplant
                .as_ref()
                .map_or(1.0, |plant| plant.thrust_factor);
            let hover = tilted_hover_throttle(
                &state.config,
                tilt_angle(angles.pitch_deg, angles.roll_deg),
                pack_factor * state.damage.thrust_factor,
            );
            out.throttle = clamp(hover + (climb - state.velocity.z) * g.climb_gain, 0.0, 1.0);
        }

        if rotated {
            self.to_body_axes(out, mix_cos, mix_sin)
        } else {
            *out
        }
    }
}

impl FlightModeController<'_> {
    /// Turns the pair of commands the pilot made in their own frame into the
    /// pair the airframe has to make to produce it.
    ///
    /// The transpose of the rotation the rates came in through, so the two
    /// are exactly each other's inverse and a stick held still asks for a
    /// rotation that stays still. Clamped because two axes at once can ask
    /// the mixer for more than one stick's worth.
    fn to_body_axes(&self, out: &FlightInput, cos: f64, sin: f64) -> FlightInput {
        FlightInput {
            pitch: out.pitch,
            roll: clamp(out.roll * cos + out.yaw * sin, -1.0, 1.0),
            yaw: clamp(-out.roll * sin + out.yaw * cos, -1.0, 1.0),
            throttle: out.throttle,
        }
    }

    /// The wing's own loops.
    fn stabilise_wing(
        &mut self,
        state: &AircraftState,
        pilot: &FlightInput,
        dt: f64,
        out: &mut FlightInput,
    ) -> FlightInput {
        let s = self.settings;
        let g = &FLIGHT_MODE_GAINS;
        let angles = to_heading_pitch_roll(state.orientation);
        let roll_rate_deg = state.angular_velocity.x * RAD_TO_DEG;
        let pitch_rate_deg = -state.angular_velocity.y * RAD_TO_DEG;

        if self.latch_course {
            self.held_course = angles.heading_deg;
            self.latch_course = false;
        }
        if self.latch_altitude {
            self.held_altitude = state.position.z;
            self.latch_altitude = false;
        }

        let angle = self.mode == FlightMode::Angle;
        let acro = self.mode == FlightMode::Acro;
        let assisted = angle || self.course_hold || self.altitude_hold;
        if !assisted && !acro {
            return *out;
        }

        // --- Roll ---------------------------------------------------------------
        if self.course_hold {
            // The roll stick walks the course being held rather than banking
            // the wing: this is a heading knob, which is what makes it flyable
            // with one hand while the other does something else.
            if pilot.roll.abs() > STICK_DEADBAND {
                self.held_course =
                    normalize_degrees(self.held_course + pilot.roll * s.course_trim_rate * dt);
            }
            let error = ((self.held_course - angles.heading_deg + 540.0) % 360.0) - 180.0;
            let bank = clamp(error * g.heading_to_bank, -s.max_bank_deg, s.max_bank_deg);
            out.roll = hold_bank(bank, angles.roll_deg, roll_rate_deg);
            self.roll_error = 0.0;
        } else if angle {
            out.roll = hold_bank(pilot.roll * s.max_bank_deg, angles.roll_deg, roll_rate_deg);
            self.roll_error = 0.0;
        } else if acro {
            // The stick is a roll rate, and the loop goes and gets it.
            let demand = rate_command(pilot.roll, self.rates.roll_rate, self.rates.roll_expo);
            out.roll = self.hold_rate(demand, roll_rate_deg, dt, RateAxis::Roll, &RATE_LOOP_GAINS);
        } else {
            // Manual, under a height being held: the roll stick is the elevons.
            self.roll_error = 0.0;
        }

        // --- Pitch and throttle -------------------------------------------------
        if self.altitude_hold {
            if pilot.pitch.abs() > STICK_DEADBAND {
                self.held_altitude += pilot.pitch * s.altitude_trim_rate * dt;
            }
            let climb = clamp(
                (self.held_altitude - state.position.z) * g.altitude_gain,
                g.max_sink,
                g.max_climb,
            );
            let mut pitch = (climb - state.velocity.z) * g.climb_gain;
            // A banked wing has to pull harder just to hold height.
            let load = 1.0 / (angles.roll_deg * DEG_TO_RAD).cos().max(0.25);
            pitch += (load - 1.0) * g.bank_compensation;
            out.pitch = clamp(pitch, -1.0, 1.0);

            // The pilot still owns the power. Altitude hold only leans on it:
            // a little for the climb it is asking for, and as much as it takes
            // to keep the wing off the stall.
            let mut throttle = pilot.throttle + climb.max(0.0) * g.climb_throttle;
            let guard = self.stall_guard(state);
            if state.airspeed < guard {
                throttle += (guard - state.airspeed) * g.speed_guard_gain;
            }
            out.throttle = clamp(throttle, 0.0, 1.0);
            self.pitch_error = 0.0;
        } else if angle {
            let target = pilot.pitch * s.max_pitch_deg;
            out.pitch = clamp(
                (target - angles.pitch_deg) * g.pitch_gain - pitch_rate_deg * g.pitch_rate_damping,
                -1.0,
                1.0,
            );
            self.pitch_error = 0.0;
        } else if acro {
            let demand = rate_command(pilot.pitch, self.rates.pitch_rate, self.rates.pitch_expo);
            out.pitch = self.hold_rate(
                demand,
                pitch_rate_deg,
                dt,
                RateAxis::Pitch,
                &RATE_LOOP_GAINS,
            );
        } else {
            // Manual, under a course being held: the pitch stick is the elevons.
            self.pitch_error = 0.0;
        }

        // Acro is the airframe with a gyro on it, not an assist: it holds the
        // rate it was asked for and nothing else. No stall guard, and no
        // coordination.
        if !assisted {
            return *out;
        }

        // --- Stall protection ---------------------------------------------------
        // The assists are allowed to fly the aircraft, not to hold it in a
        // stall.
        let guard = self.stall_guard(state);
        if state.airspeed < guard {
            out.pitch = out.pitch.min(0.0) - (guard - state.airspeed) * 0.09;
            out.pitch = clamp(out.pitch, -1.0, 1.0);
        }

        // --- Yaw ----------------------------------------------------------------
        // Only when the pilot is not asking for sideslip themselves.
        if pilot.yaw.abs() <= STICK_DEADBAND {
            out.yaw = clamp(state.sideslip * RAD_TO_DEG * g.yaw_coordination, -0.5, 0.5);
        }

        *out
    }

    /// Elevon command that puts a measured rotation rate on the demanded one.
    ///
    /// Proportional and integral, in degrees per second and degrees. The
    /// integral is only kept when it is not being asked to push a command
    /// that is already against its stop further into it, which is what stops
    /// a wing that has run out of authority from carrying a wound-up
    /// deflection into the recovery.
    fn hold_rate(
        &mut self,
        demand_deg: f64,
        measured_deg: f64,
        dt: f64,
        axis: RateAxis,
        gains: &RateLoopGains,
    ) -> f64 {
        let error = demand_deg - measured_deg;
        let carried = match axis {
            RateAxis::Roll => self.roll_error,
            RateAxis::Pitch => self.pitch_error,
        };
        let accumulated = clamp(
            carried + error * dt,
            -gains.integral_limit,
            gains.integral_limit,
        );

        let raw = error * gains.proportional + accumulated * gains.integral;
        let command = clamp(raw, -1.0, 1.0);
        if raw.abs() < 1.0 || raw * error < 0.0 {
            match axis {
                RateAxis::Roll => self.roll_error = accumulated,
                RateAxis::Pitch => self.pitch_error = accumulated,
            }
        }
        command
    }

    /// Airspeed the assists will not let the wing fall below, m/s.
    fn stall_guard(&self, state: &AircraftState) -> f64 {
        use crate::flight::atmosphere::SEA_LEVEL_DENSITY;
        stall_speed(&state.config, SEA_LEVEL_DENSITY, state.damage.lift_factor)
            * FLIGHT_MODE_GAINS.stall_margin
    }

    // --- Return home ---------------------------------------------------------

    /// Brings the aircraft back to where the flight started.
    ///
    /// Four stages, and which of them the return opens on is the pilot's
    /// setting: climb to the return altitude before turning back, then fly
    /// home at it, then either circle over the field or spiral down onto it.
    fn fly_home(&mut self, state: &AircraftState, dt: f64) -> FlightInput {
        let rth = self.settings.rth;
        let s = self.settings;

        if !self.rth_altitude.is_finite() {
            self.rth_altitude = return_altitude(&rth, state.position.z, self.home_ground);
            self.rth_course = to_heading_pitch_roll(state.orientation).heading_deg;
            // Nothing to climb through: either the pilot does not want the
            // climb first, or the aircraft is already at the height it would
            // climb to.
            self.rth_stage =
                if rth.climb_first && state.position.z < self.rth_altitude - CLIMB_TOLERANCE {
                    RthStage::Climb
                } else {
                    RthStage::Cruise
                };
            self.climb_seconds = 0.0;
        }

        self.advance_stage(state, dt);
        self.step_avoidance(state, dt);

        // A multirotor comes home a different way. It has no minimum speed,
        // so it does not have to circle to wait and does not have to fly an
        // approach to arrive: it stops over the field and, if it is landing,
        // comes straight down onto it.
        let rotorcraft = state.config.rotor.is_some();

        // The stage picks the aim point first — the goal is built from it,
        // never the other way round.
        let mut committed_approach = false;
        match self.rth_stage {
            RthStage::Climb => {
                // Straight ahead on the course it was engaged on, going up.
                let course = self.rth_course * DEG_TO_RAD;
                self.goal_target = Vec3::new(
                    state.position.x + course.sin() * CLIMB_LEAD,
                    state.position.y + course.cos() * CLIMB_LEAD,
                    self.rth_altitude,
                );
            }
            RthStage::Cruise => {
                self.goal_target = Vec3::new(self.home.x, self.home.y, self.rth_altitude);
            }
            RthStage::Loiter => {
                if rotorcraft {
                    // Holding station over home, which is what loitering means
                    // on an aircraft that can stop.
                    self.goal_target = Vec3::new(self.home.x, self.home.y, self.rth_altitude);
                } else {
                    self.circle_point(state, self.rth_altitude);
                }
            }
            RthStage::Land => {
                self.land_altitude =
                    (self.land_altitude - LAND_SINK * dt).max(self.home_ground - LAND_UNDERSHOOT);
                if rotorcraft {
                    // Straight down onto the spot it took off from.
                    self.goal_target = Vec3::new(self.home.x, self.home.y, self.land_altitude);
                } else if self.land_altitude > self.home_ground + LAND_FINAL_AGL {
                    self.circle_point(state, self.land_altitude);
                } else {
                    // Committed. One course, held to the ground.
                    let land_course = *self.land_course.get_or_insert_with(|| {
                        to_heading_pitch_roll(state.orientation).heading_deg
                    });
                    let course = land_course * DEG_TO_RAD;
                    self.goal_target = Vec3::new(
                        state.position.x + course.sin() * LAND_RUNOUT,
                        state.position.y + course.cos() * LAND_RUNOUT,
                        self.land_altitude,
                    );
                    committed_approach = true;
                }
            }
        }

        let mut goal = AutopilotGoal::to(self.goal_target, rth.cruise_speed);
        goal.throttle = if committed_approach {
            LAND_THROTTLE
        } else {
            0.6
        };
        goal.max_bank = s.max_bank_deg;
        goal.climb_bias = self.avoidance_command.climb_demand;
        goal.heading_bias = self.avoidance_command.heading_offset;
        goal.aim_mode = crate::ai::autopilot::AimMode::Altitude;

        fly_toward(state, &goal)
    }

    /// Moves the return on to its next stage when this one is finished.
    fn advance_stage(&mut self, state: &AircraftState, dt: f64) {
        let rth = self.settings.rth;
        let arrival = rth.loiter_radius_metres.max(60.0);

        if self.rth_stage == RthStage::Climb {
            self.climb_seconds += dt;
            // A wing that cannot reach the altitude must not climb at it
            // forever: past the timeout it turns for home and keeps climbing
            // on the way, which is the same thing a pilot would do.
            if state.position.z >= self.rth_altitude - CLIMB_TOLERANCE
                || self.climb_seconds >= CLIMB_TIMEOUT
            {
                self.rth_stage = RthStage::Cruise;
            }
            return;
        }

        let stopping = state.config.rotor.is_some();
        if self.rth_stage == RthStage::Cruise
            && self.home_distance <= if stopping { arrival.min(25.0) } else { arrival }
        {
            if rth.arrival == RthArrival::Land {
                self.rth_stage = RthStage::Land;
                self.land_altitude = state.position.z.max(self.home_ground);
                self.land_course = None;
            } else {
                self.rth_stage = RthStage::Loiter;
            }
            self.loiter_sign = circle_direction(state, self.home);
        }
    }

    /// A point on the circle held over home, one lead angle ahead.
    fn circle_point(&mut self, state: &AircraftState, altitude: f64) {
        let radius = self.settings.rth.loiter_radius_metres;
        let rx = state.position.x - self.home.x;
        let ry = state.position.y - self.home.y;
        let angle = ry.atan2(rx) + self.loiter_sign * LOITER_LEAD * DEG_TO_RAD;
        self.goal_target = Vec3::new(
            self.home.x + angle.cos() * radius,
            self.home.y + angle.sin() * radius,
            altitude,
        );
    }

    /// Re-runs the terrain probes a few times a second and holds the answer.
    ///
    /// A return home is exactly the flight nobody is watching — the pilot has
    /// lost the picture, or their nerve — so it is the one that most needs to
    /// know about the ridge it is pointed at.
    fn step_avoidance(&mut self, state: &AircraftState, dt: f64) {
        // Not on the way down. Terrain avoidance exists to keep an aircraft
        // off the ground, and the one stage that is deliberately going there
        // would spend the rest of the flight being told to climb away from its
        // own landing.
        if self.rth_stage == RthStage::Land {
            self.avoidance_command = AvoidanceCommand::neutral();
            return;
        }
        let Some(avoidance) = self.avoidance else {
            return;
        };
        self.avoidance_timer += dt;
        if self.avoidance_timer < AVOIDANCE_INTERVAL {
            return;
        }
        self.avoidance_timer = 0.0;
        avoidance.evaluate(state, AVOIDANCE_MARGIN, &mut self.avoidance_command);
    }
}

/// Roll command that puts the wing on a bank angle and keeps it there.
fn hold_bank(target_bank_deg: f64, bank_deg: f64, roll_rate_deg: f64) -> f64 {
    let g = &FLIGHT_MODE_GAINS;
    clamp(
        (target_bank_deg - bank_deg) * g.bank_gain - roll_rate_deg * g.roll_rate_damping,
        -1.0,
        1.0,
    )
}

/// True once the pilot has moved a stick far enough to mean it.
fn stick_moved(pilot: &FlightInput) -> bool {
    pilot.pitch.abs() > OVERRIDE_DEFLECTION
        || pilot.roll.abs() > OVERRIDE_DEFLECTION
        || pilot.yaw.abs() > OVERRIDE_DEFLECTION
}

/// Which way round a circle to go: whichever the aircraft is already going.
///
/// Arriving overhead and reversing the turn to pick an arbitrary direction
/// wastes the height and the speed the return just spent getting there.
fn circle_direction(state: &AircraftState, centre: Vec3) -> f64 {
    let rx = state.position.x - centre.x;
    let ry = state.position.y - centre.y;
    let cross = rx * state.velocity.y - ry * state.velocity.x;
    if cross >= 0.0 {
        1.0
    } else {
        -1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::PLAYER_WING;
    use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn, FlightStatus};

    fn spawn(heading_deg: f64, roll_deg: f64, altitude: f64) -> AircraftState {
        create_aircraft_state(&AircraftSpawn {
            id: "test".to_string(),
            role: AircraftRole::Player,
            config: PLAYER_WING,
            position: Vec3::new(0.0, 0.0, altitude),
            heading_deg,
            pitch_deg: None,
            roll_deg: Some(roll_deg),
            airspeed: 22.0,
            throttle: 0.6,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        })
    }

    #[test]
    fn manual_flies_the_sticks_through() {
        let mut controller = FlightModeController::new();
        controller.set_mode(FlightMode::Manual);
        let state = spawn(0.0, 0.0, 300.0);
        let pilot = FlightInput {
            pitch: 0.3,
            roll: -0.2,
            yaw: 0.1,
            throttle: 0.7,
        };
        let out = controller.update(&state, &pilot, 1.0 / 240.0);
        assert_eq!(out, pilot, "manual is the sticks through");
    }

    #[test]
    fn the_ground_and_the_wreck_put_the_assists_away() {
        let mut controller = FlightModeController::new();
        controller.set_course_hold(true);
        controller.set_altitude_hold(true);
        let mut grounded = spawn(0.0, 0.0, 300.0);
        grounded.status = FlightStatus::Landed;
        let pilot = FlightInput::neutral();
        let out = controller.update(&grounded, &pilot, 1.0 / 240.0);
        assert_eq!(out, pilot, "nothing is being flown on the ground");
        let status = controller.describe();
        assert!(!status.course_hold && !status.altitude_hold);

        // A wreck likewise: the assists go away rather than quietly doing
        // nothing.
        let mut wrecked = spawn(0.0, 0.0, 300.0);
        wrecked.status = FlightStatus::Disabled;
        controller.set_altitude_hold(true);
        let out = controller.update(&wrecked, &pilot, 1.0 / 240.0);
        assert_eq!(out, pilot);
        assert!(!controller.describe().altitude_hold);
    }

    #[test]
    fn angle_mode_levels_a_banked_wing() {
        let mut controller = FlightModeController::new();
        controller.set_mode(FlightMode::Angle);
        // Rolled thirty degrees to the right, sticks centred.
        let state = spawn(0.0, 30.0, 300.0);
        let out = controller.update(&state, &FlightInput::neutral(), 1.0 / 240.0);
        assert!(
            out.roll < 0.0,
            "a right bank is rolled back left: {}",
            out.roll
        );
    }

    #[test]
    fn acro_asks_for_the_rate_the_stick_wants() {
        let mut controller = FlightModeController::new();
        // The default mode is Acro.
        let state = spawn(0.0, 0.0, 300.0);
        let pilot = FlightInput {
            roll: 1.0,
            ..FlightInput::neutral()
        };
        let out = controller.update(&state, &pilot, 1.0 / 240.0);
        // 360 deg/s demanded against none measured: the proportional term on
        // its own is nearly all of the stick.
        assert!(
            out.roll > 0.8,
            "full stick asks for nearly full aileron: {}",
            out.roll
        );
    }

    #[test]
    fn course_hold_latches_the_current_heading() {
        let mut controller = FlightModeController::new();
        controller.set_mode(FlightMode::Manual);
        controller.set_course_hold(true);
        let state = spawn(90.0, 0.0, 300.0);
        controller.update(&state, &FlightInput::neutral(), 1.0 / 240.0);
        assert!(
            (controller.describe().held_course - 90.0).abs() < 1e-9,
            "the engaged heading is what gets held"
        );
    }

    #[test]
    fn a_return_home_flies_and_a_stick_cancels_it() {
        let mut controller = FlightModeController::new();
        // Manual, so that handing the sticks back means *through*: the point
        // of the override is that the pilot gets exactly what they asked for.
        controller.set_mode(FlightMode::Manual);
        controller.set_home(Vec3::new(0.0, 0.0, 300.0));
        controller.set_return_home(true);
        // A kilometre north of home, facing south — toward it.
        let mut state = spawn(180.0, 0.0, 300.0);
        state.position = Vec3::new(0.0, 1000.0, 300.0);

        let neutral = FlightInput::neutral();
        let out = controller.update(&state, &neutral, 1.0 / 240.0);
        let status = controller.describe();
        assert!(status.return_home);
        // Climb first is on by default and the aircraft sits below the
        // 420 m return altitude, so the return opens on the climb.
        assert_eq!(status.rth_stage, Some(RthStage::Climb));
        assert_ne!(out, neutral, "the return is flying the aircraft");

        // The pilot grabs a stick and takes it straight back.
        let grab = FlightInput {
            pitch: 1.0,
            ..FlightInput::neutral()
        };
        let out = controller.update(&state, &grab, 1.0 / 240.0);
        assert!(!controller.describe().return_home, "a stick means it");
        assert_eq!(out, grab, "and in manual the sticks are through");
    }

    #[test]
    fn coming_out_of_a_return_re_latches_what_was_underneath() {
        use crate::math::quat::from_heading_pitch_roll;

        let mut controller = FlightModeController::new();
        controller.set_mode(FlightMode::Manual);
        controller.set_course_hold(true);
        let mut state = spawn(0.0, 0.0, 300.0);
        controller.update(&state, &FlightInput::neutral(), 1.0 / 240.0);
        assert!((controller.describe().held_course - 0.0).abs() < 1e-9);

        controller.set_return_home(true);
        controller.update(&state, &FlightInput::neutral(), 1.0 / 240.0);

        // Somewhere over the field the aircraft ends up pointing a different
        // way — the hold underneath must pick up *that* heading when the
        // return is abandoned, not the one it left ten kilometres ago.
        state.orientation = from_heading_pitch_roll(123.0, 0.0, 0.0);
        controller.set_return_home(false);
        controller.update(&state, &FlightInput::neutral(), 1.0 / 240.0);
        assert!(
            controller.describe().course_hold,
            "the hold is still engaged"
        );
        assert!(
            (controller.describe().held_course - 123.0).abs() < 1e-6,
            "re-latched onto the heading it is actually on: {}",
            controller.describe().held_course
        );
    }
}
