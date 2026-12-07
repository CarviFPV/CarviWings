//! Meeting the ground.
//!
//! Ported from `src/sim/flight/ground.ts`.
//!
//! A wing arriving at the surface is not one event but two, and which one it
//! is depends entirely on how it got there. Flown into a hillside it is a
//! crash; flown *onto* a field — wings level, nose up, sinking slowly — it is
//! a landing, and a foam wing has no undercarriage to put down, so a landing
//! is a belly slide: the wing touches, the ground takes its vertical speed
//! away, friction scrubs off the rest, and it stops intact.
//!
//! Both are the same collision. What separates them is a handful of numbers
//! taken at the moment of contact, which is what [`classify_touchdown`] is:
//! sink rate into the surface, bank, nose attitude relative to the slope,
//! sideslip and ground speed.
//!
//! Everything after touchdown is [`step_ground_contact`], which is a
//! constraint rather than a scripted animation: the aerodynamic model keeps
//! running underneath it and this only holds the aircraft on the surface,
//! takes away the speed the ground takes away, and lays the airframe flat.
//! Which means a landing runs backwards just as well: a take-off roll needs
//! no code of its own — it is a landing with the throttle open.

use crate::flight::config::{AircraftConfig, GRAVITY};
use crate::flight::state::AircraftState;
use crate::math::quat::{forward_axis, from_basis, nlerp_quat, right_axis, up_axis};
use crate::math::scalar::{clamp, DEG_TO_RAD};
use crate::math::vec3::{normalize, Vec3, UP};
use crate::terrain::TerrainSampler;

/// What separates a landing from a crash.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchdownLimits {
    /// Closing speed along the surface normal a belly landing survives, m/s.
    pub sink_rate: f64,
    /// Bank relative to the surface a belly landing survives, radians.
    pub bank: f64,
    /// How far below the surface the nose may point on touchdown, radians.
    pub nose_down: f64,
    /// Sideslip a belly landing survives, radians.
    pub sideslip: f64,
    /// Ground speed above which a belly slide becomes a tumble, m/s.
    pub ground_speed: f64,
}

/// Limits for the foam wing in `config.ts`.
///
/// Three metres a second is a firm arrival rather than a gentle one, and it
/// is deliberately not tighter than that: a landing that only works when
/// flown perfectly is a landing nobody ever makes.
pub const TOUCHDOWN_LIMITS: TouchdownLimits = TouchdownLimits {
    sink_rate: 3.0,
    bank: 25.0 * DEG_TO_RAD,
    nose_down: 12.0 * DEG_TO_RAD,
    sideslip: 20.0 * DEG_TO_RAD,
    ground_speed: 32.0,
};

/// How the airframe behaves once it is on its belly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundContactOptions {
    /// Height of the aircraft's reference point above the surface at rest, m.
    pub rest_height: f64,
    /// Sliding friction of a foam belly on ground, dimensionless. Deliberately
    /// one number for every surface: the simulator knows the shape of the
    /// ground but not what it is made of.
    pub friction: f64,
    /// Pitch the airframe rests at relative to the surface, radians.
    pub rest_pitch: f64,
    /// How far elevator can rotate that resting pitch nose-up, radians.
    pub rotate_range: f64,
    /// How far forward stick can push it the other way, radians. [`None`] is
    /// the same as `rotate_range` — true of everything the ground holds
    /// roughly level. A taildragger sits at the *top* of the band and says so.
    pub push_range: Option<f64>,
    /// Time constant for the airframe settling flat onto the surface, s.
    pub settle_seconds: f64,
    /// Ground speed below which the aircraft counts as stopped, m/s.
    pub stop_speed: f64,
}

/// The belly-on-grass default: twelve centimetres is a belly on the ground
/// rather than a wing hovering over it, and a degree and a half of incidence
/// is what makes a landing settle instead of ballooning — while full up
/// elevator adds enough incidence to fly off again at a little over 40 km/h.
pub const GROUND_CONTACT: GroundContactOptions = GroundContactOptions {
    rest_height: 0.12,
    friction: 0.45,
    rest_pitch: 1.5 * DEG_TO_RAD,
    rotate_range: 6.0 * DEG_TO_RAD,
    push_range: None,
    settle_seconds: 0.22,
    stop_speed: 0.4,
};

