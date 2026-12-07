//! Choosing a place to fly from, as plain numbers.
//!
//! Ported from `src/sim/geo/placePicker.ts`.
//!
//! The globe the player rotates is Cesium's, but every decision made on it is
//! ordinary arithmetic: what a picked point is called, whether something typed
//! into the search box is a coordinate pair rather than a place name, which
//! start altitudes are allowed, and where the ring drawn around the chosen
//! spot goes. All of that lives here, free of Cesium and of the DOM.

use std::f64::consts::PI;

use regex::Regex;

use crate::geo::locations::{is_valid_latitude, is_valid_longitude};
use crate::geo::wgs84::haversine_metres;

/// A point on the globe: degrees of latitude and longitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint {
    pub latitude: f64,
    pub longitude: f64,
}

/// A point that carries a name: a search hit, a bookmark, or a picked spot.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedPlace {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

/// Start height above the ground. The floor keeps a launch clear of trees and
/// masts the terrain height field knows nothing about; the ceiling is high
/// enough for a mountain start and low enough to still be a wing rather than
/// a satellite.
///
/// The default sits on that floor: a model is flown at the height a model is
/// actually flown at, and a flight that opens a few hundred metres up has to
/// be brought back down before any of it looks like one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnAltitudeLimits {
    pub minimum: f64,
    pub maximum: f64,
    pub default: f64,
}

pub const SPAWN_ALTITUDE_LIMITS: SpawnAltitudeLimits = SpawnAltitudeLimits {
    minimum: 50.0,
    maximum: 3000.0,
    default: 50.0,
};

pub const SPAWN_ALTITUDE_PRESETS: &[f64] = &[50.0, 100.0, 200.0, 500.0, 1000.0];

/// Which way the aircraft is pointing when the flight begins, degrees from
/// north. North is the default because a start point picked off a top-down
/// map is read north-up, and everything laid out around the start — the
/// pilot, the formation leader, the race grid — is turned with it.
pub const DEFAULT_START_HEADING_DEG: f64 = 0.0;

/// The eight compass points, offered as one click each.
pub const START_HEADING_PRESETS: &[f64] = &[0.0, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];

/// The sixteen-point compass rose, from north, clockwise.
const COMPASS_POINTS: [&str; 16] = [
    "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW", "NW",
    "NNW",
];

/// How close a picked point has to be to a named place before it inherits
/// that name. Wide enough that clicking around a city still reads as the
/// city, narrow enough that the next valley is reported as coordinates
/// instead.
pub const NAMED_PLACE_RADIUS_METRES: f64 = 25_000.0;

/// Metres per degree of latitude, near enough for a marker ring.
const METRES_PER_DEGREE: f64 = 111_320.0;

/// Wraps a heading into `[0, 360)`, exclusive of 360.
///
/// Headings arrive off a slider that runs past the ends, out of arithmetic
/// that added a turn, and out of saved state that predates the control
/// entirely — all three have to come back as a compass bearing. An
/// unparsable heading falls back to the default.
pub fn normalise_heading(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return DEFAULT_START_HEADING_DEG;
    }
    let wrapped = (degrees % 360.0 + 360.0) % 360.0;
    // Zero never comes back negative.
    if wrapped == 0.0 && wrapped.is_sign_negative() {
        0.0
    } else {
        wrapped
    }
}

/// The same thing in whole degrees, which is what a start heading is stored
/// as. Rounded, then wrapped again: 359.7 rounds to 360, which is north
/// rather than a heading one degree past the end of the compass.
pub fn clamp_start_heading(degrees: f64) -> f64 {
    normalise_heading(normalise_heading(degrees).round())
}

/// The compass point a heading falls on: 0 is N, 90 is E, 200 is SSW.
pub fn compass_point(degrees: f64) -> &'static str {
    let index = (normalise_heading(degrees) / 22.5).round() as usize % 16;
    COMPASS_POINTS[index]
}

