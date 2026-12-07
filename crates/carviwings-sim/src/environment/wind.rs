//! Wind.
//!
//! Ported from `src/sim/environment/wind.ts`.
//!
//! The flight model already measures aerodynamic forces against the air rather
//! than the ground, so wind is not a special case in the physics — it is simply
//! the velocity of the air the aircraft is flying through. What this adds is
//! the air's own behaviour: it changes with height, it gusts, and it shifts.
//!
//! ## Height
//!
//! The wind is described by a stack of layers, each quoting a direction and a
//! speed at one height, exactly as a wind aloft forecast does. Between them
//! the speed is interpolated and the direction is walked the short way round,
//! so a surface southwesterly backing to a westerly at two thousand metres
//! gives a continuous shear through the climb rather than a step. Below the
//! lowest layer the logarithmic boundary-layer profile takes over, which is
//! what makes the air near the ridge quieter than the air over it; above the
//! highest, the top layer simply continues.
//!
//! A sky with one layer therefore behaves exactly as the old single-wind model
//! did, which is what the presets and every existing mission still get.
//!
//! ## Gusts and variation
//!
//! Two separate knobs, because they are two separate things to a pilot:
//! `gustiness` is variation in *speed* and `variation` is variation in
//! *direction*. Both are sums of sine waves at unrelated frequencies, so the
//! air never repeats on a period anyone can feel.
//!
//! Everything here is deterministic. Given the same seed and the same elapsed
//! time the wind is identical, which is what lets a mission replay the same
//! way twice.

use crate::environment::weather::{
    lerp_angle_degrees, normalize_wind_layers, WindLayer, WindSpec, WIND_REFERENCE_HEIGHT,
};
use crate::math::rng::Rng;
use crate::math::scalar::{clamp, DEG_TO_RAD};
use crate::math::vec3::Vec3;

/// What a wind is set up with.
#[derive(Debug, Clone)]
pub struct WindOptions {
    pub seed: String,
    /// The wind at each height. Empty is treated as still air.
    pub layers: Vec<WindLayer>,
    /// 0..1 how strongly it gusts in speed.
    pub gustiness: f64,
    /// 0..1 how strongly it wanders in direction.
    pub variation: f64,
}

/// Surface roughness length for the log wind profile, metres.
const ROUGHNESS: f64 = 0.1;
/// Wind never exceeds this multiple of the layer speed it is sheared from.
const MAX_SHEAR: f64 = 2.2;

#[derive(Debug, Clone, Copy)]
struct Oscillator {
    frequency: f64,
    phase: f64,
    weight: f64,
}

fn make_oscillators(seed_key: &str, count: usize, slowest: f64, fastest: f64) -> Vec<Oscillator> {
    let mut rng = Rng::from_seed(seed_key);
    let mut oscillators: Vec<Oscillator> = Vec::with_capacity(count);
    let mut total_weight = 0.0;
    for i in 0..count {
        let frequency = rng.range(slowest, fastest);
        let weight = 1.0 / (i as f64 + 1.0);
        total_weight += weight;
        oscillators.push(Oscillator {
            frequency,
            phase: rng.range(0.0, std::f64::consts::PI * 2.0),
            weight,
        });
    }
    for oscillator in &mut oscillators {
        oscillator.weight /= total_weight;
    }
    oscillators
}

fn evaluate(oscillators: &[Oscillator], time: f64) -> f64 {
    oscillators.iter().fold(0.0, |sum, oscillator| {
        sum + oscillator.weight * (time * oscillator.frequency + oscillator.phase).sin()
    })
}

