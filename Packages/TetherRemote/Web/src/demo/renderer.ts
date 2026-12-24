// Draws what a demo device's screen shows: the screenshot for Lakeside's current screen, with
// what changes on it drawn over it (a pressed row or the agreed rules, copied from a cut of their
// own capture; the heart once saved, a busy button, the text typed into the sign-in form, its error
// line), turned the way the device is held, and encoded as the JPEG frames of the page's MJPEG
// decoder or as a PNG screenshot.

import type { Orientation } from '../types.ts';
import { uprightToNative } from './geometry.ts';
import { SIGN_IN_ERRORS, placeOf, targetBox, type AppState } from './lakeside.ts';
import { FLOW, PICTURE_SCALE, type Appearance, type Box, type Layout, type PictureName, type ScreenName } from './screens.ts';

/**
 * Pixels per point of what the renderer draws: the pictures' own, so nothing is drawn coarser than
 * the screenshots are. Everything below is placed in points.
 */
const DENSITY = PICTURE_SCALE;

export interface View {
  layout: Layout;
  appearance: Appearance;
  state: AppState;
  /** Milliseconds since a busy screen began, for its spinner. */
  busyMs: number;
  /** The platform, for the spinner's look. */
  platform: 'ios' | 'android';
  /** A foldable's other display (the cover display while the inner one is in use, and back). */
  otherDisplay?: Layout;
  /** A change of screen under way: the screen it comes from, and how far it has faded in (0–1). */
  transition?: { from: View; progress: number };
  /** Visitor guidance belongs only to the live picture, never a screenshot or review. */
  hintOpacity?: number;
  /** A passcode prompt over the app, with this many digits entered. */
  prompt?: { title: string; digits: number };
}

type Canvas = OffscreenCanvas | HTMLCanvasElement;
type Context = OffscreenCanvasRenderingContext2D | CanvasRenderingContext2D;

function makeCanvas(width: number, height: number): Canvas {
  if (typeof OffscreenCanvas !== 'undefined') return new OffscreenCanvas(width, height);
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  return canvas;
}

function context(canvas: Canvas): Context {
  const ctx = canvas.getContext('2d', { willReadFrequently: false }) as Context | null;
  if (!ctx) throw new Error('This browser cannot draw the demo’s screens.');
  return ctx;
}

async function encode(canvas: Canvas, type: string, quality?: number): Promise<Uint8Array> {
  const blob = 'convertToBlob' in canvas
    ? await canvas.convertToBlob({ type, quality })
    : await new Promise<Blob>((resolve, reject) => {
      canvas.toBlob((result) => (result ? resolve(result) : reject(new Error('The picture could not be encoded.'))), type, quality);
    });
  return new Uint8Array(await blob.arrayBuffer());
}

const pictures = new Map<string, Promise<ImageBitmap>>();

/** Loads a screenshot once. */
export function loadPicture(url: URL): Promise<ImageBitmap> {
  let loading = pictures.get(url.href);
  if (!loading) {
    loading = fetch(url).then((response) => {
      if (!response.ok) throw new Error(`A screen of the demo could not be loaded (HTTP ${response.status}).`);
      return response.blob();
    }).then((blob) => createImageBitmap(blob));
    pictures.set(url.href, loading);
    // A failed load may be tried again.
    loading.catch(() => pictures.delete(url.href));
  }
  return loading;
}

function pictureURL(layout: Layout, appearance: Appearance, name: PictureName): URL | undefined {
  return layout.pictures[appearance][name] ?? layout.pictures.light[name];
}

/** The picture a state shows, falling back to the plain form where a layout has no error form. */
function pictureFor(layout: Layout, appearance: Appearance, state: AppState): { name: PictureName; url: URL } {
  let name = FLOW[state.screen].picture;
  if (name === 'signin' && state.error && pictureURL(layout, appearance, 'signinError')) name = 'signinError';
  const url = pictureURL(layout, appearance, name);
  if (!url) throw new Error(`The demo has no picture of ${state.screen}.`);
  return { name, url };
}

