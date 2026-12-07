//! Saved aircraft: an airframe, the hardware in it and the tune, under a name.
//!
//! Ported from `src/sim/flight/builds.ts`.
//!
//! The hangar in [`crate::flight::uav`] is a workbench. It holds one setup per
//! airframe — the rates it is tuned on, the combo bolted to it, the pack in the
//! bay — and that is exactly what a transmitter's model memory is. What it
//! cannot do is hold two of them. A build is that setup written down and given
//! a name, so it can be recalled before a flight instead of rebuilt. It is a
//! snapshot rather than a second place the aircraft lives: selecting one lays
//! it back over the workbench, and the flight still reads the workbench, so
//! nothing downstream of here needs to know builds exist at all.
//!
//! Which build is selected is therefore not stored. It is whichever one the
//! workbench currently matches, so setting an aircraft up by hand until it
//! happens to be a saved one selects it, and moving one slider away from a
//! saved one deselects it, without a stored identifier that could disagree
//! with the aircraft actually in front of the pilot.
//!
//! Every airframe in the hangar also has a build nobody saved: itself, as it
//! comes out of the box. A stock build is derived rather than stored — there is
//! nothing about it to keep that the airframe does not already say — which is
//! also why it cannot be renamed, written over or deleted.

use crate::flight::atmosphere::SEA_LEVEL_DENSITY;
use crate::flight::livery::{same_livery, Livery};
use crate::flight::physics::{cruise_endurance, max_level_speed};
use crate::flight::powerplant::{format_battery, format_endurance, BATTERY_UNLIMITED};
use crate::flight::rates::{normalise_rates, ControlRates};
use crate::flight::telemetry::MS_TO_KMH;
use crate::flight::uav::{
    delivered_battery, delivered_motor, find_uav, livery_for, loadout_for, rates_for,
    resolve_loadout, uav_or_default, uavs, PowerLoadout, Uav, UavLoadout, UavSettings,
};

/// One saved aircraft.
#[derive(Debug, Clone, PartialEq)]
pub struct AircraftBuild {
    /// Stable for the life of the build; renaming it does not change it.
    pub id: String,
    /// What the pilot calls it.
    pub name: String,
    /// The airframe, by hangar id.
    pub uav: String,
    /// The motor, ESC and propeller combination fitted.
    pub motor: String,
    /// The pack in the bay, or [`BATTERY_UNLIMITED`] for no range simulation.
    pub battery: String,
    /// The tune it is flown on.
    pub rates: ControlRates,
    /// The colours it is painted in.
    pub livery: Livery,
}

pub const MIN_BUILD_NAME_LENGTH: usize = 2;
pub const MAX_BUILD_NAME_LENGTH: usize = 24;

/// How many aircraft one pilot can keep.
///
/// Not a storage limit: the list is read before every flight, and a list long
/// enough to scroll is a worse way to choose an aircraft than setting the one
/// you want up again.
pub const MAX_BUILDS: usize = 12;

const ID_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
const ID_LENGTH: usize = 10;

/// What every stock aircraft's identifier starts with.
///
/// A saved build's identifier is ten characters from [`ID_ALPHABET`], which has
/// no colon in it, so nothing a pilot saves can ever collide with one of these
/// — and the prefix is what tells the two apart everywhere a list holds both.
const STOCK_ID_PREFIX: &str = "stock:";

/// A name as it will actually be stored, with the typing tidied out of it.
pub fn normalise_build_name(raw: &str) -> String {
    // Control characters, which arrive pasted in and are not part of a name:
    // the same range the TypeScript strips, C0 plus DEL.
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c <= '\u{1f}' || c == '\u{7f}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    // Runs of whitespace collapse to one space, the ends come off, and the
    // name is only ever as long as the list can show.
    cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_BUILD_NAME_LENGTH)
        .collect()
}

/// True when two names read as the same aircraft to a person.
pub fn same_build_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The identifier the stock build of one airframe answers to.
pub fn stock_build_id(uav_id: &str) -> String {
    format!("{STOCK_ID_PREFIX}{uav_id}")
}

/// True when an identifier names an airframe as delivered rather than a save.
pub fn is_stock_build_id(id: &str) -> bool {
    id.starts_with(STOCK_ID_PREFIX)
}

