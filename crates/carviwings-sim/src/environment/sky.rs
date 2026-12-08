//! Cloud layers, in the vocabulary a pilot already has.
//!
//! Ported from `src/sim/environment/sky.ts`.
//!
//! A sky is not one number. Real weather comes in decks — a scattered cumulus
//! base with a broken sheet above it, a towering cell sitting in an otherwise
//! quiet afternoon — and the terminology for describing that is already
//! standardised in the aerodrome report: an *amount* in oktas (`FEW`, `SCT`,
//! `BKN`, `OVC`), a *base* in hundreds of feet, and, where it matters to an
//! aircraft, a *genus* (`CB`, `TCU`).
//!
//! That is what this module models. Everything downstream — the raymarched
//! volume, the billboard field, the visibility model, the precipitation and the
//! lightning — reads layers from here rather than a single cloud base, so all
//! of them agree about where the cloud actually is.
//!
//! Heights are metres above the mission origin's ground, because that is the
//! frame the simulation and both cloud renderers work in. METAR quotes feet
//! above aerodrome level; the conversion lives in the METAR module and nowhere
//! else.
//!
//! A base is allowed to be *negative*. The launch point is not the bottom of
//! the world: fly from a ridge and the deck reported by the aerodrome down in
//! the valley is genuinely below you, and a sea of cloud seen from above is one
//! of the things a mountain launch is for.

use crate::math::scalar::{clamp, js_round};

/// How much of the sky a layer covers, in the reported oktas bands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloudAmount {
    Few,
    Scattered,
    Broken,
    Overcast,
}

impl CloudAmount {
    /// Every amount, driest first — the order the editor lists them in, and
    /// the order the info table below is kept in.
    pub const ALL: [CloudAmount; 4] = [
        CloudAmount::Few,
        CloudAmount::Scattered,
        CloudAmount::Broken,
        CloudAmount::Overcast,
    ];

    /// The label a report carries.
    pub const fn label(self) -> &'static str {
        match self {
            CloudAmount::Few => "FEW",
            CloudAmount::Scattered => "SCT",
            CloudAmount::Broken => "BKN",
            CloudAmount::Overcast => "OVC",
        }
    }

    /// The amount a stored label names, or [`None`] for anything else.
    pub fn from_label(label: &str) -> Option<Self> {
        CloudAmount::ALL
            .into_iter()
            .find(|amount| amount.label().eq_ignore_ascii_case(label))
    }

    /// What the band means: oktas and the fraction of sky it fills.
    pub fn info(self) -> &'static CloudAmountInfo {
        &CLOUD_AMOUNT_INFO[self as usize]
    }
}

/// What an oktas band is worth.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudAmountInfo {
    pub id: CloudAmount,
    pub label: &'static str,
    /// Oktas the band spans, as reported.
    pub oktas: (u32, u32),
    /// Fraction of the sky the layer fills, taken at the middle of the band.
    pub coverage: f64,
}

/// In [`CloudAmount::ALL`] order, so the discriminant indexes it.
pub const CLOUD_AMOUNT_INFO: [CloudAmountInfo; 4] = [
    CloudAmountInfo {
        id: CloudAmount::Few,
        label: "Few",
        oktas: (1, 2),
        coverage: 0.19,
    },
    CloudAmountInfo {
        id: CloudAmount::Scattered,
        label: "Scattered",
        oktas: (3, 4),
        coverage: 0.44,
    },
    CloudAmountInfo {
        id: CloudAmount::Broken,
        label: "Broken",
        oktas: (5, 7),
        coverage: 0.75,
    },
    CloudAmountInfo {
        id: CloudAmount::Overcast,
        label: "Overcast",
        oktas: (8, 8),
        coverage: 1.0,
    },
];
/// The genus of a layer. `CB` and `TCU` are the two a report actually names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloudType {
    Cumulus,
    Stratocumulus,
    Stratus,
    Towering,
    Cumulonimbus,
    Nimbostratus,
    Altostratus,
    Cirrus,
}

