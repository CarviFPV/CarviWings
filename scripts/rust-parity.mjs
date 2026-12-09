/**
 * Holds the Rust simulation core to the TypeScript one.
 *
 * Every fixed-wing airframe in the fleet is flown through the same scenarios
 * twice — once by `stepFlightDynamics` in TypeScript, once by the WebAssembly
 * build of `crates/sim-core` through `src/sim/rust/simCore.ts` — and the two
 * flights are compared state for state. Then the smaller ports (atmosphere,
 * geodesy, the mission RNG, the display budget) are compared value for value,
 * and the two flight models are timed against each other.
 *
 * Run by `npm run test:rust`, after the TypeScript has been compiled to
 * `.test-build` and the crate to `wasm32-unknown-unknown`.
 */

import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { performance } from "node:perf_hooks";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const built = (p) => require(path.join(root, ".test-build", "sim", p));

const { instantiateSimCore } = built("rust/simCore.js");
const configModule = built("flight/config.js");
const { stepFlightDynamics, PHYSICS_TIMESTEP, stallSpeed, maxLevelSpeed, levelThrottle } =
  built("flight/physics.js");
const { createAircraftState, AIRCRAFT_ROLE, FLIGHT_STATUS } = built("flight/state.js");
const { airDensity } = built("flight/atmosphere.js");
const { geodeticToEcef, ecefToGeodetic } = built("geo/wgs84.js");
const { createRng } = built("math/rng.js");
const { displayBudget, RENDER_SCALE_AUTO } = built("render/displayBudget.js");

const wasmPath = path.join(
  root,
  "crates/sim-core/target/wasm32-unknown-unknown/release/sim_core.wasm",
);
const core = await instantiateSimCore(await readFile(wasmPath));

let failures = 0;
let checks = 0;
function check(ok, label) {
  checks += 1;
  if (!ok) {
    failures += 1;
    console.log(`  FAIL  ${label}`);
  }
}

/* --------------------------------------------------------------- flight -- */

const wings = Object.entries(configModule).filter(
  ([, value]) =>
    value && typeof value === "object" && typeof value.wingArea === "number" && !value.rotor,
);

const scenarios = [
  { name: "hands off", input: { pitch: 0, roll: 0, yaw: 0, throttle: 0.6 } },
  { name: "banked pull", input: { pitch: 0.35, roll: 0.3, yaw: 0, throttle: 0.8 } },
  { name: "aileron roll", input: { pitch: 0, roll: 1, yaw: 0.2, throttle: 1 } },
  { name: "power-off stall", input: { pitch: 1, roll: 0, yaw: 0, throttle: 0 } },
  { name: "crosswind", input: { pitch: 0.05, roll: -0.1, yaw: 0.1, throttle: 0.7 }, wind: { x: 7, y: -3, z: 0.5 } },
  {
    name: "damaged",
    input: { pitch: 0.1, roll: 0, yaw: 0, throttle: 0.9 },
    damage: { liftFactor: 0.6, dragFactor: 1.4, rollAuthority: 0.5, rollBias: 0.02, yawBias: -0.01 },
  },
  { name: "wreck", input: { pitch: 1, roll: 1, yaw: 1, throttle: 1 }, status: "Disabled" },
];

const SECONDS = 10;
const STEPS = Math.round(SECONDS / PHYSICS_TIMESTEP);
const POSITION_TOLERANCE = 1e-6; // metres after ten seconds of flight
const ATTITUDE_TOLERANCE = 1e-9;

function spawn(config, scenario) {
  const state = createAircraftState({
    id: "parity",
    role: AIRCRAFT_ROLE.Player,
    config,
    position: { x: 0, y: 0, z: 600 },
    headingDeg: 37,
    pitchDeg: 2,
    rollDeg: -5,
    airspeed: Math.max(stallSpeed(config) * 1.5, 12),
    throttle: scenario.input.throttle,
  });
  if (scenario.damage) Object.assign(state.damage, scenario.damage);
  if (scenario.status) state.status = FLIGHT_STATUS[scenario.status];
  return state;
}