/// A heading as it is read out loud: `045° NE`.
pub fn format_heading(degrees: f64) -> String {
    let heading = clamp_start_heading(degrees);
    format!("{:03}° {}", heading as i32, compass_point(heading))
}

/// Clamps a latitude into `[-90, 90]`; an unparsable value becomes zero.
pub fn clamp_latitude(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return 0.0;
    }
    degrees.clamp(-90.0, 90.0)
}

/// Clamps a spawn altitude into whole metres inside the allowed range; an
/// unparsable altitude falls back to the default.
pub fn clamp_spawn_altitude(metres: f64) -> f64 {
    if !metres.is_finite() {
        return SPAWN_ALTITUDE_LIMITS.default;
    }
    metres
        .round()
        .clamp(SPAWN_ALTITUDE_LIMITS.minimum, SPAWN_ALTITUDE_LIMITS.maximum)
}

/// Wraps a longitude into `-180..180`, which is what a dragged globe hands
/// back. The antimeridian is one meridian with two names; reporting it as 180
/// East keeps a formatted coordinate from reading as 180 West.
pub fn normalise_longitude(degrees: f64) -> f64 {
    if !degrees.is_finite() {
        return 0.0;
    }
    let wrapped = ((degrees + 180.0) % 360.0 + 360.0) % 360.0 - 180.0;
    if wrapped == -180.0 {
        return 180.0;
    }
    if wrapped == 0.0 && wrapped.is_sign_negative() {
        0.0
    } else {
        wrapped
    }
}

/// A point a given bearing and distance from another one.
///
/// The same plane approximation as the marker ring, and right for the same
/// reason: it draws the needle that says which way the flight starts off, a
/// few hundred metres long.
pub fn point_along_heading(centre: GeoPoint, heading_deg: f64, metres: f64) -> GeoPoint {
    let latitude = clamp_latitude(centre.latitude);
    let longitude = normalise_longitude(centre.longitude);
    let heading = normalise_heading(heading_deg) * PI / 180.0;
    let latitude_span = (metres * heading.cos()) / METRES_PER_DEGREE;
    let cosine = (latitude * PI / 180.0).cos().max(1e-6);
    let longitude_span =
        ((metres * heading.sin()) / METRES_PER_DEGREE / cosine).clamp(-180.0, 180.0);
    GeoPoint {
        latitude: clamp_latitude(latitude + latitude_span),
        longitude: normalise_longitude(longitude + longitude_span),
    }
}

/// Formats a latitude with hemisphere suffix, e.g. `46.5375° N`.
pub fn format_latitude(degrees: f64, digits: usize) -> String {
    let value = clamp_latitude(degrees);
    format!(
        "{:.*}° {}",
        digits,
        value.abs(),
        if value < 0.0 { "S" } else { "N" }
    )
}

/// Formats a longitude with hemisphere suffix, e.g. `7.9625° E`.
pub fn format_longitude(degrees: f64, digits: usize) -> String {
    let value = normalise_longitude(degrees);
    format!(
        "{:.*}° {}",
        digits,
        value.abs(),
        if value < 0.0 { "W" } else { "E" }
    )
}

/// Formats a coordinate pair, e.g. `46.5375° N, 7.9625° E`.
pub fn format_coordinates(latitude: f64, longitude: f64, digits: usize) -> String {
    format!(
        "{}, {}",
        format_latitude(latitude, digits),
        format_longitude(longitude, digits)
    )
}

/// The first line of a geocoder's display name.
///
/// Results come back as "Zurich, Zurich, Switzerland" — correct, and far too
/// long for a HUD readout. The head of the address is the place itself.
pub fn short_place_name(display_name: &str, maximum: usize) -> String {
    let head = display_name.split(',').next().unwrap_or("").trim();
    let name = if head.is_empty() {
        display_name.trim()
    } else {
        head
    };
    if name.chars().count() <= maximum {
        return name.to_string();
    }
    let truncated: String = name.chars().take(maximum - 1).collect();
    format!("{}…", truncated.trim_end())
}