/// How far clear of its resting height an aircraft has to get before it
/// counts as having left the ground, metres. Without a gap between touching
/// and leaving, a wing that floats a handful of centimetres in the flare
/// reads as a landing, a take-off and a second landing in half a second.
pub const GROUND_RELEASE_MARGIN: f64 = 0.75;

/// Limits for the CA35-160: it comes down more or less on the spot and does
/// not care which way round it is doing it — sideways is a normal landing on
/// a multirotor. What it will not survive is arriving with any real
/// horizontal speed: there is no belly to slide on, only four propellers to
/// catch and cartwheel over.
pub const ROTOR_TOUCHDOWN_LIMITS: TouchdownLimits = TouchdownLimits {
    sink_rate: 4.0,
    bank: 30.0 * DEG_TO_RAD,
    nose_down: 30.0 * DEG_TO_RAD,
    // A multirotor has no keel, so there is no such thing as arriving
    // crabbed on one.
    sideslip: 90.0 * DEG_TO_RAD,
    ground_speed: 8.0,
};

/// How a quadcopter sits once it is down: flat on its arms, forty-five
/// millimetres off the ground on the stack under it, and it stops where it
/// lands — carbon arms on grass do not slide the way a foam wing does.
pub const ROTOR_GROUND_CONTACT: GroundContactOptions = GroundContactOptions {
    rest_height: 0.045,
    friction: 0.9,
    rest_pitch: 0.0,
    rotate_range: 0.0,
    push_range: None,
    settle_seconds: 0.12,
    stop_speed: 0.3,
};

/// How the X10 Interceptor sits: on its tail, which is the whole difference.
/// Two hundred and twenty millimetres of aircraft underneath the reference
/// point, so a resting height worked out for a racing frame would have half
/// the body buried in the field.
pub const ROCKET_GROUND_CONTACT: GroundContactOptions = GroundContactOptions {
    rest_height: 0.222,
    friction: 0.9,
    rest_pitch: 0.0,
    rotate_range: 0.0,
    push_range: None,
    settle_seconds: 0.12,
    stop_speed: 0.3,
};

/// What an aeroplane on wheels survives arriving at. Wheels and their legs
/// are built to take the sink a foam belly breaks at, and rolling at speed is
/// what they are *for* — so the two limits a belly is really judged on both
/// go up a long way. The two that do not are bank and sideslip, and they get
/// tighter: a real undercarriage is written off not by coming down hard, but
/// by coming down sideways.
pub const WHEELED_TOUCHDOWN_LIMITS: TouchdownLimits = TouchdownLimits {
    sink_rate: 4.5,
    bank: 15.0 * DEG_TO_RAD,
    nose_down: 8.0 * DEG_TO_RAD,
    sideslip: 12.0 * DEG_TO_RAD,
    ground_speed: 45.0,
};

/// How an aeroplane on a tricycle undercarriage sits, rolls and leaves.
///
/// Worked out from the airframe rather than written down: the aircraft that
/// share it are a 2.6 m UAV and a 6 m one and a single set of numbers would
/// bury one of them in the field. The friction — three inflated wheels
/// rolling at a tenth of foam scrubbing — is the whole of why an aeroplane on
/// wheels can take off and a wing on its belly cannot.
pub fn wheeled_ground_contact(config: &AircraftConfig) -> GroundContactOptions {
    GroundContactOptions {
        rest_height: config.gear_height.unwrap_or(config.wing_span / 12.0),
        friction: 0.045,
        rest_pitch: 3.0 * DEG_TO_RAD,
        rotate_range: 9.0 * DEG_TO_RAD,
        push_range: None,
        settle_seconds: 0.25,
        stop_speed: 0.4,
    }
}