let worstPosition = 0;
let worstLabel = "";
for (const [name, config] of wings) {
  for (const scenario of scenarios) {
    const env = { wind: scenario.wind ?? { x: 0, y: 0, z: 0 }, originHeight: 450 };
    const ts = spawn(config, scenario);
    const rs = spawn(config, scenario);
    let tsThrew = false;
    try {
      for (let i = 0; i < STEPS; i += 1) stepFlightDynamics(ts, scenario.input, env, PHYSICS_TIMESTEP);
    } catch {
      tsThrew = true;
    }
    const bad = core.stepFixedWings([rs], [scenario.input], env, PHYSICS_TIMESTEP, STEPS);
    const label = `${name} / ${scenario.name}`;
    check(tsThrew === (bad >= 0), `${label}: both diverge or neither does`);
    if (tsThrew) continue;

    const dp = Math.hypot(ts.position.x - rs.position.x, ts.position.y - rs.position.y, ts.position.z - rs.position.z);
    const dv = Math.hypot(ts.velocity.x - rs.velocity.x, ts.velocity.y - rs.velocity.y, ts.velocity.z - rs.velocity.z);
    const dq = Math.max(
      Math.abs(ts.orientation.x - rs.orientation.x),
      Math.abs(ts.orientation.y - rs.orientation.y),
      Math.abs(ts.orientation.z - rs.orientation.z),
      Math.abs(ts.orientation.w - rs.orientation.w),
    );
    if (dp > worstPosition) {
      worstPosition = dp;
      worstLabel = label;
    }
    check(dp <= POSITION_TOLERANCE, `${label}: position within ${POSITION_TOLERANCE} m (off by ${dp.toExponential(2)})`);
    check(dv <= POSITION_TOLERANCE, `${label}: velocity agrees (off by ${dv.toExponential(2)})`);
    check(dq <= ATTITUDE_TOLERANCE, `${label}: attitude agrees (off by ${dq.toExponential(2)})`);
    check(ts.stalled === rs.stalled, `${label}: stall flag agrees`);
    check(Math.abs(ts.throttle - rs.throttle) < 1e-12, `${label}: throttle agrees`);
    check(Math.abs(ts.elevonLeft - rs.elevonLeft) < 1e-12 && Math.abs(ts.elevonRight - rs.elevonRight) < 1e-12, `${label}: surfaces agree`);
    check(Math.abs(ts.propAngle - rs.propAngle) < 1e-9, `${label}: propeller agrees`);
  }

  for (const density of [1.225, 1.0, 0.8]) {
    const close = (a, b) => Math.abs(a - b) <= 1e-9 * Math.max(1, Math.abs(a));
    check(close(stallSpeed(config, density), core.stallSpeed(config, density)), `${name}: stall speed at ${density}`);
    check(close(maxLevelSpeed(config, density), core.maxLevelSpeed(config, density)), `${name}: top speed at ${density}`);
    const cruise = maxLevelSpeed(config, density) * 0.85;
    check(close(levelThrottle(config, cruise, density), core.levelThrottle(config, cruise, density)), `${name}: cruise throttle at ${density}`);
  }
}
console.log(`flight: ${wings.length} airframes x ${scenarios.length} scenarios x ${SECONDS} s; worst position gap ${worstPosition.toExponential(2)} m (${worstLabel})`);

/* ------------------------------------------------------- smaller ports -- */

for (const altitude of [-50, 0, 450, 2500, 8848, 19999, 25000]) {
  check(Math.abs(airDensity(altitude) - core.airDensity(altitude)) < 1e-15, `air density at ${altitude} m`);
}

