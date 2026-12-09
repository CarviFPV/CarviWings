# carviwings-sim-core

The CarviWings simulation core, ported to Rust. It builds natively (for
`cargo test`, and for the Tauri shell to link against later) and to
WebAssembly with a plain C ABI. There is no wasm-bindgen and no generated glue.
`src/sim/rust/simCore.ts` is the whole of the JavaScript side.

```sh
rustup target add wasm32-unknown-unknown   # once
npm run test:rust                          # cargo test, wasm build, parity suite
```

## What is ported

| Rust module | TypeScript original | Parity held by |
| --- | --- | --- |
| `math::scalar`, `math::vec3`, `math::quat` | `sim/math/scalar.ts`, `vec3.ts`, `quat.ts` | the flight scenarios below; they run on these |
| `math::rng` | `sim/math/rng.ts` | 4 seeds × 1000 draws, bit-identical |
| `geo::wgs84`, `geo::enu` | `sim/geo/wgs84.ts`, `enuFrame.ts` | ECEF and geodetic round trips |
| `flight::atmosphere` | `sim/flight/atmosphere.ts` | ISA density from -50 m to 25 km |
| `flight::aero` | the wing half of `sim/flight/physics.ts` | stall, top speed and cruise throttle for every wing at 3 densities |
| `flight::dynamics` | `stepFlightDynamics` for a fixed wing | 13 airframes × 7 scenarios × 10 s at 240 Hz |
| `render::display_budget` | `sim/render/displayBudget.ts` | 8 screens × 4 presets × 3 choices |

The arithmetic runs in the same order as the TypeScript. After ten seconds of
flight at 240 Hz (hands off, a banked pull, an aileron roll, a power-off stall,
a crosswind, a damaged airframe and an uncontrolled wreck, for every fixed wing
in the fleet), the two models are at most **3.6 × 10⁻¹³ m** apart. That is a
few ulps of the libm functions, which the two runtimes do not share.

## What it is for, and what it is not

The port began as an attempt to fix the frame rate on ultrawide screens. The
measurements say that the language the simulation is written in has no effect
on that:

| | per 60 Hz frame |
| --- | --- |
| The whole simulation, 20 enemies (`npm run bench:sim`) | 0.22 ms |
| 21 wings, 4 physics steps each, TypeScript | 0.044 ms |
| The same, Rust/WebAssembly, including the trip across the boundary | 0.052 ms |
| The frame budget | 16.7 ms |

The simulation is about 1 % of a frame, and V8 already compiles the flight model
to code as fast as the WebAssembly build. Moving an aircraft's state into and
out of the module's memory costs more than the faster arithmetic saves. A
3090 Ti struggling on an ultrawide was paying for **pixels and tiles**: four
hardware samples and a full-resolution cloud march over 2.4 to 3.6 times the
pixels of 1080p, plus a world refined as if zoomed in, because the horizontal
field of view was spread over more pixels. That is fixed in the renderer by the
`auto` render resolution (`src/sim/render/displayBudget.ts`, ported here as
`render::display_budget`). See "Render resolution and big screens" in
`docs.md`.

Rendering stays with CesiumJS. No Rust renderer streams Cesium World Terrain,
ion imagery and Google's photorealistic 3D tiles: Cesium's own native runtime,
cesium-native, is C++ and has engine integrations for Unreal, Unity and
Omniverse, but none for a Rust engine. Replacing CesiumJS with a Rust renderer
would lose the world the simulator is flown over and would still run on the
same GPU.

What the port does give the project:

- One simulation that could run in the desktop shell natively, off the
  webview's main thread, once the rest is ported.
- Deterministic, bit-reproducible stepping that does not depend on a JIT.
- A second implementation that every change to the flight model is checked
  against.

## What is not ported yet

These are in TypeScript only. `SimCore.canStep` refuses an aircraft that needs
any of them, so the caller keeps that aircraft on the TypeScript path:

1. `flight/powerplant.ts`: battery, ESC, motor, fuel and engine
   (904 lines)
2. `flight/multirotor.ts`: the rotor equations (596 lines)
3. `flight/ground.ts`, `launch.ts`, `damage.ts`, `flightController.ts`,
   `flightModes.ts`: contact, hand launch, damage and the stabilised modes
4. `terrain/*`, `physics/collisionWorld.ts`: footing, line of sight and
   collisions (Rapier, which is a Rust library, already runs here as WASM)
5. `ai/*`, `mission/*`, `engine/simulation.ts`: about 9,000 lines of
   behaviour
6. `environment/*`, `hud/*`, `audio/*`, `input/*`, `player/*`

The app does not use the WASM build yet. Switching the engine over is only
worth doing once items 1 to 3 are ported, because an engine that steps half its
aircraft in each language spends its time copying state across the boundary.
