//! The weather, as a single piece of data.
//!
//! Ported from `src/sim/environment/weather.ts`.
//!
//! A [`WeatherState`] is everything an observer would write down: the cloud
//! decks and what genus they are, how far you can see, what is falling out of
//! the sky, whether it is thundering, and what the wind is doing at each
//! height. It is the one thing the pilot edits, whether they picked a preset,
//! typed a METAR, pulled the real weather off the nearest aerodrome, or asked
//! for a random day.
//!
//! A [`WeatherProfile`] is the other half: the same weather already worked out
//! into the numbers the scene and the simulation want — a fog density, an
//! exposure, a sight range, a set of decks in metres. Nothing downstream reads
//! a state directly; everything reads a resolved profile, so there is exactly
//! one place where "9 km visibility in light rain" turns into a fog density.
//!
//! The historic presets are written in the same vocabulary as everything else
//! and resolved through the same function, so a preset is not a special case —
//! it is a `WeatherState` someone already filled in.

use crate::environment::sky::{
    ceiling_agl, has_thunder_cloud, highest_cloud_top, layer_coverage, layer_top, normalize_layers,
    precipitation_intensity, primary_layer, sky_coverage, CloudAmount, CloudLayer, CloudType,
};
use crate::math::scalar::{clamp, lerp};

/// The kind of day, in the one word the logbook uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weather {
    Clear,
    Cloudy,
    Rain,
    Storm,
    Snow,
    Fog,
}

impl Weather {
    /// Every kind, in the order the vocabulary lists them.
    pub const ALL: [Weather; 6] = [
        Weather::Clear,
        Weather::Cloudy,
        Weather::Rain,
        Weather::Storm,
        Weather::Snow,
        Weather::Fog,
    ];

    /// The label storage carries.
    pub const fn label(self) -> &'static str {
        match self {
            Weather::Clear => "CLEAR",
            Weather::Cloudy => "CLOUDY",
            Weather::Rain => "RAIN",
            Weather::Storm => "STORM",
            Weather::Snow => "SNOW",
            Weather::Fog => "FOG",
        }
    }

    /// The kind a stored label names, or [`None`] for anything else.
    pub fn from_label(label: &str) -> Option<Self> {
        Weather::ALL
            .into_iter()
            .find(|weather| weather.label().eq_ignore_ascii_case(label))
    }
}

/// Where the weather being flown in came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WeatherSource {
    /// One of the built-in presets, optionally with the cover slider moved.
    Preset,
    /// Layers, visibility and wind the pilot built by hand.
    Custom,
    /// Decoded from a report the pilot typed in.
    Metar,
    /// Decoded from the nearest real aerodrome report.
    Live,
    /// Generated from the mission seed.
    Random,
}

impl WeatherSource {
    pub const ALL: [WeatherSource; 5] = [
        WeatherSource::Preset,
        WeatherSource::Custom,
        WeatherSource::Metar,
        WeatherSource::Live,
        WeatherSource::Random,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            WeatherSource::Preset => "PRESET",
            WeatherSource::Custom => "CUSTOM",
            WeatherSource::Metar => "METAR",
            WeatherSource::Live => "LIVE",
            WeatherSource::Random => "RANDOM",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        WeatherSource::ALL
            .into_iter()
            .find(|source| source.label().eq_ignore_ascii_case(label))
    }
}

/// The ways the pilot can say what the weather is, in the order they are
/// offered.
///
/// [`WeatherSource::Preset`] is deliberately not one of them. The presets are
/// still the vocabulary the whole model is written in, and every sky is still
/// filed under the one it most resembles — but a day is described by building
/// it, reading a report or drawing one, not by picking a word out of a list of
/// six.
pub const WEATHER_SOURCE_CHOICES: &[WeatherSource] = &[
    WeatherSource::Live,
    WeatherSource::Metar,
    WeatherSource::Custom,
    WeatherSource::Random,
];

/// Whether a source is one the pilot can pick, rather than only end up with.
pub fn is_weather_source_choice(value: &str) -> bool {
    WEATHER_SOURCE_CHOICES
        .iter()
        .any(|choice| choice.label().eq_ignore_ascii_case(value))
}

/// What is falling out of the sky.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PrecipitationKind {
    #[default]
    None,
    Rain,
    Snow,
}

impl PrecipitationKind {
    pub const ALL: [PrecipitationKind; 3] = [
        PrecipitationKind::None,
        PrecipitationKind::Rain,
        PrecipitationKind::Snow,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            PrecipitationKind::None => "NONE",
            PrecipitationKind::Rain => "RAIN",
            PrecipitationKind::Snow => "SNOW",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        PrecipitationKind::ALL
            .into_iter()
            .find(|kind| kind.label().eq_ignore_ascii_case(label))
    }
}

/// What is falling, and how hard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrecipitationState {
    pub kind: PrecipitationKind,
    /// 0..1. Zero with a kind set means it has stopped.
    pub intensity: f64,
    /// True for showers — heavier, briefer, and out of convective cloud.
    pub showers: bool,
}

