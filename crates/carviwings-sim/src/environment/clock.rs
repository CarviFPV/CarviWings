//! The date and time a flight is made at.
//!
//! Ported from `src/sim/environment/clock.ts`.
//!
//! Everything the light does follows from where the sun is, and where the sun
//! is follows from three things: the place, the day of the year and the time.
//! The time-of-day presets fix the last two — they put the clock at a solar
//! hour on today's date and leave it there — which is exactly what "fly it at
//! dusk" wants and no use at all for flying a real December afternoon at 47
//! north, where the sun is already on the horizon at three.
//!
//! So a mission may carry a clock instead: a calendar date and a time of day,
//! read either as the local time at the launch site or as UTC. That instant is
//! what the scene clock is set to, and the sun is then wherever it really was
//! over that place at that moment.
//!
//! **Local** here is standard time for the site's longitude — one hour per
//! fifteen degrees, rounded to the nearest hour. That is the zone a clock on
//! the ground keeps across most of the world, but it is a geometric answer to
//! a political question: no daylight saving, and no allowance for the countries
//! that draw the boundary somewhere else or sit on a half-hour offset. The
//! worst case is half an hour of sun, and UTC is always there for anyone who
//! wants the instant stated exactly.

use crate::math::scalar::clamp;
use crate::time::{days_from_civil, CalendarDay, Instant};

/// Whether a clock setting is read as local time at the site, or as UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeZone {
    #[default]
    Local,
    Utc,
}

impl TimeZone {
    /// The label storage carries.
    pub const fn label(self) -> &'static str {
        match self {
            TimeZone::Local => "LOCAL",
            TimeZone::Utc => "UTC",
        }
    }

    /// The zone a stored label names, or [`None`] for anything else.
    pub fn from_label(label: &str) -> Option<Self> {
        if label.eq_ignore_ascii_case("LOCAL") {
            Some(TimeZone::Local)
        } else if label.eq_ignore_ascii_case("UTC") {
            Some(TimeZone::Utc)
        } else {
            None
        }
    }
}

/// A mission's clock: a calendar date and a time of day, in a chosen zone.
#[derive(Debug, Clone, PartialEq)]
pub struct MissionClock {
    /// The calendar date in the chosen zone, as `YYYY-MM-DD`.
    pub date: String,
    /// The time of day in the chosen zone, in minutes past midnight.
    pub minutes: f64,
    /// How `date` and `minutes` are to be read.
    pub zone: TimeZone,
}

pub const MINUTES_PER_DAY: f64 = 1440.0;

/// JavaScript's `Math.round`: the nearest integer, halves toward positive
/// infinity. Rust's [`f64::round`] breaks the tie the other way, and the
/// zones below are exactly the kind of number that hits a half.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// The whole-hour zone the given longitude sits in.
///
/// The date line is the reason for the clamp: a longitude that has wandered
/// past +/-180 still has to come back with an offset a clock could show.
pub fn zone_offset_hours(longitude: f64) -> f64 {
    // JavaScript's `%` keeps the dividend's sign, and so does Rust's.
    let mut lon = longitude % 360.0;
    if lon > 180.0 {
        lon -= 360.0;
    }
    if lon < -180.0 {
        lon += 360.0;
    }
    clamp(js_round(lon / 15.0), -12.0, 14.0)
}

/// Hours to add to UTC to get the clock the pilot is setting.
pub fn offset_hours_for(zone: TimeZone, longitude: f64) -> f64 {
    match zone {
        TimeZone::Utc => 0.0,
        TimeZone::Local => zone_offset_hours(longitude),
    }
}

pub fn clamp_minutes(minutes: f64) -> f64 {
    if !minutes.is_finite() {
        return 0.0;
    }
    clamp(js_round(minutes), 0.0, MINUTES_PER_DAY - 1.0)
}
/// `YYYY-MM-DD`, or [`None`] when the text is not a date that exists.
pub fn parse_date(text: &str) -> Option<CalendarDay> {
    // The same shape the TypeScript regex enforces: four digits, a dash, two
    // digits, a dash, two digits — and nothing else.
    let text = text.trim();
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    for &i in &[0usize, 1, 2, 3, 5, 6, 8, 9] {
        if !bytes[i].is_ascii_digit() {
            return None;
        }
    }
    let year: i32 = text.get(0..4)?.parse().ok()?;
    let month: u32 = text.get(5..7)?.parse().ok()?;
    let day: u32 = text.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // The 31st of February parses and is still not a day: rebuilding it and
    // reading it back is what catches the ones the ranges let through.
    let wanted = CalendarDay { year, month, day };
    if Instant::from_calendar(year, month, day).calendar_day() != wanted {
        return None;
    }
    Some(wanted)
}