/// One airframe as it comes out of the box, in the shape of a build.
///
/// Named after the airframe itself, because that is what it is: not a setup
/// somebody arrived at, but the aircraft the manufacturer delivers.
pub fn stock_build(uav: &Uav) -> AircraftBuild {
    AircraftBuild {
        id: stock_build_id(uav.id),
        name: normalise_build_name(uav.config.name),
        uav: uav.id.to_string(),
        motor: delivered_motor(uav).id.to_string(),
        battery: delivered_battery(uav).id.to_string(),
        rates: uav.default_rates,
        livery: uav.default_livery.clone(),
    }
}

/// Every airframe as delivered, in hangar order. Always there, never stored.
pub fn stock_builds() -> Vec<AircraftBuild> {
    uavs().iter().map(stock_build).collect()
}

/// The stock build with that identifier, or [`None`] when it names no airframe.
pub fn find_stock_build(id: &str) -> Option<AircraftBuild> {
    stock_builds().into_iter().find(|build| build.id == id)
}

/// The stock build of one airframe, by hangar id.
pub fn stock_build_for(uav_id: &str) -> AircraftBuild {
    stock_build(uav_or_default(Some(uav_id)))
}

/// Every aircraft that can be picked without building one first.
///
/// The airframes as delivered come first and in hangar order, so the list reads
/// the same on a pilot's first flight as on their hundredth, with whatever they
/// have saved underneath rather than instead.
pub fn hangar_aircraft(builds: &[AircraftBuild]) -> Vec<AircraftBuild> {
    let mut all = stock_builds();
    all.extend_from_slice(builds);
    all
}

/// True when a name is one an airframe already answers to as delivered.
pub fn is_stock_build_name(raw: &str) -> bool {
    let name = normalise_build_name(raw);
    stock_builds()
        .iter()
        .any(|stock| same_build_name(&stock.name, &name))
}
/// Why a name cannot be used, as a sentence, or [`None`] when it can.
///
/// `except_id` is the build being renamed or written over, which is allowed to
/// keep the name it already has.
pub fn build_name_rejection(
    raw: &str,
    builds: &[AircraftBuild],
    except_id: Option<&str>,
) -> Option<String> {
    let name = normalise_build_name(raw);
    if name.encode_utf16().count() < MIN_BUILD_NAME_LENGTH {
        return Some(format!(
            "A name needs at least {MIN_BUILD_NAME_LENGTH} characters."
        ));
    }
    // The airframes as delivered are in the same list under their own names, so
    // one of those is not a name a saved aircraft can take: two rows reading
    // "Skywalker X8" would be two different aircraft the pilot cannot tell
    // apart.
    if is_stock_build_name(&name) {
        return Some(
            "That is an airframe's own name, and it is already in the hangar.".to_string(),
        );
    }
    let taken = builds.iter().any(|build| {
        except_id.map_or(true, |id| build.id != id) && same_build_name(&build.name, &name)
    });
    taken.then(|| "There is already an aircraft saved under that name.".to_string())
}

/// True once the hangar is full and the save form should say so.
pub fn builds_full(builds: &[AircraftBuild]) -> bool {
    builds.len() >= MAX_BUILDS
}

/// The build with that id, or [`None`] when nothing saved answers to it.
pub fn find_build<'a>(builds: &'a [AircraftBuild], id: &str) -> Option<&'a AircraftBuild> {
    builds.iter().find(|build| build.id == id)
}

/// An identifier no saved aircraft is using.
///
/// The random source is injectable so the collision path can be tested; nothing
/// about a build identifier has to be unguessable, only unique.
pub fn create_build_id(taken: &[String], random: &mut impl FnMut() -> f64) -> String {
    for _ in 0..64 {
        let mut id = String::with_capacity(ID_LENGTH);
        for _ in 0..ID_LENGTH {
            let index = (random() * ID_ALPHABET.len() as f64) as usize;
            id.push(ID_ALPHABET[index.min(ID_ALPHABET.len() - 1)] as char);
        }
        if !taken.iter().any(|used| used == &id) {
            return id;
        }
    }
    // Sixty-four identical draws from a space this size means the random source
    // is not one; a counter still produces an identifier nobody else holds.
    let mut fallback = taken.len();
    while taken
        .iter()
        .any(|used| used == &format!("build-{fallback}"))
    {
        fallback += 1;
    }
    format!("build-{fallback}")
}

