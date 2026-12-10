// Picking a web element by pointing at the mirrored screen, as the Mac app's element picker does:
// hovering outlines what is under the pointer, a click chooses it.

import type { Point, Rect } from '../types.ts';
import { parseWebElementFrame } from './simulatorTools.ts';

export interface PickedElement {
  /** A CSS selector that finds the element again, or an empty string when the reply names none. */
  selector: string;
  /** Where the element is on the screen, in the device's points. */
  frame: Rect | null;
}

/** What `inspect_webview_element` says about the element at a point. */
export function parsePickedElement(text: string): PickedElement {
  // The last such line: the lines before it hold the page's own title, which may break lines.
  const selector = Array.from(text.matchAll(/^selector: (.+)$/gm)).at(-1)?.[1] ?? '';
  return { selector, frame: parseWebElementFrame(text) };
}

export interface HoverQueue {
  /** The pointer is over `point` of the screen, or has left it (null). */
  move: (point: Point | null) => void;
  /** Nothing more is asked or shown. */
  stop: () => void;
}

/**
 * Asks about the point under the pointer, one request at a time: while one is on its way only the
 * latest point waits. An answer that arrives after the pointer left is dropped.
 */
export function hoverQueue<Reply>(
  ask: (point: Point) => Promise<Reply>,
  show: (reply: Reply | null, failure?: unknown) => void,
): HoverQueue {
  let waiting: Point | null = null;
  let asked = '';
  let running = false;
  let stopped = false;
  let visit = 0;

  const drain = async () => {
    running = true;
    while (waiting && !stopped) {
      const point = waiting;
      const current = visit;
      waiting = null;
      try {
        const reply = await ask(point);
        if (current === visit && !stopped) show(reply);
      } catch (failure) {
        if (current === visit && !stopped) show(null, failure);
      }
    }
    running = false;
  };

  return {
    move(point) {
      if (stopped) return;
      if (!point) {
        waiting = null;
        asked = '';
        visit += 1;
        show(null);
        return;
      }
      const rounded = { x: Math.round(point.x), y: Math.round(point.y) };
      const key = `${rounded.x},${rounded.y}`;
      if (key === asked) return;
      asked = key;
      waiting = rounded;
      if (!running) void drain();
    },
    stop() {
      stopped = true;
      waiting = null;
    },
  };
}
