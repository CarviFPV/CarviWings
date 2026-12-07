//! The sky, drawn side-on.
//!
//! Ported from `src/sim/environment/skyProfile.ts`.
//!
//! A list of decks with bases and depths in it is a perfectly good description
//! of the weather and a terrible picture of it. What a pilot actually wants to
//! know before launching — is the deck above me or below me, will I be in it at
//! two hundred metres, is the wind at ridge height the same wind as at the
//! surface — is a question about a *vertical section*, and the answer is a
//! drawing rather than a number.
//!
//! This module works out that drawing's geometry: where the axis starts and
//! ends, which round numbers get a tick, and where on the page each cloud deck
//! and each wind level lands. It deliberately stops there. Nothing here knows
//! about SVG, colour or React — the component draws what this returns — which
//! is what lets the axis arithmetic be tested with the rest of the simulation
//! rather than in a browser.
//!
//! Positions come back as fractions down the page (`0` at the top of the axis,
//! `1` at the bottom), so the same profile can be drawn at any height without
//! recomputing it.

use crate::environment::sky::{layer_coverage, layer_top, CloudLayer};
use crate::environment::weather::{WeatherState, WindLayer};
use crate::math::scalar::clamp;

/// How many ticks the altitude axis aims for. An aim, not a rule.
const TICK_TARGET: f64 = 6.0;

/// The least depth of air the axis will ever show, metres.
const MIN_SPAN: f64 = 400.0;

/// Air left above the highest thing drawn and below the lowest, as a fraction.
const MARGIN: f64 = 0.12;

/// One cloud deck, placed on the page.
#[derive(Debug, Clone, PartialEq)]
pub struct SkyProfileBand {
    /// Index into the sky's own layer list, so a selection can be matched up.
    pub index: usize,
    pub layer: CloudLayer,
    /// The deck as a report writes its amount and genus: `BKN CU`.
    pub label: String,
    /// 0..1 of the sky this deck fills.
    pub coverage: f64,
    pub base_agl: f64,
    pub top_agl: f64,
    /// Fractions down the page. `top` is the smaller number.
    pub top: f64,
    pub bottom: f64,
}

/// One wind level, placed on the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyProfileWind {
    pub index: usize,
    pub layer: WindLayer,
    pub altitude_agl: f64,
    pub direction_deg: f64,
    pub speed: f64,
    pub y: f64,
    /// Speed against the fastest level drawn, 0..1, for how heavy the arrow is.
    pub strength: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyProfileTick {
    pub altitude: f64,
    pub y: f64,
}

/// The section through a sky, as the drawing needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct SkyProfile {
    /// Bounds of the axis, metres above the mission origin's ground.
    pub floor: f64,
    pub ceiling: f64,
    /// Round number the ticks step by, metres.
    pub step: f64,
    pub ticks: Vec<SkyProfileTick>,
    /// Where the ground under the launch point sits on the page.
    pub ground: f64,
    pub clouds: Vec<SkyProfileBand>,
    pub winds: Vec<SkyProfileWind>,
    /// Fastest wind level drawn, m/s; zero when the air is still.
    pub fastest_wind: f64,
}

/// What the caller wants the axis to reach at least.
#[derive(Debug, Clone, Copy, Default)]
pub struct SkyProfileOptions {
    /// The least height the axis reaches above the ground, metres. A clear sky
    /// with a calm surface wind has nothing in it to set a scale, and an axis
    /// that collapses onto the ground reads as broken rather than as empty.
    pub min_ceiling: Option<f64>,
}

/// A round step for an axis spanning this much air.
///
/// 1, 2 or 5 times a power of ten — the only step sizes whose labels a reader
/// does arithmetic with without thinking about it.
pub fn nice_step(span: f64, target: f64) -> f64 {
    let raw = span.max(1.0) / target.max(1.0);
    let magnitude = 10.0_f64.powf(raw.log10().floor());
    for multiple in [1.0, 2.0, 5.0] {
        if magnitude * multiple >= raw {
            return magnitude * multiple;
        }
    }
    magnitude * 10.0
}

