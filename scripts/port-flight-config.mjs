// Generates `crates/carviwings-sim/src/flight/config_data.rs` from the
// TypeScript airframe table in `src/sim/flight/config.ts`.
//
// Transitional tooling for the staged Rust rewrite (docs/rust-rewrite.md):
// while both implementations ship, the TypeScript config stays the source of
// truth for the airframe numbers, and this script keeps the Rust copy in
// lockstep with it — values are evaluated, not transcribed, so a retune in
// one place cannot silently diverge in the other. Field comments and the
// headline of each airframe's doc block are carried over too.
//
// Usage: node scripts/port-flight-config.mjs

import { readFileSync, writeFileSync } from "node:fs";

const SOURCE = "src/sim/flight/config.ts";
const TARGET = "crates/carviwings-sim/src/flight/config_data.rs";

const src = readFileSync(SOURCE, "utf8");
const lines = src.split(/\r?\n/);

// --- field name mapping (TS camelCase -> Rust snake_case) --------------------

const AIRFRAME_FIELDS = [
  ["name", "name", "str"],
  ["mass", "mass", "f64"],
  ["inertiaRoll", "inertia_roll", "f64"],
  ["inertiaPitch", "inertia_pitch", "f64"],
  ["inertiaYaw", "inertia_yaw", "f64"],
  ["wingArea", "wing_area", "f64"],
  ["wingSpan", "wing_span", "f64"],
  ["chord", "chord", "f64"],
  ["collisionRadius", "collision_radius", "f64"],
  ["maxThrust", "max_thrust", "f64"],
  ["propPitchSpeed", "prop_pitch_speed", "f64"],
  ["throttleRate", "throttle_rate", "f64"],
  ["throttleLag", "throttle_lag", "f64"],
  ["idleThrust", "idle_thrust", "opt-f64"],
  ["cl0", "cl0", "f64"],
  ["clAlpha", "cl_alpha", "f64"],
  ["stallAngle", "stall_angle", "f64"],
  ["stallBlend", "stall_blend", "f64"],
  ["cd0", "cd0", "f64"],
  ["inducedDragFactor", "induced_drag_factor", "f64"],
  ["cyBeta", "cy_beta", "f64"],
  ["cm0", "cm0", "f64"],
  ["cmAlpha", "cm_alpha", "f64"],
  ["cmQ", "cm_q", "f64"],
  ["cmElevator", "cm_elevator", "f64"],
  ["clAileron", "cl_aileron", "f64"],
  ["clP", "cl_p", "f64"],
  ["clBeta", "cl_beta", "f64"],
  ["cnBeta", "cn_beta", "f64"],
  ["cnR", "cn_r", "f64"],
  ["cnRudder", "cn_rudder", "f64"],
  ["cnAileron", "cn_aileron", "f64"],
  ["minControlSpeed", "min_control_speed", "f64"],
  ["neverExceedSpeed", "never_exceed_speed", "f64"],
  ["rotor", "rotor", "rotor"],
  ["undercarriage", "undercarriage", "undercarriage"],
  ["gearHeight", "gear_height", "opt-f64"],
  ["shape", "shape", "shape"],
];

const ROTOR_FIELDS = [
  ["count", "count", "usize"],
  ["armLength", "arm_length", "f64"],
  ["frontalArea", "frontal_area", "f64"],
  ["axialArea", "axial_area", "f64"],
  ["rollAuthority", "roll_authority", "f64"],
  ["pitchAuthority", "pitch_authority", "f64"],
  ["yawAuthority", "yaw_authority", "f64"],
  ["rollDamping", "roll_damping", "f64"],
  ["pitchDamping", "pitch_damping", "f64"],
  ["yawDamping", "yaw_damping", "f64"],
  ["authorityThrottle", "authority_throttle", "f64"],
  ["cruiseFraction", "cruise_fraction", "f64"],
  ["maxTiltDeg", "max_tilt_deg", "f64"],
  ["dragCentreOffset", "drag_centre_offset", "f64"],
  ["finDamping", "fin_damping", "f64"],
  ["stickMixDeg", "stick_mix_deg", "f64"],
];

