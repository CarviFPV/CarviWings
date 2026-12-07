//! The power system: motor, ESC, propeller and battery — or engine and tank.
//!
//! Ported from `src/sim/flight/powerplant.ts`.
//!
//! An electric wing carries exactly as much flight as its pack holds, and what
//! it does with that pack is decided by the combination bolted to the back of
//! it. Three real effects fall out of it, and all three are things a pilot
//! flies around rather than reads about:
//!
//!   - **the pack runs down.** Current is worked out from the thrust actually
//!     being made, so a full-throttle chase costs minutes and a lazy cruise
//!     costs seconds. When it is gone the motor stops and the wing is a
//!     glider, which is exactly what happens on the field.
//!   - **voltage sags, and a tired pack is a slower aircraft.** Motor rpm
//!     follows the voltage at the terminals, thrust follows the square of rpm,
//!     so a fresh pack pulls harder than the same pack twenty minutes later.
//!     The sag deepens as the pack empties, because a nearly flat cell has far
//!     more resistance in it than a half-full one.
//!   - **the pack is part of the airframe.** A 16 Ah pack is two kilos of
//!     aircraft. Fitting one buys endurance and costs wing loading, and both
//!     show up in the flight model rather than in a menu.
//!
//! Thrust comes from the propeller formula model aircraft are actually sized
//! with (Staples): thrust falls linearly from its static value to zero at the
//! propeller's geometric pitch speed. Electrical power comes from momentum
//! theory: the propeller has to shift air to make thrust, and shifting it
//! costs induced power, which is where the current goes.
//!
//! Not every aircraft here is electric: a [`CombustionSpec`] says the thing on
//! the front is a petrol engine, and a [`FuelSpec`] says what it drinks is in
//! a tank rather than in cells. The two change three things and nothing else:
//! an engine's rpm is its own rather than a voltage's, it never stops turning
//! while there is fuel in it, and what runs down is litres rather than
//! milliamp-hours.

use crate::flight::config::AircraftConfig;
use crate::math::scalar::clamp;

// --- Hardware ---------------------------------------------------------------

/// One motor, ESC and propeller, as they are sold and flown together.
///
/// A combo rather than three independent choices: nobody picks a propeller
/// without a motor to turn it, and the interesting decision — punch against
/// top speed against how long the pack lasts — is made by the combination.
#[derive(Debug, Clone, PartialEq)]
pub struct MotorSpec {
    /// Stable key. Settings are stored against it, so it must not change.
    pub id: String,
    /// The motor as it is written on the can.
    pub motor: String,
    /// Unloaded rpm per volt.
    pub kv: f64,
    /// Continuous rating of the speed controller, amps.
    pub esc_amps: f64,
    /// Propeller diameter, inches.
    pub prop_diameter: f64,
    /// Propeller pitch, inches.
    pub prop_pitch: f64,
    /// Cell counts the combo is rated for; anything else is a different
    /// setup.
    pub cells: CellRange,
    /// One motor, its share of the ESC, and its propeller, kilograms.
    pub mass_kg: f64,
    /// How many of it the airframe carries. [`None`] is one. A wing has a
    /// motor and a quadcopter has four of the same motor, and that is the
    /// whole of the difference as far as this file is concerned: thrust, disc
    /// area and weight multiply, the propeller's pitch speed does not.
    pub count: Option<u32>,
    /// Present only on petrol engines, and what makes one: an engine's rpm is
    /// its own rather than `kv` times a voltage, and it drinks fuel rather
    /// than current. On one, `kv`, `esc_amps` and `cells` are all zero — the
    /// literal truth: there is no winding, no controller and no pack.
    pub combustion: Option<CombustionSpec>,
    /// One line for the hangar list.
    pub summary: String,
}

/// The cell counts a combo is rated for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRange {
    pub min: u32,
    pub max: u32,
}

/// What makes a power system an engine rather than a motor.
///
/// A petrol engine is not a motor with different numbers: it has one speed
/// range and it is not set by anything electrical. `idle_rpm` and `max_rpm`
/// between them replace `kv` and the pack voltage, and the propeller model
/// downstream is unchanged.
///
/// The consequence a pilot actually meets is the idle: an engine with the
/// stick shut is still running, still turning the propeller, and still
/// pushing the aircraft along the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombustionSpec {
    /// Displacement, cc. What an engine of this kind is sold by.
    pub displacement_cc: f64,
    /// Crankshaft speed at full throttle with its propeller on, rev/min.
    pub max_rpm: f64,
    /// Where it settles with the throttle closed, rev/min — about a quarter
    /// of the peaking rpm on a carburetted two-stroke, and since thrust goes
    /// with the square of it, a sixteenth of its thrust.
    pub idle_rpm: f64,
    /// Brake specific fuel consumption: petrol burned per kilowatt-hour of
    /// shaft work, litres.
    pub litres_per_kwh: f64,
    /// Fuel burned per hour with the throttle shut, litres. Not a rounding
    /// error over a long flight.
    pub idle_litres_per_hour: f64,
}

/// What the cells in a pack are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chemistry {
    Lipo,
    /// Lithium-ion: two or three times the energy of a LiPo of the same
    /// weight, with several times the internal resistance — the whole trade
    /// a long-range pack is.
    Liion,
}

/// One LiPo pack, or one tank of petrol.
#[derive(Debug, Clone, PartialEq)]
pub struct BatterySpec {
    /// Stable key. Settings are stored against it, so it must not change.
    pub id: String,
    /// Cells in series. Nominal pack voltage is 3.7 V a cell.
    pub cells: u32,
    /// Nameplate capacity, milliamp-hours.
    pub capacity_mah: f64,
    /// Continuous discharge rating.
    pub c_rating: f64,
    /// Mass of the pack, kilograms.
    pub mass_kg: f64,
    /// What the cells are, for the label and for how hard the pack can be
    /// pushed.
    pub chemistry: Option<Chemistry>,
    /// Present only on fuel tanks, and what makes one: the contents are
    /// litres rather than cells. On one, `cells`, `capacity_mah` and
    /// `c_rating` are zero, because a tank has none of them.
    pub fuel: Option<FuelSpec>,
}

