"use client";

/**
 * Keeps the frame's cost in step with the window it is drawn into.
 *
 * The decisions are `sim/render/displayBudget.ts`'s; this is where they meet a
 * live viewer. The canvas is measured once a frame — two property reads — and
 * nothing else happens until its size actually changes: going full screen,
 * leaving it, or dragging the window onto another monitor. Then the render
 * scale and the multisample count are applied to the scene and the detail
 * factor is handed to whoever holds the world's detail budget.
 *
 * Both writes are expensive in Cesium — each reallocates the framebuffers —
 * which is why they are made on a change and never restated.
 */

import type * as Cesium from "cesium";
import {
  displayBudget,
  type DisplayBudget,
  type RenderScaleChoice,
} from "@/sim/render/displayBudget";

export type DisplayFactorListener = (detailFactor: number) => void;

export class DisplayFit {
  private readonly viewer: Cesium.Viewer;
  private readonly presetScale: number;
  private readonly msaaSamples: number;
  private readonly choice: RenderScaleChoice;
  private readonly listeners: DisplayFactorListener[] = [];
  private readonly removeListener: () => void;
  private width = -1;
  private height = -1;
  private current: DisplayBudget | null = null;

  constructor(
    viewer: Cesium.Viewer,
    options: {
      readonly presetScale: number;
      readonly msaaSamples: number;
      readonly choice: RenderScaleChoice;
    },
  ) {
    this.viewer = viewer;
    this.presetScale = options.presetScale;
    this.msaaSamples = options.msaaSamples;
    this.choice = options.choice;
    this.measure();
    const onPreUpdate = (): void => this.measure();
    viewer.scene.preUpdate.addEventListener(onPreUpdate);
    this.removeListener = () => {
      if (!viewer.isDestroyed()) {
        viewer.scene.preUpdate.removeEventListener(onPreUpdate);
      }
    };
  }

  /** What is being drawn now, for a diagnostics readout. */
  get budget(): DisplayBudget | null {
    return this.current;
  }

  /** Called with the current factor at once, and again whenever it changes. */
  onDetailFactor(listener: DisplayFactorListener): void {
    this.listeners.push(listener);
    if (this.current) listener(this.current.detailFactor);
  }

  destroy(): void {
    this.removeListener();
    this.listeners.length = 0;
  }

  private measure(): void {
    if (this.viewer.isDestroyed()) return;
    const canvas = this.viewer.scene.canvas;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    if (width === this.width && height === this.height) return;
    this.width = width;
    this.height = height;
    // A canvas that is not laid out yet — or is hidden — has no shape to fit,
    // and fitting to nothing would throw away the preset for a frame.
    if (width <= 0 || height <= 0) return;

    const next = displayBudget({
      cssWidth: width,
      cssHeight: height,
      presetScale: this.presetScale,
      msaaSamples: this.msaaSamples,
      choice: this.choice,
    });
    const previous = this.current;
    this.current = next;

    if (this.viewer.resolutionScale !== next.resolutionScale) {
      this.viewer.resolutionScale = next.resolutionScale;
    }
    const scene = this.viewer.scene;
    if (scene.msaaSamples !== next.msaaSamples) {
      scene.msaaSamples = next.msaaSamples;
    }
    if (!previous || previous.detailFactor !== next.detailFactor) {
      for (const listener of this.listeners) listener(next.detailFactor);
    }
  }
}
