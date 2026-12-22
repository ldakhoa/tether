// How many frames a second this page's display shows, for the rate a mirror asks the host for.
//
// Browsers do not say. The page counts its animation frames once, as it opens, so that the answer
// is there when the first stream starts, and again whenever a stream starts after the window may
// have moved to another display.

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

let measured = USUAL_FPS;
let measuring = false;

/** The rate to ask for now, from the last measurement. */
export function displayFps(): number {
  return measured;
}

/** Counts animation frames for a moment. Does nothing while the page is hidden: it has none. */
export function measureDisplayRate(): void {
  if (measuring || typeof requestAnimationFrame !== 'function' || document.visibilityState !== 'visible') return;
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
    measured = fpsForGaps(gaps);
    measuring = false;
  };
  requestAnimationFrame(step);
}
