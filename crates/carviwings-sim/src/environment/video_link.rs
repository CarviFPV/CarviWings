//! The analogue video link.
//!
//! Ported from `src/sim/environment/videoLink.ts`.
//!
//! An FPV wing is flown down one video channel, and that channel has a range.
//! Inside it the picture is clean; approaching the edge of it the picture
//! starts to break up; past it there is nothing on the goggles but grey, black
//! and white snow. Nobody flies a wing home on a screen full of static, so a
//! picture that stays gone is the end of the flight.
//!
//! How far the picture carries is decided by one number the pilot sets before
//! launch: how much the transmitter puts out. Received power falls with the
//! square of distance, so for the same receiver sensitivity the usable range
//! goes with the square root of the transmitted power — four times the power
//! is twice the range. That is the whole range model: a measured reference (a
//! 25 mW link is good for a bit over a kilometre in the open) scaled by
//! `sqrt(power / 25)`.
//!
//! Two things beyond distance matter, and both are the same thing a real pilot
//! complains about:
//!
//!   - **terrain in the way.** 5.8 GHz does not go through a ridge. Putting
//!     one between the aircraft and the ground station costs most of the link,
//!     whatever the range says.
//!   - **the ground station stays at the origin.** The pilot is standing where
//!     the flight started, so range is measured from there and not from
//!     wherever the aircraft happens to have wandered.
//!
//! Framework-agnostic and free of I/O: the simulation steps it, the HUD reads
//! it, and the mission runner ends the flight on it.

use crate::flight::state::AircraftState;
use crate::math::scalar::clamp;
use crate::math::vec3::Vec3;
use crate::terrain::line_of_sight::has_line_of_sight;
use crate::terrain::TerrainSampler;

/// Transmitter powers the simulator offers, in milliwatts.
///
/// The ladder real 5.8 GHz hardware is actually sold on, from the 25 mW a race
/// meeting allows up to the 10 W nobody should be transmitting on.
pub const VTX_POWER_LEVELS: &[f64] = &[
    25.0, 50.0, 100.0, 200.0, 400.0, 800.0, 1000.0, 2000.0, 5000.0, 10000.0,
];

/// The power setting that switches range simulation off.
///
/// Zero rather than infinity so a mission is still plain JSON, and so "no
/// transmitter limit" is one value the whole stack can carry.
pub const VTX_UNLIMITED: f64 = 0.0;

/// Power the reference range was measured at, milliwatts.
pub const REFERENCE_POWER_MW: f64 = 25.0;
/// How far a 25 mW link carries over open ground, metres.
pub const REFERENCE_RANGE_METRES: f64 = 1200.0;

/// Fraction of the range flown before the picture starts to break up.
pub const CLEAN_FRACTION: f64 = 0.62;
/// What the link is worth with a ridge across it.
const OCCLUSION_FACTOR: f64 = 0.16;
/// Seconds of complete signal loss before the airframe is written off.
pub const SIGNAL_LOSS_TIMEOUT: f64 = 15.0;
/// Height of the ground station's antenna above the origin terrain, metres.
const ANTENNA_HEIGHT: f64 = 1.5;

/// Usable range of a transmitter, metres. Infinite when range is not simulated.
pub fn video_link_range(power_milliwatts: f64) -> f64 {
    // The TypeScript's `!(power > 0)`, which is also false for NaN.
    if power_milliwatts <= 0.0 || power_milliwatts.is_nan() {
        return f64::INFINITY;
    }
    REFERENCE_RANGE_METRES * (power_milliwatts / REFERENCE_POWER_MW).sqrt()
}

/// A transmitter power the way it is written on the hardware.
pub fn format_vtx_power(power_milliwatts: f64) -> String {
    if power_milliwatts <= 0.0 || power_milliwatts.is_nan() {
        return "Unlimited".to_string();
    }
    if power_milliwatts < 1000.0 {
        return format!("{power_milliwatts} mW");
    }
    let watts = power_milliwatts / 1000.0;
    if watts.fract() == 0.0 {
        format!("{} W", watts as i64)
    } else {
        format!("{watts:.1} W")
    }
}