pub const NO_PRECIPITATION: PrecipitationState = PrecipitationState {
    kind: PrecipitationKind::None,
    intensity: 0.0,
    showers: false,
};

/// The wind at one height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindLayer {
    /// Height above the mission origin's ground, metres.
    pub altitude_agl: f64,
    /// Direction the wind blows *from*, compass degrees.
    pub direction_deg: f64,
    /// Mean speed, m/s.
    pub speed: f64,
}

/// The wind through the whole depth of the flight.
///
/// At least one layer, quoted at the surface reference height; more of them
/// describe shear, which is the thing that makes flying a ridge in a real
/// airmass different from flying it in a uniform one.
#[derive(Debug, Clone, PartialEq)]
pub struct WindSpec {
    pub layers: Vec<WindLayer>,
    /// 0..1 how hard it gusts — variation in *speed*.
    pub gustiness: f64,
    /// 0..1 how much it wanders — variation in *direction*.
    pub variation: f64,
}

/// The surface reference height a wind is quoted at, metres.
pub const WIND_REFERENCE_HEIGHT: f64 = 10.0;

/// How many wind layers a sky may carry.
pub const MAX_WIND_LAYERS: usize = 4;

/// The wind quoted at the surface, which is the one a report leads with.
pub fn surface_wind(spec: &WindSpec) -> WindLayer {
    spec.layers.first().copied().unwrap_or(WindLayer {
        altitude_agl: WIND_REFERENCE_HEIGHT,
        direction_deg: 270.0,
        speed: 0.0,
    })
}

/// Wind layers sorted low to high, clamped, and no more than the limit.
pub fn normalize_wind_layers(layers: &[WindLayer]) -> Vec<WindLayer> {
    let mut cleaned: Vec<WindLayer> = layers
        .iter()
        .map(|layer| WindLayer {
            altitude_agl: clamp(layer.altitude_agl, 0.0, 15000.0),
            direction_deg: layer.direction_deg.rem_euclid(360.0),
            speed: clamp(layer.speed, 0.0, 80.0),
        })
        .collect();
    cleaned.sort_by(|a, b| {
        a.altitude_agl
            .partial_cmp(&b.altitude_agl)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    cleaned.truncate(MAX_WIND_LAYERS);
    if cleaned.is_empty() {
        cleaned.push(WindLayer {
            altitude_agl: WIND_REFERENCE_HEIGHT,
            direction_deg: 270.0,
            speed: 0.0,
        });
    }
    cleaned
}
/// Everything an observer would write down about the day.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherState {
    pub source: WeatherSource,
    /// The preset this is, or the one it most resembles. Drives the logbook.
    pub preset: Weather,
    pub label: String,
    pub description: String,
    pub layers: Vec<CloudLayer>,
    /// Horizontal visibility at the surface, metres.
    pub visibility_m: f64,
    pub precipitation: PrecipitationState,
    /// True when thunder is reported, whether or not a CB was named.
    pub thunderstorm: bool,
    pub wind: WindSpec,
    pub temperature_c: f64,
    pub dew_point_c: f64,
    pub pressure_hpa: f64,
    /// The station the report came from, when it came from one.
    pub station: Option<String>,
    /// The raw report, when there was one.
    pub metar: Option<String>,
}

/// A cloud deck worked out into the metres and fractions a renderer wants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedCloudLayer {
    pub cloud_type: crate::environment::sky::CloudType,
    /// Bounds above the mission origin's ground, metres.
    pub base_agl: f64,
    pub top_agl: f64,
    /// How much of the sky this deck fills, 0..1.
    pub coverage: f64,
    /// How solid the cloud is, 0..1.
    pub density: f64,
    /// How much it towers rather than spreads, 0..1.
    pub convection: f64,
}

/// The weather worked out into scene and gameplay numbers.
///
/// Everything here is derived — there are no per-preset magic values left — so
/// a sky assembled by hand, decoded from a report or generated from a seed is
/// lit, fogged and flown exactly like a preset with the same numbers in it.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherProfile {
    pub id: Weather,
    pub label: String,
    pub description: String,

    // --- Gameplay -------------------------------------------------------------
    /// Range at which a contact becomes effectively invisible, metres.
    pub sight_range: f64,
    /// Reported horizontal visibility, metres.
    pub visibility_m: f64,

    // --- Atmosphere -----------------------------------------------------------
    /// How fast the air takes the contrast out of what is behind it, per metre.
    pub fog_extinction: f64,
    /// The same inside a deck, where the cloud sets the thickness of the air.
    pub in_cloud_extinction: f64,
    /// Scene exposure multiplier, 1 = full sun.
    pub brightness: f64,
    /// Colour saturation multiplier.
    pub saturation: f64,

    // --- Clouds ---------------------------------------------------------------
    /// Every deck, lowest first. Empty for a clear sky.
    pub layers: Vec<ResolvedCloudLayer>,
    /// 0..1 total sky coverage.
    pub cloud_coverage: f64,
    /// Base of the deck that matters most, above the origin terrain, metres.
    pub cloud_base_agl: f64,
    /// Depth of that same deck, metres.
    pub cloud_depth: f64,
    /// Top of the highest cloud there is; nothing falls from above it.
    pub cloud_top_agl: f64,
    /// Base of the lowest broken-or-worse deck; infinite when there is none.
    pub ceiling_agl: f64,

    // --- Precipitation --------------------------------------------------------
    pub precipitation: PrecipitationState,
    /// 0..1 liquid precipitation; drives the rain post-process.
    pub rain: f64,
    /// 0..1 frozen precipitation; the same pass, drawn as flakes.
    pub snow: f64,

    // --- Thunderstorms --------------------------------------------------------
    pub thunderstorm: bool,

    // --- Wind -----------------------------------------------------------------
    pub wind: WindSpec,
    /// Mean wind speed at the reference height, m/s.
    pub wind_speed: f64,
    /// 0..1 how much the wind gusts.
    pub gustiness: f64,
    /// 0..1 how much the wind wanders in direction.
    pub variation: f64,
}

