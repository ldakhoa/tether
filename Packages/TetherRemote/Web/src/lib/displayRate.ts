// How many frames a second this page's display shows, for the rate a mirror asks the host for.
//
// Browsers do not say. The page counts its animation frames for a moment as it opens, and again
// each time its window has moved to another display.

/** Gaps between animation frames that make one measurement: a quarter of a second at 120 Hz. */
const GAPS = 30;
/** What a stream runs at unless the display shows more. */
const USUAL_FPS = 60;
/** The most the host sends. */
export const MOST_FPS = 120;

/**
 * The rate to ask for on a display with these gaps between refreshes, in ms. 60 on a 60 Hz display
 * and on one that seems slower (a browser saving power, or a busy page), and the display's own rate
 * from 72 Hz up. A few late refreshes do not change the median.
 */
export function fpsForGaps(gapsMs: readonly number[]): number {
  if (gapsMs.length === 0) return USUAL_FPS;
  const middle = [...gapsMs].sort((a, b) => a - b)[gapsMs.length >> 1];
  if (!(middle > 0) || middle > 1000 / 70) return USUAL_FPS;
  return Math.min(MOST_FPS, Math.round(1000 / middle));
}

/** How often the page looks whether its window is on another display: no event says so everywhere. */
const LOOK_MS = 2000;

let measured = USUAL_FPS;
let measuring = false;
/** The display last measured, as `displayKey` describes it. */
let measuredDisplay: string | null = null;
const listeners = new Set<(fps: number) => void>();

/** The rate to ask for now, from the last measurement. */
export function displayFps(): number {
  return measured;
}

/** Calls `listener` with the rate to ask for each time a measurement changes it. Returns a function that stops. */
export function onDisplayFps(listener: (fps: number) => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/** What tells the displays of one computer apart: their size, where they are and their pixel ratio. */
function displayKey(): string {
  const { width, height, availLeft, availTop } = screen as Screen & { availLeft?: number; availTop?: number };
  return [width, height, availLeft, availTop, devicePixelRatio].join(' ');
}

/** Measures the display now, and each one the window moves to. Returns a function that stops. */
export function followDisplayRate(): () => void {
  measureDisplayRate();
  const timer = setInterval(measureDisplayRate, LOOK_MS);
  return () => clearInterval(timer);
}

/**
 * Counts animation frames for a moment on a display not measured yet. Does nothing while the page
 * is hidden: it has none.
 */
function measureDisplayRate(): void {
  if (measuring || document.visibilityState !== 'visible') return;
  const display = displayKey();
  if (display === measuredDisplay) return;
  measuring = true;
  const gaps: number[] = [];
  let last: number | null = null;
  const step = (now: number) => {
    if (document.visibilityState !== 'visible') {
      measuring = false;
      return;
    }
    if (last !== null) gaps.push(now - last);
    last = now;
    if (gaps.length < GAPS) {
      requestAnimationFrame(step);
      return;
    }
    measuring = false;
    // The window can have moved on meanwhile: the next look measures that display.
    measuredDisplay = display;
    const fps = fpsForGaps(gaps);
    if (fps === measured) return;
    measured = fps;
    for (const listener of listeners) listener(fps);
  };
  requestAnimationFrame(step);
}
