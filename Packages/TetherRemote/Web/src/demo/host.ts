// The demo build's host: what Tether on a Mac does for the page, done inside the page for the
// made-up devices of `screens.ts`. It answers the page's protocol messages (as plain objects,
// through `client.ts`) the way TetherRemoteHost answers them, streams each device's screen as
// JPEG frames, runs Lakeside on the devices, and has an agent at work on the iPhone.

import type { Orientation, Posture } from '../types.ts';
import { nativeToUpright, uprightSize } from './geometry.ts';
import { AgentLoop, type Activity } from './agent.ts';
import type { ClientMessage, DemoHostLike, HostSession } from './client.ts';
import type { DuoShellAnimator, ShellAnimatorOptions, ShellLibrary } from './duoShells.ts';
import { HOST_ID, HOST_NAME, HOST_PUBLIC_KEY } from './identity.ts';
import { LakesideApp } from './lakeside.ts';
import { initialMemory, type DeviceMemory } from './memory.ts';
import { NetworkCapture, type ToolOutput } from './network.ts';
import { renderFrame, renderPicture, renderScreenshot, type View } from './renderer.ts';
import { DEVICES, IPHONE_ID, PICTURE_SCALE, type Appearance, type DeviceSpec, type Layout, type ScreenName } from './screens.ts';
import { initialSettings } from './settings.ts';
import { initialTetherSettings } from './simulators.ts';
import { DemoRequests, REQUESTS_TOOL, type RequestDemo } from './requests.ts';
import { DemoLockScreen, UNLOCK_TOOLS, type UnlockDemo } from './unlock.ts';
import { TOOLS, callHostTool, callTool, offers, type LogLevel, type LogLine, type ToolDevice } from './tools.ts';

/** The protocol version the page and the real host speak now. */
export const PROTOCOL_VERSION = 7;

/** How long a visitor's input keeps the agent away. */
export const AGENT_PAUSE_MS = 30_000;
/** The spinner's frame rate while Lakeside is busy. */
const BUSY_FPS = 15;
/** The frame rate of a change of screen, as a display refreshes. */
const DISPLAY_FPS = 60;
/** How long a change of screen takes: a cross-fade about as long as Lakeside's own transitions. */
export const TRANSITION_MS = 220;
/**
 * The most pictures a second a copy of a screen gets, and its widest picture, in pixels: an
 * iPhone's screen at its pictures' two pixels per point, with room for a wider device.
 */
export const MIRROR_FPS = 30;
export const MIRROR_MAX_WIDTH = 1240;
/** How long a foldable takes to go from closed to flat open, as a hand opens it. */
export const FOLD_MS = 700;
/** The rate of the hinge's reports while a foldable folds. */
const FOLD_FPS = 30;
/** The angles of the postures the page's buttons ask for. */
export const POSTURE_ANGLES: Record<Posture, number> = { closed: 0, halfOpen: 130, open: 180 };
/** A foldable uses its inner display from this angle up, and its cover display from the next down. */
const INNER_FROM = 40;
const COVER_FROM = 20;
/**
 * While the page draws the 3D model, a fold that ends on the other display switches to it this long
 * after it begins, as a simulator does once its posture is set, and the model turns the body from
 * the fold's start, as a host's does.
 */
const MODEL_SWITCH_MS = 50;

export interface HostOptions {
  /** Draws a frame; the default draws the screenshots with a canvas. */
  render?: (view: View, orientation: Orientation, width: number, height: number) => Promise<Uint8Array>;
  screenshot?: (view: View) => Promise<Uint8Array>;
  /** Draws the upright picture for a copy of a screen; the default makes an `ImageBitmap`. */
  picture?: (view: View, width: number, height: number) => Promise<unknown>;
  /** The devices' appearance as the demo opens. */
  appearance?: Appearance;
  /** Whether the agent works on its own (not with reduced motion). */
  agent?: boolean;
  /** Whether a change of screen fades from one to the next (not with reduced motion). */
  transitions?: boolean;
  now?: () => number;
  /** Makes the iPhone a locked real one, for a look at the Unlock keypad (`unlock.ts`). */
  unlock?: UnlockDemo | null;
  /** Something a device needs its person for (`requests.ts`). */
  request?: RequestDemo | null;
  /**
   * Loads the recorded shells of the 3D iPhone Duo (`shellLibrary.ts`), called once, after the
   * page's first picture. Without it the page draws the Duo in its 2D frame.
   */
  shells?: () => Promise<DuoShells>;
}

/** The recorded shells of the 3D Duo, and what plays them for one stream. */
export interface DuoShells {
  library: ShellLibrary;
  animate(options: Omit<ShellAnimatorOptions, 'library'>): DuoShellAnimator;
}

/**
 * When the recorded shells start to load: this long after the Duo's first picture went to the page
 * (time for the page to show it), then when the page is idle, or this much later at the latest.
 */
const SHELLS_AFTER_PICTURE_MS = 300;
const SHELLS_IDLE_MS = 1500;
/** The longest a fold waits for the 3D model that is loading. */
const MODEL_WAIT_MS = 2500;
/** How long a stopped stream's model goes on for the stream that replaces it to take over. */
const PARKED_MODEL_MS = 1500;

/** A picture of a device's screen for a copy of it drawn outside the page. */
export interface MirrorFrame {
  device: DeviceSpec;
  /** An `ImageBitmap`, upright as the device is held. */
  picture: unknown;
  /** The screen's size in points, upright, as taps from the embedding page measure it. */
  points: { width: number; height: number };
}

/** The one device whose screen is copied, and where its pictures go. */
interface Feed {
  device: DemoDevice;
  width: number;
  deliver: (frame: MirrorFrame) => void;
  sentVersion: number;
  sentFading: boolean;
  drawing: boolean;
  again: boolean;
  timer: ReturnType<typeof setTimeout> | undefined;
  lastSentAt: number;
}

export interface ScreenChange {
  device: DeviceSpec;
  screen: ScreenName;
}

const nowUs = () => Math.round((performance.timeOrigin + performance.now()) * 1000);

/** A fold under way: the hinge moving from one angle to another, as a hand moves it. */
interface Fold {
  from: number;
  to: number;
  start: number;
  duration: number;
  timer: ReturnType<typeof setTimeout> | undefined;
  /**
   * With the 3D model, the display the fold shows (inner or not) whatever the hinge's angle: its
   * starting display, then the one it ends on from a moment after it begins.
   */
  inner?: boolean;
  switchTimer?: ReturnType<typeof setTimeout>;
  done: () => void;
}

