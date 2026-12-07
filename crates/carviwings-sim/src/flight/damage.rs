//! Airframe damage.
//!
//! Ported from `src/sim/flight/damage.ts`.
//!
//! Two wings meeting in the air is rarely a clean binary. A foam interceptor
//! that clips a wingtip in a crossing pass is not the same event as one that
//! takes another aircraft head-on at a hundred and ninety kilometres an hour.
//! This module decides what a particular contact did to a particular
//! airframe, from the two things the pilot actually controls:
//!
//!   * **how hard** — the closing speed *along the line of contact*. A fast
//!     pass that barely touches carries almost none of its speed into the
//!     structure; a square hit carries all of it.
//!   * **where** — which part of the airframe met the other aircraft. A
//!     flying wing has no fuselage to lose: the wing is the lift, the
//!     trailing edge is the control, and the tail is the motor.
//!
//! The result is either a scrape, an airframe that still flies but no longer
//! flies well, an airframe that has stopped being an aircraft and is falling,
//! or nothing at all left to fall. Damage is cumulative, so three survivable
//! knocks eventually add up to a write-off.

use crate::flight::state::AircraftState;
use crate::math::quat::rotate_vector_inverse;
use crate::math::scalar::clamp;
use crate::math::vec3::Vec3;

/// Which part of the airframe the other aircraft arrived on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImpactSector {
    /// Nose-on: the camera, the battery bay and everything behind them.
    Nose,
    /// A wing panel or a tip, out where the lift and the elevons are.
    Wing,
    /// From behind, where a pusher wing keeps its motor and its propeller.
    Tail,
    /// Belly or spine: a hit square on the centre section.
    Body,
}

/// What a contact did to one airframe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageOutcome {
    /// Paint and pride. Nothing that changes how it flies.
    Scrape,
    /// Still an aircraft, but not the one that took off.
    Damaged,
    /// No longer an aircraft. It is falling.
    Disabled,
    /// Gone, in pieces, in the air.
    Destroyed,
}

/// The running condition of one airframe.
///
/// Every field but [`integrity`](Self::integrity) and [`hits`](Self::hits) is
/// a factor the flight model applies directly, so a damaged aircraft flies
/// badly because its aerodynamics are worse — not because a special case
/// somewhere is fighting the pilot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AircraftDamage {
    /// Structural condition: 1 as it left the bench, 0 written off.
    pub integrity: f64,
    /// Fraction of the wing's lift still being made, 0..1.
    pub lift_factor: f64,
    /// Multiplier on drag from torn foam and bent surfaces, >= 1.
    pub drag_factor: f64,
    /// Fraction of the motor's thrust still available, 0..1.
    pub thrust_factor: f64,
    /// How much of the roll command still reaches the air, 0..1.
    pub roll_authority: f64,
    /// How much of the pitch command still reaches the air, 0..1.
    pub pitch_authority: f64,
    /// How much of the yaw command still reaches the air, 0..1.
    pub yaw_authority: f64,
    /// Standing rolling-moment coefficient from an airframe that is no longer
    /// symmetric: the wing dropping on its own, the pilot holding opposite
    /// stick for the rest of the flight.
    pub roll_bias: f64,
    /// Standing yawing-moment coefficient from the drag of a torn panel.
    pub yaw_bias: f64,
    /// How many contacts this airframe has taken.
    pub hits: u32,
}

/// An airframe as it left the bench.
pub fn create_damage() -> AircraftDamage {
    AircraftDamage {
        integrity: 1.0,
        lift_factor: 1.0,
        drag_factor: 1.0,
        thrust_factor: 1.0,
        roll_authority: 1.0,
        pitch_authority: 1.0,
        yaw_authority: 1.0,
        roll_bias: 0.0,
        yaw_bias: 0.0,
        hits: 0,
    }
}

impl AircraftDamage {
    /// Puts an airframe back on the bench. Used when an aircraft is reset.
    pub fn reset(&mut self) {
        *self = create_damage();
    }

    /// True once a contact has left a mark that the pilot can feel.
    pub fn is_damaged(&self) -> bool {
        self.integrity < 1.0
    }
}

