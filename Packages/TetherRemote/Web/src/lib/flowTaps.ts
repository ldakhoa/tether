import type { Action, ListScroll, Press } from './flowCapture.ts';
import { safeIdentifier, scrollControl } from './flowEffects.ts';
import { canTakePicture, samePicture } from './flowPictures.ts';
import type { Picture } from './flowPictures.ts';
import type { ElementTree, Rect, TreeElement } from '../types.ts';

type Point = [number, number];
type Swipe = Extract<Action, { swipe: unknown }>['swipe'];
type Tap = Extract<Press, { tap: unknown }>;
type Reason = 'scroll' | 'repeat';
type Decision = { reason: Reason; kept: boolean };
type Contact = { screen: string; start: number; end: number; moving?: Rect };

export const tapReasons = {
  repeat: 'The same spot was tapped again on an unchanged screen.',
  scroll: 'The list was still moving. This tap may only have stopped scrolling.',
};

function isTap(action?: Action): action is Tap {
  return typeof action === 'object' && 'tap' in action;
}

function sameTarget(first: Tap, second: Tap) {
  const left = first.tap, right = second.tap;
  if (Array.isArray(left) && Array.isArray(right)) {
    return first.viewport && second.viewport && first.viewport[0] === second.viewport[0] && first.viewport[1] === second.viewport[1]
      && Math.hypot((left[0] - right[0]) * first.viewport[0], (left[1] - right[1]) * first.viewport[1]) <= 8;
  }
  if (Array.isArray(left) || Array.isArray(right)) return false;
  if (left.at?.[0] !== right.at?.[0] || left.at?.[1] !== right.at?.[1]) return false;
  return 'id' in left ? 'id' in right && left.id === right.id : 'label' in right && left.label === right.label;
}

function contains(rect: Rect, point: Point) {
  return point[0] >= rect.x && point[0] < rect.x + rect.width && point[1] >= rect.y && point[1] < rect.y + rect.height;
}

export class TapHistory {
  #previous?: { screen: string; end: number; picture?: Picture; point?: Point };
  #decisions = new Map<number, Decision>();
  #quick = new Set<number>();

  interrupt() {
    this.#previous = undefined;
  }

  record(steps: readonly Action[], contact?: Contact, picture?: Picture, point?: Point) {
    const previous = this.#previous;
    this.#previous = contact ? { screen: contact.screen, end: contact.end, picture, point } : undefined;
    if (!previous || !contact || contact.screen !== previous.screen || !point) return;
    const gap = contact.start - previous.end;
    if (!(gap >= 0 && gap <= 1800)) return;
    const position = steps.length - 1;
    const action = steps[position];
    const prior = steps[position - 1];
    if (!isTap(action)) return;
    if (typeof prior === 'object' && 'swipe' in prior && prior.swipe.duration_ms < 300 && gap <= 1000
      && contact.moving && contains(contact.moving, point) && contains(contact.moving, prior.swipe.from)) {
      this.#decisions.set(position, { reason: 'scroll', kept: false });
    } else if (isTap(prior)) {
      const same = sameTarget(prior, action);
      const near = previous.point && Math.hypot(previous.point[0] - point[0], previous.point[1] - point[1]) <= 0.02;
      if (gap <= 350 && (same || near)) {
        this.#quick.add(position);
        this.#decisions.delete(position - 1);
      } else if (same && !this.#quick.has(position - 1) && !this.#decisions.has(position - 1)
        && previous.picture && picture && samePicture(previous.picture, picture)) {
        this.#decisions.set(position - 1, { reason: 'repeat', kept: true });
      }
    }
  }

  quick(position: number) {
    return this.#quick.has(position);
  }

  decision(steps: readonly Action[], position: number, start = 0, end = steps.length): Decision | undefined {
    const item = this.#decisions.get(position);
    const step = steps[position];
    if (!item || !isTap(step) || step.expect || position < start || position >= end) return;
    if (item.reason === 'repeat' ? position + 1 >= end : position <= start) return;
    const next = position + 1 < end ? steps[position + 1] : undefined;
    if (typeof next === 'object' && ('type' in next || 'visible' in next || 'absent' in next)) return;
    return item;
  }

  keep(position: number, kept: boolean) {
    const item = this.#decisions.get(position);
    if (!item || item.kept === kept) return false;
    this.#decisions.set(position, { ...item, kept });
    return true;
  }

  confirmed(position: number) {
    this.#decisions.delete(position);
  }

  splice(start: number, count: number, added: number, rolling = false) {
    const map = (index: number) => index < start ? index : index < start + count ? -1 : index - count + added;
    const decisions = new Map<number, Decision>();
    const quick = new Set<number>();
    for (const [index, decision] of this.#decisions) {
      const next = map(index);
      const delta = decision.reason === 'repeat' ? 1 : -1;
      if (next >= 0 && next + delta >= 0 && map(index + delta) === next + delta) decisions.set(next, decision);
    }
    for (const index of this.#quick) {
      const next = map(index);
      if (next > 0 && map(index - 1) === next - 1) quick.add(next);
    }
    this.#decisions = decisions;
    this.#quick = quick;
    if (!rolling) this.interrupt();
  }
}

