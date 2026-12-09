/**
 * The bridge to the Rust simulation core.
 *
 * `crates/sim-core` is the simulation ported to Rust and compiled to
 * WebAssembly with a plain C ABI — no wasm-bindgen, no generated glue. This is
 * the whole of the JavaScript side: it instantiates the module from its bytes,
 * reads the buffer layouts the module carries as text, and moves aircraft in
 * and out of the module's memory as rows of `f64`s.
 *
 * Framework-free like the rest of `src/sim`: it is handed the bytes rather
 * than fetching them, so it runs the same in the browser, in the desktop
 * shell and under Node, where `scripts/rust-parity.mjs` holds it to the
 * TypeScript flight model step for step.
 *
 * Only what has been ported is offered. A multirotor, or a wing flying on a
 * simulated pack or tank, still needs `multirotor.ts` and `powerplant.ts`;
 * `canStep` says so, and the caller keeps those on the TypeScript path.
 */

import type { AircraftConfig } from "../flight/config";
import type { FlightEnvironment } from "../flight/physics";
import type { AircraftState } from "../flight/state";
import { isAirworthy } from "../flight/state";
import type { FlightInput } from "../input/types";

interface SimCoreExports {
  readonly memory: WebAssembly.Memory;
  sc_alloc(len: number): number;
  sc_free(ptr: number, len: number): void;
  sc_config_layout(): number;
  sc_config_layout_len(): number;
  sc_state_layout(): number;
  sc_state_layout_len(): number;
  sc_fw_step_many(
    count: number,
    configs: number,
    states: number,
    inputs: number,
    envs: number,
    dt: number,
    steps: number,
  ): number;
  sc_air_density(altitude: number): number;
  sc_stall_speed(config: number, density: number): number;
  sc_max_level_speed(config: number, density: number): number;
  sc_level_throttle(config: number, speed: number, density: number): number;
  sc_geodetic_to_ecef(lat: number, lon: number, height: number, out: number): void;
  sc_ecef_to_geodetic(x: number, y: number, z: number, out: number): void;
  sc_rng_next(state: number): number;
  sc_display_budget(
    cssWidth: number,
    cssHeight: number,
    presetScale: number,
    msaaSamples: number,
    choice: number,
    out: number,
  ): void;
}

const INPUT_LEN = 4;
const ENV_LEN = 4;
const F64 = 8;

/** A growable run of `f64`s in the module's memory. */
class Buffer {
  ptr = 0;
  capacity = 0;
  private readonly core: SimCoreExports;

  constructor(core: SimCoreExports) {
    this.core = core;
  }

  /** At least `len` f64s, as a view that is valid until the next allocation. */
  view(len: number): Float64Array {
    if (len > this.capacity) {
      if (this.ptr !== 0) this.core.sc_free(this.ptr, this.capacity);
      const capacity = Math.max(len, this.capacity * 2, 16);
      this.ptr = this.core.sc_alloc(capacity);
      this.capacity = capacity;
    }
    // Re-made every time: growing the memory detaches every earlier view.
    return new Float64Array(this.core.memory.buffer, this.ptr, len);
  }
}

function readLayout(core: SimCoreExports, ptr: number, len: number): string[] {
  const bytes = new Uint8Array(core.memory.buffer, ptr, len);
  let text = "";
  for (let i = 0; i < bytes.length; i += 1) text += String.fromCharCode(bytes[i] as number);
  return text.split(",");
}

type Read = (state: AircraftState) => number;
type Write = (state: AircraftState, value: number) => void;

/** How one slot of the state row is read from, and written back to, a state. */
function stateField(name: string): { read: Read; write: Write | null } {
  switch (name) {
    case "airworthy":
      return { read: (s) => (isAirworthy(s.status) ? 1 : 0), write: null };
    case "plantThrustFactor":
      return { read: (s) => (s.powerplant ? s.powerplant.thrustFactor : 1), write: null };
    case "stalled":
      return {
        read: (s) => (s.stalled ? 1 : 0),
        write: (s, v) => {
          s.stalled = v !== 0;
        },
      };
    default:
      break;
  }
  const path = name.split(".");
  const [head, tail] = path as [string, string | undefined];
  if (tail === undefined) {
    const key = head as keyof AircraftState;
    return {
      read: (s) => s[key] as unknown as number,
      write: (s, v) => {
        (s as unknown as Record<string, number>)[key] = v;
      },
    };
  }
  // Damage is the flight model's input, never its output.
  const inputOnly = head === "damage";
  return {
    read: (s) => (s as unknown as Record<string, Record<string, number>>)[head]![tail]!,
    write: inputOnly
      ? null
      : (s, v) => {
          (s as unknown as Record<string, Record<string, number>>)[head]![tail] = v;
        },
  };
}

export interface SimCore {
  /** Field names of a config row, in the module's own order. */
  readonly configLayout: readonly string[];
  /** Field names of a state row, in the module's own order. */
  readonly stateLayout: readonly string[];
  /** Whether this aircraft's equations have been ported yet. */
  canStep(state: AircraftState): boolean;
  /**
   * Advances every aircraft `steps` fixed steps of `dt`, in place. All of them
   * must pass `canStep`. Returns the index of the first that diverged, or -1.
   */
  stepFixedWings(
    states: readonly AircraftState[],
    inputs: readonly FlightInput[],
    environment: FlightEnvironment,
    dt: number,
    steps: number,
  ): number;
  airDensity(altitude: number): number;
  stallSpeed(config: AircraftConfig, density: number): number;
  maxLevelSpeed(config: AircraftConfig, density: number): number;
  levelThrottle(config: AircraftConfig, speed: number, density: number): number;
  geodeticToEcef(lat: number, lon: number, height: number): [number, number, number];
  ecefToGeodetic(x: number, y: number, z: number): [number, number, number];
  /** One mulberry32 draw; returns the value and the advanced state. */
  rngNext(state: number): { value: number; state: number };
  /** `choice` 0 is `auto`. Returns scale, samples, detail factor, pixels. */
  displayBudget(
    cssWidth: number,
    cssHeight: number,
    presetScale: number,
    msaaSamples: number,
    choice: number,
  ): [number, number, number, number];
}

