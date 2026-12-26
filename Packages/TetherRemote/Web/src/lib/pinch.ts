// Where the two fingers of a trackpad pinch go, as the Mac app places them: side by side about
// the pointer, spreading and closing with the gesture. Everything is in the upright picture's
// display points, with a top-left origin. No DOM, so Node tests it.

import type { Point, Rect, Size } from '../types.ts';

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

/** The two fingers of an Option (Alt) pinch: the pointer's first, then the one that mirrors it. */
export interface OptionFingers {
  fingers: [Point, Point];
  /** The point they mirror each other about. */
  center: Point;
}

/**
 * Where an Option pinch's fingers are with the pointer at `at`. The second mirrors it about the
 * middle of `screen`. `together`, with Shift held, keeps the distance between the `last` fingers and
 * moves both, and with them the point they mirror each other about from then on. The second stays on
 * the screen, and moving together stops where it reaches the edge.
 */
export function optionFingers(screen: Rect, at: Point, last: OptionFingers | null, together: boolean): OptionFingers {
  const clamp = (point: Point): Point => ({
    x: Math.min(Math.max(point.x, screen.x), screen.x + screen.width),
    y: Math.min(Math.max(point.y, screen.y), screen.y + screen.height),
  });
  if (together && last) {
    const from = clamp(last.fingers[0]);
    const to = clamp(at);
    const before = last.fingers[1];
    const second = clamp({ x: before.x + to.x - from.x, y: before.y + to.y - from.y });
    const first = { x: from.x + second.x - before.x, y: from.y + second.y - before.y };
    return { fingers: [first, second], center: { x: (first.x + second.x) / 2, y: (first.y + second.y) / 2 } };
  }
  const center = last?.center ?? { x: screen.x + screen.width / 2, y: screen.y + screen.height / 2 };
  return { fingers: [at, clamp({ x: 2 * center.x - at.x, y: 2 * center.y - at.y })], center };
}
