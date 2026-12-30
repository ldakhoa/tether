// The live picture of one device: starts and stops its stream, decodes H.264 or MJPEG frames
// and draws them upright on the canvas, inside the device's drawn body (frame.ts) as
// the Mac window shows it. Decoded frames wait in a small queue and an animation-frame loop shows
// them on the display's refresh; `Presenter` (presenter.ts) decides which frame each refresh shows.

import { onGamutChange, onPixelRatioChange } from './displayChanges.ts';
import { displayFps, onDisplayFps } from './displayRate.ts';
import {
  catalogEntry,
  foldableDisplayKind,
  foldableDisplayLabel,
  frameLayout,
  frameMargin,
  hingeBend,
  hingePanels,
  isAppleFoldable,
  picturePlace,
  pixelExactScale,
  placeholderLayout,
  shapeForDevice,
  unbendPoint,
  withinScreen,
  zoomInScale,
  zoomOutScale,
  postureAngle,
  BARE_SHAPE,
} from './frame.ts';
import { PREVIEW_VERSION } from './sessions.ts';
import { isStreamHeld, noteRestart } from './streamHold.ts';
import type { FrameLayout, FrameShape, HingeBend } from './frame.ts';
import {
  FOLDABLE_3D_PROTOCOL_VERSION,
  Foldable3DCanvas,
  hitTestButtons,
  nativeToView3D,
  treePointForView3D,
  viewToNative3D,
} from './foldable3d.ts';
import type { FoldableModelFrame, RenderedFoldFrame } from './foldable3d.ts';
import { androidFoldPose } from './androidFold3d.ts';
import { bench, measureSharpness } from './bench.ts';
import type { CaptureScreen } from './flowCapture.ts';
import { Presenter } from './presenter.ts';
import type { QueuedFrame } from './presenter.ts';
import { bitmapPicture, decodeJpeg, forceSoftware, pictureColorSpace, hasSoftwareH264, hasWebCodecs, MJPEG_PROTOCOL_VERSION, streamCodecs } from './streamCodec.ts';
import { streamLatency } from './streamLatency.ts';
import { SoftwareVideoDecoder } from './softwareVideo.ts';
import { placeSideButtons, sideButtons } from './frameButtons.ts';
import type { PlacedButton } from './frameButtons.ts';
import type { LiveStore } from './liveStore.ts';
import type { DecodedPicture, StreamCodecPreference } from './streamCodec.ts';
import { ScreenCanvases } from './screenCanvases.ts';
import type { Connection, VideoFrameMessage } from './connection.ts';
import { streamLongSide } from './transport.ts';
import { FleetQuality } from './fleetQuality.ts';
import { stall } from './sessionStatus.ts';
import type { Stall } from './sessionStatus.ts';
import type {
  Device,
  DeviceCapabilities,
  ElementHighlight,
  FoldableState,
  HardwareButton,
  MirrorStatus,
  Orientation,
  Point,
  Protocol,
  Rect,
  Size,
  StreamInfo,
  VideoCodec,
} from '../types.ts';
import { errorMessage } from '../types.ts';

const MAX_DECODE_QUEUE = 2;
/**
 * A longer queue is no reason to drop a frame until the oldest in it has waited this long, in ms.
 * A link that stopped for a moment delivers what it held all at once, and a hardware decoder is
 * through that sooner than a new keyframe could come: the presenter then shows only the newest.
 */
const MAX_DECODE_WAIT_MS = 100;
/**
 * The same for a decoder that has given no picture since it was started. Starting one can take a
 * busy computer longer than decoding a burst does, and starting it again would take as long again.
 */
const MAX_DECODER_START_MS = 1000;
/** How often a decoder is started again without having given a picture before it counts as failed. */
const MAX_DECODER_STARTS = 3;
const MAX_DECODER_FAILURES = 3;

/** What a device is drawn from (`DeviceHint`). */
const LOOKS = ['platform', 'name', 'modelName', 'modelIdentifier', 'enclosureColor'] as const;

export { screenCanvas } from './screenCanvases.ts';

/**
 * The most pixels the page asks for on a stream's longer side. Every current phone and tablet
 * screen fits (the largest iPhone is 2,868 pixels long, the 13-inch iPad 2,752, foldables' inner
 * screens under 3,000), so a screen shown at least that large arrives at its native size; the host
 * never enlarges a smaller one. 3,200 by 2,000 at 60 fps stays inside H.264 level 5.2.
 */
export const MAX_LONG_SIDE = 3200;
export const MIN_LONG_SIDE = 320;
const RESIZE_DELAY_MS = 400;
/**
 * How much longer the picture must keep its size, and the person's hands be off the device, before
 * a stream that is only a little too large or too small is asked for again at the size shown.
 */
const SHARPEN_DELAY_MS = 1200;
const ZOOM_ANIMATION_MS = 240;
/**
 * How long nobody may see the device (a background tab, a minimized window, a device scrolled out
 * of view) before the page gives its stream back to the host. Each stream costs the host a capture,
 * an encoder and, for a foldable, a 3D renderer, and the page a decoder, so devices left out of
 * sight would otherwise add up. A shorter look away keeps the stream and comes back without a restart.
 */
export const HIDDEN_RELEASE_MS = 10_000;

export function wantedLongSide(cssLength: number, pixelRatio: number): number {
  const pixels = Math.ceil(cssLength * (pixelRatio > 0 ? pixelRatio : 1));
  return Math.min(MAX_LONG_SIDE, Math.max(MIN_LONG_SIDE, pixels));
}

/** Whether the stream has all the pixels the device has: the host never enlarges, so there are no more to ask for. */
function hasAllPixels({ requested, encoded }: { requested: number; encoded: number }): boolean {
  return requested === 0 || encoded < requested - 2;
}

/**
 * The size to ask for the stream at again now that the page shows it `wanted` pixels long, or null
 * to keep it. While the size may still change, a stream that is a little off is kept. Once it has
 * `settled`, the stream gets the size it is shown at: a browser that scales a picture even
 * slightly softens its text.
 */
export function resizedLongSide({
  wanted,
  requested,
  encoded,
  settled = false,
}: {
  wanted: number;
  requested: number;
  encoded: number;
  settled?: boolean;
}): number | null {
  if (!(wanted > 0 && encoded > 0)) return null;
  // The host makes both sides even, so one pixel off is what was asked for.
  const tooSmall = settled ? wanted > encoded + 1 : wanted > encoded * 1.15;
  const tooLarge = settled ? wanted < encoded - 1 : wanted * 1.25 < encoded;
  if (settled && wanted === requested) return null;
  return (tooSmall && !hasAllPixels({ requested, encoded })) || tooLarge ? wanted : null;
}

/**
 * The stream size for a foldable once both of its screens have been shown. A stream asked for
 * while only one screen had been seen (the page connected with the device folded, say) was sized
 * for that screen; when the other needs more, however little, the stream is asked for once more at
 * that size, so the picture does not depend on the posture the page happened to connect in. That
 * waits (`'later'`) until the screen the stream now shows has drawn a picture: a new stream while
 * the screen just turned toward the viewer is still lighting would make it wait for its first
 * picture again. After that the usual margins of `resizedLongSide` apply. Null keeps the stream.
 */
export function foldableLongSide({
  wanted,
  requested,
  encoded,
  sizedForBoth,
  screenShown,
}: {
  wanted: number;
  requested: number;
  encoded: number;
  /** The stream was asked for when both screens' sizes were known. */
  sizedForBoth: boolean;
  /** The screen the stream shows has drawn a picture since the last fold. */
  screenShown: boolean;
}): number | null | 'later' {
  if (!sizedForBoth && wanted > 0 && encoded > 0) {
    const atDeviceResolution = encoded < requested - 2;
    if (wanted > encoded + 2 && !atDeviceResolution) return screenShown ? wanted : 'later';
  }
  return resizedLongSide({ wanted, requested, encoded });
}

export type TouchTarget =
  | { type: 'touches'; deviceId: string }
  | { type: 'foldableTouches'; streamId: number; displayRevision: number };

export interface MirrorFrameParts {
  body?: HTMLElement | null;
  cutout?: HTMLElement | null;
  homeButton?: HTMLElement | null;
  hinge?: HTMLElement | null;
  foldPanels?: HTMLElement | null;
  /** Where the buttons on the drawn device's sides are, for the page to make them work. */
  sideButtons?: LiveStore<PlacedButton[]>;
}

export interface MirrorOptions {
  protocol: Protocol;
  connection: Connection;
  stage: HTMLDivElement;
  canvas: HTMLCanvasElement;
  modelCanvas?: HTMLCanvasElement | null;
  modelOverlay?: SVGSVGElement | null;
  frame?: MirrorFrameParts;
  preview?: { maxLongSide: number; maxFps: number };
  /** Asks for as many frames a second as the display shows, up to 120, instead of at most 60. */
  followsDisplayRate?: boolean;
  /**
   * How much larger than its layout the stage is drawn: the canvas's zoom, which is a transform the
   * stage's own size does not show. The stream is asked for at the size the screen is drawn.
   */
  displayScale?: number;
  codecPreference?: StreamCodecPreference;
  /**
   * Whether a stream the host ended stays as it ended when the connection drops, saying why: on a
   * host that keeps sessions it does (see `endedStays`). Otherwise the lost connection is the
   * reason the picture ended, and the page starts it again when the connection is back.
   */
  keepsEnded?: () => boolean;
  /**
   * Whether a gesture is under way, which ends with the stream it began on. The page then does not
   * ask for the stream again because of its size or its frame rate.
   */
  inUse?: () => boolean;
  /** Older hosts can only open a device. Recheck the original choice before each restart. */
  canRestartLegacy?: (deviceId: string) => boolean;
  /**
   * Told when the stream of a device ends for a reason other than the connection dropping, with
   * that reason, and with `null` when it is started or stopped again: so the page knows which
   * devices it leaves ended, and neither shows them to the host nor starts them, until chosen.
   */
  onEnded?: (deviceId: string, reason: string | null) => void;
  onChange: () => void;
}

export interface ZoomState {
  mode: 'fit' | number;
  scale: number;
  fitScale: number;
  canZoomIn: boolean;
  canZoomOut: boolean;
}

interface FoldTile {
  panel: HTMLDivElement;
  body: HTMLDivElement;
  canvas: HTMLCanvasElement;
  hinge: HTMLDivElement;
  overlay: HTMLDivElement;
  highlight: HTMLDivElement;
  context: CanvasRenderingContext2D | null;
}

/** A decoded picture waiting for its refresh, with what reporting it needs. */
interface PendingPicture {
  picture: DecodedPicture;
  streamId: number;
  /** The encoded frame's length, for the backlog the host is told about. */
  size: number;
}

interface DecoderConfig {
  codec: string;
  description: Uint8Array<ArrayBuffer>;
  /** The colour description in the SPS, when it has one. */
  colorSpace?: VideoColorSpaceInit;
}

interface MirrorCounters {
  received: number;
  keyframes: number;
  decoding: number;
  drawn: number;
  presented: number;
  droppedWaiting: number;
  droppedQueue: number;
  resets: number;
  mostQueued: number;
  width: number;
  height: number;
  decodeUs: number[];
}

