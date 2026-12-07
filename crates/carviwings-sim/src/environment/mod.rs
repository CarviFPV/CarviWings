//! Weather, wind, light and the time a flight is made at.
//!
//! Ported from `src/sim/environment`. The TypeScript original grows the
//! weather from a table of four presets into a model of cloud decks,
//! visibility, precipitation and layered wind; this module map follows it:
//!
//! * [`clock`] — the date and time a flight is made at, and the zones it is
//!   read in.
//! * [`solar`] — where the sun is, from first principles.
//! * [`types`] — the time-of-day presets and the mission start they pick.
//! * [`sky`] — cloud layers, in the vocabulary of an aerodrome report.
//! * [`weather`] — the weather as one piece of data, and the profile it
//!   resolves into.
//! * [`wind`] — the layered, gusting air the aircraft is flown through.
//! * [`visibility`] — how well one aircraft can see another, through weather,
//!   light, cloud and terrain.
//! * [`precipitation`] — the screen-space geometry of rain seen from a moving
//!   cockpit.
//! * [`metar`] — the aerodrome report, taken in and written back out.
//! * [`lightning`] — when a storm discharges, where, and how bright the sky is.
//! * [`video_link`] — the analogue picture's range, break-up and loss.
//! * [`sky_profile`] — the vertical section the layer viewer draws.
//! * [`generator`] — the weather the simulator makes up for itself, from the
//!   mission seed.
//!
//! Visibility looks through [`crate::terrain::line_of_sight`], which came with
//! it: one sight line, shared by the detection model and the video link.

pub mod clock;
pub mod generator;
pub mod lightning;
pub mod metar;
pub mod precipitation;
pub mod sky;
pub mod sky_profile;
pub mod solar;
pub mod types;
pub mod video_link;
pub mod visibility;
pub mod weather;
pub mod wind;