const UNDERCARRIAGE_VARIANTS = { tricycle: "Tricycle", taildragger: "Taildragger" };
const SHAPE_VARIANTS = {
  glider: "Glider",
  x8: "X8",
  rocket: "Rocket",
  skyeye: "Skyeye",
  triplane: "Triplane",
  p38: "P38",
  biplane: "Biplane",
  c47: "C47",
  jenny: "Jenny",
};

// --- extraction ---------------------------------------------------------------

/**
 * Finds every `export const NAME: AircraftConfig = { ... } as const;` block
 * and returns the name, the object text and the source line range. Brace
 * matching skips strings and comments so a brace inside either cannot end a
 * block early.
 */
function findBlocks() {
  const blocks = [];
  for (let i = 0; i < lines.length; i += 1) {
    const match = /^export const (\w+): AircraftConfig = \{/.exec(lines[i]);
    if (!match) continue;
    let depth = 0;
    let end = -1;
    for (let j = i; j < lines.length; j += 1) {
      const line = lines[j];
      let k = 0;
      let quote = null;
      let comment = false;
      for (; k < line.length; k += 1) {
        const c = line[k];
        if (comment) break;
        if (quote) {
          if (c === "\\") k += 1;
          else if (c === quote) quote = null;
          continue;
        }
        if (c === "'" || c === '"' || c === "`") quote = c;
        else if (c === "/" && line[k + 1] === "/") comment = true;
        else if (c === "{") depth += 1;
        else if (c === "}") {
          depth -= 1;
          if (depth === 0) {
            end = j;
            break;
          }
        }
      }
      if (end >= 0) break;
    }
    if (end < 0) throw new Error(`unterminated block for ${match[1]}`);
    const text = lines.slice(i, end + 1).join("\n");
    const open = text.indexOf("{");
    // Drop the trailing `as const;` after the closing brace.
    const close = text.lastIndexOf("}");
    blocks.push({
      name: match[1],
      objectText: text.slice(open, close + 1),
      firstLine: i,
      lastLine: end,
    });
  }
  return blocks;
}

/** The headline of the `/** ... *\/` doc block immediately above a line. */
function docHeadline(beforeLine) {
  for (let i = beforeLine - 1; i >= 0; i -= 1) {
    const line = lines[i].trim();
    if (line === "") continue;
    if (!line.startsWith("/**") && !line.startsWith("*") && !line.startsWith("*/")) {
      return null;
    }
    if (line.startsWith("/")) {
      // Walk back to the opening of the block, then take its first text line.
      let end = i;
      while (end >= 0 && !lines[end].includes("/**")) end -= 1;
      for (let j = end; j <= i; j += 1) {
        const text = lines[j]
          .trim()
          .replace(/^\/\*\*\s?/, "")
          .replace(/^\*\s?/, "")
          .replace(/\*\/$/, "")
          .trim();
        if (text !== "" && !text.startsWith("@")) return text;
      }
      return null;
    }
  }
  return null;
}

/**
 * Per-field comments inside a block: trailing `// ...` on the field's own
 * line, plus any whole-line comments directly above it.
 */
function fieldComments(block) {
  const comments = new Map();
  let pending = [];
  for (let i = block.firstLine + 1; i < block.lastLine; i += 1) {
    const line = lines[i];
    const trimmed = line.trim();
    const field = /^(\w+):/.exec(trimmed);
    if (field) {
      const trailing = /(\/\/[^*]*)$/.exec(trimmed);
      const parts = [...pending];
      if (trailing) parts.push(trailing[1].trim());
      if (parts.length > 0) comments.set(field[1], parts);
      pending = [];
    } else if (trimmed.startsWith("//")) {
      pending.push(trimmed);
    } else if (trimmed !== "" && !trimmed.startsWith("/*") && !trimmed.startsWith("*")) {
      pending = [];
    }
  }
  return comments;
}

// --- emission -------------------------------------------------------------------

const INDENT = "    ";

/**
 * Evaluates the whole TypeScript source as JavaScript: interface blocks are
 * removed, `export`/type annotations/`as const` are stripped, and the shared
 * base objects (`SKYEYE_COMMON` and friends) come along with the airframes
 * that reference them. Values are computed, not transcribed, so
 * `Math.PI / 2` and spread-based builds land as the exact doubles the
 * TypeScript uses.
 */
function evaluateSource(names) {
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
  const factory = new Function(`${stripped}\nreturn { ${names.join(", ")} };`);
  return factory();
}

function rustNumber(value) {
  // JSON.stringify gives the shortest representation that round-trips, which
  // is exactly what a Rust float literal wants — except that Rust will not
  // infer an integer literal as an f64, so whole numbers get a `.0`. Values
  // that are exactly a common constant are emitted as the constant, which is
  // both clippy-clean and how the TypeScript source writes them.
  if (value === Math.PI) return "std::f64::consts::PI";
  if (value === Math.PI / 2) return "std::f64::consts::FRAC_PI_2";
  const s = JSON.stringify(value);
  if (Number.isInteger(value) && !s.includes("e") && !s.includes("E")) {
    return `${s}.0`;
  }
  return s;
}

function emitField(key, rustName, kind, value, comments, out) {
  for (const comment of comments.get(key) ?? []) {
    out.push(`${INDENT}${comment}`);
  }
  switch (kind) {
    case "str":
      out.push(`${INDENT}${rustName}: ${JSON.stringify(value)},`);
      break;
    case "f64":
      out.push(`${INDENT}${rustName}: ${rustNumber(value)},`);
      break;
    case "usize":
      out.push(`${INDENT}${rustName}: ${value},`);
      break;
    case "opt-f64":
      out.push(`${INDENT}${rustName}: ${value === undefined ? "None" : `Some(${rustNumber(value)})`},`);
      break;
    case "undercarriage":
      out.push(
        `${INDENT}${rustName}: ${
          value === undefined ? "None" : `Some(Undercarriage::${UNDERCARRIAGE_VARIANTS[value]})`
        },`,
      );
      break;
    case "shape":
      out.push(
        `${INDENT}${rustName}: ${
          value === undefined ? "None" : `Some(Shape::${SHAPE_VARIANTS[value]})`
        },`,
      );
      break;
    case "rotor": {
      if (value === undefined) {
        out.push(`${INDENT}rotor: None,`);
        break;
      }
      out.push(`${INDENT}rotor: Some(RotorConfig {`);
      for (const [tsKey, rustKey, kind] of ROTOR_FIELDS) {
        emitField(tsKey, rustKey, kind, value[tsKey], comments, out);
      }
      out.push(`${INDENT}}),`);
      break;
    }
    default:
      throw new Error(`unknown field kind ${kind}`);
  }
}

function emitAirframe(block, value) {
  const comments = fieldComments(block);
  const headline = docHeadline(block.firstLine);

  const out = [];
  if (headline) out.push(`/// ${headline}`);
  out.push(`pub const ${block.name}: AircraftConfig = AircraftConfig {`);
  for (const [tsKey, rustName, kind] of AIRFRAME_FIELDS) {
    emitField(tsKey, rustName, kind, value[tsKey], comments, out);
  }
  out.push("};");
  return out.join("\n");
}

const blocks = findBlocks();
if (blocks.length === 0) throw new Error(`no airframe blocks found in ${SOURCE}`);
const values = evaluateSource(blocks.map((b) => b.name));

const header = `//! The airframes of the hangar, as data.
//!
//! Generated by \`scripts/port-flight-config.mjs\` from the TypeScript table in
//! \`src/sim/flight/config.ts\` — do not edit by hand. Change the TypeScript
//! numbers and regenerate, so the two implementations cannot drift apart
//! while both ship (docs/rust-rewrite.md).

use crate::flight::config::{AircraftConfig, RotorConfig, Shape, Undercarriage};
`;

const body = blocks.map((b) => emitAirframe(b, values[b.name])).join("\n\n");
writeFileSync(TARGET, `${header}\n${body}\n`, "utf8");
console.log(`wrote ${TARGET}: ${blocks.length} airframes`);