/// How an airframe answers a contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DamageModel {
    /// Closing speed along the line of contact that writes an airframe off in
    /// one hit, m/s. Also the scale the whole curve is measured against, so
    /// it is the one number that decides how sensitive the airframe is.
    pub write_off_speed: f64,
    /// Below this a contact is a scrape and nothing more, m/s.
    pub scratch_speed: f64,
    /// Integrity at or below which the airframe stops flying.
    pub disable_integrity: f64,
    /// How much of the impact each part of the airframe passes into
    /// structure.
    pub nose_factor: f64,
    pub wing_factor: f64,
    pub tail_factor: f64,
    pub body_factor: f64,
    /// Radians per second of tumble per unit of severity and m/s of impact.
    pub tumble_rate: f64,
    /// How much of the impact is given back as separation: 0 dead, 1 elastic.
    pub restitution: f64,
    /// Ceiling on the tumble an impact may impart, rad/s.
    pub max_tumble: f64,
    /// What is left of the lift once the airframe stops being an aircraft.
    /// A wing that has been written off is not a bad glider, it is a bundle
    /// of foam: without this a disabled airframe trims itself out and floats
    /// down for two minutes, which is not what anybody saw happen.
    pub wreck_lift: f64,
    /// Drag of a wrecked airframe, as a multiple of a clean one's. Modest,
    /// because most of a falling wreck's drag comes from the flight model's
    /// own post-stall term.
    pub wreck_drag: f64,
}

impl DamageModel {
    /// How much of the impact the given part of the airframe passes into
    /// structure.
    pub fn sector_factor(&self, sector: ImpactSector) -> f64 {
        match sector {
            ImpactSector::Nose => self.nose_factor,
            ImpactSector::Wing => self.wing_factor,
            ImpactSector::Tail => self.tail_factor,
            ImpactSector::Body => self.body_factor,
        }
    }
}

pub const DAMAGE_MODEL: DamageModel = DamageModel {
    // Foam does not have thirty metres a second of crush in it. At 30 the
    // curve was so flat down at formation speeds that a pilot could bump a
    // wingman a dozen times over and still be flying a nearly clean aircraft;
    // 26 puts roughly 38% more of every contact into the structure, at every
    // speed that does anything at all.
    write_off_speed: 26.0,
    scratch_speed: 3.0,
    disable_integrity: 0.3,
    // Nothing in front of the pilot but the airframe itself.
    nose_factor: 1.0,
    // A tip strike loses a panel, not the aircraft — but it loses the roll.
    wing_factor: 0.7,
    // From behind it is mostly the motor and the elevons that are lost.
    tail_factor: 0.8,
    body_factor: 0.9,
    tumble_rate: 0.12,
    restitution: 0.25,
    max_tumble: 12.0,
    wreck_lift: 0.15,
    wreck_drag: 1.6,
};

/// A charge on the wing.
///
/// An interceptor sent up to bring another aircraft down does not rely on the
/// airframe surviving the meeting: it carries a small charge with a contact
/// fuze. Below the arming speed the fuze does not fire and the contact is
/// just two aircraft hitting each other; above it there is nothing left of
/// either.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Warhead {
    /// Impact speed along the line of contact that fires the fuze, m/s.
    pub arming_speed: f64,
    /// Integrity the blast takes off every airframe in the contact.
    pub charge: f64,
}

/// What an intercept mission flies with: the fuze is set well below any speed
/// two aircraft could actually meet at on purpose, and the charge is more
/// than an airframe's worth so there is never a survivor.
pub const INTERCEPT_WARHEAD: Warhead = Warhead {
    arming_speed: 8.0,
    charge: 2.0,
};

/// One aircraft's view of a contact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Impact {
    /// Speed of one aircraft relative to the other, m/s.
    pub closing_speed: f64,
    /// The part of that speed carried along the line of contact, m/s.
    pub normal_speed: f64,
    /// 0 for a parallel graze, 1 for a square hit.
    pub directness: f64,
    /// Which part of this airframe the other aircraft arrived on.
    pub sector: ImpactSector,
    /// Unit vector toward the other aircraft, in body axes.
    pub contact: Vec3,
    /// Unit vector toward the other aircraft, in local ENU.
    pub normal: Vec3,
    /// Where the other aircraft was going relative to this one, body axes.
    pub approach: Vec3,
}

pub fn create_impact() -> Impact {
    Impact {
        closing_speed: 0.0,
        normal_speed: 0.0,
        directness: 0.0,
        sector: ImpactSector::Body,
        contact: Vec3::X,
        normal: Vec3::X,
        approach: Vec3::X,
    }
}

