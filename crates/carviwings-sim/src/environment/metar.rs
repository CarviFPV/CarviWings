//! METAR.
//!
//! Ported from `src/sim/environment/metar.ts`.
//!
//! The aerodrome report is the format every pilot already reads and every
//! weather service already publishes, so it is the one this simulator takes
//! weather in and gives weather out in. Three things go through here:
//!
//!   - the report the pilot types into the setup screen by hand,
//!   - the report fetched from the nearest real aerodrome,
//!   - and the report written *back* out of whatever sky is being flown, so a
//!     hand-built or generated day can be read, copied and shared like any
//!     other.
//!
//! The parser is deliberately forgiving. A real report carries runway state,
//! trend groups, recent weather and free-text remarks that mean nothing to a
//! flight simulator, and an unrecognised group is skipped rather than treated
//! as an error: what matters is that the wind, the visibility, the cloud, the
//! weather and the temperature come out right.
//!
//! Heights are reported above the *aerodrome*, and the aerodrome is almost
//! never where the flight starts. The simulation's local frame measures from
//! the ground under the mission origin, so converting a cloud base is feet to
//! metres and then the step between the two grounds —
//! [`MetarDecodeOptions::station_elevation_offset`]. A report from a field in
//! the valley, flown from the ridge above it, puts its deck *below* the launch
//! point, and that is allowed: bases are signed.

use std::sync::OnceLock;

use regex::Regex;

use crate::environment::sky::{
    format_layer, normalize_layers, CloudAmount, CloudLayer, CloudType, MAX_CLOUD_BASE,
    MAX_CLOUD_LAYERS, MIN_CLOUD_BASE,
};
use crate::environment::weather::{
    nearest_preset, normalize_wind_layers, surface_wind, PrecipitationKind, PrecipitationState,
    WeatherSource, WeatherState, WindLayer, WindSpec, NO_PRECIPITATION, UNLIMITED_VISIBILITY,
    WIND_REFERENCE_HEIGHT,
};
use crate::math::scalar::{clamp, js_round};
use crate::time::Instant;

const FEET_TO_METRES: f64 = 0.3048;
const KNOTS_TO_MS: f64 = 0.514444;

/// The wind a report measured, and what it said about how it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetarWind {
    /// Direction it blows from, compass degrees; [`None`] when reported
    /// variable.
    pub direction_deg: Option<f64>,
    /// Mean speed, m/s.
    pub speed: f64,
    /// Gust speed, m/s; [`None`] when none was reported.
    pub gust: Option<f64>,
    /// The reported variation range, when one was given.
    pub variable_from_deg: Option<f64>,
    pub variable_to_deg: Option<f64>,
}

/// One cloud group, as the report wrote it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetarCloud {
    pub amount: CloudAmount,
    /// Base above the aerodrome, feet.
    pub height_ft: f64,
    /// `CB` or `TCU` when the report named one.
    pub cloud_type: Option<CloudType>,
}

/// One weather group, decoded.
#[derive(Debug, Clone, PartialEq)]
pub struct MetarPhenomenon {
    /// -1 light, 0 moderate, 1 heavy.
    pub intensity: i32,
    /// `SH`, `TS`, `FZ`, `MI`… when one was given.
    pub descriptor: Option<String>,
    /// `RA`, `SN`, `FG`… one or more, in the order reported.
    pub kinds: Vec<String>,
    /// True when the group was prefixed `VC` — in the vicinity, not here.
    pub vicinity: bool,
}

/// A decoded report: everything a report says, and nothing it does not.
#[derive(Debug, Clone, PartialEq)]
pub struct MetarReport {
    pub raw: String,
    pub station: Option<String>,
    /// Day of the month the observation was taken.
    pub day_of_month: Option<u32>,
    pub hour_utc: Option<u32>,
    pub minute_utc: Option<u32>,
    pub automatic: bool,
    pub cavok: bool,
    pub wind: Option<MetarWind>,
    /// Horizontal visibility, metres; [`None`] when the report did not give
    /// one.
    pub visibility_m: Option<f64>,
    pub phenomena: Vec<MetarPhenomenon>,
    pub clouds: Vec<MetarCloud>,
    /// Vertical visibility in feet, for a sky obscured rather than clouded.
    pub vertical_visibility_ft: Option<f64>,
    /// True when the sky was reported clear (`SKC`, `CLR`, `NSC`, `NCD`).
    pub sky_clear: bool,
    pub temperature_c: Option<f64>,
    pub dew_point_c: Option<f64>,
    pub pressure_hpa: Option<f64>,
}

/// What the mission origin sits at relative to the reporting station.
#[derive(Debug, Clone, Copy, Default)]
pub struct MetarDecodeOptions {
    /// The height the mission origin sits at relative to the reporting
    /// station, metres — the mission's ground elevation minus the station's.
    ///
    /// Cloud is reported above the aerodrome, and the aerodrome is usually not
    /// where the flight starts. Positive means the flight starts above the
    /// field, which lowers every base by that much and can push a deck below
    /// the launch point entirely; negative means it starts below, which lifts
    /// them. Without it a base reported over a sea-level airfield would sit
    /// inside an alpine ridge.
    pub station_elevation_offset: Option<f64>,
}

// --- The report's grammar ------------------------------------------------------

