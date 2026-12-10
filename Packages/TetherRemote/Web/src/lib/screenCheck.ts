// Whether a device still shows the screen an accessibility audit looked at, so that its outlines do
// not stay over something else.

import { flattenTree } from './tools.ts';
import type { ElementTree, Rect, TreeElement } from '../types.ts';

/** How far, in points, an element may drift and still be the same one. */
const TOLERANCE = 2;

function sameFrame(a: Rect, b: Rect): boolean {
  return Math.abs(a.x - b.x) <= TOLERANCE && Math.abs(a.y - b.y) <= TOLERANCE
    && Math.abs(a.width - b.width) <= TOLERANCE && Math.abs(a.height - b.height) <= TOLERANCE;
}

type Placed = TreeElement & { frame: Rect };

function placed(tree: ElementTree): Placed[] {
  return flattenTree(tree.root).map(({ element }) => element).filter((element): element is Placed => Boolean(element.frame));
}

/** The same element in the same place. Its value may differ: a clock or a progress bar moves on. */
function stillThere(element: Placed, now: Placed[]): boolean {
  return now.some((other) => other.role === element.role && other.label === element.label
    && other.identifier === element.identifier && sameFrame(other.frame, element.frame));
}

/**
 * True when `now` is another screen than `then`: most of what was there is gone, or all of what is
 * outlined (`frames`) is.
 */
export function screenChanged(then: ElementTree, now: ElementTree, frames: readonly Rect[]): boolean {
  if (then.screen.width !== now.screen.width || then.screen.height !== now.screen.height) return true;
  const before = placed(then);
  const after = placed(now);
  if (before.filter((element) => stillThere(element, after)).length * 2 < before.length) return true;
  const outlined = before.filter((element) => frames.some((frame) => sameFrame(frame, element.frame)));
  return outlined.length > 0 && !outlined.some((element) => stillThere(element, after));
}