/// Picture quality at a range, 0..1.
///
/// Clean out to [`CLEAN_FRACTION`] of the range, then a smooth fade to nothing
/// at the range itself — an analogue link degrades, it does not switch off.
pub fn video_signal_quality(distance: f64, range: f64, blocked: bool) -> f64 {
    if !range.is_finite() {
        return 1.0;
    }
    if range <= 0.0 {
        return 0.0;
    }

    let clean = range * CLEAN_FRACTION;
    let mut quality = if distance <= clean {
        1.0
    } else {
        1.0 - (distance - clean) / (range - clean)
    };
    quality = clamp(quality, 0.0, 1.0);
    // Smoothstep, so the break-up creeps in rather than arriving on a corner.
    quality = quality * quality * (3.0 - 2.0 * quality);

    if blocked {
        quality *= OCCLUSION_FACTOR;
    }
    if quality < 0.004 {
        0.0
    } else {
        quality
    }
}

/// What the link is set up with.
pub struct VideoLinkOptions<'a> {
    /// Transmitter power in milliwatts; [`VTX_UNLIMITED`] disables the range.
    pub power_milliwatts: f64,
    /// Sampled terrain, used to put ridges between the aircraft and the pilot.
    pub terrain: Option<&'a dyn TerrainSampler>,
    /// Seconds of dead picture before the airframe counts as lost.
    pub loss_timeout: Option<f64>,
}

/// What the goggles are showing, and how close the flight is to ending.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoLinkState {
    /// False when range is not simulated; everything below is then nominal.
    pub enabled: bool,
    pub power_milliwatts: f64,
    /// Range at which the picture is gone, metres. Infinite when disabled.
    pub range: f64,
    /// Slant range from the ground station to the aircraft, metres.
    pub distance: f64,
    /// 1 is a clean picture, 0 is snow.
    pub quality: f64,
    /// True while terrain stands between the aircraft and the ground station.
    pub blocked: bool,
    /// True while there is no picture at all.
    pub lost: bool,
    /// How long the picture has been gone, seconds.
    pub lost_seconds: f64,
    /// How long it may stay gone before the airframe is written off, seconds.
    pub timeout: f64,
    /// True once the picture has been gone for the whole timeout.
    pub failed: bool,
}

/// Tracks one aircraft's video link.
///
/// Stepped by the simulation once per frame rather than per physics step: this
/// is a slow-moving signal, and nothing in the flight model reads it.
pub struct VideoLink<'a> {
    terrain: Option<&'a dyn TerrainSampler>,
    /// Where the pilot is standing, in local ENU metres.
    station: Vec3,
    state: VideoLinkState,
}

impl<'a> VideoLink<'a> {
    pub fn new(options: VideoLinkOptions<'a>) -> Self {
        let power_milliwatts = options.power_milliwatts.max(0.0);
        let enabled = power_milliwatts > 0.0;
        let range = video_link_range(power_milliwatts);
        let timeout = options.loss_timeout.unwrap_or(SIGNAL_LOSS_TIMEOUT);

        // The frame origin sits on the ground the mission started from, so the
        // pilot is a metre and a half above local zero — give or take whatever
        // the terrain field says about that exact spot.
        let ground_z = options
            .terrain
            .map_or(0.0, |terrain| terrain.height_at(0.0, 0.0));
        let station = Vec3::new(0.0, 0.0, ground_z + ANTENNA_HEIGHT);

        Self {
            terrain: options.terrain,
            station,
            state: VideoLinkState {
                enabled,
                power_milliwatts,
                range,
                distance: 0.0,
                quality: 1.0,
                blocked: false,
                lost: false,
                lost_seconds: 0.0,
                timeout,
                failed: false,
            },
        }
    }

    /// The current link.
    pub fn state(&self) -> &VideoLinkState {
        &self.state
    }

    /// Puts the link back the way it starts, for a fresh airframe.
    pub fn reset(&mut self) {
        self.state.distance = 0.0;
        self.state.quality = 1.0;
        self.state.blocked = false;
        self.state.lost = false;
        self.state.lost_seconds = 0.0;
        self.state.failed = false;
    }

