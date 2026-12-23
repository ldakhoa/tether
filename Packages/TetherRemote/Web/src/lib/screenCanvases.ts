// The canvases a mirror draws the device's picture on: the one the page gave it, an sRGB one,
// and a Display P3 one beside it for pictures in Display P3.
//
// A canvas's colour space is fixed when its context is made, and a Display P3 canvas changes
// sRGB colours on the way back out (up to 7 of 255 per channel in Chrome), so sRGB pictures
// stay on the page's canvas, and the Display P3 one is made only when a Display P3 picture
// comes and the screen shows more than sRGB. Whichever canvas shows the picture takes over the
// other's place on the page and whether it is hidden.

import { WIDE_GAMUT } from './displayChanges.ts';

/** The canvas that shows the picture now, by the canvas the page gave. */
const shownCanvases = new WeakMap<HTMLCanvasElement, HTMLCanvasElement>();

/**
 * The canvas that shows the picture for a canvas given to a `Mirror`: the same one, or the
 * Display P3 canvas beside it while the stream is Display P3. Read pixels from this one.
 */
export function screenCanvas(canvas: HTMLCanvasElement): HTMLCanvasElement;
export function screenCanvas(canvas: HTMLCanvasElement | null): HTMLCanvasElement | null;
export function screenCanvas(canvas: HTMLCanvasElement | null): HTMLCanvasElement | null {
  return canvas ? shownCanvases.get(canvas) ?? canvas : null;
}

export interface ScreenSurface {
  canvas: HTMLCanvasElement;
  context: CanvasRenderingContext2D | null;
}

const CONTEXT_OPTIONS: CanvasRenderingContext2DSettings = { alpha: false, desynchronized: true };

export class ScreenCanvases {
  readonly base: ScreenSurface;
  /** Undefined until first wanted; null where the browser has no Display P3 canvas. */
  #wide: ScreenSurface | null | undefined = undefined;
  #shown: ScreenSurface;

  constructor(canvas: HTMLCanvasElement) {
    this.base = { canvas, context: canvas.getContext('2d', CONTEXT_OPTIONS) };
    this.#shown = this.base;
  }

  get shown(): ScreenSurface { return this.#shown; }

  /** Whether the shown canvas is the Display P3 one. */
  get isWide(): boolean { return this.#shown !== this.base; }

  /**
   * Shows pictures on the Display P3 canvas when `wide` and the screen can show more than
   * sRGB, and on the page's canvas otherwise. Returns the canvas to draw on.
   */
  show(wide: boolean): ScreenSurface {
    const wanted = wide && globalThis.matchMedia?.(WIDE_GAMUT).matches ? this.#makeWide() : null;
    const next = wanted ?? this.base;
    if (next === this.#shown) return next;
    const previous = this.#shown.canvas;
    next.canvas.style.cssText = previous.style.cssText;
    next.canvas.hidden = previous.hidden;
    previous.hidden = true;
    this.#shown = next;
    if (next === this.base) shownCanvases.delete(this.base.canvas);
    else shownCanvases.set(this.base.canvas, next.canvas);
    return next;
  }

  /** Goes back to the page's canvas and takes the Display P3 one off the page. */
  remove(): void {
    this.show(false);
    this.#wide?.canvas.remove();
    this.#wide = undefined;
  }

  #makeWide(): ScreenSurface | null {
    if (this.#wide !== undefined) return this.#wide;
    const base = this.base.canvas;
    const canvas = base.ownerDocument.createElement('canvas');
    for (const { name, value } of Array.from(base.attributes)) {
      if (name !== 'id') canvas.setAttribute(name, value);
    }
    canvas.hidden = true;
    const context = canvas.getContext('2d', { ...CONTEXT_OPTIONS, colorSpace: 'display-p3' });
    // Not every browser says what it made. One that does not is taken for one that made sRGB.
    if (!context || context.getContextAttributes?.()?.colorSpace !== 'display-p3') {
      this.#wide = null;
      return null;
    }
    base.after(canvas);
    this.#wide = { canvas, context };
    return this.#wide;
  }
}