fn station_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z][A-Z0-9]{3}$").unwrap())
}
fn observed_at_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d{2})(\d{2})(\d{2})Z$").unwrap())
}
fn wind_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d{3}|VRB)(\d{2,3})(?:G(\d{2,3}))?(KT|MPS|KMH)$").unwrap())
}
fn wind_variation_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d{3})V(\d{3})$").unwrap())
}
fn visibility_metres_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\d{4})(?:NDV|[NSEW]{1,2})?$").unwrap())
}
fn visibility_miles_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(M)?(\d{1,2})(?:/(\d{1,2}))?SM$").unwrap())
}
fn cloud_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(FEW|SCT|BKN|OVC)(\d{3}|///)(CB|TCU)?$").unwrap())
}
fn vertical_visibility_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^VV(\d{3}|///)$").unwrap())
}
fn temperature_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(M?\d{1,2})/(M?\d{1,2})$").unwrap())
}
fn pressure_hpa_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^Q(\d{4})$").unwrap())
}
fn pressure_inhg_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^A(\d{4})$").unwrap())
}
fn bare_integer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{1,2}$").unwrap())
}

const AMOUNTS: [(&str, CloudAmount); 4] = [
    ("FEW", CloudAmount::Few),
    ("SCT", CloudAmount::Scattered),
    ("BKN", CloudAmount::Broken),
    ("OVC", CloudAmount::Overcast),
];

const DESCRIPTORS: [&str; 8] = ["MI", "PR", "BC", "DR", "BL", "SH", "TS", "FZ"];
const PHENOMENA: [&str; 22] = [
    "DZ", "RA", "SN", "SG", "IC", "PL", "GR", "GS", "UP", "BR", "FG", "FU", "VA", "DU", "SA", "HZ",
    "PO", "SQ", "FC", "SS", "DS", "PY",
];

fn amount_for(code: &str) -> Option<CloudAmount> {
    AMOUNTS
        .iter()
        .find(|(key, _)| *key == code)
        .map(|(_, amount)| *amount)
}

fn signed_temperature(token: &str) -> f64 {
    if let Some(rest) = token.strip_prefix('M') {
        -rest.parse::<f64>().unwrap_or(0.0)
    } else {
        token.parse::<f64>().unwrap_or(0.0)
    }
}
fn weather_group(token: &str) -> Option<MetarPhenomenon> {
    let mut rest = token;
    let mut intensity = 0;
    let mut vicinity = false;

    if let Some(tail) = rest.strip_prefix('-') {
        intensity = -1;
        rest = tail;
    } else if let Some(tail) = rest.strip_prefix('+') {
        intensity = 1;
        rest = tail;
    }
    if let Some(tail) = rest.strip_prefix("VC") {
        vicinity = true;
        rest = tail;
    }

    let mut descriptor: Option<String> = None;
    if rest.len() >= 2 {
        let head = &rest[..2];
        if DESCRIPTORS.contains(&head) {
            descriptor = Some(head.to_string());
            rest = &rest[2..];
        }
    }

    let mut kinds: Vec<String> = Vec::new();
    while rest.len() >= 2 {
        let head = &rest[..2];
        if !PHENOMENA.contains(&head) {
            break;
        }
        kinds.push(head.to_string());
        rest = &rest[2..];
    }

    // Anything left over means this was never a weather group — a runway state
    // or a trend code that happens to start with the same two letters.
    if !rest.is_empty() {
        return None;
    }
    if descriptor.is_none() && kinds.is_empty() {
        return None;
    }
    Some(MetarPhenomenon {
        intensity,
        descriptor,
        kinds,
        vicinity,
    })
}