/// What makes a pack a tank.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuelSpec {
    /// Capacity, litres.
    pub litres: f64,
}

/// The battery setting that switches the pack simulation off — "no limit" as
/// one value the settings, the hangar and the session can all carry. The
/// airframe still weighs what it weighs.
pub const BATTERY_UNLIMITED: &str = "unlimited";

// --- Constants --------------------------------------------------------------

/// Nominal cell voltage, volts. What a pack is named on.
pub const CELL_NOMINAL_VOLTS: f64 = 3.7;
/// A cell straight off the charger.
pub const CELL_FULL_VOLTS: f64 = 4.2;
/// Loaded cell voltage at which an ESC cuts the motor to save the pack.
pub const CELL_CUTOFF_VOLTS: f64 = 3.2;
/// Resting cell voltage at which a cut motor is allowed back.
const CELL_RECOVER_VOLTS: f64 = 3.5;

/// Rpm actually reached under a matched propeller, as a fraction of
/// `kv * V`: a loaded motor never turns its unloaded rpm.
const PROP_LOAD_FACTOR: f64 = 0.85;
/// Static thrust constant of the propeller model, N per rpm per inch-unit.
const STAPLES_THRUST_K: f64 = 4.392399e-8;
/// Geometric pitch speed per rpm per inch of pitch, m/s.
const PITCH_SPEED_K: f64 = 4.23333e-4;

/// Propulsive efficiency of the propeller: the whole of the loss between a
/// blade turning and the air being thrown.
const PROP_EFFICIENCY: f64 = 0.62;
/// Motor and ESC together, shaft watts out per electrical watt in.
const DRIVE_EFFICIENCY: f64 = 0.85;
/// The whole chain: watts of useful propulsion per watt out of the pack.
pub const POWERTRAIN_EFFICIENCY: f64 = PROP_EFFICIENCY * DRIVE_EFFICIENCY;
/// What the rest of the aircraft draws, amps: flight controller, servos,
/// camera and video transmitter. Small beside the motor, and it never stops.
pub const AVIONICS_AMPS: f64 = 1.1;

/// Internal resistance of one LiPo cell at the reference capacity, ohms.
const CELL_RESISTANCE_OHM: f64 = 0.0045;
/// Charge below which a pack starts to fight back, 0..1. The last third is
/// where a pilot meets it.
pub const SAG_KNEE_CHARGE: f64 = 0.35;
/// How many times its plateau resistance a pack has left at the very bottom.
const SAG_AT_EMPTY: f64 = 2.6;
/// The same for a lithium-ion cell — several times a LiPo's.
const LIION_CELL_RESISTANCE_OHM: f64 = 0.016;
/// Capacity that resistance is quoted at, mAh. Bigger packs sag less.
const RESISTANCE_REFERENCE_MAH: f64 = 5000.0;

/// Seconds the endurance estimate averages current over.
const ENDURANCE_SMOOTHING: f64 = 6.0;
/// Air density the catalogue's quoted figures are worked out at, kg/m^3.
pub const REFERENCE_DENSITY: f64 = 1.225;

/// Mass of a litre of petrol, kilograms. A full 28 litre tank is twenty
/// kilos of aeroplane, so a tank costs wing loading exactly the way a pack
/// does.
pub const FUEL_DENSITY_KG_PER_LITRE: f64 = 0.74;
/// Litres left in a tank below which the engine will not keep running.
const FUEL_DRY_LITRES: f64 = 1e-4;

/// The LiPo discharge curve, as (state of charge, volts per cell) pairs.
///
/// The shape is what makes a pack readable: it falls off the charge voltage
/// quickly, sits on a long flat plateau where the voltmeter tells you almost
/// nothing, then drops off a cliff at the end. Interpolated linearly between
/// the points, which is as much resolution as an OSD can show.
const DISCHARGE_CURVE: [(f64, f64); 9] = [
    (0.0, 3.2),
    (0.05, 3.45),
    (0.1, 3.57),
    (0.2, 3.66),
    (0.4, 3.75),
    (0.6, 3.83),
    (0.8, 3.95),
    (0.9, 4.05),
    (1.0, CELL_FULL_VOLTS),
];

// --- Propeller and pack arithmetic ------------------------------------------

/// True for a petrol engine rather than an electric motor.
#[inline]
pub fn is_combustion(motor: &MotorSpec) -> bool {
    motor.combustion.is_some()
}

/// True for a tank of petrol rather than a pack of cells.
#[inline]
pub fn is_fuel_tank(battery: &BatterySpec) -> bool {
    battery.fuel.is_some()
}

/// Nominal voltage of a pack, volts. The number it is sold under.
#[inline]
pub fn nominal_voltage(battery: &BatterySpec) -> f64 {
    battery.cells as f64 * CELL_NOMINAL_VOLTS
}

/// Rpm the combo turns on a given terminal voltage.
///
/// An engine ignores the voltage, because there is nothing electrical
/// deciding how fast it goes: it turns its own peaking rpm at full throttle
/// and its own idle with the stick shut, and the caller has already said
/// which of those it is asking about by handing over a `throttle`.
pub fn propeller_rpm(motor: &MotorSpec, volts: f64, throttle: f64) -> f64 {
    if let Some(engine) = motor.combustion {
        let power = clamp(throttle, 0.0, 1.0);
        return engine.idle_rpm + (engine.max_rpm - engine.idle_rpm) * power;
    }
    volts.max(0.0) * motor.kv * PROP_LOAD_FACTOR
}

