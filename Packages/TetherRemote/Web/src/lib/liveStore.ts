// Values that change too often to be state of the whole page: the touch rings follow every pointer
// move, and the stream's statistics are read every second. Video is decoded and drawn on the same
// thread, so only the components that show such a value subscribe to it, with
// `useSyncExternalStore`, and only they render when it changes.

import type { MirrorStatisticsView, TouchIndicator } from '../types.ts';

export class LiveStore<T> {
  #value: T;
  #equals: (a: T, b: T) => boolean;
  #listeners = new Set<() => void>();

  constructor(value: T, equals: (a: T, b: T) => boolean = Object.is) {
    this.#value = value;
    this.#equals = equals;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  };

  /** The same object until a different value is set. */
  getSnapshot = (): T => this.#value;

  set(value: T): void {
    if (this.#equals(this.#value, value)) return;
    this.#value = value;
    for (const listener of this.#listeners) listener();
  }
}

const NO_TOUCHES: readonly TouchIndicator[] = [];

function sameTouches(a: readonly TouchIndicator[], b: readonly TouchIndicator[]): boolean {
  return a.length === b.length && a.every((touch, index) => {
    const other = b[index];
    return touch.id === other.id && touch.x === other.x && touch.y === other.y
      && touch.lifted === other.lifted && touch.hover === other.hover;
  });
}

/** How long a lifted finger's mark stays while it fades, as `.touch-ring.lifted` draws it. */
export const TOUCH_FADE_MS = 400;
/** The most fading marks kept at once. */
const MOST_LIFTED = 6;

/**
 * Where the fingers on the screen are marked. While Show Touches is off only the two fingers of an
 * Option pinch are marked, which are part of making the gesture.
 */
export class TouchStore extends LiveStore<readonly TouchIndicator[]> {
  #enabled: boolean;
  #down: readonly TouchIndicator[] = NO_TOUCHES;
  #lifted: TouchIndicator[] = [];
  #count = 0;

  constructor(enabled: boolean) {
    super(NO_TOUCHES, sameTouches);
    this.#enabled = enabled;
  }

  /** Read before the positions are worked out, so nothing is done for marks nobody sees. */
  get enabled(): boolean {
    return this.#enabled;
  }

  setEnabled(enabled: boolean): void {
    this.#enabled = enabled;
    if (enabled) return;
    this.#down = NO_TOUCHES;
    this.#lifted = [];
    super.set(NO_TOUCHES);
  }

  /** Takes where the fingers are now. A finger that is no longer there leaves a fading mark. */
  override set(touches: readonly TouchIndicator[]): void {
    const down = this.#enabled ? touches : touches.filter((touch) => touch.option);
    if (this.#enabled) {
      for (const mark of this.#down) {
        if (!mark.hover && !down.some((touch) => touch.id === mark.id)) this.#lift(mark);
      }
    }
    this.#down = down;
    this.#show();
  }

  #lift(mark: TouchIndicator): void {
    const lifted = { ...mark, lifted: ++this.#count };
    this.#lifted = [...this.#lifted.slice(1 - MOST_LIFTED), lifted];
    setTimeout(() => {
      this.#lifted = this.#lifted.filter((other) => other !== lifted);
      this.#show();
    }, TOUCH_FADE_MS);
  }

  #show(): void {
    super.set(this.#lifted.length ? [...this.#lifted, ...this.#down] : this.#down);
  }
}

export type StatisticsStore = LiveStore<MirrorStatisticsView | null>;

/** Compared as shown: `details` spells out every number the page displays, rounded as displayed. */
function sameStatistics(a: MirrorStatisticsView | null, b: MirrorStatisticsView | null): boolean {
  return a === b || Boolean(a && b && a.text === b.text && a.details === b.details
    && a.stall === b.stall);
}

/** The live mirror's latest statistics, or null while there are none. */
export function createStatisticsStore(): StatisticsStore {
  return new LiveStore<MirrorStatisticsView | null>(null, sameStatistics);
}
