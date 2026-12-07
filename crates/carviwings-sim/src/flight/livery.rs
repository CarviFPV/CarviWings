//! How an aircraft is painted.
//!
//! Ported from `src/sim/flight/livery.ts`.
//!
//! There are a handful of meshes and a growing hangar of airframes flown on
//! them, so the colour cannot live in the geometry: two pilots with the same
//! wing should be able to tell theirs apart in a festival slot. A livery is
//! therefore part of how an aircraft is set up — stored beside the rates and
//! the hardware, saved into a build, and laid back over the workbench with it.
//!
//! Two colours rather than a paint scheme: the shell, which is most of what
//! is seen, and the accent the marker tape and the winglets carry. Colours
//! are stored as `#rrggbb` because that is what a colour picker hands back
//! and what a person reads a colour as.

use regex::Regex;

/// The two colours an airframe is painted in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Livery {
    /// The shell: the wing above and below, and the pod under it.
    pub shell: String,
    /// The marker tape across the wing roots, and the winglets.
    pub accent: String,
}

impl Livery {
    /// A livery from two `#rrggbb` strings.
    pub fn new(shell: &str, accent: &str) -> Self {
        Self {
            shell: shell.to_string(),
            accent: accent.to_string(),
        }
    }
}

/// The colours the mesh is modelled in: the airframe as photographed — dark
/// grey shell, orange tape.
pub const DEFAULT_LIVERY_SHELL: &str = "#303338";
pub const DEFAULT_LIVERY_ACCENT: &str = "#ff6b0d";

pub fn default_livery() -> Livery {
    Livery::new(DEFAULT_LIVERY_SHELL, DEFAULT_LIVERY_ACCENT)
}

/// A named scheme, offered so a livery is one click rather than two pickers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveryPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub livery: Livery,
}

/// The schemes on offer. Chosen to be told apart from each other at a
/// kilometre and from the interceptor red and transit olive the AI is drawn
/// in — the point of painting an aircraft is knowing which one is yours.
///
/// A function rather than a const array because a `Livery` carries owned
/// strings; built once, handed out forever.
pub fn livery_presets() -> &'static [LiveryPreset] {
    static PRESETS: std::sync::OnceLock<Vec<LiveryPreset>> = std::sync::OnceLock::new();
    PRESETS.get_or_init(|| {
        vec![
            LiveryPreset {
                id: "factory",
                label: "Factory",
                livery: default_livery(),
            },
            LiveryPreset {
                id: "survey",
                label: "Survey",
                livery: Livery::new("#e6e6e1", "#ff6b0d"),
            },
            LiveryPreset {
                id: "night",
                label: "Night",
                livery: Livery::new("#14161a", "#37d3e8"),
            },
            LiveryPreset {
                id: "racer",
                label: "Racer",
                livery: Livery::new("#1b4f9c", "#f2d024"),
            },
            LiveryPreset {
                id: "desert",
                label: "Desert",
                livery: Livery::new("#b79a63", "#3f4a2e"),
            },
            LiveryPreset {
                id: "hi-vis",
                label: "Hi-vis",
                livery: Livery::new("#f25c05", "#f2f2f2"),
            },
            LiveryPreset {
                id: "forest",
                label: "Forest",
                livery: Livery::new("#2d4432", "#9fd14f"),
            },
            LiveryPreset {
                id: "carbon",
                label: "Carbon",
                livery: Livery::new("#242629", "#8f9399"),
            },
        ]
    })
}

/// A colour as it will actually be stored, or [`None`] when it is not one.
///
/// Three-digit hex is accepted because a person typing one means it;
/// anything else — a colour name, an `rgb()`, a truncated paste — is not a
/// colour this can hand to the renderer and is refused rather than guessed
/// at.
pub fn normalise_color(raw: &str) -> Option<String> {
    static HEX_COLOUR: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let regex = HEX_COLOUR.get_or_init(|| {
        Regex::new(r"(?i)^#?([0-9a-f]{3}|[0-9a-f]{6})$").expect("hex colour regex compiles")
    });
    let digits = regex
        .captures(raw.trim())?
        .get(1)?
        .as_str()
        .to_ascii_lowercase();
    if digits.len() == 3 {
        Some(format!(
            "#{}{}{}{}{}{}",
            &digits[0..1],
            &digits[0..1],
            &digits[1..2],
            &digits[1..2],
            &digits[2..3],
            &digits[2..3]
        ))
    } else {
        Some(format!("#{digits}"))
    }
}

