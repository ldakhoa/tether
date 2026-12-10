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
  return a.length === b.length
    && a.every((touch, index) => touch.id === b[index].id && touch.x === b[index].x && touch.y === b[index].y);
}

/** Where Show Touches draws its rings. While it is off the store stays empty and tells no one. */
export class TouchStore extends LiveStore<readonly TouchIndicator[]> {
  #enabled: boolean;

  constructor(enabled: boolean) {
    super(NO_TOUCHES, sameTouches);
    this.#enabled = enabled;
  }

  /** Read before the positions are worked out, so nothing is done for rings nobody sees. */
  get enabled(): boolean {
    return this.#enabled;
  }

  setEnabled(enabled: boolean): void {
    this.#enabled = enabled;
    if (!enabled) super.set(NO_TOUCHES);
  }

  override set(touches: readonly TouchIndicator[]): void {
    if (this.#enabled) super.set(touches);
  }
}

export type StatisticsStore = LiveStore<MirrorStatisticsView | null>;

/** Compared as shown: `details` spells out every number the page displays, rounded as displayed. */
function sameStatistics(a: MirrorStatisticsView | null, b: MirrorStatisticsView | null): boolean {
  return a === b || Boolean(a && b && a.text === b.text && a.details === b.details);
}

/** The live mirror's latest statistics, or null while there are none. */
export function createStatisticsStore(): StatisticsStore {
  return new LiveStore<MirrorStatisticsView | null>(null, sameStatistics);
}
