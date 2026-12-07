//! The aircraft the pilot can fly, and how each of them is set up.
//!
//! Ported from `src/sim/flight/uav.ts`.
//!
//! A UAV is an id, an aerodynamic configuration, the rates it is flown on and
//! the power systems that can be bolted to it, so adding an airframe is adding
//! an entry to the catalogue rather than threading a second config through the
//! session, the settings and the menus.
//!
//! The rates are stored per UAV for the same reason a transmitter keeps a model
//! memory: they are what makes two airframes feel different on identical
//! sticks, so they cannot be one global number. The power system is stored per
//! UAV for a stronger reason still — a motor and a pack are hardware, and the
//! pack a 2.1 m mapping wing is flown on would not fit in the bay of a 1.4 m
//! interceptor, let alone leave it able to fly.
//!
//! Nothing here assumes an aircraft is a wing. A quadcopter is an entry like
//! any other, and nothing assumes the hardware is electric either: a Skyeye's
//! `motors` are petrol engines and its `batteries` are tanks of fuel, which are
//! chosen in the same place, stored against the same keys and fitted by the
//! same function — an engine and a tank are hardware in exactly the way a
//! motor and a pack are.
//!
//! Each airframe's own `config` describes it *as delivered*: with the combo and
//! the pack named by `default_motor_id` and `default_battery_id` fitted. Fit
//! something else and [`resolve_loadout`] works the airframe out again from the
//! hardware, which is why what a pack weighs and what a propeller can push are
//! flown rather than written down twice.
//!
//! The catalogue itself is generated — [`uav_data`], from the TypeScript
//! original — and kept behind a [`OnceLock`] because the hardware and the paint
//! carry owned strings: built once, handed out forever, the same arrangement
//! the livery presets are kept in.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::flight::config::AircraftConfig;
use crate::flight::livery::{normalise_livery, Livery};
use crate::flight::powerplant::{
    fit_powerplant, fits_motor, BatterySpec, MotorSpec, BATTERY_UNLIMITED,
};
use crate::flight::rates::{normalise_rates, ControlRates};
use crate::flight::uav_data::hangar_data;

/// One aircraft in the hangar: an airframe, its rates, its paint and the
/// hardware that fits it.
#[derive(Debug, Clone)]
pub struct Uav {
    /// Stable key. Settings are stored against it, so it must not change.
    pub id: &'static str,
    /// One line for the hangar list.
    pub summary: &'static str,
    /// The airframe as delivered: default combo fitted, default pack aboard.
    pub config: AircraftConfig,
    /// What the airframe weighs with nothing electrical in it, kilograms.
    ///
    /// Structure, servos, flight controller and FPV gear. The motor and the
    /// pack are added back by whichever loadout is fitted, which is what makes
    /// a 16 Ah pack cost wing loading instead of costing nothing.
    pub dry_mass_kg: f64,
    /// The rates the airframe is delivered on.
    ///
    /// Chosen to fly close to what the bare aerodynamics do at cruise, so the
    /// default feel is the one the simulator has always had, and the sliders
    /// move away from it in both directions.
    pub default_rates: ControlRates,
    /// The colours the airframe is delivered in.
    ///
    /// A property of the aircraft rather than a preference: a survey wing comes
    /// out of the box white and an interceptor comes out of it grey, and the
    /// pilot repaints from there.
    pub default_livery: Livery,
    /// Motor, ESC and propeller combinations that fit this airframe.
    pub motors: Vec<MotorSpec>,
    /// Packs its bay will take. Which of them a combo can run is a cell count.
    pub batteries: Vec<BatterySpec>,
    /// The combo it is delivered with, and which `config` describes.
    pub default_motor_id: &'static str,
    /// The pack it is delivered with, and whose weight `config` includes.
    pub default_battery_id: &'static str,
}

/// Every aircraft in the hangar, in hangar order.
pub fn uavs() -> &'static [Uav] {
    static HANGAR: OnceLock<Vec<Uav>> = OnceLock::new();
    HANGAR.get_or_init(hangar_data)
}

