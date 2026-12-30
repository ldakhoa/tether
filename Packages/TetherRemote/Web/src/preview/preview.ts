import { BARE_SHAPE, frameLayout, frameShape, placeholderScreenSize } from '../lib/frame.ts';
import type { DraftReviewNote } from '../lib/review.ts';
import type { Size } from '../types.ts';

export interface Source {
  kind: 'swift' | 'html' | 'demo';
  name: string;
  build: string;
  reviewToken: string | null;
}

export type DeviceSize = 'phone' | 'tablet';
export interface Sheet {
  viewport: Size;
  layout: string;
  notes: DraftReviewNote[];
}

// The runner accepts these display hints. Neither an address nor an app identifier
// can change in response to a message from the sandbox.
export function displaySearch(layout: string): string {
  const params = new URLSearchParams(layout);
  const accepted = new URLSearchParams();
  for (const key of ['device', 'orientation', 'fold', 'zoom']) {
    const value = params.get(key);
    if (value && /^[a-zA-Z0-9_.-]{1,48}$/.test(value)) accepted.set(key, value);
  }
  return accepted.size ? '?' + accepted.toString() : '';
}

export function reloadSearch(event: Pick<MessageEvent, 'source' | 'origin' | 'data'>,
  viewer: Window | null, userActive: boolean): string | null {
  if (!viewer || event.source !== viewer || event.origin !== 'null' || !userActive) return null;
  const message = event.data;
  if (message?.type !== 'swift-preview:device' || message.reload !== true
    || typeof message.layout !== 'string' || message.layout.length > 256) return null;
  return displaySearch(message.layout);
}

// Swift previews include their own device picker and bezel. Give that viewer the
// whole stage. A standalone app instead gets the same body and fit as the mirror.
export function layoutFor(view: Size, device: DeviceSize | null, landscape: boolean,
  frame: boolean, zoom: number | null, locked: Size | null) {
  const native = device ? placeholderScreenSize({ platform: device === 'phone' ? 'ios' : 'ipadOs' }) : locked ?? view;
  const framed = device && frame;
  const shape = framed ? frameShape(device === 'phone' ? 'phoneWithIsland' : 'tablet', native.width, native.height) : BARE_SHAPE;
  const turns = device && landscape ? 1 : 0;
  const viewport = turns ? { width: native.height, height: native.width } : native;
  const layout = frameLayout(shape, native.width, native.height, turns, view.width, view.height,
    device ? (frame ? 16 : 8) : 0, zoom);
  return { viewport, layout };
}

export function reviewDocument(source: Source, sheets: Sheet[]) {
  return {
    name: source.name, kind: source.kind, build: source.build,
    coordinates: 'CSS pixels from the top left of the preview viewport',
    notes: sheets.flatMap(({ viewport, layout, notes }) =>
      notes.map(note => ({ viewport, layout, ...note }))),
  };
}