/** One made-up device and the copy of Lakeside it runs. */
export class DemoDevice implements ToolDevice {
  readonly spec: DeviceSpec;
  /** The name it is listed under: the spec's until a visitor renames it. */
  name: string;
  readonly memory: DeviceMemory;
  readonly app: LakesideApp;
  readonly network: NetworkCapture;
  readonly logs: LogLine[] = [];
  readonly settings: Record<string, unknown>;
  location: { latitude: number; longitude: number } | null = null;
  appearance: Appearance;
  /** How the device is held; a foldable's inner display is on its side whatever this says. */
  #orientation: Orientation = 'portrait';
  /** Goes up with every change to what the screen shows. */
  version = 0;
  /** A foldable's hinge, in degrees from closed (0) to flat open (180). */
  hingeAngle = POSTURE_ANGLES.open;
  /** Whether a foldable uses its inner display. */
  #inner = false;
  /** Goes up with every switch between a foldable's displays, as touches name the display. */
  displayRevision = 0;
  /** The fold under way: from and to which angle, since when, and who waits for its end. */
  #fold: Fold | null = null;
  #host: DemoHost;
  #pid: number;
  /** What the screen showed after the last change, for the fade from it to the next screen. */
  #look: View | null = null;
  #hintUntil = 0;
  /** The fade under way: the screen it comes from (drawn as it was) and when it began. */
  #transition: { from: View; start: number } | null = null;

  constructor(host: DemoHost, spec: DeviceSpec, appearance: Appearance, now: () => number) {
    this.#host = host;
    this.spec = spec;
    this.name = spec.name;
    this.memory = initialMemory(spec, now());
    this.appearance = appearance;
    this.settings = initialSettings(spec);
    this.#pid = spec.platform === 'ios' ? 4120 : 5123;
    this.network = new NetworkCapture(spec.platform, now);
    this.app = new LakesideApp({
      changed: (screen) => this.#changed(screen),
      log: (level, message) => this.log(level, message),
      book: (attempt) => this.network.book(attempt),
    });
    this.#inner = Boolean(spec.inner);
    this.#look = this.#settledView();
  }

  /** Whether the device folds: it has a cover display and an inner one. */
  get foldable(): boolean {
    return Boolean(this.spec.inner);
  }

  /** Whether a fold is under way. */
  get folding(): boolean {
    return this.#fold !== null;
  }