pub const DEFAULT_UAV_ID: &str = "interceptor-wing";

/// The UAV with that id, or [`None`] when nothing in the hangar answers to it.
pub fn find_uav(id: &str) -> Option<&'static Uav> {
    uavs().iter().find(|uav| uav.id == id)
}

/// The UAV with that id, falling back to the default rather than failing.
pub fn uav_or_default(id: Option<&str>) -> &'static Uav {
    id.and_then(find_uav).unwrap_or_else(|| {
        find_uav(DEFAULT_UAV_ID).expect("the hangar always ships its default airframe")
    })
}

/// The combo with that id on that airframe, or its delivered one.
pub fn motor_or_default<'a>(uav: &'a Uav, id: Option<&str>) -> &'a MotorSpec {
    let found = id.and_then(|id| uav.motors.iter().find(|motor| motor.id == id));
    found.unwrap_or_else(|| delivered_motor(uav))
}

/// The combo an airframe is delivered with.
pub fn delivered_motor(uav: &Uav) -> &MotorSpec {
    uav.motors
        .iter()
        .find(|entry| entry.id == uav.default_motor_id)
        .or_else(|| uav.motors.first())
        .unwrap_or_else(|| panic!("{} has no power system", uav.id))
}

/// The pack an airframe is delivered with.
pub fn delivered_battery(uav: &Uav) -> &BatterySpec {
    uav.batteries
        .iter()
        .find(|entry| entry.id == uav.default_battery_id)
        .or_else(|| uav.batteries.first())
        .unwrap_or_else(|| panic!("{} has no battery", uav.id))
}

/// The packs that will run a given combo, in catalogue order.
///
/// The combo belongs to the same airframe as the hangar it was looked up in,
/// so both borrow for one lifetime.
pub fn batteries_for<'a>(
    uav: &'a Uav,
    motor: &'a MotorSpec,
) -> impl Iterator<Item = &'a BatterySpec> + 'a {
    uav.batteries
        .iter()
        .filter(move |battery| fits_motor(motor, battery))
}

/// The pack the loadout is flown on, or [`None`] when range is not simulated.
///
/// A pack whose cell count the combo cannot run is not flown on: switching to a
/// 4S motor with a 6S pack selected fits the first pack that combo will take
/// rather than pretending the old one is still in the bay.
pub fn battery_for<'a>(
    uav: &'a Uav,
    motor: &'a MotorSpec,
    id: Option<&str>,
) -> Option<&'a BatterySpec> {
    if id == Some(BATTERY_UNLIMITED) {
        return None;
    }
    let fitting: Vec<&BatterySpec> = batteries_for(uav, motor).collect();
    if let Some(id) = id {
        if let Some(found) = fitting.iter().copied().find(|battery| battery.id == id) {
            return Some(found);
        }
    }
    let delivered = delivered_battery(uav);
    if fits_motor(motor, delivered) {
        return Some(delivered);
    }
    fitting.first().copied()
}
// --- Settings -----------------------------------------------------------------

/// Which power system one airframe is set up with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerLoadout {
    pub motor: String,
    /// A pack id, or [`BATTERY_UNLIMITED`] to fly without one being simulated.
    pub battery: String,
}

/// Which UAV is being flown, and how every one of them is set up.
///
/// Rates and loadouts are kept for aircraft that are not currently selected:
/// switching to another airframe and back finds the tune and the hardware
/// where they were left, which is the whole point of storing them per UAV.
#[derive(Debug, Clone)]
pub struct UavSettings {
    pub active: &'static str,
    pub rates: HashMap<&'static str, ControlRates>,
    pub power: HashMap<&'static str, PowerLoadout>,
    /// How each airframe is painted. Kept per aircraft, like the rest of this.
    pub livery: HashMap<&'static str, Livery>,
}

/// One rate entry as storage held it: every field optional, because a tune
/// outlives the version of the simulator that wrote it. Deserialisation is the
/// storage layer's job, so this takes already-parsed optionals.
#[derive(Debug, Clone, Default)]
pub struct StoredControlRates {
    pub roll_rate: Option<f64>,
    pub pitch_rate: Option<f64>,
    pub roll_expo: Option<f64>,
    pub pitch_expo: Option<f64>,
}