/// What to call a point the player clicked.
///
/// Clicking somewhere near a place that was just searched for, or a bookmark
/// just flown to, keeps that name — a spot picked over Zurich is still
/// Zurich. Anywhere else is honestly reported as its coordinates rather than
/// borrowing the name of something a hundred kilometres away.
pub fn place_name_for_pick(
    point: GeoPoint,
    reference: Option<&NamedPlace>,
    radius_metres: f64,
) -> String {
    if let Some(reference) = reference {
        let distance = haversine_metres(
            point.latitude,
            point.longitude,
            reference.latitude,
            reference.longitude,
        );
        let name = reference.name.trim();
        if distance <= radius_metres && !name.is_empty() {
            return name.to_string();
        }
    }
    format_coordinates(point.latitude, point.longitude, 4)
}

/// One half of a coordinate pair: an optional hemisphere letter on either
/// side of a signed degree value, with optional minutes and seconds after it.
const HALF: &str =
    r"([NSEW])?\s*([+-]?\d+(?:\.\d+)?)(?:\s+(\d+(?:\.\d+)?))?(?:\s+(\d+(?:\.\d+)?))?\s*([NSEW])?";

fn pair_regex() -> &'static Regex {
    // Built once: the search box calls this on every keystroke.
    static PAIR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    PAIR.get_or_init(|| {
        Regex::new(&format!("(?i)^{HALF}[\\s,;/]+{HALF}$")).expect("coordinate pair regex compiles")
    })
}

#[derive(Debug, Clone, Copy)]
struct Angle {
    value: f64,
    hemisphere: Option<char>,
}

fn to_angle(
    prefix: Option<&str>,
    degrees: Option<&str>,
    minutes: Option<&str>,
    seconds: Option<&str>,
    suffix: Option<&str>,
) -> Option<Angle> {
    let degrees = degrees?;
    let prefix = prefix.and_then(|s| s.chars().next());
    let suffix = suffix.and_then(|s| s.chars().next());
    // A hemisphere on both ends is a contradiction, not a coordinate.
    if prefix.is_some() && suffix.is_some() {
        return None;
    }
    let hemisphere = prefix.or(suffix).map(|c| c.to_ascii_uppercase());
    let whole: f64 = degrees.parse().ok()?;
    if !whole.is_finite() {
        return None;
    }
    let minute: f64 = minutes.map(|m| m.parse().ok()).unwrap_or(Some(0.0))?;
    let second: f64 = seconds.map(|s| s.parse().ok()).unwrap_or(Some(0.0))?;
    if !minute.is_finite() || !second.is_finite() || minute >= 60.0 || second >= 60.0 {
        return None;
    }
    // Degrees, minutes and seconds only make sense read outward from zero, so
    // the sign is applied once, after the fractional parts are added on.
    let magnitude = whole.abs() + minute / 60.0 + second / 3600.0;
    let negative = whole < 0.0 || matches!(hemisphere, Some('S') | Some('W'));
    Some(Angle {
        value: if negative { -magnitude } else { magnitude },
        hemisphere,
    })
}