/// Body axes are forward, left, up; a hit within this cone is on the nose.
const AXIAL_CONE: f64 = 0.5;
/// Lateral component past which a hit is on a wing rather than the centre.
const WING_CONE: f64 = 0.55;

/// Works out what `self` just met, from the two aircraft alone.
///
/// The collision world reports that two spheres touched and how fast they
/// were closing; the geometry that decides the damage — which way the other
/// aircraft came from and how squarely it arrived — is read back off the
/// states here, where the body frames are.
pub fn resolve_impact(impact: &mut Impact, self_state: &AircraftState, other: &AircraftState) {
    let separation = other.position - self_state.position;
    let distance = separation.length();
    impact.normal = if distance > 1e-6 {
        separation / distance
    } else {
        // Dead centre overlap: treat it as arriving down the nose, which is
        // the worst case and the one that cannot be argued with.
        Vec3::Z
    };

    // How the other aircraft is moving relative to this one. Closing along
    // the line of centres is a negative dot, because the normal points at it.
    let relative = other.velocity - self_state.velocity;
    impact.closing_speed = relative.length();
    let approach_rate = -relative.dot(impact.normal);
    impact.normal_speed = approach_rate.max(0.0);
    impact.directness = if impact.closing_speed > 1e-6 {
        clamp(impact.normal_speed / impact.closing_speed, 0.0, 1.0)
    } else {
        0.0
    };

    impact.contact = rotate_vector_inverse(self_state.orientation, impact.normal);
    impact.approach = rotate_vector_inverse(self_state.orientation, relative);
    if impact.closing_speed > 1e-6 {
        impact.approach /= impact.closing_speed;
    } else {
        impact.approach = -impact.contact;
    }

    impact.sector = impact_sector(impact.contact);
}

/// Reads a body-frame contact direction as a part of the airframe.
///
/// The wing is checked first: a flying wing is mostly wing, and a contact a
/// metre out from the centreline is a wing strike whatever else it also is.
pub fn impact_sector(contact: Vec3) -> ImpactSector {
    if contact.y.abs() >= WING_CONE {
        ImpactSector::Wing
    } else if contact.x >= AXIAL_CONE {
        ImpactSector::Nose
    } else if contact.x <= -AXIAL_CONE {
        ImpactSector::Tail
    } else {
        ImpactSector::Body
    }
}

/// How much integrity a contact costs, 0..1.
///
/// Structure absorbs energy, and energy goes as the square of speed, so the
/// curve is quadratic in the part of the closing speed that is actually aimed
/// at the airframe. That is what makes a fast crossing graze survivable and a
/// slow square hit expensive — the speed on the clock is not the speed that
/// arrives.
pub fn impact_severity(impact: &Impact, model: &DamageModel) -> f64 {
    let span = model.write_off_speed - model.scratch_speed;
    if span <= 0.0 {
        return if impact.normal_speed > model.scratch_speed {
            1.0
        } else {
            0.0
        };
    }
    let excess = (impact.normal_speed - model.scratch_speed) / span;
    if excess <= 0.0 {
        return 0.0;
    }
    let energy = excess.min(1.0).powi(2);
    clamp(energy * model.sector_factor(impact.sector), 0.0, 1.0)
}

