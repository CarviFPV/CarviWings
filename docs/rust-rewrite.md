# The Rust rewrite

CarviWings is being ported from TypeScript to Rust in stages, on the `rust`
branch. This document is the plan, the module map, and the rules the port
follows. When a phase lands, its row in the module map flips to *ported*.

## Why

The simulation currently runs inside a browser (and a WebView2 shell around
it). On ultrawide displays the frame budget is dominated by the renderer —
CesiumJS schedules and draws every tile from JavaScript — and by the React
HUD re-rendering on top of it. The flight model itself is cheap; the
presentation layer is not.

The staged plan attacks this in the order that pays off:

1. **Phase 1 — foundation.** A Rust workspace with the deterministic core:
   maths, geodesy, RNG. Everything later phases build on, tested against the
   same golden values as the TypeScript suite. *(landed)*
2. **Phase 2 — flight.** The flight models, physics, powerplants, damage,
   ground handling and launch, plus the input *types* (not the device
   polling). This is the bulk of the simulation and the bulk of the
   per-frame CPU work that is ours rather than Cesium's.
3. **Phase 3 — world.** Terrain probing, environment (weather, wind, solar,
   sky), the engine/world loop, and AI. The Rapier collision world becomes
   the [`rapier`](https://rapier.rs) Rust crate natively instead of WASM.
4. **Phase 4 — app logic.** Missions, HUD data, audio model, player roster,
   render-mesh data.
5. **Phase 5 — shell.** The Tauri desktop app drives the Rust simulation
   directly over IPC; the browser-only pieces (Cesium view, device input,
   WebAudio) stay in a thin application layer until they are replaced too.
6. **Phase 6 — renderer.** Replacing CesiumJS with a native renderer is the
   step that actually removes the ultrawide bottleneck. It is last on
   purpose: everything beneath it has to be solid first.

Until phase 5 the TypeScript application keeps working from the same
checkout — the workspace is additive, and `npm run dev` / `npm run build`
are untouched.

## Commands

```sh
cargo fmt --all            # format
cargo clippy --workspace --all-targets -- -D warnings   # lint, warnings are errors
cargo test --workspace     # the simulation test suite
```

`.github/workflows/rust.yml` runs all three on every push to `rust` and on
every pull request, on both Ubuntu and Windows. A change to the simulation
core is not complete until those pass — the same rule `CLAUDE.md` already
applies to `src/sim`.

## Rules of the port

* **64-bit floats everywhere** (`glam::DVec3` / `glam::DQuat`). The
  JavaScript original is doubles end to end; the TypeScript tests assert
  tolerances down to 1e-12, and those assertions are kept verbatim.
* **Determinism first.** Gameplay randomness comes only from
  `math::rng::Rng` (mulberry32 over FNV-1a-hashed seeds), bit-identical to
  the TypeScript original — there is a test that pins the exact values the
  Node implementation produces for a known seed. Fixed 240 Hz stepping and
  seeded mission generation carry over the same way.
* **Tests come with the code.** Every ported module carries the TypeScript
  test file's cases as Rust unit tests. The TS suite (`src/sim/__tests__`)
  is the golden reference; a port that does not pass the equivalent tests is
  not a port.
* **Doc comments explain *why*, like the originals.** The TypeScript code
  documents conventions (body axes, sign flips, frame choices) at length;
  the Rust keeps those explanations.
* **Browser-only things stay out.** Device polling, tile fetching, WebAudio
  and Cesium live in the application layer; the simulation consumes injected
  functions and plain data.

## Module map

Status per `src/sim` directory. "Ported" means the module exists under
`crates/carviwings-sim/src` with its tests passing.

| TS module | Lines | Rust | Status |
| --- | --- | --- | --- |
| `math/` | 516 | `math/` (scalar, vec3, quat, rng) | **ported** |
| `geo/` | 620 + placePicker | `geo/` (wgs84, enu_frame, locations, place_picker) | **ported** |
| `input/` (types) | 20 | `input/` (FlightInput) | **ported** (device polling stays host-side) |
| `flight/` | ~9 000 | `flight/` (atmosphere, config + generated airframe data, state, damage, powerplant, multirotor, physics, rates, flight_modes, flight_controller, ground, launch, livery, telemetry, uav + generated hangar catalogue, builds) | **ported** |
| `ai/autopilot` | ~480 | `ai/` (autopilot: fly-to cascade for wings and rotors) | **ported** — the AI's hands, and what RTH flies on |
| `terrain/` (types) | 39 | `terrain/` (TerrainSampler contract, line_of_sight) | **ported** as the interface + the shared sight line; the field itself is phase 3 |
| — | — | `time/` (UTC instants, proleptic Gregorian calendar) | **new** — the JS `Date` the environment runs on, as a number |
| `environment/` | 3 817 | `environment/` (clock, solar, types, sky, weather, wind, visibility, precipitation, sky_profile, generator) | **mostly ported**; METAR, lightning and the video link remain |
| `config/` | 119 | — | phase 4 (ion token is browser-side) |
| `physics/` | 142 | — | phase 3 (Rapier WASM → the native `rapier` crate) |
| `terrain/` rest | ~1 040 | — | phase 3 (field, cache, settling) |
| `engine/` | 1 148 | — | phase 3 |
| `ai/` rest | ~3 700 | — | phase 3 (perception, patrol, enemy controller, terrain avoidance, racers, formations) |
| `mission/` | 3 899 | — | phase 4 |
| `hud/` | 1 126 | — | phase 4 |
| `audio/` | 750 | — | phase 4 (WebAudio graph stays host-side) |
| `player/` | 702 | — | phase 4 |
| `render/` | 8 274 | — | phase 4 (mesh data; software rasteriser) |

Not portable by design: `input/keyboard.ts`, `input/gamepad.ts`,
`input/flightControls.ts` (device I/O) and the Rapier WASM collision world
(replaced by the native `rapier` crate in phase 3). Everything else in
`src/sim` is already framework-agnostic.

### Generated data

The airframe table in `flight/config_data.rs` is **generated**, not
transcribed: `node scripts/port-flight-config.mjs` evaluates the TypeScript
constants in `src/sim/flight/config.ts` and emits the Rust consts, carrying
field comments over. The hangar catalogue in `flight/uav_data.rs` is generated
the same way — `node scripts/port-flight-uav.mjs` evaluates the motors, packs,
engines, tanks, rates and paints in `src/sim/flight/uav.ts` and references the
airframe consts rather than copying them. While both implementations ship, the
TypeScript tables stay the source of truth — retune there, regenerate, and the
two cannot drift apart.

### Parity tooling

Where a ported module draws from the seeded RNG, its output has to be
bit-identical to the TypeScript original, so a mission reproduces under both
while they ship. `scripts/dump-generated-weather.mjs` runs the TypeScript
generator (from the compiled `.test-build`) over a set of seeds and prints one
compact JSON object per line; `cargo run --example dump-weather` prints the
Rust generator's output in the same shape. The two diff line for line, and the
key values are pinned as bit-identical assertions in the Rust tests
(`parity_with_the_typescript_original`).

## Conventions carried over

* World frame: local **ENU**, right-handed — X = East, Y = North, Z = Up.
* Body frame: right-handed — X = forward, Y = left, Z = up; X × Y = Z.
* Attitude quaternions rotate body → world; `+X` roll-right, `+Y`
  pitch-down, `+Z` yaw-left (see `math::quat`).
* SI units; radians inside physics, degrees at the pilot-facing edges.
* Heading: 0° = North, increasing clockwise (compass).
* Fixed physics timestep 1/240 s with remainder carry; frame clamp 0.25 s.
* Gravity 9.80665 m/s²; ISA sea-level density 1.225 kg/m³.