// Where the two fingers of a trackpad pinch go, as the Mac app places them: side by side about
// the pointer, spreading and closing with the gesture. Everything is in the upright picture's
// display points, with a top-left origin. No DOM, so Node tests it.

import type { Point, Size } from '../types.ts';

/** The fingers never come closer than this. */
export const PINCH_MINIMUM_SPAN = 16;
/** How far the distance between the fingers has to change before they go down. A gesture that
 *  hardly moves would otherwise reach the device as a two-finger tap. */
export const PINCH_SLOP = 8;
/** How close to the screen's edge a finger may go. */
const MARGIN = 1;
/** The most one wheel event counts for, so a notch of a wheel mouse is a step and not a leap. */
const WHEEL_DELTA_LIMIT = 25;

/** The distance between the fingers when they go down. */
export function pinchStartSpan(area: Size): number {
  return Math.max(30, Math.min(140, Math.min(area.width, area.height) * 0.4));
}

/** What a wheel event of a pinch multiplies the distance by. `deltaY` is in pixels; browsers that
 *  report a trackpad pinch as a wheel make it -100 times the natural logarithm of the zoom. */
export function pinchWheelFactor(deltaY: number): number {
  return Math.exp(-clamp(deltaY, -WHEEL_DELTA_LIMIT, WHEEL_DELTA_LIMIT) / 100);
}

/**
 * The two fingers `span` apart about `anchor`, and the span used: kept between the closest the
 * fingers come and the width of the screen. Near an edge the pair is moved inwards rather than
 * squeezed, so the distance between the fingers always follows the gesture.
 */
export function pinchFingers(area: Size, anchor: Point, span: number): { span: number; fingers: [Point, Point] } {
  const widest = Math.max(PINCH_MINIMUM_SPAN, area.width - 2 * MARGIN);
  const used = clamp(span, PINCH_MINIMUM_SPAN, widest);
  const half = used / 2;
  const x = clamp(anchor.x, MARGIN + half, area.width - MARGIN - half);
  const y = clamp(anchor.y, MARGIN, area.height - MARGIN);
  return { span: used, fingers: [{ x: x - half, y }, { x: x + half, y }] };
}

function clamp(value: number, low: number, high: number): number {
  return Math.min(Math.max(value, low), Math.max(low, high));
}