/// Decodes a report.
///
/// Returns [`None`] only for input that is not a report at all; anything with a
/// usable group in it comes back, with the parts that were missing left
/// [`None`].
pub fn parse_metar(raw: &str) -> Option<MetarReport> {
    let text = raw.trim().to_uppercase();
    let text = text.trim_end_matches('=').to_string();
    if text.is_empty() {
        return None;
    }

    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }

    let mut station: Option<String> = None;
    let mut day_of_month: Option<u32> = None;
    let mut hour_utc: Option<u32> = None;
    let mut minute_utc: Option<u32> = None;
    let mut automatic = false;
    let mut cavok = false;
    let mut wind: Option<MetarWind> = None;
    let mut visibility_m: Option<f64> = None;
    let mut vertical_visibility_ft: Option<f64> = None;
    let mut sky_clear = false;
    let mut temperature_c: Option<f64> = None;
    let mut dew_point_c: Option<f64> = None;
    let mut pressure_hpa: Option<f64> = None;
    let mut phenomena: Vec<MetarPhenomenon> = Vec::new();
    let mut clouds: Vec<MetarCloud> = Vec::new();

    let mut recognised = 0;
    // Everything after RMK is free text, and free text is full of groups that
    // look like data.
    let body_end = tokens
        .iter()
        .position(|token| *token == "RMK")
        .unwrap_or(tokens.len());
    let body = &tokens[..body_end];

    for (i, token) in body.iter().enumerate() {
        let token = *token;

        if token == "METAR" || token == "SPECI" || token == "COR" {
            continue;
        }
        if token == "AUTO" {
            automatic = true;
            recognised += 1;
            continue;
        }
        if token == "NOSIG" || token == "NSW" {
            continue;
        }
        if token == "CAVOK" {
            cavok = true;
            sky_clear = true;
            visibility_m.get_or_insert(UNLIMITED_VISIBILITY);
            recognised += 1;
            continue;
        }
        if token == "SKC" || token == "CLR" || token == "NSC" || token == "NCD" {
            sky_clear = true;
            recognised += 1;
            continue;
        }

        if station.is_none() && station_re().is_match(token) && amount_for(token).is_none() {
            station = Some(token.to_string());
            recognised += 1;
            continue;
        }

        if let Some(captures) = observed_at_re().captures(token) {
            day_of_month = captures.get(1).map(|m| m.as_str().parse().unwrap_or(0));
            hour_utc = captures.get(2).map(|m| m.as_str().parse().unwrap_or(0));
            minute_utc = captures.get(3).map(|m| m.as_str().parse().unwrap_or(0));
            recognised += 1;
            continue;
        }

        if let Some(captures) = wind_re().captures(token) {
            if wind.is_none() {
                let unit = captures.get(4).map(|m| m.as_str()).unwrap_or("KT");
                let factor = match unit {
                    "KT" => KNOTS_TO_MS,
                    "KMH" => 1.0 / 3.6,
                    _ => 1.0,
                };
                let direction = captures.get(1).map(|m| m.as_str());
                wind = Some(MetarWind {
                    direction_deg: match direction {
                        Some("VRB") | None => None,
                        Some(value) => value.parse().ok(),
                    },
                    speed: captures
                        .get(2)
                        .map(|m| m.as_str().parse().unwrap_or(0.0))
                        .unwrap_or(0.0)
                        * factor,
                    gust: captures
                        .get(3)
                        .map(|m| m.as_str().parse().unwrap_or(0.0) * factor),
                    variable_from_deg: None,
                    variable_to_deg: None,
                });
                recognised += 1;
                continue;
            }
        }

        if let Some(captures) = wind_variation_re().captures(token) {
            if let Some(observed) = wind {
                wind = Some(MetarWind {
                    variable_from_deg: captures.get(1).and_then(|m| m.as_str().parse().ok()),
                    variable_to_deg: captures.get(2).and_then(|m| m.as_str().parse().ok()),
                    ..observed
                });
                recognised += 1;
                continue;
            }
        }

        if let Some(captures) = cloud_re().captures(token) {
            let height = captures.get(2).map(|m| m.as_str()).unwrap_or("000");
            clouds.push(MetarCloud {
                amount: amount_for(captures.get(1).map(|m| m.as_str()).unwrap_or(""))
                    .unwrap_or(CloudAmount::Few),
                // A report that cannot measure the base still knows there is
                // one.
                height_ft: if height.contains('/') {
                    2500.0
                } else {
                    height.parse::<f64>().unwrap_or(0.0) * 100.0
                },
                cloud_type: match captures.get(3).map(|m| m.as_str()) {
                    Some("CB") => Some(CloudType::Cumulonimbus),
                    Some("TCU") => Some(CloudType::Towering),
                    _ => None,
                },
            });
            recognised += 1;
            continue;
        }

        if let Some(captures) = vertical_visibility_re().captures(token) {
            let height = captures.get(1).map(|m| m.as_str()).unwrap_or("000");
            vertical_visibility_ft = Some(if height.contains('/') {
                100.0
            } else {
                height.parse::<f64>().unwrap_or(0.0) * 100.0
            });
            recognised += 1;
            continue;
        }

        if let Some(captures) = temperature_re().captures(token) {
            temperature_c = captures.get(1).map(|m| signed_temperature(m.as_str()));
            dew_point_c = captures.get(2).map(|m| signed_temperature(m.as_str()));
            recognised += 1;
            continue;
        }

        if let Some(captures) = pressure_hpa_re().captures(token) {
            pressure_hpa = captures.get(1).and_then(|m| m.as_str().parse().ok());
            recognised += 1;
            continue;
        }

        if let Some(captures) = pressure_inhg_re().captures(token) {
            pressure_hpa = captures
                .get(1)
                .and_then(|m| m.as_str().parse::<f64>().ok())
                .map(|value| (value / 100.0) * 33.8639);
            recognised += 1;
            continue;
        }

        if let Some(captures) = visibility_miles_re().captures(token) {
            let whole = captures
                .get(2)
                .and_then(|m| m.as_str().parse::<f64>().ok())
                .unwrap_or(0.0);
            let fraction = match captures.get(3) {
                Some(denominator) => whole / denominator.as_str().parse::<f64>().unwrap_or(1.0),
                None => whole,
            };
            // `1 1/2SM` arrives as two tokens: a bare integer and then the
            // fraction.
            let previous = if i > 0 { body[i - 1] } else { "" };
            let leading = if captures.get(3).is_some() && bare_integer_re().is_match(previous) {
                previous.parse::<f64>().unwrap_or(0.0)
            } else {
                0.0
            };
            let value = (leading + fraction) * 1609.344;
            // `M1/4SM` means less than a quarter mile.
            visibility_m = Some(if captures.get(1).is_some() {
                value * 0.75
            } else {
                value
            });
            recognised += 1;
            continue;
        }

        if visibility_m.is_none() && !cavok {
            if let Some(captures) = visibility_metres_re().captures(token) {
                let value = captures
                    .get(1)
                    .and_then(|m| m.as_str().parse::<f64>().ok())
                    .unwrap_or(0.0);
                visibility_m = Some(if value >= 9999.0 {
                    UNLIMITED_VISIBILITY
                } else {
                    value
                });
                recognised += 1;
                continue;
            }
        }

        if let Some(phenomenon) = weather_group(token) {
            phenomena.push(phenomenon);
            recognised += 1;
            continue;
        }
    }

    if recognised == 0 {
        return None;
    }
    Some(MetarReport {
        raw: text,
        station,
        day_of_month,
        hour_utc,
        minute_utc,
        automatic,
        cavok,
        wind,
        visibility_m,
        phenomena,
        clouds,
        vertical_visibility_ft,
        sky_clear,
        temperature_c,
        dew_point_c,
        pressure_hpa,
    })
}
/// True when the report says thunder, whether or not it named a CB.
fn reports_thunder(report: &MetarReport) -> bool {
    report
        .phenomena
        .iter()
        .any(|group| group.descriptor.as_deref() == Some("TS"))
        || report
            .clouds
            .iter()
            .any(|cloud| cloud.cloud_type == Some(CloudType::Cumulonimbus))
}

