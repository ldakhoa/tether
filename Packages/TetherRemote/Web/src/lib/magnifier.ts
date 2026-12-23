// The Magnifier design tool, as in Tether on the Mac: a loupe follows the pointer over the
// mirrored screen and shows the device pixels under it enlarged, with the colour of the centre
// pixel and its position. Clicking copies that colour's sRGB hex code.
//
// The pixels come from the decoded frame the page draws (one canvas pixel per device pixel,
// upright), not from the scaled picture on the page, so the loupe shows what the device drew at
// any zoom.

import type { Point, Rect, Size } from '../types.ts';

/** The loupe's side, in CSS pixels. */
export const LOUPE_SIDE = 156;
/** Device pixels across the loupe at each zoom level, fewest (most enlarged) first. Odd, so one
 *  pixel sits in the middle. */
export const LOUPE_CELL_COUNTS = [9, 13, 19, 27] as const;
export const LOUPE_DEFAULT_ZOOM = 1;
/** Space between the pointer and the loupe. */
export const LOUPE_POINTER_GAP = 18;
export const LOUPE_INFO_GAP = 6;
/** How far past the screen's edge the loupe may sit, over the drawn device. */
export const LOUPE_OVERHANG = 40;
/** Grid lines between pixels only when the pixels are at least this big. */
const MINIMUM_GRID_CELL = 8;

export function clampZoom(level: number): number {
  return Math.min(Math.max(Math.round(level), 0), LOUPE_CELL_COUNTS.length - 1);
}

export interface LoupeLayout {
  cellCount: number;
  cellSize: number;
  showsGridLines: boolean;
}

export function loupeLayout(zoomLevel: number): LoupeLayout {
  const cellCount = LOUPE_CELL_COUNTS[clampZoom(zoomLevel)];
  const cellSize = LOUPE_SIDE / cellCount;
  return { cellCount, cellSize, showsGridLines: cellSize >= MINIMUM_GRID_CELL };
}

/**
 * Where something of `size` goes: below and to the right of the pointer, moved to the other side
 * of it when it would run past `area`'s right or bottom edge, then kept inside `area` as far as it
 * fits. Top-left origin.
 */
export function loupeFrame(size: Size, pointer: Point, area: Rect): Rect {
  let x = pointer.x + LOUPE_POINTER_GAP;
  let y = pointer.y + LOUPE_POINTER_GAP;
  if (x + size.width > area.x + area.width) x = pointer.x - LOUPE_POINTER_GAP - size.width;
  if (y + size.height > area.y + area.height) y = pointer.y - LOUPE_POINTER_GAP - size.height;
  x = Math.max(area.x, Math.min(x, area.x + area.width - size.width));
  y = Math.max(area.y, Math.min(y, area.y + area.height - size.height));
  return { x, y, width: size.width, height: size.height };
}

/**
 * The upright device pixel under a point on the page, or null off the screen. `screen` is where
 * the screen is drawn on the page and `pixels` the frame's upright size.
 */
export function pixelAt(point: Point, screen: Rect, pixels: Size): Point | null {
  if (!(screen.width > 0 && screen.height > 0 && pixels.width > 0 && pixels.height > 0)) return null;
  // Multiplied first: a pointer is often exactly between two pixels, where a rounded quotient could
  // fall on the wrong side.
  const x = ((point.x - screen.x) * pixels.width) / screen.width;
  const y = ((point.y - screen.y) * pixels.height) / screen.height;
  if (x < 0 || y < 0 || x > pixels.width || y > pixels.height) return null;
  return { x: Math.min(pixels.width - 1, Math.floor(x)), y: Math.min(pixels.height - 1, Math.floor(y)) };
}

/** The middle of a device pixel on the page. */
export function pagePointOfPixel(pixel: Point, screen: Rect, pixels: Size): Point {
  return {
    x: screen.x + ((pixel.x + 0.5) / pixels.width) * screen.width,
    y: screen.y + ((pixel.y + 0.5) / pixels.height) * screen.height,
  };
}

/** Moves a pixel by whole pixels, staying on the screen; from the middle when there is none. */
export function nudgePixel(pixel: Point | null, dx: number, dy: number, pixels: Size): Point {
  const start = pixel ?? { x: Math.floor(pixels.width / 2), y: Math.floor(pixels.height / 2) };
  return {
    x: Math.min(Math.max(start.x + dx, 0), pixels.width - 1),
    y: Math.min(Math.max(start.y + dy, 0), pixels.height - 1),
  };
}

/** A length as the Mac's measurements write it: at most two decimals, no trailing zeros. */
export function formatMeasure(value: number): string {
  const rounded = Math.round(value * 100) / 100;
  if (Number.isInteger(rounded)) return String(rounded);
  return rounded.toFixed(2).replace(/0+$/, '');
}

