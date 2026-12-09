/**
 * What a big screen costs, and how much of it is spent.
 *
 * A quality preset is a promise about the world: how finely it is drawn, how
 * much of it is cached, how the frame is anti-aliased. It was never a promise
 * about the screen, because every one of those numbers was settled against a
 * screen of an ordinary shape — and the bill for drawing them grows with the
 * screen, not with the preset.
 *
 * Two bills grow, and they grow differently.
 *
 * The first is fill. Every pixel of the frame is shaded, multisampled, run
 * through the cloud march and composited, so the GPU's work is the pixel count
 * times everything the preset asked to be done to a pixel. A 3440 × 1440
 * ultrawide is 2.4 times the pixels of 1080p, and a 5120 × 1440 one is 3.6
 * times; with four hardware samples and a full-resolution cloud march on top —
 * which is what a top-end card is given — the frame that ran at sixty in a
 * window is a slideshow the moment the window goes full screen.
 *
 * The second is the world itself. A streamed tile is refined until its error
 * is under the preset's threshold *in screen pixels*, and the pixels it is
 * measured in are those across the field of view. The FPV field of view is
 * horizontal, so a wider screen does not see more of the world — it sees the
 * same angle spread over more pixels, and every tile in it reports a bigger
 * error. On a 32:9 panel the whole view refines as if zoomed in two times:
 * deeper tiles, more of them, fetched and traversed every frame.
 *
 * So `auto` holds both to what a 2560 × 1440 screen would have cost — the
 * largest ordinary screen, and the one the presets were drawn up against:
 *
 * - the render scale is lowered until the frame is that many pixels, and the
 *   browser stretches it over the rest; nothing on the HUD is touched, so the
 *   instruments stay sharp at the panel's native resolution;
 * - the detail threshold is relaxed by how much more densely the long edge is
 *   packed than 2560 pixels, so the same tiles are chosen as on that screen.
 *
 * Neither looks at the frame rate. They are fixed by the shape of the window
 * and change only when it does — going full screen, or moving to another
 * monitor — which is why this is not the frame governor `quality.ts` rules
 * out. A pilot who would rather pay for every pixel picks a fixed scale on the
 * menu, and then exactly that is drawn.
 */

/** The screen every preset's cost was settled against. */
export const REFERENCE_WIDTH = 2560;
export const REFERENCE_HEIGHT = 1440;
export const REFERENCE_PIXELS = REFERENCE_WIDTH * REFERENCE_HEIGHT;

/**
 * Below this the picture goes soft enough to be the bigger problem; a screen
 * that would need less is given this and the GPU's patience.
 */
export const MIN_AUTO_SCALE = 0.6;

/**
 * How far over the budget the frame may still be before multisampling is
 * stepped down. Only reached on screens big enough to have hit the floor.
 */
const SAMPLE_HEADROOM = 1.05;

/** What the pilot asked for: the screen's shape decides, or a fixed scale. */
export const RENDER_SCALE_AUTO = "auto";
export const RENDER_SCALE_STEPS = [1, 0.85, 0.75, 0.6, 0.5] as const;
export type RenderScaleStep = (typeof RENDER_SCALE_STEPS)[number];
export type RenderScaleChoice = typeof RENDER_SCALE_AUTO | RenderScaleStep;
/** Everything the menu offers, in the order it offers it. */
export const RENDER_SCALE_CHOICES: readonly RenderScaleChoice[] = [
  RENDER_SCALE_AUTO,
  ...RENDER_SCALE_STEPS,
];

export function isRenderScaleChoice(value: unknown): value is RenderScaleChoice {
  return (
    value === RENDER_SCALE_AUTO ||
    (typeof value === "number" &&
      (RENDER_SCALE_STEPS as readonly number[]).includes(value))
  );
}

export interface DisplayBudgetInput {
  /** The canvas in CSS pixels, which is what the renderer draws to at scale 1. */
  readonly cssWidth: number;
  readonly cssHeight: number;
  /** The preset's own render scale. */
  readonly presetScale: number;
  /** The multisample count the GPU was given for this preset. */
  readonly msaaSamples: number;
  readonly choice: RenderScaleChoice;
}

export interface DisplayBudget {
  /** Fraction of the CSS size the frame is drawn at. */
  readonly resolutionScale: number;
  /** Multisample count for the scene's framebuffer. */
  readonly msaaSamples: number;
  /**
   * How much the streamed world's detail threshold is relaxed for the shape of
   * the screen. 1 is the preset exactly; never below it.
   */
  readonly detailFactor: number;
  /** Pixels in the frame that is actually shaded. */
  readonly renderedPixels: number;
}

/**
 * How much denser than the reference screen the world is projected.
 *
 * The renderer's error is `geometricError · height / (distance · 2 tan(fovy/2))`
 * in CSS pixels, and with the field of view laid along the long edge that
 * height-over-tangent is just the long edge over the tangent of the angle set
 * on the menu. At the same angle on the reference screen it is 2560 over the
 * same tangent — so the factor is the long edge over 2560, whatever the angle.
 *
 * A smaller screen is not given more detail than the preset asked for.
 */
export function displayDetailFactor(cssWidth: number, cssHeight: number): number {
  if (!validSize(cssWidth, cssHeight)) return 1;
  return Math.max(1, Math.max(cssWidth, cssHeight) / REFERENCE_WIDTH);
}

export function displayBudget(input: DisplayBudgetInput): DisplayBudget {
  const presetScale =
    Number.isFinite(input.presetScale) && input.presetScale > 0
      ? Math.min(input.presetScale, 1)
      : 1;
  const samples =
    Number.isFinite(input.msaaSamples) && input.msaaSamples >= 1
      ? Math.floor(input.msaaSamples)
      : 1;
  const { cssWidth, cssHeight } = input;

  if (!validSize(cssWidth, cssHeight)) {
    return { resolutionScale: presetScale, msaaSamples: samples, detailFactor: 1, renderedPixels: 0 };
  }
  const area = cssWidth * cssHeight;

  if (input.choice !== RENDER_SCALE_AUTO) {
    const fixed = isRenderScaleChoice(input.choice) ? input.choice : 1;
    return {
      resolutionScale: fixed,
      msaaSamples: samples,
      detailFactor: 1,
      renderedPixels: Math.round(area * fixed * fixed),
    };
  }

  const detailFactor = displayDetailFactor(cssWidth, cssHeight);
  const presetPixels = area * presetScale * presetScale;
  if (presetPixels <= REFERENCE_PIXELS) {
    return {
      resolutionScale: presetScale,
      msaaSamples: samples,
      detailFactor,
      renderedPixels: Math.round(presetPixels),
    };
  }

  const fitted = presetScale * Math.sqrt(REFERENCE_PIXELS / presetPixels);
  // Rounded down to a hundredth: the canvas is resized whenever this changes,
  // and a scale with fifteen digits in it is a resize nobody can see.
  const resolutionScale = Math.max(
    Math.min(presetScale, MIN_AUTO_SCALE),
    Math.floor(fitted * 100) / 100,
  );
  const renderedPixels = Math.round(area * resolutionScale * resolutionScale);
  // Past the floor the frame is still over budget, and multisampling is the
  // one cost left that multiplies with it.
  const msaaSamples =
    renderedPixels > REFERENCE_PIXELS * SAMPLE_HEADROOM && samples > 2
      ? 2
      : samples;

  return { resolutionScale, msaaSamples, detailFactor, renderedPixels };
}

function validSize(width: number, height: number): boolean {
  return (
    Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0
  );
}