/// Airspeed at which the propeller stops producing thrust, m/s.
///
/// The speed the propeller would screw itself forward at if the air were
/// solid: arrive that fast and the blade has no angle of attack left to work
/// with. This is what bounds level-flight top speed.
pub fn pitch_speed(motor: &MotorSpec, volts: f64) -> f64 {
    PITCH_SPEED_K * propeller_rpm(motor, volts, 1.0) * motor.prop_pitch
}

/// Propellers the combination turns. One, unless it says otherwise.
#[inline]
pub fn propeller_count(motor: &MotorSpec) -> u32 {
    motor.count.unwrap_or(1).max(1)
}

/// Static thrust at full throttle, newtons, from every propeller together.
pub fn static_thrust(motor: &MotorSpec, volts: f64) -> f64 {
    let rpm = propeller_rpm(motor, volts, 1.0);
    let geometry = motor.prop_diameter.powf(3.5) / motor.prop_pitch.sqrt();
    STAPLES_THRUST_K * rpm * geometry * pitch_speed(motor, volts) * propeller_count(motor) as f64
}

/// Swept area of the propeller discs together, m^2.
pub fn disc_area(motor: &MotorSpec) -> f64 {
    let radius = (motor.prop_diameter * 0.0254) / 2.0;
    std::f64::consts::PI * radius * radius * propeller_count(motor) as f64
}

/// Electrical power drawn to hold a thrust at an airspeed, watts.
///
/// Momentum theory: thrust is air thrown backwards, and throwing it costs
/// `T * (V + vi)` where `vi` is how much faster the propeller has to move the
/// air than it is already arriving. Solved from
/// `T = 2 rho A vi (V + vi)`. At a *fixed* thrust this rises with airspeed —
/// "a cruising propeller is cheap" is a statement about the thrust a wing
/// needs in cruise (its drag, a fraction of its weight), not about the power
/// at equal thrust.
pub fn electrical_power(motor: &MotorSpec, thrust: f64, airspeed: f64, density: f64) -> f64 {
    // `thrust > 0` is false for NaN too, and a NaN thrust must draw no power.
    if thrust <= 0.0 || thrust.is_nan() {
        return 0.0;
    }
    let v = airspeed.max(0.0);
    let area = disc_area(motor);
    let induced = 0.5 * (-v + (v * v + (2.0 * thrust) / (density * area)).sqrt());
    (thrust * (v + induced)) / POWERTRAIN_EFFICIENCY
}

/// Shaft power the engine has to make to hold a thrust at an airspeed, watts.
///
/// The same momentum theory [`electrical_power`] is built on, stopped one
/// stage earlier: an engine has no controller and no windings to heat, so the
/// propeller's own efficiency is the whole of the loss.
pub fn shaft_power(motor: &MotorSpec, thrust: f64, airspeed: f64, density: f64) -> f64 {
    if thrust <= 0.0 || thrust.is_nan() {
        return 0.0;
    }
    let v = airspeed.max(0.0);
    let area = disc_area(motor);
    let induced = 0.5 * (-v + (v * v + (2.0 * thrust) / (density * area)).sqrt());
    (thrust * (v + induced)) / PROP_EFFICIENCY
}

/// Petrol burned to hold a thrust at an airspeed, litres per hour.
///
/// Brake specific fuel consumption against the shaft work being asked for,
/// and never below the idle burn: an engine coasting down from height with
/// the stick shut is still running, and a tank does not care that the pilot
/// has stopped asking for anything.
pub fn fuel_burn(motor: &MotorSpec, thrust: f64, airspeed: f64, density: f64) -> f64 {
    let Some(engine) = motor.combustion else {
        return 0.0;
    };
    let kilowatts = shaft_power(motor, thrust, airspeed, density) / 1000.0;
    (kilowatts * engine.litres_per_kwh).max(engine.idle_litres_per_hour)
}

/// Resting voltage of one cell at a state of charge, volts.
pub fn cell_voltage(charge: f64) -> f64 {
    let soc = clamp(charge, 0.0, 1.0);
    for i in 1..DISCHARGE_CURVE.len() {
        let (low_soc, low_volts) = DISCHARGE_CURVE[i - 1];
        let (high_soc, high_volts) = DISCHARGE_CURVE[i];
        if soc <= high_soc {
            let span = high_soc - low_soc;
            let t = if span > 0.0 {
                (soc - low_soc) / span
            } else {
                0.0
            };
            return low_volts + (high_volts - low_volts) * t;
        }
    }
    CELL_FULL_VOLTS
}

/// How much harder than its plateau a pack is to pull from at a state of
/// charge.
///
/// One above the knee, and rising to [`SAG_AT_EMPTY`] as the pack empties.
/// The curve is squared rather than straight because that is the shape the
/// cells have: nothing for most of the flight, then all of it at once in the
/// last third.
pub fn sag_factor(charge: f64) -> f64 {
    let soc = clamp(charge, 0.0, 1.0);
    if soc >= SAG_KNEE_CHARGE {
        return 1.0;
    }
    let spent = 1.0 - soc / SAG_KNEE_CHARGE;
    1.0 + (SAG_AT_EMPTY - 1.0) * spent * spent
}

/// Internal resistance of a pack, ohms.
///
/// Cells in series add their resistance; a bigger cell has less of it. A tired
/// pack has more of it than a fresh one — see [`sag_factor`] — so the same
/// aircraft on the same stick is weaker at the end of the flight.
pub fn pack_resistance(battery: &BatterySpec, charge: f64) -> f64 {
    let scale = RESISTANCE_REFERENCE_MAH / battery.capacity_mah.max(1.0);
    let per_cell = match battery.chemistry {
        Some(Chemistry::Liion) => LIION_CELL_RESISTANCE_OHM,
        _ => CELL_RESISTANCE_OHM,
    };
    battery.cells as f64 * per_cell * scale.min(3.0) * sag_factor(charge)
}