/** The cuts a screen draws over its picture in a state. */
function cutsFor(state: AppState, screen: ScreenName = state.screen): PictureName[] {
  if (screen === 'trip' && (state.reminder || state.locationAllowed)) return ['tripSet'];
  if (screen === 'rules' && state.rulesAgreed) return ['rulesAgreed'];
  return [];
}

/** The pictures a tap on a control can lead to next, Lakeside's own steps included. */
function nextPictures(state: AppState): PictureName[] {
  const next: PictureName[] = [];
  for (const { action } of FLOW[state.screen].controls) {
    if ('go' in action) next.push(FLOW[action.go].picture, ...cutsFor(state, action.go));
    else if (action.do === 'reserve') next.push('booked');
    else if (action.do === 'signIn') next.push('listing');
    else if (action.do === 'signOut') next.push('signin');
    else if (action.do === 'remind' || action.do === 'locate') next.push('tripSet');
    else if (action.do === 'agree') next.push('rulesAgreed');
  }
  return next;
}

/**
 * Starts loading the few pictures a tap on a screen being drawn can lead to next (the heart
 * button's other look among them), so a tap does not wait for the network, while a device that is
 * not shown loads nothing. For a foldable they include the screen on its other display: a fold
 * shows it partway through, and a picture that came late would leave the fold standing until then.
 */
function preloadNext(view: View, shown: URL): void {
  const { layout, appearance, state } = view;
  const next = new Set<URL>();
  for (const name of nextPictures(state)) {
    const url = pictureURL(layout, appearance, name);
    if (url) next.add(url);
  }
  if (FLOW[state.screen].heart) {
    const other = state.favorite ? layout.heartFrom.empty : layout.heartFrom.saved;
    const url = other ? pictureURL(layout, appearance, other) : undefined;
    if (url) next.add(url);
  }
  if (view.otherDisplay) {
    for (const name of [FLOW[state.screen].picture, ...cutsFor(state)]) {
      const url = pictureURL(view.otherDisplay, appearance, name);
      if (url) next.add(url);
    }
  }
  next.delete(shown);
  for (const url of next) void loadPicture(url).catch(() => undefined);
}

/** The colour at (`x`, `y`) in points. */
function sample(ctx: Context, x: number, y: number): string {
  const [r, g, b] = ctx.getImageData(Math.round(x * DENSITY), Math.round(y * DENSITY), 1, 1).data;
  return `rgb(${r}, ${g}, ${b})`;
}