/// How a quoted wind changes with height when nothing else says.
///
/// The logarithmic boundary-layer profile, referenced to the level the wind
/// was quoted at: below the lowest quoted level it falls away to the ground,
/// and above the highest it keeps strengthening, capped. It is never applied
/// *between* two quoted levels — there the forecast already says what the wind
/// is doing, and shearing it again would shear the same air twice.
///
/// A wind quoted at one level therefore behaves exactly as the old single-wind
/// model did: quiet down in the valley, hard over the ridge.
fn surface_shear(height_agl: f64, reference_height: f64) -> f64 {
    let height = height_agl.max(ROUGHNESS * 2.0);
    let reference = reference_height.max(ROUGHNESS * 4.0);
    clamp(
        (height / ROUGHNESS).ln() / (reference / ROUGHNESS).ln(),
        0.0,
        MAX_SHEAR,
    )
}

/// Mean speed and direction at a height, before gusts.
#[derive(Debug, Clone, Copy)]
struct LayeredWind {
    speed: f64,
    direction_deg: f64,
}

/// The air the aircraft is flying through.
#[derive(Debug, Clone)]
pub struct WindField {
    layers: Vec<WindLayer>,
    gustiness: f64,
    variation: f64,

    speed_oscillators: Vec<Oscillator>,
    direction_oscillators: Vec<Oscillator>,
    vertical_oscillators: Vec<Oscillator>,
    time: f64,

    /// Gust and shift factors, refreshed once per step and reused per sample.
    gust_factor: f64,
    direction_shift: f64,
    current_vertical: f64,
}

impl WindField {
    pub fn new(options: WindOptions) -> Self {
        // Three bands: slow shifts in the airmass, medium gusts, fast
        // buffeting.
        let speed_oscillators = make_oscillators(&format!("{}:speed", options.seed), 3, 0.03, 0.9);
        let direction_oscillators =
            make_oscillators(&format!("{}:dir", options.seed), 2, 0.02, 0.35);
        let vertical_oscillators =
            make_oscillators(&format!("{}:vert", options.seed), 3, 0.05, 1.4);
        Self {
            layers: normalize_wind_layers(&options.layers),
            gustiness: clamp(options.gustiness, 0.0, 1.0),
            variation: clamp(options.variation, 0.0, 1.0),
            speed_oscillators,
            direction_oscillators,
            vertical_oscillators,
            time: 0.0,
            gust_factor: 1.0,
            direction_shift: 0.0,
            current_vertical: 0.0,
        }
    }

    /// The layers being flown in, lowest first.
    pub fn layers(&self) -> &[WindLayer] {
        &self.layers
    }

    /// Direction the surface layer blows *from*, before it shifts.
    pub fn base_direction_deg(&self) -> f64 {
        self.layers[0].direction_deg
    }

    /// Mean speed at the reference height, before gusts, m/s.
    pub fn base_speed(&self) -> f64 {
        self.layers[0].speed
    }

    /// 0..1 how strongly the wind gusts in speed.
    pub fn gustiness(&self) -> f64 {
        self.gustiness
    }

    /// 0..1 how strongly the wind wanders in direction.
    pub fn variation(&self) -> f64 {
        self.variation
    }

    /// Re-quotes the airmass without disturbing it.
    ///
    /// The weather can be changed while the aircraft is flying, and when it is
    /// the wind has to follow it. Only the layers and how much they move
    /// change: the oscillator phases stay where the seed put them, so the wind
    /// eases into its new strength rather than jumping to a different airmass
    /// mid-turn.
    pub fn set_profile(&mut self, spec: &WindSpec) {
        self.layers = normalize_wind_layers(&spec.layers);
        self.gustiness = clamp(spec.gustiness, 0.0, 1.0);
        self.variation = clamp(spec.variation, 0.0, 1.0);
    }

    /// Current speed at the reference height, m/s.
    pub fn speed(&self) -> f64 {
        self.speed_at(WIND_REFERENCE_HEIGHT)
    }

    /// Current direction the wind blows *from* at the reference height.
    pub fn direction_deg(&self) -> f64 {
        self.direction_at(WIND_REFERENCE_HEIGHT)
    }

