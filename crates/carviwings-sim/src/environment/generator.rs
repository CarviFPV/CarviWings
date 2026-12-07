//! Weather the simulator makes up for itself.
//!
//! Ported from `src/sim/environment/generator.ts`.
//!
//! Random weather that is genuinely random is not weather — it is a scattered
//! cirrus deck under a nimbostratus in fog, which happens on no planet. Real
//! skies come from a small number of situations, so this picks one of those
//! first and then fills in the detail inside it: a ridge of high pressure, a
//! warm sector, a front going through, an unstable afternoon, a cold snap, a
//! radiation-fog morning.
//!
//! Everything is drawn from the mission seed, so "random weather" is still the
//! same weather every time that mission is flown — which is what makes it
//! worth putting in a logbook. The draws happen in the same order the
//! TypeScript makes them, so a seed lands on the same day in both
//! implementations.

use crate::environment::sky::{normalize_layers, CloudAmount, CloudLayer, CloudType};
use crate::environment::weather::{
    nearest_preset, normalize_wind_layers, PrecipitationKind, PrecipitationState, WeatherSource,
    WeatherState, WindLayer, WindSpec, NO_PRECIPITATION, UNLIMITED_VISIBILITY,
    WIND_REFERENCE_HEIGHT,
};
use crate::math::rng::Rng;
use crate::math::scalar::clamp;

/// The situations a generated day can be in, and how often each comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Situation {
    Ridge,
    WarmSector,
    Frontal,
    Unstable,
    Storms,
    Cold,
    Fog,
}

impl Situation {
    /// Every situation, in the order the weights are listed in.
    pub const ALL: [Situation; 7] = [
        Situation::Ridge,
        Situation::WarmSector,
        Situation::Frontal,
        Situation::Unstable,
        Situation::Storms,
        Situation::Cold,
        Situation::Fog,
    ];

    /// The label storage carries — the TypeScript's own camelCase keys.
    pub const fn label(self) -> &'static str {
        match self {
            Situation::Ridge => "ridge",
            Situation::WarmSector => "warmSector",
            Situation::Frontal => "frontal",
            Situation::Unstable => "unstable",
            Situation::Storms => "storms",
            Situation::Cold => "cold",
            Situation::Fog => "fog",
        }
    }

    /// The situation a stored label names, or [`None`] for anything else.
    pub fn from_label(label: &str) -> Option<Self> {
        Situation::ALL
            .into_iter()
            .find(|situation| situation.label().eq_ignore_ascii_case(label))
    }

    /// Relative likelihood of the situation. Fine weather is the common case.
    const fn weight(self) -> f64 {
        match self {
            Situation::Ridge => 5.0,
            Situation::WarmSector => 3.0,
            Situation::Frontal => 3.0,
            Situation::Unstable => 3.0,
            Situation::Storms => 2.0,
            Situation::Cold => 1.5,
            Situation::Fog => 1.0,
        }
    }
}

fn pick_situation(rng: &mut Rng) -> Situation {
    let total: f64 = Situation::ALL
        .iter()
        .map(|situation| situation.weight())
        .sum();
    let mut roll = rng.next().unwrap_or(0.0) * total;
    for situation in Situation::ALL {
        roll -= situation.weight();
        if roll <= 0.0 {
            return situation;
        }
    }
    Situation::Ridge
}

/// What the caller wants the generated day to be.
#[derive(Debug, Clone, Copy, Default)]
pub struct GenerateWeatherOptions {
    /// Roughly how far from the equator the mission is, degrees. Only used to
    /// bias the temperature, so a generated day in Iceland is not a generated
    /// day in Andalusia.
    pub latitude: Option<f64>,
    /// Forced situation, for tests and for a "give me a storm" button.
    pub situation: Option<Situation>,
}