impl CloudType {
    /// Every genus, lowest-flying first — the order the editor lists them in.
    pub const EDITOR_ORDER: [CloudType; 8] = [
        CloudType::Stratus,
        CloudType::Stratocumulus,
        CloudType::Cumulus,
        CloudType::Towering,
        CloudType::Cumulonimbus,
        CloudType::Nimbostratus,
        CloudType::Altostratus,
        CloudType::Cirrus,
    ];

    /// The label a report carries.
    pub const fn label(self) -> &'static str {
        match self {
            CloudType::Cumulus => "CU",
            CloudType::Stratocumulus => "SC",
            CloudType::Stratus => "ST",
            CloudType::Towering => "TCU",
            CloudType::Cumulonimbus => "CB",
            CloudType::Nimbostratus => "NS",
            CloudType::Altostratus => "AS",
            CloudType::Cirrus => "CI",
        }
    }

    /// The genus a stored label names, or [`None`] for anything else.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|cloud_type| cloud_type.label().eq_ignore_ascii_case(label))
    }

    /// Every genus, in discriminant order — the order the info table is kept in.
    pub const ALL: [CloudType; 8] = [
        CloudType::Cumulus,
        CloudType::Stratocumulus,
        CloudType::Stratus,
        CloudType::Towering,
        CloudType::Cumulonimbus,
        CloudType::Nimbostratus,
        CloudType::Altostratus,
        CloudType::Cirrus,
    ];

    /// What the genus is: depth, base, how solid and how much it piles, and
    /// what it rains.
    pub fn info(self) -> &'static CloudTypeInfo {
        &CLOUD_TYPE_INFO[self as usize]
    }
}

/// What a genus is, in the numbers the renderers and the weather model read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudTypeInfo {
    pub id: CloudType,
    pub label: &'static str,
    pub description: &'static str,
    /// Vertical extent a layer of this genus is given when nothing says
    /// otherwise.
    pub default_depth: f64,
    /// Typical base above ground, metres; used when a layer is added blind.
    pub typical_base: f64,
    /// How solid the cloud is, 0..1.
    ///
    /// Drives the march's extinction and how much of a sight line the layer
    /// eats. Cirrus is ice and you can see the sun through it; nimbostratus is
    /// not.
    pub density: f64,
    /// How much the layer piles upward rather than spreading flat, 0..1.
    pub convection: f64,
    /// True for the one genus that makes lightning.
    pub thunder: bool,
    /// How hard it rains out of a layer of this genus at full coverage, 0..1.
    /// Zero means this cloud does not precipitate at all.
    pub precipitation: f64,
    /// True when what falls out of it comes in showers rather than steadily.
    pub showery: bool,
}