/// Applies one contact to an airframe and says what is left of it.
///
/// `severity` is integrity taken off, so a warhead simply passes a number
/// greater than one: the same accounting handles a wingtip brush and a charge
/// going off, and neither needs a special case anywhere else.
pub fn apply_damage(
    damage: &mut AircraftDamage,
    impact: &Impact,
    severity: f64,
    model: &DamageModel,
) -> DamageOutcome {
    damage.hits += 1;
    damage.integrity = clamp(damage.integrity - severity, 0.0, 1.0);

    let hurt = severity.min(1.0);
    match impact.sector {
        ImpactSector::Wing => {
            // Lift and roll both live out here, and what is left of the panel
            // is still bolted on: it drags, and the wing drops toward the
            // damaged side.
            damage.roll_authority -= 0.8 * hurt;
            damage.lift_factor -= 0.35 * hurt;
            damage.drag_factor += 0.9 * hurt;
            // Body y is left, so a hit taken on the left wing rolls and yaws
            // left, which is negative in both moment coefficients.
            let lateral = if impact.contact.y != 0.0 {
                impact.contact.y
            } else {
                1.0
            };
            let side = -lateral.signum();
            damage.roll_bias += side * 0.06 * hurt;
            damage.yaw_bias += side * 0.02 * hurt;
        }
        ImpactSector::Nose => {
            damage.drag_factor += 1.2 * hurt;
            damage.lift_factor -= 0.2 * hurt;
            damage.pitch_authority -= 0.3 * hurt;
        }
        ImpactSector::Tail => {
            // A pusher keeps the propeller and both elevons back here, so
            // this is the hit that takes the power and the pitch together.
            damage.thrust_factor -= 1.2 * hurt;
            damage.pitch_authority -= 0.7 * hurt;
            damage.yaw_authority -= 0.5 * hurt;
            damage.drag_factor += 0.5 * hurt;
        }
        ImpactSector::Body => {
            damage.lift_factor -= 0.3 * hurt;
            damage.drag_factor += 1.0 * hurt;
            damage.pitch_authority -= 0.4 * hurt;
        }
    }

    damage.lift_factor = clamp(damage.lift_factor, 0.25, 1.0);
    damage.drag_factor = clamp(damage.drag_factor, 1.0, 4.0);
    damage.thrust_factor = clamp(damage.thrust_factor, 0.0, 1.0);
    damage.roll_authority = clamp(damage.roll_authority, 0.0, 1.0);
    damage.pitch_authority = clamp(damage.pitch_authority, 0.0, 1.0);
    damage.yaw_authority = clamp(damage.yaw_authority, 0.0, 1.0);
    damage.roll_bias = clamp(damage.roll_bias, -0.12, 0.12);
    damage.yaw_bias = clamp(damage.yaw_bias, -0.05, 0.05);

    if damage.integrity > model.disable_integrity {
        return if severity > 0.0 {
            DamageOutcome::Damaged
        } else {
            DamageOutcome::Scrape
        };
    }

    // Past this point the airframe has stopped being an aircraft, and the
    // aerodynamics should stop pretending otherwise: whatever is left falls.
    damage.lift_factor = damage.lift_factor.min(model.wreck_lift);
    damage.drag_factor = damage.drag_factor.max(model.wreck_drag);
    damage.thrust_factor = 0.0;
    damage.roll_authority = 0.0;
    damage.pitch_authority = 0.0;
    damage.yaw_authority = 0.0;
    if damage.integrity <= 0.0 {
        DamageOutcome::Destroyed
    } else {
        DamageOutcome::Disabled
    }
}

/// True once the airframe has taken more than it can still fly with.
pub fn is_crippled(damage: &AircraftDamage, model: &DamageModel) -> bool {
    damage.integrity <= model.disable_integrity
}

/// Kicks an airframe off the one it just hit.
///
/// Two aircraft of the same mass meeting along the line of contact end up
/// sharing that part of their speed, so each loses half the closing rate
/// plus whatever the foam gives back. Off the centre of mass the same blow
/// also puts the aircraft into a tumble — the wingtip stops and the rest of
/// the aircraft does not — which is what turns a disabled airframe into
/// something that spins down rather than glides down.
pub fn apply_impact_motion(
    state: &mut AircraftState,
    impact: &Impact,
    severity: f64,
    model: &DamageModel,
) {
    let share = ((1.0 + model.restitution) / 2.0) * impact.normal_speed;
    state.velocity -= impact.normal * share;

    // The blow acts where the other aircraft touched and points the way it
    // was travelling; the moment is what is left over once those two disagree,
    // which is exactly zero for a hit straight down the line of centres.
    let tumble = impact.contact.cross(impact.approach);
    let kick = severity.min(1.0) * impact.normal_speed * model.tumble_rate;
    state.angular_velocity += tumble * kick;

    let spin = state.angular_velocity.length();
    if spin > model.max_tumble {
        state.angular_velocity *= model.max_tumble / spin;
    }
}