/// Visibility at or above this is "ten kilometres or more" — a CAVOK day.
pub const UNLIMITED_VISIBILITY: f64 = 15000.0;

/// How far a contact can be held, from how far the ground observer can see.
///
/// Reported visibility is measured against dark objects on the ground in the
/// worst direction; an aircraft against sky, from an aircraft, is picked up
/// appreciably further out than that, which is what the factor is for.
fn sight_range_for(visibility_m: f64) -> f64 {
    clamp(visibility_m * 1.35, 250.0, 26000.0)
}

/// How much contrast the air has taken by the time it is at the visibility.
///
/// Meteorological visibility is the distance at which a dark object against
/// the horizon is down to a few per cent of its contrast — Koschmieder's
/// relation, with 3.9 for the 2% a trained observer is asked for. A simulator
/// wants the ridge *gone* at that distance rather than technically still
/// resolvable, so the slightly softer 3 is used: 95% of the contrast, and no
/// ridge.
const CONTRAST_AT_VISIBILITY: f64 = 3.0;

/// How thick the air is, from how far you can see through it.
///
/// The reciprocal of the visibility, and nothing else: extinction is what a
/// visibility *is*. The renderer inverts its own fog curve against this, so the
/// distance the weather names is the distance the world ends at.
pub fn fog_extinction_for(visibility_m: f64) -> f64 {
    CONTRAST_AT_VISIBILITY / visibility_m.max(1.0)
}

/// The visibility an extinction implies. The inverse of
/// [`fog_extinction_for`].
pub fn visibility_for_extinction(extinction: f64) -> f64 {
    CONTRAST_AT_VISIBILITY / extinction.max(1e-9)
}

/// How far you can see inside the thinnest cloud there is, and the thickest.
const IN_CLOUD_VISIBILITY: (f64, f64) = (140.0, 25.0);

/// How much of the light is a whiteout rather than merely a grey day, 0..1.
pub fn fogginess(visibility_m: f64) -> f64 {
    clamp(1.0 - visibility_m / 2000.0, 0.0, 1.0)
}

fn resolve_layer(layer: &CloudLayer) -> ResolvedCloudLayer {
    let info = layer.cloud_type.info();
    ResolvedCloudLayer {
        cloud_type: layer.cloud_type,
        base_agl: layer.base_agl,
        top_agl: layer_top(layer),
        coverage: layer_coverage(layer),
        density: info.density,
        convection: info.convection,
    }
}

/// What is actually falling, and how hard.
///
/// A report that names the precipitation is believed outright. Otherwise the
/// cloud decides: a deck of nimbostratus rains and a field of fair-weather
/// cumulus does not, and whether it comes down as rain or snow is a question
/// about the temperature rather than about the cloud.
fn resolve_precipitation(state: &WeatherState, layers: &[CloudLayer]) -> PrecipitationState {
    if state.precipitation.kind != PrecipitationKind::None {
        return PrecipitationState {
            kind: state.precipitation.kind,
            intensity: clamp(state.precipitation.intensity, 0.0, 1.0),
            showers: state.precipitation.showers,
        };
    }
    let intensity = precipitation_intensity(layers);
    if intensity <= 0.01 {
        return NO_PRECIPITATION;
    }
    PrecipitationState {
        kind: if state.temperature_c <= 1.0 {
            PrecipitationKind::Snow
        } else {
            PrecipitationKind::Rain
        },
        intensity,
        showers: layers.iter().any(|layer| {
            let info = layer.cloud_type.info();
            info.showery && info.precipitation > 0.0
        }),
    }
}