export async function instantiateSimCore(bytes: BufferSource): Promise<SimCore> {
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return bindSimCore(instance.exports as unknown as SimCoreExports);
}

function bindSimCore(core: SimCoreExports): SimCore {
  const configLayout = readLayout(core, core.sc_config_layout(), core.sc_config_layout_len());
  const stateLayout = readLayout(core, core.sc_state_layout(), core.sc_state_layout_len());
  const fields = stateLayout.map(stateField);
  const configLen = configLayout.length;
  const stateLen = stateLayout.length;

  const configs = new Buffer(core);
  const states = new Buffer(core);
  const inputs = new Buffer(core);
  const envs = new Buffer(core);
  const scratch = new Buffer(core);
  const word = core.sc_alloc(1);

  const packConfig = (config: AircraftConfig, into: Float64Array, at: number): void => {
    for (let j = 0; j < configLen; j += 1) {
      const value = (config as unknown as Record<string, number | undefined>)[configLayout[j] as string];
      into[at + j] = typeof value === "number" ? value : 0;
    }
  };

  const configPtr = (config: AircraftConfig): number => {
    packConfig(config, configs.view(configLen), 0);
    return configs.ptr;
  };

  return {
    configLayout,
    stateLayout,

    canStep: (state) => !state.config.rotor && state.powerplant === null,

    stepFixedWings(list, controls, environment, dt, steps) {
      const n = list.length;
      if (n === 0) return -1;
      // Allocate everything before taking any view: an allocation can grow the
      // memory, and growing it detaches every view already taken.
      configs.view(n * configLen);
      states.view(n * stateLen);
      inputs.view(n * INPUT_LEN);
      envs.view(n * ENV_LEN);
      const c = configs.view(n * configLen);
      const s = states.view(n * stateLen);
      const inp = inputs.view(n * INPUT_LEN);
      const e = envs.view(n * ENV_LEN);

      for (let i = 0; i < n; i += 1) {
        const state = list[i] as AircraftState;
        const input = controls[i] as FlightInput;
        packConfig(state.config, c, i * configLen);
        for (let j = 0; j < stateLen; j += 1) {
          s[i * stateLen + j] = (fields[j] as { read: Read }).read(state);
        }
        inp[i * INPUT_LEN] = input.pitch;
        inp[i * INPUT_LEN + 1] = input.roll;
        inp[i * INPUT_LEN + 2] = input.yaw;
        inp[i * INPUT_LEN + 3] = input.throttle;
        e[i * ENV_LEN] = environment.wind.x;
        e[i * ENV_LEN + 1] = environment.wind.y;
        e[i * ENV_LEN + 2] = environment.wind.z;
        e[i * ENV_LEN + 3] = environment.originHeight;
      }

      const bad = core.sc_fw_step_many(n, configs.ptr, states.ptr, inputs.ptr, envs.ptr, dt, steps);

      const out = new Float64Array(core.memory.buffer, states.ptr, n * stateLen);
      for (let i = 0; i < n; i += 1) {
        const state = list[i] as AircraftState;
        for (let j = 0; j < stateLen; j += 1) {
          const write = (fields[j] as { write: Write | null }).write;
          if (write) write(state, out[i * stateLen + j] as number);
        }
      }
      return bad;
    },

    airDensity: (altitude) => core.sc_air_density(altitude),
    stallSpeed: (config, density) => core.sc_stall_speed(configPtr(config), density),
    maxLevelSpeed: (config, density) => core.sc_max_level_speed(configPtr(config), density),
    levelThrottle: (config, speed, density) =>
      core.sc_level_throttle(configPtr(config), speed, density),

    geodeticToEcef(lat, lon, height) {
      scratch.view(3);
      core.sc_geodetic_to_ecef(lat, lon, height, scratch.ptr);
      const v = new Float64Array(core.memory.buffer, scratch.ptr, 3);
      return [v[0] as number, v[1] as number, v[2] as number];
    },

    ecefToGeodetic(x, y, z) {
      scratch.view(3);
      core.sc_ecef_to_geodetic(x, y, z, scratch.ptr);
      const v = new Float64Array(core.memory.buffer, scratch.ptr, 3);
      return [v[0] as number, v[1] as number, v[2] as number];
    },

    rngNext(state) {
      const cell = new Uint32Array(core.memory.buffer, word, 1);
      cell[0] = state >>> 0;
      const value = core.sc_rng_next(word);
      return { value, state: new Uint32Array(core.memory.buffer, word, 1)[0] as number };
    },

    displayBudget(cssWidth, cssHeight, presetScale, msaaSamples, choice) {
      scratch.view(4);
      core.sc_display_budget(cssWidth, cssHeight, presetScale, msaaSamples, choice, scratch.ptr);
      const v = new Float64Array(core.memory.buffer, scratch.ptr, 4);
      return [v[0] as number, v[1] as number, v[2] as number, v[3] as number];
    },
  };
}