/// How a taildragger sits, rolls and leaves: the same wheels and very nearly
/// the same numbers, and one difference that changes the whole of a take-off.
/// It has already put the wing at flying incidence — twelve degrees is what a
/// Dr.I sits at on its skid — so it is not rotated off anything: it
/// accelerates until twelve degrees is enough and leaves.
pub fn taildragger_ground_contact(config: &AircraftConfig) -> GroundContactOptions {
    GroundContactOptions {
        // The point it measures to is different: on a triplane the centre of
        // gravity sits on the middle wing with a whole wing and an
        // undercarriage beneath it — a fifth of the span, not a twelfth.
        rest_height: config.gear_height.unwrap_or(config.wing_span / 4.8),
        // Half again a tricycle's: two wheels and a skid, and a skid does not
        // roll.
        friction: 0.07,
        rest_pitch: 12.0 * DEG_TO_RAD,
        // Nothing: it is already sitting on its tail.
        rotate_range: 0.0,
        // Forward stick is the useful direction on this one: ten degrees puts
        // the tail up and the wing back to about level.
        push_range: Some(10.0 * DEG_TO_RAD),
        settle_seconds: 0.2,
        stop_speed: 0.4,
    }
}

/// How far clear a multirotor has to get before it counts as flying. Much
/// less than a wing's: a quadcopter has no flare, and a metre of hovering
/// over the grass is somewhere a multirotor genuinely lives.
pub const ROTOR_GROUND_RELEASE_MARGIN: f64 = 0.25;

/// The touchdown limits that belong to an airframe.
pub fn touchdown_limits_for(config: &AircraftConfig) -> TouchdownLimits {
    if config.undercarriage.is_some() {
        return WHEELED_TOUCHDOWN_LIMITS;
    }
    if config.rotor.is_some() {
        ROTOR_TOUCHDOWN_LIMITS
    } else {
        TOUCHDOWN_LIMITS
    }
}

/// How an airframe behaves once it is on the ground.
pub fn ground_contact_for(config: &AircraftConfig) -> GroundContactOptions {
    use crate::flight::config::{Shape, Undercarriage};
    match config.undercarriage {
        Some(Undercarriage::Taildragger) => return taildragger_ground_contact(config),
        Some(Undercarriage::Tricycle) => return wheeled_ground_contact(config),
        None => {}
    }
    if config.shape == Some(Shape::Rocket) {
        return ROCKET_GROUND_CONTACT;
    }
    if config.rotor.is_some() {
        ROTOR_GROUND_CONTACT
    } else {
        GROUND_CONTACT
    }
}

/// How far clear of its resting height an airframe has to get to be flying.
pub fn ground_release_margin_for(config: &AircraftConfig) -> f64 {
    if config.rotor.is_some() {
        ROTOR_GROUND_RELEASE_MARGIN
    } else {
        GROUND_RELEASE_MARGIN
    }
}

/// How the airframe behaved on this step of ground contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundContactResult {
    /// Speed along the surface after the ground has taken its share, m/s.
    pub slide_speed: f64,
    /// True once the airframe has come to rest.
    pub stopped: bool,
    /// False while the aircraft is floating clear inside the release margin.
    pub touching: bool,
}

/// Whether an arrival at the surface is a landing or a crash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchdownVerdict {
    Slide,
    Crash,
}

/// Default spacing for [`surface_normal`]: around the terrain grid's own
/// resolution — much smaller and it measures the interpolation rather than
/// the ground.
pub const DEFAULT_SURFACE_SPACING: f64 = 6.0;

/// The up-normal of the terrain surface under a column.
///
/// Central differences over the sampled field rather than anything the
/// terrain provider knows about itself: the field is what the aircraft is
/// being flown against, so the slope that matters is the slope the field has.
pub fn surface_normal(
    terrain: &dyn TerrainSampler,
    local_x: f64,
    local_y: f64,
    spacing: f64,
) -> Vec3 {
    let dz_dx = (terrain.height_at(local_x + spacing, local_y)
        - terrain.height_at(local_x - spacing, local_y))
        / (2.0 * spacing);
    let dz_dy = (terrain.height_at(local_x, local_y + spacing)
        - terrain.height_at(local_x, local_y - spacing))
        / (2.0 * spacing);
    normalize(Vec3::new(-dz_dx, -dz_dy, 1.0))
}

/// Closing speed along the surface normal. Positive is into the ground.
#[inline]
pub fn sink_into_surface(velocity: Vec3, normal: Vec3) -> f64 {
    -velocity.dot(normal)
}