/// Reads a coordinate pair out of the search box.
///
/// The search field is a place-name search first, but a pair of coordinates
/// is something people paste — out of Google Maps, off a chart, out of a
/// flight log — and asking a geocoder to look up "46.5375, 7.9625" is a
/// request that did not need making. Decimal degrees, degrees and minutes,
/// and full degrees/minutes/seconds are all accepted, with or without
/// hemisphere letters, in either order when the letters say which is which.
///
/// Returns `None` for anything that is not unambiguously a coordinate pair,
/// so the caller can fall back to a geocoder lookup.
pub fn parse_coordinate_query(query: &str) -> Option<GeoPoint> {
    // Degree, minute and second marks are separators, not data.
    let cleaned: String = query
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '°' | 'º' | '′' | '″' | '\'' | '"' | '’') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let cleaned: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return None;
    }

    let caps = pair_regex().captures(&cleaned)?;
    let group = |i: usize| caps.get(i).map(|m| m.as_str());

    let first = to_angle(group(1), group(2), group(3), group(4), group(5))?;
    let second = to_angle(group(6), group(7), group(8), group(9), group(10))?;

    // Hemisphere letters, when present, decide which half is which — pasted
    // coordinates are not always latitude first.
    let first_is_longitude = matches!(first.hemisphere, Some('E') | Some('W'))
        || matches!(second.hemisphere, Some('N') | Some('S'));
    let (latitude, longitude) = if first_is_longitude {
        (second, first)
    } else {
        (first, second)
    };

    // A letter that contradicts the axis it landed on is a typo, not a
    // location.
    if matches!(latitude.hemisphere, Some('E') | Some('W')) {
        return None;
    }
    if matches!(longitude.hemisphere, Some('N') | Some('S')) {
        return None;
    }

    if !is_valid_latitude(latitude.value) || !is_valid_longitude(longitude.value) {
        return None;
    }

    Some(GeoPoint {
        latitude: latitude.value,
        longitude: longitude.value,
    })
}

