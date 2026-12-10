// The Accessibility tab's screen-reader navigator without the DOM: reading `describe_ui` with
// `reading_order`, and moving through it as the Mac's AccessibilityModel does. Checked under Node
// by Tests/Web/web-reading-order.test.ts; drawn by components/ReadingOrder.tsx.

import { parseJSON } from './tools.ts';
import type { Point, Rect, RemoteResult, Size } from '../types.ts';

/** One element the screen reader stops on, and what it says there. */
export interface ReadingStop {
  announcement: string;
  label: string | null;
  value: string | null;
  traits: string[];
  hint: string | null;
  heading: boolean;
  frame: Rect;
  /** Where the screen reader's double tap lands. */
  activationPoint: Point;
}

export interface ReadingOrder {
  screen: Size;
  /** "VoiceOver" or "TalkBack". */
  reader: string;
  stops: ReadingStop[];
  omitted: number;
}

const text = (value: unknown): string | null => (typeof value === 'string' && value ? value : null);
const number = (value: unknown): number => Number(value) || 0;

export function parseReadingOrder(result: RemoteResult): ReadingOrder {
  const data = parseJSON<Record<string, any>>(result, 'reading order');
  if (!data || !Array.isArray(data.stops) || !data.screen) {
    throw new Error('Tether sent a reading order the page cannot read.');
  }
  return {
    screen: { width: number(data.screen.width), height: number(data.screen.height) },
    reader: text(data.reader) ?? 'VoiceOver',
    omitted: number(data.omitted),
    stops: data.stops.map((stop: Record<string, any>): ReadingStop => ({
      announcement: text(stop.announcement) ?? '',
      label: text(stop.label),
      value: text(stop.value),
      traits: Array.isArray(stop.traits) ? stop.traits.map(String) : [],
      hint: text(stop.hint),
      heading: stop.heading === true,
      frame: {
        x: number(stop.frame?.x), y: number(stop.frame?.y),
        width: number(stop.frame?.width), height: number(stop.frame?.height),
      },
      activationPoint: { x: number(stop.activation_point?.x), y: number(stop.activation_point?.y) },
    })),
  };
}

export type ReadingMove = 'first' | 'previousHeading' | 'previous' | 'next' | 'nextHeading' | 'last';

/** Where `move` leads from `index` (null for nowhere yet); `index` itself when it leads nowhere. */
export function movedIndex(stops: readonly ReadingStop[], index: number | null, move: ReadingMove): number | null {
  if (stops.length === 0) return null;
  const last = stops.length - 1;
  switch (move) {
    case 'first':
      return 0;
    case 'last':
      return last;
    case 'next':
      return index === null ? 0 : Math.min(index + 1, last);
    case 'previous':
      return index === null ? last : Math.max(index - 1, 0);
    case 'nextHeading': {
      const found = stops.findIndex((stop, at) => at > (index ?? -1) && stop.heading);
      return found < 0 ? index : found;
    }
    case 'previousHeading': {
      for (let at = (index ?? stops.length) - 1; at >= 0; at -= 1) if (stops[at].heading) return at;
      return index;
    }
  }
}

/** Where to be after reading the screen again: on the same element when it is still there. */
export function keptIndex(stops: readonly ReadingStop[], previous: ReadingStop | null): { index: number | null; same: boolean } {
  if (previous) {
    const found = stops.findIndex((stop) => stop.label === previous.label
      && stop.frame.x === previous.frame.x && stop.frame.y === previous.frame.y
      && stop.frame.width === previous.frame.width && stop.frame.height === previous.frame.height);
    if (found >= 0) return { index: found, same: true };
  }
  return { index: stops.length > 0 ? 0 : null, same: false };
}

export type ReadingKey = ReadingMove | 'activate' | 'refresh';

/** What a key does while the navigator has the focus, as on the Mac; null for a key it leaves. */
export function readingKey(event: { key: string; metaKey?: boolean; ctrlKey?: boolean; altKey?: boolean }): ReadingKey | null {
  if (event.metaKey || event.ctrlKey || event.altKey) return null;
  switch (event.key) {
    case 'ArrowRight': return 'next';
    case 'ArrowLeft': return 'previous';
    case 'ArrowDown': return 'nextHeading';
    case 'ArrowUp': return 'previousHeading';
    case 'Home': return 'first';
    case 'End': return 'last';
    case 'Enter':
    case ' ': return 'activate';
    case 'r':
    case 'R': return 'refresh';
    default: return null;
  }
}