/// A plausible day, drawn from a seed.
///
/// The result is a normal [`WeatherState`] in every respect: it can be edited,
/// written out as a METAR, and flown exactly like a preset or a real report.
pub fn generate_weather(seed: &str, options: &GenerateWeatherOptions) -> WeatherState {
    let mut rng = Rng::from_seed(&format!("{seed}:weather"));
    let situation = match options.situation {
        Some(situation) => situation,
        None => pick_situation(&mut rng),
    };
    let latitude = options.latitude.unwrap_or(47.0).abs();

    // Warmer near the equator, colder near the poles, with a few degrees of
    // day-to-day scatter on top.
    let seasonal = 27.0 - latitude * 0.42 + rng.range(-6.0, 6.0);

    let built = build_situation(situation, &mut rng, seasonal);
    let layers = normalize_layers(&built.layers);

    WeatherState {
        source: WeatherSource::Random,
        preset: nearest_preset(
            &layers,
            built.visibility_m,
            &built.precipitation,
            built.thunderstorm,
        ),
        label: built.label,
        description: built.description,
        layers,
        visibility_m: built.visibility_m,
        precipitation: built.precipitation,
        thunderstorm: built.thunderstorm,
        wind: built.wind,
        temperature_c: built.temperature_c,
        dew_point_c: built.dew_point_c,
        pressure_hpa: built.pressure_hpa,
        station: None,
        metar: None,
    }
}

/// One situation, filled in with the seed's detail.
#[derive(Debug, Clone)]
struct BuiltWeather {
    label: String,
    description: String,
    layers: Vec<CloudLayer>,
    visibility_m: f64,
    precipitation: PrecipitationState,
    thunderstorm: bool,
    wind: WindSpec,
    temperature_c: f64,
    dew_point_c: f64,
    pressure_hpa: f64,
}

fn build_situation(situation: Situation, rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    match situation {
        Situation::Ridge => ridge(rng, seasonal),
        Situation::WarmSector => warm_sector(rng, seasonal),
        Situation::Frontal => frontal(rng, seasonal),
        Situation::Unstable => unstable(rng, seasonal),
        Situation::Storms => storms(rng, seasonal),
        Situation::Cold => cold(rng, seasonal),
        Situation::Fog => fog(rng, seasonal),
    }
}

fn ridge(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = seasonal + rng.range(1.0, 5.0);
    let mut layers: Vec<CloudLayer> = Vec::new();
    if rng.next().unwrap_or(0.0) < 0.7 {
        let base = rng.range(1100.0, 2000.0);
        layers.push(layer(rng, CloudType::Cumulus, CloudAmount::Few, base, None));
    }
    if rng.next().unwrap_or(0.0) < 0.35 {
        let base = rng.range(7500.0, 10500.0);
        layers.push(layer(rng, CloudType::Cirrus, CloudAmount::Few, base, None));
    }
    BuiltWeather {
        label: "High pressure".to_string(),
        description: "A ridge sitting over the area. Light winds and a long view.".to_string(),
        layers,
        visibility_m: if rng.next().unwrap_or(0.0) < 0.7 {
            UNLIMITED_VISIBILITY
        } else {
            rng.range(8000.0, 13000.0)
        },
        precipitation: NO_PRECIPITATION,
        thunderstorm: false,
        wind: wind(rng, (1.0, 4.0), 0.2, 0.25, 1.5),
        temperature_c: temperature,
        dew_point_c: temperature - rng.range(8.0, 16.0),
        pressure_hpa: rng.range(1020.0, 1033.0),
    }
}
fn warm_sector(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = seasonal + rng.range(-1.0, 3.0);
    let amount = if rng.next().unwrap_or(0.0) < 0.6 {
        CloudAmount::Broken
    } else {
        CloudAmount::Overcast
    };
    let base = rng.range(500.0, 1100.0);
    let mut layers = vec![layer(rng, CloudType::Stratocumulus, amount, base, None)];
    if rng.next().unwrap_or(0.0) < 0.5 {
        let alto_base = rng.range(3000.0, 4500.0);
        layers.push(layer(
            rng,
            CloudType::Altostratus,
            CloudAmount::Broken,
            alto_base,
            None,
        ));
    }
    let visibility_m = rng.range(5000.0, 11000.0);
    let precipitation = if rng.next().unwrap_or(0.0) < 0.4 {
        PrecipitationState {
            kind: PrecipitationKind::Rain,
            intensity: rng.range(0.2, 0.4),
            showers: false,
        }
    } else {
        NO_PRECIPITATION
    };
    BuiltWeather {
        label: "Warm sector".to_string(),
        description: "A low deck of stratocumulus filling in, and a damp, hazy view.".to_string(),
        layers,
        visibility_m,
        precipitation,
        thunderstorm: false,
        wind: wind(rng, (4.0, 9.0), 0.35, 0.35, 1.8),
        temperature_c: temperature,
        dew_point_c: temperature - rng.range(1.0, 3.0),
        pressure_hpa: rng.range(1005.0, 1015.0),
    }
}

