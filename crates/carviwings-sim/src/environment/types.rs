//! Time-of-day definitions, and the instant a mission starts at.
//!
//! Ported from `src/sim/environment/types.ts`.
//!
//! Time of day lives here, in full. The TypeScript original is also where the
//! environment's vocabulary used to be re-exported from — sky, weather and
//! the clock all re-exported through it; in Rust each lives in its own module
//! ([`crate::environment::clock`], [`crate::environment::solar`], and the
//! weather modules as they land), and this file keeps the one thing that is
//! genuinely about time of day: the presets, and what the sun is doing when a
//! mission picks one.

use crate::environment::clock::{mission_instant, MissionClock};
use crate::environment::solar::utc_for_local_solar_hour;
use crate::time::Instant;

/// The time-of-day presets a mission can be flown at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeOfDay {
    Morning,
    #[default]
    Day,
    Evening,
    Night,
    Dynamic,
    Custom,
}

impl TimeOfDay {
    /// Every preset, in the order the interface offers them.
    pub const ALL: [TimeOfDay; 6] = [
        TimeOfDay::Morning,
        TimeOfDay::Day,
        TimeOfDay::Evening,
        TimeOfDay::Night,
        TimeOfDay::Dynamic,
        TimeOfDay::Custom,
    ];

    /// The label storage carries.
    pub const fn label(self) -> &'static str {
        match self {
            TimeOfDay::Morning => "MORNING",
            TimeOfDay::Day => "DAY",
            TimeOfDay::Evening => "EVENING",
            TimeOfDay::Night => "NIGHT",
            TimeOfDay::Dynamic => "DYNAMIC",
            TimeOfDay::Custom => "CUSTOM",
        }
    }

    /// The preset a stored label names, or [`None`] for anything else.
    pub fn from_label(label: &str) -> Option<Self> {
        TimeOfDay::ALL
            .into_iter()
            .find(|preset| preset.label().eq_ignore_ascii_case(label))
    }
}

/// One time-of-day preset: what the light looks like, and when the mission
/// starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeOfDayProfile {
    pub id: TimeOfDay,
    pub label: &'static str,
    pub description: &'static str,
    /// Local solar hour the mission starts at.
    ///
    /// Ignored by [`TimeOfDay::Custom`], which starts at the date and time the
    /// mission's own clock names instead of at an hour of an unspecified day.
    pub start_hour: f64,
    /// How fast the clock runs; 1 is real time.
    pub clock_multiplier: f64,
}

/// The presets, in interface order.
pub const TIME_PROFILES: &[TimeOfDayProfile] = &[
    TimeOfDayProfile {
        id: TimeOfDay::Morning,
        label: "Morning",
        description: "Low sun, long shadows down the valleys.",
        start_hour: 7.5,
        clock_multiplier: 1.0,
    },
    TimeOfDayProfile {
        id: TimeOfDay::Day,
        label: "Day",
        description: "High sun. Everything is visible, including you.",
        start_hour: 13.0,
        clock_multiplier: 1.0,
    },
    TimeOfDayProfile {
        id: TimeOfDay::Evening,
        label: "Evening",
        description: "Sun on the horizon, colour draining out of the terrain.",
        start_hour: 19.5,
        clock_multiplier: 1.0,
    },
    TimeOfDayProfile {
        id: TimeOfDay::Night,
        label: "Night",
        description: "Stars, moonlight and very little else.",
        start_hour: 23.0,
        clock_multiplier: 1.0,
    },
    TimeOfDayProfile {
        id: TimeOfDay::Dynamic,
        label: "Dynamic",
        description: "The sun moves. A full day passes in about six minutes.",
        start_hour: 9.0,
        clock_multiplier: 240.0,
    },
    TimeOfDayProfile {
        // Only a fallback: a mission set to this and carrying no clock is
        // flown at midday rather than at whatever hour an unset field happens
        // to mean.
        id: TimeOfDay::Custom,
        label: "Date & time",
        description: "A real date and time, with the sun where it actually was.",
        start_hour: 12.0,
        clock_multiplier: 1.0,
    },
];

/// The profile for one preset id.
pub fn profile_for(id: TimeOfDay) -> &'static TimeOfDayProfile {
    TIME_PROFILES
        .iter()
        .find(|profile| profile.id == id)
        .expect("every preset has a profile")
}