export class Mirror {
  #protocol: Protocol;
  #connection: Connection;
  #preview: MirrorOptions['preview'];
  #stage: HTMLDivElement;
  /** The canvas the picture is drawn on: the one the page gave, or the Display P3 one. */
  #canvas: HTMLCanvasElement;
  #context: CanvasRenderingContext2D | null;
  #screens: ScreenCanvases;
  #onChange: () => void;
  #parts: MirrorFrameParts;
  #device: Device | null = null;
  #screenRect: Rect | null = null;
  #bodyRect: Rect | null = null;
  #hasHomeButton = false;
  #screenRadius = '';
  #foldableCorners: number[] | null = null;
  #bend: HingeBend | null = null;
  #foldPanels: HTMLElement | null | undefined;
  #foldTiles: FoldTile[] = [];
  #panelBox: Rect | null = null;
  #modelCanvas: HTMLCanvasElement | null = null;
  #modelOverlay: SVGSVGElement | null = null;
  #foldable3D: Foldable3DCanvas | null = null;
  #model3dSupported = false;
  #model3dUnavailable = false;
  #lastModelConfig: string | null = null;
  #wasLiveVideo3D = false;
  #modelOffset: Point = { x: 0, y: 0 };
  #targetModelSize: Size | null = null;
  #zoomMode: 'fit' | number = 'fit';
  #showsFrame = true;
  #currentScale = 0;
  #fitScale = 0;
  #zoomAnimTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #maxFps: number;
  readonly #followsDisplayRate: boolean;
  #displayScale: number;
  /** The frame rate the running stream was asked for. */
  #streamFps = 0;
  #quality: FleetQuality | null = null;

  deviceId: string | null = null;
  info: StreamInfo | null = null;
  orientation: Orientation = 'portrait';
  posture: FoldableState | null = null;
  status: MirrorStatus = 'idle';
  reason = '';
  /** Whether the stream ended because the connection dropped, not because the host ended it. */
  endedByConnection = false;

  #streamId: number | null = null;
  #unsubscribeVideo?: () => void;
  #pendingStart: AbortController | null = null;
  #pendingResize: AbortController | null = null;
  #requestedLongSide = 0;
  #drawnStreamId: number | null = null;
  #drawnRevision: number | null | undefined = null;
  #recording: { longSide: number; ready: () => void; fail: (reason: unknown) => void } | null = null;
  #codecPreference: StreamCodecPreference;
  #switchingToMjpeg = false;
  /** The browser's H.264 decoder gave up on this device's screen, so it comes as JPEG. */
  #decoderGaveUp = false;
  #lastScreenLength = 0;
  /**
   * A foldable's two screens are shown at different sizes. The stream asks for the larger of the
   * sizes each screen was last shown at, so that a fold does not start the new screen at the old
   * screen's size and replace the stream (a new encoder and keyframe) once the page notices.
   */
  #foldableLongSides: Partial<Record<'cover' | 'inner', number>> = {};
  /** The stream that runs was sized knowing both of a foldable's screens. */
  #sizedForBothScreens = false;
  /** A recording is over whose stream had the device's own size: the size shown is wanted again. */
  #restoresSize = false;
  /** A picture of the screen the stream now shows has been drawn (false right after a fold). */
  #displayDrawn = false;
  #sharingMicrophone = false;
  #resizeTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  /** When the person last touched or typed on the device. */
  #inputAt = -Infinity;
  /** The first frame of a stream that has arrived since one was last drawn. */
  #undrawn: { streamId: number; sinceMs: number } | null = null;
  #restTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  /** Whether the device is in the part of the page that shows, or near it (`setInView`). */
  #inView = true;
  /** Set while the stream is given back because nobody sees the device; it restarts when seen. */
  #resting = false;
  /** The picture shown is the last one from before a rest: no stream has drawn over it yet. */
  #stale = false;
  #previewOnly = false;
  #keepsEnded: MirrorOptions['keepsEnded'];
  #inUse: MirrorOptions['inUse'];
  #canRestartLegacy: MirrorOptions['canRestartLegacy'];
  #decoder: VideoDecoder | SoftwareVideoDecoder | null = null;
  #useSoftware = false;
  #jpegDecode: AbortController | null = null;
  #pendingJpeg: VideoFrameMessage | null = null;
  #config: DecoderConfig | null = null;
  #awaitingKeyframe = true;
  #failures = 0;
  #drawnTurns = 0;
  #sizes = new Map<number, { size: number; receivedUs: number }>();
  /** Whether the decoder has given a picture since it was last started. */
  #decoderStarted = false;
  /** How many starts in a row the browser's decoder was given up on before it gave a picture. */
  #failedStarts = 0;
  #counters: MirrorCounters = newCounters();
  #drawnSinceFrame = false;
  #presenter = new Presenter<PendingPicture>();
  #switchingDevice = false;
  /** The pending animation frame of the presentation loop, or 0 when the loop is stopped. */
  #presentHandle = 0;
  #earlyTimer?: ReturnType<typeof setTimeout>;
  /** A paint between refreshes. Keep only the receipt, never the decoded picture. */
  #pendingPresentation?: { streamId: number; captureUs: number; size: number };
  #countingPresented = false;
  /** Whether the last picture drawn was Display P3. */
  #wideGamut = false;
  #cleanups: Array<() => void> = [];
  #destroyed = false;
  #onEnded: ((deviceId: string, reason: string | null) => void) | undefined;

