//! Visibility.
//!
//! Ported from `src/sim/environment/visibility.ts`.
//!
//! Answers one question — how well can this aircraft see that one — and answers
//! it the same way for the player's HUD and for the enemy AI. Detection must
//! never be a matter of simply knowing where everyone is, so every lookup goes
//! through here.
//!
//! Four things reduce visibility:
//!
//!   - **range**, faded against the weather's sight range
//!   - **cloud**, in proportion to how much of the sight line runs through the
//!     layer, and heavily if either aircraft is inside it
//!   - **light**, so a night intercept has to be flown much closer
//!   - **terrain**, which either blocks the line of sight outright or clutters
//!     the background when looking down at a contact
//!
//! Terrain is sampled from the cached elevation field, so this performs no I/O
//! and can be called freely from the simulation.

use crate::environment::weather::{weather_profile, Weather, WeatherProfile};
use crate::flight::state::{AircraftState, FlightStatus};
use crate::math::scalar::clamp;
use crate::math::vec3::Vec3;
use crate::terrain::line_of_sight::has_line_of_sight;
use crate::terrain::TerrainSampler;

/// A deck as this system sees it: where it is, and how much it hides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibilityLayer {
    /// Bounds in local ENU metres.
    pub base_z: f64,
    pub top_z: f64,
    /// How much of a sight line through it is lost, 0..1.
    pub opacity: f64,
}

/// What the visibility system is working with.
#[derive(Debug, Clone)]
pub struct VisibilityContext {
    pub weather: WeatherProfile,
    /// 0 = full night, 1 = full daylight.
    pub daylight: f64,
    /// Every cloud deck, lowest first, in local ENU metres.
    pub layers: Vec<VisibilityLayer>,
}

/// How far you can see at full night, as a fraction of the daylight range.
const NIGHT_RANGE_FACTOR: f64 = 0.3;
/// A contact against terrain is harder to pick out than one against sky.
const GROUND_CLUTTER_FACTOR: f64 = 0.72;

/// The one place detection looks through.
pub struct VisibilitySystem<'a> {
    terrain: &'a dyn TerrainSampler,
    context: VisibilityContext,
}

impl<'a> VisibilitySystem<'a> {
    /// A system on the clear-day default, with no decks set.
    pub fn new(terrain: &'a dyn TerrainSampler) -> Self {
        Self {
            terrain,
            context: VisibilityContext {
                weather: weather_profile(Weather::Clear),
                daylight: 1.0,
                layers: Vec::new(),
            },
        }
    }

    /// The weather, and with it the decks that came with it.
    ///
    /// Cloud is part of the weather rather than something set beside it, so a
    /// profile carries its own layers and setting one moves them together. The
    /// renderer may still override them — it knows where the decks ended up in
    /// the local frame — but nothing has to remember to.
    pub fn set_weather(&mut self, weather: WeatherProfile) {
        self.context.layers = layers_from_profile(&weather);
        self.context.weather = weather;
    }

    pub fn set_daylight(&mut self, daylight: f64) {
        self.context.daylight = clamp(daylight, 0.0, 1.0);
    }

    /// Where the decks actually are, in local metres.
    pub fn set_cloud_layers(&mut self, layers: Vec<VisibilityLayer>) {
        self.context.layers = layers;
    }

    /// Effective visual range in metres, after weather and light.
    pub fn sight_range(&self) -> f64 {
        let light = NIGHT_RANGE_FACTOR + (1.0 - NIGHT_RANGE_FACTOR) * self.context.daylight;
        self.context.weather.sight_range * light
    }

    /// True when a point sits inside any of the cloud decks.
    pub fn is_in_cloud(&self, position: Vec3) -> bool {
        self.context.layers.iter().any(|layer| {
            layer.opacity > 0.01 && position.z >= layer.base_z && position.z <= layer.top_z
        })
    }

    /// True when terrain does not block the straight line between two points.
    ///
    /// The same sight line the video link is carried on, so both come from one
    /// place.
    pub fn has_line_of_sight(&self, from: Vec3, to: Vec3) -> bool {
        has_line_of_sight(self.terrain, from, to)
    }