    pub fn update(&mut self, player: Option<&AircraftState>, dt: f64) {
        // No airframe in the air is not a lost link: a replacement is on its
        // way and it launches from the pilot's feet with a full picture.
        let player = match player {
            Some(player) if self.state.enabled && player.status.is_airworthy() => player,
            _ => {
                self.reset();
                return;
            }
        };

        let distance = self.station.distance(player.position);
        let blocked = self
            .terrain
            .is_some_and(|terrain| !has_line_of_sight(terrain, self.station, player.position));
        let quality = video_signal_quality(distance, self.state.range, blocked);

        self.state.distance = distance;
        self.state.blocked = blocked;
        self.state.quality = quality;
        self.state.lost = quality <= 0.0;
        // The clock only runs while there is nothing at all on the screen, and
        // any picture at all — one frame punching through — puts it back to
        // zero.
        self.state.lost_seconds = if self.state.lost {
            self.state.lost_seconds + dt
        } else {
            0.0
        };
        self.state.failed = self.state.lost_seconds >= self.state.timeout;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::config::PLAYER_WING;
    use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};
    use crate::math::vec3::Vec3;

    /// Flat ground well below the aircraft, so nothing blocks anything.
    struct Flat;

    impl TerrainSampler for Flat {
        fn ready(&self) -> bool {
            true
        }
        fn height_at(&self, _: f64, _: f64) -> f64 {
            -500.0
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            true
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    /// A wall of rock across the northern half of the mission area.
    struct Ridge;

    impl TerrainSampler for Ridge {
        fn ready(&self) -> bool {
            true
        }
        fn height_at(&self, _: f64, y: f64) -> f64 {
            if y > 400.0 && y < 900.0 {
                900.0
            } else {
                0.0
            }
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            true
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    fn player(position: Vec3) -> AircraftState {
        let mut state = create_aircraft_state(&AircraftSpawn {
            id: "player".to_string(),
            role: AircraftRole::Player,
            config: PLAYER_WING,
            position,
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed: 0.0,
            throttle: 0.0,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        });
        state.position = position;
        state
    }

    #[test]
    fn four_times_the_power_is_twice_the_range() {
        assert!(
            (video_link_range(REFERENCE_POWER_MW) - REFERENCE_RANGE_METRES).abs() < 1.0,
            "the reference power gives the reference range"
        );
        // Received power falls with the square of distance, so four times the
        // transmitter is exactly twice the reach.
        assert!(
            (video_link_range(REFERENCE_POWER_MW * 4.0) - REFERENCE_RANGE_METRES * 2.0).abs() < 1.0,
            "four times the power is twice the range"
        );
        assert!(
            video_link_range(VTX_UNLIMITED).is_infinite(),
            "unlimited power has no range at all"
        );
        // The ladder has to keep climbing, or two settings on the screen would
        // fly the same mission.
        let mut previous = 0.0;
        for &power in VTX_POWER_LEVELS {
            let range = video_link_range(power);
            assert!(
                range > previous,
                "every power on the ladder reaches further"
            );
            previous = range;
        }
        assert_eq!(format_vtx_power(25.0), "25 mW");
        assert_eq!(format_vtx_power(1000.0), "1 W");
        assert_eq!(format_vtx_power(10000.0), "10 W");
        assert_eq!(format_vtx_power(VTX_UNLIMITED), "Unlimited");
    }

    #[test]
    fn the_picture_degrades_rather_than_switching_off() {
        let range = 2000.0;
        assert!(
            (video_signal_quality(0.0, range, false) - 1.0).abs() < 1e-6,
            "the picture is clean over the pilot's head"
        );
        assert!(
            (video_signal_quality(range * CLEAN_FRACTION * 0.9, range, false) - 1.0).abs() < 1e-6,
            "and still clean short of the break-up point"
        );
        assert_eq!(
            video_signal_quality(range, range, false),
            0.0,
            "and gone at the edge"
        );
        assert_eq!(
            video_signal_quality(range * 3.0, range, false),
            0.0,
            "and stays gone beyond it"
        );

        // In between it has to fall, and fall smoothly: the whole point is that
        // the pilot gets a warning before the picture goes.
        let mut previous = 1.0;
        let mut distance = range * CLEAN_FRACTION;
        while distance <= range {
            let quality = video_signal_quality(distance, range, false);
            assert!(
                quality <= previous + 1e-9,
                "quality only ever falls as the aircraft flies out"
            );
            previous = quality;
            distance += range * 0.02;
        }
        let breaking = video_signal_quality(range * 0.85, range, false);
        assert!(
            (0.01..0.99).contains(&breaking),
            "the picture is breaking up between the two"
        );

        assert!(
            video_signal_quality(range * 0.3, range, true)
                < video_signal_quality(range * 0.3, range, false),
            "terrain in the way costs the link even at close range"
        );
        assert!(
            (video_signal_quality(500000.0, f64::INFINITY, false) - 1.0).abs() < 1e-6,
            "an unlimited link is clean anywhere"
        );
    }

    #[test]
    fn losing_the_picture_ends_the_flight_eventually() {
        let terrain = Flat;
        let mut link = VideoLink::new(VideoLinkOptions {
            power_milliwatts: 25.0,
            terrain: Some(&terrain),
            loss_timeout: None,
        });
        let range = video_link_range(25.0);

        let overhead = player(Vec3::new(0.0, 0.0, 200.0));
        link.update(Some(&overhead), 0.1);
        assert_eq!(link.state().quality, 1.0, "overhead the link is perfect");
        assert!(
            !link.state().lost && !link.state().failed,
            "and nothing is counting"
        );

        // Out past the range and the picture is gone, but the airframe is not
        // written off until it has stayed gone.
        let far = player(Vec3::new(range * 2.0, 0.0, 200.0));
        link.update(Some(&far), 1.0);
        assert!(link.state().lost, "past the range there is no picture");
        assert!(
            (link.state().lost_seconds - 1.0).abs() < 1e-9,
            "the clock has started"
        );
        assert!(
            !link.state().failed,
            "one second out of range is not a lost airframe"
        );

        for _ in 0..(SIGNAL_LOSS_TIMEOUT as usize + 1) {
            link.update(Some(&far), 1.0);
        }
        assert!(
            link.state().failed,
            "{} seconds without a picture writes the airframe off",
            SIGNAL_LOSS_TIMEOUT
        );

        // A single frame of picture is a rescue: the clock goes back to zero.
        let mut recovered = VideoLink::new(VideoLinkOptions {
            power_milliwatts: 25.0,
            terrain: Some(&terrain),
            loss_timeout: None,
        });
        recovered.update(Some(&far), 10.0);
        assert!(
            recovered.state().lost_seconds >= 10.0,
            "ten seconds of snow"
        );
        recovered.update(Some(&overhead), 0.1);
        assert_eq!(
            recovered.state().lost_seconds,
            0.0,
            "flying back into range puts the clock back to zero"
        );
        assert!(!recovered.state().failed);

        // Nothing at all happens when range is not being simulated.
        let mut unlimited = VideoLink::new(VideoLinkOptions {
            power_milliwatts: VTX_UNLIMITED,
            terrain: Some(&terrain),
            loss_timeout: None,
        });
        let very_far = player(Vec3::new(400000.0, 0.0, 5000.0));
        for _ in 0..60 {
            unlimited.update(Some(&very_far), 1.0);
        }
        assert!(
            !unlimited.state().enabled
                && unlimited.state().quality == 1.0
                && !unlimited.state().failed,
            "an unlimited link never breaks up, however far out you fly"
        );
    }

    #[test]
    fn terrain_across_the_link_costs_it() {
        let terrain = Ridge;
        // Plenty of power, so range alone can never explain what happens here.
        let mut link = VideoLink::new(VideoLinkOptions {
            power_milliwatts: 10000.0,
            terrain: Some(&terrain),
            loss_timeout: None,
        });

        let near_side = player(Vec3::new(0.0, 300.0, 400.0));
        link.update(Some(&near_side), 0.1);
        assert!(
            !link.state().blocked && link.state().quality == 1.0,
            "on the near side of the ridge the picture is clean"
        );

        let behind = player(Vec3::new(0.0, 1500.0, 300.0));
        link.update(Some(&behind), 0.1);
        assert!(
            link.state().blocked,
            "behind the ridge the sight line is gone"
        );
        assert!(
            link.state().quality < 0.4,
            "and the picture with it ({:.2})",
            link.state().quality
        );

        // Climbing over the ridge line gets the link back, which is exactly the
        // thing a real pilot does about it.
        let above = player(Vec3::new(0.0, 1500.0, 4000.0));
        link.update(Some(&above), 0.1);
        assert!(
            !link.state().blocked && link.state().quality == 1.0,
            "climbing above the ridge restores it"
        );
    }
}
