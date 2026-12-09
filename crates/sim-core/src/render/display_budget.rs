//! What a big screen costs, and how much of it is spent. Mirrors
//! `render/displayBudget.ts` — see there for the reasoning.
//!
//! Under `Auto` the frame is held to the shaded pixels of a 2560 × 1440 screen
//! and the streamed world's detail threshold is relaxed by how much more
//! densely the long edge packs the field of view than 2560 pixels do. A fixed
//! scale draws exactly that fraction and leaves the detail alone.

pub const REFERENCE_WIDTH: f64 = 2560.0;
pub const REFERENCE_HEIGHT: f64 = 1440.0;
pub const REFERENCE_PIXELS: f64 = REFERENCE_WIDTH * REFERENCE_HEIGHT;
pub const MIN_AUTO_SCALE: f64 = 0.6;
const SAMPLE_HEADROOM: f64 = 1.05;
pub const RENDER_SCALE_STEPS: [f64; 5] = [1.0, 0.85, 0.75, 0.6, 0.5];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderScaleChoice {
    Auto,
    Fixed(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayBudget {
    pub resolution_scale: f64,
    pub msaa_samples: u32,
    pub detail_factor: f64,
    pub rendered_pixels: f64,
}

fn valid_size(width: f64, height: f64) -> bool {
    width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0
}

pub fn display_detail_factor(css_width: f64, css_height: f64) -> f64 {
    if !valid_size(css_width, css_height) {
        return 1.0;
    }
    (css_width.max(css_height) / REFERENCE_WIDTH).max(1.0)
}

pub fn display_budget(
    css_width: f64,
    css_height: f64,
    preset_scale: f64,
    msaa_samples: f64,
    choice: RenderScaleChoice,
) -> DisplayBudget {
    let preset_scale = if preset_scale.is_finite() && preset_scale > 0.0 { preset_scale.min(1.0) } else { 1.0 };
    let samples = if msaa_samples.is_finite() && msaa_samples >= 1.0 { msaa_samples.floor() as u32 } else { 1 };

    if !valid_size(css_width, css_height) {
        return DisplayBudget { resolution_scale: preset_scale, msaa_samples: samples, detail_factor: 1.0, rendered_pixels: 0.0 };
    }
    let area = css_width * css_height;

    if let RenderScaleChoice::Fixed(asked) = choice {
        let fixed = if RENDER_SCALE_STEPS.contains(&asked) { asked } else { 1.0 };
        return DisplayBudget {
            resolution_scale: fixed,
            msaa_samples: samples,
            detail_factor: 1.0,
            rendered_pixels: (area * fixed * fixed).round(),
        };
    }

    let detail_factor = display_detail_factor(css_width, css_height);
    let preset_pixels = area * preset_scale * preset_scale;
    if preset_pixels <= REFERENCE_PIXELS {
        return DisplayBudget {
            resolution_scale: preset_scale,
            msaa_samples: samples,
            detail_factor,
            rendered_pixels: preset_pixels.round(),
        };
    }

    let fitted = preset_scale * (REFERENCE_PIXELS / preset_pixels).sqrt();
    let resolution_scale = preset_scale.min(MIN_AUTO_SCALE).max((fitted * 100.0).floor() / 100.0);
    let rendered_pixels = (area * resolution_scale * resolution_scale).round();
    let msaa_samples = if rendered_pixels > REFERENCE_PIXELS * SAMPLE_HEADROOM && samples > 2 { 2 } else { samples };
    DisplayBudget { resolution_scale, msaa_samples, detail_factor, rendered_pixels }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultrawide_is_held_to_the_reference() {
        let b = display_budget(3440.0, 1440.0, 1.0, 4.0, RenderScaleChoice::Auto);
        assert!(b.resolution_scale > 0.85 && b.resolution_scale < 0.87);
        assert!(b.rendered_pixels <= REFERENCE_PIXELS);
        assert_eq!(b.msaa_samples, 4);
        assert!((b.detail_factor - 3440.0 / 2560.0).abs() < 1e-12);

        let s = display_budget(5120.0, 1440.0, 1.0, 4.0, RenderScaleChoice::Auto);
        assert_eq!(s.detail_factor, 2.0);
        let huge = display_budget(7680.0, 2160.0, 1.0, 4.0, RenderScaleChoice::Auto);
        assert_eq!(huge.resolution_scale, MIN_AUTO_SCALE);
        assert_eq!(huge.msaa_samples, 2);
    }

    #[test]
    fn small_screens_and_fixed_scales_are_left_alone() {
        let hd = display_budget(1920.0, 1080.0, 1.0, 4.0, RenderScaleChoice::Auto);
        assert_eq!((hd.resolution_scale, hd.msaa_samples, hd.detail_factor), (1.0, 4, 1.0));
        let pinned = display_budget(5120.0, 1440.0, 1.0, 4.0, RenderScaleChoice::Fixed(0.75));
        assert_eq!((pinned.resolution_scale, pinned.detail_factor), (0.75, 1.0));
        let odd = display_budget(f64::NAN, 1080.0, 1.0, 4.0, RenderScaleChoice::Auto);
        assert_eq!(odd.resolution_scale, 1.0);
    }
}