    pub fn update(&mut self, dt: f64) {
        self.time += dt;

        self.gust_factor =
            1.0 + self.gustiness * 0.75 * evaluate(&self.speed_oscillators, self.time);
        self.direction_shift =
            self.variation * 32.0 * evaluate(&self.direction_oscillators, self.time);

        // Vertical gusts scale with the horizontal wind: still air does not
        // bump.
        self.current_vertical = self.gustiness
            * 0.18
            * self.base_speed()
            * evaluate(&self.vertical_oscillators, self.time);
    }

    /// The mean wind at a height, before gusts.
    fn mean_at(&self, altitude_agl: f64) -> LayeredWind {
        let lowest = &self.layers[0];

        if altitude_agl <= lowest.altitude_agl {
            return LayeredWind {
                speed: lowest.speed * surface_shear(altitude_agl, lowest.altitude_agl),
                direction_deg: lowest.direction_deg,
            };
        }

        for pair in self.layers.windows(2) {
            let lower = &pair[0];
            let upper = &pair[1];
            if altitude_agl > upper.altitude_agl {
                continue;
            }
            let span = upper.altitude_agl - lower.altitude_agl;
            let t = if span > 1e-6 {
                (altitude_agl - lower.altitude_agl) / span
            } else {
                1.0
            };
            return LayeredWind {
                speed: lower.speed + (upper.speed - lower.speed) * t,
                direction_deg: lerp_angle_degrees(lower.direction_deg, upper.direction_deg, t),
            };
        }

        let top = self.layers.last().expect("a wind always has a layer");
        LayeredWind {
            speed: top.speed * surface_shear(altitude_agl, top.altitude_agl),
            direction_deg: top.direction_deg,
        }
    }

    /// Wind velocity in local ENU m/s at a height above the ground.
    ///
    /// The mean comes from the layers, the gust and the shift from the airmass's
    /// own oscillators — so every height gusts together, which is what a single
    /// airmass does, while each height keeps its own mean.
    pub fn sample(&self, altitude_agl: f64) -> Vec3 {
        let mean = self.mean_at(altitude_agl);
        let speed = (mean.speed * self.gust_factor).max(0.0);

        // Meteorological convention: the direction is where it comes *from*.
        let towards = (mean.direction_deg + self.direction_shift + 180.0) * DEG_TO_RAD;
        Vec3::new(
            speed * towards.sin(),
            speed * towards.cos(),
            self.current_vertical,
        )
    }

    /// Speed at a height, without building a vector. Used by the OSD.
    pub fn speed_at(&self, altitude_agl: f64) -> f64 {
        (self.mean_at(altitude_agl).speed * self.gust_factor).max(0.0)
    }

    /// Direction at a height, without building a vector. Used by the OSD.
    pub fn direction_at(&self, altitude_agl: f64) -> f64 {
        let mean = self.mean_at(altitude_agl);
        (mean.direction_deg + self.direction_shift).rem_euclid(360.0)
    }
}

/// Picks a wind for a mission. Deterministic from the seed, so the same mission
/// always gets the same weather on the day.
///
/// A preset quotes a direction, but a preset is a kind of day rather than a
/// particular one — flying "Cloudy" should not mean flying the same southwester
/// every single time. So the whole profile is veered by a seeded bearing, which
/// keeps the shear between the layers intact while putting the airmass somewhere
/// new. A wind that came from a real report, or from a report the pilot typed,
/// is left exactly where it was observed.
pub fn create_mission_wind(seed: &str, spec: &WindSpec, veer_by_seed: bool) -> WindField {
    let layers = normalize_wind_layers(&spec.layers);
    let veer = if veer_by_seed {
        Rng::from_seed(&format!("{seed}:wind")).range(0.0, 360.0)
    } else {
        0.0
    };
    WindField::new(WindOptions {
        seed: seed.to_string(),
        layers: if veer == 0.0 {
            layers
        } else {
            layers
                .iter()
                .map(|layer| WindLayer {
                    direction_deg: (layer.direction_deg + veer) % 360.0,
                    ..*layer
                })
                .collect()
        },
        gustiness: spec.gustiness,
        variation: spec.variation,
    })
}