/// One loadout as storage held it.
#[derive(Debug, Clone, Default)]
pub struct StoredPowerLoadout {
    pub motor: Option<String>,
    pub battery: Option<String>,
}

/// One paint scheme as storage held it.
#[derive(Debug, Clone, Default)]
pub struct StoredLivery {
    pub shell: Option<String>,
    pub accent: Option<String>,
}

/// UAV settings as storage held them — anything, repaired on the way in.
#[derive(Debug, Clone, Default)]
pub struct StoredUavSettings {
    pub active: Option<String>,
    pub rates: Option<HashMap<String, StoredControlRates>>,
    pub power: Option<HashMap<String, StoredPowerLoadout>>,
    pub livery: Option<HashMap<String, StoredLivery>>,
}

/// The bench as it arrives: every airframe on its delivered tune, hardware
/// and paint.
pub fn default_uav_settings() -> UavSettings {
    let mut rates = HashMap::new();
    let mut power = HashMap::new();
    let mut livery = HashMap::new();
    for uav in uavs() {
        rates.insert(uav.id, uav.default_rates);
        power.insert(
            uav.id,
            PowerLoadout {
                motor: delivered_motor(uav).id.to_string(),
                battery: delivered_battery(uav).id.to_string(),
            },
        );
        livery.insert(uav.id, uav.default_livery.clone());
    }
    UavSettings {
        active: DEFAULT_UAV_ID,
        rates,
        power,
        livery,
    }
}

/// Repairs UAV settings loaded from storage.
///
/// Settings outlive the version of the simulator that wrote them: a tune or a
/// loadout stored against an airframe that has since been removed is dropped,
/// an airframe added since gets its own defaults, hardware nobody sells any
/// more falls back to what the airframe is delivered with, and every number is
/// clamped on the way through rather than reaching the flight controller.
pub fn normalise_uav_settings(stored: Option<&StoredUavSettings>) -> UavSettings {
    let mut rates = HashMap::new();
    let mut power = HashMap::new();
    let mut livery = HashMap::new();
    for uav in uavs() {
        let stored_rates = stored
            .and_then(|s| s.rates.as_ref())
            .and_then(|r| r.get(uav.id));
        rates.insert(
            uav.id,
            normalise_rates(
                stored_rates.and_then(|r| r.roll_rate),
                stored_rates.and_then(|r| r.pitch_rate),
                stored_rates.and_then(|r| r.roll_expo),
                stored_rates.and_then(|r| r.pitch_expo),
                uav.default_rates,
            ),
        );
        let stored_power = stored
            .and_then(|s| s.power.as_ref())
            .and_then(|p| p.get(uav.id));
        power.insert(
            uav.id,
            normalise_loadout(
                uav,
                stored_power.and_then(|p| p.motor.as_deref()),
                stored_power.and_then(|p| p.battery.as_deref()),
            ),
        );
        let stored_livery = stored
            .and_then(|s| s.livery.as_ref())
            .and_then(|l| l.get(uav.id));
        livery.insert(
            uav.id,
            normalise_livery(
                stored_livery.and_then(|l| l.shell.as_deref()),
                stored_livery.and_then(|l| l.accent.as_deref()),
                &uav.default_livery,
            ),
        );
    }
    let active = stored
        .and_then(|s| s.active.as_deref())
        .and_then(find_uav)
        .map_or(DEFAULT_UAV_ID, |uav| uav.id);
    UavSettings {
        active,
        rates,
        power,
        livery,
    }
}

fn normalise_loadout(uav: &Uav, motor_id: Option<&str>, battery_id: Option<&str>) -> PowerLoadout {
    let motor = motor_or_default(uav, motor_id);
    if battery_id == Some(BATTERY_UNLIMITED) {
        return PowerLoadout {
            motor: motor.id.to_string(),
            battery: BATTERY_UNLIMITED.to_string(),
        };
    }
    let battery = battery_for(uav, motor, battery_id);
    PowerLoadout {
        motor: motor.id.to_string(),
        battery: battery.map_or_else(|| BATTERY_UNLIMITED.to_string(), |b| b.id.to_string()),
    }
}

