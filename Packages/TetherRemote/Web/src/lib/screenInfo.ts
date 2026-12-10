// The Info tab's Screen row. The stream says the display's size in points, but its pixels are
// whatever the host scaled the video to; a screenshot has the display's own.

import type { Device, Size } from '../types.ts';

/** The size a PNG states in its header, or null for anything else. */
export function pngSize(png: Uint8Array): Size | null {
  const signature = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  if (png.length < 24 || signature.some((byte, index) => png[index] !== byte)) return null;
  const header = new DataView(png.buffer, png.byteOffset, png.byteLength);
  const width = header.getUint32(16);
  const height = header.getUint32(20);
  return width && height ? { width, height } : null;
}

/**
 * A screenshot's pixels the way round the display's points are, since a screenshot is upright and
 * the points are the unturned display's. Null when the two are not of the same display, as just
 * after a foldable changes which one is in use.
 */
export function displayPixels(picture: Size, points: Size): Size | null {
  const turned = (picture.width > picture.height) !== (points.width > points.height);
  const pixels = turned ? { width: picture.height, height: picture.width } : picture;
  const shape = (pixels.width / pixels.height) / (points.width / points.height);
  return Math.abs(shape - 1) < 0.02 ? pixels : null;
}

/** "402 × 874 pt, 1206 × 2622 px, @3x", as the Mac's Info pane writes it. */
export function formatScreen(platform: Device['platform'], points: Size, pixels: Size | null): string {
  const android = platform === 'android';
  const measure = (size: Size, unit: string) =>
    `${Math.round(size.width)} × ${Math.round(size.height)} ${unit}`;
  const parts = [measure(points, android ? 'dp' : 'pt')];
  if (pixels) {
    const scale = Math.max(pixels.width, pixels.height) / Math.max(points.width, points.height);
    parts.push(measure(pixels, 'px'),
      android ? `${Math.round(scale * 160)} dpi` : `@${Math.round(scale * 100) / 100}x`);
  }
  return parts.join(', ');
}