/// `YYYY-MM-DD`, the way the date field wants it.
pub fn format_date(day: CalendarDay) -> String {
    format!("{:04}-{:02}-{:02}", day.year, day.month, day.day)
}

/// `HH:MM`, the way a time field wants it.
pub fn format_clock_time(minutes: f64) -> String {
    let total = clamp_minutes(minutes);
    let hours = (total / 60.0).floor() as i64;
    format!("{:02}:{:02}", hours, (total % 60.0) as i64)
}

/// Minutes past midnight from `HH:MM`, or [`None`] when it is not a time.
pub fn parse_clock_time(text: &str) -> Option<f64> {
    let text = text.trim();
    let colon = text.find(':')?;
    let hours_text = &text[..colon];
    let minutes_text = &text[colon + 1..];
    if hours_text.is_empty()
        || hours_text.len() > 2
        || minutes_text.len() != 2
        || !hours_text.bytes().all(|b| b.is_ascii_digit())
        || !minutes_text.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hours: f64 = hours_text.parse().ok()?;
    let minutes: f64 = minutes_text.parse().ok()?;
    if hours > 23.0 || minutes > 59.0 {
        return None;
    }
    Some(hours * 60.0 + minutes)
}

/// `+02:00`, the way an offset is written down.
pub fn format_offset(hours: f64) -> String {
    let sign = if hours < 0.0 { '-' } else { '+' };
    let magnitude = hours.abs();
    let whole = magnitude.floor() as i64;
    let minutes = js_round((magnitude - magnitude.floor()) * 60.0) as i64;
    format!("{sign}{whole:02}:{minutes:02}")
}

/// What the chosen zone works out to here: `UTC+02:00`.
pub fn describe_zone(zone: TimeZone, longitude: f64) -> String {
    format!("UTC{}", format_offset(offset_hours_for(zone, longitude)))
}

/// The UTC instant a clock setting names.
///
/// A date that is not a date falls back to the reference day rather than to
/// an invalid instant: a half-typed field in the setup screen should leave the
/// sun where it was, not send the flight to 1970.
pub fn mission_instant(clock: &MissionClock, longitude: f64, reference: Instant) -> Instant {
    let offset = offset_hours_for(clock.zone, longitude);
    let day = parse_date(&clock.date).unwrap_or_else(|| reference.day_at_offset(offset));
    let minutes = clamp_minutes(clock.minutes);
    // The whole sum in one floating-point addition, truncated once at the
    // end — the order the JavaScript performs it in, to the millisecond.
    let base = days_from_civil(day.year as i64, day.month as i64, day.day as i64) as f64;
    Instant::from_unix_ms((base * 86_400_000.0 + (minutes - offset * 60.0) * 60_000.0) as i64)
}

/// The same instant, written as the clock a pilot in that zone would read.
pub fn clock_from_instant(instant: Instant, zone: TimeZone, longitude: f64) -> MissionClock {
    let offset = offset_hours_for(zone, longitude);
    let shifted = instant.plus_hours(offset);
    let (year, month, day) = shifted.calendar_date();
    let (hours, minutes) = shifted.hour_minute();
    MissionClock {
        date: format_date(CalendarDay { year, month, day }),
        minutes: (hours as f64) * 60.0 + (minutes as f64),
        zone,
    }
}

/// What the clock starts at when the pilot first asks for one: now, at the
/// launch site. Whatever else a date field defaults to, today is never wrong.
pub fn default_mission_clock(longitude: f64, now: Instant) -> MissionClock {
    clock_from_instant(now, TimeZone::Local, longitude)
}

/// `2026-09-01 14:30 UTC+02:00` — an instant written out in a zone.
pub fn format_instant(instant: Instant, zone: TimeZone, longitude: f64) -> String {
    let clock = clock_from_instant(instant, zone, longitude);
    format!(
        "{} {} {}",
        clock.date,
        format_clock_time(clock.minutes),
        describe_zone(zone, longitude)
    )
}