  /**
   * A foldable's other display as it would show now: the view, the native size in points and the
   * stream's orientation it would have, for drawing its first frame before a fold needs it.
   */
  otherDisplay(): { view: View; nativeSize: { width: number; height: number }; orientation: Orientation } | null {
    const inner = this.spec.inner;
    if (!inner) return null;
    const toInner = !this.#inner;
    const landscape = this.#orientation === 'landscapeLeft' || this.#orientation === 'landscapeRight';
    const layout = toInner ? inner : landscape ? this.spec.landscape ?? this.spec.portrait : this.spec.portrait;
    return {
      view: { ...this.#settledView(), layout, otherDisplay: this.layout() },
      nativeSize: toInner ? { width: inner.size.height, height: inner.size.width } : this.spec.portrait.size,
      orientation: toInner ? 'landscapeRight' : this.#orientation,
    };
  }

  /** The display in use, for a foldable. */
  get display(): 'cover' | 'inner' | null {
    return this.foldable ? (this.#inner ? 'inner' : 'cover') : null;
  }

  /**
   * How the stream is turned from the display's native portrait: as the device is held, and for
   * a foldable's inner display a quarter turn, as its real stream is.
   */
  get orientation(): Orientation {
    return this.#inner ? 'landscapeRight' : this.#orientation;
  }

  layout(): Layout {
    if (this.#inner && this.spec.inner) return this.spec.inner;
    return this.#orientation === 'landscapeLeft' || this.#orientation === 'landscapeRight'
      ? this.spec.landscape ?? this.spec.portrait
      : this.spec.portrait;
  }

  /** The native display in use, in points: portrait. */
  get nativeSize(): { width: number; height: number } {
    if (this.#inner && this.spec.inner) {
      return { width: this.spec.inner.size.height, height: this.spec.inner.size.width };
    }
    return this.spec.portrait.size;
  }

  /** The posture the page's fold controls show, from the hinge's angle. */
  get posture(): Posture {
    return this.hingeAngle <= 5 ? 'closed' : this.hingeAngle >= 175 ? 'open' : 'halfOpen';
  }

  /** The `postureChanged` event for one of this foldable's streams. */
  postureEvent(streamId: number): Record<string, unknown> {
    return {
      type: 'postureChanged', streamId, posture: this.posture, hingeAngle: Math.round(this.hingeAngle * 10) / 10,
      settable: ['closed', 'halfOpen', 'open'], angleSettable: true, displayRevision: this.displayRevision,
    };
  }

  /**
   * Folds a foldable to an angle, moving the hinge as a hand does (at once without transitions).
   * A newer fold takes over from one under way, which then ends where it got to. Resolves when
   * the hinge reaches the angle or another fold takes over.
   *
   * A fold from rest asked for while the page's 3D model is still loading waits for it (see
   * `DemoHost.modelComing`), so that the fold plays in 3D and not as a jump between displays.
   */
  fold(degrees: number): Promise<void> {
    const coming = this.#fold === null ? this.#host.modelComing(this) : null;
    if (!coming) {
      this.#wantedFold = null;
      return this.#foldNow(degrees);
    }
    const wanted = { degrees };
    this.#wantedFold = wanted;
    return coming.then(() => {
      if (this.#wantedFold !== wanted) return;
      this.#wantedFold = null;
      return this.#foldNow(degrees);
    });
  }

  /** A fold waiting for the 3D model; a newer one replaces it. */
  #wantedFold: { degrees: number } | null = null;

  #foldNow(degrees: number): Promise<void> {
    const to = Math.min(180, Math.max(0, degrees));
    const fromRest = this.#fold === null;
    this.#fold?.done();
    return new Promise((resolve) => {
      const from = this.hingeAngle;
      const duration = this.#host.transitions ? Math.abs(to - from) / 180 * FOLD_MS : 0;
      const fold: Fold = {
        from, to, start: performance.now(), duration, timer: undefined,
        done: () => {
          clearTimeout(fold.timer);
          clearTimeout(fold.switchTimer);
          if (this.#fold === fold) this.#fold = null;
          resolve();
        },
      };
      this.#fold = fold;
      this.#host.foldStarted(this, to, fromRest);
      if (duration > 0 && this.#host.modelPlays(this)) {
        // The display the fold ends on, as the model decides it, is the one shown throughout: the
        // fold's own display at once, the other one a moment after the fold begins.
        const inner = to >= INNER_FROM ? true : to <= COVER_FROM ? false : this.#inner;
        fold.inner = this.#inner;
        if (inner !== this.#inner) {
          fold.switchTimer = setTimeout(() => {
            if (this.#fold !== fold) return;
            fold.inner = inner;
            this.#setHinge(this.hingeAngle);
          }, MODEL_SWITCH_MS);
        }
      }
      const step = () => {
        if (this.#fold !== fold) return;
        const progress = duration > 0 ? Math.min(1, (performance.now() - fold.start) / duration) : 1;
        // Ease in and out, as a hinge starts and stops.
        const eased = progress < 0.5 ? 2 * progress * progress : 1 - (-2 * progress + 2) ** 2 / 2;
        this.#setHinge(from + (to - from) * eased);
        if (progress >= 1) fold.done();
        else fold.timer = setTimeout(step, 1000 / FOLD_FPS);
      };
      step();
    });
  }

  /** Moves the hinge, switching displays past the thresholds, and tells the streams. */
  #setHinge(angle: number): void {
    this.hingeAngle = angle;
    const inner = this.#fold?.inner ?? (angle >= INNER_FROM ? true : angle <= COVER_FROM ? false : this.#inner);
    const switched = inner !== this.#inner;
    if (switched) {
      this.#hintUntil = 0;
      this.#inner = inner;
      this.displayRevision += 1;
      // The other display shows the same screen of Lakeside at once, with no fade across.
      this.#transition = null;
      this.#look = this.#settledView();
    }
    this.#host.folded(this, switched);
    if (switched) {
      this.version += 1;
      this.#host.deviceChanged(this);
    }
  }

  rename(name: string): void {
    this.name = name;
    this.#host.listChanged();
  }

  log(level: LogLevel, message: string): void {
    this.logs.push({
      time: Date.now(), level, process: this.spec.process, pid: this.#pid,
      subsystem: this.spec.platform === 'ios' ? `${this.spec.bundleId}/app` : 'Lakeside', message,
    });
    if (this.logs.length > 500) this.logs.splice(0, this.logs.length - 500);
  }

  /**
   * The screen changed. A new screen of Lakeside, or a new appearance, fades in from what was
   * shown; the change itself (the screen's controls, the message to the page) takes effect at
   * once, only the picture takes `TRANSITION_MS` to follow.
   */
  #changed(screen?: ScreenName, fade = screen !== undefined): void {
    this.#hintUntil = 0;
    // Lakeside keeps each booking that succeeds.
    if (screen === 'booked') this.memory.bookings.push(`${new Date().toISOString().slice(0, 19)}Z`);
    const before = this.#look;
    const now = this.#settledView();
    this.#look = now;
    if (fade && before && this.#host.transitions && before.layout === now.layout) {
      this.#transition = { from: before, start: performance.now() };
    }
    this.version += 1;
    this.#host.deviceChanged(this, screen);
  }

  /** The view as it stands, with a busy screen's spinner where it is now. */
  #settledView(): View {
    return {
      layout: this.layout(),
      appearance: this.appearance,
      state: this.app.state,
      busyMs: performance.now() - this.app.busySince,
      platform: this.spec.platform,
      otherDisplay: this.spec.inner && (this.#inner ? this.spec.portrait : this.spec.inner),
      prompt: this.spec.id === IPHONE_ID ? this.#host.prompt() : undefined,
    };
  }

  /** What lies over the app changed: a passcode prompt or its digits. */
  redraw(): void { this.#changed(undefined, true); }

  /** How far the fade under way has come, from 0 to 1, or null when there is none. */
  #fadeProgress(): number | null {
    const transition = this.#transition;
    if (!transition) return null;
    const elapsed = (performance.now() - transition.start) / TRANSITION_MS;
    if (elapsed >= 1) {
      this.#transition = null;
      return null;
    }
    // Ease out: quick to start, soft to land, as a system transition.
    return 1 - (1 - Math.max(0, elapsed)) ** 3;
  }

  setAppearance(appearance: Appearance): string | null {
    if (appearance === this.appearance) return null;
    if (!this.layout().pictures[appearance].listing) {
      return `Lakeside’s landscape screens on the ${this.name} are in light appearance only; turn it upright first.`;
    }
    this.appearance = appearance;
    this.#changed(undefined, true);
    return null;
  }

  /** Turns the device; returns why it cannot, or null. */
  setOrientation(requested: Orientation): string | null {
    // Lakeside has no upside-down screens, so a turn past landscape stands the device upright
    // again: the toolbar's single Rotate Left button then cycles portrait, landscape, portrait
    // instead of stopping at a refusal with the device stuck on its side.
    const orientation = requested === 'portraitUpsideDown' ? 'portrait' : requested;
    const landscape = orientation === 'landscapeLeft' || orientation === 'landscapeRight';
    if (landscape && !this.spec.landscape) return `Lakeside runs upright only on the demo’s ${this.name}.`;
    if (landscape && !this.spec.landscape?.pictures[this.appearance].listing) {
      return `Lakeside’s landscape screens on the ${this.name} are in light appearance only; switch it to light first.`;
    }
    if (orientation === this.#orientation) return null;
    this.#orientation = orientation;
    this.#changed();
    this.#host.orientationChanged(this);
    return null;
  }

  view(): View {
    const view = this.#settledView();
    const remaining = this.#hintUntil - Date.now();
    if (remaining > 0) view.hintOpacity = this.#host.transitions ? Math.min(1, remaining / 250) : 1;
    const progress = this.#fadeProgress();
    if (progress !== null && this.#transition) view.transition = { from: this.#transition.from, progress };
    return view;
  }

  /** Whether the screen animates now: a spinner, a screen transition or a tap hint. */
  get animating(): boolean {
    const screen = this.app.state.screen;
    return screen === 'reserving' || screen === 'signing-in' || this.fading || this.#hintUntil > Date.now();
  }

  /** Whether a change of screen is still fading in. */
  get fading(): boolean {
    return this.#fadeProgress() !== null;
  }

  /** A tap at a point of the upright screen, in points; false when the point is off the screen. */
  tapAt(x: number, y: number): boolean {
    const { width, height } = this.layout().size;
    if (!(x >= 0 && y >= 0 && x <= width && y <= height)) return false;
    const control = this.app.tap(this.layout(), x, y);
    if (!control) {
      this.#hintUntil = Date.now() + 850;
      this.#host.deviceChanged(this);
    } else if (this.#hintUntil) {
      this.#hintUntil = 0;
      this.#host.deviceChanged(this);
    }
    return true;
  }

  describe(): Record<string, unknown> {
    return {
      id: this.spec.id, name: this.name, kind: this.spec.kind, platform: this.spec.platform,
      osVersion: this.spec.osVersion, modelName: this.spec.modelName, state: 'booted', canBoot: false,
    };
  }
}

interface Stream {
  id: number;
  session: Session;
  device: DemoDevice;
  /** The frame size in pixels, native portrait. */
  width: number;
  height: number;
  /** The longest side the page asked for, in pixels. */
  maxLongSide: number;
  /** Whether a foldable's posture has been sent, which follows the stream's first frame. */
  postureSent: boolean;
  /**
   * The 3D model the page asked for: the stage it is drawn in, and what plays the recorded
   * shells once they are loaded.
   */
  model: { view: { width: number; height: number }; animator: DuoShellAnimator | null } | null;
  /** The frame rate the page asked for. */
  maxFps: number;
  sequence: number;
  sentVersion: number;
  /** Whether the last frame sent was a fade or tap hint that needs a final clean frame. */
  sentFading: boolean;
  drawing: boolean;
  again: boolean;
  timer: ReturnType<typeof setTimeout> | undefined;
  lastSentAt: number;
}

interface Touch { x: number; y: number }

/** Sizes a stream's frames for the display in use, within the longest side the page asked for. */
function sizeStream(stream: Stream): void {
  Object.assign(stream, streamSize(stream, stream.device.nativeSize));
}

/** A stream's frame size in pixels for a display of `native` points. */
function streamSize(stream: Stream, native: { width: number; height: number }): { width: number; height: number } {
  const { scale } = stream.device.spec;
  const longSide = Math.max(native.width, native.height) * scale;
  const factor = Math.min(1, stream.maxLongSide / longSide) * scale;
  return {
    width: Math.max(1, Math.round(native.width * factor)),
    height: Math.max(1, Math.round(native.height * factor)),
  };
}

const layoutIds = new WeakMap<Layout, number>();
let nextLayoutId = 1;

/**
 * What a frame shows, as a key for the frames drawn ahead; null for a frame that changes as it is
 * shown (a fade, a spinner).
 */
function frameKey(view: View, orientation: Orientation, width: number, height: number): string | null {
  if (view.hintOpacity || view.transition || view.state.screen === 'reserving' || view.state.screen === 'signing-in') return null;
  let id = layoutIds.get(view.layout);
  if (id === undefined) {
    id = nextLayoutId++;
    layoutIds.set(view.layout, id);
  }
  return `${id}|${view.appearance}|${orientation}|${width}x${height}|${JSON.stringify(view.state)}|${JSON.stringify(view.prompt)}`;
}

/** How many frames drawn ahead are kept. */
const DRAWN_AHEAD_LIMIT = 4;

class Session implements HostSession {
  #host: DemoHost;
  #deliver: (event: object) => void;
  #streams = new Map<number, Stream>();
  #touches = new Map<string, Touch>();
  /** The model of a stream that just stopped, kept playing for the stream that replaces it. */
  #parked: { device: DemoDevice; animator: DuoShellAnimator; timer: ReturnType<typeof setTimeout> } | null = null;
  closed = false;
  agents = false;
  devices = false;

  constructor(host: DemoHost, deliver: (event: object) => void) {
    this.#host = host;
    this.#deliver = deliver;
  }

  send(event: object): void {
    if (!this.closed) this.#deliver(event);
  }

  #reply(requestId: number, result: object): void {
    this.send({ type: 'reply', requestId, result });
  }

  #fail(requestId: number, code: 'deviceNotFound' | 'notBooted' | 'unsupported' | 'failed' | 'busy', message: string): void {
    this.#reply(requestId, { type: 'failed', code, message });
  }

  get streams(): Iterable<Stream> { return this.#streams.values(); }

  hasStream(stream: Stream): boolean {
    return this.#streams.get(stream.id) === stream;
  }

  handle(message: ClientMessage): void {
    if (this.closed) return;
    const host = this.#host;
    const device = typeof message.deviceId === 'string' ? host.device(message.deviceId) : undefined;
    const requestId = message.requestId as number;
    switch (message.type) {
      case 'subscribeDevices':
        this.devices = true;
        this.send({ type: 'devices', devices: host.devices.map((entry) => entry.describe()) });
        return;
      case 'subscribeAgents':
        this.agents = true;
        this.send(host.agentsEvent(true));
        return;
      case 'listTools':
        this.#reply(requestId, { type: 'tools', tools: [
          ...TOOLS, ...(host.lockScreen ? UNLOCK_TOOLS : []), ...(host.requests ? [REQUESTS_TOOL] : []),
        ] });
        return;
      case 'startStream':
        this.#startStream(message, device);
        return;
      case 'stopStream':
        this.#stopStream(message.streamId as number);
        return;
      case 'requestKeyframe': {
        const stream = this.#streams.get(message.streamId as number);
        if (stream) {
          stream.sentVersion = -1;
          host.pump(stream);
        }
        return;
      }
      case 'touches':
        if (device) this.#touch(device, message.touches as Array<{ finger: number; phase: string; x: number; y: number }>);
        return;
      case 'foldableTouches': {
        // A foldable's touches name the stream and the display they were made on; touches made
        // on the display before a switch are dropped, as the real host drops them.
        const stream = this.#streams.get(message.streamId as number);
        if (stream && message.displayRevision === stream.device.displayRevision) {
          this.#touch(stream.device, message.touches as Array<{ finger: number; phase: string; x: number; y: number }>);
        }
        return;
      }
      case 'configureFoldableModel': {
        const stream = this.#streams.get(message.streamId as number);
        if (stream) host.configureModel(stream, message);
        return;
      }
      case 'foldableModelAck':
        this.#streams.get(message.streamId as number)?.model?.animator?.ack(Number(message.sequence));
        return;
      case 'text':
        if (device && typeof message.text === 'string') {
          host.visitorInput();
          device.app.type(message.text);
        }
        return;
      case 'key':
        if (device) {
          host.visitorInput();
          device.app.key(Number(message.usage), Number(message.modifiers ?? 0));
        }
        return;
      case 'button':
        // The demo's devices have no system around Lakeside to go back to.
        return;
      case 'setOrientation': {
        if (!device) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
        const refusal = device.setOrientation(message.orientation as Orientation);
        if (refusal) this.#fail(requestId, 'unsupported', refusal);
        else this.#reply(requestId, { type: 'done' });
        return;
      }
      case 'screenshot':
        if (!device) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
        host.screenshot(device).then(
          (png) => this.#reply(requestId, { type: 'screenshot', png, orientation: device.orientation }),
          (error: unknown) => this.#fail(requestId, 'failed', error instanceof Error ? error.message : String(error)),
        );
        return;
      case 'boot':
        if (!device) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
        this.#reply(requestId, { type: 'done' });
        return;
      case 'shutdown':
        if (!device) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
        this.#fail(requestId, 'unsupported', `The demo’s ${device.name} stays on: it is drawn in this page.`);
        return;
      case 'setPosture': {
        if (!device) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
        if (!device.foldable) return this.#fail(requestId, 'unsupported', `The demo’s ${device.name} does not fold.`);
        const target = message.target as { type?: string; posture?: Posture; degrees?: number } | undefined;
        const degrees = target?.type === 'posture' ? POSTURE_ANGLES[target.posture as Posture]
          : target?.type === 'hingeAngle' ? Number(target.degrees) : Number.NaN;
        if (!Number.isFinite(degrees)) return this.#fail(requestId, 'failed', 'There is no such posture.');
        host.visitorInput();
        void device.fold(degrees).then(() => this.#reply(requestId, { type: 'done' }));
        return;
      }
      case 'mediaUploadChunk':
        this.#fail(requestId, 'unsupported', 'The demo’s devices cannot take files: they are drawn in this page.');
        return;
      case 'callTool':
        this.#callTool(requestId, message, device);
        return;
      case 'goodbye':
        this.close();
        return;
      default:
        // feedback, pings: nothing to do for these devices.
        return;
    }
  }

  #startStream(message: ClientMessage, device: DemoDevice | undefined): void {
    const requestId = message.requestId as number;
    if (!device) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
    const codecs = Array.isArray(message.codecs) ? message.codecs : [];
    if (!codecs.includes('mjpeg')) {
      return this.#fail(requestId, 'unsupported',
        'The demo sends the screen as JPEG pictures, and this browser asked for video only.');
    }
    const host = this.#host;
    const fps = Number(message.maxFps) > 0 ? Number(message.maxFps) : 60;
    const stream: Stream = {
      id: host.nextStreamId(),
      session: this,
      device,
      width: 0,
      height: 0,
      maxLongSide: Number(message.maxLongSide) > 0 ? Number(message.maxLongSide) : Number.POSITIVE_INFINITY,
      postureSent: false,
      model: null,
      maxFps: fps,
      sequence: 0,
      sentVersion: -1,
      sentFading: false,
      drawing: false,
      again: false,
      timer: undefined,
      lastSentAt: 0,
    };
    sizeStream(stream);
    this.#streams.set(stream.id, stream);
    this.#reply(requestId, { type: 'streamStarted', info: host.streamInfo(stream) });
    host.pump(stream);
  }

  #stopStream(streamId: number): void {
    const stream = this.#streams.get(streamId);
    if (!stream) return;
    clearTimeout(stream.timer);
    this.#streams.delete(streamId);
    if (!this.#handOverModel(stream)) this.#parkModel(stream);
  }

  /**
   * A stream stops before the page has asked for the model of the one that replaces it (the page
   * asks as it lays its stage out again, which may be after it stops the old stream): the model
   * goes on playing for a moment, unseen, and the new stream's model takes it over when the page
   * asks (`takeParkedModel`). Stopped at once, a fold under way would end in the 2D frame.
   */
  #parkModel(stream: Stream): void {
    const animator = stream.model?.animator;
    if (!animator) return;
    this.#dropParked();
    const timer = setTimeout(() => {
      if (this.#parked?.animator !== animator) return;
      this.#parked = null;
      animator.stop();
    }, PARKED_MODEL_MS);
    this.#parked = { device: stream.device, animator, timer };
  }

  #dropParked(): void {
    const parked = this.#parked;
    if (!parked) return;
    this.#parked = null;
    clearTimeout(parked.timer);
    parked.animator.stop();
  }