/// The section through a sky.
///
/// The axis covers everything there is to show — every deck, every wind level,
/// and the ground at zero, which is always on it because the whole point of the
/// picture is whether the weather is above the launch point or below it — with
/// a margin of air at each end and its ends snapped out to the tick step.
pub fn build_sky_profile(state: &WeatherState, options: &SkyProfileOptions) -> SkyProfile {
    let layers = &state.layers;
    let winds = &state.wind.layers;

    let mut low: f64 = 0.0;
    let mut high = options.min_ceiling.unwrap_or(800.0).max(MIN_SPAN);
    for layer in layers {
        low = low.min(layer.base_agl);
        high = high.max(layer_top(layer));
    }
    for wind in winds {
        low = low.min(wind.altitude_agl);
        high = high.max(wind.altitude_agl);
    }

    let margin = (high - low).max(MIN_SPAN) * MARGIN;
    let step = nice_step(high - low + 2.0 * margin, TICK_TARGET);
    let floor = ((low - margin) / step).floor() * step;
    let ceiling = ((high + margin) / step).ceil() * step;
    let span = (ceiling - floor).max(1.0);
    let y_for = |altitude: f64| (ceiling - altitude) / span;

    let mut ticks = Vec::new();
    let mut altitude = floor;
    while altitude <= ceiling + step * 0.5 {
        // Floating point walks off a round number over a dozen additions, and
        // the label is what the reader trusts, so it is snapped back each
        // time. JavaScript's `Math.round` halves toward positive infinity,
        // which is what the TypeScript labels do on a below-ground axis.
        let rounded = ((altitude / step) + 0.5).floor() * step;
        ticks.push(SkyProfileTick {
            altitude: rounded,
            y: clamp(y_for(rounded), 0.0, 1.0),
        });
        altitude += step;
    }

    let mut fastest_wind: f64 = 0.0;
    for wind in winds {
        fastest_wind = fastest_wind.max(wind.speed);
    }

    SkyProfile {
        floor,
        ceiling,
        step,
        ticks,
        ground: clamp(y_for(0.0), 0.0, 1.0),
        clouds: layers
            .iter()
            .enumerate()
            .map(|(index, layer)| SkyProfileBand {
                index,
                label: format!("{} {}", layer.amount.label(), layer.cloud_type.label()),
                coverage: layer_coverage(layer),
                base_agl: layer.base_agl,
                top_agl: layer_top(layer),
                top: clamp(y_for(layer_top(layer)), 0.0, 1.0),
                bottom: clamp(y_for(layer.base_agl), 0.0, 1.0),
                layer: *layer,
            })
            .collect(),
        winds: winds
            .iter()
            .enumerate()
            .map(|(index, layer)| SkyProfileWind {
                index,
                altitude_agl: layer.altitude_agl,
                direction_deg: layer.direction_deg,
                speed: layer.speed,
                y: clamp(y_for(layer.altitude_agl), 0.0, 1.0),
                strength: if fastest_wind > 0.0 {
                    clamp(layer.speed / fastest_wind, 0.0, 1.0)
                } else {
                    0.0
                },
                layer: *layer,
            })
            .collect(),
        fastest_wind,
    }
}