/// `2026-09-01 14:30 UTC+02:00`, for a setting rather than an instant.
pub fn describe_clock(clock: &MissionClock, longitude: f64) -> String {
    format!(
        "{} {} {}",
        clock.date,
        format_clock_time(clock.minutes),
        describe_zone(clock.zone, longitude)
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    /// `2025-03-20T12:00:00Z` — the test suite's reference instant.
    fn equinox_noon() -> Instant {
        Instant::from_calendar(2025, 3, 20).plus_hours(12.0)
    }

    #[test]
    fn the_zone_a_longitude_falls_in_is_one_hour_every_fifteen_degrees() {
        assert_eq!(zone_offset_hours(0.0), 0.0, "Greenwich is UTC+00:00");
        assert_eq!(
            zone_offset_hours(7.96),
            1.0,
            "the Bernese Oberland is UTC+01:00"
        );
        assert_eq!(zone_offset_hours(-74.0), -5.0, "New York is UTC-05:00");
        assert_eq!(zone_offset_hours(139.7), 9.0, "Tokyo is UTC+09:00");
        assert_eq!(
            zone_offset_hours(190.0),
            -11.0,
            "past the date line comes back west"
        );
    }

    #[test]
    fn a_local_time_is_the_utc_instant_minus_the_sites_offset() {
        let local = mission_instant(
            &MissionClock {
                date: "2025-06-21".to_string(),
                minutes: 14.0 * 60.0 + 30.0,
                zone: TimeZone::Local,
            },
            7.96,
            equinox_noon(),
        );
        assert_eq!(
            local,
            Instant::from_calendar(2025, 6, 21).plus_hours(13.5),
            "14:30 local at 8 east is 13:30 UTC"
        );

        // The same digits read as UTC are a different moment.
        let utc = mission_instant(
            &MissionClock {
                date: "2025-06-21".to_string(),
                minutes: 14.0 * 60.0 + 30.0,
                zone: TimeZone::Utc,
            },
            7.96,
            equinox_noon(),
        );
        assert_eq!(
            utc,
            Instant::from_calendar(2025, 6, 21).plus_hours(14.5),
            "14:30 UTC is 14:30 UTC"
        );

        // An offset that crosses midnight has to take the date with it.
        let tokyo = mission_instant(
            &MissionClock {
                date: "2025-06-21".to_string(),
                minutes: 23.0 * 60.0,
                zone: TimeZone::Local,
            },
            139.7,
            equinox_noon(),
        );
        assert_eq!(
            tokyo,
            Instant::from_calendar(2025, 6, 21).plus_hours(14.0),
            "23:00 in Tokyo is 14:00 UTC the same day"
        );
        let new_york = mission_instant(
            &MissionClock {
                date: "2025-06-21".to_string(),
                minutes: 60.0,
                zone: TimeZone::Local,
            },
            -74.0,
            equinox_noon(),
        );
        assert_eq!(
            new_york,
            Instant::from_calendar(2025, 6, 21).plus_hours(6.0),
            "01:00 in New York is 06:00 UTC"
        );
    }

    #[test]
    fn reading_an_instant_back_in_a_zone_is_the_inverse_of_setting_it() {
        let local = mission_instant(
            &MissionClock {
                date: "2025-06-21".to_string(),
                minutes: 14.0 * 60.0 + 30.0,
                zone: TimeZone::Local,
            },
            7.96,
            equinox_noon(),
        );
        let round_trip = clock_from_instant(local, TimeZone::Local, 7.96);
        assert_eq!(round_trip.date, "2025-06-21");
        assert_eq!(
            round_trip.minutes,
            14.0 * 60.0 + 30.0,
            "a clock survives a trip through an instant"
        );
        let as_utc = clock_from_instant(local, TimeZone::Utc, 7.96);
        assert_eq!(
            as_utc.minutes,
            13.0 * 60.0 + 30.0,
            "and reads an hour earlier in UTC"
        );
    }

    #[test]
    fn fields_are_parsed_and_printed() {
        assert!(
            parse_date("2025-02-30").is_none(),
            "the 30th of February is not a day"
        );
        assert!(
            parse_date("2024-02-29").is_some(),
            "the 29th in a leap year is"
        );
        assert!(parse_date("not a date").is_none(), "and nor is a sentence");
        assert_eq!(
            parse_clock_time("07:05"),
            Some(425.0),
            "07:05 is 425 minutes"
        );
        assert!(parse_clock_time("24:00").is_none(), "there is no 24:00");
        assert_eq!(
            format_clock_time(425.0),
            "07:05",
            "and it prints back the same way"
        );
        assert_eq!(
            describe_zone(TimeZone::Local, 7.96),
            "UTC+01:00",
            "a zone is written the way a clock setting is"
        );
        assert_eq!(
            describe_zone(TimeZone::Utc, 7.96),
            "UTC+00:00",
            "and UTC is UTC wherever the flight is"
        );
    }

    #[test]
    fn a_date_that_is_not_a_date_leaves_the_flight_on_the_reference_day() {
        let fallback = mission_instant(
            &MissionClock {
                date: String::new(),
                minutes: 12.0 * 60.0,
                zone: TimeZone::Utc,
            },
            0.0,
            equinox_noon(),
        );
        assert_eq!(
            fallback,
            equinox_noon(),
            "an unparseable date falls back to the reference day"
        );

        let now = default_mission_clock(7.96, equinox_noon());
        assert_eq!(now.zone, TimeZone::Local, "a fresh clock is local");
        assert_eq!(
            now.minutes,
            13.0 * 60.0,
            "now, at the site: noon UTC is thirteen hundred at eight east"
        );
    }
}