fn frontal(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = seasonal - rng.range(1.0, 5.0);
    let heavy = rng.next().unwrap_or(0.0) < 0.45;
    let nimbo_base = rng.range(300.0, 700.0);
    let nimbo_depth = rng.range(1800.0, 3200.0);
    let mut layers = vec![layer(
        rng,
        CloudType::Nimbostratus,
        CloudAmount::Overcast,
        nimbo_base,
        Some(nimbo_depth),
    )];
    if rng.next().unwrap_or(0.0) < 0.4 {
        let cirrus_base = rng.range(7000.0, 9500.0);
        layers.push(layer(
            rng,
            CloudType::Cirrus,
            CloudAmount::Broken,
            cirrus_base,
            None,
        ));
    }
    let visibility_m = rng.range(1800.0, 5000.0);
    let intensity = if heavy {
        rng.range(0.7, 0.95)
    } else {
        rng.range(0.4, 0.7)
    };
    BuiltWeather {
        label: "Front going through".to_string(),
        description: "An overcast rain deck with the wind up and the visibility down.".to_string(),
        layers,
        visibility_m,
        precipitation: PrecipitationState {
            kind: if temperature <= 1.0 {
                PrecipitationKind::Snow
            } else {
                PrecipitationKind::Rain
            },
            intensity,
            showers: false,
        },
        thunderstorm: false,
        wind: wind(rng, (8.0, 14.0), 0.65, 0.5, 2.0),
        temperature_c: temperature,
        dew_point_c: temperature - rng.range(0.0, 2.0),
        pressure_hpa: rng.range(985.0, 1002.0),
    }
}

fn unstable(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = seasonal + rng.range(-1.0, 3.0);
    let towering = rng.next().unwrap_or(0.0) < 0.5;
    let amount = if rng.next().unwrap_or(0.0) < 0.5 {
        CloudAmount::Scattered
    } else {
        CloudAmount::Broken
    };
    let base = rng.range(900.0, 1700.0);
    let mut layers = vec![layer(
        rng,
        if towering {
            CloudType::Towering
        } else {
            CloudType::Cumulus
        },
        amount,
        base,
        None,
    )];
    if rng.next().unwrap_or(0.0) < 0.4 {
        let cirrus_base = rng.range(7000.0, 10000.0);
        layers.push(layer(
            rng,
            CloudType::Cirrus,
            CloudAmount::Few,
            cirrus_base,
            None,
        ));
    }
    let visibility_m = rng.range(9000.0, UNLIMITED_VISIBILITY);
    let precipitation = if towering {
        PrecipitationState {
            kind: PrecipitationKind::Rain,
            intensity: rng.range(0.3, 0.6),
            showers: true,
        }
    } else {
        NO_PRECIPITATION
    };
    BuiltWeather {
        label: "Unstable airmass".to_string(),
        description: "Cumulus going up all afternoon, showers under the bigger ones.".to_string(),
        layers,
        visibility_m,
        precipitation,
        thunderstorm: false,
        wind: wind(rng, (3.0, 8.0), 0.6, 0.55, 1.9),
        temperature_c: temperature,
        dew_point_c: temperature - rng.range(4.0, 9.0),
        pressure_hpa: rng.range(1008.0, 1018.0),
    }
}