/// A stored colour in the 0..1 triple the renderer draws with.
pub fn rgb_of(color: &str) -> [f64; 3] {
    let hex = normalise_color(color).unwrap_or_else(|| DEFAULT_LIVERY_SHELL.to_string());
    let value = u32::from_str_radix(&hex[1..], 16).unwrap_or(0);
    [
        ((value >> 16) & 0xff) as f64 / 255.0,
        ((value >> 8) & 0xff) as f64 / 255.0,
        (value & 0xff) as f64 / 255.0,
    ]
}

/// The inverse: a 0..1 triple written the way a colour picker reads it.
pub fn hex_of(rgb: [f64; 3]) -> String {
    let channel = |value: f64| {
        let byte = (value.clamp(0.0, 1.0) * 255.0).round() as u32;
        format!("{byte:02x}")
    };
    format!("#{}{}{}", channel(rgb[0]), channel(rgb[1]), channel(rgb[2]))
}

/// True when two liveries would paint the same aircraft.
pub fn same_livery(a: &Livery, b: &Livery) -> bool {
    a.shell == b.shell && a.accent == b.accent
}

/// Repairs a livery loaded from storage.
///
/// A colour that cannot be read falls back to the one the airframe is
/// delivered in rather than to black: a stored value nobody can parse is a
/// setting that was never made, and an aircraft nobody can see is worse than
/// an unpainted one.
pub fn normalise_livery(shell: Option<&str>, accent: Option<&str>, fallback: &Livery) -> Livery {
    Livery {
        shell: shell
            .and_then(normalise_color)
            .unwrap_or_else(|| fallback.shell.clone()),
        accent: accent
            .and_then(normalise_color)
            .unwrap_or_else(|| fallback.accent.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_digit_hex_is_what_a_person_meant() {
        assert_eq!(normalise_color("#f0a").unwrap(), "#ff00aa");
        assert_eq!(
            normalise_color("F0A").unwrap(),
            "#ff00aa",
            "no hash, any case"
        );
        assert_eq!(normalise_color("#303338").unwrap(), "#303338");
        assert_eq!(normalise_color("red"), None);
        assert_eq!(normalise_color("rgb(1,2,3)"), None);
        assert_eq!(
            normalise_color("#12345"),
            None,
            "truncated pastes are refused"
        );
        assert_eq!(normalise_color("#1234567"), None);
    }

    #[test]
    fn colours_round_trip_through_the_renderer_format() {
        let rgb = rgb_of("#ff6b0d");
        assert!((rgb[0] - 1.0).abs() < 1e-12);
        assert!((rgb[1] - 0x6b as f64 / 255.0).abs() < 1e-12);
        assert_eq!(hex_of(rgb), "#ff6b0d");
        // Out-of-range channels clamp rather than wrap.
        assert_eq!(hex_of([2.0, -1.0, 0.5]), "#ff0080");
        // An unreadable colour falls back to the delivered shell.
        assert_eq!(rgb_of("not a colour"), rgb_of(DEFAULT_LIVERY_SHELL));
    }

    #[test]
    fn stored_liveries_are_repaired_not_blacked_out() {
        let repaired = normalise_livery(Some("midnight blue"), Some("#123456"), &default_livery());
        assert_eq!(
            repaired.shell, DEFAULT_LIVERY_SHELL,
            "unreadable falls back"
        );
        assert_eq!(repaired.accent, "#123456", "readable is kept");
        // "#bad" is a perfectly good three-digit hex — it is expanded, not refused.
        assert_eq!(
            normalise_livery(Some("#bad"), None, &default_livery()).shell,
            "#bbaadd"
        );
        assert!(same_livery(&default_livery(), &default_livery()));
        assert!(!same_livery(
            &livery_presets()[1].livery,
            &livery_presets()[2].livery
        ));
    }
}
