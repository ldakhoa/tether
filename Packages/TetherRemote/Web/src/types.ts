
export { errorMessage } from './lib/wording.ts';
import type { Stall } from './lib/sessionStatus.ts';

export interface Device {
  id: string;
  name: string;
  kind: 'physical' | 'simulator' | 'emulator';
  platform: 'ios' | 'ipadOs' | 'watchOs' | 'tvOs' | 'visionOs' | 'android';
  osVersion?: string;
  modelName?: string;
  state: 'shutdown' | 'booting' | 'booted' | 'shuttingDown' | 'unavailable';
  unavailabilityReason?: string;
  canBoot: boolean;
  /** Available only for a build installed in a browser simulator. */
  preview?: { name: string; build: string | null; runtime: string; notices: boolean };
  /** Opaque per-guest registration token from hosts that negotiate guest-registration inventory. */
  registrationId?: string;
  /** The hardware's identifier, such as `iPhone18,1`, from hosts that say what a device looks like. */
  modelIdentifier?: string;
  /** The finish of its housing as the device reports it, from the same hosts. */
  enclosureColor?: string;
}

export interface ConnectionState {
  name: 'connecting' | 'pairing' | 'connected' | 'waiting' | 'needsPairing' | 'failed'
    /** A fleet member's page the hub no longer serves: signed out or removed. Nothing is retried. */
    | 'signedOut'
    /** A fleet member's link to a device or session this browser cannot open. */
    | 'unavailable';
  message: string;
  /** With `failed`: the session in the page's link is over, or is another person's. */
  sessionEnded?: boolean;
  hostName?: string;
  retryAt?: number;
  retryAfterMs?: number;
}

export type Orientation = 'portrait' | 'landscapeLeft' | 'portraitUpsideDown' | 'landscapeRight';

export interface StreamStatistics {
  fps: number;
  latencyMedianMs?: number;
  latencyP95Ms?: number;
  bitrateBps: number;
}

export interface WasmClient {
  readonly isClosed: boolean;
  readonly isEstablished: boolean;
  free(): void;
  takeOutgoing(): Uint8Array;
  receive(bytes: Uint8Array, nowUs: number): unknown[];
  send(message: unknown): void;
  ping(nowUs: number): void;
  sendFeedback(): void;
  frameDisplayed(streamId: number, captureTimeUs: number, sizeBytes: number, nowUs: number): void;
  frameDropped(streamId: number, sizeBytes: number): boolean;
  framesDiscarded(streamId: number, count: number, sizeBytes: number): void;
  frameSkipped(streamId: number, sizeBytes: number): void;
  statistics(streamId: number, nowUs: number): StreamStatistics | undefined;
  roundTripMs(): number | undefined;
  hostToClientUs(hostUs: number): number | undefined;
}

export interface WasmClientConstructor {
  pair(
    clientId: string,
    clientName: string,
    privateKey: Uint8Array,
    publicKey: Uint8Array,
    code: string,
  ): WasmClient;
  connect(
    clientId: string,
    clientName: string,
    privateKey: Uint8Array,
    publicKey: Uint8Array,
    hostId: string,
    hostName: string,
    hostPublicKey: Uint8Array,
  ): WasmClient;
}

export interface Protocol {
  Client: WasmClientConstructor;
  protocolVersion: () => number;
  generateIdentity: () => { clientId: string; privateKey: Uint8Array; publicKey: Uint8Array };
  fingerprint: (publicKey: Uint8Array) => string;
  normalizeCode: (code: string) => string | undefined;
  quarterTurns: (orientation: Orientation) => number;
  rotatedLeft: (orientation: Orientation) => Orientation;
  rotatedRight: (orientation: Orientation) => Orientation;
  uprightSize: (width: number, height: number, orientation: Orientation) => Size;
  viewToNative: (
    x: number,
    y: number,
    viewWidth: number,
    viewHeight: number,
    pointWidth: number,
    pointHeight: number,
    orientation: Orientation,
    clamped: boolean,
  ) => Point | undefined;
  decoderConfig: (parameterSets: Uint8Array[]) => {
    codec: string;
    description: Uint8Array;
    colorSpace?: VideoColorSpaceInit;
  } | undefined;
}

export interface Point {
  x: number;
  y: number;
}
export type MirrorStatus = 'idle' | 'starting' | 'live' | 'ended';
export type Posture = 'closed' | 'halfOpen' | 'open';
export type FoldTarget = { type: 'posture'; posture: Posture } | { type: 'hingeAngle'; degrees: number };
export type HardwareButton = 'home' | 'lock' | 'volumeUp' | 'volumeDown' | 'siri' | 'appSwitcher';

export interface FoldableState {
  posture: Posture | 'unknown';
  hingeAngle?: number;
  settable: Posture[];
  angleSettable: boolean;
  unsupportedReason?: string;
  streamId: number;
  displayRevision: number;
}

export interface DeviceCapabilities {
  touch: boolean;
  multiTouch: boolean;
  keyboard: boolean;
  buttons: boolean;
  rotation: boolean;
}

export type VideoCodec = 'h264' | 'hevc' | 'mjpeg';

export interface StreamInfo extends Size {
  streamId: number;
  deviceId: string;
  codec: VideoCodec;
  /** The app runs in this page and hands over its pictures without encoding them. */
  direct?: boolean;
  pointWidth: number;
  pointHeight: number;
  orientation: Orientation;
  capabilities: DeviceCapabilities;
}

