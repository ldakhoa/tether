// Starts the demo host when the page first asks for its protocol (see `protocol.ts`), and connects
// it to the page around the frame, if there is one.
//
// Messages from the embedding page (same origin only, `window.parent` only):
//
//   { source: 'tether-landing', running: false }   stop the agent and the frames
//   { source: 'tether-landing', running: true }    start them again
//   { source: 'tether-landing', device: '<id>', tap: { x, y } }
//       a tap at that point of the device's screen, in points from its top left corner as it is
//       held; as a tap made in the page, and it pauses the agent. Unknown devices and points off
//       the screen are ignored.
//   { source: 'tether-landing', mirror: '<id>', width?: <pixels> }
//       copy that device's screen to the embedding page (below); one device at a time, a new one
//       takes over, and an unknown device is ignored. `width` is the widest picture wanted.
//   { source: 'tether-landing', mirror: null }    stop copying
//
// Messages to the embedding page, once per device as the demo starts and whenever a device's
// screen changes:
//
//   { source: 'tether-demo', device: '<id>', model: '<model name>', screen: '<screen>' }
//
// with the screens of `SCREEN_NAMES` in `screens.ts`, and while a device's screen is copied, one
// at once and then one on every change of its picture (see `DemoHost.mirror`):
//
//   { source: 'tether-demo', device: '<id>', frame: <ImageBitmap>, points: { width, height } }
//
// with the bitmap transferred. Nothing is copied in a browser without `createImageBitmap`. The
// demo also stops by itself, frames and copies alike, while its document is hidden.

import { setKeyWanter } from './embed.ts';
import { DemoHost, demoHost, type MirrorFrame } from './host.ts';
import { requestedAppearance, requestedRequest, requestedUnlock } from './storage.ts';
import type { ScreenName } from './screens.ts';

export interface LandingMessage {
  source: 'tether-landing';
  running?: boolean;
  device?: string;
  tap?: { x: number; y: number };
  mirror?: string | null;
  width?: number;
}

export interface DemoMessage {
  source: 'tether-demo';
  device: string;
  model: string;
  screen: ScreenName;
}

/** A picture of the copied screen, for the embedding page. */
export interface DemoFrameMessage {
  source: 'tether-demo';
  device: string;
  frame: unknown;
  points: { width: number; height: number };
}

/** The message for one picture of the copied screen. */
export function frameMessage(frame: MirrorFrame): DemoFrameMessage {
  return { source: 'tether-demo', device: frame.device.id, frame: frame.picture, points: frame.points };
}

/**
 * Applies one message from the embedding page. Returns what it did, for the tests: 'running',
 * 'tap', 'mirror', or null when the message was ignored. Without `postFrame` (a browser that
 * cannot make the pictures) no screen is copied.
 */
export function applyLandingMessage(
  host: DemoHost,
  data: unknown,
  setLandingRunning: (running: boolean) => void,
  postFrame?: (frame: MirrorFrame) => void,
): 'running' | 'tap' | 'mirror' | null {
  if (!data || typeof data !== 'object') return null;
  const message = data as Partial<LandingMessage>;
  if (message.source !== 'tether-landing') return null;
  if (typeof message.running === 'boolean') {
    setLandingRunning(message.running);
    return 'running';
  }
  if (message.mirror === null) return postFrame && host.mirror(null) ? 'mirror' : null;
  if (typeof message.mirror === 'string') {
    if (!postFrame) return null;
    const width = typeof message.width === 'number' ? message.width : undefined;
    return host.mirror(message.mirror, postFrame, width) ? 'mirror' : null;
  }
  if (typeof message.device === 'string' && message.tap && typeof message.tap === 'object') {
    const { x, y } = message.tap;
    if (typeof x !== 'number' || typeof y !== 'number') return null;
    return host.tapFromParent(message.device, x, y) ? 'tap' : null;
  }
  return null;
}

function prefers(query: string): boolean {
  return typeof matchMedia === 'function' && matchMedia(query).matches;
}

export function startHost(): DemoHost {
  const appearance = requestedAppearance();
  const request = requestedRequest();
  const host = demoHost({
    appearance: appearance ?? (prefers('(prefers-color-scheme: dark)') ? 'dark' : 'light'),
    agent: !prefers('(prefers-reduced-motion: reduce)'),
    transitions: !prefers('(prefers-reduced-motion: reduce)'),
    unlock: requestedUnlock() ?? (request === 'unlock' ? 'none' : null),
    request,
    // The 3D Duo's recorded shells come in their own chunk and file, after the first picture.
    shells: () => import('./shellLibrary.ts').then((module) => module.loadDuoShells()),
  });
  setKeyWanter(() => host.devices.some((device) => device.app.editing));

  // The devices follow the visitor's appearance, unless the embedding page chose one.
  if (!appearance && typeof matchMedia === 'function') {
    matchMedia('(prefers-color-scheme: dark)').addEventListener('change', (event) => {
      for (const device of host.devices) device.setAppearance(event.matches ? 'dark' : 'light');
    });
  }

  let landingRunning = true;
  const update = () => host.setRunning(landingRunning && !document.hidden);
  document.addEventListener('visibilitychange', update);
  update();

  const parent = window.parent !== window ? window.parent : null;
  if (parent) {
    // Copies of a screen need `createImageBitmap`; without it the page is not sent any.
    const canCopy = typeof createImageBitmap === 'function';
    const postFrame = (frame: MirrorFrame) => {
      const bitmap = frame.picture as ImageBitmap;
      try {
        parent.postMessage(frameMessage(frame), location.origin, [bitmap]);
      } catch {
        bitmap.close();
      }
    };
    window.addEventListener('message', (event) => {
      if (event.origin !== location.origin || event.source !== parent) return;
      applyLandingMessage(host, event.data, (running) => {
        landingRunning = running;
        update();
      }, canCopy ? postFrame : undefined);
    });
    const post = (message: DemoMessage) => {
      try {
        parent.postMessage(message, location.origin);
      } catch {
        // A parent of another origin does not get them.
      }
    };
    host.onScreen(({ device, screen }) => post({ source: 'tether-demo', device: device.id, model: device.modelName, screen }));
    for (const device of host.devices) {
      post({ source: 'tether-demo', device: device.spec.id, model: device.spec.modelName, screen: device.app.state.screen });
    }
  }
  if (!parent && new URLSearchParams(location.search).get('tour') === '1') {
    void import('./tour.ts').then(({ installTour }) => installTour(host));
  }
  return host;
}