  /** The model kept playing for a device's stream that just stopped, if there is one. */
  parkedModel(device: DemoDevice): DuoShellAnimator | null {
    return this.#parked?.device === device ? this.#parked.animator : null;
  }

  /** The model that was playing for a device's stream that just stopped, to go on in a new one. */
  takeParkedModel(device: DemoDevice): DuoShellAnimator | null {
    const parked = this.#parked;
    if (!parked || parked.device !== device) return null;
    this.#parked = null;
    clearTimeout(parked.timer);
    return parked.animator;
  }

  /**
   * A stream stops while the page has just asked for the model of a newer one of the same device:
   * the page replaced it (for a sharper picture, say). The model that plays goes on in the new
   * stream, a turn under way included, rather than stopping and starting again at rest: the page
   * would hold its last shell for the rest of the turn, and a fold begun before the new model
   * started would play in 2D.
   */
  #handOverModel(stream: Stream): boolean {
    const animator = stream.model?.animator;
    if (!animator) return false;
    let heir: Stream | null = null;
    for (const other of this.#streams.values()) {
      if (other.device !== stream.device || other.id < stream.id || !other.model || other.model.animator) continue;
      if (!heir || other.id > heir.id) heir = other;
    }
    if (!heir?.model) return false;
    // The model the page asked for, not started yet, gives way to the one that plays.
    heir.model = { view: heir.model.view, animator };
    animator.moveTo(heir.id, heir.model.view);
    return true;
  }

  /** Touches as the page sends them: a touch that ends near where it began is a tap. */
  #touch(device: DemoDevice, touches: Array<{ finger: number; phase: string; x: number; y: number }>): void {
    if (!Array.isArray(touches)) return;
    this.#host.visitorInput();
    for (const touch of touches) {
      const key = `${device.spec.id}:${touch.finger}`;
      const upright = nativeToUpright({ x: touch.x, y: touch.y }, device.orientation);
      const { width, height } = device.layout().size;
      const point = { x: upright.x * width, y: upright.y * height };
      switch (touch.phase) {
        case 'began':
          this.#touches.set(key, point);
          break;
        case 'ended': {
          const start = this.#touches.get(key);
          this.#touches.delete(key);
          if (start && Math.hypot(point.x - start.x, point.y - start.y) <= 12) device.tapAt(start.x, start.y);
          break;
        }
        case 'cancelled':
          this.#touches.delete(key);
          break;
        default:
          break;
      }
    }
  }

  #callTool(requestId: number, message: ClientMessage, device: DemoDevice | undefined): void {
    const tool = String(message.tool ?? '');
    const lockScreen = device?.spec.kind === 'physical' ? this.#host.lockScreen : null;
    const unlocks = lockScreen !== null && UNLOCK_TOOLS.some((entry) => entry.name === tool);
    const requests = tool === REQUESTS_TOOL.name ? this.#host.requests : null;
    if (!offers(tool) && !unlocks && !requests) {
      return this.#fail(requestId, 'failed', `"${tool}" is not one of the tools a browser may call.`);
    }
    let args: Record<string, unknown> = {};
    try {
      const parsed: unknown = JSON.parse(String(message.argumentsJson ?? '{}'));
      if (parsed && typeof parsed === 'object') args = parsed as Record<string, unknown>;
    } catch {
      args = {};
    }
    // A host tool names no device.
    if (tool === 'fold_timeline' || tool === 'clear_app_data') this.#host.visitorInput();
    const output = requests ? requests.call(args) : unlocks ? lockScreen.call(tool, args) : callHostTool(this.#host.tether, tool, args) ?? (device && callTool(device, tool, args));
    if (!output) return this.#fail(requestId, 'deviceNotFound', 'There is no such device.');
    const reply = (result: ToolOutput) => this.#reply(requestId, {
      type: 'tool', text: result.text, images: result.images ?? [], isError: result.isError ?? false, truncated: false,
    });
    if (output instanceof Promise) {
      void output.then(reply, () => reply({ text: 'The demo could not finish the action.', isError: true }));
    } else {
      reply(output);
    }
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    for (const stream of this.#streams.values()) {
      clearTimeout(stream.timer);
      stream.model?.animator?.stop();
    }
    this.#dropParked();
    this.#streams.clear();
    this.#host.sessionClosed(this);
  }
}

