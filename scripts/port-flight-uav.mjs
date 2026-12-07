// Generates `crates/carviwings-sim/src/flight/uav_data.rs` from the hangar
// catalogue in `src/sim/flight/uav.ts`.
//
// Transitional tooling for the staged Rust rewrite (docs/rust-rewrite.md):
// while both implementations ship, the TypeScript catalogue stays the source
// of truth for the motors, packs, engines, tanks, rates, paints and dry
// masses, and this script keeps the Rust copy in lockstep with it — values
// are evaluated, not transcribed, so a retune in one place cannot silently
// diverge in the other. The airframe configs come from the same TypeScript
// table `port-flight-config.mjs` evaluates, and land as references to the
// already-generated `config_data` consts rather than new copies.
//
// Usage: node scripts/port-flight-uav.mjs

import { readFileSync, writeFileSync } from "node:fs";

const UAV_SOURCE = "src/sim/flight/uav.ts";
const CONFIG_SOURCE = "src/sim/flight/config.ts";
const LIVERY_SOURCE = "src/sim/flight/livery.ts";
const TARGET = "crates/carviwings-sim/src/flight/uav_data.rs";

// --- TypeScript evaluation ----------------------------------------------------

/** Evaluates the config table the way `port-flight-config.mjs` does. */
function evaluateConfigs() {
  const lines = readFileSync(CONFIG_SOURCE, "utf8").split(/\r?\n/);
  const kept = [];
  let skipping = false;
  let depth = 0;
  for (const line of lines) {
    if (!skipping && /^export interface \w+ \{/.test(line)) {
      skipping = true;
      depth = 0;
    }
    if (skipping) {
      for (const c of line) {
        if (c === "{") depth += 1;
        else if (c === "}") depth -= 1;
      }
      if (depth <= 0) skipping = false;
      continue;
    }
    kept.push(line);
  }
  const stripped = kept
    .join("\n")
    .replace(/^export const /gm, "const ")
    .replace(/: AircraftConfig\b/g, "")
    .replace(/ as const\b/g, "");
  const names = [...stripped.matchAll(/^const (\w+) =/gm)].map((m) => m[1]);
  return new Function(`${stripped}\nreturn { ${names.join(", ")} };`)();
}

/** `DEFAULT_LIVERY` as written in the TypeScript, evaluated not transcribed. */
function evaluateDefaultLivery() {
  const match = /export const DEFAULT_LIVERY: Livery = (\{[^}]*\});/.exec(
    readFileSync(LIVERY_SOURCE, "utf8"),
  );
  if (!match) throw new Error(`no DEFAULT_LIVERY in ${LIVERY_SOURCE}`);
  return new Function(`return ${match[1]};`)();
}

/**
 * The data half of `uav.ts`: the power-system catalogues and the UAV
 * constants. Everything above `export interface Uav` plus everything from
 * the first UAV constant to `DEFAULT_UAV_ID` — the interfaces and the
 * functions between and after are hand-ported to Rust and never evaluated
 * here. The import block at the top of the file is dropped; the prelude
 * supplies the airframe constants and the delivered livery by name.
 */
