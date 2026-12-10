// Whether a device still shows the screen an accessibility audit looked at, so that its outlines do
// not stay over something else.

import { elementAt, flattenTree } from './tools.ts';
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

/** Whether two reads of a screen hold the same elements in the same places, values aside. */
export function sameElements(then: ElementTree, now: ElementTree): boolean {
  if (then.screen.width !== now.screen.width || then.screen.height !== now.screen.height) return false;
  const before = placed(then);
  const after = placed(now);
  return before.length === after.length && before.every((element, index) => {
    const other = after[index];
    return other.role === element.role && other.label === element.label
      && other.identifier === element.identifier && sameFrame(other.frame, element.frame);
  });
}

/**
 * The Elements tab's tree after the device was read again: the new read when the screen changed,
 * with the selection kept only when the same element is still at its path, so that an outline
 * never stays over something else and the picker chooses among what is on the screen now. Null
 * when nothing changed.
 */
export function rereadTree(
  then: ElementTree, now: ElementTree, selectedPath: string | null,
): { tree: ElementTree; selectedPath: string | null } | null {
  if (sameElements(then, now)) return null;
  const selected = elementAt(then.root, selectedPath);
  const there = elementAt(now.root, selectedPath);
  const kept = selected?.frame && there?.frame && there.role === selected.role && there.label === selected.label
    && there.identifier === selected.identifier && sameFrame(there.frame, selected.frame);
  return { tree: now, selectedPath: kept ? selectedPath : null };
}
