// Dumps the TypeScript generator's output for a set of seeds as JSON, so the
// Rust port can be checked against it value for value. Transitional tooling
// for the staged rewrite (docs/rust-rewrite.md); not part of the test suite.
//
// Usage: node scripts/dump-generated-weather.mjs

import { createRequire } from "node:module";
const require = createRequire(import.meta.url);

const { generateWeather } = require("../.test-build/sim/environment/generator.js");

const seeds = [
  ["ALPHA", { latitude: 47 }],
  ["BRAVO", { latitude: 47 }],
  ["SEED-ridge", { situation: "ridge" }],
  ["SEED-warmSector", { situation: "warmSector" }],
  ["SEED-frontal", { situation: "frontal" }],
  ["SEED-unstable", { situation: "unstable" }],
  ["SEED-storms", { situation: "storms" }],
  ["SEED-cold", { situation: "cold" }],
  ["SEED-fog", { situation: "fog" }],
];

const out = seeds.map(([seed, options]) => {
  const state = generateWeather(seed, options);
  return {
    seed,
    preset: state.preset,
    label: state.label,
    visibilityM: state.visibilityM,
    temperatureC: state.temperatureC,
    dewPointC: state.dewPointC,
    pressureHpa: state.pressureHpa,
    thunderstorm: state.thunderstorm,
    precipitation: {
      kind: state.precipitation.kind,
      intensity: state.precipitation.intensity,
      showers: state.precipitation.showers,
    },
    layers: state.layers.map((layer) => ({
      amount: layer.amount,
      type: layer.type,
      baseAgl: layer.baseAgl,
      depth: layer.depth,
    })),
    wind: {
      layers: state.wind.layers.map((layer) => ({
        altitudeAgl: layer.altitudeAgl,
        directionDeg: layer.directionDeg,
        speed: layer.speed,
      })),
      gustiness: state.wind.gustiness,
      variation: state.wind.variation,
    },
  };
});

// One compact object per line, so the Rust dump can be diffed against it
// line for line.
for (const entry of out) {
  console.log(JSON.stringify(entry));
}