/// The oktas band a deck is reported in, as `5-7/8`, for the picture's key.
pub fn oktas_label(layer: &CloudLayer) -> String {
    let (from, to) = layer.amount.info().oktas;
    if from == to {
        format!("{from}/8")
    } else {
        format!("{from}-{to}/8")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::sky::{CloudAmount, CloudType};
    use crate::environment::weather::{normalize_wind_layers, preset_weather, Weather};

    fn state_with_decks() -> WeatherState {
        let mut state = preset_weather(Weather::Cloudy);
        state.layers = vec![
            CloudLayer {
                amount: CloudAmount::Broken,
                cloud_type: CloudType::Stratocumulus,
                base_agl: -600.0,
                depth: 400.0,
            },
            CloudLayer {
                amount: CloudAmount::Few,
                cloud_type: CloudType::Altostratus,
                base_agl: 3200.0,
                depth: 800.0,
            },
        ];
        state.wind.layers = normalize_wind_layers(&[
            WindLayer {
                altitude_agl: 10.0,
                direction_deg: 270.0,
                speed: 4.0,
            },
            WindLayer {
                altitude_agl: 2000.0,
                direction_deg: 300.0,
                speed: 12.0,
            },
        ]);
        state
    }

    #[test]
    fn the_axis_reaches_everything_there_is_to_see() {
        let state = state_with_decks();
        let profile = build_sky_profile(&state, &SkyProfileOptions::default());

        assert!(
            profile.floor <= -600.0,
            "the axis reaches the deck below the launch point"
        );
        assert!(
            profile.ceiling >= 4000.0,
            "and the top of the highest one above it"
        );
        assert!(
            profile.floor < 0.0 && profile.ceiling > 0.0,
            "so the ground is somewhere on it"
        );
        assert!(
            (0.0..=1.0).contains(&profile.ground),
            "and lands on the page"
        );

        let low = &profile.clouds[0];
        let high = &profile.clouds[1];
        assert!(
            low.top < low.bottom,
            "a band's top is above its base on the page"
        );
        assert!(
            high.bottom < low.top,
            "and the higher deck is drawn above the lower one"
        );

        assert!(profile.ticks.len() >= 3, "the axis is labelled");
        for tick in &profile.ticks {
            let off_step = (tick.altitude % profile.step).abs();
            assert!(
                off_step < 1e-6,
                "ticks sit on round numbers: {}",
                tick.altitude
            );
            assert!(
                tick.altitude >= profile.floor - 1e-6 && tick.altitude <= profile.ceiling + 1e-6,
                "all of them on the axis"
            );
        }
        assert!(
            profile.ticks.iter().any(|tick| tick.altitude == 0.0),
            "and one of them is the ground, because the ends are snapped to the step"
        );

        assert_eq!(profile.winds.len(), 2, "both wind levels are placed");
        assert!(
            profile.winds[0].y > profile.winds[1].y,
            "the surface wind below the one aloft"
        );
        assert!(
            (profile.winds[1].strength - 1.0).abs() < 1e-9,
            "and the fastest level sets the scale the arrows are weighted against"
        );
    }

    #[test]
    fn an_empty_sky_still_has_air_in_it() {
        // A clear, calm sky has nothing in it to set a scale, and an axis that
        // collapses onto the ground reads as broken rather than as empty.
        let mut state = state_with_decks();
        state.layers = Vec::new();
        state.wind.layers = normalize_wind_layers(&[WindLayer {
            altitude_agl: 10.0,
            direction_deg: 0.0,
            speed: 0.0,
        }]);
        let empty = build_sky_profile(&state, &SkyProfileOptions::default());

        assert!(empty.clouds.is_empty(), "an empty sky has no bands");
        assert!(empty.ceiling >= 400.0, "but the axis still has air in it");
        assert_eq!(
            empty.winds[0].strength, 0.0,
            "and a calm level is drawn as calm rather than as the fastest there is"
        );
    }

    #[test]
    fn the_step_is_a_round_number_a_reader_does_arithmetic_with() {
        assert_eq!(
            nice_step(1000.0, TICK_TARGET),
            200.0,
            "a kilometre is stepped in two hundreds"
        );
        assert_eq!(
            nice_step(30000.0, TICK_TARGET),
            5000.0,
            "and thirty of them in five thousands"
        );
    }

    #[test]
    fn a_deck_writes_its_oktas_band() {
        let broken = CloudLayer {
            amount: CloudAmount::Broken,
            cloud_type: CloudType::Stratocumulus,
            base_agl: 750.0,
            depth: 700.0,
        };
        assert_eq!(oktas_label(&broken), "5-7/8");
        let overcast = CloudLayer {
            amount: CloudAmount::Overcast,
            ..broken
        };
        assert_eq!(oktas_label(&overcast), "8/8");
    }
}
