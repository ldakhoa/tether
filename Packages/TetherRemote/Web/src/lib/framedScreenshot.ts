// Screenshot with Frame: the device's upright screenshot inside the device the mirror draws, as
// Tether's Mac app saves one. The page draws it itself, at the screenshot's own pixel scale, with
// a transparent background and no shadow, so the file is made in the browser and never on the Mac.

import { frameLayout, metalGradient } from './frame.ts';
import type { FrameLayout, FrameShape } from './frame.ts';
import type { Rect } from '../types.ts';

/** What the page knew about the device's drawing when the screenshot was taken. */
export interface ScreenshotFrame {
  shape: FrameShape;
  /** The display's size in points, in its native (unturned) orientation. */
  pointWidth: number;
  pointHeight: number;
  /** Quarter turns clockwise from native to upright, as the screenshot was taken. */
  turns: number;
}

/** Where everything lands in the framed picture, in its pixels. */
export interface FramedPicture {
  width: number;
  height: number;
  layout: FrameLayout;
  /** The model's metal colour (`#rrggbb`), drawn in place of the page's neutral metal. */
  metal?: string;
}

/** The colours the mirror draws the device in (the page's `--frame-*` custom properties). */
export interface FrameColors {
  metalTop: string;
  metalBottom: string;
  rim: string;
  glass: string;
  homeButton: string;
  homeRing: string;
  /** The page shows its dark appearance, which picks the lighter gradient for a model's colour. */
  dark?: boolean;
}

export const DEFAULT_FRAME_COLORS: FrameColors = {
  metalTop: '#96969b',
  metalBottom: '#55555a',
  rim: 'rgb(255 255 255 / 0.35)',
  glass: '#050506',
  homeButton: '#0d0d0d',
  homeRing: '#525252',
};

/**
 * The framed picture for an upright screenshot of `imageWidth` × `imageHeight` pixels, or null
 * when the screenshot does not have the display's shape (the device turned or changed display
 * since), in which case the page saves it without a frame.
 */
export function framedPicture(frame: ScreenshotFrame, imageWidth: number, imageHeight: number): FramedPicture | null {
  const { shape, pointWidth, pointHeight } = frame;
  if (!(pointWidth > 0 && pointHeight > 0 && imageWidth > 0 && imageHeight > 0)) return null;
  const turned = ((frame.turns % 4) + 4) % 4 % 2 === 1;
  const uprightWidth = turned ? pointHeight : pointWidth;
  const uprightHeight = turned ? pointWidth : pointHeight;
  if (Math.abs((imageWidth / imageHeight) / (uprightWidth / uprightHeight) - 1) > 0.02) return null;
  const scale = imageWidth / uprightWidth;
  const { insets } = shape;
  const bodyWidth = (insets.left + pointWidth + insets.right) * scale;
  const bodyHeight = (insets.top + pointHeight + insets.bottom) * scale;
  const width = Math.round(turned ? bodyHeight : bodyWidth);
  const height = Math.round(turned ? bodyWidth : bodyHeight);
  const layout = frameLayout(shape, pointWidth, pointHeight, frame.turns, width, height, 0, scale);
  if (!layout) return null;
  return shape.metal ? { width, height, layout, metal: shape.metal } : { width, height, layout };
}

/** The part of a 2D canvas context the drawing uses, so tests can record it. */
export interface FrameContext {
  fillStyle: string | CanvasGradient | CanvasPattern;
  strokeStyle: string | CanvasGradient | CanvasPattern;
  lineWidth: number;
  save(): void;
  restore(): void;
  translate(x: number, y: number): void;
  rotate(angle: number): void;
  beginPath(): void;
  roundRect(x: number, y: number, width: number, height: number, radii: number[]): void;
  ellipse(x: number, y: number, radiusX: number, radiusY: number, rotation: number, start: number, end: number): void;
  fill(): void;
  stroke(): void;
  clip(): void;
  fillRect(x: number, y: number, width: number, height: number): void;
  drawImage(image: CanvasImageSource, x: number, y: number, width: number, height: number): void;
  createLinearGradient(x0: number, y0: number, x1: number, y1: number): CanvasGradient;
}

/** Corner radii for `rect`, top-left first and clockwise, no larger than its sides allow. */
function radii(rect: Rect, corners: number[] | undefined, radius: number, inset = 0): number[] {
  const most = Math.max(0, Math.min(rect.width, rect.height) / 2);
  const four = corners && corners.length === 4 ? corners : [radius, radius, radius, radius];
  return four.map((corner) => Math.min(most, Math.max(0, corner - inset)));
}

function shrink(rect: Rect, by: number): Rect {
  return { x: rect.x + by, y: rect.y + by, width: Math.max(0, rect.width - 2 * by), height: Math.max(0, rect.height - 2 * by) };
}

