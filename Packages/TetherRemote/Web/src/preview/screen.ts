// Screen coordinates are upright in the runner, portrait on Tether's wire.
import { nativeToUpright, quarterTurns, uprightSize } from '../demo/geometry.ts';
import { APPLE_FOLDABLE_COVER_SIZE, placeholderScreenSize } from '../lib/frame.ts';
import type { TouchPhase } from '../lib/input.ts';
import type { Orientation, Point, Size } from '../types.ts';
import { editNews, readEditNews, setEditNews } from './edits.ts';
import type { AppInput, CloseCommand, ServerCommand, ServerRequest } from './appScreen.ts';
import type { ScreenNetwork } from './network.ts';
import type { DeviceSize, Source } from './preview.ts';

export function display(model: DeviceSize, inner: boolean, rotation: Orientation) {
  const native = model === 'duo' ? (inner ? { width: 669, height: 951 } : APPLE_FOLDABLE_COVER_SIZE)
    : placeholderScreenSize({ platform: model === 'tablet' ? 'ipadOs' : 'ios' });
  const orientation = model === 'duo' ? (inner ? 'landscapeRight' : 'portrait') : rotation;
  return { native, orientation, size: uprightSize(native.width, native.height, orientation) };
}

export type Display = ReturnType<typeof display>;

/** One picture of the app in the display's native orientation: a JPEG, or the picture itself. */
export type Frame = Uint8Array | ImageBitmap;
interface PreparedFrame { size: Size; frame?: Frame }

/**
 * Pixels for each point in the picture of an app in this page. The app draws at the density of the
 * browser's display, but pixels that are not shown cost time, most of all in Safari. As on a real
 * device, a long side of 0 asks for all of them, which a recording does.
 */
export function pictureDensity({ width, height }: Size, maxLongSide: number, pixelRatio: number): number {
  return Math.min(pixelRatio, (maxLongSide || Infinity) / Math.max(width, height));
}

export const picturesInPage = () => typeof window === 'object' && Boolean(window.tetherPicture);

export function pointer(phase: TouchPhase, point: Point, orientation: Orientation): AppInput {
  return { action: 'pointer', phase, ...nativeToUpright(point, orientation) };
}

// What the keys from usage 4 on write on a US keyboard, alone and with Shift. A space is a key that
// writes nothing, or that the app gets as a key.
const WRITTEN = ['abcdefghijklmnopqrstuvwxyz1234567890     -=[]\\ ;\'`,./',
  'ABCDEFGHIJKLMNOPQRSTUVWXYZ!@#$%^&*()     _+{}| :"~<>?'] as const;

/** The character that a key writes. `modifiers` are the protocol's: Shift is 1. */
export function written(usage: number, modifiers: number): string {
  return modifiers & ~1 ? '' : (WRITTEN[modifiers & 1 ? 1 : 0][usage - 4] ?? '').trim();
}

// The page's normal decoder applies the orientation. Screenshots stay upright.
export async function nativeFrame(jpeg: Blob, { native, orientation }: Display): Promise<Uint8Array> {
  const turns = quarterTurns(orientation);
  if (!turns) return new Uint8Array(await jpeg.arrayBuffer());
  const image = await createImageBitmap(jpeg);
  const canvas = document.createElement('canvas');
  canvas.width = native.width;
  canvas.height = native.height;
  try {
    const ctx = canvas.getContext('2d', { alpha: false })!;
    ctx.translate(native.width / 2, native.height / 2);
    ctx.rotate(-turns * Math.PI / 2);
    ctx.drawImage(image, -image.width / 2, -image.height / 2);
  } finally {
    image.close();
  }
  const blob = await new Promise<Blob | null>(resolve => canvas.toBlob(resolve, 'image/jpeg', 0.96));
  if (!blob) throw new Error('Could not turn this frame.');
  return new Uint8Array(await blob.arrayBuffer());
}

// The same turn for a picture that nothing encoded. It keeps all its pixels, which are more than
// the display has points when the page is on a Retina display.
function nativePicture(bitmap: ImageBitmap, { orientation }: Display): ImageBitmap {
  const turns = quarterTurns(orientation);
  if (!turns) return bitmap;
  const [width, height] = turns % 2 ? [bitmap.height, bitmap.width] : [bitmap.width, bitmap.height];
  const canvas = new OffscreenCanvas(width, height);
  const ctx = canvas.getContext('2d', { alpha: false })!;
  ctx.translate(width / 2, height / 2);
  ctx.rotate(-turns * Math.PI / 2);
  ctx.drawImage(bitmap, -bitmap.width / 2, -bitmap.height / 2);
  bitmap.close();
  return canvas.transferToImageBitmap();
}

let tab: string | undefined;