/// In [`CloudType::ALL`] order, so the discriminant indexes it.
pub const CLOUD_TYPE_INFO: [CloudTypeInfo; 8] = [
    CloudTypeInfo {
        id: CloudType::Cumulus,
        label: "Cumulus",
        description: "Fair-weather lumps with flat bases and blue sky between them.",
        default_depth: 700.0,
        typical_base: 1200.0,
        density: 0.82,
        convection: 0.75,
        thunder: false,
        precipitation: 0.0,
        showery: true,
    },
    CloudTypeInfo {
        id: CloudType::Stratocumulus,
        label: "Stratocumulus",
        description: "A lumpy sheet. The usual low deck over a cool, damp airmass.",
        default_depth: 600.0,
        typical_base: 900.0,
        density: 0.88,
        convection: 0.3,
        thunder: false,
        precipitation: 0.15,
        showery: false,
    },
    CloudTypeInfo {
        id: CloudType::Stratus,
        label: "Stratus",
        description: "Featureless grey, low enough to sit on the hills.",
        default_depth: 300.0,
        typical_base: 250.0,
        density: 0.9,
        convection: 0.05,
        thunder: false,
        precipitation: 0.2,
        showery: false,
    },
    CloudTypeInfo {
        id: CloudType::Towering,
        label: "Towering cumulus",
        description: "Cumulus growing hard. Showers under it and a rough ride in it.",
        default_depth: 3000.0,
        typical_base: 1100.0,
        density: 0.95,
        convection: 1.0,
        thunder: false,
        precipitation: 0.55,
        showery: true,
    },
    CloudTypeInfo {
        id: CloudType::Cumulonimbus,
        label: "Cumulonimbus",
        description: "A thunderstorm cell: heavy showers, violent air, lightning.",
        default_depth: 8000.0,
        typical_base: 1000.0,
        density: 1.0,
        convection: 1.0,
        thunder: true,
        precipitation: 0.95,
        showery: true,
    },
    CloudTypeInfo {
        id: CloudType::Nimbostratus,
        label: "Nimbostratus",
        description: "The rain deck. Thick, dark and steady, with no gaps in it.",
        default_depth: 3500.0,
        typical_base: 600.0,
        density: 1.0,
        convection: 0.1,
        thunder: false,
        precipitation: 0.8,
        showery: false,
    },
    CloudTypeInfo {
        id: CloudType::Altostratus,
        label: "Altostratus",
        description: "A mid-level sheet the sun shows through as a bright patch.",
        default_depth: 1500.0,
        typical_base: 3500.0,
        density: 0.62,
        convection: 0.1,
        thunder: false,
        precipitation: 0.1,
        showery: false,
    },
    CloudTypeInfo {
        id: CloudType::Cirrus,
        label: "Cirrus",
        description: "Ice, far above everything. You fly through it and barely notice.",
        default_depth: 900.0,
        typical_base: 8000.0,
        density: 0.28,
        convection: 0.0,
        thunder: false,
        precipitation: 0.0,
        showery: false,
    },
];
/// One cloud deck.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloudLayer {
    pub amount: CloudAmount,
    pub cloud_type: CloudType,
    /// Base above the mission origin's ground, metres. May be negative: a deck
    /// seen from above a mountain launch is genuinely below the pilot.
    pub base_agl: f64,
    /// Vertical extent, metres.
    pub depth: f64,
}

/// How many decks a sky may have.
///
/// Three is the number a routine METAR carries, and it is also what the cloud
/// march can afford: every extra deck is another density evaluation at every
/// step of every ray.
pub const MAX_CLOUD_LAYERS: usize = 3;

/// Bounds a layer's base and depth are held to, metres.
///
/// The floor is below the launch point, not at it. Clamping every base to just
/// above the pilot is what made a report from a valley aerodrome put its cloud
/// on top of a mountain start — the deck the pilot was supposed to be looking
/// down on ended up as fog around the wing.
pub const MIN_CLOUD_BASE: f64 = -4000.0;
pub const MAX_CLOUD_BASE: f64 = 12000.0;
pub const MIN_CLOUD_DEPTH: f64 = 60.0;
pub const MAX_CLOUD_DEPTH: f64 = 10000.0;

/// A layer of this genus, at a sensible base, ready to be edited.
pub fn default_layer(cloud_type: CloudType) -> CloudLayer {
    let info = cloud_type.info();
    CloudLayer {
        amount: CloudAmount::Scattered,
        cloud_type,
        base_agl: info.typical_base,
        depth: info.default_depth,
    }
}

/// One layer, with its numbers held to what the renderers can draw.
pub fn clamp_layer(layer: CloudLayer) -> CloudLayer {
    CloudLayer {
        base_agl: clamp(layer.base_agl, MIN_CLOUD_BASE, MAX_CLOUD_BASE),
        depth: clamp(layer.depth, MIN_CLOUD_DEPTH, MAX_CLOUD_DEPTH),
        ..layer
    }
}