function evaluateHangar(configs, defaultLivery) {
  const lines = readFileSync(UAV_SOURCE, "utf8").split(/\r?\n/);
  const firstCatalogue = lines.findIndex((l) =>
    /^const \w+: readonly (?:MotorSpec|BatterySpec)\[\] = \[/.test(l),
  );
  const interfaceLine = lines.findIndex((l) => /^export interface Uav \{/.test(l));
  const firstConst = lines.findIndex((l) => /^export const \w+: Uav = \{/.test(l));
  const defaultId = lines.findIndex((l) => /^export const DEFAULT_UAV_ID/.test(l));
  if ([firstCatalogue, interfaceLine, firstConst, defaultId].some((i) => i < 0)) {
    throw new Error(`unexpected layout in ${UAV_SOURCE}`);
  }

  const catalogue = lines
    .slice(firstCatalogue, interfaceLine)
    .join("\n")
    .replace(/: readonly (?:MotorSpec|BatterySpec)\[\]/g, "");
  const constants = lines
    .slice(firstConst, defaultId)
    .join("\n")
    .replace(/^export const /gm, "const ")
    .replace(/: (?:Uav|readonly Uav\[\])/g, "");

  // The names the prelude has to provide: the airframes the constants
  // reference, by identity.
  const source = `${catalogue}\n${constants}`;
  const preludeNames = [
    ...new Set(
      [...source.matchAll(/config:\s*(\w+)/g)].map((m) => m[1]).filter((n) => n !== "DEFAULT_LIVERY"),
    ),
  ];
  const prelude = [
    ...preludeNames.map((name) => {
      if (!(name in configs)) throw new Error(`${UAV_SOURCE} imports unknown airframe ${name}`);
      return `const ${name} = __configs[${JSON.stringify(name)}];`;
    }),
    "const DEFAULT_LIVERY = __defaultLivery;",
  ].join("\n");

  const declared = [
    ...catalogue.matchAll(/^const (\w+) =/gm),
    ...constants.matchAll(/^const (\w+) =/gm),
  ].map((m) => m[1]);
  const values = new Function(
    "__configs",
    "__defaultLivery",
    `${prelude}\n${catalogue}\n${constants}\nreturn { ${declared.join(", ")} };`,
  )(configs, defaultLivery);
  return { values, declared };
}
// --- Rust emission ---------------------------------------------------------------

function rustNumber(value) {
  const s = JSON.stringify(value);
  if (Number.isInteger(value) && !s.includes("e") && !s.includes("E")) {
    return `${s}.0`;
  }
  return s;
}

/**
 * A Rust string literal: the same characters as the TypeScript, written as
 * UTF-8 rather than `\uXXXX` escapes, because the catalogue is full of the
 * middots, crosses and em dashes the summaries are written in.
 */
function rustString(value) {
  return JSON.stringify(value).replace(/\\u([0-9a-fA-F]{4})/g, (_, hex) =>
    String.fromCharCode(parseInt(hex, 16)),
  );
}

const snake = (name) => name.toLowerCase();
const isMotorCatalogue = (name) => /_MOTORS$|_ENGINES$/.test(name);

function emitMotor(motor, out) {
  out.push("        MotorSpec {");
  out.push(`            id: ${rustString(motor.id)}.to_string(),`);
  out.push(`            motor: ${rustString(motor.motor)}.to_string(),`);
  out.push(`            kv: ${rustNumber(motor.kv)},`);
  out.push(`            esc_amps: ${rustNumber(motor.escAmps)},`);
  out.push(`            prop_diameter: ${rustNumber(motor.propDiameter)},`);
  out.push(`            prop_pitch: ${rustNumber(motor.propPitch)},`);
  out.push(`            cells: CellRange { min: ${motor.cells.min}, max: ${motor.cells.max} },`);
  out.push(`            mass_kg: ${rustNumber(motor.massKg)},`);
  out.push(`            count: ${motor.count === undefined ? "None" : `Some(${motor.count})`},`);
  if (motor.combustion) {
    const c = motor.combustion;
    out.push("            combustion: Some(CombustionSpec {");
    out.push(`                displacement_cc: ${rustNumber(c.displacementCc)},`);
    out.push(`                max_rpm: ${rustNumber(c.maxRpm)},`);
    out.push(`                idle_rpm: ${rustNumber(c.idleRpm)},`);
    out.push(`                litres_per_kwh: ${rustNumber(c.litresPerKwh)},`);
    out.push(`                idle_litres_per_hour: ${rustNumber(c.idleLitresPerHour)},`);
    out.push("            }),");
  } else {
    out.push("            combustion: None,");
  }
  out.push(`            summary: ${rustString(motor.summary)}.to_string(),`);
  out.push("        },");
}

function emitBattery(battery, out) {
  if (battery.chemistry !== undefined && battery.chemistry !== "liion") {
    throw new Error(`unknown chemistry ${battery.chemistry}`);
  }
  out.push("        BatterySpec {");
  out.push(`            id: ${rustString(battery.id)}.to_string(),`);
  out.push(`            cells: ${battery.cells},`);
  out.push(`            capacity_mah: ${rustNumber(battery.capacityMah)},`);
  out.push(`            c_rating: ${rustNumber(battery.cRating)},`);
  out.push(`            mass_kg: ${rustNumber(battery.massKg)},`);
  out.push(`            chemistry: ${battery.chemistry === "liion" ? "Some(Chemistry::Liion)" : "None"},`);
  out.push(
    `            fuel: ${battery.fuel === undefined ? "None" : `Some(FuelSpec { litres: ${rustNumber(battery.fuel.litres)} })`},`,
  );
  out.push("        },");
}

function emitUav(uav, airframes, catalogues, defaultLivery, out) {
  // Which catalogue array this UAV's motors/batteries are, by reference: the
  // evaluated constants are the very objects the catalogue consts hold.
  const motorCatalogue = Object.entries(catalogues).find(([, v]) => v === uav.motors);
  const batteryCatalogue = Object.entries(catalogues).find(([, v]) => v === uav.batteries);
  if (!motorCatalogue || !batteryCatalogue) {
    throw new Error(`cannot map ${uav.id} to its catalogues`);
  }
  const airframe = Object.entries(airframes).find(([, v]) => v === uav.config);
  if (!airframe) throw new Error(`cannot map ${uav.id} to an airframe`);

  out.push("        Uav {");
  out.push(`            id: ${rustString(uav.id)},`);
  out.push(`            summary: ${rustString(uav.summary)},`);
  out.push(`            config: airframes::${airframe[0]},`);
  out.push(`            dry_mass_kg: ${rustNumber(uav.dryMassKg)},`);
  const r = uav.defaultRates;
  out.push(
    `            default_rates: ControlRates { roll_rate: ${rustNumber(r.rollRate)}, pitch_rate: ${rustNumber(r.pitchRate)}, roll_expo: ${rustNumber(r.rollExpo)}, pitch_expo: ${rustNumber(r.pitchExpo)} },`,
  );
  out.push(
    uav.defaultLivery === defaultLivery
      ? "            default_livery: default_livery(),"
      : `            default_livery: Livery::new(${rustString(uav.defaultLivery.shell)}, ${rustString(uav.defaultLivery.accent)}),`,
  );
  out.push(`            motors: ${snake(motorCatalogue[0])}(),`);
  out.push(`            batteries: ${snake(batteryCatalogue[0])}(),`);
  out.push(`            default_motor_id: ${rustString(uav.defaultMotorId)},`);
  out.push(`            default_battery_id: ${rustString(uav.defaultBatteryId)},`);
  out.push("        },");
}

// --- run -----------------------------------------------------------------------------

const configs = evaluateConfigs();
const defaultLivery = evaluateDefaultLivery();
const { values, declared } = evaluateHangar(configs, defaultLivery);

const catalogueNames = declared.filter((name) => isMotorCatalogue(name) || /_BATTERIES$|_TANKS$/.test(name));
const catalogues = {};
for (const name of catalogueNames) catalogues[name] = values[name];

const header = `//! The hangar: every aircraft the pilot can fly, as data.
//!
//! Generated by \`scripts/port-flight-uav.mjs\` from the TypeScript catalogue
//! in \`src/sim/flight/uav.ts\` — do not edit by hand. Change the TypeScript
//! hardware, rates or paints and regenerate, so the two implementations
//! cannot drift apart while both ship (docs/rust-rewrite.md). The airframe
//! configs are the same ones \`port-flight-config.mjs\` generates, referenced
//! rather than copied.

use crate::flight::livery::{default_livery, Livery};
use crate::flight::powerplant::{
    BatterySpec, CellRange, Chemistry, CombustionSpec, FuelSpec, MotorSpec,
};
use crate::flight::rates::ControlRates;
use crate::flight::uav::Uav;
use crate::flight::config_data as airframes;

`;

const body = [];
for (const name of catalogueNames) {
  const entries = values[name];
  body.push(`fn ${snake(name)}() -> Vec<${isMotorCatalogue(name) ? "MotorSpec" : "BatterySpec"}> {`);
  body.push("    vec![");
  for (const entry of entries) {
    if (isMotorCatalogue(name)) emitMotor(entry, body);
    else emitBattery(entry, body);
  }
  body.push("    ]");
  body.push("}");
  body.push("");
}
body.push("pub(super) fn hangar_data() -> Vec<Uav> {");
body.push("    vec![");
for (const uav of values.UAVS) {
  emitUav(uav, configs, catalogues, defaultLivery, body);
}
body.push("    ]");
body.push("}");

writeFileSync(TARGET, `${header}\n${body.join("\n")}\n`, "utf8");
console.log(`wrote ${TARGET}: ${catalogueNames.length} catalogues, ${values.UAVS.length} aircraft`);