  constructor({
    protocol, connection, stage, canvas, modelCanvas = null, modelOverlay = null, frame = {}, preview, followsDisplayRate = false,
    displayScale = 1, codecPreference = 'auto', keepsEnded, inUse, canRestartLegacy, onEnded, onChange,
  }: MirrorOptions) {
    this.#onEnded = onEnded;
    this.#keepsEnded = keepsEnded;
    this.#inUse = inUse;
    this.#canRestartLegacy = canRestartLegacy;
    this.#maxFps = preview?.maxFps ?? 60;
    this.#followsDisplayRate = followsDisplayRate && !preview;
    this.#displayScale = displayScale > 0 ? displayScale : 1;
    this.#protocol = protocol;
    this.#parts = frame;
    this.#foldPanels = frame.foldPanels;
    if (this.#foldPanels) {
      this.#foldPanels.replaceChildren();
      this.#foldTiles = [makeFoldTile(), makeFoldTile()];
      for (const { panel } of this.#foldTiles) this.#foldPanels.append(panel);
    }
    this.#connection = connection;
    this.#preview = preview;
    this.#codecPreference = codecPreference;
    this.#stage = stage;
    this.#screens = new ScreenCanvases(canvas);
    this.#canvas = canvas;
    this.#context = this.#screens.base.context;
    this.#modelCanvas = modelCanvas;
    this.#modelOverlay = modelOverlay;
    this.#model3dSupported = Boolean(modelCanvas) && Foldable3DCanvas.isSupported();
    this.#onChange = onChange;

    this.#cleanups.push(
      connection.on('streamFormat', ({ info }: { info: StreamInfo }) => {
        if (info.streamId === this.#streamId) this.#format(info);
      }),
      connection.on('postureChanged', (posture: FoldableState) => {
        if (posture.streamId !== this.#streamId) return;
        this.posture = posture;
        this.#syncFoldableModel();
        this.#changed();
      }),
      connection.on('foldableModelFrame', (modelFrame: FoldableModelFrame) => this.#onFoldableModelFrame(modelFrame)),
      connection.on('foldableModelUnavailable', ({ streamId }: { streamId: number }) =>
        this.#onFoldableModelUnavailable(streamId)),
      connection.on('orientationChanged', ({ streamId, orientation }: { streamId: number; orientation: Orientation }) => {
        if (streamId !== this.#streamId) return;
        this.orientation = orientation;
        this.#turnPicture();
        this.#changed();
      }),
      connection.on('streamEnded', ({ streamId, reason }: { streamId: number; reason?: string }) => {
        if (streamId !== this.#streamId) return;
        this.#end(reason || 'Tether stopped the picture.');
      }),
      connection.on('disconnected', () => {
        if (!this.deviceId || this.status === 'idle') return;
        // A stream the host ended stays as it ended, with its reason.
        if (this.status === 'ended' && keepsEnded?.()) return;
        this.#end('The connection to Tether was lost.', true);
      }),
    );

    const observer = new ResizeObserver(() => this.layout());
    observer.observe(stage);
    this.#cleanups.push(() => observer.disconnect());
    const onResize = () => {
      // The window may have moved to a display with another pixel ratio.
      this.#placePicture();
      this.#scheduleResize();
      this.#syncFoldableModel();
    };
    if (this.#followsDisplayRate) {
      this.#cleanups.push(onDisplayFps((fps) => {
        this.#maxFps = fps;
        this.#scheduleResize();
      }));
    }
    window.addEventListener('resize', onResize);
    this.#cleanups.push(() => window.removeEventListener('resize', onResize), onPixelRatioChange(onResize));
    this.#cleanups.push(onGamutChange(() => {
      // Which canvas shows a Display P3 picture depends on the display, and the picture itself is
      // gone once drawn: a still one has to come again.
      if (this.#wideGamut) this.#requestKeyframe();
    }));
    if (typeof globalThis.matchMedia === 'function') {
      const scheme = globalThis.matchMedia('(prefers-color-scheme: light)');
      const onScheme = () => this.#syncFoldableModel();
      scheme.addEventListener('change', onScheme);
      this.#cleanups.push(() => scheme.removeEventListener('change', onScheme));
    }
    const onVisibility = () => {
      this.#quality?.resetSamples();
      if (document.visibilityState !== 'visible') {
        this.#cancelEarlyPaint();
        this.#scheduleRest();
        return;
      }
      if (this.#isSeen) this.#wake();
      if (this.#streamId !== null) {
        // The decoder stays live during a short absence. Keep accepting its deltas
        // while the refresh request is in flight. A decoder reset still requires a key.
        this.#requestKeyframe();
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    this.#cleanups.push(() => document.removeEventListener('visibilitychange', onVisibility));
  }

  #requestKeyframe(): void {
    if (this.#streamId === null) return;
    bench?.keyframeRequested();
    this.#connection.send({ type: 'requestKeyframe', streamId: this.#streamId });
  }

  destroy(): void {
    this.#destroyed = true;
    clearTimeout(this.#zoomAnimTimer);
    this.stop();
    if (this.#presentHandle) cancelAnimationFrame(this.#presentHandle);
    this.#presentHandle = 0;
    this.#foldable3D?.destroy();
    this.#foldable3D = null;
    for (const cleanup of this.#cleanups) cleanup();
    this.#cleanups = [];
    this.#screens.remove();
    this.#canvas = this.#screens.base.canvas;
    this.#context = this.#screens.base.context;
    this.#foldPanels?.replaceChildren();
    this.#foldTiles = [];
  }

  get streamId(): number | null {
    return this.#streamId;
  }

  /** Where the device's screen is on the stage: the place its points are measured in. */
  get frame(): Rect | null {
    return this.#screenRect;
  }

  /** Where the picture's pixels are on the stage: up to a pixel or two off `frame` (`picturePlace`). */
  get pictureFrame(): Rect | null {
    return this.isModel3D ? this.screenBounds : this.#bend ? this.#screenRect : this.#picturePlace();
  }

  /** Bounding rectangle of the visible screen in stage CSS coordinates, supporting both 2D and 3D Duo. */
  get screenBounds(): Rect | null {
    if (!this.isModel3D) return this.#screenRect;
    const frame = this.#foldable3D?.currentFrame;
    if (!frame?.screen || frame.previewingOpening) return this.#screenRect;
    const ox = this.#modelOffset.x;
    const oy = this.#modelOffset.y;
    const corners = [
      nativeToView3D(frame.screen, 0, 0),
      nativeToView3D(frame.screen, 1, 0),
      nativeToView3D(frame.screen, 1, 1),
      nativeToView3D(frame.screen, 0, 1),
    ];
    const xs = corners.map((pt) => pt.x + ox);
    const ys = corners.map((pt) => pt.y + oy);
    const minX = Math.min(...xs);
    const maxX = Math.max(...xs);
    const minY = Math.min(...ys);
    const maxY = Math.max(...ys);
    return { x: minX, y: minY, width: Math.max(0, maxX - minX), height: Math.max(0, maxY - minY) };
  }

  get screenRadius(): string {
    return this.#screenRadius;
  }

  /** True when the device uses the bottom-edge swipe-up Home gesture (no Home button, not Watch/TV). */
  get allowsHomeGesture(): boolean {
    return !this.#hasHomeButton
      && this.#device?.platform !== 'watchOs'
      && this.#device?.platform !== 'tvOs';
  }

  /** Height in CSS pixels below the screen that starts a bottom-edge Home gesture. */
  get homeGestureChin(): number {
    if (!this.allowsHomeGesture) return 0;
    const screen = this.screenBounds;
    if (!screen) return 0;
    if (!this.isModel3D && this.#bodyRect) {
      return Math.max(24, this.#bodyRect.y + this.#bodyRect.height - (screen.y + screen.height));
    }
    return 24;
  }

  flatPoint(x: number, y: number): Point {
    return unbendPoint(this.#bend, x, y);
  }

  acceptsPoint(x: number, y: number): boolean {
    return !this.#foldableCorners || !this.#screenRect
      || withinScreen(x, y, this.#screenRect, this.#foldableCorners);
  }

  get decoderFailed(): boolean {
    return this.#decoderGaveUp;
  }

  get softwareDecoding(): boolean {
    return this.info?.codec === 'h264' && this.#useSoftware;
  }

  get isModel3D(): boolean {
    return Boolean(this.#showsFrame && !this.#model3dUnavailable && this.#foldable3D?.hasFrame);
  }

  async prepareRecording(signal: AbortSignal): Promise<boolean> {
    signal.throwIfAborted();
    const platform = this.#device?.platform;
    if (this.#preview || this.isModel3D || (platform !== 'ios' && platform !== 'ipadOs' && platform !== 'android')) return false;
    if (this.#recording || !this.recordingFrame()) throw new Error('Wait for a live picture before recording.');
    const longSide = streamLongSide(this.#connection.config, platform, platform === 'android' ? 4096 : 0);
    await new Promise<void>((ready, fail) => {
      const recording = { longSide, ready, fail };
      this.#quality?.resetSamples();
      this.#recording = recording;
      signal.addEventListener('abort', () => {
        fail(signal.reason);
        if (this.#recording !== recording) return;
        this.#recording = null;
        if (!this.#switchingToMjpeg) {
          this.#cancelResize();
          this.#restoresSize = true;
          this.#checkSize();
        }
      }, { once: true });
      if (this.#requestedLongSide === longSide && this.#streamFps === this.#targetFps() && !this.#switchingToMjpeg) {
        this.#cancelResize();
        if (this.#drawnStreamId === this.#streamId) ready();
        return;
      }
      const preference = this.#switchingToMjpeg || this.info?.codec === 'mjpeg' ? 'mjpeg' : this.#codecPreference;
      void this.#replaceStream(longSide, streamCodecs(preference, this.#connection.protocolVersion));
    });
    signal.throwIfAborted();
    return true;
  }

  captureFrame(screen: CaptureScreen): HTMLCanvasElement | null {
    if (this.#preview || this.status !== 'live' || this.isModel3D || this.#canvas.hidden || !this.#screenRect
      || screen.deviceId !== this.deviceId || screen.streamId !== this.#streamId || screen.streamId !== this.#drawnStreamId
      || screen.orientation !== this.orientation || this.#drawnTurns !== this.#protocol.quarterTurns(screen.orientation)
      || screen.displayRevision !== this.posture?.displayRevision || screen.displayRevision !== this.#drawnRevision
      || screen.pointWidth !== this.info?.pointWidth || screen.pointHeight !== this.info.pointHeight) return null;
    return this.#canvas;
  }

  recordingFrame() {
    if (this.status !== 'live' || this.#stale) return null;
    if (this.isModel3D) {
      const model = this.#foldable3D;
      const frame = model?.currentFrame;
      if (!model?.hasLiveVideo || !frame || !this.#modelCanvas) return null;
      model.paint();
      const bounds = { ...this.#modelOffset, width: frame.viewWidth, height: frame.viewHeight };
      return { image: this.#modelCanvas, bounds, frame: null };
    }
    if (this.#canvas.hidden || !this.#screenRect) return null;
    return {
      image: this.#canvas,
      bounds: this.#screenRect,
      frame: this.#showsFrame ? this.screenshotFrame(this.orientation) : null,
    };
  }

  setShowsFrame(shows: boolean): void {
    const next = Boolean(shows);
    if (next === this.#showsFrame) return;
    const streamId = this.#streamId;
    const hadHostModel = this.#lastModelConfig !== null;
    this.#showsFrame = next;
    this.#animateZoomTransition();
    if (!next && this.#streamId !== null && (this.#lastModelConfig !== null || this.#foldable3D?.hasFrame)) {
      const hostModel = this.#lastModelConfig !== null;
      this.#lastModelConfig = null;
      this.#targetModelSize = null;
      this.#foldable3D?.clear();
      this.#stage.dataset.model3d = 'false';
      this.#stage.dataset.overButton = 'false';
      if (hostModel) this.#connection.send({
        type: 'configureFoldableModel',
        streamId: this.#streamId,
        enabled: false,
        viewWidth: 1,
        viewHeight: 1,
        pixelsPerPoint: 1,
        appearance: currentAppearance(),
      });
      if (this.status === 'live') this.#canvas.hidden = false;
    }
    this.#changed();
    // The flat canvas and the foldable model have separate pictures. After
    // switching renderers a still display may send no new frame until input.
    // Android already asks for one when setting up its 3D pose.
    const switchedModel = hadHostModel !== (this.#lastModelConfig !== null);
    if (streamId !== null && streamId === this.#streamId
      && (switchedModel || (!next && this.#device?.platform === 'android' && this.posture))) {
      this.#connection.send({ type: 'requestKeyframe', streamId });
    }
  }

  /**
   * The device drawing a screenshot taken in `orientation` goes into (Screenshot with Frame), or
   * null while nothing is streaming.
   */
  screenshotFrame(orientation: Orientation): { shape: FrameShape; pointWidth: number; pointHeight: number; turns: number } | null {
    const info = this.info;
    if (!info || !(info.pointWidth > 0 && info.pointHeight > 0)) return null;
    return {
      shape: shapeForDevice(this.#device, info.pointWidth, info.pointHeight, Boolean(this.posture)),
      pointWidth: info.pointWidth,
      pointHeight: info.pointHeight,
      turns: this.#protocol.quarterTurns(orientation),
    };
  }

  get zoomState(): ZoomState {
    const scale = this.#zoomMode === 'fit' ? this.#fitScale : this.#zoomMode;
    return {
      mode: this.#zoomMode,
      scale: this.#currentScale || scale,
      fitScale: this.#fitScale,
      canZoomIn: zoomInScale(scale) !== null,
      canZoomOut: zoomOutScale(scale) !== null,
    };
  }

  /** The scale at which the device's pixels are the display's, where a zoom stops. Null when not known. */
  #pixelExactScale(): number | null {
    const info = this.info;
    if (!info) return null;
    const sizes = { requested: this.#requestedLongSide, encoded: Math.max(info.width, info.height) };
    const pixelsPerPoint = info.direct || hasAllPixels(sizes)
      ? sizes.encoded / Math.max(info.pointWidth, info.pointHeight)
      : catalogEntry(this.#device)?.scale ?? null;
    return pixelExactScale(pixelsPerPoint, globalThis.devicePixelRatio);
  }

  #animateZoomTransition(): void {
    this.#stage.dataset.animatingZoom = 'true';
    clearTimeout(this.#zoomAnimTimer);
    this.#zoomAnimTimer = setTimeout(() => {
      this.#stage.dataset.animatingZoom = 'false';
      this.#scheduleResize();
    }, ZOOM_ANIMATION_MS);
  }

  zoomIn(): void {
    const base = this.#zoomMode === 'fit' ? this.#fitScale : this.#zoomMode;
    const next = zoomInScale(base, this.#pixelExactScale());
    if (next === null) return;
    this.#zoomMode = next;
    this.#animateZoomTransition();
    this.#changed();
  }

  zoomOut(): void {
    const base = this.#zoomMode === 'fit' ? this.#fitScale : this.#zoomMode;
    const next = zoomOutScale(base, this.#pixelExactScale());
    if (next === null) return;
    this.#zoomMode = next;
    this.#animateZoomTransition();
    this.#changed();
  }

  actualSize(): void {
    if (this.#zoomMode === 1) return;
    this.#zoomMode = 1;
    this.#animateZoomTransition();
    this.#changed();
  }

  fitToWindow(): void {
    if (this.#zoomMode === 'fit') return;
    this.#zoomMode = 'fit';
    this.#animateZoomTransition();
    this.#changed();
  }

  syncAppearance(): void {
    this.#syncFoldableModel();
  }

  model3DHitButton(viewX: number, viewY: number): HardwareButton | null {
    if (!this.isModel3D || this.status !== 'live') return null;
    return hitTestButtons(
      this.#foldable3D?.currentFrame?.buttons,
      viewX - this.#modelOffset.x,
      viewY - this.#modelOffset.y,
    );
  }

  viewToNative3D(viewX: number, viewY: number, clamped = false): Point | undefined {
    if (!this.isModel3D) return undefined;
    const frame = this.#foldable3D?.currentFrame;
    if (!frame?.screen || frame.previewingOpening) return undefined;
    return viewToNative3D(
      frame.screen,
      viewX - this.#modelOffset.x,
      viewY - this.#modelOffset.y,
      clamped,
    );
  }

  treePointForView(viewX: number, viewY: number, treeScreen: Size, turns: number): Point | null | undefined {
    if (!this.isModel3D) return undefined;
    const frame = this.#foldable3D?.currentFrame;
    if (!frame?.screen || frame.previewingOpening) return null;
    return treePointForView3D(
      frame.screen,
      viewX - this.#modelOffset.x,
      viewY - this.#modelOffset.y,
      treeScreen,
      turns,
    );
  }

  setHighlight(active: ElementHighlight | null, turns: number): boolean {
    if (!this.isModel3D) return false;
    this.#foldable3D?.setHighlight(active, turns);
    return true;
  }

  get touchTarget(): TouchTarget | null {
    // A touch is meant for what the person sees, which after a rest is an old picture at first.
    if (this.status !== 'live' || this.#stale) return null;
    if (this.isModel3D) {
      if (!this.posture || !this.#foldable3D?.hasLiveVideo) return null;
    } else if (this.#canvas.hidden) {
      return null;
    }
    if (!this.posture) {
      return this.deviceId ? { type: 'touches', deviceId: this.deviceId } : null;
    }
    if (this.#streamId === null) return null;
    return { type: 'foldableTouches', streamId: this.#streamId, displayRevision: this.posture.displayRevision };
  }

  overlays(
    overlay: HTMLElement,
    highlight: HTMLElement,
  ): Array<{ overlay: HTMLElement; highlight: HTMLElement; x: number; y: number }> {
    if (!this.#bend || !this.#panelBox) return [{ overlay, highlight, x: 0, y: 0 }];
    const box = this.#panelBox;
    return this.#foldTiles.map(({ overlay: o, highlight: h }) => ({
      overlay: o, highlight: h, x: box.x, y: box.y,
    }));
  }

  get capabilities(): DeviceCapabilities | undefined {
    return this.status === 'live' || this.status === 'starting' ? this.info?.capabilities : undefined;
  }

  /** The canvas zoom is a CSS transform, invisible to ResizeObserver. */
  setDisplayScale(displayScale: number): void {
    if (this.#preview) return;
    const scale = displayScale > 0 && Number.isFinite(displayScale) ? displayScale : 1;
    if (scale === this.#displayScale) return;
    this.#displayScale = scale;
    this.#scheduleResize();
  }

  setCodecPreference(preference: StreamCodecPreference): void {
    if (preference === this.#codecPreference) return;
    this.#codecPreference = preference;
    if (this.deviceId && this.status !== 'ended' && this.#connection.isConnected && this.#canRestart(this.deviceId)) {
      void this.show(this.deviceId, this.#device, this.#passiveRestart());
    }
  }

  /**
   * Whether the device is in the part of the page that shows, or near it. One that stays out of
   * view rests as one in a hidden tab does.
   */
  setInView(inView: boolean): void {
    if (inView === this.#inView) return;
    this.#inView = inView;
    if (this.#isSeen) this.#wake();
    else this.#scheduleRest();
  }

  get #isSeen(): boolean {
    return this.#inView && document.visibilityState === 'visible';
  }

  #canRestart(deviceId: string): boolean {
    return this.#connection.protocolVersion >= PREVIEW_VERSION || !this.#keepsEnded?.()
      || this.#canRestartLegacy?.(deviceId) === true;
  }

  // Reconfiguring or restoring a picture is never a request to open a new session.
  #passiveRestart(): boolean {
    return this.#previewOnly || (this.#connection.protocolVersion >= PREVIEW_VERSION && Boolean(this.#keepsEnded?.()));
  }

  async show(deviceId: string, device: Device | null = null, previewOnly = false, returning = false): Promise<void> {
    this.#previewOnly = previewOnly;
    const switching = deviceId !== this.deviceId;
    this.#switchingDevice = switching && this.status === 'live' && this.#stage.id === 'stage';
    if (this.#recording && deviceId === this.deviceId) this.#releaseStream();
    else this.stop(switching);
    this.#useSoftware = forceSoftware || !hasWebCodecs();
    this.#decoderGaveUp = false;
    if (switching) {
      this.#foldableLongSides = {};
      this.#lastScreenLength = 0;
    }
    this.#sizedForBothScreens = false;
    this.#restoresSize = false;
    this.#displayDrawn = false;
    this.deviceId = deviceId;
    this.#device = device;
    this.#quality = !this.#preview && this.#connection.config?.fleetHub ? new FleetQuality() : null;
    this.status = 'starting';
    this.reason = '';
    this.endedByConnection = false;
    this.#onEnded?.(deviceId, null);
    this.#changed();
    const codecs = streamCodecs(this.#codecPreference, this.#connection.protocolVersion);
    if (codecs.length === 0) {
      this.#end(this.#codecPreference === 'h264'
        ? 'This browser cannot decode H.264. Choose Auto or MJPEG in Settings ▸ General.'
        : 'This screen needs MJPEG decoding. Update Tether on the Mac to enable it.');
      return;
    }
    // Starting at the stage's full width on a wide desktop over-allocates the first
    // encoder, then replaces it just as the first frames arrive. Use the same fit as
    // the placeholder until the actual screen dimensions are known.
    const foreground = this.#stage.id === 'stage';
    const estimate = foreground && device && !this.#lastScreenLength && this.#zoomMode === 'fit'
      ? placeholderLayout(device, Boolean(this.#parts.body) && this.#showsFrame,
        this.#stage.clientWidth, this.#stage.clientHeight)?.screen
      : null;
    const length = this.#lastScreenLength || (estimate ? Math.max(estimate.width, estimate.height)
      : Math.max(this.#stage.clientWidth, this.#stage.clientHeight));
    const wanted = this.#preview?.maxLongSide
      ?? wantedLongSide(length * this.#displayScale, globalThis.devicePixelRatio);
    const maxLongSide = this.#recording?.longSide ?? streamLongSide(this.#connection.config, device?.platform, wanted);
    const start = this.#pendingStart = new AbortController();
    this.#requestedLongSide = maxLongSide;
    if (this.#followsDisplayRate) this.#maxFps = displayFps();
    this.#streamFps = this.#targetFps();
    try {
      await this.#connection.startStream(
        { deviceId, maxFps: this.#streamFps, maxLongSide, codecs, ...(previewOnly && { previewOnly }) },
        start.signal, (info) => this.#started(info), foreground, returning,
      );
    } catch (error) {
      if (!start.signal.aborted) this.#end(errorMessage(error));
    } finally {
      if (this.#pendingStart === start) this.#pendingStart = null;
    }
    if (!this.#isSeen) this.#scheduleRest();
  }

  /**
   * Takes what the host now says of the device shown: its colour, or the model that decides its
   * frame. The device is drawn anew; the stream goes on.
   */
  updateDevice(device: Device): void {
    const old = this.#device;
    if (device.id !== this.deviceId || device === old) return;
    this.#device = device;
    if (!old || LOOKS.some((key) => device[key] !== old[key])) this.#changed();
  }

  /**
   * Shows a stream the host ended before the connection dropped as it ended, for a mirror made
   * again since: the person has not chosen the device again, so nothing starts.
   */
  restoreEnded(deviceId: string, reason: string): void {
    this.stop(true);
    this.deviceId = deviceId;
    this.status = 'ended';
    this.reason = reason;
    this.#canvas.hidden = true;
    this.#onEnded?.(deviceId, reason);
    this.#changed();
  }

  stop(preserveEnd = false): void {
    this.#recording?.fail(new Error('Recording discarded because the session ended.'));
    this.#recording = null;
    this.#releaseStream();
    // A view change can discard the mirror. A managed session's end belongs to the page.
    if (this.deviceId && this.status === 'ended' && !this.#destroyed && !(preserveEnd && this.#keepsEnded?.())) {
      this.#onEnded?.(this.deviceId, null);
    }
    this.deviceId = null;
    this.#device = null;
    this.status = 'idle';
    this.endedByConnection = false;
    this.#changed();
  }

  /** Ends the stream and everything decoding or drawing it, keeping which device is shown. */
  #releaseStream(): void {
    this.#quality = null;
    const streamId = this.#streamId;
    clearTimeout(this.#restTimer);
    this.#resting = false;
    this.#stale = false;
    this.#resetDecoder();
    this.#resetFoldable3D();
    this.#setStreamId(null);
    this.#cancelStreamRequests();
    this.info = null;
    this.posture = null;
    this.#canvas.hidden = true;
    if (streamId !== null) this.#connection.send({ type: 'stopStream', streamId });
  }

  #scheduleRest(): void {
    clearTimeout(this.#restTimer);
    if (this.#resting || !this.deviceId || this.status === 'ended' || this.status === 'idle') return;
    this.#restTimer = setTimeout(() => this.#rest(), HIDDEN_RELEASE_MS);
  }

  /**
   * Gives the stream back while nobody sees the device. The device stays chosen, so the page goes
   * on telling the host that it shows it, and the last picture stays up for the return.
   */
  #rest(): void {
    if (this.#isSeen || this.#resting || !this.deviceId) return;
    if (this.status === 'ended' || this.status === 'idle') return;
    // What needs the stream goes on first. In a page that shows, neither does a device rest that
    // an older host would not give back.
    if (this.#recording || this.#sharingMicrophone || this.#isUnderWay()
      || (document.visibilityState === 'visible' && !this.#canRestart(this.deviceId))) {
      this.#scheduleRest();
      return;
    }
    const streamId = this.#streamId;
    if (this.status !== 'live' || !this.info) {
      this.#releaseStream();
      this.#resting = true;
      this.status = 'starting';
    } else {
      this.#resting = true;
      this.#stale = true;
      this.#quality?.resetSamples();
      this.#cancelStreamRequests();
      this.#resetDecoder();
      this.#lastModelConfig = null;
      this.#foldable3D?.resetStream(true);
      this.#setStreamId(null);
      if (streamId !== null) this.#connection.send({ type: 'stopStream', streamId });
    }
    this.#changed();
  }

  /** The device is seen again: keeps its stream, or starts it again behind the last picture. */
  #wake(): void {
    clearTimeout(this.#restTimer);
    const deviceId = this.deviceId;
    if (!this.#resting || !deviceId) return;
    if (!this.#canRestart(deviceId)) this.stop(true);
    else if (this.#stale) void this.#restartBehindPicture(deviceId);
    else void this.show(deviceId, this.#device, this.#passiveRestart(), true);
  }

  async #restartBehindPicture(deviceId: string): Promise<void> {
    this.#resting = false;
    const preference = this.#decoderGaveUp || this.info?.codec === 'mjpeg' ? 'mjpeg' : this.#codecPreference;
    const codecs = streamCodecs(preference, this.#connection.protocolVersion);
    const start = this.#pendingStart = new AbortController();
    this.#streamFps = this.#targetFps();
    try {
      await this.#connection.startStream(
        {
          deviceId, maxFps: this.#streamFps, maxLongSide: this.#requestedLongSide, codecs,
          ...(this.#passiveRestart() && { previewOnly: true }),
        },
        start.signal, (info) => this.#restarted(info), false, true,
      );
    } catch (error) {
      if (!start.signal.aborted) this.#end(errorMessage(error));
    } finally {
      if (this.#pendingStart === start) this.#pendingStart = null;
    }
  }

  #restarted(info: StreamInfo): boolean {
    if (this.#showsDisplay(info)) return this.#resized(info);
    if (info.deviceId !== this.deviceId) return false;
    // Folded or unfolded meanwhile: the last picture is of the other screen.
    this.#stale = false;
    this.#resetFoldable3D();
    this.posture = null;
    this.#displayDrawn = false;
    this.#canvas.hidden = true;
    this.status = 'starting';
    return this.#started(info);
  }

  #setStreamId(id: number | null): void {
    this.#unsubscribeVideo?.();
    this.#streamId = id;
    this.#unsubscribeVideo = id === null ? undefined : this.#connection.onVideoFrame(id, (frame) => this.#frame(frame));
  }

  #started(info: StreamInfo): boolean {
    if (info.deviceId !== this.deviceId) return false;
    this.#setStreamId(info.streamId);
    this.info = info;
    this.orientation = info.orientation;
    this.#awaitingKeyframe = true;
    this.#failures = 0;
    this.#changed();
    return true;
  }

  #format(info: StreamInfo): void {
    this.#quality?.resetSamples();
    const codecChanged = info.codec !== this.info?.codec;
    const displayChanged = Boolean(this.posture) || info.pointWidth !== this.info?.pointWidth
      || info.pointHeight !== this.info?.pointHeight;
    if (this.posture && (info.pointWidth !== this.info?.pointWidth || info.pointHeight !== this.info?.pointHeight)) {
      bench?.displaySwitched();
    }
    this.info = info;
    this.orientation = info.orientation;
    if (displayChanged || codecChanged) {
      this.#discardDecoding(displayChanged ? 'displaySwitch' : 'reset');
      this.#resetDecoder();
      this.#failures = 0;
    }
    if (displayChanged) {
      if (isAppleFoldable(this.#device)) this.#foldable3D?.setVideoDisplay(foldableDisplayKind(info.pointWidth, info.pointHeight));
      this.#wasLiveVideo3D = false;
      this.#displayDrawn = false;
      this.#canvas.hidden = true;
    } else {
      this.#turnPicture();
    }
    this.#changed();
  }

  /** Whether a stream is of the display whose picture is shown. */
  #showsDisplay(info: StreamInfo): boolean {
    return Boolean(
      this.info
      && Math.abs(this.info.pointWidth - info.pointWidth) < 1
      && Math.abs(this.info.pointHeight - info.pointHeight) < 1,
    );
  }

  /** Another stream takes over from the one that runs, or from the last picture after a rest. */
  #resized(info: StreamInfo): boolean {
    if ((this.#streamId === null && !this.#stale) || info.deviceId !== this.deviceId) return false;
    this.#quality?.resetSamples();
    const previousStreamId = this.#streamId;
    const sameDisplay = this.#showsDisplay(info);
    bench?.framesDiscarded(this.#sizes.keys(), 'streamReplaced');
    this.#resetDecoder();
    this.#setStreamId(info.streamId);
    this.#switchingToMjpeg = false;
    this.#lastModelConfig = null;
    // Any shells already queued still show this display and can finish painting.
    this.#foldable3D?.resetStream(sameDisplay);
    if (this.posture) {
      if (sameDisplay) {
        // Resolution-only resize of the same active display: keep the live picture and posture
        // controls up seamlessly until the sharper keyframe arrives (zero black flicker).
        this.posture = { ...this.posture, streamId: info.streamId };
      } else {
        this.posture = null;
        this.#canvas.hidden = true;
      }
    }
    this.#failures = 0;
    if (sameDisplay) {
      this.info = info;
      this.orientation = info.orientation;
      this.#turnPicture();
      this.#changed();
    } else {
      this.#format(info);
    }
    if (previousStreamId !== null) this.#connection.send({ type: 'stopStream', streamId: previousStreamId });
    return true;
  }

  // The host ties microphone permission to the current stream. A layout
  // change can wait until sharing ends, unlike a disconnect or device change.
  setSharingMicrophone(active: boolean): void {
    if (this.#sharingMicrophone === active) return;
    this.#sharingMicrophone = active;
    if (active && !this.#recording && !this.#switchingToMjpeg) this.#cancelResize();
    if (!active) this.#scheduleResize();
  }

  #scheduleResize(): void {
    if (this.#preview) return;
    clearTimeout(this.#resizeTimer);
    // Keep the current decoder while the zoom is animating. Start the settling
    // interval at the end of the transition so consecutive clicks coalesce.
    if (this.#streamId === null || this.#stage.dataset.animatingZoom === 'true') return;
    this.#resizeTimer = setTimeout(() => {
      this.#scheduleSharpening();
      this.#checkSize();
    }, RESIZE_DELAY_MS);
  }

  /**
   * Whether the stream is asked for at the size it is shown at once nothing has moved for a while.
   * Not on the canvas, where every device would start again at once, and not for a foldable, whose
   * stream is sized for both its screens.
   */
  #sharpens(): boolean {
    return this.#stage.id === 'stage' && !this.posture;
  }

  /** Waits until nothing has moved for a while and the device is not in use. */
  #scheduleSharpening(): void {
    if (!this.#sharpens()) return;
    this.#resizeTimer = setTimeout(() => {
      if (this.#isBusy()) this.#scheduleSharpening();
      else this.#checkSize({ settled: true });
    }, SHARPEN_DELAY_MS);
  }

  /** Whether something goes on with the stream that would end with it: a gesture, or a flow. */
  #isUnderWay(): boolean {
    return isStreamHeld(this.deviceId) || Boolean(this.#inUse?.());
  }

  /**
   * Whether a new stream would get in the way at all: its first picture takes a moment as well,
   * which the answer to the next touch would wait for.
   */
  #isBusy(): boolean {
    return performance.now() - this.#inputAt < SHARPEN_DELAY_MS || this.#isUnderWay();
  }

  /**
   * Asks for another stream when the one that runs does not fit what is shown. A stream that has to
   * wait is not kept as such: each check starts from what is wanted then, and `FleetQuality` and
   * `#restoresSize` keep what a check could not find out again.
   */
  #checkSize({ settled = false }: { settled?: boolean } = {}): void {
    const screen = this.#screenRect;
    if (this.#sharingMicrophone || this.#recording || this.status !== 'live' || !this.info || !screen || this.#pendingResize !== null) return;
    // A picture handed over in this page has all the pixels its app drew, whatever size is asked for.
    if (this.info.direct) return;
    let wanted = wantedLongSide(Math.max(screen.width, screen.height) * this.#displayScale, globalThis.devicePixelRatio);
    let bothScreens = false;
    if (this.posture) {
      const display = foldableDisplayLabel(this.#device, this.info.pointWidth, this.info.pointHeight, true) === 'Cover' ? 'cover' : 'inner';
      this.#foldableLongSides[display] = wanted;
      const other = this.#foldableLongSides[display === 'cover' ? 'inner' : 'cover'];
      bothScreens = other !== undefined;
      wanted = Math.max(wanted, other ?? 0);
    }
    wanted = streamLongSide(this.#connection.config, this.#device?.platform, wanted);
    const quality = this.#quality;
    if (quality) wanted = quality.longSide(wanted);
    const newQuality = quality !== null && quality.level !== quality.running;
    // Another quality, or the end of a recording, means the exact size, however little it differs.
    const exact = newQuality || this.#restoresSize;
    const sizes = { wanted, requested: this.#requestedLongSide, encoded: Math.max(this.info.width, this.info.height) };
    const recover = newQuality && wanted > sizes.requested && wanted > sizes.encoded + 2;
    const resized = (exact && wanted < sizes.encoded) || recover ? wanted : bothScreens
      ? foldableLongSide({ ...sizes, sizedForBoth: this.#sizedForBothScreens, screenShown: this.#displayDrawn })
      : resizedLongSide({ ...sizes, settled });
    if (resized === 'later') {
      this.#scheduleResize();
      return;
    }
    // A new frame rate keeps the size asked for before.
    const next = resized ?? (this.#streamFps !== this.#targetFps() ? this.#requestedLongSide : null);
    if (next === null || !this.deviceId) {
      // The stream that runs is already what is wanted.
      quality?.started();
      this.#restoresSize = false;
      return;
    }
    // Another display's rate comes with the exact size where there is one to wait for.
    const onlyRate = resized === null && !exact;
    if (onlyRate && !settled && this.#sharpens()) return;
    // An exact size and another rate wait until the device is not in use. A size far from the one
    // shown, and another quality, wait only for what a new stream would cut off.
    const mustWait = () => ((settled && !exact) || onlyRate ? this.#isBusy() : this.#isUnderWay());
    if (mustWait()) {
      this.#scheduleResize();
      return;
    }
    const preference = this.info.codec === 'mjpeg' ? 'mjpeg' : this.#codecPreference;
    const codecs = streamCodecs(preference, this.#connection.protocolVersion);
    noteRestart(this.deviceId, this.#replaceStream(next, codecs, {
      mustWait,
      accepted: () => {
        // Asked again at the old size for a new frame rate, the stream still has the old one's sizing.
        if (resized !== null) this.#sizedForBothScreens = bothScreens;
        quality?.started();
        this.#restoresSize = false;
      },
      failed: () => {
        if (newQuality) quality.rejected(performance.now());
      },
    }));
  }

  #targetFps() {
    // The software decoder has no time for more than 60. A page that falls back to it while it
    // shows a faster stream asks again at the next layout, but not before a gesture or a flow is
    // over: until then it leaves out the pictures it has no time for.
    const most = this.#useSoftware ? Math.min(this.#maxFps, 60) : this.#maxFps;
    return this.#quality && !this.#recording ? this.#quality.fps(most) : most;
  }

  async #replaceStream(
    maxLongSide: number, codecs: VideoCodec[],
    { mustWait, accepted, failed }: { mustWait?: () => boolean; accepted?: () => void; failed?: () => void } = {},
  ): Promise<void> {
    const deviceId = this.deviceId;
    if (!deviceId || codecs.length === 0 || !this.#canRestart(deviceId)) return;
    this.#pendingResize?.abort();
    const resize = this.#pendingResize = new AbortController();
    const maxFps = this.#targetFps();
    try {
      const options = { deviceId, maxFps, maxLongSide, codecs, ...(this.#passiveRestart() && { previewOnly: true }) };
      await this.#connection.startStream(options, resize.signal, (info) => {
        if (resize.signal.aborted) return false;
        if (mustWait?.()) {
          // Used again while the host prepared the new stream: it goes on with the one it has.
          this.#scheduleResize();
          return false;
        }
        if (!this.#resized(info)) return false;
        this.#requestedLongSide = maxLongSide;
        this.#streamFps = maxFps;
        accepted?.();
        return true;
      });
    } catch (error) {
      if (!resize.signal.aborted) {
        failed?.();
        if (this.#switchingToMjpeg) this.#endDecoding(error);
        else this.#recording?.fail(error);
      }
    } finally {
      if (this.#pendingResize === resize) this.#pendingResize = null;
    }
  }

  #cancelResize(): void {
    this.#pendingResize?.abort();
    this.#pendingResize = null;
  }

  #cancelStreamRequests(): void {
    this.#pendingStart?.abort();
    this.#pendingStart = null;
    this.#cancelResize();
    this.#switchingToMjpeg = false;
    clearTimeout(this.#resizeTimer);
  }

  #end(reason: string, byConnection = false): void {
    this.#recording?.fail(new Error(reason));
    this.#recording = null;
    clearTimeout(this.#restTimer);
    this.#resting = false;
    this.#stale = false;
    this.#resetDecoder();
    this.#resetFoldable3D();
    this.#setStreamId(null);
    this.#cancelStreamRequests();
    this.status = 'ended';
    this.reason = reason;
    this.endedByConnection = byConnection;
    if (!byConnection && this.deviceId) this.#onEnded?.(this.deviceId, reason);
    this.posture = null;
    this.#canvas.hidden = true;
    this.#changed();
  }

  // MARK: 3D Foldable Model (protocol v4)

  #shouldUseFoldable3D(): boolean {
    return Boolean(
      this.#showsFrame
      && isAppleFoldable(this.#device)
      && this.posture
      && this.#streamId !== null
      && this.#model3dSupported
      && !this.#model3dUnavailable
      && (this.#connection.protocolVersion ?? 0) >= FOLDABLE_3D_PROTOCOL_VERSION,
    );
  }

  #ensureFoldable3D(): Foldable3DCanvas | null {
    if (this.#foldable3D) return this.#foldable3D;
    if (!this.#modelCanvas || !this.#model3dSupported) return null;
    try {
      this.#foldable3D = new Foldable3DCanvas(
        this.#modelCanvas,
        this.#modelOverlay,
        (frame) => this.#positionModel3D(frame),
        this.#onChange,
      );
      this.#foldable3D.setHostClock((hostUs) => this.#connection.hostTimeToPageMs?.(hostUs));
      return this.#foldable3D;
    } catch {
      this.#model3dSupported = false;
      this.#model3dUnavailable = true;
      return null;
    }
  }

  /**
   * Centers the 3D canvas & SVG overlay inside the stage (preventing top-left pinning when
   * zoomed out) and applies an instant GPU-composited preview scale while the host renders
   * the crisp RealityKit frame at the new zoom level.
   */
  #positionModel3D(frame: RenderedFoldFrame | null = this.#foldable3D?.currentFrame ?? null): void {
    if (!frame || !this.#modelCanvas) return;
    const stageW = this.#stage.clientWidth;
    const stageH = this.#stage.clientHeight;
    const offsetX = Math.max(0, (stageW - frame.viewWidth) / 2);
    const offsetY = Math.max(0, (stageH - frame.viewHeight) / 2);
    this.#modelOffset = { x: offsetX, y: offsetY };

    const target = this.#targetModelSize;
    let previewScale = 1;
    if (target && frame.viewWidth > 0 && Math.abs(target.width - frame.viewWidth) > 2) {
      previewScale = target.width / frame.viewWidth;
    }
    const transform = Math.abs(previewScale - 1) > 0.002 ? `scale(${previewScale})` : '';

    for (const element of [this.#modelCanvas, this.#modelOverlay]) {
      if (!element) continue;
      element.style.left = `${offsetX}px`;
      element.style.top = `${offsetY}px`;
      element.style.transform = transform;
    }
  }

  #syncFoldableModel(): void {
    if (!this.#shouldUseFoldable3D() || !this.info || this.#streamId === null) return;
    const ratio = this.#zoomMode !== 'fit' && this.#fitScale > 0
      ? Math.min(Math.max(this.#zoomMode / this.#fitScale, 0.25), 4)
      : 1;
    const viewWidth = Math.min(4096, Math.round(this.#stage.clientWidth * ratio));
    const viewHeight = Math.min(4096, Math.round(this.#stage.clientHeight * ratio));
    if (!(viewWidth > 0 && viewHeight > 0)) return;
    this.#targetModelSize = { width: viewWidth, height: viewHeight };
    this.#positionModel3D();
    const pixelsPerPoint = Math.min(Math.max(globalThis.devicePixelRatio || 1, 1), 3);
    const appearance = currentAppearance();
    const key = `${this.#streamId}:${Math.round(viewWidth)}:${Math.round(viewHeight)}:${pixelsPerPoint.toFixed(2)}:${appearance}`;
    if (key === this.#lastModelConfig) return;
    if (!this.#ensureFoldable3D()) {
      this.#fallbackTo2D();
      return;
    }
    this.#foldable3D?.setVideoDisplay(foldableDisplayKind(this.info.pointWidth, this.info.pointHeight));
    this.#lastModelConfig = key;
    this.#connection.send({
      type: 'configureFoldableModel',
      streamId: this.#streamId,
      enabled: true,
      viewWidth,
      viewHeight,
      pixelsPerPoint,
      appearance,
    });
  }

  #syncAndroidFold(shape: FrameShape, layout: FrameLayout): void {
    if ((!this.posture && !this.#foldable3D?.hasFrame) || !this.#model3dSupported || this.#model3dUnavailable
      || (shape.family !== 'androidFoldableInner' && shape.family !== 'androidFoldableCover')) return;
    const renderer = this.#ensureFoldable3D();
    if (!renderer) return;
    const needsPicture = !renderer.hasFrame && this.status === 'live';
    const angle = this.posture?.posture === 'closed' ? 180 : postureAngle(this.posture) ?? 180;
    try {
      renderer.setAndroidPose(androidFoldPose(shape, layout, angle));
    } catch {
      this.#fallbackTo2D();
      return;
    }
    if (needsPicture && this.#streamId !== null) {
      this.#connection.send({ type: 'requestKeyframe', streamId: this.#streamId });
    }
  }

  #onFoldableModelFrame(modelFrame: FoldableModelFrame): void {
    if (modelFrame.streamId !== this.#streamId) {
      if (!this.#preview) bench?.modelFrameDiscarded(modelFrame.streamId, modelFrame.sequence, 'streamReplaced');
      return;
    }
    if (this.#model3dUnavailable || !isAppleFoldable(this.#device)) return;
    const renderer = this.#ensureFoldable3D();
    if (!renderer) return;
    const was3D = this.isModel3D;
    const streamId = this.#streamId;
    void renderer.applyFrame(modelFrame, (applied) => {
      if (this.#destroyed || streamId !== this.#streamId) return;
      this.#connection.send({
        type: 'foldableModelAck',
        streamId,
        sequence: applied.sequence,
      });
      bench?.modelFrameAcknowledged(streamId, applied.sequence);
      renderer.setVisible(this.status === 'live');
      if (!was3D) {
        this.#drawnRevision = null;
        this.#changed();
      }
    });
  }

  #onFoldableModelUnavailable(streamId: number): void {
    if (streamId !== this.#streamId) return;
    this.#fallbackTo2D();
  }

  #fallbackTo2D(): void {
    this.#model3dUnavailable = true;
    this.#lastModelConfig = null;
    this.#targetModelSize = null;
    this.#wasLiveVideo3D = false;
    this.#foldable3D?.clear();
    this.#stage.dataset.model3d = 'false';
    this.#stage.dataset.overButton = 'false';
    if (this.status === 'live') this.#canvas.hidden = false;
    this.#changed();
  }

  #resetFoldable3D(): void {
    this.#model3dUnavailable = false;
    this.#lastModelConfig = null;
    this.#targetModelSize = null;
    this.#modelOffset = { x: 0, y: 0 };
    this.#wasLiveVideo3D = false;
    this.#foldable3D?.clear();
    this.#stage.dataset.model3d = 'false';
    this.#stage.dataset.overButton = 'false';
  }

  #changed(): void {
    if (bench) {
      this.#stage.dataset.transport = this.info?.codec ?? '';
      this.#stage.dataset.pointWidth = String(this.info?.pointWidth ?? 0);
      this.#stage.dataset.pointHeight = String(this.info?.pointHeight ?? 0);
    }
    this.layout();
    this.#onChange?.();
  }

  // MARK: Decoding

  #frame(frame: VideoFrameMessage): void {
    const size = frame.data.byteLength;
    const counters = this.#counters;
    counters.received += 1;
    if (this.#undrawn?.streamId !== frame.streamId) this.#undrawn = { streamId: frame.streamId, sinceMs: performance.now() };
    if (frame.keyframe) counters.keyframes += 1;
    if (this.#switchingToMjpeg) {
      this.#connection.frameSkipped(frame.streamId, size);
      return;
    }
    if (this.info?.codec === 'mjpeg') {
      if (this.#jpegDecode) {
        if (this.#pendingJpeg) {
          this.#quality?.missed();
          this.#connection.frameSkipped(frame.streamId, this.#pendingJpeg.data.byteLength);
          bench?.frameSkipped(this.#pendingJpeg.captureTimeUs);
        }
        this.#pendingJpeg = frame;
      } else {
        void this.#decodeJpeg(frame);
      }
      return;
    }
    try {
      if (frame.keyframe && frame.parameterSets.length > 0) {
        const cfg = this.#protocol.decoderConfig(frame.parameterSets);
        if (!cfg) throw new Error('Tether sent an invalid H.264 configuration.');
        this.#configure({
          codec: cfg.codec,
          description: cfg.description as Uint8Array<ArrayBuffer>,
          colorSpace: cfg.colorSpace,
        });
      }
      const decoder = this.#decoder;
      if (!decoder || decoder.state !== 'configured' || (this.#awaitingKeyframe && !frame.keyframe)) {
        counters.droppedWaiting += 1;
        bench?.frameDropped(frame.captureTimeUs, 'waiting');
        this.#drop(size);
        return;
      }
      counters.mostQueued = Math.max(counters.mostQueued, decoder.decodeQueueSize);
      if (decoder.decodeQueueSize > MAX_DECODE_QUEUE && !this.#catchingUp(decoder)) {
        if (!frame.keyframe) {
          counters.droppedQueue += 1;
          this.#quality?.missed();
          bench?.frameDropped(frame.captureTimeUs, 'queue');
          this.#drop(size);
          return;
        }
        if (!this.#decoderStarted && !(decoder instanceof SoftwareVideoDecoder)
          && ++this.#failedStarts >= MAX_DECODER_STARTS) {
          bench?.frameDropped(frame.captureTimeUs, 'error');
          this.#decoderFailed(new Error('The video decoder gives no pictures.'), size, true);
          return;
        }
        counters.resets += 1;
        bench?.decoderReset();
        decoder.reset();
        this.#discardDecoding();
        this.#decoderStarted = false;
        if (this.#config) decoder.configure(this.#decoderOptions(this.#config));
      }
      if (decoder instanceof SoftwareVideoDecoder) {
        decoder.decode(frame.data, frame.captureTimeUs);
      } else {
        decoder.decode(new EncodedVideoChunk({
          type: frame.keyframe ? 'key' : 'delta',
          timestamp: frame.captureTimeUs,
          data: frame.data,
        }));
      }
    } catch (error) {
      bench?.frameDropped(frame.captureTimeUs, 'error');
      this.#decoderFailed(error, size);
      return;
    }
    this.#awaitingKeyframe = false;
    counters.decoding += 1;
    this.#sizes.set(frame.captureTimeUs, { size, receivedUs: performance.now() * 1000 });
    if (this.#sizes.size > this.#mostDecoding()) {
      const first = this.#sizes.entries().next().value;
      if (first) {
        const [oldest, entry] = first;
        this.#sizes.delete(oldest);
        if (this.#streamId !== null) this.#connection.framesDiscarded(this.#streamId, 1, entry.size);
      }
    }
  }

  async #decodeJpeg(frame: VideoFrameMessage): Promise<void> {
    const decode = this.#jpegDecode = new AbortController();
    const size = frame.data.byteLength;
    this.#sizes.set(frame.captureTimeUs, { size, receivedUs: performance.now() * 1000 });
    this.#counters.decoding += 1;
    try {
      const picture = frame.picture ? bitmapPicture(frame.picture) : await decodeJpeg(frame.data, decode.signal);
      if (decode.signal.aborted) {
        picture.close();
        return;
      }
      this.#decoded(frame.captureTimeUs, picture);
    } catch (error) {
      if (decode.signal.aborted) return;
      this.#sizes.delete(frame.captureTimeUs);
      bench?.frameDropped(frame.captureTimeUs, 'error');
      // Each JPEG can be decoded independently; keep going after a damaged frame.
      this.#connection.frameDropped(frame.streamId, size);
      if (++this.#failures >= MAX_DECODER_FAILURES) this.#endDecoding(error);
    } finally {
      if (this.#jpegDecode === decode) {
        this.#jpegDecode = null;
        const pending = this.#pendingJpeg;
        this.#pendingJpeg = null;
        if (pending) void this.#decodeJpeg(pending);
      }
    }
  }

  #discardDecoding(cause: 'reset' | 'error' | 'displaySwitch' = 'reset'): void {
    bench?.framesDiscarded(this.#sizes.keys(), cause);
    if (this.#streamId !== null && this.#sizes.size > 0) {
      let bytes = 0;
      for (const entry of this.#sizes.values()) bytes += entry.size;
      this.#connection.framesDiscarded(this.#streamId, this.#sizes.size, bytes);
    }
    this.#sizes.clear();
  }

  /**
   * The most frames given to the decoder whose sizes are kept until they come out: more than come
   * while a decoder starts, so that only time decides whether it takes too long. A step of a
   * simulator's display can have two pictures.
   */
  #mostDecoding(): number {
    return Math.max(64, Math.ceil(2 * this.#streamFps * MAX_DECODER_START_MS / 1000));
  }

  /** Whether the decoder is starting or getting through a burst of frames, rather than falling behind. */
  #catchingUp(decoder: VideoDecoder | SoftwareVideoDecoder): boolean {
    if (decoder instanceof SoftwareVideoDecoder || decoder.decodeQueueSize >= this.#mostDecoding()) return false;
    const oldest = this.#sizes.values().next().value;
    return oldest !== undefined
      && performance.now() - oldest.receivedUs / 1000 < (this.#decoderStarted ? MAX_DECODE_WAIT_MS : MAX_DECODER_START_MS);
  }

  #drop(size: number): void {
    this.#awaitingKeyframe = true;
    if (this.#streamId !== null) this.#connection.frameDropped(this.#streamId, size);
  }

  #decoderOptions(config: DecoderConfig): VideoDecoderConfig {
    return {
      codec: config.codec,
      description: config.description,
      optimizeForLatency: true,
      ...(config.colorSpace ? { colorSpace: config.colorSpace } : {}),
    };
  }

  #configure(config: DecoderConfig): void {
    if (this.#config && this.#decoder?.state === 'configured' && this.#config.codec === config.codec
        && sameBytes(this.#config.description, config.description)) {
      return;
    }
    if (this.#useSoftware) {
      if (!this.#decoder || this.#decoder.state === 'closed') {
        const decoder = new SoftwareVideoDecoder({
          output: (timestamp, picture) => {
            if (this.#decoder === decoder) this.#decoded(timestamp, picture);
            else picture.close();
          },
          error: (error) => {
            if (this.#decoder === decoder) this.#decoderFailed(error);
          },
        });
        this.#decoder = decoder;
      } else {
        this.#discardDecoding();
      }
    } else if (!this.#decoder || this.#decoder.state === 'closed') {
      const decoder = new VideoDecoder({
        output: (picture) => {
          if (this.#decoder === decoder) {
            this.#decoderStarted = true;
            this.#failedStarts = 0;
            this.#decoded(picture.timestamp, {
              source: picture,
              width: picture.displayWidth,
              height: picture.displayHeight,
              // Not every browser describes a decoded frame's colour: sRGB then.
              colorSpace: pictureColorSpace(picture.colorSpace?.primaries),
              close: () => picture.close(),
            });
          } else {
            picture.close();
          }
        },
        error: (error) => {
          if (this.#decoder === decoder) this.#decoderFailed(error);
        },
      });
      this.#decoder = decoder;
    }
    this.#decoderStarted = false;
    this.#decoder.configure(this.#decoderOptions(config));
    this.#config = config;
  }

  /** `forGood` says that starting the decoder again would not help. */
  #decoderFailed(error: unknown, size = 0, forGood = false): void {
    console.warn('video decoder', error);
    this.#discardDecoding('error');
    this.#resetDecoder();
    this.#failures += 1;
    const unsupported = error instanceof Error && error.name === 'NotSupportedError';
    if (forGood || unsupported || this.#failures >= MAX_DECODER_FAILURES) {
      if (!this.#useSoftware && hasSoftwareH264()) {
        this.#useSoftware = true;
        this.#failures = 0;
        this.#drop(size);
        this.#changed();
        return;
      }
      if (this.#codecPreference === 'auto' && this.#connection.protocolVersion >= MJPEG_PROTOCOL_VERSION) {
        this.#switchingToMjpeg = true;
        this.#decoderGaveUp = true;
        void this.#replaceStream(this.#recording?.longSide ?? this.#requestedLongSide, ['mjpeg']);
      } else {
        this.#endDecoding(error);
      }
      return;
    }
    this.#drop(size);
  }

  #endDecoding(error: unknown): void {
    if (this.#streamId !== null) this.#connection.send({ type: 'stopStream', streamId: this.#streamId });
    this.#end(`This browser could not decode the device’s video. ${errorMessage(error)}`.trim());
  }

  #resetDecoder(): void {
    this.#drawnStreamId = null;
    this.#drawnRevision = null;
    this.#cancelEarlyPaint();
    this.#finishPresentation(false);
    if (this.#decoder && this.#decoder.state !== 'closed') {
      try {
        this.#decoder.close();
      } catch {
        // Already closed by an error.
      }
    }
    this.#decoder = null;
    this.#failedStarts = 0;
    this.#config = null;
    this.#jpegDecode?.abort();
    this.#jpegDecode = null;
    if (this.#pendingJpeg) {
      this.#connection.frameSkipped(this.#pendingJpeg.streamId, this.#pendingJpeg.data.byteLength);
      this.#pendingJpeg = null;
    }
    this.#sizes.clear();
    this.#awaitingKeyframe = true;
    // Decoded frames of the stream or display being left are never shown.
    this.#skip(this.#presenter.clear());
  }

  // MARK: Presenting

  /**
   * The person touched or typed on the device: for a while the presenter shows frames as soon as
   * it can rather than as evenly as it can.
   */
  inputSent(): void {
    // A simulator or emulator can deliver a full 60 fps in bursts around the browser refresh.
    // Cover recurring late frames during gestures too, without slowing the input path.
    const kind = this.#device?.kind;
    const paced = (kind === 'simulator' || kind === 'emulator') && this.info?.codec === 'h264' && this.#streamFps >= 60;
    this.#inputAt = performance.now();
    this.#presenter.interacted(this.#inputAt, paced ? 5 : undefined);
  }

  /** The decoder returned a picture: it waits for its refresh. */
  #decoded(captureUs: number, picture: DecodedPicture): void {
    bench?.frameDecoded(captureUs);
    if (bench && this.posture && typeof VideoFrame === 'function' && picture.source instanceof VideoFrame) {
      // How sharp each picture of a foldable is, to time how soon a fold's new screen is sharp.
      void measureSharpness(picture.source).then((value) => {
        if (value !== null) bench?.frameSharpness(captureUs, value, picture.width, picture.height);
      });
    }
    const streamId = this.#streamId;
    if (streamId === null) {
      picture.close();
      return;
    }
    this.#failures = 0;
    const now = performance.now();
    streamLatency?.decoded(streamId, captureUs, now);
    const entry = this.#sizes.get(captureUs);
    this.#sizes.delete(captureUs);
    if (entry && this.#countingPresented) this.#counters.decodeUs.push(now * 1000 - entry.receivedUs);
    const hidden = typeof document === 'object' && document.visibilityState === 'hidden';
    const value = { picture, streamId, size: entry?.size ?? 0 };
    if (this.#switchingDevice) {
      // There is no previous picture of the new device to pace against. Fill the empty
      // canvas on the first usable picture. A stale size must not use up this chance.
      if (!hidden && this.status === 'starting' && !this.posture && !this.isModel3D && !this.#presenter.length) {
        this.#show({ captureUs, value });
        return;
      }
      this.#switchingDevice = false;
    }
    // A simulator draws 60 times a second, and can publish a step again with the app's own change.
    const stepMs = this.#device?.kind === 'simulator' ? 1000 / Math.min(this.#streamFps, 60) : 0;
    const pushedOut = this.#presenter.add(captureUs, value, now, { hidden, stepMs });
    this.#skip(pushedOut);
    if (!hidden) this.#paintEarly(now);
    this.#schedulePresent();
    if (entry && this.#quality && !hidden && !this.#sharingMicrophone && !this.#recording && !this.#pendingResize && !this.#switchingToMjpeg
      && this.status === 'live' && this.#drawnStreamId === streamId && this.#screenRect && !this.posture && !this.isModel3D) {
      const received = entry.receivedUs / 1000;
      const captured = this.#connection.hostTimeToPageMs(captureUs);
      const transit = captured === undefined ? undefined : received - captured - (this.#connection.roundTripMs() ?? 0) / 2;
      if (this.#quality.decoded(now, now - received, transit, this.#maxFps)) this.#checkSize();
    }
  }

  #cancelEarlyPaint(): void {
    if (this.#earlyTimer === undefined) return;
    clearTimeout(this.#earlyTimer);
    this.#earlyTimer = undefined;
  }

  #paintEarly(now: number, afterRefresh = false): void {
    if (!this.#context || this.status !== 'live' || this.#earlyTimer !== undefined || this.#streamFps < 60
      || this.info?.codec !== 'h264' || this.posture || this.isModel3D
      || (this.#device?.kind !== 'simulator' && this.#device?.kind !== 'emulator')) return;
    const wait = this.#presenter.earlyDelayMs(now);
    if (wait === null) return;
    // In an animation callback the previous picture is still being composited. Wait
    // for the browser to finish this refresh before drawing into the next one.
    if (afterRefresh || wait > 0) {
      this.#earlyTimer = setTimeout(() => {
        this.#earlyTimer = undefined;
        if (document.visibilityState === 'visible') this.#paintEarly(performance.now());
      }, Math.ceil(wait));
      return;
    }
    const decision = this.#presenter.takeEarly(now);
    if (!decision) return;
    // A picture painted for this refresh that a newer one now covers was never shown.
    this.#finishPresentation(false);
    this.#skip(decision.skipped);
    this.#show(decision.show, undefined, bench ? this.#presenter.addedDelayMs(now) : undefined);
  }

  #schedulePresent(): void {
    if (this.#presentHandle || this.#destroyed) return;
    this.#presentHandle = requestAnimationFrame((timestamp) => this.#present(timestamp));
  }

  /** One refresh: shows the frame the presenter chooses, if any, and keeps the loop while frames come. */
  #present(timestamp: number): void {
    this.#presentHandle = 0;
    this.#cancelEarlyPaint();
    const now = performance.now();
    const decision = this.#presenter.refresh(timestamp, now);
    this.#finishPresentation(decision.show === null);
    this.#skip(decision.skipped);
    if (decision.show) this.#show(decision.show, timestamp, bench ? this.#presenter.addedDelayMs(now) : undefined);
    if (this.#presenter.length) this.#paintEarly(now, true);
    if (this.#presenter.wantsRefresh(performance.now())) this.#schedulePresent();
  }

  /** A missed refresh can replace an early paint before the browser ever shows it. */
  #finishPresentation(shown: boolean): void {
    if (!this.#pendingPresentation) return;
    const { streamId, captureUs, size } = this.#pendingPresentation;
    this.#pendingPresentation = undefined;
    if (shown) this.#connection.frameDisplayed(streamId, captureUs, size);
    else this.#connection.frameSkipped(streamId, size);
  }

  /** Closes frames passed over for newer ones. They leave the backlog without counting as drops. */
  #skip(frames: QueuedFrame<PendingPicture>[]): void {
    for (const { captureUs, value } of frames) {
      bench?.frameSkipped(captureUs);
      this.#connection.frameSkipped(value.streamId, value.size);
      value.picture.close();
    }
  }

  /** A picture drawn outside the animation loop is credited to the next actual refresh. */
  #show(frame: Pick<QueuedFrame<PendingPicture>, 'captureUs' | 'value'>, timestamp?: number, delayMs?: number): void {
    const { picture, streamId, size } = frame.value;
    try {
      if (streamId !== this.#streamId) {
        this.#connection.frameSkipped(streamId, size);
        bench?.frameSkipped(frame.captureUs);
        return;
      }
      const turns = this.#protocol.quarterTurns(this.orientation);
      const { width, height, source } = picture;
      const using3D = this.isModel3D;
      if (using3D) this.#drawnRevision = null;
      const info = this.info;
      const aspectMismatch = Boolean(
        info && info.pointWidth > 0 && info.pointHeight > 0 && width > 0 && height > 0
        && Math.abs((width / height) / (info.pointWidth / info.pointHeight) - 1) > 0.12,
      );
      // The flat canvas still contains the previous display until drawImage
      // replaces it. Never unhide or credit that picture as the new display.
      if (aspectMismatch && (!using3D || (this.#device?.platform === 'android' && this.posture))) {
        this.#connection.frameSkipped(streamId, size);
        bench?.frameSkipped(frame.captureUs);
        return;
      }
      if (this.#foldable3D && !this.#model3dUnavailable && (using3D || this.#lastModelConfig !== null)) {
        this.#foldable3D.presentVideo(source, timestamp);
      }
      this.#wideGamut = picture.colorSpace === 'display-p3';
      if (!using3D) ({ canvas: this.#canvas, context: this.#context } = this.#screens.show(this.#wideGamut));
      const canvas = this.#canvas;
      if (!using3D && this.#context) {
        const uprightWidth = turns % 2 ? height : width;
        const uprightHeight = turns % 2 ? width : height;
        if (canvas.width !== uprightWidth || canvas.height !== uprightHeight) {
          canvas.width = uprightWidth;
          canvas.height = uprightHeight;
          this.#placePicture();
        }
        const context = this.#context;
        if (turns === 0) {
          context.setTransform(1, 0, 0, 1, 0, 0);
          context.drawImage(source, 0, 0);
        } else {
          context.setTransform(1, 0, 0, 1, uprightWidth / 2, uprightHeight / 2);
          context.rotate((turns * Math.PI) / 2);
          context.drawImage(source, -width / 2, -height / 2, width, height);
        }
        this.#paintPanels();
        this.#drawnTurns = turns;
        streamLatency?.drawn(streamId, frame.captureUs, performance.now());
        this.#drawnRevision = this.posture?.displayRevision;
        if (this.#drawnStreamId !== streamId) {
          this.#drawnStreamId = streamId;
          if (this.#recording?.longSide === this.#requestedLongSide) this.#recording.ready();
        }
      }
      this.#switchingDevice = false;
      const counters = this.#counters;
      counters.drawn += 1;
      if (using3D && this.#foldable3D?.hasLiveVideo) streamLatency?.drawn(streamId, frame.captureUs, performance.now());
      this.#undrawn = null;
      bench?.frameDrawn(frame.captureUs, timestamp, delayMs);
      counters.width = width;
      counters.height = height;
      this.#drawnSinceFrame = true;
      this.#displayDrawn = true;
      // The protocol measures capture to refresh, even when the canvas was painted early.
      if (timestamp === undefined) {
        this.#pendingPresentation = { streamId, captureUs: frame.captureUs, size };
        this.#schedulePresent();
      } else {
        this.#connection.frameDisplayed(streamId, frame.captureUs, size);
      }
      const hasLive3D = using3D && Boolean(this.#foldable3D?.hasLiveVideo);
      if (using3D && this.#modelCanvas?.hidden) this.#foldable3D?.setVisible(true);
      const becameLive = this.status !== 'live' || this.#stale;
      this.#stale = false;
      if (becameLive || (!using3D && canvas.hidden) || (hasLive3D && !this.#wasLiveVideo3D)) {
        this.status = 'live';
        if (!using3D) canvas.hidden = false;
        this.#wasLiveVideo3D = hasLive3D;
        this.#changed();
      } else {
        this.#wasLiveVideo3D = hasLive3D;
      }
    } finally {
      picture.close();
    }
  }

  #turnPicture(): void {
    if (this.status !== 'live' || this.#canvas.hidden || !this.#context) return;
    const turns = this.#protocol.quarterTurns(this.orientation);
    const delta = (((turns - this.#drawnTurns) % 4) + 4) % 4;
    if (delta === 0) return;
    const canvas = this.#canvas;
    const copy = document.createElement('canvas');
    copy.width = canvas.width;
    copy.height = canvas.height;
    copy.getContext('2d', { colorSpace: this.#screens.isWide ? 'display-p3' : 'srgb' })
      ?.drawImage(canvas, 0, 0);
    canvas.width = delta % 2 ? copy.height : copy.width;
    canvas.height = delta % 2 ? copy.width : copy.height;
    const context = this.#context;
    context.setTransform(1, 0, 0, 1, canvas.width / 2, canvas.height / 2);
    context.rotate((delta * Math.PI) / 2);
    context.drawImage(copy, -copy.width / 2, -copy.height / 2);
    this.#drawnTurns = turns;
    this.#paintPanels();
  }

  /** Puts the canvas on the screen's place, at the picture's own size where that is as good as the same. */
  #placePicture(): void {
    const rect = this.#picturePlace();
    if (rect) place(this.#canvas, rect);
  }

  #picturePlace(): Rect | null {
    const screen = this.#screenRect;
    return screen && this.#displayScale === 1
      ? picturePlace(screen, this.#canvas, globalThis.devicePixelRatio) : screen;
  }

  layout(): void {
    const info = this.info;
    const { body, cutout, homeButton, hinge } = this.#parts;
    const wasBent = Boolean(this.#bend);
    this.#bend = null;
    if (this.#foldPanels) this.#foldPanels.hidden = true;
    this.#stage.dataset.bent = 'false';
    if (!info || this.status === 'idle' || this.status === 'ended') {
      this.#screenRect = null;
      this.#bodyRect = null;
      this.#hasHomeButton = false;
      for (const part of [body, cutout, homeButton, hinge]) if (part) part.hidden = true;
      this.#parts.sideButtons?.set([]);
      return;
    }
    const turns = this.#protocol.quarterTurns(this.orientation);
    const drawsBody = Boolean(body) && this.#showsFrame;
    const shape: FrameShape = drawsBody
      ? shapeForDevice(this.#device, info.pointWidth, info.pointHeight, Boolean(this.posture))
      : BARE_SHAPE;
    const zoomScale = this.#zoomMode === 'fit' ? null : this.#zoomMode;
    const standalone = !this.#preview && !this.#stage.classList?.contains('canvas-stage');
    const margin = frameMargin(this.#device, drawsBody, standalone, this.#stage.clientHeight);
    const layout = frameLayout(shape, info.pointWidth, info.pointHeight, turns,
      this.#stage.clientWidth, this.#stage.clientHeight, margin, zoomScale);
    if (!layout) {
      this.#screenRect = null;
      this.#bodyRect = null;
      this.#hasHomeButton = false;
      this.#parts.sideButtons?.set([]);
      return;
    }
    this.#currentScale = layout.scale;
    this.#fitScale = layout.fitScale;
    this.#syncFoldableModel();
    this.#syncAndroidFold(shape, layout);
    const using3D = this.isModel3D;
    this.#stage.dataset.model3d = String(using3D);
    if (using3D) {
      this.#canvas.hidden = true;
      this.#foldable3D?.setVisible(this.status === 'live');
    }
    const live = this.status === 'live' && !this.#canvas.hidden && !using3D;
    this.#stage.dataset.zoomed = String(
      this.#zoomMode !== 'fit'
      && (layout.body.width + 24 > this.#stage.clientWidth || layout.body.height + 24 > this.#stage.clientHeight),
    );
    this.#screenRect = layout.screen;
    this.#bodyRect = drawsBody ? layout.body : null;
    this.#hasHomeButton = Boolean(shape.homeButton);
    this.#screenRadius = radiusCSS(layout.screenCorners ?? [layout.screenRadius]);
    this.#foldableCorners = layout.hinge
      ? (layout.screenCorners ?? Array<number>(4).fill(layout.screenRadius)) : null;
    this.#lastScreenLength = Math.max(layout.screen.width, layout.screen.height);
    this.#scheduleResize();
    this.#placePicture();
    this.#canvas.style.borderRadius = this.#screenRadius;
    if (body) {
      body.hidden = !live || !drawsBody;
      if (drawsBody) placeBody(body, layout.body, layout);
    }
    if (hinge) {
      hinge.hidden = !live || !layout.hinge;
      if (layout.hinge && layout.hingeKind) {
        hinge.dataset.kind = layout.hingeKind;
        place(hinge, layout.hinge);
      }
    }
    if (live && layout.hingeKind === 'crease' && this.#foldPanels) {
      const angle = this.#device?.platform === 'android' && this.posture?.posture === 'closed'
        ? undefined : postureAngle(this.posture);
      this.#bend = hingeBend(layout.body, turns, angle, layout.creaseAxis ?? 'horizontal');
      if (this.#bend) {
        this.#layoutPanels(layout);
        if (!wasBent) this.#paintPanels();
      }
    }
    if (cutout) {
      cutout.hidden = !live || !layout.cutout;
      if (layout.cutout && layout.cutoutKind) {
        place(cutout, layout.cutout);
        cutout.dataset.kind = layout.cutoutKind;
        cutout.style.transform = layout.turns ? `rotate(${layout.turns * 90}deg)` : '';
      }
    }
    if (homeButton) {
      homeButton.hidden = !live || !layout.homeButton;
      if (layout.homeButton) {
        place(homeButton, { ...layout.homeButton,
          x: layout.homeButton.x - layout.body.x, y: layout.homeButton.y - layout.body.y });
      }
    }
    // None on a device that takes no buttons, or folded, where the body is drawn bent.
    this.#parts.sideButtons?.set(live && drawsBody && !this.#bend && this.capabilities?.buttons
      ? placeSideButtons(sideButtons(shape, info.pointWidth, info.pointHeight), shape,
        info.pointWidth, info.pointHeight, layout)
      : []);
  }

  #layoutPanels(layout: FrameLayout): void {
    if (!this.#bend || !this.#foldPanels) return;
    this.#panelBox = layout.body;
    const { x, y, width, height } = layout.body;
    const relative = (rect: Rect): Rect => ({ ...rect, x: rect.x - x, y: rect.y - y });
    const transforms = hingePanels(this.#bend);
    this.#foldTiles.forEach((tile, index) => {
      place(tile.panel, layout.body);
      Object.assign(tile.panel.style, transforms[index]);
      placeBody(tile.body, { x: 0, y: 0, width, height }, layout);
      place(tile.canvas, relative(layout.screen));
      tile.canvas.style.borderRadius = this.#screenRadius;
      if (layout.hingeKind) tile.hinge.dataset.kind = layout.hingeKind;
      if (layout.hinge) place(tile.hinge, relative(layout.hinge));
    });
    this.#stage.dataset.bent = 'true';
    this.#foldPanels.hidden = false;
  }

  #paintPanels(): void {
    if (!this.#bend) return;
    const { width, height } = this.#canvas;
    for (const { canvas, context } of this.#foldTiles) {
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      context?.drawImage(this.#canvas, 0, 0);
    }
  }

  takeCounters() {
    const counters = this.#counters;
    this.#counters = newCounters();
    const decode = counters.decodeUs.sort((a, b) => a - b);
    const { decodeUs: _unused, ...rest } = counters;
    return {
      ...rest,
      decodeMedianMs: decode.length ? decode[Math.floor(decode.length / 2)] / 1000 : undefined,
      decodeMaxMs: decode.length ? decode[decode.length - 1] / 1000 : undefined,
      presented: this.#countingPresented ? counters.presented : undefined,
    };
  }

  countPresented(): void {
    if (this.#countingPresented) return;
    this.#countingPresented = true;
    const tick = () => {
      if (this.#destroyed) return;
      if (this.#drawnSinceFrame) {
        this.#counters.presented += 1;
        this.#drawnSinceFrame = false;
      }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  }

  statistics(): {
    text: string;
    details: string;
    fps: number;
    latencyMedianMs?: number;
    latencyP95Ms?: number;
    bitrateMbps: number;
    roundTripMs?: number;
    stall: Stall | null;
  } | null {
    if (this.#streamId === null || this.status !== 'live') return null;
    const stats = this.#connection.statistics(this.#streamId);
    if (!stats) return null;
    const latency = stats.latencyMedianMs === undefined ? '–' : `${Math.round(stats.latencyMedianMs)} ms`;
    const p95 = stats.latencyP95Ms === undefined ? '–' : `${Math.round(stats.latencyP95Ms)} ms`;
    const roundTrip = this.#connection.roundTripMs();
    const bitrateMbps = stats.bitrateBps / 1e6;
    return {
      // Keep a missing latency distinct from zero in the screen description.
      text: `${Math.round(stats.fps)} fps · ${stats.latencyMedianMs === undefined ? '– ms' : latency}`,
      details: `${Math.round(stats.fps)} frames a second; capture to screen ${latency} `
        + `(95th percentile ${p95}); ${bitrateMbps.toFixed(1)} Mb/s; round trip `
        + `${roundTrip === undefined ? '–' : `${roundTrip.toFixed(1)} ms`}`,
      fps: stats.fps,
      latencyMedianMs: stats.latencyMedianMs,
      latencyP95Ms: stats.latencyP95Ms,
      bitrateMbps,
      roundTripMs: roundTrip,
      stall: stall({ unansweredPings: this.#connection.unansweredPings(), undrawnMs: this.#undrawnMs() }),
    };
  }

  /** How long a frame of this stream has waited to be drawn. A hidden page draws nothing, which
   *  is no fault. */
  #undrawnMs(): number {
    if (globalThis.document?.visibilityState === 'hidden') this.#undrawn = null;
    return this.#undrawn?.streamId === this.#streamId ? performance.now() - this.#undrawn.sinceMs : 0;
  }
}

function place(element: HTMLElement, rect: Rect): void {
  const style = element.style;
  style.left = `${rect.x}px`;
  style.top = `${rect.y}px`;
  style.width = `${rect.width}px`;
  style.height = `${rect.height}px`;
}

function makeFoldTile(): FoldTile {
  const panel = document.createElement('div');
  panel.className = 'fold-panel';
  const body = document.createElement('div');
  body.className = 'device-body';
  const canvas = document.createElement('canvas');
  canvas.className = 'screen';
  const hinge = document.createElement('div');
  hinge.className = 'device-hinge';
  const overlay = document.createElement('div');
  overlay.className = 'screen-overlay';
  overlay.hidden = true;
  const highlight = document.createElement('div');
  highlight.className = 'element-highlight';
  overlay.append(highlight);
  panel.append(body, canvas, hinge, overlay);
  return { panel, body, canvas, hinge, overlay, highlight, context: canvas.getContext('2d', { alpha: false }) };
}

function radiusCSS(corners: readonly number[], inset = 0): string {
  return corners.map((value) => `${Math.max(0, value - inset)}px`).join(' ');
}

function placeBody(body: HTMLElement, rect: Rect, layout: FrameLayout): void {
  const corners = layout.bodyCorners ?? [layout.bodyRadius];
  place(body, rect);
  body.style.setProperty('--body-radius', radiusCSS(corners));
  body.style.setProperty('--glass-radius', radiusCSS(corners, layout.band));
  body.style.setProperty('--band', `${layout.band}px`);
}

function newCounters(): MirrorCounters {
  return {
    received: 0, keyframes: 0, decoding: 0, drawn: 0, presented: 0, droppedWaiting: 0,
    droppedQueue: 0, resets: 0, mostQueued: 0, width: 0, height: 0, decodeUs: [],
  };
}

function currentAppearance(): 'light' | 'dark' {
  const override = globalThis.document?.documentElement?.dataset?.theme;
  if (override === 'light' || override === 'dark') return override;
  if (typeof globalThis.matchMedia !== 'function') return 'dark';
  return globalThis.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let index = 0; index < a.length; index += 1) {
    if (a[index] !== b[index]) return false;
  }
  return true;
}