/// The weather worked out into scene and gameplay numbers.
pub fn resolve_weather_profile(state: &WeatherState) -> WeatherProfile {
    let layers = normalize_layers(&state.layers);
    let coverage = sky_coverage(&layers);
    let primary = primary_layer(&layers);
    let precipitation = resolve_precipitation(state, &layers);
    let wet = precipitation.intensity;
    let visibility = clamp(state.visibility_m, 50.0, 60000.0);
    let murk = fogginess(visibility);
    let shaped_cover = coverage.powf(1.2);

    let fog_extinction = fog_extinction_for(visibility);
    // Inside cloud the air reaches a thickness of its own, set by how solid the
    // cloud is rather than by how clear the day outside it was.
    let densest = layers
        .iter()
        .map(|layer| layer_coverage(layer) * layer.cloud_type.info().density)
        .fold(0.0, f64::max);
    let in_cloud_extinction = fog_extinction.max(fog_extinction_for(lerp(
        IN_CLOUD_VISIBILITY.0,
        IN_CLOUD_VISIBILITY.1,
        densest,
    )));

    let wind = state.wind.clone();
    let surface = surface_wind(&wind);

    WeatherProfile {
        id: state.preset,
        label: state.label.clone(),
        description: state.description.clone(),

        sight_range: sight_range_for(visibility),
        visibility_m: visibility,

        fog_extinction,
        in_cloud_extinction,
        brightness: clamp(
            1.0 - 0.28 * shaped_cover - 0.16 * wet - 0.45 * murk,
            0.28,
            1.0,
        ),
        saturation: clamp(1.0 - 0.2 * shaped_cover - 0.25 * wet - murk, 0.22, 1.0),

        layers: layers.iter().map(resolve_layer).collect(),
        cloud_coverage: coverage,
        cloud_base_agl: primary.map_or(f64::INFINITY, |layer| layer.base_agl),
        cloud_depth: primary.map_or(0.0, |layer| layer.depth),
        cloud_top_agl: highest_cloud_top(&layers),
        ceiling_agl: ceiling_agl(&layers),

        rain: if precipitation.kind == PrecipitationKind::Rain {
            precipitation.intensity
        } else {
            0.0
        },
        snow: if precipitation.kind == PrecipitationKind::Snow {
            precipitation.intensity
        } else {
            0.0
        },
        precipitation,

        thunderstorm: state.thunderstorm || has_thunder_cloud(&layers),

        wind_speed: surface.speed,
        gustiness: clamp(wind.gustiness, 0.0, 1.0),
        variation: clamp(wind.variation, 0.0, 1.0),
        wind,
    }
}
/// The same weather with a different amount of cloud in it.
///
/// Cloud cover is the one part of a preset the pilot moves with a single
/// control: the preset decides how high the decks sit and how thick the air is,
/// and this decides how much of the sky they fill. Every deck is scaled by the
/// same ratio, so a two-deck sky thins out as one sky rather than losing its
/// lower layer first. At zero there is no cloud at all and nothing is drawn,
/// marched or seen through.
pub fn with_cloud_cover(profile: &WeatherProfile, coverage: f64) -> WeatherProfile {
    let wanted = clamp(coverage, 0.0, 1.0);
    if (wanted - profile.cloud_coverage).abs() < 1e-6 || profile.cloud_coverage <= 1e-6 {
        return profile.clone();
    }

    let ratio = wanted / profile.cloud_coverage;
    let layers = if wanted <= 1e-6 {
        Vec::new()
    } else {
        profile
            .layers
            .iter()
            .map(|layer| ResolvedCloudLayer {
                coverage: clamp(layer.coverage * ratio, 0.0, 1.0),
                ..*layer
            })
            .collect()
    };

    WeatherProfile {
        // Thinning the sky thins what falls out of it, and empties it entirely
        // at zero: rain from a cloud that is not drawn reads as a bug.
        precipitation: PrecipitationState {
            intensity: profile.precipitation.intensity * ratio,
            ..profile.precipitation
        },
        rain: profile.rain * ratio,
        snow: profile.snow * ratio,
        thunderstorm: profile.thunderstorm && wanted > 0.05,
        cloud_top_agl: if wanted <= 1e-6 {
            0.0
        } else {
            profile.cloud_top_agl
        },
        cloud_coverage: wanted,
        layers,
        ..profile.clone()
    }
}

/// The parts of one preset, before it is normalized into a state.
#[derive(Debug, Clone, Copy)]
struct PresetParts {
    id: Weather,
    label: &'static str,
    description: &'static str,
    layers: &'static [CloudLayer],
    visibility_m: f64,
    precipitation: PrecipitationState,
    thunderstorm: bool,
    wind_layers: &'static [WindLayer],
    gustiness: f64,
    variation: f64,
    temperature_c: f64,
    dew_point_c: f64,
    pressure_hpa: f64,
}

