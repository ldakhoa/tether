import { APPLE_FOLDABLE_COVER_SIZE, BARE_SHAPE, frameLayout, frameShape, placeholderScreenSize } from '../lib/frame.ts';
import type { DraftReviewNote } from '../lib/review.ts';
import type { Size } from '../types.ts';

export interface Source {
  kind: 'swift' | 'html' | 'demo';
  name: string;
  build: string;
  reviewToken: string | null;
  screenToken?: string;
  /** Tether sizes the SwiftUI window and the browser delivers input directly. */
  swiftWindow?: boolean;
  /** The source is followed, and the app comes in parts: to its frame (followEdits.ts) or to the server's browser. */
  follows?: boolean;
  /** Names the edits that belong to this page, among those its database has (swiftui/hot/share.py). */
  share?: string;
  agent?: { command: string; address: string };
  device?: DeviceSize;
}

export function runnerControls(source: Source) {
  return source.kind === 'swift' && !source.swiftWindow;
}

export type DeviceSize = 'phone' | 'tablet' | 'duo';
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

export function viewerChange(event: Pick<MessageEvent, 'source' | 'origin' | 'data'>,
  viewer: Window | null, userActive: boolean) {
  if (!viewer || event.source !== viewer || event.origin !== 'null') return null;
  const message = event.data;
  if (message?.type !== 'swift-preview:device' || typeof message.reload !== 'boolean'
    || typeof message.layout !== 'string' || message.layout.length > 256) return null;
  // The viewer reports a change as soon as the user selects a display. A
  // relaunch additionally requires a user gesture in this window or the frame.
  if (message.reload && !userActive) return null;
  return { reload: message.reload as boolean, search: displaySearch(message.layout) };
}

// Give the complete Swift runner the whole stage. For a window or a standalone
// app, Tether fits the selected device around it.
export function layoutFor(view: Size, device: DeviceSize | null, landscape: boolean,
  frame: boolean, zoom: number | null, locked: Size | null, folded = false) {
  const duo = device === 'duo';
  // Tether's Duo inner display is 951 × 669 when open in landscape. The native
  // geometry is portrait so the hinge and asymmetric cover radii rotate with it.
  const native = duo ? (folded ? APPLE_FOLDABLE_COVER_SIZE : { width: 669, height: 951 })
    : device ? placeholderScreenSize({ platform: device === 'phone' ? 'ios' : 'ipadOs' }) : locked ?? view;
  const framed = device && frame;
  const family = duo ? (folded ? 'foldableCover' : 'foldableInner') : device === 'phone' ? 'phoneWithIsland' : 'tablet';
  const shape = framed ? frameShape(family, native.width, native.height) : BARE_SHAPE;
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