for (const [lat, lon, h] of [[46.55, 7.98, 2100], [-33.86, 151.21, 30], [89.999, -45, 1000], [0, 180, -20]]) {
  const t = geodeticToEcef(lat, lon, h);
  const [x, y, z] = core.geodeticToEcef(lat, lon, h);
  check(Math.abs(t.x - x) + Math.abs(t.y - y) + Math.abs(t.z - z) < 1e-6, `ECEF of ${lat}, ${lon}`);
  const g = ecefToGeodetic(t);
  const [la, lo, he] = core.ecefToGeodetic(t.x, t.y, t.z);
  check(Math.abs(g.latitude - la) < 1e-12 && Math.abs(g.longitude - lo) < 1e-12 && Math.abs(g.height - he) < 1e-6, `geodetic of ${lat}, ${lon}`);
}

for (const seed of [1, 42, 0xdeadbeef, 2026]) {
  const rng = createRng(seed);
  let state = seed >>> 0 || 1;
  let same = true;
  for (let i = 0; i < 1000; i += 1) {
    const next = core.rngNext(state);
    state = next.state;
    if (next.value !== rng.next()) same = false;
  }
  check(same, `mission RNG seeded ${seed} draws the same thousand numbers`);
}

for (const [w, h] of [[1920, 1080], [2560, 1440], [3440, 1440], [3840, 1600], [5120, 1440], [3840, 2160], [7680, 2160], [1440, 3440]]) {
  for (const [scale, samples] of [[1, 4], [1, 2], [0.75, 1], [0.5, 1]]) {
    for (const choice of [RENDER_SCALE_AUTO, 1, 0.75]) {
      const t = displayBudget({ cssWidth: w, cssHeight: h, presetScale: scale, msaaSamples: samples, choice });
      const r = core.displayBudget(w, h, scale, samples, choice === RENDER_SCALE_AUTO ? 0 : choice);
      check(
        t.resolutionScale === r[0] && t.msaaSamples === r[1] && t.detailFactor === r[2] && t.renderedPixels === r[3],
        `display budget ${w}x${h} preset ${scale}/${samples} ${choice}`,
      );
    }
  }
}

/* ------------------------------------------------------------ benchmark -- */

const FLEET = 21; // the player and twenty enemies, as `bench:sim` flies them
const FRAMES = 600;
const STEPS_PER_FRAME = 4; // 240 Hz physics under a 60 Hz frame
const fleet = () =>
  Array.from({ length: FLEET }, (_, i) =>
    spawn(configModule.PLAYER_WING, { input: { throttle: 0.7 } }),
  ).map((s, i) => {
    s.position.x = i * 120;
    return s;
  });
const controls = Array.from({ length: FLEET }, (_, i) => ({ pitch: 0.05, roll: Math.sin(i) * 0.3, yaw: 0, throttle: 0.7 }));
const calm = { wind: { x: 2, y: 1, z: 0 }, originHeight: 450 };

const time = (fn) => {
  fn(); // warm up
  const start = performance.now();
  fn();
  return (performance.now() - start) / FRAMES;
};
const tsFleet = fleet();
const tsMs = time(() => {
  for (let f = 0; f < FRAMES; f += 1)
    for (let a = 0; a < FLEET; a += 1)
      for (let s = 0; s < STEPS_PER_FRAME; s += 1) stepFlightDynamics(tsFleet[a], controls[a], calm, PHYSICS_TIMESTEP);
});
const rsFleet = fleet();
const rsMs = time(() => {
  for (let f = 0; f < FRAMES; f += 1) core.stepFixedWings(rsFleet, controls, calm, PHYSICS_TIMESTEP, STEPS_PER_FRAME);
});
console.log(
  `bench: ${FLEET} wings, ${STEPS_PER_FRAME} physics steps a frame — TypeScript ${tsMs.toFixed(4)} ms/frame, Rust/WASM ${rsMs.toFixed(4)} ms/frame (frame budget 16.7 ms)`,
);

console.log(`\n${checks - failures}/${checks} parity checks passed`);
if (failures > 0) process.exit(1);