/** "195.5, 422.17 pt · 586, 1266 px": the centre of the pixel in points, then the pixel. */
export function positionText(pixel: Point, pointsPerPixel: Size): string {
  const x = (pixel.x + 0.5) * pointsPerPixel.width;
  const y = (pixel.y + 0.5) * pointsPerPixel.height;
  return `${formatMeasure(x)}, ${formatMeasure(y)} pt · ${pixel.x}, ${pixel.y} px`;
}

// MARK: Colours

export interface RGB {
  red: number;
  green: number;
  blue: number;
}

/** "#3478F6", from 8-bit sRGB channels. */
export function hexColor({ red, green, blue }: RGB): string {
  return '#' + [red, green, blue].map((value) => Math.round(value).toString(16).padStart(2, '0')).join('').toUpperCase();
}

/** "RGB 52 120 246". */
export function rgbText({ red, green, blue }: RGB): string {
  return `RGB ${red} ${green} ${blue}`;
}

/** "HSB 217° 79% 96%", from the sRGB colour. */
export function hsbText({ red, green, blue }: RGB): string {
  const r = red / 255;
  const g = green / 255;
  const b = blue / 255;
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const delta = max - min;
  let hue = 0;
  if (delta > 0) {
    if (max === r) hue = ((g - b) / delta) % 6;
    else if (max === g) hue = (b - r) / delta + 2;
    else hue = (r - g) / delta + 4;
    hue *= 60;
    if (hue < 0) hue += 360;
  }
  const saturation = max === 0 ? 0 : delta / max;
  return `HSB ${Math.round(hue) % 360}° ${Math.round(saturation * 100)}% ${Math.round(max * 100)}%`;
}

/** "P3 0.267 0.471 0.929": the sRGB colour in Display P3, as SwiftUI's `Color(.displayP3, …)` takes it. */
export function displayP3Text(color: RGB): string {
  const linear = [color.red, color.green, color.blue].map((value) => {
    const c = value / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  // Linear sRGB to linear Display P3 (both D65).
  const matrix = [
    [0.8224621, 0.177538, 0],
    [0.0331941, 0.9668058, 0],
    [0.0170827, 0.0723974, 0.9105199],
  ];
  const p3 = matrix.map((row) => row[0] * linear[0] + row[1] * linear[1] + row[2] * linear[2]).map((c) => {
    const clipped = Math.min(Math.max(c, 0), 1);
    return clipped <= 0.0031308 ? clipped * 12.92 : 1.055 * clipped ** (1 / 2.4) - 0.055;
  });
  return `P3 ${p3.map((c) => c.toFixed(3)).join(' ')}`;
}

/** What the magnifier shows under the hex code ("Also Show"). */
export type MagnifierDetail = 'none' | 'rgb' | 'hsb' | 'displayP3';

export const MAGNIFIER_DETAILS: ReadonlyArray<{ value: MagnifierDetail; label: string }> = [
  { value: 'none', label: 'Hex Only' },
  { value: 'rgb', label: 'RGB' },
  { value: 'hsb', label: 'HSB' },
  { value: 'displayP3', label: 'Display P3' },
];

export function detailText(detail: MagnifierDetail, color: RGB): string | null {
  switch (detail) {
    case 'rgb': return rgbText(color);
    case 'hsb': return hsbText(color);
    case 'displayP3': return displayP3Text(color);
    default: return null;
  }
}

export function parseDetail(value: string | null | undefined): MagnifierDetail {
  return MAGNIFIER_DETAILS.some((detail) => detail.value === value) ? value as MagnifierDetail : 'rgb';
}

// MARK: Recent colours

/** How many picked colours the Recent row keeps. */
export const RECENT_COLOR_LIMIT = 8;

/** The colours in a stored list, newest first: comma-separated `#RRGGBB`. */
export function recentColors(stored: string | null | undefined): string[] {
  return (stored ?? '').split(',').filter((hex) => /^#[0-9A-F]{6}$/i.test(hex));
}

/** The stored list with `hex` first, once, and at most the limit. */
export function addingRecentColor(hex: string, stored: string | null | undefined): string {
  const colors = recentColors(stored).filter((entry) => entry !== hex);
  colors.unshift(hex);
  return colors.slice(0, RECENT_COLOR_LIMIT).join(',');
}

export const RECENT_COLORS_KEY = 'tether.remote.recentColors';
export const MAGNIFIER_DETAIL_KEY = 'tether.remote.magnifierDetail';

/** Reads a per-browser preference, or null where storage is unavailable. */
export function readPreference(key: string): string | null {
  try {
    return globalThis.localStorage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

export function savePreference(key: string, value: string): void {
  try {
    globalThis.localStorage?.setItem(key, value);
  } catch {
    // Private windows may refuse storage; the setting then lasts only this visit.
  }
  globalThis.dispatchEvent?.(new CustomEvent('tether-preference', { detail: key }));
}