    /// How much of the sight line the cloud eats, 0..1.
    ///
    /// Every deck the line crosses takes its share, in proportion to how much of
    /// the line runs through it and how solid it is; the decks are then combined
    /// the way successive filters combine, so three thin sheets add up to
    /// something you cannot see through and one of them does not.
    fn cloud_obscuration(&self, from: Vec3, to: Vec3) -> f64 {
        if self.context.layers.is_empty() {
            return 0.0;
        }

        let low = from.z.min(to.z);
        let high = from.z.max(to.z);
        let span = high - low;

        let mut transmitted = 1.0;
        for layer in &self.context.layers {
            if layer.opacity <= 0.01 {
                continue;
            }
            let overlap = high.min(layer.top_z) - low.max(layer.base_z);
            if overlap <= 0.0 {
                continue;
            }
            // A sight line entirely inside a deck is fully in it; one that only
            // clips the edge is in it in proportion to how much of it is inside.
            // A level line inside a deck never leaves it.
            let through = if span < 1e-3 {
                1.0
            } else {
                clamp(overlap / span, 0.0, 1.0)
            };
            transmitted *= 1.0 - layer.opacity * through;
        }
        clamp(1.0 - transmitted, 0.0, 1.0)
    }

    /// How visible the point `to` is from the point `from`, as 0..1.
    ///
    /// Not symmetric: looking down at a contact against terrain is harder than
    /// looking up at one silhouetted against the sky.
    pub fn visibility(&self, from: Vec3, to: Vec3) -> f64 {
        let distance = from.distance(to);
        let range = self.sight_range();
        if distance >= range {
            return 0.0;
        }

        // Full clarity up to just over half the range, then a smooth fade out.
        let fade_start = range * 0.55;
        let mut factor = if distance <= fade_start {
            1.0
        } else {
            1.0 - (distance - fade_start) / (range - fade_start)
        };
        factor = clamp(factor, 0.0, 1.0);
        // Smoothstep: the fade eases in and out rather than bending at the ends.
        factor = factor * factor * (3.0 - 2.0 * factor);

        if !self.context.layers.is_empty() {
            let in_cloud_either = self.is_in_cloud(from) || self.is_in_cloud(to);
            if in_cloud_either {
                // Inside the cloud it barely matters how much of the sky it
                // filled.
                factor *= 1.0 - 0.92 * self.context.weather.cloud_coverage;
            } else {
                factor *= 1.0 - self.cloud_obscuration(from, to) * 0.85;
            }
        }

        // Looking down puts the contact against terrain rather than sky.
        if to.z < from.z {
            factor *= GROUND_CLUTTER_FACTOR;
        }

        if factor <= 0.001 {
            return 0.0;
        }
        if !self.has_line_of_sight(from, to) {
            return 0.0;
        }
        clamp(factor, 0.0, 1.0)
    }

    /// How visible the player is to an enemy — the enemy is the observer.
    pub fn player_visibility(&self, observer: &AircraftState, player: &AircraftState) -> f64 {
        if !is_visible_candidate(observer) || !is_visible_candidate(player) {
            return 0.0;
        }
        self.visibility(observer.position, player.position)
    }

    /// How visible an enemy is to the player.
    pub fn enemy_visibility(&self, player: &AircraftState, enemy: &AircraftState) -> f64 {
        if !is_visible_candidate(player) || !is_visible_candidate(enemy) {
            return 0.0;
        }
        self.visibility(player.position, enemy.position)
    }

    /// How visible the tracked target is; the HUD dims its indicator with this.
    pub fn target_visibility(&self, player: &AircraftState, target: Option<&AircraftState>) -> f64 {
        target.map_or(0.0, |target| self.enemy_visibility(player, target))
    }
}

/// The decks a profile describes, as this system sees them.
///
/// Heights are above the mission origin's terrain, which the local ENU frame
/// measures from, so no conversion is needed. How much a deck hides is its
/// coverage weighted by how solid the genus is: a broken cirrus sheet is not a
/// broken stratocumulus one.
pub fn layers_from_profile(profile: &WeatherProfile) -> Vec<VisibilityLayer> {
    profile
        .layers
        .iter()
        .filter(|layer| layer.coverage > 0.01)
        .map(|layer| VisibilityLayer {
            base_z: layer.base_agl,
            top_z: layer.top_agl,
            opacity: clamp(layer.coverage * layer.density, 0.0, 1.0),
        })
        .collect()
}