fn storms(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = seasonal + rng.range(0.0, 5.0);
    let sc_base = rng.range(600.0, 1000.0);
    let sc_depth = rng.range(400.0, 700.0);
    let cb_amount = if rng.next().unwrap_or(0.0) < 0.5 {
        CloudAmount::Scattered
    } else {
        CloudAmount::Broken
    };
    let cb_base = rng.range(800.0, 1400.0);
    let cb_depth = rng.range(6000.0, 9500.0);
    BuiltWeather {
        label: "Thunderstorms".to_string(),
        description: "Cells building over the area. Heavy showers and lightning.".to_string(),
        layers: vec![
            layer(
                rng,
                CloudType::Stratocumulus,
                CloudAmount::Broken,
                sc_base,
                Some(sc_depth),
            ),
            layer(
                rng,
                CloudType::Cumulonimbus,
                cb_amount,
                cb_base,
                Some(cb_depth),
            ),
        ],
        visibility_m: rng.range(3000.0, 7000.0),
        precipitation: PrecipitationState {
            kind: PrecipitationKind::Rain,
            intensity: rng.range(0.65, 1.0),
            showers: true,
        },
        thunderstorm: true,
        wind: wind(rng, (5.0, 12.0), 0.9, 0.75, 2.4),
        temperature_c: temperature,
        dew_point_c: temperature - rng.range(1.0, 4.0),
        pressure_hpa: rng.range(1000.0, 1010.0),
    }
}

fn cold(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = (seasonal - rng.range(10.0, 20.0)).min(-0.5);
    let snowing = rng.next().unwrap_or(0.0) < 0.7;
    let base = rng.range(350.0, 900.0);
    BuiltWeather {
        label: "Cold and grey".to_string(),
        description: if snowing {
            "A cold overcast with snow coming out of it and flat, shadowless light."
        } else {
            "A cold, dry overcast with the light gone flat."
        }
        .to_string(),
        layers: vec![layer(
            rng,
            if snowing {
                CloudType::Nimbostratus
            } else {
                CloudType::Stratocumulus
            },
            CloudAmount::Overcast,
            base,
            None,
        )],
        visibility_m: if snowing {
            rng.range(1200.0, 3500.0)
        } else {
            rng.range(6000.0, 12000.0)
        },
        precipitation: if snowing {
            PrecipitationState {
                kind: PrecipitationKind::Snow,
                intensity: rng.range(0.4, 0.85),
                showers: false,
            }
        } else {
            NO_PRECIPITATION
        },
        thunderstorm: false,
        wind: wind(rng, (3.0, 9.0), 0.4, 0.35, 1.9),
        temperature_c: temperature,
        dew_point_c: temperature - rng.range(0.5, 3.0),
        pressure_hpa: rng.range(1002.0, 1020.0),
    }
}

fn fog(rng: &mut Rng, seasonal: f64) -> BuiltWeather {
    let temperature = seasonal - rng.range(6.0, 12.0);
    let base = rng.range(30.0, 120.0);
    let depth = rng.range(250.0, 600.0);
    BuiltWeather {
        label: "Radiation fog".to_string(),
        description: "Fog in the valley under a clear sky. It will burn off. Later.".to_string(),
        layers: vec![layer(
            rng,
            CloudType::Stratus,
            CloudAmount::Scattered,
            base,
            Some(depth),
        )],
        visibility_m: rng.range(250.0, 1400.0),
        precipitation: NO_PRECIPITATION,
        thunderstorm: false,
        wind: wind(rng, (0.0, 2.5), 0.1, 0.1, 2.2),
        temperature_c: temperature,
        dew_point_c: temperature,
        pressure_hpa: rng.range(1018.0, 1032.0),
    }
}

fn layer(
    rng: &mut Rng,
    cloud_type: CloudType,
    amount: CloudAmount,
    base_agl: f64,
    depth: Option<f64>,
) -> CloudLayer {
    CloudLayer {
        amount,
        cloud_type,
        base_agl,
        depth: depth.unwrap_or_else(|| cloud_type.info().default_depth * rng.range(0.7, 1.3)),
    }
}