// A whole browser process can quit without sending pagehide. One outstanding
// request per local tab lets the host notice and reclaim its screens under pressure.
export function watchTab(app: Source) {
  if (tab || location.protocol !== 'http:') return;
  tab = crypto.randomUUID().replaceAll('-', '');
  const controller = new AbortController();
  window.addEventListener('pagehide', event => {
    if (!event.persisted) controller.abort();
  });
  const body = () => JSON.stringify({ action: 'watch', tab, build: app.build, version: editNews().version });
  async function watch() {
    while (!controller.signal.aborted) {
      try {
        const result = await fetch('/screen', {
          method: 'POST', signal: controller.signal, redirect: 'error',
          headers: { 'Content-Type': 'application/json', 'X-Tether-Screen': app.screenToken! }, body: body(),
        });
        if (result.status === 204) continue;
        if (result.status === 200) {
          const news = readEditNews(await result.json());
          if (!news) return;
          setEditNews(news);
          continue;
        }
        if (result.status !== 202) return;
      } catch { /* Reconnect when a loopback connection drops. */ }
      if (!controller.signal.aborted) await new Promise(resolve => setTimeout(resolve, 2000));
    }
  }
  void watch();
}

// One opaque screen per running app. A session can have overlapping stream
// subscriptions while a fold or zoom is replacing its mirror. Serialize input,
// resize and screenshots here, never in the selected-device UI.
export class Screen {
  #id = crypto.randomUUID().replaceAll('-', '');
  #app: Source;
  #network: ScreenNetwork;
  #tail = Promise.resolve();
  #closed = false;
  #turn?: PreparedFrame;

  constructor(app: Source, network: ScreenNetwork) { this.#app = app; this.#network = network; }

  get preparing() { return !!this.#turn; }

  // Unlike the Live sample, a running Swift app cannot draw two layouts at once.
  // Finish queued input, resize once and hold the first new frame for the hinge.
  // Until it switches, an old stream or tap must not resize the viewer back.
  async prepare(display: Display) {
    const turn: PreparedFrame = { size: display.size };
    this.#turn = turn;
    try {
      const frame = (await this.#frame(display))!.frame;
      if (this.#turn !== turn) return;
      turn.frame = frame;
      if (this.#closed) throw new Error('The app stopped during the fold.');
    } catch (error) {
      if (this.#turn !== turn) return;
      this.#turn = undefined;
      throw error;
    }
  }

  takeFrame(size?: Size) {
    const turn = this.#turn;
    this.#turn = undefined;
    return turn && turn.size.width === size?.width && turn.size.height === size.height ? turn.frame : undefined;
  }

  request(size: Size, command: ServerRequest) {
    if (this.preparing) return Promise.reject(new Error('Wait for the Duo to finish changing displays.'));
    return this.#request(size, command);
  }

  // The app's next frame, or null if it still shows what `shown` names. Without `shown`, the
  // frame is drawn after the display has its new size and all earlier input has arrived.
  frame(display: Display, shown?: string, density?: number) {
    if (this.preparing) return Promise.reject(new Error('Wait for the Duo to finish changing displays.'));
    return this.#frame(display, shown, density);
  }

  async #frame(display: Display, shown?: string, density?: number): Promise<{ frame: Frame; shown?: string } | null> {
    if (!picturesInPage()) return { frame: await nativeFrame(await this.#request(display.size, { action: 'frame' }), display) };
    const ask = () => window.tetherPicture!({
      action: 'picture', shown, density: density ?? window.devicePixelRatio, ...display.size, screen: this.#id, build: this.#app.build,
    });
    if (this.#closed) throw new Error('The app is no longer running.');
    // Waiting for the app to draw must not hold up a touch.
    const picture = await (shown === undefined ? this.#queue(ask) : ask());
    return picture && { frame: nativePicture(picture.bitmap, display), shown: picture.shown };
  }

  #request(size: Size, command: ServerRequest) {
    return this.#queue(async () => {
      const start = performance.now();
      const response = await fetch('/screen', {
        method: 'POST', cache: 'no-store', redirect: 'error',
        headers: { 'Content-Type': 'application/json', 'X-Tether-Screen': this.#app.screenToken! },
        body: JSON.stringify({
          ...command, ...size, tab, screen: this.#id, build: this.#app.build,
        } satisfies ServerCommand),
      });
      if (!response.ok) throw new Error('Could not reach the installed build. Check Tether Preview.');
      const result = await response.blob();
      this.#network.record(start, response, result.size);
      return result;
    });
  }

  #queue<T>(run: () => Promise<T>): Promise<T> {
    const result = this.#tail.then(() => {
      if (this.#closed) throw new Error('The app is no longer running.');
      return run();
    });
    this.#tail = result.then(() => {}, () => {});
    return result;
  }

  close() {
    if (this.#closed) return;
    this.#closed = true;
    // Start the keepalive synchronously. A pagehide handler can lose any
    // continuation waiting on an outstanding frame once the page is gone.
    void fetch('/screen', {
      method: 'POST', keepalive: true, redirect: 'error',
      headers: { 'Content-Type': 'application/json', 'X-Tether-Screen': this.#app.screenToken! },
      body: JSON.stringify({ action: 'close', tab, screen: this.#id, build: this.#app.build } satisfies CloseCommand),
    }).catch(() => { /* The server also expires abandoned screens. */ });
  }
}