/// The aircraft on the workbench right now, saved under a name.
pub fn build_from_settings(settings: &UavSettings, id: &str, name: &str) -> AircraftBuild {
    let uav = uav_or_default(Some(settings.active));
    let power = loadout_for(settings, uav.id);
    AircraftBuild {
        id: id.to_string(),
        name: normalise_build_name(name),
        uav: uav.id.to_string(),
        motor: power.motor,
        battery: power.battery,
        rates: rates_for(settings, uav.id),
        livery: livery_for(settings, uav.id),
    }
}

/// The same settings with a saved aircraft laid back over the workbench.
///
/// Only the airframe the build names is touched: every other airframe keeps the
/// tune and the hardware it was left with, the way selecting one model memory
/// on a transmitter does not disturb the rest of them.
pub fn apply_build(settings: &UavSettings, build: &AircraftBuild) -> UavSettings {
    let mut next = settings.clone();
    // The build names an airframe by hangar id; the bench keeps the validated
    // one, so a build from nowhere lands on the default rather than failing.
    let uav = uav_or_default(Some(&build.uav));
    next.active = uav.id;
    next.rates.insert(uav.id, build.rates);
    next.power.insert(
        uav.id,
        PowerLoadout {
            motor: build.motor.clone(),
            battery: build.battery.clone(),
        },
    );
    next.livery.insert(uav.id, build.livery.clone());
    next
}

fn same_rates(a: ControlRates, b: ControlRates) -> bool {
    a == b
}

/// True when the workbench is holding exactly the aircraft that was saved.
pub fn build_matches_settings(settings: &UavSettings, build: &AircraftBuild) -> bool {
    if settings.active != build.uav {
        return false;
    }
    let power = loadout_for(settings, build.uav.as_str());
    if power.motor != build.motor || power.battery != build.battery {
        return false;
    }
    if !same_livery(&livery_for(settings, build.uav.as_str()), &build.livery) {
        return false;
    }
    same_rates(rates_for(settings, build.uav.as_str()), build.rates)
}

/// The saved aircraft the workbench is currently holding, if it is one.
pub fn selected_build<'a>(
    builds: &'a [AircraftBuild],
    settings: &UavSettings,
) -> Option<&'a AircraftBuild> {
    builds
        .iter()
        .find(|build| build_matches_settings(settings, build))
}

/// The aircraft the workbench is holding, saved or stock.
///
/// A saved one answers first: a pilot who has saved the delivered setup under a
/// name of their own has said what they call that aircraft, and the list should
/// agree with them. Only when nothing saved matches does the airframe's own
/// stock build answer, which is what an untouched hangar is holding.
pub fn fitted_aircraft(builds: &[AircraftBuild], settings: &UavSettings) -> Option<AircraftBuild> {
    if let Some(saved) = selected_build(builds, settings) {
        return Some(saved.clone());
    }
    let stock = stock_build_for(settings.active);
    build_matches_settings(settings, &stock).then_some(stock)
}
/// A saved aircraft as it flies: the airframe worked out from the hardware.
pub fn resolve_build(build: &AircraftBuild) -> UavLoadout<'static> {
    resolve_loadout(
        uav_or_default(Some(&build.uav)),
        Some(&PowerLoadout {
            motor: build.motor.clone(),
            battery: build.battery.clone(),
        }),
    )
}

/// What is in an aircraft and how fast it goes, without naming the airframe.
pub fn describe_hardware(loadout: &UavLoadout<'_>) -> String {
    let speed =
        (max_level_speed(&loadout.config, SEA_LEVEL_DENSITY, 1.0, 1.0) * MS_TO_KMH).round() as i64;
    let pack = match loadout.battery {
        Some(battery) => format_battery(battery),
        None => if loadout.motor.combustion.is_some() {
            "no tank simulated"
        } else {
            "no pack simulated"
        }
        .to_string(),
    };
    format!("{pack} · {speed} km/h")
}

/// One line about an aircraft: what it is, what is in it, how fast it goes.
pub fn describe_loadout(loadout: &UavLoadout<'_>) -> String {
    format!(
        "{} · {}",
        loadout.uav.config.name,
        describe_hardware(loadout)
    )
}

