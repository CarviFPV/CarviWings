//! Lightning.
//!
//! Ported from `src/sim/environment/lightning.ts`.
//!
//! A thunderstorm that is only a dark cloud with heavy rain under it is not a
//! thunderstorm. What makes one is the discharge: the sky goes white for a
//! fraction of a second, the cloud lights from the inside, and the thunder
//! arrives however many seconds later the distance says it should.
//!
//! This is the timing and the geometry of that, with no renderer attached. It
//! decides *when* a strike happens, *where* in the cell it happened, and how
//! bright the sky is right now as a result. The scene reads the flash and
//! lights itself with it; the soundscape reads the strikes and delays each
//! crack by the distance divided by the speed of sound.
//!
//! Everything is deterministic from the mission seed: the same storm flashes
//! at the same instants every time it is flown, which is what the test suite
//! and a replay both need. The draws happen in the same order the TypeScript
//! makes them, so a seed lands on the same storm in both.

use crate::math::rng::Rng;
use crate::math::scalar::clamp;
use crate::math::vec3::Vec3;

/// One discharge, as the scene and the soundscape read it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strike {
    /// Where the discharge was, in local ENU metres.
    pub position: Vec3,
    /// How bright this one is, 0..1. A distant sheet is not a close bolt.
    pub brightness: f64,
    /// How far the strike was from the observer when it fired, metres.
    pub distance: f64,
    /// Seconds until the thunder arrives.
    pub thunder_delay: f64,
}

/// What the storm is set up with.
#[derive(Debug, Clone)]
pub struct LightningOptions {
    pub seed: String,
    /// How active the cell is, 0..1.
    ///
    /// At the low end a flash every half minute or so, at the top several a
    /// second in the middle of a cell — the range a real storm actually
    /// covers.
    pub activity: f64,
    /// Bounds of the cloud the discharges happen in, local ENU metres.
    pub base_z: f64,
    pub top_z: f64,
    /// How far from the observer strikes are placed, metres.
    pub radius: f64,
}

/// A re-quote of the storm, without restarting it.
#[derive(Debug, Clone, Copy)]
pub struct StormQuote {
    pub activity: f64,
    pub base_z: f64,
    pub top_z: f64,
    pub radius: Option<f64>,
}

/// Speed of sound at low level, m/s. Close enough for counting seconds.
pub const SPEED_OF_SOUND: f64 = 343.0;

/// Seconds between flashes at the two ends of the activity range.
const SLOWEST_INTERVAL: f64 = 34.0;
const FASTEST_INTERVAL: f64 = 2.2;

/// How long a flash takes to fade, seconds.
const FLASH_DECAY: f64 = 0.22;
/// A flash is often two or three strokes rather than one.
const MAX_STROKES: i64 = 3;

/// Strikes older than this are forgotten.
const STRIKE_MEMORY: usize = 20;

/// The timing and geometry of a thunderstorm's discharges.
#[derive(Debug, Clone)]
pub struct LightningField {
    rng: Rng,
    activity: f64,
    base_z: f64,
    top_z: f64,
    radius: f64,

    countdown: f64,
    current_flash: f64,
    /// Strokes still to fire from the flash in progress.
    strokes_left: i64,
    stroke_timer: f64,
    cell: Vec3,

    /// Strikes fired since the last time anyone collected them.
    pending: Vec<Strike>,
    history: Vec<Strike>,
}

impl LightningField {
    pub fn new(options: LightningOptions) -> Self {
        let mut field = Self {
            rng: Rng::from_seed(&format!("{}:lightning", options.seed)),
            activity: clamp(options.activity, 0.0, 1.0),
            base_z: options.base_z,
            top_z: options.top_z.max(options.base_z + 100.0),
            radius: options.radius.max(200.0),
            countdown: 0.0,
            current_flash: 0.0,
            strokes_left: 0,
            stroke_timer: 0.0,
            cell: Vec3::ZERO,
            pending: Vec::new(),
            history: Vec::new(),
        };
        field.countdown = field.next_interval();
        field.place_cell();
        field
    }

    /// How bright the sky is from lightning right now, 0..1.
    pub fn flash(&self) -> f64 {
        self.current_flash
    }

    /// True when the cell is doing anything at all.
    pub fn active(&self) -> bool {
        self.activity > 0.001
    }

    /// Every strike still remembered, most recent last.
    pub fn strikes(&self) -> &[Strike] {
        &self.history
    }