/// The charge that fires in a contact, if either aircraft is carrying one.
///
/// A fuze is a fuze whoever it belongs to: an unarmed aircraft brushed by an
/// armed one is caught in the same blast. When both go off, the bigger
/// charge is the one that decides the outcome.
pub fn detonating_warhead<'a>(
    a: Option<&'a Warhead>,
    b: Option<&'a Warhead>,
    normal_speed: f64,
) -> Option<&'a Warhead> {
    let first_fires = a.is_some_and(|w| normal_speed >= w.arming_speed);
    let second_fires = b.is_some_and(|w| normal_speed >= w.arming_speed);
    if first_fires && second_fires {
        return Some(if a.unwrap().charge >= b.unwrap().charge {
            a.unwrap()
        } else {
            b.unwrap()
        });
    }
    if first_fires {
        return a;
    }
    if second_fires {
        return b;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    fn impact_at(sector: ImpactSector, normal_speed: f64) -> Impact {
        Impact {
            closing_speed: normal_speed,
            normal_speed,
            directness: 1.0,
            sector,
            contact: Vec3::X,
            normal: Vec3::X,
            approach: Vec3::NEG_X,
        }
    }

    #[test]
    fn sectors_read_off_the_contact_direction() {
        // A flying wing is mostly wing: the lateral check comes first.
        assert_eq!(impact_sector(Vec3::new(0.9, 0.6, 0.0)), ImpactSector::Wing);
        assert_eq!(
            impact_sector(Vec3::new(0.9, -0.55, 0.0)),
            ImpactSector::Wing
        );
        assert_eq!(impact_sector(Vec3::new(0.9, 0.0, 0.0)), ImpactSector::Nose);
        assert_eq!(impact_sector(Vec3::new(-0.9, 0.0, 0.0)), ImpactSector::Tail);
        assert_eq!(impact_sector(Vec3::new(0.1, 0.2, 0.9)), ImpactSector::Body);
    }

    #[test]
    fn severity_is_quadratic_in_the_normal_speed() {
        let model = &DAMAGE_MODEL;
        // Below the scratch speed a contact costs nothing.
        assert_eq!(
            impact_severity(&impact_at(ImpactSector::Nose, 2.0), model),
            0.0
        );
        // At the write-off speed the nose takes it all.
        assert_close(
            impact_severity(&impact_at(ImpactSector::Nose, 26.0), model),
            1.0,
            1e-12,
            "write-off speed on the nose",
        );
        // Halfway between scratch and write-off is a quarter of the way in
        // energy terms — the curve is quadratic, not linear.
        let halfway = impact_severity(&impact_at(ImpactSector::Nose, 14.5), model);
        assert_close(halfway, 0.25, 1e-9, "quadratic middle");
        // A wingtip at the same speed costs less: its sector factor is 0.7.
        let wing = impact_severity(&impact_at(ImpactSector::Wing, 26.0), model);
        assert_close(wing, 0.7, 1e-12, "wing sector factor");
        // And past the write-off speed it cannot cost more than everything.
        assert_close(
            impact_severity(&impact_at(ImpactSector::Nose, 200.0), model),
            1.0,
            1e-12,
            "capped at a write-off",
        );
    }

    #[test]
    fn damage_accumulates_and_clamps() {
        let mut damage = create_damage();
        assert!(!damage.is_damaged());

        // A survivable knock: integrity drops, authority follows, nothing is
        // taken off the bench yet.
        let outcome = apply_damage(
            &mut damage,
            &impact_at(ImpactSector::Wing, 10.0),
            impact_severity(&impact_at(ImpactSector::Wing, 10.0), &DAMAGE_MODEL),
            &DAMAGE_MODEL,
        );
        assert_eq!(outcome, DamageOutcome::Damaged);
        assert_eq!(damage.hits, 1);
        assert!(damage.integrity < 1.0 && damage.integrity > DAMAGE_MODEL.disable_integrity);
        assert!(damage.roll_authority < 1.0);
        assert!(damage.drag_factor > 1.0);

        // Factors never run away: repeated hits clamp inside their bands.
        for _ in 0..50 {
            apply_damage(
                &mut damage,
                &impact_at(ImpactSector::Tail, 40.0),
                1.0,
                &DAMAGE_MODEL,
            );
        }
        assert!(damage.thrust_factor >= 0.0 && damage.thrust_factor <= 1.0);
        assert!(damage.roll_bias.abs() <= 0.12);
        assert!(damage.yaw_bias.abs() <= 0.05);
        assert!(damage.drag_factor <= 4.0);
    }

    #[test]
    fn past_the_disable_integrity_the_airframe_is_a_wreck() {
        let mut damage = create_damage();
        // A hit that leaves it airborne but broken: integrity lands between
        // zero and the disable threshold.
        let outcome = apply_damage(
            &mut damage,
            &impact_at(ImpactSector::Nose, 30.0),
            0.85,
            &DAMAGE_MODEL,
        );
        assert_eq!(outcome, DamageOutcome::Disabled);
        assert!(is_crippled(&damage, &DAMAGE_MODEL));
        // The aerodynamics stop pretending: whatever is left falls.
        assert!(damage.lift_factor <= DAMAGE_MODEL.wreck_lift);
        assert!(damage.drag_factor >= DAMAGE_MODEL.wreck_drag);
        assert_eq!(damage.thrust_factor, 0.0);
        assert_eq!(damage.roll_authority, 0.0);

        // One more, and there is nothing left to fall.
        let outcome = apply_damage(
            &mut damage,
            &impact_at(ImpactSector::Nose, 30.0),
            1.0,
            &DAMAGE_MODEL,
        );
        assert_eq!(outcome, DamageOutcome::Destroyed);
        assert_eq!(damage.integrity, 0.0);
    }

    #[test]
    fn a_brush_is_only_a_scrape() {
        let mut damage = create_damage();
        let impact = impact_at(ImpactSector::Body, 1.0);
        let outcome = apply_damage(
            &mut damage,
            &impact,
            impact_severity(&impact, &DAMAGE_MODEL),
            &DAMAGE_MODEL,
        );
        assert_eq!(outcome, DamageOutcome::Scrape);
        assert!(
            !damage.is_damaged(),
            "a scrape leaves no mark the pilot can feel"
        );
    }

    #[test]
    fn impact_motion_shares_speed_and_caps_the_tumble() {
        let mut state =
            crate::flight::state::create_aircraft_state(&crate::flight::state::AircraftSpawn {
                id: "test".to_string(),
                role: crate::flight::state::AircraftRole::Player,
                config: crate::flight::config::PLAYER_WING,
                position: Vec3::ZERO,
                heading_deg: 0.0,
                pitch_deg: None,
                roll_deg: None,
                airspeed: 10.0,
                throttle: 0.5,
                grounded: false,
                held: false,
                warhead: None,
                powerplant: None,
                drag_centre: None,
            });
        // Head-on: contact straight down the nose, approach straight back.
        let mut impact = create_impact();
        impact.sector = ImpactSector::Nose;
        impact.contact = Vec3::X;
        impact.normal = Vec3::X;
        impact.approach = Vec3::NEG_X;
        impact.normal_speed = 20.0;
        impact.closing_speed = 20.0;

        let before = state.velocity.x;
        apply_impact_motion(&mut state, &impact, 1.0, &DAMAGE_MODEL);
        // Half the closing rate plus the foam's give-back, taken off along
        // the line of contact.
        let share = ((1.0 + DAMAGE_MODEL.restitution) / 2.0) * 20.0;
        assert_close(state.velocity.x, before - share, 1e-9, "speed shared");
        // A hit straight down the line of centres tumbles nothing.
        assert_close(
            state.angular_velocity.length(),
            0.0,
            1e-12,
            "no tumble head-on",
        );

        // An off-centre hit does, and never past the ceiling.
        impact.contact = Vec3::new(0.6, 0.8, 0.0);
        impact.approach = Vec3::new(-0.8, 0.6, 0.0);
        apply_impact_motion(&mut state, &impact, 1.0, &DAMAGE_MODEL);
        assert!(state.angular_velocity.length() <= DAMAGE_MODEL.max_tumble + 1e-9);
    }

    #[test]
    fn warheads_only_fire_above_their_arming_speed() {
        let armed = INTERCEPT_WARHEAD;
        assert!(detonating_warhead(Some(&armed), None, 7.9).is_none());
        assert!(detonating_warhead(Some(&armed), None, 8.0).is_some());
        assert!(detonating_warhead(None, None, 100.0).is_none());
        // Both armed: the bigger charge decides.
        let small = Warhead {
            arming_speed: 8.0,
            charge: 1.0,
        };
        let big = Warhead {
            arming_speed: 8.0,
            charge: 3.0,
        };
        assert!(
            (detonating_warhead(Some(&small), Some(&big), 20.0)
                .unwrap()
                .charge)
                == 3.0,
            "the bigger charge decides"
        );
    }
}