fn is_visible_candidate(state: &AircraftState) -> bool {
    matches!(state.status, FlightStatus::Flying | FlightStatus::Crashing)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::weather::with_cloud_cover;
    use crate::math::vec3::Vec3;

    /// A ridge running east-west at y = 500, everything else at sea level.
    struct Ridge;

    impl TerrainSampler for Ridge {
        fn ready(&self) -> bool {
            true
        }
        fn height_at(&self, _: f64, y: f64) -> f64 {
            if (y - 500.0).abs() < 150.0 {
                900.0
            } else {
                0.0
            }
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            true
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    /// Terrain that is nowhere at all.
    struct Void;

    impl TerrainSampler for Void {
        fn ready(&self) -> bool {
            false
        }
        fn height_at(&self, _: f64, _: f64) -> f64 {
            0.0
        }
        fn has_coverage(&self, _: f64, _: f64) -> bool {
            false
        }
        fn refresh(&mut self, _: Vec3, _: Vec3, _: f64) {}
        fn cached_cells(&self) -> usize {
            0
        }
    }

    fn clear_day(terrain: &dyn TerrainSampler) -> VisibilitySystem<'_> {
        let mut system = VisibilitySystem::new(terrain);
        system.set_weather(weather_profile(Weather::Clear));
        system
    }

    #[test]
    fn the_sight_range_fades_rather_than_switching_off() {
        let terrain = Ridge;
        let clear = clear_day(&terrain);
        let profile = weather_profile(Weather::Clear);
        assert!(
            (clear.sight_range() - profile.sight_range).abs() < 1e-9,
            "full daylight gives the weather's full sight range"
        );

        let near = clear.visibility(Vec3::new(0.0, 0.0, 1000.0), Vec3::new(200.0, 0.0, 1000.0));
        assert!(
            (near - 1.0).abs() < 1e-6,
            "a contact alongside is fully visible"
        );

        let beyond = clear.visibility(Vec3::new(0.0, 0.0, 1000.0), Vec3::new(30000.0, 0.0, 1000.0));
        assert_eq!(beyond, 0.0, "beyond the sight range nothing is visible");

        let halfway =
            clear.visibility(Vec3::new(0.0, 0.0, 1000.0), Vec3::new(16000.0, 0.0, 1000.0));
        assert!(
            (0.01..0.99).contains(&halfway),
            "range fades rather than switching off ({halfway:.2})"
        );
    }

    #[test]
    fn night_and_fog_cut_the_range() {
        let terrain = Ridge;
        let mut clear = clear_day(&terrain);
        let daylight_range = clear.sight_range();

        // Night shrinks the range without changing the weather.
        clear.set_daylight(0.0);
        assert!(
            clear.sight_range() < daylight_range * 0.5,
            "night cuts the sight range"
        );
        clear.set_daylight(1.0);

        // Fog cuts it much further.
        let mut foggy = VisibilitySystem::new(&terrain);
        foggy.set_weather(weather_profile(Weather::Fog));
        assert!(
            foggy.sight_range() < clear.sight_range() / 10.0,
            "fog is an order of magnitude worse ({} m vs {} m)",
            foggy.sight_range(),
            clear.sight_range()
        );
        assert_eq!(
            foggy.visibility(Vec3::new(0.0, 0.0, 1000.0), Vec3::new(3000.0, 0.0, 1000.0)),
            0.0,
            "3 km is already invisible in fog"
        );
    }

    #[test]
    fn terrain_blocks_what_stands_behind_it() {
        let terrain = Ridge;
        let clear = clear_day(&terrain);
        assert_eq!(
            clear.visibility(Vec3::new(0.0, 0.0, 300.0), Vec3::new(0.0, 1000.0, 300.0)),
            0.0,
            "a ridge in the way blocks the contact"
        );
        assert!(
            clear.visibility(Vec3::new(0.0, 0.0, 1400.0), Vec3::new(0.0, 1000.0, 1400.0)) > 0.5,
            "flying over the ridge restores the sight line"
        );
        assert!(
            clear.has_line_of_sight(Vec3::new(0.0, 0.0, 1400.0), Vec3::new(0.0, 1000.0, 1400.0)),
            "line of sight agrees"
        );

        // Unsampled terrain must not invent a mountain.
        let blind = VisibilitySystem::new(&Void);
        assert!(
            blind.has_line_of_sight(Vec3::new(0.0, 0.0, 100.0), Vec3::new(0.0, 2000.0, 100.0)),
            "missing terrain data never blocks a sight line"
        );
    }

    #[test]
    fn cloud_hides_what_sits_inside_it() {
        let terrain = Ridge;
        let mut cloudy = VisibilitySystem::new(&terrain);
        cloudy.set_weather(weather_profile(Weather::Cloudy));

        let in_cloud =
            cloudy.visibility(Vec3::new(0.0, 0.0, 1000.0), Vec3::new(600.0, 0.0, 1000.0));
        let below_cloud =
            cloudy.visibility(Vec3::new(0.0, 0.0, 400.0), Vec3::new(600.0, 0.0, 400.0));
        assert!(
            in_cloud < below_cloud * 0.5,
            "sitting in cloud hides contacts ({in_cloud:.2} vs {below_cloud:.2})"
        );
        assert!(
            cloudy.is_in_cloud(Vec3::new(0.0, 0.0, 1000.0)),
            "the layer bounds are respected"
        );
        assert!(
            !cloudy.is_in_cloud(Vec3::new(0.0, 0.0, 400.0)),
            "below the base is clear"
        );
    }

    #[test]
    fn changing_the_weather_moves_the_cloud_with_it() {
        let terrain = Ridge;
        let mut switched = clear_day(&terrain);
        // Setting the weather brings its decks with it: nothing has to remember
        // to move the cloud separately.
        switched.set_weather(weather_profile(Weather::Fog));
        let foggy = {
            let mut fog = VisibilitySystem::new(&terrain);
            fog.set_weather(weather_profile(Weather::Fog));
            fog
        };
        assert!(
            (switched.sight_range() - foggy.sight_range()).abs() < 1e-9,
            "flying into fog shortens the sight range without a restart"
        );
        assert!(
            switched.is_in_cloud(Vec3::new(0.0, 0.0, 300.0)),
            "and brings the cloud layer down with it"
        );
        assert!(
            !switched.is_in_cloud(Vec3::new(0.0, 0.0, 1500.0)),
            "leaving nothing behind where the old layer was"
        );
    }

    #[test]
    fn looking_down_costs_visibility_and_an_empty_sky_hides_nothing() {
        let terrain = Ridge;
        let clear = clear_day(&terrain);

        // Looking down at a contact against terrain is harder than looking up.
        let looking_up =
            clear.visibility(Vec3::new(0.0, 0.0, 1000.0), Vec3::new(4000.0, 0.0, 1600.0));
        let looking_down =
            clear.visibility(Vec3::new(0.0, 0.0, 1600.0), Vec3::new(4000.0, 0.0, 1000.0));
        assert!(
            looking_down < looking_up,
            "ground clutter costs visibility ({looking_down:.2} down vs {looking_up:.2} up)"
        );

        // An empty sky hides nothing: the cover the pilot set is the cover the
        // visibility model works from, not the preset it was taken from.
        let thinned = with_cloud_cover(&weather_profile(Weather::Cloudy), 0.0);
        let empty_sky = {
            let mut system = VisibilitySystem::new(&terrain);
            system.set_weather(thinned.clone());
            system
        };
        let overcast = {
            let mut system = VisibilitySystem::new(&terrain);
            system.set_weather(weather_profile(Weather::Cloudy));
            system
        };
        let in_layer = Vec3::new(0.0, 0.0, 1000.0);
        let along_layer = Vec3::new(3000.0, 0.0, 1000.0);
        assert!(
            overcast.visibility(in_layer, along_layer)
                < empty_sky.visibility(in_layer, along_layer),
            "cloud in the way costs a contact"
        );
        assert!(
            (empty_sky.visibility(in_layer, along_layer) - 1.0).abs() < 1e-6,
            "and with the cover slid to nothing there is no cloud in the way"
        );
    }

    #[test]
    fn only_flying_aircraft_are_candidates() {
        use crate::flight::config::PLAYER_WING;
        use crate::flight::state::{create_aircraft_state, AircraftRole, AircraftSpawn};

        let terrain = Ridge;
        let system = clear_day(&terrain);
        let aircraft = |status: FlightStatus| {
            let mut state = create_aircraft_state(&AircraftSpawn {
                id: "test".to_string(),
                role: AircraftRole::Enemy,
                config: PLAYER_WING,
                position: Vec3::new(0.0, 0.0, 1000.0),
                heading_deg: 0.0,
                pitch_deg: None,
                roll_deg: None,
                airspeed: 20.0,
                throttle: 0.6,
                grounded: false,
                held: false,
                warhead: None,
                powerplant: None,
                drag_centre: None,
            });
            state.status = status;
            state
        };

        let flying = aircraft(FlightStatus::Flying);
        let crashed = aircraft(FlightStatus::Crashed);
        assert!(system.enemy_visibility(&flying, &flying) > 0.0);
        assert_eq!(
            system.enemy_visibility(&crashed, &flying),
            0.0,
            "a wreck is not something to be seen"
        );
        assert_eq!(
            system.target_visibility(&flying, None),
            0.0,
            "no target, no visibility"
        );
    }
}