/// A wind profile with shear in it.
///
/// The surface wind is what is quoted; above it the air is faster and veered to
/// the right, which is the sense the northern-hemisphere boundary layer
/// actually turns as friction lets go.
fn wind(
    rng: &mut Rng,
    surface_speed_range: (f64, f64),
    gustiness: f64,
    variation: f64,
    shear: f64,
) -> WindSpec {
    // Drawn first, exactly where the TypeScript draws it at the call site —
    // the order the seed's stream runs in is the whole of the reproducibility.
    let surface_speed = rng.range(surface_speed_range.0, surface_speed_range.1);
    let direction = rng.range(0.0, 360.0);
    let mid_altitude = rng.range(900.0, 1500.0);
    let mid_veer = rng.range(10.0, 40.0);
    let mid_boost = rng.range(0.5, 3.0);
    let high_altitude = rng.range(3000.0, 5000.0);
    let high_veer = rng.range(25.0, 70.0);
    let high_boost = rng.range(3.0, 9.0);
    let layers = normalize_wind_layers(&[
        WindLayer {
            altitude_agl: WIND_REFERENCE_HEIGHT,
            direction_deg: direction,
            speed: surface_speed,
        },
        WindLayer {
            altitude_agl: mid_altitude,
            direction_deg: (direction + mid_veer) % 360.0,
            speed: surface_speed * shear + mid_boost,
        },
        WindLayer {
            altitude_agl: high_altitude,
            direction_deg: (direction + high_veer) % 360.0,
            speed: surface_speed * shear * 1.35 + high_boost,
        },
    ]);
    WindSpec {
        layers,
        gustiness: clamp(gustiness + rng.range(-0.08, 0.08), 0.0, 1.0),
        variation: clamp(variation + rng.range(-0.08, 0.08), 0.0, 1.0),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::weather::{resolve_weather_profile, surface_wind, Weather};

    fn options(situation: Situation) -> GenerateWeatherOptions {
        GenerateWeatherOptions {
            latitude: None,
            situation: Some(situation),
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_day() {
        let opts = GenerateWeatherOptions {
            latitude: Some(47.0),
            situation: None,
        };
        let first = generate_weather("ALPHA", &opts);
        let again = generate_weather("ALPHA", &opts);
        assert_eq!(first, again, "the same seed gives the same day");
        let bravo = generate_weather("BRAVO", &opts);
        assert_ne!(bravo, first, "and a different seed does not");
    }

    #[test]
    fn every_situation_makes_a_sky_that_is_weather() {
        for situation in Situation::ALL {
            let state =
                generate_weather(&format!("SEED-{}", situation.label()), &options(situation));
            let profile = resolve_weather_profile(&state);
            assert!(
                (100.0..=UNLIMITED_VISIBILITY).contains(&state.visibility_m),
                "{}: visibility is a real visibility",
                situation.label()
            );
            assert!(
                state.layers.len() <= 3,
                "{}: never more decks than can be drawn",
                situation.label()
            );
            assert!(
                state.dew_point_c <= state.temperature_c + 1e-6,
                "{}: the dew point is never above the temperature",
                situation.label()
            );
            assert!(
                surface_wind(&state.wind).speed <= 80.0,
                "{}: the wind is flyable",
                situation.label()
            );
            assert!(
                profile
                    .layers
                    .iter()
                    .all(|deck| deck.top_agl > deck.base_agl),
                "{}: every deck has depth",
                situation.label()
            );
            assert_eq!(
                state.source,
                WeatherSource::Random,
                "{}: it is filed as generated",
                situation.label()
            );
        }
    }
    #[test]
    fn the_named_situations_are_themselves() {
        let storms = generate_weather("SEED-storms", &options(Situation::Storms));
        assert!(storms.thunderstorm, "the storm situation thunders");
        assert!(
            resolve_weather_profile(&storms).cloud_top_agl > 5000.0,
            "and puts a cell up where a cell goes"
        );

        let fog = generate_weather("SEED-fog", &options(Situation::Fog));
        assert!(fog.visibility_m < 1500.0, "a fog morning is a fog morning");
        assert_eq!(
            nearest_preset(
                &fog.layers,
                fog.visibility_m,
                &fog.precipitation,
                fog.thunderstorm
            ),
            Weather::Fog,
            "and is filed as one"
        );
    }

    #[test]
    fn a_colder_place_gets_colder_weather() {
        let mut arctic = 0.0;
        let mut tropics = 0.0;
        for i in 0..40 {
            arctic += generate_weather(
                &format!("DAY-{i}"),
                &GenerateWeatherOptions {
                    latitude: Some(78.0),
                    situation: None,
                },
            )
            .temperature_c;
            tropics += generate_weather(
                &format!("DAY-{i}"),
                &GenerateWeatherOptions {
                    latitude: Some(5.0),
                    situation: None,
                },
            )
            .temperature_c;
        }
        assert!(
            arctic < tropics,
            "a generated day near the pole is colder than one at the equator"
        );
    }

    #[test]
    fn a_forced_situation_consumes_no_draw_on_the_choice() {
        // Forcing a situation skips the weighted pick, so the seed's stream
        // goes straight into the situation's own detail — the same seed with
        // the same forced situation is the same day.
        let forced = generate_weather("ALPHA", &options(Situation::Fog));
        let again = generate_weather("ALPHA", &options(Situation::Fog));
        assert_eq!(forced, again, "a forced situation is reproducible");
        assert_eq!(forced.preset, Weather::Fog, "and it is a fog morning");
    }

    #[test]
    fn parity_with_the_typescript_original() {
        // Values produced by running `src/sim/environment/generator.ts` under
        // Node for these seeds (`scripts/dump-generated-weather.mjs`). The
        // draws happen in the same order in both, so a seed lands on the same
        // day in both — every number below is a bit-identical assertion.
        let alpha = generate_weather(
            "ALPHA",
            &GenerateWeatherOptions {
                latitude: Some(47.0),
                situation: None,
            },
        );
        assert_eq!(alpha.preset, Weather::Cloudy);
        assert_eq!(alpha.label, "Warm sector");
        assert_eq!(alpha.visibility_m, 10208.678256720304);
        assert_eq!(alpha.temperature_c, 3.0792809820175187);
        assert_eq!(alpha.dew_point_c, 1.7206639887206272);
        assert_eq!(alpha.pressure_hpa, 1012.3420874215662);
        assert_eq!(
            alpha.layers,
            vec![
                CloudLayer {
                    amount: CloudAmount::Broken,
                    cloud_type: CloudType::Stratocumulus,
                    base_agl: 539.682603860274,
                    depth: 654.5700111240149,
                },
                CloudLayer {
                    amount: CloudAmount::Broken,
                    cloud_type: CloudType::Altostratus,
                    base_agl: 3836.9510663906112,
                    depth: 1125.59571666643,
                },
            ]
        );
        assert_eq!(
            alpha.wind.layers,
            vec![
                WindLayer {
                    altitude_agl: 10.0,
                    direction_deg: 217.90961215272546,
                    speed: 7.249325522920117
                },
                WindLayer {
                    altitude_agl: 945.7360322121531,
                    direction_deg: 250.5354191409424,
                    speed: 14.766693325527013
                },
                WindLayer {
                    altitude_agl: 3902.265126351267,
                    direction_deg: 252.8770762460772,
                    speed: 21.998764981229325
                },
            ]
        );
        assert_eq!(alpha.wind.gustiness, 0.3631230962276458);
        assert_eq!(alpha.wind.variation, 0.30663427665829657);

        let fog = generate_weather("SEED-fog", &options(Situation::Fog));
        assert_eq!(fog.visibility_m, 1128.180842520669);
        assert_eq!(fog.temperature_c, 5.318101088739933);
        assert_eq!(fog.dew_point_c, 5.318101088739933);
        assert_eq!(fog.pressure_hpa, 1018.771917283535);
        assert_eq!(
            fog.layers,
            vec![CloudLayer {
                amount: CloudAmount::Scattered,
                cloud_type: CloudType::Stratus,
                base_agl: 116.86832877807319,
                depth: 450.93647729372606,
            }]
        );
        assert_eq!(
            fog.wind.layers,
            vec![
                WindLayer {
                    altitude_agl: 10.0,
                    direction_deg: 104.11981847137213,
                    speed: 1.5667764306999743
                },
                WindLayer {
                    altitude_agl: 904.0441246703267,
                    direction_deg: 115.93570267548785,
                    speed: 4.45928280800581
                },
                WindLayer {
                    altitude_agl: 3497.8853380307555,
                    direction_deg: 141.71597539098002,
                    speed: 10.504137657140383
                },
            ]
        );
        assert_eq!(fog.wind.gustiness, 0.17076406300067903);
        assert_eq!(fog.wind.variation, 0.032765588574111465);
    }
}