/// The six historic presets, written in the same vocabulary as everything
/// else and resolved through the same function.
const PRESETS: &[PresetParts] = &[
    PresetParts {
        id: Weather::Clear,
        label: "Clear",
        description: "Open sky, long sight lines, light breeze.",
        layers: &[CloudLayer {
            amount: CloudAmount::Few,
            cloud_type: CloudType::Cumulus,
            base_agl: 1400.0,
            depth: 500.0,
        }],
        visibility_m: UNLIMITED_VISIBILITY,
        precipitation: NO_PRECIPITATION,
        thunderstorm: false,
        wind_layers: &[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 270.0,
                speed: 3.0,
            },
            WindLayer {
                altitude_agl: 1500.0,
                direction_deg: 285.0,
                speed: 6.0,
            },
        ],
        gustiness: 0.25,
        variation: 0.25,
        temperature_c: 22.0,
        dew_point_c: 8.0,
        pressure_hpa: 1021.0,
    },
    PresetParts {
        id: Weather::Cloudy,
        label: "Cloudy",
        description: "Broken cumulus to hide in. Still good visibility below.",
        layers: &[
            CloudLayer {
                amount: CloudAmount::Broken,
                cloud_type: CloudType::Stratocumulus,
                base_agl: 750.0,
                depth: 700.0,
            },
            CloudLayer {
                amount: CloudAmount::Few,
                cloud_type: CloudType::Cirrus,
                base_agl: 8500.0,
                depth: 900.0,
            },
        ],
        visibility_m: 11000.0,
        precipitation: NO_PRECIPITATION,
        thunderstorm: false,
        wind_layers: &[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 240.0,
                speed: 6.0,
            },
            WindLayer {
                altitude_agl: 1200.0,
                direction_deg: 260.0,
                speed: 12.0,
            },
        ],
        gustiness: 0.45,
        variation: 0.4,
        temperature_c: 14.0,
        dew_point_c: 9.0,
        pressure_hpa: 1014.0,
    },
    PresetParts {
        id: Weather::Rain,
        label: "Rain",
        description: "Heavy overcast, wet air, gusts. Contacts are hard to hold.",
        layers: &[CloudLayer {
            amount: CloudAmount::Overcast,
            cloud_type: CloudType::Nimbostratus,
            base_agl: 420.0,
            depth: 2400.0,
        }],
        visibility_m: 3300.0,
        precipitation: PrecipitationState {
            kind: PrecipitationKind::Rain,
            intensity: 0.85,
            showers: false,
        },
        thunderstorm: false,
        wind_layers: &[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 200.0,
                speed: 9.0,
            },
            WindLayer {
                altitude_agl: 1000.0,
                direction_deg: 215.0,
                speed: 16.0,
            },
        ],
        gustiness: 0.7,
        variation: 0.5,
        temperature_c: 9.0,
        dew_point_c: 8.0,
        pressure_hpa: 1002.0,
    },
    PresetParts {
        id: Weather::Storm,
        label: "Thunderstorm",
        description: "A cell overhead: violent air, heavy showers and lightning in the cloud.",
        layers: &[
            CloudLayer {
                amount: CloudAmount::Scattered,
                cloud_type: CloudType::Cumulonimbus,
                base_agl: 900.0,
                depth: 8000.0,
            },
            CloudLayer {
                amount: CloudAmount::Broken,
                cloud_type: CloudType::Stratocumulus,
                base_agl: 700.0,
                depth: 500.0,
            },
        ],
        visibility_m: 4500.0,
        precipitation: PrecipitationState {
            kind: PrecipitationKind::Rain,
            intensity: 0.8,
            showers: true,
        },
        thunderstorm: true,
        wind_layers: &[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 190.0,
                speed: 8.0,
            },
            WindLayer {
                altitude_agl: 900.0,
                direction_deg: 220.0,
                speed: 18.0,
            },
            WindLayer {
                altitude_agl: 3000.0,
                direction_deg: 250.0,
                speed: 26.0,
            },
        ],
        gustiness: 0.9,
        variation: 0.75,
        temperature_c: 19.0,
        dew_point_c: 17.0,
        pressure_hpa: 1005.0,
    },
    PresetParts {
        id: Weather::Snow,
        label: "Snow",
        description: "A cold overcast filling in. Flat light and no horizon to speak of.",
        layers: &[CloudLayer {
            amount: CloudAmount::Overcast,
            cloud_type: CloudType::Nimbostratus,
            base_agl: 500.0,
            depth: 1800.0,
        }],
        visibility_m: 2200.0,
        precipitation: PrecipitationState {
            kind: PrecipitationKind::Snow,
            intensity: 0.7,
            showers: false,
        },
        thunderstorm: false,
        wind_layers: &[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 20.0,
                speed: 5.0,
            },
            WindLayer {
                altitude_agl: 1200.0,
                direction_deg: 30.0,
                speed: 11.0,
            },
        ],
        gustiness: 0.4,
        variation: 0.35,
        temperature_c: -3.0,
        dew_point_c: -4.0,
        pressure_hpa: 1008.0,
    },
    PresetParts {
        id: Weather::Fog,
        label: "Fog",
        description: "You will not see the ridge until you are in it.",
        layers: &[CloudLayer {
            amount: CloudAmount::Scattered,
            cloud_type: CloudType::Stratus,
            base_agl: 60.0,
            depth: 440.0,
        }],
        visibility_m: 960.0,
        precipitation: NO_PRECIPITATION,
        thunderstorm: false,
        wind_layers: &[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: 320.0,
                speed: 2.0,
            },
            WindLayer {
                altitude_agl: 800.0,
                direction_deg: 320.0,
                speed: 5.0,
            },
        ],
        gustiness: 0.15,
        variation: 0.12,
        temperature_c: 6.0,
        dew_point_c: 6.0,
        pressure_hpa: 1024.0,
    },
];