export interface ScrollSample {
  bounds: Rect;
  rows: Map<string, Rect>;
  seen: Set<string>;
}

export function scrollSample(tree: ElementTree, size: Point, from: Point): ScrollSample | null {
  if (!canTakePicture(tree, size)) return null;
  const [width, height] = size;
  const sample = (element: TreeElement): TreeElement | undefined => {
    for (const child of element.children) {
      const nested = sample(child);
      if (nested) return nested;
    }
    if (element.frame && scrollControl(element) && contains(element.frame, [width * from[0], height * from[1]])) return element;
  };
  const list = sample(tree.root);
  const bounds = list?.frame;
  if (!list || !bounds) return null;
  const rows = new Map<string, Rect>();
  const seen = new Set<string>();
  const visit = (element: TreeElement) => {
    const { frame, identifier, path } = element;
    if (frame && frame.width > 0 && frame.height > 0 && contains(bounds, [frame.x + frame.width / 2, frame.y + frame.height / 2])) {
      const key = safeIdentifier(identifier) ? `id:${identifier}` : `path:${path}`;
      if (seen.has(key)) rows.delete(key);
      else rows.set(key, frame);
      seen.add(key);
    }
    for (const child of element.children) visit(child);
  };
  for (const child of list.children) visit(child);
  if (rows.size < 2) return null;
  return { bounds: { x: bounds.x / width, y: bounds.y / height, width: bounds.width / width, height: bounds.height / height }, rows, seen };
}

export function movingList(previous: ScrollSample, current: ScrollSample, swipe: Swipe): Rect | undefined {
  const { bounds, rows } = current;
  if (bounds.x !== previous.bounds.x || bounds.y !== previous.bounds.y || bounds.width !== previous.bounds.width
    || bounds.height !== previous.bounds.height) return;
  const horizontal = Math.abs(swipe.to[0] - swipe.from[0]) > Math.abs(swipe.to[1] - swipe.from[1]);
  const axis = horizontal ? 'x' : 'y';
  const cross = horizontal ? 'y' : 'x';
  const direction = horizontal ? swipe.to[0] - swipe.from[0] : swipe.to[1] - swipe.from[1];
  const shifts = new Map<number, number>();
  for (const [key, frame] of rows) {
    const prior = previous.rows.get(key);
    if (!prior || prior.width !== frame.width || prior.height !== frame.height || Math.abs(prior[cross] - frame[cross]) > 1) continue;
    const delta = frame[axis] - prior[axis];
    if (Math.abs(delta) < 4 || delta * direction <= 0) continue;
    const shift = Math.round(delta);
    for (let distance = shift - 1; distance <= shift + 1; distance++) {
      const other = shifts.get(distance);
      if (other !== undefined && Math.abs(other - frame[axis]) >= 24) return bounds;
    }
    shifts.set(shift, frame[axis]);
  }
}

export function scrollCandidate(swipe: Swipe, size: Point, tree: ElementTree) {
  const delta = swipe.to[1] - swipe.from[1];
  if (Math.abs(delta) < 0.1 || Math.abs(swipe.to[0] - swipe.from[0]) * 3 > Math.abs(delta)) return;
  const before = scrollSample(tree, size, swipe.from);
  if (!before || !contains(before.bounds, swipe.to) || !contains(before.bounds, [0.5, 0.3])
    || !contains(before.bounds, [0.5, 0.7])) return;
  for (const key of before.rows.keys()) if (!key.startsWith('id:')) before.rows.delete(key);
  if (before.rows.size < 2) return;
  return (after: ElementTree, id: string): ListScroll | undefined => {
    const key = `id:${id}`;
    if (!safeIdentifier(id) || before.seen.has(key)) return;
    const current = scrollSample(after, size, swipe.from);
    const row = current?.rows.get(key);
    if (!current || !row || !movingList(before, current, swipe)) return;
    const { bounds } = current;
    if (row.x < bounds.x * size[0] || row.y < bounds.y * size[1]
      || row.x + row.width > (bounds.x + bounds.width) * size[0]
      || row.y + row.height > (bounds.y + bounds.height) * size[1]) return;
    return { scroll: { direction: delta < 0 ? 'down' : 'up', until: { id, within: 10 } } };
  };
}

export async function watchScroll(swipe: Swipe, size: Point, read: () => Promise<ElementTree>, active: () => boolean,
  publish: (area?: Rect) => void, wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms))) {
  let previous: ScrollSample | null = null;
  const deadline = performance.now() + 950;
  for (let attempt = 0; attempt < 6; attempt++) {
    await wait(attempt === 0 ? 40 : 110);
    if (!active() || performance.now() >= deadline) return;
    const tree = await read();
    if (!active() || performance.now() >= deadline) return;
    const current = scrollSample(tree, size, swipe.from);
    publish(previous && current ? movingList(previous, current, swipe) : undefined);
    if (!current) return;
    previous = current;
  }
}