export class DemoHost implements DemoHostLike {
  readonly hostId = HOST_ID;
  readonly hostName = HOST_NAME;
  readonly version = PROTOCOL_VERSION;
  readonly hostPublicKey = HOST_PUBLIC_KEY;
  readonly devices: DemoDevice[];
  /** Tether's settings, as a browser changes them. */
  readonly tether = initialTetherSettings();
  readonly agent: AgentLoop;
  #sessions = new Set<Session>();
  #nextStream = 1;
  #running = true;
  #render: NonNullable<HostOptions['render']>;
  /** Whether a change of screen fades in; off with reduced motion. */
  readonly transitions: boolean;
  #screenshot: NonNullable<HostOptions['screenshot']>;
  #screenListeners = new Set<(change: ScreenChange) => void>();
  #picture: NonNullable<HostOptions['picture']>;
  #feed: Feed | null = null;
  #activity: Activity[] = [];
  #loadShells: HostOptions['shells'];
  #shells: Promise<DuoShells> | null = null;
  /** Starts loading the shells at once, not when the page is idle. */
  #hurryShells: (() => void) | null = null;
  /** The iPhone's lock screen, when the demo shows the Unlock keypad. */
  readonly lockScreen: DemoLockScreen | null;
  /** What the devices need their person for, when the demo shows that. */
  readonly requests: DemoRequests | null;
  /** Whether a fold waited for the model in vain: later ones do not wait. */
  #modelWaitOver = false;
  /** The recorded shells once they are loaded. */
  #loadedShells: DuoShells | null = null;
  /**
   * Frames drawn before they were needed, by what they show (`frameKey`): a foldable's other
   * display, drawn while the page is idle, so a fold does not wait for its first frame there.
   */
  #drawnAhead = new Map<string, Promise<Uint8Array>>();
  #drawAheadPending = new Set<Stream>();