/// The instant a mission starts, which is what the sun is computed from.
///
/// The presets are answers to "what should the light look like", so they are
/// placed by local solar hour on the reference day and the calendar never
/// comes into it. A mission with a clock is the other question — "what did
/// the sky over this place look like then" — and is placed at the instant
/// that clock names. Everything downstream only sees an [`Instant`].
pub fn mission_start_time(
    time: &TimeOfDayProfile,
    longitude: f64,
    clock: Option<&MissionClock>,
    reference: Instant,
) -> Instant {
    if time.id == TimeOfDay::Custom {
        if let Some(clock) = clock {
            return mission_instant(clock, longitude, reference);
        }
    }
    utc_for_local_solar_hour(longitude, time.start_hour, reference)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::clock::TimeZone;
    use crate::environment::solar::{solar_position, utc_for_local_solar_hour};

    fn equinox_noon() -> Instant {
        Instant::from_calendar(2025, 3, 20).plus_hours(12.0)
    }

    #[test]
    fn a_preset_is_placed_by_solar_hour_and_a_clock_by_its_instant() {
        // A preset is a look rather than a moment: it is placed by solar hour
        // on the day the flight is flown, and the calendar never comes into it.
        let preset = mission_start_time(profile_for(TimeOfDay::Day), 15.0, None, equinox_noon());
        assert!(
            (preset.unix_ms() - utc_for_local_solar_hour(15.0, 13.0, equinox_noon()).unix_ms())
                .abs()
                <= 1,
            "a preset starts at its own local solar hour"
        );

        // A clock is the other question, and is flown at the instant it names.
        let clock = MissionClock {
            date: "2025-12-21".to_string(),
            minutes: 16.0 * 60.0,
            zone: TimeZone::Local,
        };
        let custom = mission_start_time(
            profile_for(TimeOfDay::Custom),
            7.96,
            Some(&clock),
            equinox_noon(),
        );
        assert_eq!(
            custom,
            Instant::from_calendar(2025, 12, 21).plus_hours(15.0),
            "a set date and time is flown at that instant"
        );
    }

    #[test]
    fn the_same_clock_time_is_a_different_sun_in_december_than_in_june() {
        // Which is the whole point: the date is carried through to the solar
        // position, and four in the afternoon is a winter sun and a summer one.
        let winter_clock = MissionClock {
            date: "2025-12-21".to_string(),
            minutes: 16.0 * 60.0,
            zone: TimeZone::Local,
        };
        let winter = mission_start_time(
            profile_for(TimeOfDay::Custom),
            7.96,
            Some(&winter_clock),
            equinox_noon(),
        );
        let summer_clock = MissionClock {
            date: "2025-06-21".to_string(),
            minutes: 16.0 * 60.0,
            zone: TimeZone::Local,
        };
        let summer = mission_start_time(
            profile_for(TimeOfDay::Custom),
            7.96,
            Some(&summer_clock),
            equinox_noon(),
        );
        let winter_elevation = solar_position(46.5, 7.96, winter).elevation;
        let summer_elevation = solar_position(46.5, 7.96, summer).elevation;
        assert!(
            winter_elevation < 10.0 && summer_elevation > 35.0,
            "four in the afternoon is a sun on the horizon in December and a high \
             one in June ({winter_elevation:.1} vs {summer_elevation:.1} deg)"
        );

        // A mission set to a real date but carrying no clock still has to
        // start somewhere sensible rather than at an unset field.
        let no_clock =
            mission_start_time(profile_for(TimeOfDay::Custom), 7.96, None, equinox_noon());
        assert!(
            solar_position(46.5, 7.96, no_clock).elevation > 30.0,
            "a date-and-time mission with no clock falls back to midday"
        );
    }

    #[test]
    fn every_preset_reads_its_labels() {
        assert_eq!(TimeOfDay::ALL.len(), 6);
        assert_eq!(TimeOfDay::Morning.label(), "MORNING");
        assert_eq!(TimeOfDay::from_label("custom"), Some(TimeOfDay::Custom));
        assert!(TimeOfDay::from_label("teatime").is_none());
        assert_eq!(profile_for(TimeOfDay::Dynamic).clock_multiplier, 240.0);
    }
}