/// The layers a sky is actually flown with: clamped, lowest first, and no more
/// of them than the renderers will draw.
///
/// Layers past the limit are dropped from the top down, which is the same
/// choice an observer makes — the deck you are about to fly into matters more
/// than the cirrus above it.
pub fn normalize_layers(layers: &[CloudLayer]) -> Vec<CloudLayer> {
    let mut cleaned: Vec<CloudLayer> = layers.iter().copied().map(clamp_layer).collect();
    cleaned.sort_by(|a, b| {
        a.base_agl
            .partial_cmp(&b.base_agl)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    cleaned.truncate(MAX_CLOUD_LAYERS);
    cleaned
}

/// The same layers, clamped and capped, but left in the order they were given
/// in.
///
/// This is what an *editor* wants. Sorting a sky while one of its bases is
/// being dragged swaps that deck with its neighbour under the pointer, so the
/// slider the pilot is holding suddenly belongs to a different layer — which is
/// why a deck could never be moved past another one by hand. Sorting is a
/// property of the sky being *resolved*, and happens exactly once, in
/// [`normalize_layers`].
pub fn clamp_layers(layers: &[CloudLayer]) -> Vec<CloudLayer> {
    layers
        .iter()
        .copied()
        .map(clamp_layer)
        .take(MAX_CLOUD_LAYERS)
        .collect()
}

/// Fraction of the sky this layer alone fills, 0..1.
pub fn layer_coverage(layer: &CloudLayer) -> f64 {
    layer.amount.info().coverage
}

/// Top of a layer, metres above the mission origin's ground.
pub fn layer_top(layer: &CloudLayer) -> f64 {
    layer.base_agl + layer.depth
}

/// How much of the sky is covered by cloud in total, 0..1.
///
/// Reported amounts are cumulative — an observer counts every layer at or below
/// the one being reported — so the total is the largest amount present rather
/// than a sum, and a valid report always names it last. A sky assembled by hand
/// need not obey that, so the maximum is taken rather than the top layer's.
pub fn sky_coverage(layers: &[CloudLayer]) -> f64 {
    layers.iter().map(layer_coverage).fold(0.0, f64::max)
}

/// The layer a pilot means by "the cloud base"; [`None`] when the sky is empty.
pub fn primary_layer(layers: &[CloudLayer]) -> Option<&CloudLayer> {
    let mut best: Option<&CloudLayer> = None;
    for layer in layers {
        best = Some(match best {
            // The deck that matters is the one that fills most of the sky, and
            // the lowest of those when two fill the same amount.
            None => layer,
            Some(current) if layer_coverage(layer) > layer_coverage(current) => layer,
            Some(current) => current,
        });
    }
    best
}

/// The ceiling, in the aviation sense: the base of the lowest layer that is
/// broken or worse. Infinite when nothing up there qualifies.
pub fn ceiling_agl(layers: &[CloudLayer]) -> f64 {
    for layer in layers {
        if matches!(layer.amount, CloudAmount::Broken | CloudAmount::Overcast) {
            return layer.base_agl;
        }
    }
    f64::INFINITY
}

/// The top of the highest cloud there is, metres AGL; zero for an empty sky.
///
/// This is the lid on the weather: nothing falls out of air that has no cloud
/// above it, so precipitation stops here and the pilot who climbs above the
/// deck flies out of the rain.
pub fn highest_cloud_top(layers: &[CloudLayer]) -> f64 {
    if layers.is_empty() {
        return 0.0;
    }
    layers
        .iter()
        .map(layer_top)
        .fold(f64::NEG_INFINITY, f64::max)
}

/// True when any layer is one that makes lightning.
pub fn has_thunder_cloud(layers: &[CloudLayer]) -> bool {
    layers.iter().any(|layer| layer.cloud_type.info().thunder)
}

/// How hard it is precipitating out of these layers, 0..1.
///
/// Each layer contributes what its genus produces, scaled by how much of the
/// sky it fills and by how deep it is — a 300 m stratus deck drizzles, the same
/// genus 3 km thick does not exist, and a cumulonimbus is mostly depth.
pub fn precipitation_intensity(layers: &[CloudLayer]) -> f64 {
    let mut hardest: f64 = 0.0;
    for layer in layers {
        let info = layer.cloud_type.info();
        if info.precipitation <= 0.0 {
            continue;
        }
        let depth_factor = clamp(layer.depth / info.default_depth.max(1.0), 0.35, 1.0);
        hardest = hardest.max(info.precipitation * layer_coverage(layer) * depth_factor);
    }
    clamp(hardest, 0.0, 1.0)
}

/// True when a point at this height AGL is inside any of the layers.
pub fn inside_any_layer(layers: &[CloudLayer], height_agl: f64) -> bool {
    layers
        .iter()
        .any(|layer| height_agl >= layer.base_agl && height_agl <= layer_top(layer))
}

/// A layer written the way a report writes it, e.g. `BKN025CB`.
pub fn format_layer(layer: &CloudLayer) -> String {
    // A deck below the launch point has no height a report could carry — the
    // format has three digits and no sign — so it is written as being on the
    // deck, which is what an observer standing under it would report.
    let hundreds_of_feet = ((layer.base_agl / 0.3048) / 100.0).round() as i64;
    let height = clamp(hundreds_of_feet as f64, 0.0, 999.0) as i64;
    let suffix = match layer.cloud_type {
        CloudType::Cumulonimbus => "CB",
        CloudType::Towering => "TCU",
        _ => "",
    };
    format!("{}{height:03}{suffix}", layer.amount.label())
}

/// A layer written for a human: `Broken cumulus, base 1200 m`.
pub fn describe_layer(layer: &CloudLayer) -> String {
    // JS's `Math.round`: a deck half a metre below the launch point reads as
    // `-0` there, which is zero, and here `f64::round` would read `-1`.
    let base = js_round(layer.base_agl) as i64;
    let where_ = if base < 0 {
        format!("base {} m below launch", -base)
    } else {
        format!("base {base} m")
    };
    format!(
        "{} {}, {where_}",
        layer.amount.info().label,
        layer.cloud_type.info().label.to_lowercase()
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    fn layer(amount: CloudAmount, cloud_type: CloudType, base_agl: f64, depth: f64) -> CloudLayer {
        CloudLayer {
            amount,
            cloud_type,
            base_agl,
            depth,
        }
    }

    #[test]
    fn the_decks_come_back_lowest_first_and_capped() {
        let layers = normalize_layers(&[
            layer(CloudAmount::Few, CloudType::Cirrus, 8000.0, 900.0),
            layer(CloudAmount::Broken, CloudType::Stratocumulus, 700.0, 600.0),
            layer(
                CloudAmount::Scattered,
                CloudType::Altostratus,
                3500.0,
                1200.0,
            ),
        ]);
        assert_eq!(layers.len(), 3, "three decks survive");
        assert_eq!(layers[0].base_agl, 700.0, "lowest first");
        assert_eq!(layers[2].base_agl, 8000.0, "and highest last");

        assert_eq!(
            normalize_layers(&[
                layer(CloudAmount::Few, CloudType::Cumulus, 500.0, 400.0),
                layer(CloudAmount::Few, CloudType::Cumulus, 900.0, 400.0),
                layer(CloudAmount::Few, CloudType::Cumulus, 1300.0, 400.0),
                layer(CloudAmount::Few, CloudType::Cumulus, 1700.0, 400.0),
            ])
            .len(),
            MAX_CLOUD_LAYERS,
            "a fourth deck is dropped from the top down"
        );
    }

    #[test]
    fn a_deck_below_the_launch_point_stays_there() {
        // A base below the launch point is not a mistake to be corrected: it is
        // a deck in the valley, seen from the ridge the flight starts on.
        let below = normalize_layers(&[layer(
            CloudAmount::Overcast,
            CloudType::Stratus,
            -900.0,
            3.0,
        )])[0];
        assert_eq!(
            below.base_agl, -900.0,
            "a deck below the launch point stays there"
        );
        assert!(
            below.depth >= 60.0,
            "and a deck with no depth is given some"
        );
        assert_eq!(
            normalize_layers(&[layer(
                CloudAmount::Overcast,
                CloudType::Stratus,
                -99000.0,
                400.0
            )])[0]
                .base_agl,
            MIN_CLOUD_BASE,
            "but the floor still holds"
        );

        // The editor's version keeps the pilot's order, so a base slider being
        // dragged past its neighbour does not swap the deck under the pointer.
        let unsorted = clamp_layers(&[
            layer(CloudAmount::Few, CloudType::Cirrus, 8000.0, 900.0),
            layer(CloudAmount::Broken, CloudType::Stratocumulus, 700.0, 600.0),
        ]);
        assert_eq!(
            unsorted[0].base_agl, 8000.0,
            "clamp_layers leaves the decks in the order they were given in"
        );
    }

    #[test]
    fn the_lid_and_the_ceiling_read_off_the_decks() {
        assert_eq!(
            highest_cloud_top(&[layer(
                CloudAmount::Overcast,
                CloudType::Stratus,
                -900.0,
                300.0
            )]),
            -600.0,
            "the lid on a sky entirely below the launch point is below it too"
        );
        assert_eq!(highest_cloud_top(&[]), 0.0, "and an empty sky has no lid");

        let layers = normalize_layers(&[
            layer(CloudAmount::Few, CloudType::Cirrus, 8000.0, 900.0),
            layer(CloudAmount::Broken, CloudType::Stratocumulus, 700.0, 600.0),
            layer(
                CloudAmount::Scattered,
                CloudType::Altostratus,
                3500.0,
                1200.0,
            ),
        ]);
        assert_eq!(
            highest_cloud_top(&layers),
            8900.0,
            "the lid is the highest top"
        );
        assert_eq!(
            ceiling_agl(&layers),
            700.0,
            "the ceiling is the lowest broken deck"
        );
        assert!(
            ceiling_agl(&[layer(
                CloudAmount::Scattered,
                CloudType::Cumulus,
                900.0,
                500.0
            )])
            .is_infinite(),
            "a sky with nothing broken in it has no ceiling at all"
        );

        // Reported amounts are cumulative, so the total is the largest of them
        // rather than a sum: SCT under BKN is a broken sky, not an overcast one.
        assert!(
            (sky_coverage(&layers) - 0.75).abs() < 1e-9,
            "the sky is as covered as its most covered deck"
        );
        assert_eq!(sky_coverage(&[]), 0.0, "and an empty sky is empty");

        assert_eq!(
            primary_layer(&layers).map(|deck| deck.base_agl),
            Some(700.0),
            "the deck that matters is the one filling most of the sky"
        );
        assert!(primary_layer(&[]).is_none(), "and an empty sky has none");

        assert!(
            !has_thunder_cloud(&layers)
                && has_thunder_cloud(&[layer(
                    CloudAmount::Scattered,
                    CloudType::Cumulonimbus,
                    900.0,
                    8000.0
                )]),
            "only a cumulonimbus makes lightning"
        );
    }

    #[test]
    fn a_layer_writes_itself_the_way_a_report_does() {
        assert_eq!(
            format_layer(&layer(
                CloudAmount::Broken,
                CloudType::Stratus,
                -900.0,
                300.0
            )),
            "BKN000",
            "a report has no way to write a base below the field, so it writes zero"
        );
        assert_eq!(
            format_layer(&layer(
                CloudAmount::Broken,
                CloudType::Cumulonimbus,
                762.0,
                8000.0
            )),
            "BKN025CB",
            "and a cell names itself"
        );
        assert_eq!(
            describe_layer(&layer(
                CloudAmount::Broken,
                CloudType::Cumulus,
                1200.0,
                700.0
            )),
            "Broken cumulus, base 1200 m"
        );
        // A deck half a metre below the launch point: JS's `Math.round` reads
        // `-12.5` as `-12`, and so must this, or the human says one metre more
        // than the report does.
        assert_eq!(
            describe_layer(&layer(
                CloudAmount::Broken,
                CloudType::Stratus,
                -12.5,
                300.0
            )),
            "Broken stratus, base 12 m below launch"
        );
    }
}