/// A state built from a preset, ready to be edited into something else.
pub fn preset_weather(weather: Weather) -> WeatherState {
    let parts = PRESETS
        .iter()
        .find(|preset| preset.id == weather)
        .unwrap_or_else(|| panic!("{} has no preset", weather.label()));
    WeatherState {
        source: WeatherSource::Preset,
        preset: weather,
        label: parts.label.to_string(),
        description: parts.description.to_string(),
        layers: normalize_layers(parts.layers),
        visibility_m: parts.visibility_m,
        precipitation: parts.precipitation,
        thunderstorm: parts.thunderstorm,
        wind: WindSpec {
            layers: normalize_wind_layers(parts.wind_layers),
            gustiness: parts.gustiness,
            variation: parts.variation,
        },
        temperature_c: parts.temperature_c,
        dew_point_c: parts.dew_point_c,
        pressure_hpa: parts.pressure_hpa,
        station: None,
        metar: None,
    }
}

/// The resolved profile of one preset.
pub fn weather_profile(weather: Weather) -> WeatherProfile {
    resolve_weather_profile(&preset_weather(weather))
}

/// The preset a hand-built or decoded sky most resembles.
///
/// Nothing in the flight reads this — it exists so the logbook, the debrief
/// and the mission summary can still say what kind of day it was in one word.
pub fn nearest_preset(
    layers: &[CloudLayer],
    visibility_m: f64,
    precipitation: &PrecipitationState,
    thunderstorm: bool,
) -> Weather {
    if thunderstorm || has_thunder_cloud(layers) {
        return Weather::Storm;
    }
    if visibility_m < 1500.0 {
        return Weather::Fog;
    }
    if precipitation.kind == PrecipitationKind::Snow {
        return Weather::Snow;
    }
    if precipitation.kind == PrecipitationKind::Rain {
        return Weather::Rain;
    }
    if sky_coverage(layers) > 0.5 {
        Weather::Cloudy
    } else {
        Weather::Clear
    }
}

/// A preset with the cover slider moved, as a state rather than a profile.
///
/// The slider is a single number over a sky that may have several decks, so it
/// moves every deck's *amount* to the nearest band that adds up to what was
/// asked for, and empties the sky entirely at zero.
pub fn with_sky_coverage(state: &WeatherState, coverage: f64) -> WeatherState {
    let wanted = clamp(coverage, 0.0, 1.0);
    let current = sky_coverage(&state.layers);
    if (wanted - current).abs() < 1e-6 {
        return state.clone();
    }
    if wanted <= 1e-6 {
        let mut emptied = state.clone();
        emptied.layers = Vec::new();
        return emptied;
    }
    if current <= 1e-6 {
        return state.clone();
    }
    let ratio = wanted / current;
    WeatherState {
        layers: state
            .layers
            .iter()
            .map(|layer| CloudLayer {
                amount: amount_for_coverage(layer_coverage(layer) * ratio),
                ..*layer
            })
            .collect(),
        ..state.clone()
    }
}

/// The reported band a continuous coverage falls in.
pub fn amount_for_coverage(coverage: f64) -> CloudAmount {
    if coverage >= 0.88 {
        CloudAmount::Overcast
    } else if coverage >= 0.56 {
        CloudAmount::Broken
    } else if coverage >= 0.3 {
        CloudAmount::Scattered
    } else {
        CloudAmount::Few
    }
}

/// A one-line summary of a sky, for the setup screen and the OSD.
pub fn describe_weather(state: &WeatherState) -> String {
    let mut parts: Vec<String> = Vec::new();
    let coverage = sky_coverage(&state.layers);
    if state.layers.is_empty() {
        parts.push("Sky clear".to_string());
    } else {
        parts.push(format!("{}% cloud", (coverage * 100.0).round() as i64));
    }

    parts.push(if state.visibility_m >= UNLIMITED_VISIBILITY {
        "10 km+ visibility".to_string()
    } else {
        format!("{:.1} km visibility", state.visibility_m / 1000.0)
    });

    if state.thunderstorm {
        parts.push("thunderstorms".to_string());
    } else if state.precipitation.kind == PrecipitationKind::Rain {
        parts.push("rain".to_string());
    } else if state.precipitation.kind == PrecipitationKind::Snow {
        parts.push("snow".to_string());
    }

    let surface = surface_wind(&state.wind);
    parts.push(if surface.speed < 0.5 {
        "calm".to_string()
    } else {
        format!(
            "wind {:03}° at {} km/h",
            surface.direction_deg.round() as i64,
            (surface.speed * 3.6).round() as i64
        )
    });
    format!("{}.", parts.join(", "))
}