/// True while a pack can be fitted to a combo.
///
/// Two tests, and the first one is not a subtlety: an engine will not run on
/// a battery and a motor will not run on petrol, so the two catalogues never
/// mix however well the numbers line up. What is left is the cell count.
pub fn fits_motor(motor: &MotorSpec, battery: &BatterySpec) -> bool {
    if is_combustion(motor) != is_fuel_tank(battery) {
        return false;
    }
    battery.cells >= motor.cells.min && battery.cells <= motor.cells.max
}

// --- Runtime ----------------------------------------------------------------

/// The live power system of one aircraft.
///
/// Mutated in place by [`Powerplant::step`], which runs inside the physics
/// step. Everything on it is a reading a pilot would actually have on the
/// OSD.
#[derive(Debug, Clone)]
pub struct Powerplant {
    pub motor: MotorSpec,
    pub battery: BatterySpec,
    /// Charge remaining, 1 full to 0 flat.
    pub charge: f64,
    /// Drawn out of the pack so far, mAh. Zero on an engine.
    pub consumed_mah: f64,
    /// Petrol left in the tank, litres. Zero on an electric aircraft — the
    /// gauge a pilot of one of these actually flies on. `charge` is the same
    /// number as a fraction, so everything that already reads a state of
    /// charge reads a tank without knowing there is one.
    pub fuel_litres: f64,
    /// What the engine is drinking right now, litres per hour.
    pub fuel_burn_litres_per_hour: f64,
    /// Pack voltage with no load on it, volts.
    pub resting_voltage: f64,
    /// Pack voltage at the terminals right now, volts.
    pub voltage: f64,
    /// What the aircraft is drawing, amps.
    pub current: f64,
    /// Current averaged over the last few seconds, for the endurance
    /// estimate. On a fuel system the same field rides in litres per hour.
    pub average_current: f64,
    /// Seconds the average has been running for. The averaging window grows
    /// to [`ENDURANCE_SMOOTHING`] rather than starting there, so the estimate
    /// is honest from the first step.
    pub averaged_seconds: f64,
    /// Flight left at the present draw, seconds.
    pub endurance_seconds: f64,
    /// Thrust available as a fraction of the airframe's rated thrust: the
    /// square of the voltage ratio, above one on a pack straight off the
    /// charger and zero once the ESC has cut the motor.
    pub thrust_factor: f64,
    /// True once low voltage has stopped the motor.
    pub cut: bool,
}

impl Powerplant {
    /// A full pack — or a full tank — on the aircraft.
    pub fn new(motor: MotorSpec, battery: BatterySpec) -> Self {
        let mut plant = Powerplant {
            motor,
            battery,
            charge: 1.0,
            consumed_mah: 0.0,
            fuel_litres: 0.0,
            fuel_burn_litres_per_hour: 0.0,
            resting_voltage: 0.0,
            voltage: 0.0,
            current: 0.0,
            average_current: AVIONICS_AMPS,
            averaged_seconds: 0.0,
            endurance_seconds: 0.0,
            thrust_factor: 1.0,
            cut: false,
        };
        plant.reset();
        plant
    }

    /// Puts a full pack — or a full tank — back on the aircraft.
    fn reset(&mut self) {
        self.charge = 1.0;
        self.consumed_mah = 0.0;
        self.averaged_seconds = 0.0;
        self.cut = false;

        if let Some(fuel) = self.battery.fuel {
            // Nothing electrical to report: an engine has no pack behind it,
            // and a gauge reading nought volts is the honest answer rather
            // than a fault.
            self.resting_voltage = 0.0;
            self.voltage = 0.0;
            self.fuel_litres = fuel.litres;
            self.fuel_burn_litres_per_hour = self
                .motor
                .combustion
                .map_or(0.0, |engine| engine.idle_litres_per_hour);
            self.current = 0.0;
            // Seeded at the idle burn rather than at nothing, for the same
            // reason the electric side is seeded at the avionics draw: an
            // endurance estimate that starts from zero spends its first few
            // seconds claiming for ever.
            self.average_current = self.fuel_burn_litres_per_hour;
            // A petrol engine makes the thrust it makes: there is no pack
            // behind it to sag, so it pulls exactly as hard on the last litre
            // as on the first.
            self.thrust_factor = 1.0;
            self.endurance_seconds =
                fuel_endurance_at(self.fuel_litres, self.fuel_burn_litres_per_hour);
            return;
        }

        self.resting_voltage = self.battery.cells as f64 * CELL_FULL_VOLTS;
        self.voltage = self.resting_voltage;
        self.fuel_litres = 0.0;
        self.fuel_burn_litres_per_hour = 0.0;
        self.current = AVIONICS_AMPS;
        self.average_current = AVIONICS_AMPS;
        self.thrust_factor = voltage_thrust_factor(self, self.voltage);
        self.endurance_seconds = endurance_at(
            self.battery.capacity_mah,
            self.consumed_mah,
            self.average_current,
        );
    }
}

/// Thrust multiplier a terminal voltage is worth, against the pack's nominal.
fn voltage_thrust_factor(plant: &Powerplant, volts: f64) -> f64 {
    let ratio = volts / nominal_voltage(&plant.battery);
    clamp(ratio * ratio, 0.0, 2.0)
}

/// Flight remaining at a burn, seconds.
fn fuel_endurance_at(fuel_litres: f64, litres_per_hour: f64) -> f64 {
    if litres_per_hour <= 1e-6 {
        return f64::INFINITY;
    }
    (fuel_litres.max(0.0) / litres_per_hour) * 3600.0
}

/// Flight remaining at a draw, seconds.
fn endurance_at(capacity_mah: f64, consumed_mah: f64, amps: f64) -> f64 {
    let remaining_mah = (capacity_mah - consumed_mah).max(0.0);
    if amps <= 1e-3 {
        return f64::INFINITY;
    }
    (remaining_mah / (amps * 1000.0)) * 3600.0
}

