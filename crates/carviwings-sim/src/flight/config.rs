//! Aerodynamic and propulsion configuration for the aircraft in the hangar.
//!
//! Ported from `src/sim/flight/config.ts`. The TypeScript original carries the
//! full reasoning for every field — it stays the reference for the rationale
//! until the port completes; the summaries here keep the essentials.
//!
//! Everything is data so enemies, difficulty tiers and future airframes can
//! share one flight model with different characteristics — and an airframe
//! that is not a wing at all says so by carrying a [`RotorConfig`], which is
//! what sends it to the multirotor model instead.

/// What makes an airframe a multirotor rather than a wing.
///
/// A quadcopter is not a wing with the numbers changed: it makes no lift at
/// all, the rotors point up, the whole aircraft leans over to go somewhere,
/// and what stops it is bluff-body drag rather than a polar. The wing fields
/// on [`AircraftConfig`] are left at zero on one and nothing reads them; what
/// the two airframes genuinely share — mass, inertia, propeller static thrust
/// and pitch speed, the pack behind them — stays where it was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RotorConfig {
    /// Rotors on the airframe.
    pub count: usize,
    /// Distance from the centre of gravity to a rotor hub, metres.
    pub arm_length: f64,
    /// Drag area across the airframe, `Cd * A`, m^2 — what the air meets on
    /// the nose or from a side.
    pub frontal_area: f64,
    /// Drag area along the rotor axis, `Cd * A`, m^2. Which of the two is the
    /// bigger is the whole of what shape a multirotor is, and it is what
    /// decides the top speed.
    pub axial_area: f64,
    /// Roll torque at full stick, as a fraction of `maxThrust * armLength`.
    /// Control on a multirotor is differential thrust and nothing else.
    pub roll_authority: f64,
    /// The same about the pitch axis.
    pub pitch_authority: f64,
    /// The same about the yaw axis — an order of magnitude weaker: yaw comes
    /// from the reaction torque of speeding two rotors up and slowing the
    /// other two, not from thrust on an arm.
    pub yaw_authority: f64,
    /// Rate damping about each axis, N m per rad/s (the rotors' own).
    pub roll_damping: f64,
    pub pitch_damping: f64,
    pub yaw_damping: f64,
    /// Throttle at which the mixer has full differential authority, 0..1.
    /// Below it the rotors are running too slowly to be pushed apart much.
    pub authority_throttle: f64,
    /// Fraction of the top speed a multirotor is actually flown between
    /// places at — far lower than a wing's, because its drag climbs with the
    /// square of speed while a wing's barely moves.
    pub cruise_fraction: f64,
    /// Steepest lean the assisted modes will command, degrees.
    pub max_tilt_deg: f64,
    /// Where the airframe's drag acts, metres along the rotor axis from the
    /// centre of gravity; positive is above it. The whole reason a dead
    /// quadcopter rolls off and tumbles instead of falling as it was left.
    pub drag_centre_offset: f64,
    /// Aerodynamic rate damping from the airframe's own tail, N m per rad/s
    /// per m/s of airspeed, about the two axes across the rotor axis. Zero on
    /// anything without a tail.
    pub fin_damping: f64,
    /// Angle between the airframe's axes and the ones the pilot flies in,
    /// degrees — the camera mount angle, what Betaflight spells
    /// `fpv_angle_mix`. Zero on almost everything; a tailsitter is not.
    pub stick_mix_deg: f64,
}

/// What an aircraft has under it, when it has wheels.
///
/// A `Tricycle` sits on a nosewheel, nearly level, and rotates at flying
/// speed; a `Taildragger` sits back with its wing already at most of its
/// incidence and simply leaves when that incidence is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undercarriage {
    Tricycle,
    Taildragger,
}

/// What the airframe looks like, when the flight model does not already say.
///
/// Nothing in the physics reads this — it picks the geometry the aircraft is
/// drawn from, the camera position and the motor tone. A wing that says
/// nothing is the delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Glider,
    X8,
    Rocket,
    Skyeye,
    Triplane,
    P38,
    Biplane,
    C47,
    Jenny,
}