/** A heart, filled, centred on (`x`, `y`), `size` points wide and about as tall. */
function heart(ctx: Context, x: number, y: number, size: number, color: string): void {
  const s = size / 2;
  ctx.save();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(x, y + s * 0.9);
  ctx.bezierCurveTo(x - s * 0.35, y + s * 0.6, x - s, y + s * 0.15, x - s, y - s * 0.3);
  ctx.bezierCurveTo(x - s, y - s * 0.85, x - s * 0.35, y - s * 1.05, x, y - s * 0.55);
  ctx.bezierCurveTo(x + s * 0.35, y - s * 1.05, x + s, y - s * 0.85, x + s, y - s * 0.3);
  ctx.bezierCurveTo(x + s, y + s * 0.15, x + s * 0.35, y + s * 0.6, x, y + s * 0.9);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

function spinner(ctx: Context, x: number, y: number, radius: number, ms: number, platform: 'ios' | 'android'): void {
  ctx.save();
  ctx.strokeStyle = '#ffffff';
  ctx.lineCap = 'round';
  if (platform === 'android') {
    const start = (ms / 1000) * Math.PI * 2.4;
    ctx.lineWidth = radius * 0.28;
    ctx.beginPath();
    ctx.arc(x, y, radius * 0.8, start, start + Math.PI * 1.3);
    ctx.stroke();
  } else {
    const spokes = 8;
    const step = Math.floor(ms / 110) % spokes;
    ctx.lineWidth = radius * 0.22;
    for (let index = 0; index < spokes; index += 1) {
      const angle = (index / spokes) * Math.PI * 2 - Math.PI / 2;
      ctx.globalAlpha = 0.25 + 0.75 * (((index - step + spokes) % spokes) / (spokes - 1));
      ctx.beginPath();
      ctx.moveTo(x + Math.cos(angle) * radius * 0.45, y + Math.sin(angle) * radius * 0.45);
      ctx.lineTo(x + Math.cos(angle) * radius, y + Math.sin(angle) * radius);
      ctx.stroke();
    }
  }
  ctx.restore();
}

/** A button drawn busy: its title replaced with a spinner and `title`. */
function busyButton(ctx: Context, view: View, box: Box, title: string): void {
  const [x, y, w, h] = box;
  const fill = sample(ctx, x + 8, y + h / 2);
  ctx.fillStyle = fill;
  ctx.fillRect(x + 14, y + 6, w - 28, h - 12);
  const font = view.layout.styles;
  ctx.font = `600 ${font.buttonFont}px ${font.font}`;
  ctx.textBaseline = 'middle';
  ctx.fillStyle = '#ffffff';
  const textWidth = ctx.measureText(title).width;
  const gap = 8;
  const radius = font.buttonFont * 0.55;
  const start = x + (w - (radius * 2 + gap + textWidth)) / 2;
  spinner(ctx, start + radius, y + h / 2, radius, view.busyMs, view.platform);
  ctx.textAlign = 'left';
  ctx.fillText(title, start + radius * 2 + gap, y + h / 2 + 1);
}

function field(ctx: Context, view: View, box: Box, value: string, placeholder: string, focused: boolean, secure: boolean): void {
  const [x, y, w, h] = box;
  const styles = view.layout.styles;
  ctx.fillStyle = sample(ctx, x + 6, y + h / 2);
  ctx.fillRect(x + 6, y + 6, w - 12, h - 12);
  ctx.font = `${styles.fieldFont}px ${styles.font}`;
  ctx.textBaseline = 'middle';
  ctx.textAlign = 'left';
  const left = x + styles.fieldInset;
  const room = w - styles.fieldInset * 2;
  // iOS hides a password as round dots 7 points wide, 10.25 points apart, as its capture shows;
  // Android as bullets of the text's size.
  const dots = secure && view.platform === 'ios';
  const text = secure && !dots ? '•'.repeat(value.length) : value;
  let width = 0;
  if (dots && value) {
    const count = Math.min(value.length, Math.floor(room / 10.25));
    ctx.fillStyle = styles.fieldText[view.appearance];
    for (let index = 0; index < count; index += 1) {
      ctx.beginPath();
      ctx.arc(left + 5.25 + index * 10.25, y + h / 2, 3.5, 0, Math.PI * 2);
      ctx.fill();
    }
    width = count * 10.25 + 1;
  } else if (text) {
    ctx.fillStyle = styles.fieldText[view.appearance];
    ctx.fillText(text, left, y + h / 2 + 1, room);
    width = ctx.measureText(text).width + 1;
  } else {
    ctx.fillStyle = styles.placeholder[view.appearance];
    ctx.fillText(placeholder, left, y + h / 2 + 1);
  }
  if (focused) {
    const end = left + Math.min(width, room);
    ctx.fillStyle = '#105bff';
    ctx.fillRect(end, y + h / 2 - styles.fieldFont * 0.62, 2, styles.fieldFont * 1.24);
  }
}

/**
 * Puts the heart button's heart the way `saved` says, on a picture that shows it the other way:
 * the inside of its disc is copied from a picture that shows it that way, which suits any photo
 * behind the button, or painted over and drawn when no picture does.
 */
async function heartButton(ctx: Context, layout: Layout, appearance: Appearance, box: Box, saved: boolean): Promise<void> {
  const [x, y, w, h] = box;
  const cx = x + w / 2;
  const cy = y + h / 2;
  // Inside the disc's edge, which each picture keeps its own of.
  const radius = layout.heartRadius - 1;
  const sourceName = saved ? layout.heartFrom.saved : layout.heartFrom.empty;
  const source = sourceName ? pictureURL(layout, appearance, sourceName) : undefined;
  if (source) {
    const from = await loadPicture(source);
    ctx.save();
    ctx.beginPath();
    ctx.arc(cx, cy, radius, 0, Math.PI * 2);
    ctx.clip();
    ctx.drawImage(from, 0, 0, layout.size.width, layout.size.height);
    ctx.restore();
    return;
  }
  // Only a saved heart is ever drawn: every layout has a picture of an empty one.
  if (!saved) return;
  // Below and left of the centre, where an empty heart, narrowing to its point, leaves the disc bare.
  const clear = (radius - 2) * Math.SQRT1_2;
  ctx.fillStyle = sample(ctx, cx - clear, cy + clear);
  ctx.beginPath();
  ctx.arc(cx, cy, radius, 0, Math.PI * 2);
  ctx.fill();
  const size = layout.styles.heartSize;
  heart(ctx, cx, cy + 0.3, size, layout.styles.heartColor[appearance]);
}

/**
 * Copies `box` of the screen from a picture of it, which may hold only a cut of the screen. The
 * cuts are whole points, so at `DENSITY` pixels per point the copy lands on whole pixels.
 */
async function copyFrom(ctx: Context, layout: Layout, appearance: Appearance, name: PictureName, box: Box): Promise<void> {
  const url = pictureURL(layout, appearance, name);
  if (!url) return;
  const from = await loadPicture(url);
  const [cx, cy] = layout.cuts?.[name] ?? [0, 0];
  const [x, y, w, h] = box;
  ctx.drawImage(from, (x - cx) * DENSITY, (y - cy) * DENSITY, w * DENSITY, h * DENSITY, x, y, w, h);
}

/** The screen as the app draws it, upright, `PICTURE_SCALE` pixels per point. */
export async function drawUpright(view: View): Promise<Canvas> {
  const { layout, appearance, state } = view;
  const { width, height } = layout.size;
  const shown = pictureFor(layout, appearance, state);
  const base = await loadPicture(shown.url);
  preloadNext(view, shown.url);
  const canvas = makeCanvas(width * DENSITY, height * DENSITY);
  const ctx = context(canvas);
  ctx.setTransform(DENSITY, 0, 0, DENSITY, 0, 0);
  ctx.imageSmoothingQuality = 'high';
  ctx.drawImage(base, 0, 0, width, height);
  const flow = FLOW[state.screen];

  // Your trip's rows once pressed, each on its own, and House rules once agreed to.
  if (state.screen === 'trip') {
    const { remindMe, showDistance } = layout.places;
    if (state.reminder && remindMe) await copyFrom(ctx, layout, appearance, 'tripSet', remindMe);
    if (state.locationAllowed && showDistance) await copyFrom(ctx, layout, appearance, 'tripSet', showDistance);
  }
  if (state.screen === 'rules' && state.rulesAgreed) {
    const agreed = layout.cuts?.rulesAgreed ?? [0, 0, width, height] as const;
    await copyFrom(ctx, layout, appearance, 'rulesAgreed', agreed);
  }

  const heartBox = layout.places.heart;
  if (flow.heart && heartBox && layout.savedHeartIn.includes(shown.name) !== state.favorite) {
    await heartButton(ctx, layout, appearance, heartBox, state.favorite);
  }

  // Stays marks a saved listing on its row.
  const staysHeart = layout.places.staysHeart;
  if (state.screen === 'stays' && staysHeart && layout.staysHeartIn) {
    const pictured = layout.staysHeartIn.includes(appearance);
    const [x, y, w, h] = staysHeart;
    if (pictured && !state.favorite) {
      ctx.fillStyle = sample(ctx, x - 3, y + h / 2);
      ctx.fillRect(x - 1, y - 1, w + 2, h + 2);
    } else if (!pictured && state.favorite) {
      heart(ctx, x + w / 2, y + h / 2, w, layout.styles.heartColor[appearance]);
    }
  }

  if (state.screen === 'reserving' && layout.places.reserve) {
    busyButton(ctx, view, layout.places.reserve, 'Reserving…');
  }

  if (state.screen === 'signin' || state.screen === 'signing-in') {
    const email = placeOf(layout, state, 'email');
    const password = placeOf(layout, state, 'password');
    if (email) field(ctx, view, email, state.email, 'Email', state.focus === 'email', false);
    if (password) field(ctx, view, password, state.password, 'Password', state.focus === 'password', true);
    const line = layout.places.errorLine;
    if (line && (state.error || shown.name === 'signinError')) {
      const [x, y, w, h] = line;
      ctx.fillStyle = sample(ctx, x + w - 2, y + 1);
      ctx.fillRect(x, y, w, h);
      if (state.error) {
        const styles = layout.styles;
        ctx.font = `${styles.errorFont}px ${styles.font}`;
        ctx.textBaseline = 'middle';
        ctx.textAlign = 'left';
        ctx.fillStyle = styles.error[appearance];
        ctx.fillText(SIGN_IN_ERRORS[state.error], x + 1, y + h / 2 + 1, w);
      }
    }
    if (state.screen === 'signing-in' && layout.places.signIn) {
      busyButton(ctx, view, layout.places.signIn, 'Signing in…');
    }
  }
  if (view.prompt) passcodePrompt(ctx, width, height, view.prompt);
  return canvas;
}

/** A passcode prompt over the whole screen: its title, the dots and the keys, without letters. */
function passcodePrompt(ctx: Context, width: number, height: number, { title, digits }: NonNullable<View['prompt']>): void {
  ctx.fillStyle = 'rgba(18, 20, 26, 0.93)';
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = '#fff';
  ctx.strokeStyle = '#fff';
  ctx.lineWidth = 1.25;
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  ctx.font = '400 18px -apple-system, system-ui, sans-serif';
  ctx.fillText(title, width / 2, height * 0.19, width - 40);
  for (let index = 0; index < 6; index += 1) {
    ctx.beginPath();
    ctx.arc(width / 2 + (index - 2.5) * 27, height * 0.24, 6, 0, Math.PI * 2);
    if (index < digits) ctx.fill();
    else ctx.stroke();
  }
  ctx.font = '400 34px -apple-system, system-ui, sans-serif';
  for (const [index, key] of ['1', '2', '3', '4', '5', '6', '7', '8', '9', '', '0'].entries()) {
    if (!key) continue;
    const x = width / 2 + (index % 3 - 1) * 100;
    const y = height * 0.38 + Math.floor(index / 3) * 92;
    ctx.fillStyle = 'rgba(255, 255, 255, 0.16)';
    ctx.beginPath();
    ctx.arc(x, y, 38, 0, Math.PI * 2);
    ctx.fill();
    ctx.fillStyle = '#fff';
    ctx.fillText(key, x, y + 1);
  }
}

/** Screens already drawn that do not change while shown, so a fade draws each of them once. */
const still = new WeakMap<AppState, { appearance: Appearance; layout: Layout; canvas: Promise<Canvas> }>();

function isBusy(state: AppState): boolean {
  return state.screen === 'reserving' || state.screen === 'signing-in';
}

/** `drawUpright`, kept for a screen that has no spinner turning. */
function drawUprightOnce(view: View): Promise<Canvas> {
  if (isBusy(view.state) || view.prompt) return drawUpright(view);
  const kept = still.get(view.state);
  if (kept && kept.appearance === view.appearance && kept.layout === view.layout) return kept.canvas;
  const canvas = drawUpright(view);
  still.set(view.state, { appearance: view.appearance, layout: view.layout, canvas });
  canvas.catch(() => still.delete(view.state));
  return canvas;
}

/** The screen as it shows now: during a change of screen, the new one fading in over the old. */
async function drawTransition(view: View): Promise<Canvas> {
  const transition = view.transition;
  if (!transition || transition.from.layout !== view.layout) return drawUpright(view);
  const [from, to] = await Promise.all([drawUprightOnce(transition.from), drawUprightOnce(view)]);
  const canvas = makeCanvas(to.width, to.height);
  const ctx = context(canvas);
  ctx.drawImage(from, 0, 0);
  ctx.globalAlpha = transition.progress;
  ctx.drawImage(to, 0, 0);
  return canvas;
}

/** Draw in upright points before rotation and projection onto the Duo shell. */
async function drawShown(view: View): Promise<Canvas> {
  const canvas = await drawTransition(view);
  if (!view.hintOpacity) return canvas;
  const ctx = context(canvas);
  ctx.setTransform(DENSITY, 0, 0, DENSITY, 0, 0);
  ctx.globalAlpha = view.hintOpacity;
  ctx.fillStyle = 'rgba(10, 132, 255, 0.24)';
  for (const { place } of FLOW[view.state.screen].controls) {
    const box = targetBox(view.layout, view.state, place);
    if (!box) continue;
    const [x, y, width, height] = box;
    ctx.beginPath();
    ctx.roundRect(x, y, width, height, 8);
    ctx.fill();
    // Keep the outline visible on blue buttons as well as photos.
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.9)';
    ctx.lineWidth = 5;
    ctx.stroke();
    ctx.strokeStyle = '#0a84ff';
    ctx.lineWidth = 2;
    ctx.stroke();
  }
  return canvas;
}