impl Powerplant {
    /// Advances the pack by one physics step.
    ///
    /// `thrust` is what the propeller actually made this step and `inflow`
    /// the air arriving down its axis, because that — not the throttle stick
    /// — is what the pack is paying for: the same stick position costs half
    /// as much in a dive as it does hanging off the propeller at walking
    /// pace.
    ///
    /// The voltage the next step's thrust is scaled by is the one measured
    /// under this step's load. At 240 Hz that lag is worth microvolts, and it
    /// is what keeps the whole thing a straight line instead of an equation
    /// solved every frame.
    pub fn step(&mut self, thrust: f64, inflow: f64, density: f64, dt: f64) {
        if self.battery.fuel.is_some() {
            self.step_fuel_system(thrust, inflow, density, dt);
            return;
        }

        let motor_amps = if self.cut {
            0.0
        } else {
            (electrical_power(&self.motor, thrust, inflow, density) / self.voltage.max(1.0))
                .min(self.motor.esc_amps)
        };
        let amps = motor_amps + AVIONICS_AMPS;

        self.consumed_mah += (amps * 1000.0 * dt) / 3600.0;
        self.charge = clamp(
            1.0 - self.consumed_mah / self.battery.capacity_mah.max(1.0),
            0.0,
            1.0,
        );

        self.resting_voltage = self.battery.cells as f64 * cell_voltage(self.charge);
        self.voltage =
            (self.resting_voltage - amps * pack_resistance(&self.battery, self.charge)).max(0.0);
        self.current = amps;

        // The ESC watches the loaded voltage and stops the motor before the
        // pack is damaged; with the motor off the pack recovers a little, and
        // it is allowed back only once it has recovered properly. That is why
        // a flat wing gives the pilot one more short burst and then nothing.
        let loaded_cell = self.voltage / self.battery.cells as f64;
        let resting_cell = self.resting_voltage / self.battery.cells as f64;
        if !self.cut {
            if self.charge <= 0.0 || loaded_cell < CELL_CUTOFF_VOLTS {
                self.cut = true;
            }
        } else if self.charge > 0.0 && resting_cell > CELL_RECOVER_VOLTS {
            self.cut = false;
        }

        self.thrust_factor = if self.cut {
            0.0
        } else {
            voltage_thrust_factor(self, self.voltage)
        };

        self.averaged_seconds += dt;
        let window = self.averaged_seconds.min(ENDURANCE_SMOOTHING);
        let blend = if window > dt {
            1.0 - (-dt / window).exp()
        } else {
            1.0
        };
        self.average_current += (amps - self.average_current) * blend;
        self.endurance_seconds = endurance_at(
            self.battery.capacity_mah,
            self.consumed_mah,
            self.average_current,
        );
    }

    /// The same step for an aircraft running on petrol.
    ///
    /// Simpler than a pack in every way that matters, and different in the
    /// one way a pilot notices. There is no sag: an engine pulls as hard on
    /// the last litre as on the first. There is no recovery either — a tank
    /// that has run dry stays dry, and the propeller stops for good. And the
    /// engine drinks whether it is being asked for anything or not.
    fn step_fuel_system(&mut self, thrust: f64, inflow: f64, density: f64, dt: f64) {
        let capacity = self.battery.fuel.map_or(0.0, |fuel| fuel.litres).max(1e-6);
        let burn = if self.cut {
            0.0
        } else {
            fuel_burn(&self.motor, thrust, inflow, density)
        };

        self.fuel_litres = (self.fuel_litres - (burn * dt) / 3600.0).max(0.0);
        self.charge = clamp(self.fuel_litres / capacity, 0.0, 1.0);
        self.fuel_burn_litres_per_hour = burn;
        if self.fuel_litres <= FUEL_DRY_LITRES {
            self.cut = true;
        }
        self.thrust_factor = if self.cut { 0.0 } else { 1.0 };

        self.averaged_seconds += dt;
        let window = self.averaged_seconds.min(ENDURANCE_SMOOTHING);
        let blend = if window > dt {
            1.0 - (-dt / window).exp()
        } else {
            1.0
        };
        // The average rides on the same field the electric side uses, in
        // litres per hour rather than amps: one smoothed number, one
        // endurance estimate.
        self.average_current += (burn - self.average_current) * blend;
        self.endurance_seconds = if self.cut {
            0.0
        } else {
            fuel_endurance_at(self.fuel_litres, self.average_current)
        };
    }
}

// --- Fitting a power system to an airframe ----------------------------------

/// The airframe as it flies with a given power system fitted.
///
/// The airframe's own configuration describes it as delivered; this is the
/// same airframe with a different motor on the back and a different pack in
/// the bay, so exactly three numbers move: what it weighs, how hard it
/// pulls, and how fast the propeller can still push it.
pub fn fit_powerplant(
    config: AircraftConfig,
    dry_mass_kg: f64,
    motor: &MotorSpec,
    battery: &BatterySpec,
) -> AircraftConfig {
    let volts = nominal_voltage(battery);
    let mut fitted = config;
    fitted.mass =
        dry_mass_kg + motor.mass_kg * propeller_count(motor) as f64 + loaded_mass(battery);
    fitted.max_thrust = static_thrust(motor, volts);
    fitted.prop_pitch_speed = pitch_speed(motor, volts);
    fitted.idle_thrust = Some(idle_thrust_fraction(motor));
    fitted
}

/// What a pack or a tank puts on the aeroplane, kilograms.
///
/// A tank's own `mass_kg` is the empty tank, because what is in it is a
/// separate decision from what it is made of — and it is the fuel that is the
/// weight. The aircraft is flown at its full-tank weight for the whole flight
/// rather than lightening as it burns, exactly as an electric one is flown at
/// its pack's weight.
pub fn loaded_mass(battery: &BatterySpec) -> f64 {
    match battery.fuel {
        None => battery.mass_kg,
        Some(fuel) => battery.mass_kg + fuel.litres * FUEL_DENSITY_KG_PER_LITRE,
    }
}