/// Whether an arrival at the surface is a landing or a crash.
///
/// Every angle is measured against the surface, not against the horizon: on a
/// slope, "wings level" means level with the slope, and that is what a pilot
/// putting a wing down on a hillside field is actually flying.
pub fn classify_touchdown(
    state: &AircraftState,
    normal: Vec3,
    limits: &TouchdownLimits,
) -> TouchdownVerdict {
    if sink_into_surface(state.velocity, normal) > limits.sink_rate {
        return TouchdownVerdict::Crash;
    }
    if state.velocity.length() > limits.ground_speed {
        return TouchdownVerdict::Crash;
    }
    if state.sideslip.abs() > limits.sideslip {
        return TouchdownVerdict::Crash;
    }

    // A right bank tips the body's right axis below the surface plane, so the
    // normal's component along it is the sine of the bank angle.
    let right = right_axis(state.orientation);
    let bank = (-right.dot(normal)).clamp(-1.0, 1.0).asin();
    if bank.abs() > limits.bank {
        return TouchdownVerdict::Crash;
    }

    // Positive is nose above the surface plane, which is the flare.
    let forward = forward_axis(state.orientation);
    let nose_angle = forward.dot(normal).clamp(-1.0, 1.0).asin();
    if nose_angle < -limits.nose_down {
        return TouchdownVerdict::Crash;
    }

    TouchdownVerdict::Slide
}