/// The same line for an aircraft in a list, without it having to be fitted.
///
/// A stock aircraft is named after its airframe already, so its line says what
/// is in it and how fast it goes rather than saying the airframe again.
pub fn describe_build(build: &AircraftBuild) -> String {
    let loadout = resolve_build(build);
    if is_stock_build_id(&build.id) {
        describe_hardware(&loadout)
    } else {
        describe_loadout(&loadout)
    }
}

/// How long an aircraft cruises for, in the words a flight is planned in.
pub fn format_loadout_endurance(loadout: &UavLoadout<'_>) -> String {
    let seconds = loadout.battery.map_or(f64::INFINITY, |battery| {
        cruise_endurance(&loadout.config, loadout.motor, battery, SEA_LEVEL_DENSITY)
    });
    format_endurance(seconds)
}

/// One saved aircraft as storage held it — every field optional, because a
/// build outlives the version of the simulator that wrote it.
#[derive(Debug, Clone, Default)]
pub struct StoredAircraftBuild {
    pub id: Option<String>,
    pub name: Option<String>,
    pub uav: Option<String>,
    pub motor: Option<String>,
    pub battery: Option<String>,
    pub rates: Option<crate::flight::uav::StoredControlRates>,
    pub livery: Option<crate::flight::uav::StoredLivery>,
}

/// Repairs one saved aircraft loaded from storage.
///
/// Anything that cannot be read as an aircraft is dropped rather than repaired
/// into one: a build with no name is one nobody can pick out of the list, a
/// build naming an airframe this version of the simulator no longer has is not
/// an aircraft at all, and a build wearing a stock identifier would hide the
/// airframe it names rather than adding one. What *can* be repaired is repaired
/// — hardware nobody sells any more falls back to what the airframe is
/// delivered with, and every rate is clamped on the way through.
pub fn normalise_build(raw: &StoredAircraftBuild, taken: &[String]) -> Option<AircraftBuild> {
    let id = raw
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    // A stored aircraft claiming a stock identifier would shadow an airframe as
    // delivered, and there would then be no way back to it: the stock builds
    // are derived, so nothing can be saved over one.
    if is_stock_build_id(id) || taken.iter().any(|used| used == id) {
        return None;
    }

    let name = normalise_build_name(raw.name.as_deref().unwrap_or(""));
    if name.encode_utf16().count() < MIN_BUILD_NAME_LENGTH {
        return None;
    }

    let uav = raw.uav.as_deref().and_then(find_uav)?;

    let loadout = resolve_loadout(
        uav,
        Some(&PowerLoadout {
            motor: raw.motor.clone().unwrap_or_default(),
            battery: raw.battery.clone().unwrap_or_default(),
        }),
    );

    let rates = raw.rates.as_ref();
    Some(AircraftBuild {
        id: id.to_string(),
        name,
        uav: uav.id.to_string(),
        motor: loadout.motor.id.to_string(),
        battery: loadout
            .battery
            .map_or_else(|| BATTERY_UNLIMITED.to_string(), |b| b.id.to_string()),
        rates: normalise_rates(
            rates.and_then(|r| r.roll_rate),
            rates.and_then(|r| r.pitch_rate),
            rates.and_then(|r| r.roll_expo),
            rates.and_then(|r| r.pitch_expo),
            uav.default_rates,
        ),
        livery: crate::flight::livery::normalise_livery(
            raw.livery.as_ref().and_then(|l| l.shell.as_deref()),
            raw.livery.as_ref().and_then(|l| l.accent.as_deref()),
            &uav.default_livery,
        ),
    })
}