/**
 * The screen as the device's display holds it: native portrait, `width` × `height` pixels, with
 * the upright picture turned by `orientation`.
 */
export async function drawNative(view: View, orientation: Orientation, width: number, height: number): Promise<Canvas> {
  const upright = await drawShown(view);
  const { width: uw, height: uh } = view.layout.size;
  const canvas = makeCanvas(width, height);
  const ctx = context(canvas);
  // Where the upright picture's corners land on the display, as fractions of it.
  const origin = uprightToNative({ x: 0, y: 0 }, orientation);
  const right = uprightToNative({ x: 1, y: 0 }, orientation);
  const down = uprightToNative({ x: 0, y: 1 }, orientation);
  ctx.imageSmoothingQuality = 'high';
  ctx.setTransform(
    ((right.x - origin.x) * width) / uw,
    ((right.y - origin.y) * height) / uw,
    ((down.x - origin.x) * width) / uh,
    ((down.y - origin.y) * height) / uh,
    origin.x * width,
    origin.y * height,
  );
  ctx.drawImage(upright, 0, 0, uw, uh);
  return canvas;
}

/** A frame of the stream: JPEG, as the page's MJPEG decoder takes it. */
export async function renderFrame(view: View, orientation: Orientation, width: number, height: number): Promise<Uint8Array> {
  return encode(await drawNative(view, orientation, width, height), 'image/jpeg', 0.86);
}

/**
 * The screen upright, as the device is held, `width` × `height` pixels, as a bitmap for a copy of
 * the screen drawn by the embedding page: the same picture the streams get, fades included.
 */
export async function renderPicture(view: View, width: number, height: number): Promise<ImageBitmap> {
  const upright = await drawShown(view);
  if (width === upright.width && height === upright.height) return createImageBitmap(upright);
  return createImageBitmap(upright, { resizeWidth: width, resizeHeight: height, resizeQuality: 'high' });
}

/** A screenshot: PNG, upright, at the pictures' pixels per point, as a simulator's screenshot is. */
export async function renderScreenshot(view: View): Promise<Uint8Array> {
  return encode(await drawUpright(view), 'image/png');
}
