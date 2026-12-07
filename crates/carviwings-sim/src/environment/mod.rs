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
//!
//! (The METAR decoder, lightning, the weather generator, the sky profile and
//! the video link follow in the next porting steps.)
//!
//! Visibility looks through [`crate::terrain::line_of_sight`], which came with
//! it: one sight line, shared by the detection model and the video link.

pub mod clock;
pub mod generator;
pub mod precipitation;
pub mod sky;
pub mod sky_profile;
pub mod solar;
pub mod types;
pub mod visibility;
pub mod weather;
pub mod wind;