/// Holds an aircraft on the surface for one step and scrubs off its speed.
///
/// Called after the flight model has already integrated the step, so the
/// forces it applies — thrust, lift, drag, weight — are all in the velocity
/// by the time this runs. What is left is what the ground does: stop the
/// aircraft sinking through it, resist the slide, kill the sideways scrub the
/// keel of the airframe would never allow, and lay the wing flat on the slope.
///
/// Never lifts the aircraft off, and never holds it down: an aircraft already
/// clear of its resting height is left entirely alone, so lift carries it away
/// the moment there is enough of it. A take-off roll therefore needs no code
/// of its own — it is a landing with the throttle open.
pub fn step_ground_contact(
    state: &mut AircraftState,
    surface_height: f64,
    normal: Vec3,
    pitch_command: f64,
    dt: f64,
    options: &GroundContactOptions,
) -> GroundContactResult {
    let rest_z = surface_height + options.rest_height;

    if state.position.z > rest_z {
        // Airborne, if only just: a float in the flare or the first inch of a
        // climb-out. The ground has nothing to say about either.
        return GroundContactResult {
            slide_speed: state.velocity.length(),
            stopped: false,
            touching: false,
        };
    }

    // --- The surface pushes back ---------------------------------------------
    state.position.z = rest_z;
    let into_surface = state.velocity.dot(normal);
    if into_surface < 0.0 {
        // Fully inelastic: a foam belly does not bounce, it absorbs.
        state.velocity += normal * -into_surface;
    }

    // --- Friction and scrub ---------------------------------------------------
    // The slide runs in the surface plane, and along it the airframe is not
    // symmetric: it will slide a long way forward on its belly and almost none
    // sideways, where the fuselage and the wing roots dig in.
    let mut tangent =
        forward_axis(state.orientation) - normal * forward_axis(state.orientation).dot(normal);
    if tangent.length_squared() < 1e-8 {
        // Nose straight up or down against the surface: any direction in the
        // plane will do, so take one from the aircraft's own up axis instead.
        let up = up_axis(state.orientation);
        tangent = up - normal * up.dot(normal);
        if tangent.length_squared() < 1e-8 {
            tangent = Vec3::Y;
        }
    }
    let tangent = normalize(tangent);
    let plane_right = normalize(tangent.cross(normal));

    let along = state.velocity.dot(tangent);
    let across = state.velocity.dot(plane_right);

    // Sliding friction, capped so it can never drag the aircraft backwards.
    let load = GRAVITY * normal.dot(UP).max(0.2);
    let decelerate = (options.friction * load * dt).min(along.abs());
    let along_after = along - along.signum() * decelerate;
    // Sideways motion is not scrubbed, it is stopped: nothing about this
    // airframe slides across its own span.
    let across_after = across * (-6.0 * dt).exp();

    state.velocity += tangent * (along_after - along) + plane_right * (across_after - across);

    // --- The airframe lies down ----------------------------------------------
    // Belly on the slope, nose along the current heading, and a few degrees of
    // incidence the pilot can add to with elevator. The heading itself is left
    // alone so the aircraft can still be steered along the ground.
    let command = clamp(pitch_command, -1.0, 1.0);
    let range = if command >= 0.0 {
        options.rotate_range
    } else {
        options.push_range.unwrap_or(options.rotate_range)
    };
    let rest_pitch = options.rest_pitch + command * range;
    let cos_p = rest_pitch.cos();
    let sin_p = rest_pitch.sin();
    let target_forward = normalize(tangent * cos_p + normal * sin_p);
    let mut target_up = normal * cos_p - tangent * sin_p;
    // `from_basis` takes a square root of the matrix trace and is unforgiving
    // of a basis that is even slightly off square, so the axes are
    // re-orthogonalised rather than trusted to two cross products.
    target_up -= target_forward * target_up.dot(target_forward);
    let target_up = normalize(target_up);
    let target_left = normalize(target_up.cross(target_forward));
    let target = from_basis(target_forward, target_left, target_up);

    let settle = 1.0 - (-dt / options.settle_seconds.max(1e-3)).exp();
    state.orientation = nlerp_quat(state.orientation, target, settle);

    // Roll and pitch are held by the ground; yaw is only damped, so rudder
    // still does something during a landing run.
    let held = (-8.0 * dt).exp();
    state.angular_velocity.x *= held;
    state.angular_velocity.y *= held;
    state.angular_velocity.z *= (-2.0 * dt).exp();

    // Nothing is forced to zero here. Coulomb friction takes the last of the
    // speed away on its own — the cap above lands it exactly on nothing — and
    // a wing that was snapped to a standstill every step could never be driven
    // off that standstill by a propeller, which is the one thing a take-off
    // roll is.
    let slide_speed = state.velocity.length();
    GroundContactResult {
        slide_speed,
        stopped: slide_speed < options.stop_speed,
        touching: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::{CA35_160, FT_C47, PLAYER_WING};
    use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};

    /// Flat ground at 100 m everywhere.
    struct FlatTerrain;

    impl TerrainSampler for FlatTerrain {
        fn ready(&self) -> bool {
            true
        }
        fn height_at(&self, _: f64, _: f64) -> f64 {
            100.0
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            true
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    fn wing_at(velocity: Vec3, sideslip: f64, roll_deg: f64, pitch_deg: f64) -> AircraftState {
        let mut state = create_aircraft_state(&AircraftSpawn {
            id: "test".to_string(),
            role: AircraftRole::Player,
            config: PLAYER_WING,
            position: Vec3::new(0.0, 0.0, 100.5),
            heading_deg: 0.0,
            pitch_deg: Some(pitch_deg),
            roll_deg: Some(roll_deg),
            airspeed: velocity.length(),
            throttle: 0.0,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        });
        state.velocity = velocity;
        state.sideslip = sideslip;
        state
    }

    #[test]
    fn a_gentle_arrival_is_a_landing_and_everything_else_is_a_crash() {
        let normal = Vec3::Z;
        // Wings level, nose up, sinking slowly: the normal approach.
        assert_eq!(
            classify_touchdown(
                &wing_at(Vec3::new(0.0, 5.0, -1.0), 0.0, 0.0, 5.0),
                normal,
                &TOUCHDOWN_LIMITS
            ),
            TouchdownVerdict::Slide
        );
        // Sinking too fast into the surface.
        assert_eq!(
            classify_touchdown(
                &wing_at(Vec3::new(0.0, 5.0, -10.0), 0.0, 0.0, 5.0),
                normal,
                &TOUCHDOWN_LIMITS
            ),
            TouchdownVerdict::Crash,
            "a hard arrival breaks the foam"
        );
        // Arriving fast along the surface.
        assert_eq!(
            classify_touchdown(
                &wing_at(Vec3::new(0.0, 40.0, -0.5), 0.0, 0.0, 5.0),
                normal,
                &TOUCHDOWN_LIMITS
            ),
            TouchdownVerdict::Crash,
            "a belly slide at speed is a tumble"
        );
        // A wing down is a wingtip in the ground.
        assert_eq!(
            classify_touchdown(
                &wing_at(Vec3::new(0.0, 5.0, -1.0), 0.0, 30.0, 5.0),
                normal,
                &TOUCHDOWN_LIMITS
            ),
            TouchdownVerdict::Crash,
            "thirty degrees of bank cartwheels"
        );
        // A nose buried in the dirt digs in.
        assert_eq!(
            classify_touchdown(
                &wing_at(Vec3::new(0.0, 5.0, -1.0), 0.0, 0.0, -20.0),
                normal,
                &TOUCHDOWN_LIMITS
            ),
            TouchdownVerdict::Crash,
            "a buried nose digs"
        );
        // Arriving crabbed puts the airframe sideways at speed.
        assert_eq!(
            classify_touchdown(
                &wing_at(Vec3::new(0.0, 20.0, -1.0), 30.0_f64.to_radians(), 0.0, 5.0),
                normal,
                &TOUCHDOWN_LIMITS
            ),
            TouchdownVerdict::Crash,
            "a crabbed arrival is sideways"
        );
    }

    #[test]
    fn every_airframe_judges_itself_by_its_own_numbers() {
        // The quadcopter comes down on the spot and does not care which way
        // round: sideways is a landing, not a crash.
        let rotor_limits = touchdown_limits_for(&CA35_160);
        assert_eq!(rotor_limits, ROTOR_TOUCHDOWN_LIMITS);
        // The wheeled UAV takes the sink a belly breaks at, and is written
        // off sideways instead.
        let wheeled = touchdown_limits_for(&FT_C47);
        assert_eq!(wheeled, WHEELED_TOUCHDOWN_LIMITS);
        assert!(wheeled.sink_rate > TOUCHDOWN_LIMITS.sink_rate);
        assert!(wheeled.bank < TOUCHDOWN_LIMITS.bank);
        // A plain wing gets the foam numbers.
        assert_eq!(touchdown_limits_for(&PLAYER_WING), TOUCHDOWN_LIMITS);
        // And the ground options follow the airframe too.
        assert_eq!(ground_contact_for(&CA35_160), ROTOR_GROUND_CONTACT);
        assert_eq!(ground_contact_for(&PLAYER_WING), GROUND_CONTACT);
        let dragger = ground_contact_for(&FT_C47);
        assert_eq!(dragger.rest_pitch, 12.0 * crate::math::scalar::DEG_TO_RAD);
        assert_eq!(dragger.rotate_range, 0.0, "already on its tail");
        assert!(
            dragger.push_range.is_some(),
            "forward stick is the useful direction"
        );
    }

    #[test]
    fn the_surface_normal_reads_the_field_it_is_flown_against() {
        let flat = FlatTerrain;
        let n = surface_normal(&flat, 10.0, 20.0, DEFAULT_SURFACE_SPACING);
        assert!((n - Vec3::Z).length() < 1e-12, "flat ground, flat normal");

        // Ground rising one metre per metre east: the normal tips west.
        struct EastSlope;
        impl TerrainSampler for EastSlope {
            fn ready(&self) -> bool {
                true
            }
            fn height_at(&self, x: f64, _: f64) -> f64 {
                x
            }
            fn has_coverage(&self, _: f64, _: f64) -> bool {
                true
            }
            fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
            fn cached_cells(&self) -> usize {
                0
            }
        }
        let n = surface_normal(&EastSlope, 0.0, 0.0, DEFAULT_SURFACE_SPACING);
        let expected = Vec3::new(-1.0, 0.0, 1.0).normalize();
        assert!(
            (n - expected).length() < 1e-12,
            "the slope leans its normal"
        );
    }

    #[test]
    fn the_ground_holds_and_scrubs_but_never_pushes() {
        let mut state = wing_at(Vec3::new(0.0, 10.0, -2.0), 0.0, 0.0, 0.0);
        // Below its resting height: the surface takes over.
        state.position.z = 99.5;
        let result = step_ground_contact(
            &mut state,
            100.0,
            Vec3::Z,
            0.0,
            1.0 / 240.0,
            &GROUND_CONTACT,
        );
        assert!(result.touching);
        assert!(
            (state.position.z - (100.0 + GROUND_CONTACT.rest_height)).abs() < 1e-12,
            "held at the resting height"
        );
        // The sink into the surface is gone — fully inelastic.
        assert!(state.velocity.z >= 0.0, "the ground does not pull it in");

        // Above the resting height: nobody's business but the air's.
        let mut flying = wing_at(Vec3::new(0.0, 10.0, 0.5), 0.0, 0.0, 0.0);
        flying.position.z = 105.0;
        let result = step_ground_contact(
            &mut flying,
            100.0,
            Vec3::Z,
            0.0,
            1.0 / 240.0,
            &GROUND_CONTACT,
        );
        assert!(!result.touching, "a float in the flare is left alone");
        assert!((flying.position.z - 105.0).abs() < 1e-12, "and not moved");
    }

    #[test]
    fn friction_slows_it_forward_and_stops_it_sideways() {
        let mut state = wing_at(Vec3::new(5.0, 10.0, 0.0), 0.0, 0.0, 0.0);
        state.position.z = 100.0 + GROUND_CONTACT.rest_height;
        // One second of sliding at 240 Hz.
        for _ in 0..240 {
            step_ground_contact(
                &mut state,
                100.0,
                Vec3::Z,
                0.0,
                1.0 / 240.0,
                &GROUND_CONTACT,
            );
        }
        // Forward: scrubbed, but Coulomb friction can never drag it backwards.
        assert!(
            state.velocity.y < 10.0,
            "friction scrubs: {}",
            state.velocity.y
        );
        assert!(state.velocity.y >= 0.0, "and never reverses it");
        // Sideways: stopped, not scrubbed — nothing slides across its own span.
        assert!(
            state.velocity.x.abs() < 0.1,
            "the keel holds: {}",
            state.velocity.x
        );
    }

    #[test]
    fn a_take_off_roll_is_a_landing_with_the_throttle_open() {
        // The whole ported pipeline in one test, because that is the claim
        // the ground model makes: flight dynamics and ground contact
        // integrated together, full throttle and full up elevator on the
        // grass, and the wing leaves when it can. No line of it knows about
        // taking off.
        use crate::flight::physics::{step_flight_dynamics, FlightEnvironment, PHYSICS_TIMESTEP};
        use crate::flight::state::FlightStatus;
        use crate::input::FlightInput;

        let mut state = wing_at(Vec3::ZERO, 0.0, 0.0, 0.0);
        state.position = Vec3::new(0.0, 0.0, 100.0 + GROUND_CONTACT.rest_height);
        state.status = FlightStatus::Landed;
        let environment = FlightEnvironment {
            wind: Vec3::ZERO,
            origin_height: 100.0,
        };
        let full = FlightInput {
            pitch: 1.0,
            roll: 0.0,
            yaw: 0.0,
            throttle: 1.0,
        };

        let release = 100.0 + GROUND_CONTACT.rest_height + GROUND_RELEASE_MARGIN;
        let mut airborne_at: Option<f64> = None;
        for step in 0..(30.0 / PHYSICS_TIMESTEP) as usize {
            step_flight_dynamics(&mut state, &full, &environment, PHYSICS_TIMESTEP);
            step_ground_contact(
                &mut state,
                100.0,
                Vec3::Z,
                full.pitch,
                PHYSICS_TIMESTEP,
                &GROUND_CONTACT,
            );
            if state.position.z > release {
                airborne_at = Some(step as f64 * PHYSICS_TIMESTEP);
                break;
            }
        }

        let seconds = airborne_at.unwrap_or_else(|| {
            panic!(
                "the wing never left the ground: z={}, v={}",
                state.position.z,
                state.velocity.length()
            )
        });
        assert!(seconds > 0.5, "a roll, not a hop: {seconds:.1} s");
        assert!(seconds < 20.0, "and not a forever roll: {seconds:.1} s");
        assert!(
            state.airspeed > 10.0,
            "it leaves flying, at {:.1} m/s",
            state.airspeed
        );
        assert!(state.position.z.is_finite() && state.velocity.length().is_finite());
    }
}