/// What is falling, decoded from the weather groups.
fn precipitation_from_report(report: &MetarReport) -> PrecipitationState {
    let mut best = NO_PRECIPITATION;
    let mut best_intensity = 0.0;

    for group in &report.phenomena {
        let frozen = group
            .kinds
            .iter()
            .any(|kind| matches!(kind.as_str(), "SN" | "SG" | "IC" | "PL"));
        let liquid = group
            .kinds
            .iter()
            .any(|kind| matches!(kind.as_str(), "RA" | "DZ" | "GR" | "GS" | "UP"));
        if !frozen && !liquid {
            continue;
        }

        // Drizzle is the lightest thing that falls; hail out of a storm is the
        // heaviest. Everything else sits on the reported intensity.
        let mut intensity: f64 = if group.intensity < 0 {
            0.35
        } else if group.intensity > 0 {
            0.95
        } else {
            0.65
        };
        if group.kinds.iter().any(|kind| kind == "DZ") {
            intensity *= 0.6;
        }
        if group.kinds.iter().any(|kind| kind == "GR" || kind == "GS") {
            intensity = 1.0;
        }
        if group.descriptor.as_deref() == Some("TS") {
            intensity = intensity.max(0.8);
        }
        // Something happening over the next valley is not happening here.
        if group.vicinity {
            intensity *= 0.3;
        }

        if intensity > best_intensity {
            best_intensity = intensity;
            best = PrecipitationState {
                kind: if frozen {
                    PrecipitationKind::Snow
                } else {
                    PrecipitationKind::Rain
                },
                intensity,
                showers: group.descriptor.as_deref() == Some("SH")
                    || group.descriptor.as_deref() == Some("TS"),
            };
        }
    }
    best
}

/// The genus of a reported layer.
///
/// A report names only `CB` and `TCU`, because those are the two that change
/// how an aircraft is flown. Everything else has to be inferred, and height and
/// amount are enough to do it the way a forecaster would: anything with a base
/// down at a few hundred feet is stratus whatever the amount — cumulus does not
/// form that low — a broken or overcast low deck is stratocumulus, a scattered
/// one is cumulus, mid-level and raining is nimbostratus, and anything above six
/// kilometres is ice.
fn infer_cloud_type(cloud: &MetarCloud, report: &MetarReport, precipitating: bool) -> CloudType {
    if let Some(cloud_type) = cloud.cloud_type {
        return cloud_type;
    }
    if reports_thunder(report) {
        return CloudType::Cumulonimbus;
    }

    let metres = cloud.height_ft * FEET_TO_METRES;
    let solid = matches!(cloud.amount, CloudAmount::Broken | CloudAmount::Overcast);

    if metres >= 6000.0 {
        return CloudType::Cirrus;
    }
    if metres >= 2000.0 {
        return if precipitating && solid {
            CloudType::Nimbostratus
        } else {
            CloudType::Altostratus
        };
    }
    if metres < 300.0 {
        return CloudType::Stratus;
    }
    if !solid {
        return CloudType::Cumulus;
    }
    if precipitating {
        CloudType::Nimbostratus
    } else {
        CloudType::Stratocumulus
    }
}