/// Thrust with the throttle shut, as a fraction of the airframe's rated
/// thrust.
///
/// Zero on anything electric: a stopped motor pushes nothing. An engine is
/// the other way round — it is still running — and what its idle is worth
/// falls straight out of the propeller: thrust goes with the square of rpm,
/// so an engine idling at a quarter of its peaking speed is making a
/// sixteenth of its thrust.
pub fn idle_thrust_fraction(motor: &MotorSpec) -> f64 {
    let Some(engine) = motor.combustion else {
        return 0.0;
    };
    if engine.max_rpm <= 0.0 {
        return 0.0;
    }
    let ratio = clamp(engine.idle_rpm / engine.max_rpm, 0.0, 1.0);
    ratio * ratio
}

/// Current the combo asks for standing still at full throttle, amps.
///
/// The hardest a setup is ever worked: static, at full throttle, is where a
/// propeller is doing the most work for the least airspeed. Quoted against
/// the ESC's own rating in the hangar, and deliberately *not* clamped to it —
/// the point of the number is to show a combo asking for more than its
/// controller is rated to give.
pub fn motor_demand_amps(motor: &MotorSpec, battery: &BatterySpec) -> f64 {
    // An engine has no controller to overrun and nothing to measure in amps.
    let volts = nominal_voltage(battery);
    if volts <= 0.0 {
        return 0.0;
    }
    electrical_power(motor, static_thrust(motor, volts), 0.0, REFERENCE_DENSITY) / volts
}

/// Fuel an engine burns standing still at full throttle, litres per hour.
///
/// The engine's equivalent of [`static_current`], and the hardest it is ever
/// worked: full throttle, no airspeed, the propeller doing the most work for
/// the least return. What a run-up on the runway actually costs.
pub fn static_burn(motor: &MotorSpec) -> f64 {
    if !is_combustion(motor) {
        return 0.0;
    }
    fuel_burn(motor, static_thrust(motor, 0.0), 0.0, REFERENCE_DENSITY)
}

/// The same with the ESC's limit and the avionics applied: what is drawn.
pub fn static_current(motor: &MotorSpec, battery: &BatterySpec) -> f64 {
    motor_demand_amps(motor, battery).min(motor.esc_amps) + AVIONICS_AMPS
}

/// A pack — or a tank — the way it is written on the label.
pub fn format_battery(battery: &BatterySpec) -> String {
    if let Some(fuel) = battery.fuel {
        let litres = if fuel.litres.fract() == 0.0 {
            format!("{:.0}", fuel.litres)
        } else {
            format!("{:.1}", fuel.litres)
        };
        return format!("{litres} L");
    }
    let capacity = if battery.capacity_mah >= 10000.0 {
        format!("{:.0} Ah", battery.capacity_mah / 1000.0)
    } else {
        format!("{} mAh", battery.capacity_mah as i64)
    };
    let chemistry = match battery.chemistry {
        Some(Chemistry::Liion) => " Li-ion",
        _ => "",
    };
    format!("{}S {}{}", battery.cells, capacity, chemistry)
}