/// One airframe's complete description: mass, inertia, geometry, propulsion,
/// lift, drag, side force, moment derivatives and limits.
///
/// Optional fields mirror the TypeScript original's optional ones:
/// [`idle_thrust`] is an engine rather than a motor (thrust with the stick
/// shut), [`rotor`] makes it a rotorcraft, [`undercarriage`] gives it wheels,
/// and [`shape`] picks how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftConfig {
    pub name: &'static str,

    // --- Mass and inertia ---------------------------------------------------
    /// All-up mass in kilograms.
    pub mass: f64,
    /// Roll inertia about the body forward axis, kg m^2.
    pub inertia_roll: f64,
    /// Pitch inertia about the body left axis, kg m^2.
    pub inertia_pitch: f64,
    /// Yaw inertia about the body up axis, kg m^2.
    pub inertia_yaw: f64,

    // --- Geometry -------------------------------------------------------------
    /// Reference wing area, m^2.
    pub wing_area: f64,
    /// Wing span, m.
    pub wing_span: f64,
    /// Mean aerodynamic chord, m.
    pub chord: f64,
    /// Radius at which two aircraft are treated as having touched, metres.
    pub collision_radius: f64,

    // --- Propulsion -----------------------------------------------------------
    /// Static thrust at full throttle, newtons.
    pub max_thrust: f64,
    /// Airspeed at which the propeller stops producing thrust, m/s. Thrust
    /// falls off linearly toward this speed, which bounds level-flight top
    /// speed without inventing extra drag.
    pub prop_pitch_speed: f64,
    /// Throttle units per second while the throttle key is held.
    pub throttle_rate: f64,
    /// Time constant of the motor spooling up or down, seconds.
    pub throttle_lag: f64,
    /// Thrust with the throttle shut, as a fraction of [`max_thrust`].
    /// [`None`] is an electric aircraft: a stopped propeller pushes nothing.
    pub idle_thrust: Option<f64>,

    // --- Lift -----------------------------------------------------------------
    /// Lift coefficient at zero angle of attack (reflex airfoil).
    pub cl0: f64,
    /// Lift-curve slope, per radian.
    pub cl_alpha: f64,
    /// Angle of attack where the wing stalls, radians.
    pub stall_angle: f64,
    /// Width of the post-stall blend, radians.
    pub stall_blend: f64,

    // --- Drag -----------------------------------------------------------------
    /// Parasitic drag coefficient.
    pub cd0: f64,
    /// Induced drag factor, `1 / (pi * AR * e)`.
    pub induced_drag_factor: f64,

    // --- Side force -----------------------------------------------------------
    /// Side force per radian of sideslip.
    pub cy_beta: f64,

    // --- Pitch moment ---------------------------------------------------------
    /// Zero-lift pitching moment (positive = nose up).
    pub cm0: f64,
    /// Longitudinal static stability, per radian; must be negative.
    pub cm_alpha: f64,
    /// Pitch damping, per radian of normalised pitch rate; must be negative.
    pub cm_q: f64,
    /// Elevator (elevon) pitch authority at full deflection.
    pub cm_elevator: f64,

    // --- Roll moment ----------------------------------------------------------
    /// Aileron (elevon) roll authority at full deflection.
    pub cl_aileron: f64,
    /// Roll damping; must be negative.
    pub cl_p: f64,
    /// Dihedral effect: roll produced by sideslip.
    pub cl_beta: f64,

    // --- Yaw moment -----------------------------------------------------------
    /// Directional stability (weathervaning); must be positive.
    pub cn_beta: f64,
    /// Yaw damping; must be negative.
    pub cn_r: f64,
    /// Yaw authority from differential drag / thrust at full deflection.
    pub cn_rudder: f64,
    /// Adverse yaw produced by roll input.
    pub cn_aileron: f64,

    // --- Limits ---------------------------------------------------------------
    /// Airspeed below which the airframe is treated as fully stalled, m/s.
    pub min_control_speed: f64,
    /// Structural airspeed limit used for warnings, m/s.
    pub never_exceed_speed: f64,

    // --- Rotorcraft -----------------------------------------------------------
    /// Present only on multirotors, and what makes one: every consumer that
    /// has to tell the two apart tests this one field.
    pub rotor: Option<RotorConfig>,

    // --- Undercarriage --------------------------------------------------------
    /// Wheels, when it has them. [`None`] lands on its belly.
    pub undercarriage: Option<Undercarriage>,
    /// How far the undercarriage holds the reference point off the ground at
    /// rest, metres. [`None`] works it out from the span.
    pub gear_height: Option<f64>,

    // --- Looks ----------------------------------------------------------------
    /// What the airframe looks like when the flight model does not say.
    pub shape: Option<Shape>,
}

/// Standard gravity, m/s^2 — the same value the TypeScript original uses.
pub const GRAVITY: f64 = 9.80665;

/// The airframes themselves live in the generated table ([`crate::flight::config_data`]);
/// they are re-exported here so that `flight::config` reads like the
/// TypeScript module it came from — types and hangar in one place.
pub use crate::flight::config_data::*;