/// The rates one UAV is set up on, whatever the stored table is missing.
pub fn rates_for(settings: &UavSettings, id: &str) -> ControlRates {
    settings
        .rates
        .get(id)
        .copied()
        .unwrap_or_else(|| uav_or_default(Some(id)).default_rates)
}

/// The rates the aircraft currently selected is flown on.
pub fn active_rates(settings: &UavSettings) -> ControlRates {
    rates_for(settings, settings.active)
}

/// The colours one UAV is painted in, whatever the stored table is missing.
pub fn livery_for(settings: &UavSettings, id: &str) -> Livery {
    let stored = settings.livery.get(id);
    normalise_livery(
        stored.map(|livery| livery.shell.as_str()),
        stored.map(|livery| livery.accent.as_str()),
        &uav_or_default(Some(id)).default_livery,
    )
}

/// The colours the aircraft currently selected is painted in.
pub fn active_livery(settings: &UavSettings) -> Livery {
    livery_for(settings, settings.active)
}

/// A repaint: the colours that change, and the rest stay where they were.
#[derive(Debug, Clone, Default)]
pub struct LiveryChange {
    pub shell: Option<String>,
    pub accent: Option<String>,
}

/// The same settings with one airframe repainted.
///
/// A colour that cannot be read leaves that colour where it was rather than
/// reverting it: this is a live edit, and a value nobody can parse is a change
/// that was never made, not an instruction to strip the paint.
pub fn with_livery(settings: &UavSettings, id: &str, change: &LiveryChange) -> UavSettings {
    let uav = uav_or_default(Some(id));
    let current = livery_for(settings, uav.id);
    let mut next = settings.clone();
    next.livery.insert(
        uav.id,
        normalise_livery(
            change.shell.as_deref().or(Some(current.shell.as_str())),
            change.accent.as_deref().or(Some(current.accent.as_str())),
            &current,
        ),
    );
    next
}

/// The loadout one UAV is set up with, repaired against the catalogue.
pub fn loadout_for(settings: &UavSettings, id: &str) -> PowerLoadout {
    let stored = settings.power.get(id);
    normalise_loadout(
        uav_or_default(Some(id)),
        stored.map(|power| power.motor.as_str()),
        stored.map(|power| power.battery.as_str()),
    )
}

/// The same settings with a different combo on one airframe.
///
/// Changing the motor can change what the bay will run: a 4S combo cannot be
/// flown on the 6S pack that was in it, so the pack moves with the motor rather
/// than leaving the hangar holding a setup that does not exist.
pub fn with_motor(settings: &UavSettings, id: &str, motor_id: &str) -> UavSettings {
    let uav = uav_or_default(Some(id));
    let current = loadout_for(settings, id);
    let mut next = settings.clone();
    next.power.insert(
        uav.id,
        normalise_loadout(uav, Some(motor_id), Some(&current.battery)),
    );
    next
}

/// The same settings with a different pack on one airframe.
pub fn with_battery(settings: &UavSettings, id: &str, battery_id: &str) -> UavSettings {
    let uav = uav_or_default(Some(id));
    let current = loadout_for(settings, id);
    let mut next = settings.clone();
    next.power.insert(
        uav.id,
        normalise_loadout(uav, Some(&current.motor), Some(battery_id)),
    );
    next
}

// --- Fitting --------------------------------------------------------------------

/// An airframe with a particular power system in it.
pub struct UavLoadout<'a> {
    pub uav: &'a Uav,
    pub motor: &'a MotorSpec,
    /// The pack aboard, or [`None`] when the flight is flown without a range
    /// limit.
    pub battery: Option<&'a BatterySpec>,
    /// The airframe as it flies with that hardware fitted.
    pub config: AircraftConfig,
}