  constructor(options: HostOptions = {}) {
    const now = options.now ?? Date.now;
    const appearance = options.appearance ?? 'light';
    this.#render = options.render ?? renderFrame;
    this.transitions = options.transitions ?? false;
    this.#screenshot = options.screenshot ?? renderScreenshot;
    this.#picture = options.picture ?? renderPicture;
    this.#loadShells = options.shells;
    this.lockScreen = options.unlock ? new DemoLockScreen(options.unlock) : null;
    this.requests = options.request ? new DemoRequests(options.request) : null;
    this.devices = DEVICES.map((spec) => new DemoDevice(this,
      this.lockScreen && spec.id === IPHONE_ID ? { ...spec, kind: 'physical' } : spec, appearance, now));
    if (this.lockScreen) {
      this.lockScreen.onChange = () => {
        this.iphone.redraw();
        if (this.lockScreen?.digits === null) this.requests?.remove('unlock');
      };
    }
    if (this.requests) this.requests.onChange = () => this.iphone.redraw();
    const started = Date.now();
    for (const device of this.devices) {
      device.log('notice', 'launch screen=start signedIn=yes scenario=success server=http://127.0.0.1:8787 remember=no language=en');
      device.logs[0].time = started - 9_000;
    }
    this.agent = new AgentLoop(this, (activity) => this.#publishActivity(activity), options.agent ?? true);
  }

  device(id: string): DemoDevice | undefined {
    return this.devices.find((device) => device.spec.id === id);
  }

  /** The passcode prompt over the iPhone's screen, if one is open. */
  prompt(): View['prompt'] {
    const digits = this.lockScreen?.digits ?? null;
    if (digits !== null) return { title: 'Enter Passcode', digits };
    return this.requests?.prompts ? { title: 'Enter iPhone Passcode for “Lakeside”', digits: 0 } : undefined;
  }

  get iphone(): DemoDevice {
    return this.device(IPHONE_ID) as DemoDevice;
  }

  connect(deliver: (event: object) => void): HostSession {
    const session = new Session(this, deliver);
    this.#sessions.add(session);
    return session;
  }

  /** A device's entry in the list changed. */
  listChanged(): void {
    const event = { type: 'devices', devices: this.devices.map((entry) => entry.describe()) };
    for (const session of this.#sessions) if (session.devices) session.send(event);
  }

  sessionClosed(session: Session): void {
    this.#sessions.delete(session);
  }

  nextStreamId(): number {
    return this.#nextStream++;
  }

  streamInfo(stream: Stream): Record<string, unknown> {
    const native = stream.device.nativeSize;
    return {
      streamId: stream.id,
      deviceId: stream.device.spec.id,
      codec: 'mjpeg',
      width: stream.width,
      height: stream.height,
      pointWidth: native.width,
      pointHeight: native.height,
      orientation: stream.device.orientation,
      capabilities: {
        touch: true, multiTouch: false, keyboard: true, buttons: false, rotation: Boolean(stream.device.spec.landscape),
      },
    };
  }

  /** Called when a device's screen changed; `screen` when Lakeside moved to another screen. */
  deviceChanged(device: DemoDevice, screen?: ScreenName): void {
    for (const stream of this.#streamsOf(device)) this.pump(stream);
    if (this.#feed?.device === device) this.#pumpFeed(this.#feed);
    if (screen) {
      for (const listener of this.#screenListeners) listener({ device: device.spec, screen });
      this.agent.screenChanged(device);
    }
  }

  /**
   * A foldable's hinge moved: its streams get the new posture, and on a switch of display the
   * new display's format first, so that the page takes the frames that follow at their new size.
   */
  folded(device: DemoDevice, switched: boolean): void {
    for (const stream of this.#streamsOf(device)) {
      if (switched) {
        sizeStream(stream);
        // The page hides the picture until the new display's first frame: send it at once.
        stream.sentVersion = -1;
        stream.lastSentAt = 0;
        stream.session.send({ type: 'streamFormat', info: this.streamInfo(stream) });
      }
      if (stream.postureSent) stream.session.send(device.postureEvent(stream.id));
    }
  }

  /**
   * While a page waits for a foldable's 3D model and the recorded shells are loading, a promise
   * that settles when they are loaded, or after `MODEL_WAIT_MS`; null when nothing is coming. The
   * shells start to load at once.
   */
  modelComing(device: DemoDevice): Promise<void> | null {
    const shells = this.#shells;
    if (!shells || this.#loadedShells || this.#modelWaitOver || !this.transitions) return null;
    let wanted = false;
    for (const stream of this.#streamsOf(device)) if (stream.model && !stream.model.animator) wanted = true;
    if (!wanted) return null;
    this.#hurryShells?.();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<void>((resolve) => { timer = setTimeout(resolve, MODEL_WAIT_MS); });
    return Promise.race([shells.then(() => undefined, () => undefined), late]).then(() => {
      clearTimeout(timer);
      if (!this.#loadedShells) this.#modelWaitOver = true;
    });
  }

  /** Whether a page draws a foldable's 3D model now. */
  modelPlays(device: DemoDevice): boolean {
    for (const stream of this.#streamsOf(device)) if (stream.model?.animator) return true;
    for (const session of this.#sessions) if (session.parkedModel(device)) return true;
    return false;
  }

  /**
   * A foldable began to fold toward `degrees`: its 3D models move from now, as a host's do. A model
   * the page asked for that has not started yet starts now, if the foldable was at rest, so that
   * the fold plays in 3D from its first step and not in 2D.
   */
  foldStarted(device: DemoDevice, degrees: number, fromRest: boolean): void {
    for (const stream of this.#streamsOf(device)) {
      const model = stream.model;
      if (!model) continue;
      if (!model.animator && fromRest && this.#loadedShells && this.#running) {
        this.#startAnimator(stream, model, this.#loadedShells);
      }
      model.animator?.fold(degrees);
    }
    for (const session of this.#sessions) session.parkedModel(device)?.fold(degrees);
  }

  /**
   * The page asked for a stream's 3D model, or for it at another size, or for none. The model
   * starts once the recorded shells are loaded, and the page draws the 2D frame until then.
   */
  configureModel(stream: Stream, message: ClientMessage): void {
    if (message.enabled === false) {
      stream.model?.animator?.stop();
      stream.model = null;
      return;
    }
    if (!this.#loadShells || !stream.device.foldable) {
      stream.session.send({ type: 'foldableModelUnavailable', streamId: stream.id });
      return;
    }
    const view = { width: Number(message.viewWidth), height: Number(message.viewHeight) };
    if (!(view.width > 0 && view.height > 0)) return;
    if (stream.model) {
      stream.model.view = view;
      stream.model.animator?.resize(view);
      return;
    }
    const parked = stream.session.takeParkedModel(stream.device);
    if (parked) {
      // The page replaced a stream whose model was playing: it goes on in this one.
      stream.model = { view, animator: parked };
      parked.moveTo(stream.id, view);
      return;
    }
    const model: NonNullable<Stream['model']> = { view, animator: null };
    stream.model = model;
    this.#shellsLoaded(stream).then(
      (shells) => this.#startModel(stream, model, shells),
      (error: unknown) => {
        console.warn(error);
        if (stream.model !== model) return;
        stream.model = null;
        stream.session.send({ type: 'foldableModelUnavailable', streamId: stream.id });
      },
    );
  }

  /**
   * The recorded shells, loaded once, when the page has a moment after the Duo's first picture: the
   * file is the largest the demo loads, and must not hold up the picture or what it needs.
   */
  #shellsLoaded(stream: Stream): Promise<DuoShells> {
    const load = this.#loadShells;
    if (!load) return Promise.reject(new Error('The demo has no recorded shells.'));
    this.#shells ??= new Promise<void>((resolve) => {
      this.#hurryShells = resolve;
      const idle = (globalThis as { requestIdleCallback?: (run: () => void, options: { timeout: number }) => void }).requestIdleCallback;
      const afterPicture = () => {
        if (!stream.postureSent && !stream.session.closed) {
          setTimeout(afterPicture, 50);
          return;
        }
        setTimeout(() => {
          if (idle) idle(() => resolve(), { timeout: SHELLS_IDLE_MS });
          else setTimeout(resolve, SHELLS_IDLE_MS / 3);
        }, SHELLS_AFTER_PICTURE_MS);
      };
      afterPicture();
    }).then(load).then((shells) => {
      this.#loadedShells = shells;
      return shells;
    });
    return this.#shells;
  }

  /** Starts a stream's model from where its Duo is, once the Duo is not folding. */
  #startModel(stream: Stream, model: NonNullable<Stream['model']>, shells: DuoShells): void {
    // Gone, or started already as a fold began.
    if (stream.model !== model || model.animator || stream.session.closed || !stream.session.hasStream(stream)) return;
    const device = stream.device;
    if (device.folding || !this.#running) {
      // Switching to the model mid-fold would jump: it waits for the Duo to come to rest.
      setTimeout(() => this.#startModel(stream, model, shells), 100);
      return;
    }
    this.#startAnimator(stream, model, shells);
  }

  /** Starts a stream's model now, from where its Duo is. */
  #startAnimator(stream: Stream, model: NonNullable<Stream['model']>, shells: DuoShells): void {
    const device = stream.device;
    model.animator = shells.animate({
      streamId: stream.id,
      view: model.view,
      display: device.display ?? 'inner',
      hingeAngle: device.hingeAngle,
      animate: this.transitions,
      send: (event) => stream.session.send(event),
      nowUs,
      running: () => this.#running && !stream.session.closed,
    });
  }

  orientationChanged(device: DemoDevice): void {
    for (const stream of this.#streamsOf(device)) {
      stream.session.send({ type: 'orientationChanged', streamId: stream.id, orientation: device.orientation });
    }
  }

  *#streamsOf(device: DemoDevice): Iterable<Stream> {
    for (const session of this.#sessions) {
      for (const stream of session.streams) if (stream.device === device) yield stream;
    }
  }

  /** The time between two frames of a stream now: the display's rate for a fade. */
  #interval(stream: Stream): number {
    return 1000 / Math.min(stream.maxFps, stream.device.fading ? DISPLAY_FPS : BUSY_FPS);
  }

  /** Sends a stream the screen as it is now, if it has not seen it, and keeps animations going. */
  pump(stream: Stream): void {
    if (!this.#running || stream.session.closed) return;
    if (stream.drawing) {
      stream.again = true;
      return;
    }
    const device = stream.device;
    if (stream.sentVersion === device.version && !device.animating && !stream.sentFading) return;
    const wait = stream.lastSentAt + this.#interval(stream) - performance.now();
    if (wait > 0) {
      clearTimeout(stream.timer);
      stream.timer = setTimeout(() => this.pump(stream), wait);
      return;
    }
    stream.drawing = true;
    stream.again = false;
    const version = device.version;
    const revision = device.displayRevision;
    // The frame's capture time is when the host begins to draw it, as a real host takes it when
    // the display hands over a picture, before encoding: the page measures its latency from it.
    const captureTimeUs = nowUs();
    const view = device.view();
    this.#frame(view, device.orientation, stream.width, stream.height).then((data) => {
      stream.drawing = false;
      if (stream.session.closed || !this.#running) return;
      if (revision !== device.displayRevision) {
        // Drawn for the display the foldable has just left: draw the new one instead.
        this.pump(stream);
        return;
      }
      stream.sequence += 1;
      stream.sentVersion = version;
      stream.sentFading = Boolean(view.transition || view.hintOpacity);
      stream.lastSentAt = performance.now();
      stream.session.send({
        type: 'videoFrame', streamId: stream.id, sequence: stream.sequence, captureTimeUs,
        keyframe: true, parameterSets: [], data,
      });
      if (device.foldable && !stream.postureSent) {
        // The posture follows the first frame, once the page has taken the stream as started:
        // it tells the page the device folds, and the page shows its fold controls.
        stream.postureSent = true;
        stream.session.send(device.postureEvent(stream.id));
      }
      if (stream.again || device.version !== version || device.animating || stream.sentFading) {
        clearTimeout(stream.timer);
        stream.timer = setTimeout(() => this.pump(stream), stream.again ? 0 : this.#interval(stream));
      } else {
        this.#drawAhead(stream);
      }
    }, (error: unknown) => {
      stream.drawing = false;
      console.warn(error);
    });
  }

  /** A stream's frame: one drawn ahead if it shows the same, or drawn now. */
  #frame(view: View, orientation: Orientation, width: number, height: number): Promise<Uint8Array> {
    const key = frameKey(view, orientation, width, height);
    const ahead = key === null ? undefined : this.#drawnAhead.get(key);
    // A copy: the page may hand the bytes it is sent to its decoder.
    if (ahead) return ahead.then((data) => data.slice());
    return this.#render(view, orientation, width, height);
  }

  /**
   * Once a foldable's stream is at rest, draws the first frame of its other display when the page
   * is idle. A fold switches display partway through, while the 3D model turns: drawing and
   * encoding that frame then, on the page's own thread, held the turn up and left the screen
   * black until it came (most of all in Safari, the first time).
   */
  #drawAhead(stream: Stream): void {
    if (!stream.device.foldable || this.#drawAheadPending.has(stream)) return;
    this.#drawAheadPending.add(stream);
    const idle = (globalThis as { requestIdleCallback?: (run: () => void, options: { timeout: number }) => void }).requestIdleCallback;
    const run = () => {
      this.#drawAheadPending.delete(stream);
      const device = stream.device;
      if (!this.#running || stream.session.closed || device.folding || device.animating) return;
      const other = device.otherDisplay();
      if (!other) return;
      const { width, height } = streamSize(stream, other.nativeSize);
      const key = frameKey(other.view, other.orientation, width, height);
      if (key === null || this.#drawnAhead.has(key)) return;
      const drawing = this.#render(other.view, other.orientation, width, height);
      this.#drawnAhead.set(key, drawing);
      drawing.catch(() => this.#drawnAhead.delete(key));
      while (this.#drawnAhead.size > DRAWN_AHEAD_LIMIT) {
        this.#drawnAhead.delete(this.#drawnAhead.keys().next().value as string);
      }
    };
    if (idle) idle(run, { timeout: 1000 });
    else setTimeout(run, 200);
  }

  screenshot(device: DemoDevice): Promise<Uint8Array> {
    return this.#screenshot(device.view());
  }

  /** Stops or resumes the frames and the agent, as the landing page or the tab's visibility asks. */
  setRunning(running: boolean): void {
    if (running === this.#running) return;
    this.#running = running;
    this.agent.setRunning(running);
    if (!running) return;
    if (this.#feed) {
      this.#feed.sentVersion = -1;
      this.#pumpFeed(this.#feed);
    }
    for (const session of this.#sessions) {
      for (const stream of session.streams) {
        stream.sentVersion = -1;
        this.pump(stream);
        stream.model?.animator?.resume();
      }
    }
  }

  get running(): boolean { return this.#running; }

  /**
   * Copies one device's screen to `deliver`: a picture at once, then one on every change of what
   * it shows (the screens, typed text, the spinner, fades), at most `MIRROR_FPS` a second and
   * none while the demo is stopped. The pictures are `width` pixels wide at most, and never wider
   * than the screen's own pictures. One device at a time: a new one takes over, and null stops.
   * Returns false, changing nothing, for an unknown device.
   */
  mirror(deviceId: string | null, deliver?: (frame: MirrorFrame) => void, width = MIRROR_MAX_WIDTH): boolean {
    const device = deviceId === null ? null : this.device(deviceId);
    if (device === undefined || (device && !deliver)) return false;
    if (this.#feed) clearTimeout(this.#feed.timer);
    this.#feed = null;
    if (!device || !deliver) return true;
    const wanted = Number.isFinite(width) && width > 0 ? width : MIRROR_MAX_WIDTH;
    this.#feed = {
      device, deliver, width: Math.max(1, Math.min(MIRROR_MAX_WIDTH, Math.round(wanted))),
      sentVersion: -1, sentFading: false, drawing: false, again: false, timer: undefined, lastSentAt: 0,
    };
    this.#pumpFeed(this.#feed);
    return true;
  }

  /** The device whose screen is copied, if any. */
  get mirrored(): DemoDevice | null {
    return this.#feed?.device ?? null;
  }

  #pumpFeed(feed: Feed): void {
    if (!this.#running || this.#feed !== feed) return;
    if (feed.drawing) {
      feed.again = true;
      return;
    }
    const device = feed.device;
    if (feed.sentVersion === device.version && !device.animating && !feed.sentFading) return;
    const interval = 1000 / (device.fading ? MIRROR_FPS : BUSY_FPS);
    const wait = feed.lastSentAt + interval - performance.now();
    if (wait > 0) {
      clearTimeout(feed.timer);
      feed.timer = setTimeout(() => this.#pumpFeed(feed), wait);
      return;
    }
    feed.drawing = true;
    feed.again = false;
    const version = device.version;
    const view = device.view();
    const points = { ...view.layout.size };
    const width = Math.min(feed.width, points.width * PICTURE_SCALE);
    const height = Math.max(1, Math.round(points.height * width / points.width));
    this.#picture(view, width, height).then((picture) => {
      feed.drawing = false;
      if (this.#feed !== feed || !this.#running) {
        (picture as { close?: () => void } | null)?.close?.();
        return;
      }
      feed.sentVersion = version;
      feed.sentFading = Boolean(view.transition || view.hintOpacity);
      feed.lastSentAt = performance.now();
      feed.deliver({ device: device.spec, picture, points });
      if (feed.again || device.version !== version || device.animating || feed.sentFading) {
        clearTimeout(feed.timer);
        feed.timer = setTimeout(() => this.#pumpFeed(feed), feed.again ? 0 : interval);
      }
    }, (error: unknown) => {
      feed.drawing = false;
      console.warn(error);
    });
  }

  /** The visitor touched or typed: the agent keeps away for a while. */
  visitorInput(): void {
    this.agent.pause(AGENT_PAUSE_MS);
  }

  /**
   * A tap from another client, at a point of a device's upright screen in points. Unknown devices
   * and points off the screen are ignored. Returns whether the tap reached the screen.
   */
  tapFromParent(deviceId: string, x: number, y: number): boolean {
    const device = this.device(deviceId);
    if (!device || !Number.isFinite(x) || !Number.isFinite(y)) return false;
    const { width, height } = device.layout().size;
    if (x < 0 || y < 0 || x > width || y > height) return false;
    this.visitorInput();
    return device.tapAt(x, y);
  }

  onScreen(listener: (change: ScreenChange) => void): () => void {
    this.#screenListeners.add(listener);
    return () => this.#screenListeners.delete(listener);
  }

  agentsEvent(replaces: boolean, activity: Activity[] = this.#activity): Record<string, unknown> {
    return {
      type: 'agents',
      server: { status: 'running', agents: this.agent.enabled ? 1 : 0 },
      driving: this.agent.driving ? [IPHONE_ID] : [],
      replaces,
      activity: [...activity],
      setup: [],
    };
  }

  #publishActivity(activity: Activity | null): void {
    if (activity) {
      const index = this.#activity.findIndex((entry) => entry.id === activity.id);
      if (index >= 0) this.#activity[index] = activity;
      else this.#activity.unshift(activity);
      if (this.#activity.length > 100) this.#activity.length = 100;
    }
    const event = this.agentsEvent(false, activity ? [activity] : []);
    for (const session of this.#sessions) if (session.agents) session.send(event);
  }

  /** The size of a device's upright screen now, in points. */
  screenSize(device: DemoDevice): { width: number; height: number } {
    const { width, height } = device.nativeSize;
    return uprightSize(width, height, device.orientation);
  }
}

let shared: DemoHost | null = null;

/** The page's one demo host, made on first use. */
export function demoHost(options?: HostOptions): DemoHost {
  shared ??= new DemoHost(options);
  return shared;
}