/// Endurance, in the units a pilot plans a flight in.
pub fn format_endurance(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "unlimited".to_string();
    }
    let minutes = (seconds / 60.0).floor() as i64;
    let rest = (seconds % 60.0).round() as i64;
    if minutes <= 0 {
        return format!("{rest} s");
    }
    format!("{minutes} min {rest:02} s")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f64, b: f64, tol: f64, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
    }

    /// A stand-in for the catalogue's 3800 kV class motor on 3.5x2.5 props —
    /// the numbers the CA35-160 is actually built around.
    fn electric_motor() -> MotorSpec {
        MotorSpec {
            id: "test-motor".to_string(),
            motor: "Test 3800kV".to_string(),
            kv: 3800.0,
            esc_amps: 35.0,
            prop_diameter: 3.5,
            prop_pitch: 2.5,
            cells: CellRange { min: 3, max: 4 },
            mass_kg: 0.0175,
            count: None,
            combustion: None,
            summary: "test combo".to_string(),
        }
    }

    fn lipo_pack() -> BatterySpec {
        BatterySpec {
            id: "test-pack".to_string(),
            cells: 4,
            capacity_mah: 750.0,
            c_rating: 120.0,
            mass_kg: 0.055,
            chemistry: None,
            fuel: None,
        }
    }

    fn engine_motor() -> MotorSpec {
        MotorSpec {
            id: "test-engine".to_string(),
            motor: "Test 20cc".to_string(),
            kv: 0.0,
            esc_amps: 0.0,
            prop_diameter: 11.0,
            prop_pitch: 6.0,
            cells: CellRange { min: 0, max: 0 },
            mass_kg: 0.9,
            count: None,
            combustion: Some(CombustionSpec {
                displacement_cc: 20.0,
                max_rpm: 14000.0,
                idle_rpm: 3500.0,
                litres_per_kwh: 1.5,
                idle_litres_per_hour: 0.4,
            }),
            summary: "test engine".to_string(),
        }
    }

    fn fuel_tank() -> BatterySpec {
        BatterySpec {
            id: "test-tank".to_string(),
            cells: 0,
            capacity_mah: 0.0,
            c_rating: 0.0,
            mass_kg: 1.0,
            chemistry: None,
            fuel: Some(FuelSpec { litres: 11.5 }),
        }
    }

    #[test]
    fn the_discharge_curve_reads_like_a_lipo() {
        // Empty at the cutoff, full at the charge voltage, and the plateau in
        // between tells a pilot almost nothing — which is the point.
        assert_close(cell_voltage(0.0), 3.2, 1e-12, "empty");
        assert_close(cell_voltage(1.0), CELL_FULL_VOLTS, 1e-12, "full");
        let plateau = cell_voltage(0.5);
        assert!(plateau > 3.66 && plateau < 3.83, "mid-plateau: {plateau}");
        // Clamped inputs stay on the curve.
        assert_close(cell_voltage(-1.0), 3.2, 1e-12, "below empty");
        assert_close(cell_voltage(2.0), CELL_FULL_VOLTS, 1e-12, "above full");
    }

    #[test]
    fn sag_stays_flat_until_the_knee_then_rises() {
        assert_close(sag_factor(1.0), 1.0, 1e-12, "fresh");
        assert_close(sag_factor(SAG_KNEE_CHARGE), 1.0, 1e-12, "at the knee");
        assert_close(sag_factor(0.0), SAG_AT_EMPTY, 1e-12, "at the bottom");
        let mid = sag_factor(SAG_KNEE_CHARGE / 2.0);
        assert!(mid > 1.0 && mid < SAG_AT_EMPTY, "between: {mid}");
        // Squared, not linear: the first half below the knee costs a quarter
        // of the climb, the last half the other three quarters — the pack
        // goes off in the final minute rather than fading evenly.
        assert!(mid < 1.0 + (SAG_AT_EMPTY - 1.0) * 0.5);
    }

    #[test]
    fn bigger_packs_sag_less_and_lithium_sags_more() {
        let big = BatterySpec {
            capacity_mah: 16000.0,
            ..lipo_pack()
        };
        let small = lipo_pack();
        // The scale is capped at three times, so a 16 Ah pack sits at the
        // floor while a 750 mAh one is over it.
        assert!(pack_resistance(&big, 1.0) < pack_resistance(&small, 1.0));
        let liion = BatterySpec {
            chemistry: Some(Chemistry::Liion),
            ..lipo_pack()
        };
        assert!(
            pack_resistance(&liion, 1.0) > pack_resistance(&small, 1.0),
            "long-range packs are flown gently for a reason"
        );
        // Series cells add.
        let six_s = BatterySpec {
            cells: 6,
            ..lipo_pack()
        };
        assert_close(
            pack_resistance(&six_s, 1.0) / pack_resistance(&small, 1.0),
            1.5,
            1e-9,
            "resistance scales with cell count",
        );
    }

    #[test]
    fn catalogues_never_mix() {
        let motor = electric_motor();
        let pack = lipo_pack();
        let engine = engine_motor();
        let tank = fuel_tank();

        assert!(fits_motor(&motor, &pack), "the delivered combination");
        assert!(
            !fits_motor(&engine, &pack),
            "an engine will not run on a battery"
        );
        assert!(!fits_motor(&motor, &tank), "a motor will not run on petrol");
        assert!(fits_motor(&engine, &tank), "the delivered combination");

        // Inside either kind it is the cell count that decides.
        let three_s = BatterySpec {
            cells: 3,
            ..lipo_pack()
        };
        assert!(fits_motor(&motor, &three_s));
        let six_s = BatterySpec {
            cells: 6,
            ..lipo_pack()
        };
        assert!(
            !fits_motor(&motor, &six_s),
            "6S on a 3-4S combo is a different setup"
        );
    }

    #[test]
    fn the_propeller_model_reproduces_the_airframe_numbers() {
        let motor = electric_motor();
        let volts = nominal_voltage(&lipo_pack()); // 4S = 14.8 V
                                                   // 14.8 * 3800 * 0.85 loaded rpm, on a 2.5" pitch: the pitch speed the
                                                   // CA35-160 is sold with is 50.6 m/s.
        assert_close(pitch_speed(&motor, volts), 50.6, 0.2, "pitch speed");
        // Static thrust of one 3.5x2.5 at that rpm: a few newtons, the class
        // of number four of them add up to 21.5 N on.
        let one = static_thrust(&motor, volts);
        assert!(one > 4.0 && one < 7.0, "static thrust per motor: {one}");
        let disc = disc_area(&motor);
        let pitch = pitch_speed(&motor, volts);
        // Four of the same motor multiply thrust and disc, not pitch speed.
        let quad = MotorSpec {
            count: Some(4),
            ..motor
        };
        assert_close(static_thrust(&quad, volts), one * 4.0, 1e-9, "thrust x4");
        assert_close(
            pitch_speed(&quad, volts),
            pitch,
            1e-12,
            "pitch speed unchanged",
        );
        assert_close(disc_area(&quad), disc * 4.0, 1e-12, "disc x4");
    }

    #[test]
    fn propeller_power_follows_momentum_theory() {
        let motor = electric_motor();
        // No thrust, no power.
        assert_eq!(electrical_power(&motor, 0.0, 10.0, REFERENCE_DENSITY), 0.0);
        // A hover is the textbook case: T^1.5 / sqrt(2 rho A), over the
        // powertrain efficiency.
        let area = disc_area(&motor);
        let ideal_hover = 20.0_f64.powf(1.5) / (2.0 * REFERENCE_DENSITY * area).sqrt();
        let hover = electrical_power(&motor, 20.0, 0.0, REFERENCE_DENSITY);
        assert_close(
            hover,
            ideal_hover / POWERTRAIN_EFFICIENCY,
            1e-6,
            "hover power",
        );
        // More thrust, more power — monotonically, at any airspeed.
        assert!(
            electrical_power(&motor, 30.0, 10.0, REFERENCE_DENSITY)
                > electrical_power(&motor, 20.0, 10.0, REFERENCE_DENSITY)
        );
        // And in a hover thin air is dearer, not cheaper: the disc has to
        // throw less-dense air faster to shift the same momentum — the same
        // reason the mountain presets are flown with more airspeed, not more
        // throttle.
        assert!(
            electrical_power(&motor, 20.0, 0.0, 0.9) > electrical_power(&motor, 20.0, 0.0, 1.225)
        );
    }

    #[test]
    fn a_fresh_pack_sits_above_its_nominal() {
        let plant = Powerplant::new(electric_motor(), lipo_pack());
        assert_eq!(plant.charge, 1.0);
        assert_close(
            plant.resting_voltage,
            4.0 * CELL_FULL_VOLTS,
            1e-12,
            "4S off the charger",
        );
        // Thrust follows the square of the voltage ratio: 4.2/3.7 squared.
        let ratio = CELL_FULL_VOLTS / CELL_NOMINAL_VOLTS;
        assert_close(
            plant.thrust_factor,
            ratio * ratio,
            1e-9,
            "fresh pack pulls harder",
        );
        assert!(!plant.cut);
    }

    #[test]
    fn the_pack_runs_down_and_the_esc_cuts_it() {
        let mut plant = Powerplant::new(electric_motor(), lipo_pack());
        let dt = 1.0 / 240.0;
        // Ten seconds of full static thrust at 240 Hz.
        for _ in 0..(10.0 / dt) as usize {
            plant.step(
                static_thrust(&plant.motor, plant.voltage),
                0.0,
                REFERENCE_DENSITY,
                dt,
            );
        }
        assert!(plant.consumed_mah > 0.0, "the pack pays for the thrust");
        assert!(plant.charge < 1.0);
        assert!(
            plant.voltage < plant.resting_voltage,
            "the terminals sag under load"
        );
        assert!(plant.endurance_seconds.is_finite() && plant.endurance_seconds > 0.0);

        // Drain it to the bottom: the ESC cuts, and the thrust goes with it.
        plant.consumed_mah = plant.battery.capacity_mah;
        plant.step(0.0, 0.0, REFERENCE_DENSITY, dt);
        assert!(plant.cut, "a flat pack cuts the motor");
        assert_eq!(plant.thrust_factor, 0.0);
        assert_eq!(plant.charge, 0.0);
    }

    #[test]
    fn a_cut_motor_comes_back_once_the_pack_recovers() {
        let mut plant = Powerplant::new(electric_motor(), lipo_pack());
        // Ninety percent spent: resting cell voltage is back above the
        // recover threshold, so a short rest re-arms the motor.
        plant.consumed_mah = plant.battery.capacity_mah * 0.9;
        plant.step(0.0, 0.0, REFERENCE_DENSITY, 1.0 / 240.0);
        plant.cut = true;
        plant.step(0.0, 0.0, REFERENCE_DENSITY, 1.0 / 240.0);
        assert!(!plant.cut, "recovered above the resting threshold");
        assert!(plant.thrust_factor > 0.0);
    }

    #[test]
    fn a_tank_drinks_and_stays_dry() {
        let mut plant = Powerplant::new(engine_motor(), fuel_tank());
        assert_close(plant.fuel_litres, 11.5, 1e-12, "full tank");
        assert_eq!(plant.voltage, 0.0, "an engine has no pack behind it");
        assert_close(plant.thrust_factor, 1.0, 1e-12, "no sag to speak of");
        // Idling on the ground still costs fuel — the engine is running.
        let dt = 1.0 / 240.0;
        for _ in 0..(60.0 / dt) as usize {
            plant.step(0.0, 0.0, REFERENCE_DENSITY, dt);
        }
        assert!(plant.fuel_litres < 11.5, "the idle burns the tank too");
        assert_close(
            plant.fuel_burn_litres_per_hour,
            0.4,
            1e-9,
            "burn floored at the idle",
        );

        // Empty it: dry for good, no recovery burst.
        plant.fuel_litres = 0.0;
        plant.step(0.0, 0.0, REFERENCE_DENSITY, dt);
        assert!(plant.cut);
        assert_eq!(plant.thrust_factor, 0.0);
        assert_eq!(plant.endurance_seconds, 0.0);
        plant.step(50.0, 0.0, REFERENCE_DENSITY, dt);
        assert!(plant.cut, "a dry tank stays dry");
    }

    #[test]
    fn an_idle_is_worth_the_square_of_its_rpm_share() {
        // A quarter of the peaking rpm is a sixteenth of the thrust.
        assert_close(
            idle_thrust_fraction(&engine_motor()),
            0.0625,
            1e-12,
            "quarter rpm",
        );
        // Electric: nothing at all.
        assert_eq!(idle_thrust_fraction(&electric_motor()), 0.0);
    }

    #[test]
    fn fitting_a_powerplant_moves_three_numbers() {
        let fitted = fit_powerplant(
            crate::flight::config::CA35_160,
            0.15, // dry airframe
            &electric_motor(),
            &lipo_pack(),
        );
        // Mass: dry + one motor + the pack.
        assert_close(
            fitted.mass,
            0.15 + 0.0175 + loaded_mass(&lipo_pack()),
            1e-12,
            "all-up mass",
        );
        assert_close(
            fitted.max_thrust,
            static_thrust(&electric_motor(), 14.8),
            1e-9,
            "thrust",
        );
        assert_close(fitted.prop_pitch_speed, 50.6, 0.2, "pitch speed");
        // The airframe's own identity is untouched.
        assert_eq!(fitted.name, crate::flight::config::CA35_160.name);
        assert!(fitted.rotor.is_some(), "still the quadcopter it was");
    }

    #[test]
    fn labels_read_the_way_they_are_written() {
        assert_eq!(format_battery(&lipo_pack()), "4S 750 mAh");
        let ah = BatterySpec {
            capacity_mah: 16000.0,
            chemistry: Some(Chemistry::Liion),
            ..lipo_pack()
        };
        assert_eq!(format_battery(&ah), "4S 16 Ah Li-ion");
        assert_eq!(format_battery(&fuel_tank()), "11.5 L");
        let whole = BatterySpec {
            fuel: Some(FuelSpec { litres: 28.0 }),
            ..fuel_tank()
        };
        assert_eq!(format_battery(&whole), "28 L");

        assert_eq!(format_endurance(f64::INFINITY), "unlimited");
        assert_eq!(format_endurance(45.0), "45 s");
        assert_eq!(format_endurance(90.4), "1 min 30 s");
        assert_eq!(format_endurance(600.0), "10 min 00 s");
    }
}
