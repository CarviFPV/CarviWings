// Dumps the Rust generator's output for the same seeds as
// `scripts/dump-generated-weather.mjs` does for the TypeScript, in the same
// JSON shape, so the two can be diffed value for value. Transitional tooling
// for the staged rewrite (docs/rust-rewrite.md): while both implementations
// ship, the generator's draw order has to land on the same day in both.
//
// Usage: cargo run --example dump-weather

use carviwings_sim::environment::generator::{generate_weather, GenerateWeatherOptions, Situation};

fn main() {
    let seeds: [(&str, Option<f64>, Option<Situation>); 9] = [
        ("ALPHA", Some(47.0), None),
        ("BRAVO", Some(47.0), None),
        ("SEED-ridge", None, Some(Situation::Ridge)),
        ("SEED-warmSector", None, Some(Situation::WarmSector)),
        ("SEED-frontal", None, Some(Situation::Frontal)),
        ("SEED-unstable", None, Some(Situation::Unstable)),
        ("SEED-storms", None, Some(Situation::Storms)),
        ("SEED-cold", None, Some(Situation::Cold)),
        ("SEED-fog", None, Some(Situation::Fog)),
    ];

    // One compact object per line, in the key order `JSON.stringify` writes
    // them, so the two dumps diff line for line.
    for (seed, latitude, situation) in seeds {
        let state = generate_weather(
            seed,
            &GenerateWeatherOptions {
                latitude,
                situation,
            },
        );
        let layers: Vec<String> = state
            .layers
            .iter()
            .map(|layer| {
                format!(
                    "{{\"amount\":\"{}\",\"type\":\"{}\",\"baseAgl\":{},\"depth\":{}}}",
                    layer.amount.label(),
                    layer.cloud_type.label(),
                    layer.base_agl,
                    layer.depth
                )
            })
            .collect();
        let winds: Vec<String> = state
            .wind
            .layers
            .iter()
            .map(|layer| {
                format!(
                    "{{\"altitudeAgl\":{},\"directionDeg\":{},\"speed\":{}}}",
                    layer.altitude_agl, layer.direction_deg, layer.speed
                )
            })
            .collect();
        println!(
            "{{\"seed\":\"{seed}\",\"preset\":\"{}\",\"label\":\"{}\",\"visibilityM\":{},\"temperatureC\":{},\"dewPointC\":{},\"pressureHpa\":{},\"thunderstorm\":{},\"precipitation\":{{\"kind\":\"{}\",\"intensity\":{},\"showers\":{}}},\"layers\":[{}],\"wind\":{{\"layers\":[{}],\"gustiness\":{},\"variation\":{}}}}}",
            state.preset.label(),
            state.label,
            state.visibility_m,
            state.temperature_c,
            state.dew_point_c,
            state.pressure_hpa,
            state.thunderstorm,
            state.precipitation.kind.label(),
            state.precipitation.intensity,
            state.precipitation.showers,
            layers.join(","),
            winds.join(","),
            state.wind.gustiness,
            state.wind.variation
        );
    }
}