/// Interpolates a compass bearing the short way round.
///
/// Shared by the layered wind field and the editor, both of which have to walk
/// between two directions without going the long way past north.
pub fn lerp_angle_degrees(a: f64, b: f64, t: f64) -> f64 {
    let delta = ((b - a) % 360.0 + 540.0) % 360.0 - 180.0;
    ((a + delta * t) % 360.0 + 360.0) % 360.0
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::sky::{CloudAmount, CloudLayer, CloudType};

    fn layer(amount: CloudAmount, cloud_type: CloudType, base_agl: f64, depth: f64) -> CloudLayer {
        CloudLayer {
            amount,
            cloud_type,
            base_agl,
            depth,
        }
    }

    #[test]
    fn the_presets_order_the_way_a_pilot_would() {
        let clear = weather_profile(Weather::Clear);
        let cloudy = weather_profile(Weather::Cloudy);
        let rain = weather_profile(Weather::Rain);
        let fog = weather_profile(Weather::Fog);

        assert!(
            clear.sight_range > cloudy.sight_range
                && cloudy.sight_range > rain.sight_range
                && rain.sight_range > fog.sight_range,
            "you can see furthest on the clearest day and least in fog"
        );
        assert!(
            clear.fog_extinction < cloudy.fog_extinction
                && cloudy.fog_extinction < rain.fog_extinction
                && rain.fog_extinction < fog.fog_extinction,
            "and the air thickens the other way round"
        );
        assert!(
            clear.brightness > cloudy.brightness && cloudy.brightness > rain.brightness,
            "cloud and rain take the light out of the day"
        );
        assert!(
            clear.saturation > rain.saturation && rain.saturation > fog.saturation,
            "and the colour with it"
        );
    }

    #[test]
    fn the_derivation_lands_near_what_the_presets_were_tuned_to() {
        let historic: [(&str, f64, f64); 8] = [
            (
                "clear sight range",
                weather_profile(Weather::Clear).sight_range,
                20000.0,
            ),
            (
                "cloudy sight range",
                weather_profile(Weather::Cloudy).sight_range,
                15000.0,
            ),
            (
                "rain sight range",
                weather_profile(Weather::Rain).sight_range,
                4500.0,
            ),
            (
                "fog sight range",
                weather_profile(Weather::Fog).sight_range,
                1300.0,
            ),
            (
                "clear brightness",
                weather_profile(Weather::Clear).brightness,
                1.0,
            ),
            (
                "cloudy brightness",
                weather_profile(Weather::Cloudy).brightness,
                0.82,
            ),
            (
                "rain brightness",
                weather_profile(Weather::Rain).brightness,
                0.58,
            ),
            (
                "fog brightness",
                weather_profile(Weather::Fog).brightness,
                0.68,
            ),
        ];
        for (name, actual, expected) in historic {
            let ratio = actual / expected;
            assert!(
                (0.8..=1.25).contains(&ratio),
                "{name} is close to what it was: {actual} vs {expected}"
            );
        }

        // The fog is the extinction the reported visibility implies, so the air
        // has taken all but a few per cent of a ridge's contrast by the time the
        // ridge is at that distance.
        for weather in Weather::ALL {
            let profile = weather_profile(weather);
            let closed = (-(profile.fog_extinction * profile.visibility_m)).exp();
            let target = (-3.0_f64).exp();
            assert!(
                (closed - target).abs() < 1e-9,
                "{}: the air closes at the visibility it reports",
                profile.label
            );
            let inside = visibility_for_extinction(profile.in_cloud_extinction);
            assert!(
                (20.0..=200.0).contains(&inside),
                "{}: cloud is thicker inside than out, but not opaque",
                profile.label
            );
            assert!(
                profile.in_cloud_extinction >= profile.fog_extinction,
                "{}: and never clearer inside a deck than outside it",
                profile.label
            );
            assert!(
                profile
                    .layers
                    .iter()
                    .all(|deck| deck.top_agl > deck.base_agl),
                "{}: every deck has a top above its base",
                profile.label
            );
        }

        let rain = weather_profile(Weather::Rain);
        let snow = weather_profile(Weather::Snow);
        let storm = weather_profile(Weather::Storm);
        let clear = weather_profile(Weather::Clear);
        assert!(rain.rain > 0.0 && rain.snow == 0.0, "rain falls as rain");
        assert!(snow.snow > 0.0 && snow.rain == 0.0, "and snow as snow");
        assert!(storm.thunderstorm, "the storm preset thunders");
        assert!(
            !clear.thunderstorm && !rain.thunderstorm,
            "and nothing else does"
        );
        assert!(
            (storm.cloud_top_agl - 8900.0).abs() < 1e-6,
            "a cell tops out where its cumulonimbus does"
        );
    }

    #[test]
    fn cloud_that_does_not_exist_cannot_be_a_base() {
        let mut empty_state = preset_weather(Weather::Clear);
        empty_state.layers = Vec::new();
        let empty = resolve_weather_profile(&empty_state);
        assert!(
            empty.cloud_base_agl.is_infinite(),
            "an empty sky has no base"
        );
        assert_eq!(empty.cloud_top_agl, 0.0, "and no lid on the weather either");
        assert_eq!(empty.cloud_coverage, 0.0, "and no cover");
    }

    #[test]
    fn precipitation_follows_the_cloud_it_falls_out_of() {
        let mut warm = preset_weather(Weather::Clear);
        warm.temperature_c = 8.0;
        warm.layers = vec![layer(
            CloudAmount::Overcast,
            CloudType::Nimbostratus,
            500.0,
            3000.0,
        )];
        let nimbostratus = resolve_weather_profile(&warm);
        assert_eq!(
            nimbostratus.precipitation.kind,
            PrecipitationKind::Rain,
            "a deck of nimbostratus rains without being told to"
        );

        let mut cold = warm.clone();
        cold.temperature_c = -4.0;
        let cold = resolve_weather_profile(&cold);
        assert_eq!(
            cold.precipitation.kind,
            PrecipitationKind::Snow,
            "and the same deck below freezing snows instead"
        );

        let mut fair = preset_weather(Weather::Clear);
        fair.layers = vec![layer(CloudAmount::Few, CloudType::Cumulus, 1200.0, 700.0)];
        let fair_weather = resolve_weather_profile(&fair);
        assert_eq!(
            fair_weather.precipitation.kind,
            PrecipitationKind::None,
            "fair-weather cumulus does not rain"
        );
    }

    #[test]
    fn cloud_cover_is_the_pilots_to_set() {
        let cloudy = weather_profile(Weather::Cloudy);
        assert_eq!(
            with_cloud_cover(&cloudy, cloudy.cloud_coverage),
            cloudy,
            "asking for the cover it already has changes nothing at all"
        );

        let half = with_cloud_cover(&cloudy, cloudy.cloud_coverage / 2.0);
        assert_eq!(
            half.layers.len(),
            cloudy.layers.len(),
            "thinning the sky keeps every deck"
        );
        for (deck, original) in half.layers.iter().zip(&cloudy.layers) {
            assert!(
                (deck.coverage - original.coverage / 2.0).abs() < 1e-9,
                "and thins all of them by the same ratio, so a two-deck sky stays one sky"
            );
        }

        let empty = with_cloud_cover(&weather_profile(Weather::Rain), 0.0);
        assert_eq!(empty.cloud_coverage, 0.0, "an empty sky is an empty sky");
        assert!(empty.layers.is_empty(), "with nothing left to draw");
        assert_eq!(empty.rain, 0.0, "and nothing left to rain out of");
        assert_eq!(empty.cloud_top_agl, 0.0, "and no lid over an empty sky");

        let stormless = with_cloud_cover(&weather_profile(Weather::Storm), 0.0);
        assert!(
            !stormless.thunderstorm,
            "a storm with no cloud in it is not a storm"
        );

        assert_eq!(
            with_cloud_cover(&cloudy, -1.0).cloud_coverage,
            0.0,
            "nothing outside a covered sky is reachable"
        );
        assert_eq!(with_cloud_cover(&cloudy, 4.0).cloud_coverage, 1.0);

        let thinned = with_sky_coverage(&preset_weather(Weather::Cloudy), 0.2);
        assert!(
            sky_coverage(&thinned.layers) < sky_coverage(&preset_weather(Weather::Cloudy).layers),
            "the same slider works on a state as well as a profile"
        );
        assert!(
            with_sky_coverage(&preset_weather(Weather::Cloudy), 0.0)
                .layers
                .is_empty(),
            "and empties it entirely at nothing"
        );
    }

    #[test]
    fn a_sky_reads_back_in_words_and_a_bearing_walks_short() {
        let described = describe_weather(&preset_weather(Weather::Cloudy));
        assert!(
            described.ends_with('.'),
            "a summary is a sentence: {described}"
        );
        assert!(described.contains("cloud"), "it names the sky: {described}");
        assert!(
            described.contains("visibility"),
            "and the seeing: {described}"
        );
        assert!(described.contains("wind"), "and the air: {described}");

        // 350 to 30 the short way round north is +40, not -320.
        assert!(
            (lerp_angle_degrees(350.0, 30.0, 0.5) - 10.0).abs() < 1e-9,
            "the short way round north: {}",
            lerp_angle_degrees(350.0, 30.0, 0.5)
        );
        assert_eq!(lerp_angle_degrees(90.0, 90.0, 0.5), 90.0);

        assert_eq!(
            nearest_preset(&[], 20000.0, &NO_PRECIPITATION, false),
            Weather::Clear
        );
        assert_eq!(
            nearest_preset(&[], 900.0, &NO_PRECIPITATION, false),
            Weather::Fog
        );
    }

    #[test]
    fn the_ways_a_pilot_can_say_what_the_weather_is() {
        assert!(is_weather_source_choice("LIVE"));
        assert!(is_weather_source_choice("metar"));
        assert!(is_weather_source_choice("CUSTOM"));
        assert!(is_weather_source_choice("RANDOM"));
        assert!(
            !is_weather_source_choice("PRESET"),
            "the presets are not something a pilot picks any more"
        );
        assert!(!is_weather_source_choice("telepathy"));
        assert_eq!(WEATHER_SOURCE_CHOICES.len(), 4);
    }
}