export interface MirrorView {
  deviceId: string | null;
  status: MirrorStatus;
  reason: string;
  orientation: Orientation;
  posture: FoldableState | null;
  capabilities: DeviceCapabilities | undefined;
  info: StreamInfo | null;
  isModel3D: boolean;
  softwareDecoding: boolean;
  /** The browser's H.264 decoder gave up on this screen. */
  decoderFailed: boolean;
}

export interface MirrorStatisticsView {
  text: string;
  details: string;
  fps: number;
  latencyMedianMs?: number;
  latencyP95Ms?: number;
  bitrateMbps: number;
  roundTripMs?: number;
  /** A fault the page sees for itself; see `lib/sessionStatus.ts`. */
  stall?: Stall | null;
}

export interface RemoteTool {
  name: string;
  title: string;
}

export class RemoteRequestError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

export type RemoteResult =
  | { type: 'done' }
  | { type: 'streamStarted'; info: StreamInfo }
  | { type: 'screenshot'; png: Uint8Array<ArrayBuffer>; orientation: Orientation }
  | { type: 'failed'; code: string; message: string }
  | { type: 'tools'; tools: RemoteTool[] }
  | { type: 'tool'; text: string; images?: ToolImage[]; isError: boolean; truncated: boolean };

/** An image a tool sent with its text (a view `lookin_view_image` drew, a response body), as the
 * protocol hands it over. */
export interface ToolImage {
  mimeType: string;
  data: Uint8Array<ArrayBuffer>;
}

export type CallTool = (tool: string, args?: Record<string, unknown>) => Promise<RemoteResult>;

export interface Size {
  width: number;
  height: number;
}

export interface Rect extends Size {
  x: number;
  y: number;
}

export interface TreeElement {
  path: string;
  children: TreeElement[];
  secure?: boolean;
  frame?: Rect;
  role?: string;
  label?: string;
  identifier?: string;
  value?: string;
  hint?: string;
  traits?: string[];
  enabled?: boolean;
  checked?: boolean;
}

export interface ElementTree {
  screen: Size;
  root: TreeElement;
  omitted: number;
}

export interface ElementHighlight {
  frame: Rect;
  treeScreen: Size;
  isHover: boolean;
  severity?: AccessibilitySeverity;
  extraFrames?: Rect[];
}

export type AccessibilitySeverity = 'error' | 'warning' | 'notice';

export interface AccessibilityAuditElement {
  role: string;
  label: string | null;
  identifier: string | null;
  frame: Rect;
}

export interface AccessibilityAuditIssue {
  id: string;
  check: string;
  severity: AccessibilitySeverity;
  title: string;
  why: string;
  fix: string;
  detail: string | null;
  estimated: boolean;
  elements: AccessibilityAuditElement[];
}

export interface AccessibilityAuditReport {
  screen: Size | null;
  elementsChecked: number;
  contrastChecked: number;
  issues: AccessibilityAuditIssue[];
  notes: string[];
  text: string;
}

export type DesignBlendMode = 'normal' | 'difference' | 'multiply';

export interface DesignToolsState {
  showGrid: boolean;
  gridSpacing: number;
  gridColor: string;
  gridOpacity: number;
  showRulers: boolean;
  measuring: boolean;
  /** The Magnifier has the pointer. Never on together with `measuring`. */
  magnifying: boolean;
  comparisonUrl: string | null;
  comparisonName: string;
  comparisonOpacity: number;
  comparisonBlend: DesignBlendMode;
  comparisonVisible: boolean;
}

export interface TouchIndicator {
  id: number;
  x: number;
  y: number;
  /** One of the two fingers of an Option (Alt) pinch, shown whether Show Touches is on or not. */
  option?: boolean;
  /** Where Option's fingers would go down: nothing is pressed yet. */
  hover?: boolean;
  /** Set once the finger lifted and the mark is fading; a number of its own for each such mark. */
  lifted?: number;
}

/** Chooses a point on the mirrored screen while the stage keeps input from the device. */
export interface StagePicker {
  /** The screen's size in the device's points, the space `move` and `pick` are given in. */
  screen: Size;
  move: (point: Point | null) => void;
  pick: (point: Point) => void;
}

export interface Screenshot {
  url: string;
  blob: Blob;
  deviceName: string;
  filename: string;
  /** The same picture inside the device the mirror draws, when the page could draw one. */
  framed: { url: string; blob: Blob } | null;
}

export interface StageMessage {
  visible: boolean;
  title: string;
  text: string;
  /** `help` is the button's tooltip. */
  button: { label: string; action: () => void; help?: string } | null;
  /** A second button, for the way on that is not the main one. */
  secondary?: { label: string; action: () => void };
  /** A link beside the button, such as the way back to the fleet's Devices. */
  link?: { label: string; href: string };
  /** The device to draw behind the message while it shows no picture, as the Mac's canvas does. */
  device?: Device | null;
  /**
   * How the message over a drawn device looks, as on the Mac: a large Start button alone, a
   * spinner with what is happening, or a warning with advice. Anything else shows title and text.
   * With no device, `connect` shows Connect a Device: the title and text under its illustration.
   */
  style?: 'start' | 'busy' | 'warning' | 'connect';
}