/// A ring of points around a centre, for the marker drawn on the ground.
///
/// A plane approximation is right here and a geodesic would not be: the ring
/// is a few hundred metres across and only has to look circular. The longitude
/// scale is clamped near the poles, where a metre is a great many degrees.
pub fn ring_around_degrees(centre: GeoPoint, radius_metres: f64, segments: usize) -> Vec<GeoPoint> {
    let count = segments.max(3);
    let latitude = clamp_latitude(centre.latitude);
    let longitude = normalise_longitude(centre.longitude);
    let latitude_span = radius_metres / METRES_PER_DEGREE;
    let cosine = (latitude * PI / 180.0).cos().max(1e-6);
    let longitude_span = (latitude_span / cosine).min(180.0);

    (0..count)
        .map(|index| {
            let angle = (index as f64 / count as f64) * PI * 2.0;
            GeoPoint {
                latitude: clamp_latitude(latitude + angle.cos() * latitude_span),
                longitude: normalise_longitude(longitude + angle.sin() * longitude_span),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    #[test]
    fn longitudes_wrap_onto_the_map() {
        // Longitudes come off a dragged globe unwrapped: the camera can be
        // spun past the date line any number of times.
        assert_close(
            normalise_longitude(190.0),
            -170.0,
            1e-12,
            "190 wraps to -170",
        );
        assert_close(
            normalise_longitude(-190.0),
            170.0,
            1e-12,
            "-190 wraps to 170",
        );
        assert_close(
            normalise_longitude(720.0 + 45.0),
            45.0,
            1e-12,
            "two turns wrap away",
        );
        assert_close(normalise_longitude(180.0), 180.0, 1e-12, "180 stays on 180");
        assert_close(
            normalise_longitude(-180.0),
            180.0,
            1e-12,
            "the antimeridian reads east",
        );
        assert!(
            !(normalise_longitude(0.0).is_sign_negative()),
            "zero never comes back negative"
        );
    }

    #[test]
    fn spawn_altitudes_are_floored_capped_and_whole() {
        assert_eq!(clamp_spawn_altitude(10.0), SPAWN_ALTITUDE_LIMITS.minimum);
        assert_eq!(clamp_spawn_altitude(99999.0), SPAWN_ALTITUDE_LIMITS.maximum);
        assert_eq!(clamp_spawn_altitude(312.4), 312.0);
        assert_eq!(
            clamp_spawn_altitude(f64::NAN),
            SPAWN_ALTITUDE_LIMITS.default,
            "an unparsable altitude falls back to the default"
        );

        // A flight opens where a model is actually flown rather than a few
        // hundred metres up, and the number offered is one the pilot can
        // click back to after moving the slider.
        assert_eq!(SPAWN_ALTITUDE_LIMITS.default, 50.0);
        assert_eq!(SPAWN_ALTITUDE_LIMITS.default, SPAWN_ALTITUDE_LIMITS.minimum);
        assert!(
            SPAWN_ALTITUDE_PRESETS.contains(&SPAWN_ALTITUDE_LIMITS.default),
            "the default start height is one of the presets"
        );
        assert!(
            SPAWN_ALTITUDE_PRESETS
                .iter()
                .all(
                    |m| (SPAWN_ALTITUDE_LIMITS.minimum..=SPAWN_ALTITUDE_LIMITS.maximum).contains(m)
                ),
            "every start-height preset is inside the range"
        );
    }

    #[test]
    fn coordinates_format_with_hemisphere() {
        assert_eq!(
            format_coordinates(46.5375, 7.9625, 4),
            "46.5375° N, 7.9625° E"
        );
        assert_eq!(
            format_coordinates(-33.8688, -151.2093, 2),
            "33.87° S, 151.21° W"
        );
    }

    #[test]
    fn display_names_are_cut_down_and_truncated() {
        assert_eq!(
            short_place_name("Zurich, Zurich, Switzerland", 40),
            "Zurich"
        );
        assert_eq!(short_place_name("Porto", 40), "Porto");
        assert_eq!(short_place_name(&"A".repeat(80), 40).chars().count(), 40);
    }

    #[test]
    fn coordinate_pairs_parse_without_the_geocoder() {
        for (query, latitude, longitude) in [
            ("46.5375, 7.9625", 46.5375, 7.9625),
            ("46.5375 7.9625", 46.5375, 7.9625),
            ("-33.8688,151.2093", -33.8688, 151.2093),
            ("46.5375N 7.9625E", 46.5375, 7.9625),
            ("7.9625E, 46.5375N", 46.5375, 7.9625),
            ("N 46.5375, W 7.9625", 46.5375, -7.9625),
            ("46° 32' 15\" N, 7° 57' 45\" E", 46.5375, 7.9625),
            ("S33 52 7.7, E151 12 33.5", -33.868806, 151.209306),
        ] {
            let parsed = parse_coordinate_query(query);
            assert!(parsed.is_some(), "\"{query}\" parses as a coordinate pair");
            let parsed = parsed.unwrap();
            assert_close(parsed.latitude, latitude, 1e-4, "\"{query}\" latitude");
            assert_close(parsed.longitude, longitude, 1e-4, "\"{query}\" longitude");
        }

        for query in [
            "Zurich",
            "New York",
            "",
            "46.5375",
            "95.0, 7.9625",
            "46.5375, 200.0",
            "46.5375N, 7.9625N",
            "Bern 3011",
        ] {
            assert!(
                parse_coordinate_query(query).is_none(),
                "\"{query}\" is left to the geocoder"
            );
        }
    }

    #[test]
    fn picks_near_a_search_keep_its_name() {
        let zurich = NamedPlace {
            name: "Zurich".to_string(),
            latitude: 47.3769,
            longitude: 8.5417,
        };
        assert_eq!(
            place_name_for_pick(
                GeoPoint {
                    latitude: 47.39,
                    longitude: 8.52
                },
                Some(&zurich),
                NAMED_PLACE_RADIUS_METRES
            ),
            "Zurich",
            "a pick over the searched city keeps its name"
        );
        assert_eq!(
            place_name_for_pick(
                GeoPoint {
                    latitude: 46.9481,
                    longitude: 7.4474
                },
                Some(&zurich),
                NAMED_PLACE_RADIUS_METRES
            ),
            format_coordinates(46.9481, 7.4474, 4),
            "a pick 100 km away is reported as coordinates"
        );
        assert_eq!(
            place_name_for_pick(
                GeoPoint {
                    latitude: 12.0,
                    longitude: 34.0
                },
                None,
                NAMED_PLACE_RADIUS_METRES
            ),
            format_coordinates(12.0, 34.0, 4),
            "a pick with nothing searched is reported as coordinates"
        );
    }

    #[test]
    fn marker_rings_are_rings() {
        let centre = GeoPoint {
            latitude: 46.5375,
            longitude: 7.9625,
        };
        let ring = ring_around_degrees(centre, 250.0, 32);
        assert_eq!(ring.len(), 32, "the ring has the requested segment count");
        for point in &ring {
            let distance = haversine_metres(
                centre.latitude,
                centre.longitude,
                point.latitude,
                point.longitude,
            );
            assert_close(distance, 250.0, 3.0, "every ring point sits on the radius");
        }
        for point in ring_around_degrees(
            GeoPoint {
                latitude: 89.999,
                longitude: 10.0,
            },
            5000.0,
            64,
        ) {
            assert!(
                (-180.0..=180.0).contains(&point.longitude),
                "a polar ring stays on the map"
            );
            assert!(
                (-90.0..=90.0).contains(&point.latitude),
                "a polar ring stays on the planet"
            );
        }
    }

    #[test]
    fn start_headings_wrap_and_read() {
        // A heading is a bearing: it comes off a control that runs past the
        // ends, out of arithmetic that added a turn, and out of state that
        // never had one.
        assert_eq!(normalise_heading(360.0), 0.0, "a full turn is north");
        assert_eq!(
            normalise_heading(-90.0),
            270.0,
            "a negative bearing wraps west"
        );
        assert_eq!(normalise_heading(725.0), 5.0, "two turns wrap away");
        assert_eq!(
            normalise_heading(f64::NAN),
            DEFAULT_START_HEADING_DEG,
            "an unparsable heading falls back to the default"
        );
        assert!(
            !normalise_heading(-0.0).is_sign_negative(),
            "zero never comes back negative"
        );
        assert_eq!(
            clamp_start_heading(44.6),
            45.0,
            "a start heading is whole degrees"
        );
        assert_eq!(
            clamp_start_heading(359.7),
            0.0,
            "rounding past the end wraps to north"
        );

        assert_eq!(compass_point(0.0), "N", "zero is north");
        assert_eq!(compass_point(90.0), "E", "ninety is east");
        assert_eq!(compass_point(200.0), "SSW", "the rose has sixteen points");
        assert_eq!(compass_point(359.0), "N", "the rose closes on north");
        assert_eq!(format_heading(45.0), "045° NE");
        assert_eq!(format_heading(-1.0), "359° N");
    }

    #[test]
    fn heading_needles_point_where_they_say() {
        let from = GeoPoint {
            latitude: 46.5375,
            longitude: 7.9625,
        };
        for (heading, name) in [
            (0.0, "north"),
            (90.0, "east"),
            (180.0, "south"),
            (270.0, "west"),
        ] {
            let point = point_along_heading(from, heading, 1200.0);
            assert_close(
                haversine_metres(
                    from.latitude,
                    from.longitude,
                    point.latitude,
                    point.longitude,
                ),
                1200.0,
                12.0,
                &format!("a needle {name} is the length asked for"),
            );
        }
        let north = point_along_heading(from, 0.0, 1000.0);
        assert!(north.latitude > from.latitude);
        assert!(
            (north.longitude - from.longitude).abs() < 1e-9,
            "north is straight up the meridian"
        );
        let east = point_along_heading(from, 90.0, 1000.0);
        assert!(east.longitude > from.longitude);
        assert!(
            (east.latitude - from.latitude).abs() < 1e-9,
            "east is straight along the parallel"
        );

        // Out of a start point beside the date line, a needle east stays on
        // the map.
        let edge = point_along_heading(
            GeoPoint {
                latitude: 0.0,
                longitude: 179.995,
            },
            90.0,
            2000.0,
        );
        assert!(
            (-180.0..=180.0).contains(&edge.longitude),
            "a needle over the antimeridian stays on the map"
        );
    }
}