/// Every saved aircraft that can be trusted, from whatever storage held.
pub fn normalise_builds(raw: Option<&[StoredAircraftBuild]>) -> Vec<AircraftBuild> {
    let mut builds: Vec<AircraftBuild> = Vec::new();
    for entry in raw.unwrap_or_default() {
        if builds.len() >= MAX_BUILDS {
            break;
        }
        let taken: Vec<String> = builds.iter().map(|build| build.id.clone()).collect();
        if let Some(build) = normalise_build(entry, &taken) {
            builds.push(build);
        }
    }
    builds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::rates::RATE_LIMITS;
    use crate::flight::uav::{default_uav_settings, uav_or_default, with_battery, with_motor};

    /// The bench with one aircraft set up on it, as a pilot would leave it:
    /// the X8 on the sport combo and the 4S pack, retuned to 240 of roll.
    fn bench() -> UavSettings {
        let x8 = uav_or_default(Some("skywalker-x8"));
        let mut selected = default_uav_settings();
        selected.active = x8.id;
        let motor_settings = with_motor(&selected, x8.id, "os5010-810-12x8");
        let with_pack = with_battery(&motor_settings, x8.id, "4s-8000");
        let mut next = with_pack;
        next.rates.insert(
            x8.id,
            ControlRates {
                roll_rate: 240.0,
                ..x8.default_rates
            },
        );
        next
    }

    #[test]
    fn a_saved_aircraft_is_the_bench_written_down() {
        let settings = bench();
        let build = build_from_settings(&settings, "one", "Sport X8");

        assert_eq!(build.uav, "skywalker-x8", "it saves the airframe fitted");
        assert_eq!(
            build.motor, "os5010-810-12x8",
            "with the combo bolted to it"
        );
        assert_eq!(build.battery, "4s-8000", "and the pack in the bay");
        assert!(
            (build.rates.roll_rate - 240.0).abs() < 1e-9,
            "on the rates it was tuned to"
        );
        assert!(
            build_matches_settings(&settings, &build),
            "and the bench it came off is holding it"
        );

        // Anything the pilot then changes takes the selection with it, which
        // is what makes a stored selected-build identifier the wrong idea.
        let mut retuned = settings.clone();
        let rates = rates_for(&settings, "skywalker-x8");
        retuned.rates.insert(
            "skywalker-x8",
            ControlRates {
                roll_rate: 241.0,
                ..rates
            },
        );
        assert!(
            !build_matches_settings(&retuned, &build),
            "one degree a second away from it is no longer that aircraft"
        );
        let unlimited = with_battery(&settings, "skywalker-x8", BATTERY_UNLIMITED);
        assert!(
            !build_matches_settings(&unlimited, &build),
            "and neither is the same wing flown without the pack simulated"
        );
        let mut other_bench = settings.clone();
        other_bench.active = "interceptor-wing";
        assert!(
            !build_matches_settings(&other_bench, &build),
            "nor the same setup with a different airframe on the bench"
        );
    }

    #[test]
    fn fitting_a_saved_aircraft_leaves_the_rest_of_the_hangar_alone() {
        let settings = bench();
        let x8 = build_from_settings(&settings, "one", "Sport X8");

        // Somebody flies the interceptor, tunes it, and comes back to the X8.
        let interceptor = uav_or_default(Some("interceptor-wing"));
        let mut on_interceptor = settings.clone();
        on_interceptor.active = interceptor.id;
        on_interceptor.rates.insert(
            interceptor.id,
            ControlRates {
                pitch_rate: 111.0,
                ..interceptor.default_rates
            },
        );
        let refitted = apply_build(&on_interceptor, &x8);

        assert_eq!(refitted.active, "skywalker-x8", "the build is on the bench");
        assert!(
            build_matches_settings(&refitted, &x8),
            "exactly as it was saved, hardware and tune"
        );
        assert!(
            (rates_for(&refitted, "interceptor-wing").pitch_rate - 111.0).abs() < 1e-9,
            "and the aircraft that was not named keeps its own tune"
        );
    }

    #[test]
    fn the_selected_aircraft_is_whichever_one_the_bench_matches() {
        let settings = bench();
        let sport = build_from_settings(&settings, "one", "Sport X8");
        let x8 = uav_or_default(Some("skywalker-x8"));
        let mapper = AircraftBuild {
            id: "two".to_string(),
            name: "Mapper".to_string(),
            uav: "skywalker-x8".to_string(),
            motor: "x4250-500-12x6".to_string(),
            battery: "6s-16000".to_string(),
            rates: x8.default_rates,
            livery: x8.default_livery.clone(),
        };
        let mapper_bench = apply_build(&settings, &mapper);
        let builds = [sport, mapper];

        assert_eq!(
            selected_build(&builds, &settings).map(|build| build.id.as_str()),
            Some("one"),
            "the one fitted"
        );
        assert_eq!(
            selected_build(&builds, &mapper_bench).map(|build| build.id.as_str()),
            Some("two"),
            "and fitting the other one selects the other one"
        );
        assert!(
            selected_build(&builds, &default_uav_settings()).is_none(),
            "a bench holding nothing anybody saved selects nothing"
        );
    }
    #[test]
    fn every_airframe_is_an_aircraft_before_anything_is_built() {
        assert_eq!(
            stock_builds().len(),
            uavs().len(),
            "there is one delivered aircraft for each airframe in the hangar"
        );

        for uav in uavs() {
            let stock = stock_build_for(uav.id);
            assert_eq!(
                stock.id,
                stock_build_id(uav.id),
                "{} has a stock identifier of its own",
                uav.id
            );
            assert!(is_stock_build_id(&stock.id));
            assert_eq!(stock.uav, uav.id, "{} names its own airframe", uav.id);
            assert_eq!(
                stock.motor,
                delivered_motor(uav).id,
                "{} is delivered with the hardware the airframe ships with",
                uav.id
            );
            assert_eq!(
                stock.battery,
                delivered_battery(uav).id,
                "{} is delivered with the pack the airframe ships with",
                uav.id
            );
            assert_eq!(
                find_stock_build(&stock.id).map(|build| build.name),
                Some(uav.config.name.to_string()),
                "{} is listed under the airframe's own name",
                uav.id
            );

            // The whole point: fitting it needs nothing saved and nothing built.
            let fitted = apply_build(&default_uav_settings(), &stock);
            assert_eq!(fitted.active, uav.id, "{} can be picked and flown", uav.id);
            assert!(
                build_matches_settings(&fitted, &stock),
                "{} as delivered is what the bench is holding",
                uav.id
            );
            assert_eq!(
                fitted_aircraft(&[], &fitted).map(|build| build.id),
                Some(stock.id),
                "{} is what the bench is holding once it is fitted",
                uav.id
            );
        }

        assert!(
            find_stock_build("stock:a-flying-carpet").is_none(),
            "an airframe the simulator does not have is not delivered either"
        );
    }

    #[test]
    fn fitting_a_delivered_aircraft_puts_the_airframe_back_as_it_came() {
        let modified = bench();
        assert!(
            fitted_aircraft(&[], &modified).is_none(),
            "a bench nobody would recognise is holding no aircraft from the list"
        );

        let x8 = uav_or_default(Some("skywalker-x8"));
        let stock = stock_build_for(x8.id);
        let refitted = apply_build(&modified, &stock);

        assert_eq!(
            loadout_for(&refitted, x8.id).motor,
            delivered_motor(x8).id,
            "the combo it is delivered with goes back on"
        );
        assert!(
            (rates_for(&refitted, x8.id).roll_rate - x8.default_rates.roll_rate).abs() < 1e-9,
            "and the tune it is delivered on"
        );
        assert_eq!(
            livery_for(&refitted, x8.id).shell,
            x8.default_livery.shell,
            "and the paint it is delivered in"
        );
        assert_eq!(
            fitted_aircraft(&[], &refitted).map(|build| build.id),
            Some(stock.id),
            "which is the delivered aircraft, selected by being what is on the bench"
        );
    }

    #[test]
    fn a_saved_aircraft_answers_before_the_airframe_it_was_saved_from() {
        let interceptor = uav_or_default(Some("interceptor-wing"));
        let stock = stock_build_for(interceptor.id);
        let delivered = apply_build(&default_uav_settings(), &stock);
        let named = build_from_settings(&delivered, "one", "Stock, but mine");

        assert_eq!(
            fitted_aircraft(&[], &delivered).map(|build| build.id),
            Some(stock.id.clone()),
            "with nothing saved, the bench is holding the airframe as delivered"
        );
        assert_eq!(
            fitted_aircraft(std::slice::from_ref(&named), &delivered).map(|build| build.id),
            Some("one".to_string()),
            "and once the pilot has named that setup, the list calls it what they do"
        );
        assert_eq!(
            selected_build(std::slice::from_ref(&named), &delivered).map(|build| build.id.as_str()),
            Some("one"),
            "the saved-only lookup is unchanged by any of this"
        );
        assert!(
            selected_build(&[], &delivered).is_none(),
            "and still says nothing saved matches a delivered aircraft"
        );

        let hangar = hangar_aircraft(&[named]);
        assert_eq!(
            hangar.len(),
            stock_builds().len() + 1,
            "the hangar list is every airframe as delivered, then what was saved"
        );
        assert_eq!(
            hangar.last().map(|build| build.id.as_str()),
            Some("one"),
            "with the saved one last"
        );
        let line = describe_build(&stock);
        assert!(
            !line.starts_with(interceptor.config.name),
            "a delivered aircraft's line does not say the airframe's name twice"
        );
        assert!(
            line.contains("km/h"),
            "it says what is in it and how fast it goes instead"
        );
    }
    #[test]
    fn a_name_is_held_to_something_a_pilot_can_pick_out_of_a_list() {
        let builds = [build_from_settings(&bench(), "one", "Sport X8")];

        assert_eq!(
            normalise_build_name("  long   range \n mapper  "),
            "long range mapper",
            "the typing is tidied out of a name"
        );
        assert_eq!(
            normalise_build_name(&"x".repeat(80)).chars().count(),
            MAX_BUILD_NAME_LENGTH,
            "and a name is only ever as long as the list can show"
        );
        assert!(
            build_name_rejection("A", &builds, None).is_some(),
            "a single letter is not a name"
        );
        assert!(
            build_name_rejection("sport x8", &builds, None).is_some(),
            "and a name already in the list is refused, whatever its case"
        );
        assert!(
            build_name_rejection("sport x8", &builds, Some("one")).is_none(),
            "except to the aircraft that already holds it, which is a rename"
        );
        assert!(
            build_name_rejection("Mapper", &builds, None).is_none(),
            "a fresh name is fine"
        );
        let interceptor_name = uav_or_default(Some("interceptor-wing")).config.name;
        assert!(
            build_name_rejection(interceptor_name, &builds, None).is_some(),
            "an airframe's own name belongs to the aircraft as delivered"
        );
        assert!(
            build_name_rejection(&interceptor_name.to_uppercase(), &builds, Some("one")).is_some(),
            "which a rename cannot take either, whatever its case"
        );
        assert!(
            !builds_full(&builds),
            "and one aircraft is not a full hangar"
        );
        assert!(
            builds_full(&vec![builds[0].clone(); MAX_BUILDS]),
            "which is what a full one is"
        );
    }

    #[test]
    fn identifiers_are_unique_even_when_the_random_source_is_not() {
        use crate::math::rng::Rng;

        let taken = ["aaaaaaaaaa".to_string()];
        assert_eq!(
            create_build_id(&[], &mut || 0.0),
            "aaaaaaaaaa",
            "the alphabet is drawn from as given"
        );
        assert_eq!(
            create_build_id(&taken, &mut || 0.0),
            "build-1",
            "and a source that keeps drawing the same identifier still produces a new one"
        );
        let mut rng = Rng::from_seed("build-identifier");
        let first = create_build_id(&[], &mut || rng.range(0.0, 1.0));
        let second = create_build_id(&[], &mut || rng.range(0.0, 1.0));
        assert_ne!(
            first, second,
            "two draws from a real source are two identifiers"
        );
        assert_eq!(first.chars().count(), ID_LENGTH);
    }

    #[test]
    fn saved_aircraft_are_repaired_on_the_way_out_of_storage() {
        let interceptor = uav_or_default(Some("interceptor-wing"));
        let x8 = uav_or_default(Some("skywalker-x8"));
        let stored = [
            // Sound, and kept.
            StoredAircraftBuild {
                id: Some("keep".to_string()),
                name: Some("  Mapper  ".to_string()),
                uav: Some(x8.id.to_string()),
                motor: Some("x4250-500-12x6".to_string()),
                battery: Some("6s-16000".to_string()),
                rates: Some(crate::flight::uav::StoredControlRates {
                    roll_rate: Some(9000.0),
                    pitch_rate: Some(85.0),
                    roll_expo: Some(0.2),
                    pitch_expo: Some(0.25),
                }),
                ..Default::default()
            },
            // Hardware nobody sells any more: repaired to what it is delivered
            // with.
            StoredAircraftBuild {
                id: Some("hardware".to_string()),
                name: Some("Antique".to_string()),
                uav: Some(interceptor.id.to_string()),
                motor: Some("a-motor-that-was-discontinued".to_string()),
                battery: Some("a-pack-that-melted".to_string()),
                ..Default::default()
            },
            // Range simulation switched off, which is a setting and not a fault.
            StoredAircraftBuild {
                id: Some("unlimited".to_string()),
                name: Some("Endless".to_string()),
                uav: Some(interceptor.id.to_string()),
                motor: Some("x2820-920-9x5".to_string()),
                battery: Some(BATTERY_UNLIMITED.to_string()),
                ..Default::default()
            },
            // Dropped: an airframe this build of the simulator does not have.
            StoredAircraftBuild {
                id: Some("gone".to_string()),
                name: Some("Carpet".to_string()),
                uav: Some("a-flying-carpet".to_string()),
                ..Default::default()
            },
            // Dropped: nothing anybody could pick out of a list.
            StoredAircraftBuild {
                id: Some("nameless".to_string()),
                uav: Some(interceptor.id.to_string()),
                ..Default::default()
            },
            // Dropped: a second aircraft under an identifier already in use.
            StoredAircraftBuild {
                id: Some("keep".to_string()),
                name: Some("Impostor".to_string()),
                uav: Some(interceptor.id.to_string()),
                ..Default::default()
            },
            // Dropped: an aircraft claiming to be an airframe as delivered,
            // which would hide the one the hangar derives.
            StoredAircraftBuild {
                id: Some(stock_build_id(interceptor.id)),
                name: Some("Shadow".to_string()),
                uav: Some(interceptor.id.to_string()),
                ..Default::default()
            },
        ];

        let builds = normalise_builds(Some(&stored));
        assert_eq!(
            builds.len(),
            3,
            "only the aircraft that are aircraft survive"
        );
        assert_eq!(builds[0].name, "Mapper", "a name comes back tidied");
        assert!(
            (builds[0].rates.roll_rate - RATE_LIMITS.rate_max).abs() < 1e-9,
            "an absurd rate is clamped rather than flown"
        );
        assert_eq!(
            builds[1].motor,
            delivered_motor(interceptor).id,
            "hardware that no longer exists falls back to what the airframe is delivered with"
        );
        assert_eq!(
            builds[1].battery,
            delivered_battery(interceptor).id,
            "and so does the pack"
        );
        assert_eq!(
            builds[2].battery, BATTERY_UNLIMITED,
            "flying without a pack simulated is kept, because it was chosen"
        );

        assert!(
            normalise_builds(None).is_empty(),
            "nothing at all is no saved aircraft rather than a failure"
        );
        let overflow: Vec<StoredAircraftBuild> = (0..MAX_BUILDS + 4)
            .map(|index| StoredAircraftBuild {
                id: Some(format!("build-{index}")),
                name: Some(format!("Wing {index}")),
                uav: Some(interceptor.id.to_string()),
                ..Default::default()
            })
            .collect();
        assert_eq!(
            normalise_builds(Some(&overflow)).len(),
            MAX_BUILDS,
            "a storage block holding more than the hangar does is cut to it"
        );
    }
    #[test]
    fn a_saved_aircraft_flies_the_airframe_the_hardware_makes_it() {
        let settings = bench();
        let sport = build_from_settings(&settings, "one", "Sport X8");
        let heavy = AircraftBuild {
            id: "two".to_string(),
            name: "Mapper".to_string(),
            uav: "skywalker-x8".to_string(),
            motor: "x4250-500-12x6".to_string(),
            battery: "6s-16000".to_string(),
            rates: sport.rates,
            livery: sport.livery.clone(),
        };

        let sport_loadout = resolve_build(&sport);
        let heavy_loadout = resolve_build(&heavy);

        assert!(
            heavy_loadout.config.mass > sport_loadout.config.mass,
            "the bigger pack is carried rather than quoted"
        );
        assert!(
            (resolve_build(&sport).config.mass - sport_loadout.config.mass).abs() < 1e-9,
            "and fitting the same build twice gives the same aircraft"
        );
        assert!(
            describe_build(&sport).contains(uav_or_default(Some("skywalker-x8")).config.name),
            "the line under the name says which airframe it is"
        );
        assert_eq!(
            loadout_for(
                &apply_build(&default_uav_settings(), &heavy),
                heavy.uav.as_str()
            )
            .battery,
            "6s-16000",
            "and fitting it puts that pack in the bay"
        );
    }
}