/** Draws `image` (the upright screenshot) inside the device on `context`, sized as `picture`. */
export function drawFramedScreenshot(
  context: FrameContext,
  image: CanvasImageSource,
  picture: FramedPicture,
  colors: FrameColors = DEFAULT_FRAME_COLORS,
): void {
  const { layout } = picture;
  const body = layout.body;

  // The metal body, lit from the top as the mirror's CSS gradient (170°) is.
  const angle = (170 * Math.PI) / 180;
  const half = (Math.abs(body.width * Math.sin(angle)) + Math.abs(body.height * Math.cos(angle))) / 2;
  const centreX = body.x + body.width / 2;
  const centreY = body.y + body.height / 2;
  const gradient = context.createLinearGradient(
    centreX - Math.sin(angle) * half, centreY + Math.cos(angle) * half,
    centreX + Math.sin(angle) * half, centreY - Math.cos(angle) * half,
  );
  const metal = picture.metal ? metalGradient(picture.metal, colors.dark ?? false) : null;
  gradient.addColorStop(0, metal?.top ?? colors.metalTop);
  gradient.addColorStop(1, metal?.bottom ?? colors.metalBottom);
  context.beginPath();
  context.roundRect(body.x, body.y, body.width, body.height, radii(body, layout.bodyCorners, layout.bodyRadius));
  context.fillStyle = gradient;
  context.fill();
  // The rim: one CSS pixel at the mirror's size, the same share of the body here.
  const rim = Math.max(1, layout.scale / 2);
  const rimRect = shrink(body, rim / 2);
  context.beginPath();
  context.roundRect(rimRect.x, rimRect.y, rimRect.width, rimRect.height, radii(body, layout.bodyCorners, layout.bodyRadius, rim / 2));
  context.strokeStyle = colors.rim;
  context.lineWidth = rim;
  context.stroke();

  // The glass inside the band.
  const glass = shrink(body, layout.band);
  context.beginPath();
  context.roundRect(glass.x, glass.y, glass.width, glass.height, radii(body, layout.bodyCorners, layout.bodyRadius, layout.band));
  context.fillStyle = colors.glass;
  context.fill();

  // The screen, clipped to its rounded corners.
  const screen = layout.screen;
  context.save();
  context.beginPath();
  context.roundRect(screen.x, screen.y, screen.width, screen.height, radii(screen, layout.screenCorners, layout.screenRadius));
  context.clip();
  context.drawImage(image, screen.x, screen.y, screen.width, screen.height);
  context.restore();

  if (layout.cutout && layout.cutoutKind) {
    // The cutout is placed unturned around its centre and turned there, as the mirror's CSS does.
    const cutout = layout.cutout;
    const width = cutout.width;
    const height = cutout.height;
    context.save();
    context.translate(cutout.x + width / 2, cutout.y + height / 2);
    if (layout.turns) context.rotate((layout.turns * Math.PI) / 2);
    context.beginPath();
    if (layout.cutoutKind === 'punch-hole') {
      context.ellipse(0, 0, width / 2, height / 2, 0, 0, 2 * Math.PI);
    } else if (layout.cutoutKind === 'island') {
      const round = Math.min(width, height) / 2;
      context.roundRect(-width / 2, -height / 2, width, height, [round, round, round, round]);
    } else {
      // A notch hangs from the screen's top edge, rounded where it meets the screen.
      const round = Math.min(height * 0.62, width * 0.24);
      context.roundRect(-width / 2, -height / 2, width, height, [0, 0, round, round]);
    }
    context.fillStyle = '#000000';
    context.fill();
    context.restore();
  }

  if (layout.homeButton) {
    const button = layout.homeButton;
    context.beginPath();
    context.ellipse(button.x + button.width / 2, button.y + button.height / 2, button.width / 2, button.height / 2, 0, 0, 2 * Math.PI);
    context.fillStyle = colors.homeButton;
    context.fill();
    context.strokeStyle = colors.homeRing;
    context.lineWidth = Math.max(1, layout.scale / 2);
    context.stroke();
  }

  if (layout.hinge && layout.hingeKind) {
    const hinge = layout.hinge;
    if (layout.hingeKind === 'crease') {
      context.fillStyle = 'rgb(0 0 0 / 0.28)';
      context.fillRect(hinge.x, hinge.y, hinge.width, hinge.height);
    } else {
      const round = Math.min(hinge.width, hinge.height) / 2;
      context.beginPath();
      context.roundRect(hinge.x, hinge.y, hinge.width, hinge.height, [round, round, round, round]);
      context.fillStyle = colors.metalBottom;
      context.fill();
    }
  }
}

/** Whether the page shows its dark appearance, from the root's `color-scheme`. */
function pageIsDark(colorScheme: string | undefined): boolean {
  const schemes = (colorScheme ?? '').split(/\s+/);
  if (schemes.includes('dark') && !schemes.includes('light')) return true;
  if (schemes.includes('light') && !schemes.includes('dark')) return false;
  return typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches;
}

/** The mirror's device colours as the page's style sheet sets them now (light or dark). */
export function currentFrameColors(): FrameColors {
  const style = getComputedStyle(document.documentElement);
  const read = (name: string, fallback: string) => style.getPropertyValue(name).trim() || fallback;
  return {
    metalTop: read('--frame-metal-top', DEFAULT_FRAME_COLORS.metalTop),
    metalBottom: read('--frame-metal-bottom', DEFAULT_FRAME_COLORS.metalBottom),
    rim: read('--frame-rim', DEFAULT_FRAME_COLORS.rim),
    glass: read('--frame-glass', DEFAULT_FRAME_COLORS.glass),
    homeButton: read('--frame-home-button', DEFAULT_FRAME_COLORS.homeButton),
    homeRing: read('--frame-home-ring', DEFAULT_FRAME_COLORS.homeRing),
    dark: pageIsDark(style.colorScheme),
  };
}

/** The screenshot `png` inside its device, as a PNG; null when it cannot be framed. */
export async function framedScreenshotPNG(png: Blob, frame: ScreenshotFrame): Promise<Blob | null> {
  const image = await createImageBitmap(png);
  try {
    const picture = framedPicture(frame, image.width, image.height);
    if (!picture) return null;
    const canvas = document.createElement('canvas');
    canvas.width = picture.width;
    canvas.height = picture.height;
    const context = canvas.getContext('2d');
    if (!context) return null;
    drawFramedScreenshot(context, image, picture, currentFrameColors());
    return await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'));
  } finally {
    image.close();
  }
}