/// Works one airframe out from the hardware in it.
///
/// An unlimited flight still carries the delivered pack's weight: taking the
/// range limit off is a decision about how long the flight is, not a licence to
/// fly an airframe two kilos lighter than the one in the hangar.
pub fn resolve_loadout<'a>(uav: &'a Uav, loadout: Option<&PowerLoadout>) -> UavLoadout<'a> {
    let motor = motor_or_default(uav, loadout.map(|l| l.motor.as_str()));
    let battery = battery_for(uav, motor, loadout.map(|l| l.battery.as_str()));
    let ballast = battery.unwrap_or_else(|| delivered_battery(uav));
    UavLoadout {
        uav,
        motor,
        battery,
        config: fit_powerplant(uav.config, uav.dry_mass_kg, motor, ballast),
    }
}

/// The loadout the aircraft currently selected is set up with.
pub fn active_loadout(settings: &UavSettings) -> UavLoadout<'_> {
    resolve_loadout(
        uav_or_default(Some(settings.active)),
        Some(&loadout_for(settings, settings.active)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::powerplant::loaded_mass;
    use crate::flight::rates::RATE_LIMITS;

    #[test]
    fn the_hangar_is_consistent() {
        let hangar = uavs();
        assert!(!hangar.is_empty(), "there is at least one aircraft to fly");
        let mut ids: Vec<&str> = hangar.iter().map(|uav| uav.id).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            ids.len(),
            count,
            "every aircraft has its own id, since settings are stored against it"
        );
        for uav in hangar {
            assert!(
                uav.default_rates.roll_rate >= RATE_LIMITS.rate_min
                    && uav.default_rates.roll_rate <= RATE_LIMITS.rate_max,
                "{} is delivered on a roll rate the sliders can reach",
                uav.id
            );
            assert!(
                uav.default_rates.pitch_rate >= RATE_LIMITS.rate_min
                    && uav.default_rates.pitch_rate <= RATE_LIMITS.rate_max,
                "{} is delivered on a pitch rate the sliders can reach",
                uav.id
            );
            // The delivered hardware is in the catalogue the airframe ships
            // with — the whole point of the ids being stable keys.
            assert!(
                uav.motors
                    .iter()
                    .any(|motor| motor.id == uav.default_motor_id),
                "{} ships with the combo it names",
                uav.id
            );
            assert!(
                uav.batteries
                    .iter()
                    .any(|battery| battery.id == uav.default_battery_id),
                "{} ships with the pack it names",
                uav.id
            );
        }
        assert_eq!(
            uav_or_default(Some("a-flying-carpet")).id,
            uav_or_default(None).id,
            "an aircraft nobody has heard of falls back to the default one"
        );
    }

    #[test]
    fn rates_are_stored_per_aircraft_and_repaired_on_the_way_in() {
        let mut rates = HashMap::new();
        rates.insert(
            "interceptor-wing".to_string(),
            StoredControlRates {
                roll_rate: Some(9000.0),
                // A word where a number belongs: the storage layer hands this
                // over as missing rather than as a string.
                pitch_rate: None,
                roll_expo: Some(0.4),
                pitch_expo: None,
            },
        );
        rates.insert(
            "an-aircraft-that-was-removed".to_string(),
            StoredControlRates {
                roll_rate: Some(200.0),
                ..Default::default()
            },
        );
        let stored = StoredUavSettings {
            active: Some("a-flying-carpet".to_string()),
            rates: Some(rates),
            power: None,
            livery: None,
        };

        let repaired = normalise_uav_settings(Some(&stored));
        assert_eq!(
            repaired.active, DEFAULT_UAV_ID,
            "an aircraft that is not in the hangar falls back to the default"
        );
        let interceptor = uav_or_default(Some(DEFAULT_UAV_ID));
        let rates = rates_for(&repaired, interceptor.id);
        assert!(
            (rates.roll_rate - RATE_LIMITS.rate_max).abs() < 1e-9,
            "an absurd rate is clamped rather than flown"
        );
        assert!(
            (rates.pitch_rate - interceptor.default_rates.pitch_rate).abs() < 1e-9,
            "a word where a number belongs takes the aircraft's own default"
        );
        assert!(
            (rates.roll_expo - 0.4).abs() < 1e-9,
            "and a sound setting is kept"
        );
        assert!(
            !repaired.rates.contains_key("an-aircraft-that-was-removed"),
            "a tune stored against an airframe that no longer exists is dropped"
        );

        let nothing = normalise_uav_settings(None);
        assert!(
            (active_rates(&nothing).roll_rate - interceptor.default_rates.roll_rate).abs() < 1e-9,
            "and nothing at all is the delivered tune"
        );
    }

    #[test]
    fn the_bay_only_takes_what_the_combo_will_run() {
        let uav = uav_or_default(Some("interceptor-wing"));
        // The 4S combo cannot run the 6S pack that ships in the bay.
        let four_s = motor_or_default(uav, Some("x2216-1250-8x6"));
        assert_eq!(four_s.cells.min, 4);
        let pack = battery_for(uav, four_s, Some("6s-5000")).expect("a pack fits");
        assert_eq!(pack.cells, 4, "the 6S pack is not flown on a 4S combo");
        // Unlimited is a setting, not a fault.
        assert!(battery_for(uav, four_s, Some(BATTERY_UNLIMITED)).is_none());
    }

    #[test]
    fn an_unlimited_flight_still_carries_the_delivered_pack() {
        let uav = uav_or_default(Some("interceptor-wing"));
        let unlimited = resolve_loadout(
            uav,
            Some(&PowerLoadout {
                motor: uav.default_motor_id.to_string(),
                battery: BATTERY_UNLIMITED.to_string(),
            }),
        );
        assert!(unlimited.battery.is_none(), "the range limit is off");
        // Taking the limit off is a decision about how long the flight is, not
        // a licence to fly the airframe without the pack's weight.
        let expected =
            uav.dry_mass_kg + delivered_motor(uav).mass_kg + loaded_mass(delivered_battery(uav));
        assert!(
            (unlimited.config.mass - expected).abs() < 1e-9,
            "the delivered pack is still aboard: {}",
            unlimited.config.mass
        );
        // And the same airframe with a pack aboard is the same aeroplane.
        let fitted = resolve_loadout(
            uav,
            Some(&PowerLoadout {
                motor: uav.default_motor_id.to_string(),
                battery: uav.default_battery_id.to_string(),
            }),
        );
        assert!(
            (fitted.config.mass - unlimited.config.mass).abs() < 1e-9,
            "the weight does not care whether the range is simulated"
        );
    }
    #[test]
    fn the_pitch_rate_is_the_one_the_aircraft_flies() {
        use crate::flight::flight_controller::FlightModeController;
        use crate::flight::flight_modes::DEFAULT_FLIGHT_MODE_SETTINGS;
        use crate::flight::physics::{step_flight_dynamics, FlightEnvironment, PHYSICS_TIMESTEP};
        use crate::flight::state::{
            create_aircraft_state, AircraftRole, AircraftSpawn, AircraftState,
        };
        use crate::input::FlightInput;
        use crate::math::scalar::RAD_TO_DEG;
        use crate::math::vec3::Vec3;

        let wing = |airspeed: f64| {
            create_aircraft_state(&AircraftSpawn {
                id: "player".to_string(),
                role: AircraftRole::Player,
                config: uav_or_default(None).config,
                position: Vec3::new(0.0, 0.0, 600.0),
                heading_deg: 0.0,
                pitch_deg: None,
                roll_deg: None,
                airspeed,
                throttle: 0.7,
                grounded: false,
                held: false,
                warhead: None,
                powerplant: None,
                drag_centre: None,
            })
        };
        let fly = |controller: &mut FlightModeController,
                   state: &mut AircraftState,
                   pilot: FlightInput,
                   seconds: f64| {
            let environment = FlightEnvironment {
                wind: Vec3::ZERO,
                origin_height: 500.0,
            };
            let steps = (seconds / PHYSICS_TIMESTEP).round() as usize;
            for _ in 0..steps {
                let input = controller.update(state, &pilot, PHYSICS_TIMESTEP);
                step_flight_dynamics(state, &input, &environment, PHYSICS_TIMESTEP);
            }
        };
        let pitched_at = |pitch_rate: f64, stick: f64| {
            let mut controller = FlightModeController::with_options(
                DEFAULT_FLIGHT_MODE_SETTINGS,
                ControlRates {
                    roll_rate: 360.0,
                    pitch_rate,
                    roll_expo: 0.15,
                    pitch_expo: 0.0,
                },
                None,
                None,
            );
            let mut state = wing(30.0);
            let pulling = FlightInput {
                pitch: stick,
                roll: 0.0,
                yaw: 0.0,
                throttle: 1.0,
            };
            fly(&mut controller, &mut state, pulling, 1.5);
            -state.angular_velocity.y * RAD_TO_DEG
        };

        // Full back stick pitches at the rate it is set to.
        let full = pitched_at(60.0, 1.0);
        assert!((full - 60.0).abs() < 12.0, "full back stick: {full}");
        // Half the stick with no expo is half the rate, which is what makes
        // the number on the slider mean something to a pilot.
        let half = pitched_at(60.0, 0.5);
        assert!(
            (half - 30.0).abs() < 10.0,
            "half the stick is half the rate: {half}"
        );
    }

    #[test]
    fn retuning_mid_flight_is_felt_on_the_next_stick_movement() {
        use crate::flight::flight_controller::FlightModeController;
        use crate::flight::flight_modes::DEFAULT_FLIGHT_MODE_SETTINGS;
        use crate::flight::physics::{step_flight_dynamics, FlightEnvironment, PHYSICS_TIMESTEP};
        use crate::flight::state::{
            create_aircraft_state, AircraftRole, AircraftSpawn, AircraftState,
        };
        use crate::input::FlightInput;
        use crate::math::scalar::RAD_TO_DEG;
        use crate::math::vec3::Vec3;

        let mut controller = FlightModeController::with_options(
            DEFAULT_FLIGHT_MODE_SETTINGS,
            ControlRates {
                roll_rate: 120.0,
                pitch_rate: 130.0,
                roll_expo: 0.0,
                pitch_expo: 0.2,
            },
            None,
            None,
        );
        let mut state = create_aircraft_state(&AircraftSpawn {
            id: "player".to_string(),
            role: AircraftRole::Player,
            config: uav_or_default(None).config,
            position: Vec3::new(0.0, 0.0, 600.0),
            heading_deg: 0.0,
            pitch_deg: None,
            roll_deg: None,
            airspeed: 28.0,
            throttle: 0.7,
            grounded: false,
            held: false,
            warhead: None,
            powerplant: None,
            drag_centre: None,
        });
        let environment = FlightEnvironment {
            wind: Vec3::ZERO,
            origin_height: 500.0,
        };
        let pilot = FlightInput {
            pitch: 0.0,
            roll: 1.0,
            yaw: 0.0,
            throttle: 0.7,
        };
        let fly =
            |controller: &mut FlightModeController, state: &mut AircraftState, seconds: f64| {
                let steps = (seconds / PHYSICS_TIMESTEP).round() as usize;
                for _ in 0..steps {
                    let input = controller.update(state, &pilot, PHYSICS_TIMESTEP);
                    step_flight_dynamics(state, &input, &environment, PHYSICS_TIMESTEP);
                }
            };

        fly(&mut controller, &mut state, 2.0);
        assert!(
            (state.angular_velocity.x * RAD_TO_DEG - 120.0).abs() < 20.0,
            "the wing is rolling at the rate it was set up on: {}",
            state.angular_velocity.x * RAD_TO_DEG
        );

        controller.set_rates(ControlRates {
            roll_rate: 300.0,
            pitch_rate: 130.0,
            roll_expo: 0.0,
            pitch_expo: 0.2,
        });
        fly(&mut controller, &mut state, 2.0);
        assert!(
            (state.angular_velocity.x * RAD_TO_DEG - 300.0).abs() < 35.0,
            "and follows the new one without the flight being restarted: {}",
            state.angular_velocity.x * RAD_TO_DEG
        );
    }
}