/// Formats a wind for the OSD, e.g. `270/12`.
pub fn format_wind(direction_deg: f64, speed_ms: f64) -> String {
    let direction = direction_deg.rem_euclid(360.0).round() as i64;
    format!("{direction:03}/{}", (speed_ms * 3.6).round() as i64)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn still_options(seed: &str) -> WindOptions {
        WindOptions {
            seed: seed.to_string(),
            layers: vec![WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 270.0,
                speed: 8.0,
            }],
            gustiness: 0.0,
            variation: 0.0,
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_wind() {
        let mut a = WindField::new(still_options("MISSION-1"));
        let mut b = WindField::new(still_options("MISSION-1"));
        for _ in 0..200 {
            a.update(1.0 / 60.0);
            b.update(1.0 / 60.0);
        }
        assert!(
            (a.speed() - b.speed()).abs() < 1e-12,
            "the same seed gives the same wind"
        );
        assert!(
            (a.speed() - 8.0).abs() < 1e-9,
            "no gustiness means a steady wind"
        );
        assert!(
            (a.direction_deg() - 270.0).abs() < 1e-9,
            "and a steady direction"
        );

        // Meteorological convention: from 270 means blowing toward the east.
        let velocity = a.sample(WIND_REFERENCE_HEIGHT);
        assert!(velocity.x > 0.0, "a westerly blows toward the east");
        assert!(velocity.y.abs() < 1e-6, "and has no northward component");
        assert!(
            (velocity.length() - 8.0).abs() < 1e-6,
            "reference height gives the quoted speed"
        );
    }

    #[test]
    fn the_boundary_layer_shears_but_stays_bounded() {
        let wind = WindField::new(still_options("MISSION-1"));
        let low = wind.speed_at(WIND_REFERENCE_HEIGHT);
        let mid = wind.speed_at(300.0);
        let high = wind.speed_at(3000.0);
        assert!(
            mid > low * 1.4,
            "wind shear strengthens with height ({mid} vs {low})"
        );
        assert!(high > mid, "and keeps strengthening");
        assert!(
            high < low * 2.3,
            "but is capped rather than growing without limit"
        );
        assert!(wind.speed_at(0.0) >= 0.0, "ground level is finite");
    }

    #[test]
    fn gusts_move_and_stay_bounded() {
        let mut gusty = WindField::new(WindOptions {
            gustiness: 1.0,
            variation: 1.0,
            ..still_options("MISSION-1")
        });
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut direction_swing: f64 = 0.0;
        for _ in 0..60 * 600 {
            gusty.update(1.0 / 60.0);
            min = min.min(gusty.speed());
            max = max.max(gusty.speed());
            let delta = ((gusty.direction_deg() - 270.0 + 540.0) % 360.0) - 180.0;
            direction_swing = direction_swing.max(delta.abs());
        }
        assert!(max > min + 1.0, "gusts vary the speed ({min}-{max} m/s)");
        assert!(
            (8.0..=20.0).contains(&max),
            "gusts stay within a believable band"
        );
        assert!(
            min >= 0.0,
            "wind never blows backwards through the gust model"
        );
        assert!(
            (3.0..=45.0).contains(&direction_swing),
            "the wind shifts by up to {direction_swing:.0} deg"
        );
    }

    #[test]
    fn a_mission_wind_is_reproducible_from_its_seed() {
        let spec = WindSpec {
            layers: vec![WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 270.0,
                speed: 6.0,
            }],
            gustiness: 0.4,
            variation: 0.3,
        };
        let first = create_mission_wind("ALPHA", &spec, true);
        let second = create_mission_wind("ALPHA", &spec, true);
        let third = create_mission_wind("BRAVO", &spec, true);
        assert!(
            (first.base_direction_deg() - second.base_direction_deg()).abs() < 1e-12,
            "the same mission seed picks the same wind direction"
        );
        assert!(
            (first.base_direction_deg() - third.base_direction_deg()).abs() > 1e-6,
            "a different seed picks a different one"
        );
        assert!(
            (create_mission_wind("ALPHA", &spec, false).base_direction_deg() - 270.0).abs() < 1e-9,
            "an observed wind is left exactly where it was observed"
        );
    }

    #[test]
    fn several_levels_interpolate_and_walk_the_short_way_round() {
        let sheared = WindField::new(WindOptions {
            seed: "SHEAR".to_string(),
            layers: vec![
                WindLayer {
                    altitude_agl: 10.0,
                    direction_deg: 350.0,
                    speed: 4.0,
                },
                WindLayer {
                    altitude_agl: 1010.0,
                    direction_deg: 30.0,
                    speed: 16.0,
                },
            ],
            gustiness: 0.0,
            variation: 0.0,
        });
        assert!(
            (sheared.speed_at(1010.0) - 16.0).abs() < 1e-6,
            "a quoted level blows what it says"
        );
        assert!(
            (sheared.speed_at(510.0) - 10.0).abs() < 1e-6,
            "and halfway up is halfway between"
        );
        assert!(
            (sheared.direction_at(510.0) - 10.0).abs() < 1e-6,
            "the direction takes the short way round north"
        );
        assert!(
            (sheared.direction_at(4000.0) - 30.0).abs() < 1e-6,
            "above the top level the direction the top level had simply continues"
        );
        assert!(
            sheared.speed_at(4000.0) > sheared.speed_at(1010.0),
            "while the speed keeps shearing the way the boundary layer does"
        );
        assert!(
            sheared.speed_at(1.0) < sheared.speed_at(10.0),
            "and below the lowest level the boundary layer takes over"
        );

        assert_eq!(
            format_wind(7.0, 5.0),
            "007/18",
            "wind formats as bearing/speed"
        );
    }

    #[test]
    fn swapping_the_airmass_mid_flight_gusts_identically() {
        // The weather can be changed mid-flight, and the wind goes with it. What
        // comes out has to be the wind that weather would have had all along, so
        // the pilot cannot tell a swapped airmass from a freshly launched one.
        let light = WindSpec {
            layers: vec![WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 270.0,
                speed: 3.0,
            }],
            gustiness: 0.25,
            variation: 0.2,
        };
        let strong = WindSpec {
            layers: vec![WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 270.0,
                speed: 9.0,
            }],
            gustiness: 0.7,
            variation: 0.2,
        };
        let mut swapped = WindField::new(WindOptions {
            seed: "MISSION-1".to_string(),
            layers: light.layers.clone(),
            gustiness: light.gustiness,
            variation: light.variation,
        });
        let mut always = WindField::new(WindOptions {
            seed: "MISSION-1".to_string(),
            layers: strong.layers.clone(),
            gustiness: strong.gustiness,
            variation: strong.variation,
        });
        for i in 0..1200 {
            if i == 600 {
                swapped.set_profile(&strong);
            }
            swapped.update(1.0 / 60.0);
            always.update(1.0 / 60.0);
        }
        assert!(
            (swapped.base_speed() - 9.0).abs() < 1e-12,
            "new weather re-quotes the mean wind"
        );
        assert!(
            (swapped.gustiness() - 0.7).abs() < 1e-12,
            "and its gustiness"
        );
        assert!(
            (swapped.speed() - always.speed()).abs() < 1e-12,
            "a swapped airmass gusts identically to one launched in it"
        );
        assert!(
            (swapped.direction_deg() - always.direction_deg()).abs() < 1e-12,
            "and the direction stays where the seed put it"
        );

        swapped.set_profile(&WindSpec {
            layers: vec![WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 270.0,
                speed: -5.0,
            }],
            gustiness: 4.0,
            variation: -2.0,
        });
        assert_eq!(
            swapped.base_speed(),
            0.0,
            "a negative wind speed is clamped away"
        );
        assert_eq!(swapped.gustiness(), 1.0, "and gustiness stays inside 0..1");
        assert_eq!(swapped.variation(), 0.0, "as does the variation");
    }
}
