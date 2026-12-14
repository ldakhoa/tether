// The pure functions the page takes from the protocol module, in TypeScript, for the demo build,
// which leaves the 500 KB WebAssembly module out. They follow `tether-remote/src/geometry.rs` and
// `tether-remote-wasm/src/lib.rs` line for line; `Tests/Web/web-demo.test.ts` checks them against
// the WebAssembly build.

import type { Orientation, Point, Rect, Size } from '../types.ts';

const ORIENTATIONS: readonly Orientation[] = ['portrait', 'landscapeLeft', 'portraitUpsideDown', 'landscapeRight'];

function checked(orientation: Orientation): Orientation {
  if (!ORIENTATIONS.includes(orientation)) throw new Error(`unknown orientation ${String(orientation)}`);
  return orientation;
}

function isLandscape(orientation: Orientation): boolean {
  return orientation === 'landscapeLeft' || orientation === 'landscapeRight';
}

/** Clockwise quarter turns that make the native picture upright. */
export function quarterTurns(orientation: Orientation): number {
  switch (checked(orientation)) {
    case 'portrait': return 0;
    case 'landscapeRight': return 1;
    case 'portraitUpsideDown': return 2;
    case 'landscapeLeft': return 3;
  }
}

/** The orientation after turning the device a quarter turn counter-clockwise. */
export function rotatedLeft(orientation: Orientation): Orientation {
  switch (checked(orientation)) {
    case 'portrait': return 'landscapeLeft';
    case 'landscapeLeft': return 'portraitUpsideDown';
    case 'portraitUpsideDown': return 'landscapeRight';
    case 'landscapeRight': return 'portrait';
  }
}

/** The orientation after turning the device a quarter turn clockwise. */
export function rotatedRight(orientation: Orientation): Orientation {
  switch (checked(orientation)) {
    case 'portrait': return 'landscapeRight';
    case 'landscapeRight': return 'portraitUpsideDown';
    case 'portraitUpsideDown': return 'landscapeLeft';
    case 'landscapeLeft': return 'portrait';
  }
}

/** The device's size as it looks now: the native (portrait) size, turned for landscape. */
export function uprightSize(width: number, height: number, orientation: Orientation): Size {
  return isLandscape(checked(orientation)) ? { width: height, height: width } : { width, height };
}

/** The normalised native point under a normalised point of the upright picture. */
export function uprightToNative({ x, y }: Point, orientation: Orientation): Point {
  switch (checked(orientation)) {
    case 'portrait': return { x, y };
    case 'landscapeRight': return { x: y, y: 1 - x };
    case 'portraitUpsideDown': return { x: 1 - x, y: 1 - y };
    case 'landscapeLeft': return { x: 1 - y, y: x };
  }
}

/** Where a normalised native point appears in the upright picture. */
export function nativeToUpright({ x, y }: Point, orientation: Orientation): Point {
  switch (checked(orientation)) {
    case 'portrait': return { x, y };
    case 'landscapeRight': return { x: 1 - y, y: x };
    case 'portraitUpsideDown': return { x: 1 - x, y: 1 - y };
    case 'landscapeLeft': return { x: y, y: 1 - x };
  }
}

/** The largest rectangle of `content`'s aspect ratio centred in `container`. */
export function aspectFit(content: Size, container: Size): Rect {
  if (content.width <= 0 || content.height <= 0 || container.width <= 0 || container.height <= 0) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  const scale = Math.min(container.width / content.width, container.height / content.height);
  const width = content.width * scale;
  const height = content.height * scale;
  return { x: (container.width - width) / 2, y: (container.height - height) / 2, width, height };
}

/** Where the upright picture of a device sits, aspect-fitted, in a view. */
export function pictureFrame(
  nativeWidth: number,
  nativeHeight: number,
  orientation: Orientation,
  viewWidth: number,
  viewHeight: number,
): Rect {
  return aspectFit(uprightSize(nativeWidth, nativeHeight, orientation),
    { width: viewWidth, height: viewHeight });
}

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));

/**
 * A point in a view as normalised native coordinates (0…1 across the portrait screen). Without
 * `clamped`, a point beside the picture gives `undefined`; with it, the point is pulled to the
 * picture's edge.
 */
export function viewToNative(
  x: number,
  y: number,
  viewWidth: number,
  viewHeight: number,
  nativeWidth: number,
  nativeHeight: number,
  orientation: Orientation,
  clamped: boolean,
): Point | undefined {
  if (nativeWidth <= 0 || nativeHeight <= 0) return undefined;
  const picture = pictureFrame(nativeWidth, nativeHeight, orientation, viewWidth, viewHeight);
  if (!clamped) {
    const onPicture = x >= picture.x && y >= picture.y && x <= picture.x + picture.width
      && y <= picture.y + picture.height && picture.width > 0;
    if (!onPicture) return undefined;
  }
  if (picture.width <= 0 || picture.height <= 0) return undefined;
  const upright = {
    x: clamp01((x - picture.x) / picture.width),
    y: clamp01((y - picture.y) / picture.height),
  };
  return uprightToNative(upright, orientation);
}

/** The digits of a typed pairing code. */
export function normalizeCode(input: string): string {
  return input.replace(/[^0-9]/g, '');
}