/// The sky a report describes.
///
/// Everything the simulator needs and nothing it does not: the runway state,
/// the trend group and the remarks are read and discarded.
pub fn weather_state_from_metar(
    report: &MetarReport,
    options: &MetarDecodeOptions,
) -> WeatherState {
    let offset = options.station_elevation_offset.unwrap_or(0.0);
    let precipitation = precipitation_from_report(report);
    let thunderstorm = reports_thunder(report);

    let mut reported: Vec<MetarCloud> = report.clouds.clone();
    reported.sort_by(|a, b| {
        a.height_ft
            .partial_cmp(&b.height_ft)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    reported.truncate(MAX_CLOUD_LAYERS);

    let mut layers: Vec<CloudLayer> = reported
        .iter()
        .enumerate()
        .map(|(index, cloud)| {
            let cloud_type =
                infer_cloud_type(cloud, report, precipitation.kind != PrecipitationKind::None);
            let info = cloud_type.info();
            let base_agl = clamp(
                cloud.height_ft * FEET_TO_METRES - offset,
                MIN_CLOUD_BASE,
                MAX_CLOUD_BASE,
            );
            // A flat deck stops under whatever is reported above it; a
            // convective one is allowed to tower straight through, because that
            // is what it does.
            let room = match reported.get(index + 1) {
                Some(above) => {
                    (above.height_ft * FEET_TO_METRES - offset - base_agl - 60.0).max(120.0)
                }
                None => f64::INFINITY,
            };
            let depth = if info.convection >= 0.9 {
                info.default_depth
            } else {
                info.default_depth.min(room)
            };
            CloudLayer {
                amount: cloud.amount,
                cloud_type,
                base_agl,
                depth,
            }
        })
        .collect();

    // A sky reported obscured has no measurable base at all: what is quoted is
    // how far up you can see into it, which is the top of the murk.
    if layers.is_empty() {
        if let Some(vertical_visibility_ft) = report.vertical_visibility_ft {
            layers.push(CloudLayer {
                amount: CloudAmount::Overcast,
                cloud_type: CloudType::Stratus,
                // Murk you are standing in starts at the ground you are
                // standing on.
                base_agl: 0.0,
                depth: (vertical_visibility_ft * FEET_TO_METRES + 200.0)
                    .max(CloudType::Stratus.info().default_depth),
            });
        }
    }

    let visibility_m = report.visibility_m.unwrap_or(UNLIMITED_VISIBILITY);
    let wind = wind_from_report(report, &layers);
    let temperature_c = report.temperature_c.unwrap_or(15.0);

    WeatherState {
        source: WeatherSource::Metar,
        preset: nearest_preset(
            &normalize_layers(&layers),
            visibility_m,
            &precipitation,
            thunderstorm,
        ),
        label: match &report.station {
            Some(station) => format!("METAR {station}"),
            None => "METAR".to_string(),
        },
        description: report.raw.clone(),
        layers: normalize_layers(&layers),
        visibility_m,
        precipitation,
        thunderstorm,
        wind,
        temperature_c,
        dew_point_c: report.dew_point_c.unwrap_or(temperature_c - 5.0),
        pressure_hpa: report.pressure_hpa.unwrap_or(1013.0),
        station: report.station.clone(),
        metar: Some(report.raw.clone()),
    }
}

/// The wind through the depth of the flight, from a report that only measured
/// it at ten metres.
///
/// A surface wind is not the wind at a thousand metres, and pretending it is
/// costs the one thing that makes flying a real airmass interesting. So the
/// reported wind is kept exactly as observed at the surface and a gradient wind
/// is put above it: stronger, and veered to the right in the northern sense, as
/// friction stops holding it back. That is an approximation of the Ekman spiral
/// rather than a measurement, and it is a far better guess than no shear at all.
fn wind_from_report(report: &MetarReport, layers: &[CloudLayer]) -> WindSpec {
    let observed = report.wind;
    let speed = observed.map_or(0.0, |wind| wind.speed);
    let direction = observed
        .and_then(|wind| wind.direction_deg)
        .unwrap_or(250.0);
    let gust = observed.and_then(|wind| wind.gust);

    // A gust group says outright how hard it is gusting; without one the
    // gustiness follows how convective the sky is.
    let convective = layers
        .iter()
        .any(|layer| layer.cloud_type.info().convection >= 0.75);
    let gustiness = match gust {
        Some(gust) if speed > 0.5 => clamp((gust / speed - 1.0) * 1.4, 0.1, 1.0),
        _ => {
            if convective {
                0.55
            } else {
                0.25
            }
        }
    };

    // `VRB`, or a reported variation range, is the report telling you outright
    // how much the direction moves.
    let mut variation = gustiness * 0.7;
    if let Some(wind) = observed {
        if wind.direction_deg.is_none() {
            variation = 0.85;
        } else if let (Some(from), Some(to)) = (wind.variable_from_deg, wind.variable_to_deg) {
            let span = (to - from).rem_euclid(360.0);
            variation = clamp(span / 120.0, 0.15, 1.0);
        }
    }

    WindSpec {
        layers: normalize_wind_layers(&[
            WindLayer {
                altitude_agl: WIND_REFERENCE_HEIGHT,
                direction_deg: direction,
                speed,
            },
            WindLayer {
                altitude_agl: 1200.0,
                direction_deg: (direction + 25.0) % 360.0,
                speed: speed * 1.75 + 1.5,
            },
            WindLayer {
                altitude_agl: 4000.0,
                direction_deg: (direction + 40.0) % 360.0,
                speed: speed * 2.4 + 4.0,
            },
        ]),
        gustiness,
        variation,
    }
}

/// Convenience: a raw report straight to a sky, or [`None`] if it will not
/// parse.
pub fn weather_state_from_raw_metar(
    raw: &str,
    options: &MetarDecodeOptions,
) -> Option<WeatherState> {
    let report = parse_metar(raw)?;
    Some(weather_state_from_metar(&report, options))
}
/// What to write into the report.
#[derive(Debug, Clone)]
pub struct MetarFormatOptions {
    /// Station identifier to write into the report.
    pub station: Option<String>,
    /// Observation time. The TypeScript defaults to "now"; the simulation core
    /// never reads the system clock, so the caller supplies the instant.
    pub observed_at: Instant,
}

/// Writes a sky back out as a report.
///
/// The round trip is not lossless — a report has no vocabulary for "the cloud
/// is 900 metres deep" — but it is faithful in everything a report *can* say,
/// which is what makes a generated or hand-built day something the pilot can
/// copy out, read, and paste back in.
pub fn format_metar(state: &WeatherState, options: &MetarFormatOptions) -> String {
    let mut parts: Vec<String> = vec!["METAR".to_string()];
    parts.push(
        options
            .station
            .clone()
            .or_else(|| state.station.clone())
            .unwrap_or_else(|| "ZZZZ".to_string()),
    );

    // The observation group is DDHHMMZ.
    let (_year, _month, day) = options.observed_at.calendar_date();
    let (hours, minutes) = options.observed_at.hour_minute();
    parts.push(format!("{day:02}{hours:02}{minutes:02}Z"));

    let surface = surface_wind(&state.wind);
    let knots = (surface.speed / KNOTS_TO_MS).round() as i64;
    if knots == 0 {
        parts.push("00000KT".to_string());
    } else {
        let gust = (knots as f64 * (1.0 + state.wind.gustiness * 0.75)).round() as i64;
        let direction = if state.wind.variation >= 0.8 {
            "VRB".to_string()
        } else {
            pad3(((surface.direction_deg / 10.0).round() * 10.0 % 360.0) as i64)
        };
        parts.push(format!(
            "{direction}{}{}KT",
            pad2(knots),
            if gust > knots + 4 {
                format!("G{}", pad2(gust))
            } else {
                String::new()
            }
        ));
    }

    let clear = state.layers.is_empty();
    let cavok = clear
        && state.visibility_m >= UNLIMITED_VISIBILITY
        && state.precipitation.kind == PrecipitationKind::None
        && !state.thunderstorm;

    if cavok {
        parts.push("CAVOK".to_string());
    } else {
        parts.push(if state.visibility_m >= UNLIMITED_VISIBILITY {
            "9999".to_string()
        } else {
            pad4(((state.visibility_m / 50.0).round() * 50.0).min(9998.0) as i64)
        });

        if let Some(weather) = format_present_weather(state) {
            parts.push(weather);
        }

        if clear {
            parts.push("NSC".to_string());
        } else {
            for layer in &state.layers {
                parts.push(format_layer(layer));
            }
        }
    }

    parts.push(format!(
        "{}/{}",
        format_temperature(state.temperature_c),
        format_temperature(state.dew_point_c)
    ));
    parts.push(format!("Q{}", pad4(state.pressure_hpa.round() as i64)));
    parts.join(" ")
}

fn format_present_weather(state: &WeatherState) -> Option<String> {
    let (kind, intensity, showers) = (
        state.precipitation.kind,
        state.precipitation.intensity,
        state.precipitation.showers,
    );
    if kind == PrecipitationKind::None {
        if state.thunderstorm {
            return Some("TS".to_string());
        }
        // Poor visibility with nothing falling is mist below a kilometre and
        // haze above it — which is exactly how an observer would report it.
        if state.visibility_m < 1000.0 {
            return Some("FG".to_string());
        }
        if state.visibility_m < 5000.0 {
            return Some("BR".to_string());
        }
        return None;
    }
    let prefix = if intensity >= 0.85 {
        "+"
    } else if intensity <= 0.45 {
        "-"
    } else {
        ""
    };
    let descriptor = if state.thunderstorm {
        "TS"
    } else if showers {
        "SH"
    } else {
        ""
    };
    let body = if kind == PrecipitationKind::Snow {
        "SN"
    } else {
        "RA"
    };
    Some(format!("{prefix}{descriptor}{body}"))
}

fn format_temperature(celsius: f64) -> String {
    // JS's `Math.round`, not Rust's: a half degree below zero rounds up in
    // JavaScript (`-1.5` becomes `-1`, written `M01`) and down here, where
    // `f64::round` would send it to `-2` and write `M02`.
    let rounded = js_round(celsius) as i64;
    if rounded < 0 {
        format!("M{}", pad2(-rounded))
    } else {
        pad2(rounded)
    }
}

fn pad2(value: i64) -> String {
    format!("{:02}", value.max(0))
}

fn pad3(value: i64) -> String {
    format!("{:03}", value.max(0))
}

fn pad4(value: i64) -> String {
    format!("{:04}", value.max(0))
}

/// The cloud groups of a sky, for a compact summary line.
pub fn format_cloud_groups(state: &WeatherState) -> String {
    if state.layers.is_empty() {
        return "NSC".to_string();
    }
    state
        .layers
        .iter()
        .map(format_layer)
        .collect::<Vec<_>>()
        .join(" ")
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::weather::{preset_weather, surface_wind, Weather};

    const ROUTINE: &str =
        "METAR LSZH 121620Z 25012G24KT 220V280 9999 -SHRA FEW018 SCT030CB BKN070 17/13 Q1009 NOSIG";

    #[test]
    fn a_routine_report_parses() {
        let report = parse_metar(ROUTINE).expect("a routine report parses");

        assert_eq!(
            report.station.as_deref(),
            Some("LSZH"),
            "the station comes out"
        );
        assert_eq!(report.day_of_month, Some(12), "and the time");
        assert_eq!(report.hour_utc, Some(16));
        let wind = report.wind.expect("wind");
        assert_eq!(wind.direction_deg, Some(250.0), "wind direction");
        assert!(
            (wind.speed - 12.0 * KNOTS_TO_MS).abs() < 1e-6,
            "wind speed in m/s"
        );
        assert!(
            (wind.gust.expect("gust") - 24.0 * KNOTS_TO_MS).abs() < 1e-6,
            "and the gust"
        );
        assert_eq!(wind.variable_from_deg, Some(220.0), "the variation range");
        assert_eq!(wind.variable_to_deg, Some(280.0));
        assert_eq!(
            report.visibility_m,
            Some(UNLIMITED_VISIBILITY),
            "9999 means ten kilometres or more"
        );
        assert_eq!(report.clouds.len(), 3, "three cloud groups");
        assert_eq!(
            report.clouds[1].cloud_type,
            Some(CloudType::Cumulonimbus),
            "and the CB is named as one"
        );
        assert_eq!(report.phenomena.len(), 1, "light showers of rain");
        assert_eq!(report.phenomena[0].descriptor.as_deref(), Some("SH"));
        assert_eq!(report.phenomena[0].intensity, -1);
        assert_eq!(
            report.temperature_c,
            Some(17.0),
            "temperature and dew point"
        );
        assert_eq!(report.dew_point_c, Some(13.0));
        assert_eq!(report.pressure_hpa, Some(1009.0), "and the QNH");
    }

    #[test]
    fn a_report_becomes_a_sky() {
        let report = parse_metar(ROUTINE).expect("parses");
        let state = weather_state_from_metar(&report, &MetarDecodeOptions::default());

        assert_eq!(
            state.source,
            WeatherSource::Metar,
            "it becomes a decoded sky"
        );
        assert_eq!(state.layers.len(), 3, "with all three decks");
        assert!(
            (state.layers[0].base_agl - 1800.0 * FEET_TO_METRES).abs() < 1.0,
            "bases convert from hundreds of feet"
        );
        assert!(state.thunderstorm, "a CB in the report means thunder");
        assert_eq!(
            state.precipitation.kind,
            PrecipitationKind::Rain,
            "and showers of rain are showers of rain"
        );
        assert!(state.precipitation.showers);
        assert!(
            state.wind.layers.len() > 1,
            "a surface wind is given a gradient wind above it"
        );
        assert!(
            state.wind.layers[1].speed > state.wind.layers[0].speed,
            "which blows harder than the surface does"
        );
        assert!(
            (0.1..=1.0).contains(&state.wind.gustiness),
            "the gust group sets the gustiness"
        );
        assert_eq!(
            state.preset,
            Weather::Storm,
            "and the day is filed as a storm"
        );
    }

    #[test]
    fn the_station_step_between_the_two_grounds_moves_the_bases() {
        let report = parse_metar(ROUTINE).expect("parses");

        // Cloud reported over a sea-level field, flown from a ridge two
        // kilometres up, has to end up above the ridge rather than inside it.
        let shifted = weather_state_from_metar(
            &report,
            &MetarDecodeOptions {
                station_elevation_offset: Some(-1500.0),
            },
        );
        assert!(
            (shifted.layers[0].base_agl - (1800.0 * FEET_TO_METRES + 1500.0)).abs() < 1.0,
            "a station below the mission lifts the bases with it"
        );

        // And the other way round: a report from an aerodrome down in the
        // valley, flown from the ridge above it, describes cloud the pilot is
        // looking *down* on — the deck ends up below the launch point, which is
        // where a deck in the valley actually is.
        let from_below = weather_state_from_metar(
            &report,
            &MetarDecodeOptions {
                station_elevation_offset: Some(2000.0),
            },
        );
        assert!(
            (from_below.layers[0].base_agl - (1800.0 * FEET_TO_METRES - 2000.0)).abs() < 1.0,
            "a station above the mission drops the bases below the launch point"
        );
        assert!(
            from_below.layers[0].base_agl < 0.0,
            "which is where a deck in the valley actually is"
        );
    }

    #[test]
    fn the_awkward_reports() {
        let cavok = parse_metar("EGLL 021150Z 27008KT CAVOK 21/09 Q1024").expect("CAVOK parses");
        assert!(cavok.cavok, "CAVOK is recognised");
        assert_eq!(
            cavok.visibility_m,
            Some(UNLIMITED_VISIBILITY),
            "and means you can see as far as it goes"
        );
        let cavok_sky = weather_state_from_metar(&cavok, &MetarDecodeOptions::default());
        assert!(
            cavok_sky.layers.is_empty(),
            "with nothing in the sky at all"
        );

        let snowy = weather_state_from_raw_metar(
            "METAR ENGM 151220Z 03015G28KT 1200 +SN VV004 M03/M05 Q0998",
            &MetarDecodeOptions::default(),
        )
        .expect("a snowy obscured sky parses");
        assert_eq!(
            snowy.precipitation.kind,
            PrecipitationKind::Snow,
            "heavy snow"
        );
        assert!(snowy.precipitation.intensity > 0.8, "is heavy snow");
        assert!(
            !snowy.layers.is_empty(),
            "a vertical visibility still gives something to fly into"
        );
        assert_eq!(
            snowy.preset,
            Weather::Fog,
            "1200 m of visibility is a fog day"
        );

        let american =
            parse_metar("KJFK 201551Z 30015KT 10SM FEW045 BKN250 M02/M11 A3005").expect("parses");
        assert!(
            (american.visibility_m.expect("vis") - 10.0 * 1609.344).abs() < 1.0,
            "statute miles convert to metres"
        );
        assert!(
            (american.pressure_hpa.expect("hPa") - 1017.6).abs() < 1.0,
            "and inches of mercury to hPa"
        );
        assert_eq!(
            american.temperature_c,
            Some(-2.0),
            "a minus temperature is a minus temperature"
        );

        let variable =
            parse_metar("LOWI 010650Z VRB03KT 4000 BR SCT004 BKN012 02/02 Q1021").expect("parses");
        let variable_sky = weather_state_from_metar(&variable, &MetarDecodeOptions::default());
        assert!(
            variable_sky.wind.variation > 0.6,
            "a variable wind wanders a great deal"
        );
        assert_eq!(
            variable_sky.layers[0].cloud_type,
            CloudType::Stratus,
            "low, solid cloud with no genus reported is inferred as stratus"
        );

        assert!(parse_metar("").is_none(), "nothing is not a report");
        assert!(parse_metar("hello there").is_none(), "and neither is prose");
        assert!(
            parse_metar("metar lszh 121620z 25012kt 9999 few018 17/13 q1009").is_some(),
            "but a report in lower case is still a report"
        );
    }

    #[test]
    fn a_negative_temperature_keeps_the_javascript_rounding() {
        // JS's `Math.round` sends halves toward positive infinity, so -1.5 °C
        // is written `M01` and -0.5 °C as `00`; Rust's `f64::round` would send
        // both away from zero and write `M02` and `M01`. The group is built
        // through the same path a report uses, so the whole line is checked.
        let mut cold = preset_weather(Weather::Clear);
        cold.layers = Vec::new();
        cold.temperature_c = -1.5;
        cold.dew_point_c = -2.5;
        let written = format_metar(
            &cold,
            &MetarFormatOptions {
                station: Some("ENGM".to_string()),
                observed_at: Instant::from_calendar(2026, 3, 12).plus_minutes(12.0 * 60.0),
            },
        );
        assert!(
            written.contains("M01/M02"),
            "halves below zero round toward zero's side, as JavaScript does: {written}"
        );

        let mut barely_below = preset_weather(Weather::Clear);
        barely_below.layers = Vec::new();
        barely_below.temperature_c = -0.5;
        barely_below.dew_point_c = -0.5;
        let written = format_metar(
            &barely_below,
            &MetarFormatOptions {
                station: Some("ENGM".to_string()),
                observed_at: Instant::from_calendar(2026, 3, 12).plus_minutes(12.0 * 60.0),
            },
        );
        assert!(
            written.contains("00/00"),
            "and half a degree below zero is not a below-zero degree: {written}"
        );
    }

    #[test]
    fn a_sky_writes_itself_back_out_as_a_report() {
        let written = format_metar(
            &preset_weather(Weather::Storm),
            &MetarFormatOptions {
                station: Some("LSZH".to_string()),
                // 16:20 UTC exactly — built from whole minutes, because
                // 20/60 is not an exact binary fraction.
                observed_at: Instant::from_calendar(2026, 3, 12).plus_minutes(16.0 * 60.0 + 20.0),
            },
        );
        assert!(
            written.starts_with("METAR LSZH 121620Z"),
            "the header is right ({written})"
        );
        assert!(written.contains("TS"), "a storm says so");
        assert!(
            written.rsplit(' ').next().is_some_and(|group| {
                group.starts_with('Q')
                    && group.len() == 5
                    && group[1..].bytes().all(|b| b.is_ascii_digit())
            }),
            "and it ends with the QNH: {written}"
        );

        // The round trip is not lossless — a report cannot say how deep a deck
        // is — but everything a report *can* say has to survive it.
        let back = weather_state_from_raw_metar(&written, &MetarDecodeOptions::default())
            .expect("what was written can be read again");
        let storm = preset_weather(Weather::Storm);
        assert!(back.thunderstorm, "the thunder survives");
        assert_eq!(
            back.layers.len(),
            storm.layers.len(),
            "and so does every deck"
        );
        assert!(
            (back.temperature_c - storm.temperature_c).abs() < 1.0,
            "and the temperature"
        );
        assert!(
            (surface_wind(&back.wind).speed - surface_wind(&storm.wind).speed).abs() < 0.6,
            "and the surface wind, to the knot it was rounded to"
        );

        let mut clear_sky = preset_weather(Weather::Clear);
        clear_sky.layers = Vec::new();
        let clear = format_metar(
            &clear_sky,
            &MetarFormatOptions {
                station: Some("LSGG".to_string()),
                observed_at: Instant::from_calendar(2026, 3, 12),
            },
        );
        assert!(
            clear.contains("CAVOK"),
            "an empty, unlimited sky is CAVOK ({clear})"
        );
    }

    #[test]
    fn the_cloud_groups_write_themselves() {
        let storm = preset_weather(Weather::Storm);
        let groups = format_cloud_groups(&storm);
        assert!(!groups.is_empty(), "a sky has groups to show");
        let mut clear_sky = preset_weather(Weather::Clear);
        clear_sky.layers = Vec::new();
        assert_eq!(
            format_cloud_groups(&clear_sky),
            "NSC",
            "an empty sky is NSC"
        );
    }
}