    /// Re-quotes the storm without restarting it.
    ///
    /// The weather can be changed mid-flight, and a cell that grew or died has
    /// to follow it: the schedule keeps running and only the rate and the
    /// geometry move, so switching to a heavier storm does not fire a flash
    /// instantly and switching away from one does not leave the sky lit.
    pub fn set_storm(&mut self, quote: StormQuote) {
        let was_active = self.active();
        self.activity = clamp(quote.activity, 0.0, 1.0);
        self.base_z = quote.base_z;
        self.top_z = quote.top_z.max(quote.base_z + 100.0);
        if let Some(radius) = quote.radius {
            self.radius = radius.max(200.0);
        }
        if !self.active() {
            self.current_flash = 0.0;
            self.strokes_left = 0;
        } else if !was_active {
            self.countdown = self.next_interval();
            self.place_cell();
        }
    }

    /// Advances the storm.
    ///
    /// `observer` is where the sound and the flash are being judged from,
    /// local ENU metres — the aircraft, not the cell.
    pub fn update(&mut self, dt: f64, observer: Vec3) {
        if dt <= 0.0 {
            return;
        }

        self.current_flash =
            (self.current_flash - (dt / FLASH_DECAY) * (0.4 + self.current_flash)).max(0.0);

        if !self.active() {
            return;
        }

        // A flash in progress fires its remaining strokes in quick succession,
        // which is what makes lightning flicker rather than blink.
        if self.strokes_left > 0 {
            self.stroke_timer -= dt;
            if self.stroke_timer <= 0.0 {
                self.strokes_left -= 1;
                self.stroke_timer = self.rng.range(0.04, 0.13);
                self.fire(observer, 0.55);
            }
            return;
        }

        self.countdown -= dt;
        if self.countdown > 0.0 {
            return;
        }

        self.countdown = self.next_interval();
        self.place_cell();
        self.strokes_left = self.rng.int(0, MAX_STROKES - 1);
        self.stroke_timer = self.rng.range(0.04, 0.13);
        self.fire(observer, 1.0);
    }

    /// Takes the strikes that have fired since this was last called.
    ///
    /// The audio needs each strike exactly once — a thunder crack played twice
    /// is two storms — so collecting them empties the queue.
    pub fn consume_strikes(&mut self) -> Vec<Strike> {
        std::mem::take(&mut self.pending)
    }

    fn next_interval(&mut self) -> f64 {
        let mean = SLOWEST_INTERVAL + (FASTEST_INTERVAL - SLOWEST_INTERVAL) * self.activity;
        // Poisson-ish: real storms cluster rather than ticking like a
        // metronome.
        (mean * self.rng.range(0.35, 1.9)).max(0.25)
    }

    /// Puts the next flash somewhere in the cell, around the mission area.
    fn place_cell(&mut self) {
        let angle = self.rng.range(0.0, std::f64::consts::PI * 2.0);
        // Square-rooted so strikes are spread evenly over the disc rather than
        // bunched at the middle of it.
        let distance = self.rng.next().unwrap_or(0.0).sqrt() * self.radius;
        self.cell = Vec3::new(
            angle.cos() * distance,
            angle.sin() * distance,
            self.rng.range(self.base_z, self.top_z),
        );
    }

    fn fire(&mut self, observer: Vec3, strength: f64) {
        let delta = self.cell - observer;
        let distance = delta.length().max(1.0);

        // Close discharges wash out the frame; a flash twenty kilometres away
        // is a glow on the underside of the cloud.
        let nearness = clamp(1.0 - distance / (self.radius * 1.6), 0.08, 1.0);
        let brightness = clamp(strength * (0.35 + 0.65 * nearness), 0.0, 1.0);

        self.current_flash = self.current_flash.max(brightness);
        let strike = Strike {
            position: self.cell,
            brightness,
            distance,
            thunder_delay: distance / SPEED_OF_SOUND,
        };
        self.pending.push(strike);
        self.history.push(strike);
        if self.history.len() > STRIKE_MEMORY {
            self.history.remove(0);
        }
    }
}

/// What the sky it is in says about the storm.
#[derive(Debug, Clone, Copy)]
pub struct StormActivityInput {
    pub thunderstorm: bool,
    pub coverage: f64,
    pub cloud_depth: f64,
}

