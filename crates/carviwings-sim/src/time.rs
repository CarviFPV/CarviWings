//! A UTC instant, and the calendar around it.
//!
//! The TypeScript original carries time as JavaScript `Date` objects, which
//! are milliseconds since the Unix epoch in a wrapper. This module is that
//! number with the calendar arithmetic the environment needs around it:
//! proleptic Gregorian days, the same ones `Date.UTC` and the `getUTC*`
//! readers use, so an instant computed here is the instant the TypeScript
//! would have computed, to the millisecond.
//!
//! Milliseconds are kept as `i64` throughout. Nothing here stores a
//! `SystemTime` or a timezone: a mission's instant is a number, and every
//! zone it is read in is an offset applied to that number.

/// A UTC instant: milliseconds since 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Instant(pub i64);

impl Instant {
    pub const fn from_unix_ms(milliseconds: i64) -> Self {
        Instant(milliseconds)
    }

    pub const fn unix_ms(self) -> i64 {
        self.0
    }

    /// `Date.UTC(year, month - 1, day)` — midnight UTC on a calendar day.
    pub fn from_calendar(year: i32, month: u32, day: u32) -> Self {
        Instant(days_from_civil(year as i64, month as i64, day as i64) * 86_400_000)
    }

    /// `getUTCFullYear`, `getUTCMonth + 1`, `getUTCDate`.
    pub fn calendar_date(self) -> (i32, u32, u32) {
        let (year, month, day) = civil_from_days(self.0.div_euclid(86_400_000));
        (year as i32, month as u32, day as u32)
    }

    /// `getUTCHours` and `getUTCMinutes`.
    pub fn hour_minute(self) -> (u32, u32) {
        let within_day = self.0.rem_euclid(86_400_000);
        (
            (within_day / 3_600_000) as u32,
            ((within_day / 60_000) % 60) as u32,
        )
    }

    /// `new Date(self + hours * 3_600_000)` — the JavaScript truncates the
    /// sum to whole milliseconds, and so does this.
    pub fn plus_hours(self, hours: f64) -> Self {
        Instant(self.0 + (hours * 3_600_000.0) as i64)
    }

    /// `new Date(self + minutes * 60_000)`.
    pub fn plus_minutes(self, minutes: f64) -> Self {
        Instant(self.0 + (minutes * 60_000.0) as i64)
    }

    /// The calendar day this instant falls on, shifted by `offset_hours`
    /// first — `dayAt` in the TypeScript.
    pub fn day_at_offset(self, offset_hours: f64) -> CalendarDay {
        self.plus_hours(offset_hours).calendar_day()
    }

    /// The calendar day this instant falls on, as typed.
    pub fn calendar_day(self) -> CalendarDay {
        let (year, month, day) = self.calendar_date();
        CalendarDay { year, month, day }
    }
}

/// A calendar day, as the clock fields store it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarDay {
    pub year: i32,
    /// 1..=12.
    pub month: u32,
    /// 1..=31.
    pub day: u32,
}

/// Days since 1970-01-01 for a proleptic Gregorian date — the same days
/// `Date.UTC` counts, and the same algorithm the JavaScript engine runs
/// under the hood.
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date for a count of days since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_counts_the_days_it_should() {
        // The epoch itself, and the day before it.
        assert_eq!(Instant::from_calendar(1970, 1, 1).unix_ms(), 0);
        assert_eq!(Instant::from_calendar(1969, 12, 31).unix_ms(), -86_400_000);
        // A leap day, and the day after February in a leap year.
        assert_eq!(
            Instant::from_calendar(2024, 2, 29).calendar_date(),
            (2024, 2, 29)
        );
        assert_eq!(
            Instant::from_calendar(2024, 3, 1).calendar_date(),
            (2024, 3, 1)
        );
        // The test suite's reference instants, read back.
        assert_eq!(
            Instant::from_calendar(2025, 3, 20)
                .plus_hours(12.0)
                .hour_minute(),
            (12, 0)
        );
        // A date far from the epoch, both ways.
        let far = Instant::from_calendar(2125, 12, 21);
        assert_eq!(far.calendar_date(), (2125, 12, 21));
        // Negative instants are days before the epoch, counted down.
        assert_eq!(
            Instant::from_unix_ms(-86_400_000).calendar_date(),
            (1969, 12, 31)
        );
    }

    #[test]
    fn hours_and_minutes_move_an_instant_exactly() {
        let noon = Instant::from_calendar(2025, 3, 20).plus_hours(12.0);
        assert_eq!(noon.hour_minute(), (12, 0));
        // One hour earlier is the previous... no, the same morning.
        assert_eq!(noon.plus_hours(-1.0).hour_minute(), (11, 0));
        // Crossing midnight takes the date with it.
        assert_eq!(noon.plus_hours(13.0).calendar_date(), (2025, 3, 21));
        // Minutes past midnight, the way the clock fields store them.
        assert_eq!(noon.plus_minutes(90.0).hour_minute(), (13, 30));
    }
}