/// How active a storm is, from the sky it is in.
///
/// A thunderstorm reported over an otherwise scattered sky is one cell that may
/// or may not come your way; a deep, well-covered cumulonimbus overhead is
/// continuous. Both are `TS` in the report, and the difference between them is
/// how much cloud there is and how far up it goes.
pub fn storm_activity(options: &StormActivityInput) -> f64 {
    if !options.thunderstorm {
        return 0.0;
    }
    let depth = clamp(options.cloud_depth / 9000.0, 0.2, 1.0);
    clamp(0.25 + 0.55 * options.coverage + 0.35 * depth, 0.0, 1.0)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn observer() -> Vec3 {
        Vec3::new(0.0, 0.0, 400.0)
    }

    #[test]
    fn an_active_cell_flashes_repeatedly_inside_itself() {
        let mut storm = LightningField::new(LightningOptions {
            seed: "STORM".to_string(),
            activity: 1.0,
            base_z: 900.0,
            top_z: 8900.0,
            radius: 9000.0,
        });

        let mut strikes = 0;
        let mut brightest: f64 = 0.0;
        let mut deepest: f64 = 0.0;
        for _ in 0..60 * 300 {
            storm.update(1.0 / 60.0, observer());
            brightest = brightest.max(storm.flash());
            for strike in storm.consume_strikes() {
                strikes += 1;
                deepest = deepest.max(strike.thunder_delay);
                assert!(
                    strike.position.z >= 900.0 && strike.position.z <= 8900.0,
                    "a discharge happens inside the cell"
                );
                let horizontal = Vec3::new(strike.position.x, strike.position.y, 0.0).length();
                assert!(
                    horizontal <= 9000.0 + 1e-6,
                    "and within the area the cell covers"
                );
            }
        }
        assert!(
            (20..=900).contains(&strikes),
            "an active cell flashes repeatedly ({strikes} in five minutes)"
        );
        assert!(
            (0.2..=1.0).contains(&brightest),
            "and lights the sky when it does"
        );
        assert!(
            deepest > 1.0,
            "thunder arrives late ({deepest:.1} s at the furthest)"
        );
    }

    #[test]
    fn the_same_seed_gives_the_same_storm() {
        let build = || {
            LightningField::new(LightningOptions {
                seed: "STORM".to_string(),
                activity: 0.6,
                base_z: 900.0,
                top_z: 8900.0,
                radius: 6000.0,
            })
        };
        let mut a = build();
        let mut b = build();
        for _ in 0..60 * 120 {
            a.update(1.0 / 60.0, observer());
            b.update(1.0 / 60.0, observer());
            assert!(
                (a.flash() - b.flash()).abs() <= 1e-12,
                "the same seed gives the same storm"
            );
        }
    }

    #[test]
    fn a_sky_with_no_cell_in_it_never_fires() {
        let mut quiet = LightningField::new(LightningOptions {
            seed: "QUIET".to_string(),
            activity: 0.0,
            base_z: 900.0,
            top_z: 2000.0,
            radius: 6000.0,
        });
        for _ in 0..60 * 300 {
            quiet.update(1.0 / 60.0, observer());
        }
        assert!(!quiet.active(), "a sky with no cell in it is not active");
        assert!(quiet.consume_strikes().is_empty(), "and never fires");
        assert!(quiet.flash().abs() < 1e-12, "and the sky stays dark");

        // A cell can grow or die mid-flight without restarting the schedule.
        quiet.set_storm(StormQuote {
            activity: 0.8,
            base_z: 900.0,
            top_z: 8000.0,
            radius: None,
        });
        assert!(
            quiet.active(),
            "switching a storm on mid-flight makes it active"
        );
        let mut fired = false;
        for _ in 0..60 * 300 {
            quiet.update(1.0 / 60.0, observer());
            if !quiet.consume_strikes().is_empty() {
                fired = true;
            }
        }
        assert!(fired, "and it starts flashing");
        quiet.set_storm(StormQuote {
            activity: 0.0,
            base_z: 900.0,
            top_z: 8000.0,
            radius: None,
        });
        quiet.update(1.0 / 60.0, observer());
        assert!(
            quiet.flash().abs() < 1e-12,
            "switching it off leaves the sky unlit"
        );
    }

    #[test]
    fn the_sky_says_how_busy_the_storm_is() {
        assert_eq!(
            storm_activity(&StormActivityInput {
                thunderstorm: false,
                coverage: 1.0,
                cloud_depth: 9000.0,
            }),
            0.0,
            "no thunderstorm means no activity at all"
        );
        assert!(
            storm_activity(&StormActivityInput {
                thunderstorm: true,
                coverage: 0.9,
                cloud_depth: 9000.0,
            }) > storm_activity(&StormActivityInput {
                thunderstorm: true,
                coverage: 0.2,
                cloud_depth: 3000.0,
            }),
            "a deep, well-covered cell is busier than a lone one"
        );
    }
}
