// A dependency-free client for Fleet's bearer API. No browser cookies, saved
// profile or implicit retries. The caller keeps the ID across interruptions.
export interface DeviceFilter {
  platform?: 'ios' | 'android';
  kind?: 'simulator' | 'emulator';
  model?: string;
  minOs?: string;
  maxOs?: string;
  capabilities?: string;
  /** Tags the device must all carry, separated by commas. */
  tag?: string;
  /** A group of Macs the hub's operator named. */
  pool?: string;
  /** Only devices whose Mac can start them in this service tier. */
  serviceTier?: ServiceTier['name'];
}

/** What a device must be when the hub chooses it. Every field given has to hold. */
export interface Match {
  platform?: 'ios' | 'android';
  /** `device` asks for a real phone or tablet of a lab. Without it a request never gets one. */
  kind?: 'simulator' | 'emulator' | 'device';
  /**
   * The device by its name, such as `iPhone 17 Pro`, instead of `model`. With `os`, `27.1`, `27`,
   * `26.2+`, `26-27`, `api35` or `newest`. Both need a hub with the feature `booking-borrow`.
   */
  device?: string;
  os?: string;
  model?: string;
  /** Exactly this version; not together with minOs or maxOs. */
  osVersion?: string;
  minOs?: string;
  maxOs?: string;
  capabilities?: string;
  /** The form factor, such as `phone` or `tablet`. */
  form?: string;
  /** Traits and tags, such as `tag=ci,device_location=eu`. */
  require?: string;
  /** The public name of a disposable device's image. */
  image?: string;
  /** The baseline a disposable device starts from: `name` or `name@version`. */
  baseline?: string;
  /** A group of Macs the hub's operator named. */
  pool?: string;
  /**
   * Whether a Mac may make the device when no free one fits. It takes minutes, and the device is
   * deleted afterwards. Not with `baseline`. Needs a hub with the feature `booking-create`.
   */
  create?: boolean;
  /**
   * Whether a Mac may first install the system, when none that could make the device has it. Only
   * with `create` and one exact version in `os` or `osVersion`, or an `image`. The hub, its device
   * pools and the Mac must allow it. Needs a hub with the feature `booking-download`.
   */
  allowDownload?: boolean;
}

/** How the device's system services run (simulators with iOS 18.5 or newer). */
export interface ServiceTier {
  name: 'stock' | 'lean' | 'slim';
  /** Features to keep although the tier turns them off. Not together with `except`. */
  keep?: string[];
  /** Features to turn off beside those of the tier. Not together with `keep`. */
  except?: string[];
}

export interface Pin {
  sessionId: string;
  revision: string;
}

/** A hub can describe the private route. Only the attached client can test its local Metro. */
export interface Metro {
  mechanism: 'reverse' | null;
  devicePort: 8081;
  preparation: 'unavailable' | 'unprepared' | 'check_client' | 'ended';
  prerequisites: string[];
  next: string;
}

export interface Device extends Pin {
  host: string;
  name: string;
  platform: string;
  busy: boolean;
  agentDraining?: boolean;
  agentHeld?: boolean;
  workerImage?: string;
  metro?: Metro;
  /** What the Mac measured of the device. A trait it did not measure is left out. */
  traits?: Traits;
  /** The operator's inventory, including the worker's physical location when known. */
  declared?: Record<string, string> & { device_location?: 'eu' | 'us' };
  /** Traits the operator declared otherwise than the Mac measured them; no value of them matches. */
  conflicts?: string[];
  /** What a booking that names no wait queues for, on a hub with a `queue-wait`. */
  queueWaitSeconds?: number;
}

export interface Traits {
  abi?: string[];
  gpu?: string;
  form?: string;
  modelKey?: string;
  retention?: string;
}

export type Readiness = 'ready' | 'busy' | 'unknown' | 'incompatible';
export interface Assessment extends Device {
  status: Readiness;
  reason: string;
  missing: string[];
  unknown: string[];
  requirements: Record<string, {
    actual: string | string[] | null; source: 'connector' | 'operator' | 'unknown';
    declared?: string; conflict?: boolean; stale?: boolean; lastKnown?: string | string[]; supported?: boolean;
  }>;
  /** Every reason a claim would not work now; the first one is `reason`. Older hubs leave it out. */
  blockers?: Blocker[];
}

export interface Blocker {
  code: string;
  message: string;
  /** Whether the same request can work later. */
  retryable: boolean;
}

export interface Slots {
  held: number;
  waiting: number;
  /** null without a limit. */
  left: number | null;
}

/** A Mac of the token's pools, also one that left within a day. */
export interface HostState {
  host: string;
  state: 'online' | 'paused' | 'offline';
  seenAt: number | null;
  capacity: 'free' | 'busy' | 'full' | 'unknown';
  platforms: { platform: string; available: boolean | null; reason: string | null; since: number }[];
}

/** What an explanation says beside its devices. Every field is new, so an older hub has none. */
export interface Explanation {
  status: Readiness;
  advice: string;
  items: Assessment[];
  slots?: { token: Slots; account: Slots & { limit: number | null; waitingPerMac: number } };
  hosts?: HostState[];
  /** The kinds of device there are, when nothing matched. */
  available?: { platform: string | null; kind: string | null; model: string | null; osVersion: string | null }[];
  /** Whether no Mac has the system version asked for; null when nobody can say. */
  missingRuntime?: boolean | null;
  /** What a Mac could make for a booking with `create`, when nothing matched. */
  creatable?: {
    platform: string; kind: string; model: string; osVersion: string; open: boolean;
    modelKey?: string; image?: string; abi?: string; deviceLocation?: 'eu' | 'us';
  }[];
  /** The system a Mac would have to install first, when that alone is missing. */
  downloadable?: {
    platform: 'ios' | 'android';
    version: string;
    /** The kind of Android system image. */
    tag?: string;
    /** On how many computers it would help. */
    macs: number;
    /** Who does not allow it for bookings; null when `allowDownload` gets it installed. */
    missing: 'hub' | 'allowlist' | 'pool' | 'mac' | null;
  };
}

/** The caller's own token, and the hub's version and features. */
export interface TokenStatus {
  /** Public identity for project setup. Older hubs omit it. */
  id?: string;
  kind: 'device' | 'library';
  scope: string;
  label: string;
  expiresAt: number | null;
  /** null when the hub does not divide its Macs into pools. */
  pools: { host: string; mode: string; maxLeaseSeconds: number | null }[] | null;
  limits: Record<string, number | null> & {
    /** One account across its device tokens. Older hubs omit these fields and null means off. */
    iosDevicesPerAccount?: number | null;
    androidDevicesPerAccount?: number | null;
  };
  hub: { version: string; features: string[] };
}

/** How many Macs and devices the token may use. */
export interface FleetStatus {
  hosts: { online: number; paused: number; offline: number };
  devices: { total: number; free: number; busy: number; unknown: number };
  slots: NonNullable<Explanation['slots']>;
}

/** One device, a few to choose from, or what the device must be: exactly one of the three. */
export type Selection = Terms & (
  | (Pin & { candidates?: undefined; match?: undefined })
  /** 1 to 15 different devices; the hub takes the first that is free. */
  | { candidates: Pin[]; match?: undefined; sessionId?: undefined; revision?: undefined }
  | { match: Match; candidates?: undefined; sessionId?: undefined; revision?: undefined });

export interface Terms {
  runId?: string;
  /** With sessionId and revision, check this approved library build. Installing it is separate. */
  preloadBuildId?: number;
  /** Traits to recheck at grant, including for a pin or a list of candidates. */
  require?: string;
  /** Left out, the hub's own default length applies; a hub without one refuses the booking. */
  leaseSeconds?: number;
  maxLeaseSeconds?: number;
  /**
   * How long to queue for a busy device, 0 to 3600 as the hub allows. Left out, the hub's
   * `queue-wait`, which is none unless its operator set one.
   */
  waitSeconds?: number;
  /**
   * Wait until it is this booking's turn, however long that takes, as long as you read its status
   * at least once a minute, as `reservationUpdates` does. Only with `match`, and not with
   * `waitSeconds`. Needs a hub with the feature `booking-borrow`.
   */
  untilMyTurn?: boolean;
  /** With `untilMyTurn`: the booking that a restart of the hub ended, whose place this one takes. */
  follows?: string;
  /**
   * For the hub's admission program: at most 16 pairs, with keys from a-z, 0-9, _, . and - and
   * values of at most 256 characters. The receipt says whether the hub used them.
   */
  metadata?: Record<string, string>;
  /**
   * Only devices that can run in this tier. The device is not restarted for it: call `boot_device`
   * with the tier once it is attached, as `withWorkerDevices` does.
   */
  serviceTier?: ServiceTier;
  /** How the booking shows in the lists of bookings, up to 80 characters. */
  label?: string;
  /**
   * Your own short texts about the booking, at most 8, shown to you and to administrators.
   * Needs a hub with the feature `booking-meta`.
   */
  meta?: Record<string, string>;
}

export interface Receipt {
  kind?: 'booking';
  /** The name the booking's agent gave itself; not sent to somebody the booking was handed to. */
  agentLabel?: string;
  /** The `meta` booked with; not sent to somebody the booking was handed to. */
  meta?: Record<string, string>;
  /** What the operator's admission program gave the booking; 0 without one. */
  priority?: number;
  /** The device this booking has; null while the hub chooses. An older hub leaves it out. */
  device?: { host: string; name: string; platform: string; kind: string | null; osVersion: string | null; model: string | null; modelKey?: string; metro?: Metro } | null;
  /** The build requested for this pin. This says nothing about whether it was installed. */
  preloadBuildId?: number;
  /** The tier asked for, what the Mac says the device runs in, and what a start confirmed. */
  serviceTier?: { asked: ServiceTier | null; reported: unknown; confirmed: unknown };
  label?: string | null;
  /** `open` while a handover's secret can attach, `attached` once it did. */
  handover?: 'open' | 'attached' | null;
  /** The signed-in holder can open this reserved emulator from the dashboard. */
  browserScreen?: boolean;
  /** Only from create, when metadata was sent: 'ignored' by a hub without an admission program. */
  metadata?: 'used' | 'ignored';
  requestId: string;
  /** `preparing` while a Mac makes the device, which `creation` follows. */
  status: 'pending' | 'preparing' | 'reserved' | 'attaching' | 'attached' | 'cancelling' | 'cancelled'
    | 'expired' | 'busy' | 'revoked' | 'ended' | 'unconfirmed' | 'unavailable' | 'interrupted';
  /** Left out, with `revision`, while the hub still chooses the device. */
  sessionId?: string;
  revision?: string;
  maxLeaseSeconds?: number;
  leaseSeconds?: number | null;
  expiresAt?: number | null;
  attachBy?: number | null;
  queuePosition?: number | null;
  /** Only when the booking named no wait and the hub's `queue-wait` gave it one. */
  waitSeconds?: number;
  /** Only when the booking was made with it. */
  untilMyTurn?: true;
  queueMs?: number | null;
  attachMs?: number | null;
  grant?: 'ready' | 'waiting' | 'refused' | null;
  readyMs?: number | null;
  firstReplyMs?: number | null;
  bootReplyMs?: number | null;
  firstFrameMs?: number | null;
  grantedMs?: number | null;
  /** Why the booking waits or how it ended, as a code of the HTTP reference. */
  code?: string | null;
  /** How far the device is that a Mac makes, or made, for this booking. */
  creation?: {
    stage: 'asked' | 'creating' | 'booting' | 'ready' | 'failed';
    ms: number;
    /** The most `ms` can become: the hub gives up then. */
    limitMs?: number;
    /** Why it failed, as a word of the HTTP reference. */
    reason: string | null;
    device: { host: string; platform: string; kind: string; model: string; osVersion: string };
  };
  /** The system a Mac installs, or installed, for this booking with `allowDownload`. */
  download?: { platform: 'ios' | 'android'; version: string; tag?: string; state: 'installing' | 'installed' | 'failed' };
  /** Only of a booking with `retention`: what it asked for. */
  retention?: 'none';
  /** Only with `retention`: whether the Mac deleted the device; null until the hub knows. */
  deviceDeleted?: 'yes' | 'unconfirmed' | null;
  /** Only of a booking whose device was given to be saved: the version, and how that ended. */
  baseline?: {
    asked: string;
    state: 'saving' | 'saved' | 'failed';
    /** Why it failed, as a word of the HTTP reference. */
    reason?: string;
    /** What the saved version is, once it is saved. */
    digest?: string;
  };
  /** With `ended_by_operator`: what the administrator said about it. */
  reason?: string | null;
  /** Whether the Mac let the device go after the booking ended. */
  release?: { state: 'pending' | 'done' | 'unconfirmed'; at: number } | null;
}

/** Something that happened to a booking. */
export interface BookingEvent {
  /** Pass the last one as `after` to go on from there. */
  id: number;
  /** `status`, `granted`, `position`, `expires_soon`, `device_unhealthy`, `device_recovered`, `released`, or a later hub's. */
  event: string;
  data: Record<string, unknown> & { status?: string; code?: string | null; sessionId?: string | null; revision?: string | null };
}

/** What a handover may do beside calling the device's tools. */
export type HandoverRight = 'files' | 'ports' | 'adb' | 'commands' | 'screen' | 'egress';

/** A device somebody holds without a booking. */
export interface DirectHold {
  sessionId: string;
  device: { name: string; host: string };
  startedAt: number;
  expiresAt: number | null;
}

export interface Timing {
  samples: number;
  last: number | null;
  p50: number | null;
  p90: number | null;
}

export interface BookingStats extends Pin {
  attempts: number;
  statuses: Record<string, number>;
  grants: Record<string, number>;
  grantPercent: number | null;
  queueMs: Timing;
  attachMs: Timing;
  readyMs: Timing;
  firstReplyMs: Timing;
  bootReplyMs: Timing;
  firstFrameMs?: Timing;
  grantedMs?: Timing;
  totalGrantedMs?: number | null;
}

/** Recent availability for this project and the calling device token. */
export interface BuildAccess {
  project: string;
  agentId: string;
  availability: 'ready' | 'busy' | 'otherRevision' | 'notSeen';
}

/** The request ID exists before dispatch. Only ready carries a simulator build number. */
export type BuildRequest = { id: string; project: string; commit: string } & (
  | { state: 'queued' | 'building' }
  | { state: 'ready'; build: number; bundle: string; scheme: string; xcode: string; sha256: string }
  | { state: 'failed'; reason: typeof buildFailures[number]; errors?: string[] }
);

/** A build in the hub's library. */
export interface Build {
  id: number;
  app_id: number;
  name: string;
  platform: string;
  bundle_id: string;
  process_name: string;
  version_name: string;
  build_number: string;
  version_label: string | null;
  status_label: string | null;
  binary: { version_name: string; build_number: string };
  abis: string[] | null;
  target: 'simulator' | 'device' | null;
  minimum_os: string | null;
  uploader: string;
  uploaded_at: number;
  completed_at: number | null;
  delete_after: number | null;
  bytes: number;
}

export interface BuildQuery {
  limit?: number;
  page?: number;
  app_id?: number;
  q?: string;
  platform?: 'ios' | 'android';
  target?: 'simulator' | 'device';
  status?: 'Backlog' | 'In Progress' | 'Done' | 'Rejected';
  sort?: 'version_name' | 'status_label' | 'uploaded_at';
  dir?: 'asc' | 'desc';
}

/** A test run. `flows` and `deviceReset` are only in a single run, not in a list. */
export interface Run {
  id: string;
  status: 'running' | 'passed' | 'failed' | 'aborted';
  failureKind: 'product' | 'environment' | null;
  errorMessage: string | null;
  createdAt: number;
  finishedAt: number | null;
  createdBy: string;
  finishedBy: 'client' | 'hub' | null;
  client: string;
  exitCode: number | null;
  isCi: boolean;
  ci: { provider: string | null; branch: string | null; commit: string | null; jobUrl: string | null } | null;
  build: { id: number; appName: string | null; versionName: string | null; buildNumber: string | null; platform: string } | null;
  total: number;
  passed: number;
  failed: number;
  skipped: number;
  flakyCount: number;
  failureGroups: Record<string, { count: number; first: number }>;
  serviceTier: { name: string; keep: string[] } | null;
  resetRequested: boolean;
  deviceReset?: { requested: boolean; devices: Record<string, unknown>[] };
  flows?: RunFlow[];
  selectorPatchTarget?: { flow?: number; step?: number } | null;
  watchSessionId?: string | null;
  watchSessionIds?: string[];
  watchDevices?: { id: string; slot: number; sessionId: string }[];
}

export interface RunFlow {
  idx: number;
  name: string;
  file: string | null;
  status: 'pending' | 'running' | 'passed' | 'failed' | 'skipped' | 'not-run';
  startedAt: number | null;
  device: { sessionId?: string | null; deviceId?: string | null; deviceName?: string | null; platform?: string | null } | null;
  hasScreenshot: boolean;
  durationMs?: number;
  steps?: { index: number; name: string; status: string; durationMs: number; message: string | null; [more: string]: unknown }[];
  failureKind?: 'product' | 'environment' | null;
  failureMessage?: string | null;
  skipReason?: string | null;
  screenshotNote?: string | null;
  flaky?: boolean;
  attempts?: { outcome: string; durationMs: number; steps: number }[];
  suiteRecording?: boolean;
  video?: { bytes: number; ended: boolean; endReason: string | null; notRecorded: string | null; evicted: boolean } | null;
}

export interface RunQuery {
  limit?: number;
  /** Older runs than this cursor, from `nextCursor`. */
  before?: number;
  /** Newer runs than this cursor, from `prevCursor`. */
  after?: number;
  ci?: '1' | '0';
  build?: number;
  status?: Run['status'];
  flow?: string;
  failureKind?: 'product' | 'environment';
  flowFailureKind?: 'product' | 'environment';
  flaky?: '1' | '0';
  hasSelectorPatch?: '1' | '0';
  context?: string;
}

/** One entry of the hub's operational history, as `tether-hub logs` prints it. */
export interface HistoryEvent {
  sequence: number;
  at: number;
  event: string;
  connection?: unknown;
  mac?: string;
  label?: string;
  booking?: string;
  device?: string;
  actor?: unknown;
  reason?: string;
  number?: number;
  repeated?: number;
  /** A prepared pool of devices, its slot, and the saved device it starts from. */
  pool?: string;
  slot?: number;
  baseline?: string;
  /** How many devices each outcome had, such as `kept` or `removed`. */
  counts?: Record<string, number>;
  /** The names of the settings, or of what else an administrator changed. */
  keys?: string[];
  /** A device's tags that came and went. */
  added?: string[];
  removed?: string[];
  /** What set the event off, where `reason` says something else, such as `idle_delete`. */
  trigger?: string;
}

export interface HistoryQuery {
  /** How many, 1 to 512. */
  lines?: number;
  /** Seconds since 1970, or how long ago, such as `10m`, `2h` or `3d`. */
  since?: string;
  /** The `cursor` of an earlier reply; not together with `since`. */
  after?: string;
  event?: string;
  host?: string;
}

export class FleetError extends Error {
  readonly status?: number;
  /** What the hub said when it refused, for the person who asked (never the token or a path). */
  readonly sentence?: string;
  /** The reason as a code of the HTTP reference; undefined from an older hub. */
  readonly code?: string;
  /** Whether nothing was done and the same request can work later. */
  readonly retryable: boolean;
  /** When to try again, if the hub says. */
  readonly retryAfterSeconds?: number;
  /** With `client_too_old`: the oldest version this hub answers. */
  readonly requiredVersion?: string;
  /** With `confirmation_needed`: a line for each of the first that match, and how many more do. */
  readonly matches?: string[];
  readonly more?: number;

  constructor(status?: number, message?: string, sentence?: string, reason: Reason = {}) {
    super(message ?? (status
      ? 'Fleet returned HTTP ' + status + (sentence ? ': ' + sentence : '')
      : 'No valid Fleet reply. Check status before proceeding.'));
    this.name = 'FleetError';
    this.status = status;
    this.sentence = sentence;
    this.code = reason.code;
    this.retryable = reason.retryable === true;
    this.retryAfterSeconds = reason.retryAfterSeconds;
    this.requiredVersion = reason.requiredVersion;
    this.matches = reason.matches;
    this.more = reason.more;
  }
}

interface Reason {
  sentence?: string;
  code?: string;
  retryable?: boolean;
  retryAfterSeconds?: number;
  requiredVersion?: string;
  matches?: string[];
  more?: number;
}

/** Sent as `x-tether-client`, so that a hub can say when this client is too old for it. The version
 *  is Tether's own; a test compares them. */
export const CLIENT = 'fleet-node/0.9.0';

/** A question before several holds end names twenty of them. */
const LONGEST_REFUSAL = 64 * 1024;

/**
 * What the hub says about a refusal: its code and its sentence, without control characters. An answer
 * without a code may be a proxy's: its sentence counts only if it is short plain text, and never with
 * a server error.
 */
async function refusal(response: Response): Promise<Reason | undefined> {
  try {
    if (!response.body || response.status < 400) return undefined;
    const reader = response.body.getReader();
    let text = '';
    const decoder = new TextDecoder('utf-8', { fatal: true });
    try {
      for (let bytes = 0; bytes < LONGEST_REFUSAL;) {
        const { value, done } = await reader.read();
        if (done) break;
        bytes += value.byteLength;
        text += decoder.decode(value, { stream: true });
      }
    } finally {
      await reader.cancel();
    }
    const data: unknown = JSON.parse(text);
    if (!object(data) || typeof data.error !== 'string') return undefined;
    const reason: Reason = {};
    if (typeof data.code === 'string' && /^[a-z_]{1,48}$/.test(data.code) && typeof data.retryable === 'boolean') {
      reason.code = data.code;
      reason.retryable = data.retryable;
      if (count(data.retryAfterSeconds)) reason.retryAfterSeconds = data.retryAfterSeconds;
      if (typeof data.requiredVersion === 'string' && /^[0-9A-Za-z.+-]{1,32}$/.test(data.requiredVersion)) reason.requiredVersion = data.requiredVersion;
      if (reason.code === 'confirmation_needed' && names(data.matches) && count(data.more)) {
        reason.matches = data.matches.slice(0, 20).map(line => Array.from(line.replace(/\p{Cc}/gu, '')).slice(0, 1000).join(''));
        reason.more = data.more + Math.max(0, data.matches.length - 20);
      }
      // The hub wrote this, or its operator did: they may name a channel or an address.
      const sentence = Array.from(data.error.replace(/\p{Cc}/gu, '')).slice(0, 500).join('');
      if (sentence) reason.sentence = sentence;
      return reason;
    }
    if (response.status >= 500) return undefined;
    // Printable text of one sentence or two: nothing that could carry a path or a control code.
    if (data.error.length <= 300 && /^[\p{L}\p{N} .,;:'’“”"()\-–—]+$/u.test(data.error)) reason.sentence = data.error;
    return reason;
  } catch {
    return undefined;
  }
}

export function bookingId(): string {
  return Math.floor(Date.now() / 1000) + '-' + crypto.randomUUID();
}

/** Generate and save one ID per intended build, before contacting the hub. */
export function buildRequestId(): string {
  return crypto.randomUUID().replaceAll('-', '');
}

const buildFailures = ['offline', 'timeout', 'cancelled', 'revoked', 'revision', 'fetch', 'checkout',
  'dependencies', 'compile', 'package', 'upload', 'capacity'] as const;

function buildCommit(value: unknown): value is string {
  return typeof value === 'string' && /^[a-f0-9]{40}(?:[a-f0-9]{24})?$/.test(value);
}

function buildText(value: unknown, bytes: number): value is string {
  return typeof value === 'string' && value.trim().length > 0 && !/\p{Cc}/u.test(value)
    && new TextEncoder().encode(value).length <= bytes;
}

function buildRequest(value: unknown): value is BuildRequest {
  if (!object(value) || !buildCommit(value.commit) || typeof value.project !== 'string'
    || typeof value.id !== 'string' || !/^[a-f0-9]{32}$/.test(value.id)) return false;
  const only = (...fields: string[]) => Object.keys(value).every(k =>
    ['project', 'commit', 'id', 'state', ...fields].includes(k));
  switch (value.state) {
    case 'building':
    case 'queued': return only();
    case 'ready': return only('build', 'bundle', 'scheme', 'xcode', 'sha256')
      && count(value.build) && value.build > 0 && buildText(value.bundle, 512)
      && buildText(value.scheme, 128) && buildText(value.xcode, 128)
      && typeof value.sha256 === 'string' && /^[0-9a-f]{64}$/.test(value.sha256);
    case 'failed': return only('reason', 'errors') && buildFailures.some(reason => reason === value.reason)
      && (value.errors === undefined || (names(value.errors) && (value.errors.length === 0 ||
        (value.reason === 'compile' && value.errors.length <= 5 && value.errors.every(line => buildText(line, 320))))));
    default: return false;
  }
}

function pairs(value: unknown): boolean {
  return object(value) && Object.keys(value).length <= 16 && Object.entries(value).every(([key, text]) =>
    /^[a-z0-9_.-]{1,64}$/.test(key) && typeof text === 'string' && Array.from(text).length <= 256);
}

/** The hub's rule for a booking's `meta`. */
function shortPairs(value: unknown): boolean {
  return object(value) && Object.keys(value).length <= 8 && Object.entries(value).every(([key, text]) =>
    /^[A-Za-z0-9_.-]{1,40}$/.test(key) && typeof text === 'string' && text.trim() === text
    && !/\p{Cc}/u.test(text) && text.length > 0 && Array.from(text).length <= 80);
}

/** The query of a list: only the names the route knows, with plain values. */
export function listQuery(input: object, keys: string[]): string {
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(input)) {
    if (value === undefined) continue;
    check(keys.includes(key) && ((typeof value === 'string' && value.length > 0 && value.length <= 512) || count(value)));
    params.set(key, String(value));
  }
  return params.size ? '?' + params : '';
}

function build(value: unknown): value is Build {
  return object(value) && count(value.id) && typeof value.platform === 'string' && typeof value.bundle_id === 'string';
}

function run(value: unknown): value is Run {
  return object(value) && typeof value.id === 'string' && typeof value.status === 'string';
}

export function object(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function validId(value: unknown): value is string {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{43}$/.test(value);
}

function pinned(value: Record<string, unknown>): boolean {
  return validId(value.sessionId) && validId(value.revision);
}

/** Only an exact version or catalog image can request a download. The hub checks its catalog and policy. */
function namesSystem(match: Record<string, string | boolean>): boolean {
  const ios = match.platform !== 'android' && match.kind !== 'emulator';
  const android = match.platform !== 'ios' && match.kind !== 'simulator';
  if (!ios && !android) return false;
  const version = match.os ?? match.osVersion;
  if (version !== undefined) {
    if (typeof version !== 'string') return false;
    const exact = /^(?:0|[1-9]\d?)(?:\.(?:0|[1-9]\d?)){0,2}$/.test(version);
    if (!exact && !(android && /^api[1-9]\d{0,2}$/i.test(version))) return false;
  }
  if (typeof match.image !== 'string') return version !== undefined;
  return (ios && /^com\.apple\.CoreSimulator\.SimRuntime\.iOS-(?:0|[1-9]\d?)(?:-(?:0|[1-9]\d?)){1,2}$/.test(match.image))
    || (android && /^android-[1-9]\d{0,2}\.[a-z_]+\.[\w-]+$/.test(match.image));
}

/** The fields of a request that say which device, checked and copied. */
function chosen(selection: Selection): object {
  const { sessionId, revision, candidates, match } = selection;
  check([sessionId ?? revision, candidates, match].filter(one => one !== undefined).length === 1);
  if (candidates !== undefined) {
    check(Array.isArray(candidates) && candidates.length >= 1 && candidates.length <= 15
      && candidates.every(one => object(one) && pinned(one as unknown as Record<string, unknown>))
      && new Set(candidates.map(one => one.sessionId)).size === candidates.length);
    return { candidates: candidates.map(one => ({ sessionId: one.sessionId, revision: one.revision })) };
  }
  if (match !== undefined) {
    check(object(match));
    const wanted: Record<string, string | boolean> = {};
    for (const [key, value] of Object.entries(match)) {
      if (value === undefined) continue;
      if (key === 'create' || key === 'allowDownload') {
        check(typeof value === 'boolean');
        if (value) wanted[key] = true;
        continue;
      }
      check(MATCH.includes(key) && typeof value === 'string' && value.length > 0 && value.length <= 512);
      wanted[key] = value;
    }
    check(wanted.osVersion === undefined || (wanted.minOs === undefined && wanted.maxOs === undefined));
    check(wanted.device === undefined || wanted.model === undefined);
    check(wanted.os === undefined || [wanted.osVersion, wanted.minOs, wanted.maxOs].every(one => one === undefined));
    check(!wanted.create || (wanted.baseline === undefined && wanted.kind !== 'device'));
    check(!wanted.allowDownload || (wanted.create === true && namesSystem(wanted)));
    return { match: wanted };
  }
  check(validId(sessionId) && validId(revision));
  return { sessionId, revision };
}

const MATCH = ['platform', 'kind', 'device', 'os', 'model', 'osVersion', 'minOs', 'maxOs', 'capabilities', 'form', 'require', 'image', 'baseline', 'pool'];

function tier(value: unknown): boolean {
  if (!object(value) || !['stock', 'lean', 'slim'].includes(value.name as string)) return false;
  if (value.keep !== undefined && value.except !== undefined) return false;
  return [value.keep, value.except].every(list => list === undefined
    || (names(list) && new Set(list).size === list.length && (value.name !== 'stock' || list.length === 0)));
}

function metro(value: unknown): value is Metro {
  return object(value) && value.devicePort === 8081 && names(value.prerequisites) && typeof value.next === 'string'
    && (value.mechanism === null ? value.preparation === 'unavailable'
      : value.mechanism === 'reverse' && (value.preparation === 'unprepared'
        || value.preparation === 'check_client' || value.preparation === 'ended'));
}

function device(value: unknown): value is Device {
  return object(value) && pinned(value) && typeof value.host === 'string' && typeof value.name === 'string'
    && typeof value.platform === 'string' && typeof value.busy === 'boolean'
    && (value.agentDraining === undefined || typeof value.agentDraining === 'boolean')
    && (value.agentHeld === undefined || typeof value.agentHeld === 'boolean')
    && (value.workerImage === undefined || typeof value.workerImage === 'string')
    && (value.metro === undefined || metro(value.metro))
    && (value.traits === undefined || object(value.traits))
    && (value.declared === undefined || (object(value.declared)
      && Object.values(value.declared).every(item => typeof item === 'string')
      && (value.declared.device_location === undefined || value.declared.device_location === 'eu' || value.declared.device_location === 'us')))
    && (value.conflicts === undefined || names(value.conflicts));
}

function readiness(value: unknown): value is Readiness {
  return value === 'ready' || value === 'busy' || value === 'unknown' || value === 'incompatible';
}

export function names(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(item => typeof item === 'string');
}

function blocker(value: unknown): value is Blocker {
  return object(value) && typeof value.code === 'string' && typeof value.message === 'string' && typeof value.retryable === 'boolean';
}

function assessment(value: unknown): value is Assessment {
  return object(value) && device(value) && readiness(value.status) && typeof value.reason === 'string'
    && (value.blockers === undefined || (Array.isArray(value.blockers) && value.blockers.every(blocker)))
    && names(value.missing) && names(value.unknown) && object(value.requirements)
    && Object.entries(value.requirements).every(([key, e]) => object(e)
      && (e.actual === null || typeof e.actual === 'string' || (key === 'tag' && names(e.actual)))
      && (e.stale === undefined || typeof e.stale === 'boolean')
      && (e.supported === undefined || typeof e.supported === 'boolean')
      && (e.lastKnown === undefined || typeof e.lastKnown === 'string' || names(e.lastKnown))
      && (e.source === 'operator' || e.source === 'connector' || e.source === 'unknown'));
}

export function count(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}

function stats(value: unknown): value is BookingStats {
  if (!object(value) || !pinned(value) || !count(value.attempts)) return false;
  if (value.grantPercent !== null && (!count(value.grantPercent) || value.grantPercent > 100)) return false;
  for (const counts of [value.statuses, value.grants]) {
    if (!object(counts) || !Object.values(counts).every(count)) return false;
  }
  const timings = [value.queueMs, value.attachMs, value.readyMs, value.firstReplyMs, value.bootReplyMs];
  if (value.firstFrameMs !== undefined) timings.push(value.firstFrameMs);
  if (value.grantedMs !== undefined) timings.push(value.grantedMs);
  if (value.totalGrantedMs !== undefined && value.totalGrantedMs !== null && !count(value.totalGrantedMs)) return false;
  return timings
    .every(row => object(row) && count(row.samples) &&
      [row.last, row.p50, row.p90].every(n => n === null || count(n)));
}

export function check(ok: boolean): asserts ok {
  if (!ok) throw new TypeError('Check the Fleet origin, token and request parameters.');
}

/** The longest a hub may allow a booking (its `lease-max` goes up to 12 hours); the hub decides. */
const LONGEST_LEASE = 43200;

function duration(value: number): number {
  check(Number.isInteger(value) && value >= 1 && value <= LONGEST_LEASE);
  return value;
}

/** How often in a row `follow` tries again without hearing an event: about two minutes. */
const MOST_FAILURES = 12;

type Query = DeviceFilter & Partial<Pin> & { require?: string };

function query(input: Query, explain: boolean): string {
  const keys = ['platform', 'kind', 'model', 'minOs', 'maxOs', 'capabilities', 'tag', 'pool', 'serviceTier'];
  if (explain) keys.push('require', 'sessionId', 'revision');
  check(input.revision === undefined || !!input.sessionId);
  const params = new URLSearchParams();
  for (const [key, value] of Object.entries(input)) {
    check(keys.includes(key) && typeof value === 'string' && value.length > 0 && value.length <= 512);
    if (key === 'revision' || key === 'sessionId') check(validId(value));
    params.set(key, value);
  }
  return params.size ? '?' + params : '';
}

/** Headers an access proxy in front of the hub asks programs to send, such as a service token. */
export interface ClientOptions {
  headers?: Record<string, string>;
}

const SIGN_IN = 'An access proxy in front of the hub asks for a sign-in. Pass the service headers it takes in the headers option of fleetClient.';
const RESERVED = /^(authorization|cookie|host|origin|connection|upgrade|transfer-encoding|te|trailer|keep-alive|forwarded|x-real-ip|via|proxy-authorization|content-.*|sec-.*|x-forwarded-.*|x-tether-.*|tether-.*|proxy-.*)$/;

/** Checks the access proxy's headers and lowercases their names. An error names no value. */
export function serviceHeaders(input: Record<string, string> | undefined): Record<string, string> {
  // No prototype: a header named __proto__ or constructor is just a name.
  const headers: Record<string, string> = Object.create(null);
  if (input === undefined) return headers;
  check(object(input) && Object.keys(input).length <= 8);
  for (const [name, value] of Object.entries(input)) {
    const lower = name.toLowerCase();
    check(/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(lower) && !RESERVED.test(lower) && !Object.hasOwn(headers, lower));
    check(typeof value === 'string' && /^[\x20-\x7e]{1,4096}$/.test(value));
    headers[lower] = value;
  }
  return headers;
}

/** The port of `url`, with its scheme's default filled in. */
function portOf(url: URL): string {
  return url.port || (url.protocol === 'https:' ? '443' : url.protocol === 'http:' ? '80' : '');
}

/**
 * Whether an answer came from an access proxy asking for a sign-in rather than from the hub. The
 * hub's API never redirects, so a redirect to another host, or to another path on the hub's own
 * host, is a sign-in. A page of HTML is one only with a status a sign-in page uses: a proxy's own
 * error page (404, 413, 502, 503, 504) stays the error it is.
 */
function asksForSignIn(response: Response, asked: URL): boolean {
  if (response.headers.has('x-tether-hub')) return false;
  if (response.status >= 300 && response.status < 400) {
    const location = response.headers.get('location');
    if (!location) return false;
    let target: URL;
    try { target = new URL(location, asked); } catch { return true; }
    // Another host is a sign-in; another port of the hub's host is another origin, not one;
    // on the hub's own host and port, only a different path is. A port is compared with the
    // scheme's default filled in, so http://host and https://host are different ports.
    if (target.hostname !== asked.hostname) return true;
    if (portOf(target) !== portOf(asked)) return false;
    return target.pathname !== asked.pathname;
  }
  const signInStatus = (response.status >= 200 && response.status < 300) ||
    [401, 403, 407].includes(response.status);
  return signInStatus && /^text\/html/i.test(response.headers.get('content-type') ?? '');
}

/** Throws unless the hub itself answered and did what it was asked. */
async function accepted(response: Response, asked: URL): Promise<ReadableStream<Uint8Array>> {
  if (asksForSignIn(response, asked)) {
    await response.body?.cancel();
    throw new FleetError(response.status, SIGN_IN);
  }
  if (!response.ok || !response.body) {
    const reason = response.ok ? undefined : await refusal(response);
    if (!reason) await response.body?.cancel().catch(() => undefined);
    throw new FleetError(response.status, undefined, reason?.sentence, reason);
  }
  return response.body;
}

/** The hub writes at least every 15 seconds; a stream silent for this long is a lost connection. */
const SILENCE = 45_000;
/** An event is a few hundred bytes. */
const LONGEST_EVENT = 64 * 1024;

/** The blocks of one event stream. Ends when the connection does, however that came. */
async function* blocks(body: ReadableStream<Uint8Array>): AsyncGenerator<string, void> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  try {
    for (;;) {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const silent = new Promise<{ done: true; value: undefined }>(resolve => {
        timer = setTimeout(() => resolve({ done: true, value: undefined }), SILENCE);
      });
      const part = await Promise.race([reader.read(), silent])
        .catch(() => ({ done: true as const, value: undefined })).finally(() => clearTimeout(timer));
      if (part.done || !part.value) return;
      text += decoder.decode(part.value, { stream: true });
      for (let end = text.indexOf('\n\n'); end >= 0; end = text.indexOf('\n\n')) {
        const block = text.slice(0, end);
        text = text.slice(end + 2);
        yield block;
      }
      if (text.length > LONGEST_EVENT) throw new FleetError();
    }
  } finally {
    await reader.cancel().catch(() => undefined);
  }
}

/** The fields of one block of an event stream; none for a comment that only keeps the line open. */
export function fields(block: string): Record<string, string> {
  const found: Record<string, string> = {};
  for (const line of block.split('\n')) {
    const at = line.indexOf(':');
    if (at > 0) found[line.slice(0, at)] = line.slice(at + 1).replace(/^ /, '');
  }
  return found;
}

/** What happened to a booking, from one block of its stream. */
function event(block: string): Heard<BookingEvent> | undefined {
  const found = fields(block);
  if (Object.keys(found).length === 0) return undefined;
  let data: unknown;
  try { data = JSON.parse(found.data ?? ''); } catch { throw new FleetError(); }
  if (!object(data) || !/^\d{1,15}$/.test(found.id ?? '') || !/^[a-z_]{1,48}$/.test(found.event ?? '')) throw new FleetError();
  return { last: found.id, item: { id: Number(found.id), event: found.event, data } };
}

/** What one block of a stream says: where to go on after it, and what happened, if anything. */
export interface Heard<T> {
  last: string;
  item?: T;
}

/** The most a reply may be; one run with all its steps is larger than a list. */
const LARGEST_REPLY = 2 * 1024 * 1024;
export const LARGEST_RUN = 16 * 1024 * 1024;

async function read(response: Response, asked: URL, most = LARGEST_REPLY) {
  const body = await accepted(response, asked);
  const reader = body.getReader();
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let bytes = 0;
  let text = '';
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      bytes += value.byteLength;
      if (bytes > most) throw new FleetError();
      text += decoder.decode(value, { stream: true });
    }
    const data: unknown = JSON.parse(text + decoder.decode());
    if (!object(data)) throw new FleetError();
    return data;
  } finally {
    await reader.cancel();
  }
}

/** One hub and one token: what the clients here ask with. */
export function hubLink(origin: string, token: string, options: ClientOptions = {}) {
  let url: URL;
  try { url = new URL(origin); } catch { throw new TypeError('Check the Fleet origin.'); }
  check((origin === url.origin || origin === url.origin + '/') && (url.protocol === 'https:' ||
    (url.protocol === 'http:' && ['127.0.0.1', '[::1]', 'localhost'].includes(url.hostname))));
  check(typeof token === 'string' && /^[A-Za-z0-9_-]+$/.test(token));
  // Sent only to this origin, with every request; the redirect is never followed.
  const extra = serviceHeaders(options.headers);

  function request(asked: URL, signal: AbortSignal, body?: object, more: Record<string, string> = {}) {
    return fetch(asked, {
      method: body ? 'POST' : 'GET',
      headers: { ...extra, 'x-tether-client': CLIENT, authorization: 'Bearer ' + token, 'content-type': 'application/json', ...more },
      credentials: 'omit', cache: 'no-store', redirect: 'manual', signal,
      body: body ? JSON.stringify(body) : undefined,
    });
  }

  // A path that starts with `/` is taken as it is; another one is under `/api/v1/`.
  async function send(path: string, body?: object, signal?: AbortSignal, limit = 30_000, most?: number) {
    try {
      const timeout = AbortSignal.timeout(limit);
      const asked = new URL(url.origin + (path.startsWith('/') ? path : '/api/v1/' + path));
      const response = await request(asked, signal ? AbortSignal.any([timeout, signal]) : timeout, body);
      return await read(response, asked, most);
    } catch (error) {
      if (error instanceof FleetError) throw error;
      throw new FleetError();
    }
  }

  /** Resolves after `ms`, or rejects as soon as `stop` aborts. */
  function pause(ms: number, stop?: AbortSignal): Promise<void> {
    return new Promise((resolve, reject) => {
      if (stop?.aborted) return reject(new FleetError());
      const cancel = () => { clearTimeout(timer); reject(new FleetError()); };
      const timer = setTimeout(() => {
        stop?.removeEventListener('abort', cancel);
        resolve();
      }, ms);
      stop?.addEventListener('abort', cancel, { once: true });
    });
  }

  /**
   * What a stream of events says, as `hear` reads its blocks. A lost connection is made again and
   * goes on behind the last block; `after` begins there. It ends when the hub says that nothing
   * more comes.
   */
  async function* listen<T>(path: string, after: string | undefined, hear: (block: string) => Heard<T> | undefined,
    signal?: AbortSignal): AsyncGenerator<T, void> {
    const asked = new URL(url.origin + path);
    let last = after;
    let connected = false;
    let failures = 0;
    for (;;) {
      if (signal?.aborted) throw new FleetError();
      const link = new AbortController();
      const cut = () => link.abort();
      signal?.addEventListener('abort', cut, { once: true });
      // Only the answer has a time limit; the events after it may take hours.
      const timer = setTimeout(cut, 30_000);
      try {
        const response = await request(asked, link.signal, undefined,
          { accept: 'text/event-stream', ...(last !== undefined ? { 'last-event-id': last } : {}) });
        clearTimeout(timer);
        if (response.status === 204) return;
        const body = await accepted(response, asked);
        if (!/^text\/event-stream/i.test(response.headers.get('content-type') ?? '')) {
          await body.cancel();
          throw new FleetError(response.status);
        }
        connected = true;
        const since = Date.now();
        for await (const block of blocks(body)) {
          const heard = hear(block);
          if (!heard) continue;
          failures = 0;
          last = heard.last;
          if (heard.item !== undefined) yield heard.item;
        }
        // The hub closes after the last event and answers 204 to the next request. A proxy may
        // close a quiet stream that worked.
        if (Date.now() - since > 10_000) failures = 0;
      } catch (error) {
        const known = error instanceof FleetError ? error : new FleetError();
        const later = known !== error || known.status === 429 || (known.status ?? 0) >= 500;
        if (signal?.aborted || !connected || !later || failures >= MOST_FAILURES) throw known;
      } finally {
        clearTimeout(timer);
        signal?.removeEventListener('abort', cut);
        link.abort();
      }
      failures++;
      if (failures > MOST_FAILURES) throw new FleetError();
      await pause(Math.min(250 * 2 ** failures, 15_000), signal);
    }
  }

  return { send, pause, listen };
}

export function fleetClient(origin: string, token: string, options: ClientOptions = {}) {
  const { send, pause, listen } = hubLink(origin, token, options);

  function checkId(id: string) {
    check(typeof id === 'string' && /^\d{10}-[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(id));
  }

  async function booking(id: string, suffix: '' | '/cancel' | '/renew' | '/handover/revoke', body?: object, signal?: AbortSignal): Promise<Receipt> {
    checkId(id);
    // A new booking can wait up to 90 seconds more for the hub's admission program.
    const data = await send('bookings/' + id + suffix, body, signal, body && !suffix ? 120_000 : undefined);
    return parseReceipt(id, data);
  }

  function parseReceipt(id: string, data: Record<string, unknown>): Receipt {
    const states: Receipt['status'][] = ['pending', 'preparing', 'reserved', 'attaching', 'attached', 'cancelling', 'cancelled',
      'expired', 'busy', 'revoked', 'ended', 'unconfirmed', 'unavailable'];
    if (data.status === 'interrupted') return { requestId: id, status: 'interrupted' };
    // Only a hub that chooses devices leaves the device out, and then it says what it answers with.
    const choosing = data.kind === 'booking' && data.sessionId == null && data.revision == null;
    if (!states.some(s => s === data.status) || !(pinned(data) || choosing)) throw new FleetError();
    if (data.preloadBuildId !== undefined && (!count(data.preloadBuildId) || data.preloadBuildId === 0)) throw new FleetError();
    if (object(data.device) && data.device.metro !== undefined && !metro(data.device.metro)) throw new FleetError();
    if (data.grant != null && data.grant !== 'ready' && data.grant !== 'waiting' && data.grant !== 'refused') throw new FleetError();
    for (const key of ['leaseSeconds', 'maxLeaseSeconds', 'attachBy', 'expiresAt', 'queuePosition', 'waitSeconds', 'queueMs', 'attachMs', 'readyMs', 'firstReplyMs', 'bootReplyMs', 'firstFrameMs', 'grantedMs']) {
      const value = data[key];
      if (value != null && (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0)) throw new FleetError();
    }
    const receipt: Receipt = { ...data, requestId: id, status: data.status as Receipt['status'] };
    if (choosing) {
      delete receipt.sessionId;
      delete receipt.revision;
    }
    return receipt;
  }

  async function* updates(id: string, session: string | undefined, revision: string | undefined, signal?: AbortSignal): AsyncGenerator<Receipt, void> {
    // No hub queues for longer than an hour, or makes a device for longer than 13 minutes. Bound
    // the observer independently in case a stale or incompatible server stays pending. Only a
    // booking that waits until its turn has no end of its own.
    const limit = new AbortController();
    const timer = setTimeout(() => limit.abort(), 4_400_000);
    // Node's timer would keep a finished process alive. A page's is a plain number.
    (timer as { unref?: () => void }).unref?.();
    const stop = signal ? AbortSignal.any([signal, limit.signal]) : limit.signal;
    for (;;) {
      if (stop.aborted) throw new FleetError();
      const result = await booking(id, '', undefined, stop);
      if (result.untilMyTurn === true) clearTimeout(timer);
      if (session !== undefined && result.status !== 'interrupted'
        && (result.sessionId !== session || result.revision !== revision)) throw new FleetError();
      const pending = result.status === 'pending' || result.status === 'preparing';
      yield result;
      if (!pending) return;
      await pause(1000, stop);
    }
  }

  return {
    async devices(filters: DeviceFilter = {}, signal?: AbortSignal): Promise<Device[]> {
      const { items } = await send('devices' + query(filters, false), undefined, signal);
      if (!Array.isArray(items) || !items.every(device)) throw new FleetError();
      return items;
    },
    async explain(filters: Query = {}, signal?: AbortSignal): Promise<Explanation> {
      const report = await send('devices/explain' + query(filters, true), undefined, signal);
      const { status, advice, items } = report;
      if (!readiness(status) || typeof advice !== 'string' || !Array.isArray(items) || !items.every(assessment)) throw new FleetError();
      if (report.hosts !== undefined && !Array.isArray(report.hosts)) throw new FleetError();
      if (report.available !== undefined && !Array.isArray(report.available)) throw new FleetError();
      if (report.slots !== undefined && !object(report.slots)) throw new FleetError();
      return { ...(report as unknown as Explanation), status, advice, items };
    },
    /** The caller's own token. A hub before it could say so answers 404. */
    async tokenStatus(signal?: AbortSignal): Promise<TokenStatus> {
      const report = await send('token', undefined, signal);
      if (typeof report.kind !== 'string' || typeof report.scope !== 'string' || !object(report.hub)) throw new FleetError();
      return report as unknown as TokenStatus;
    },
    /** Counts of the Macs and devices the token may use, without listing them. */
    async fleetStatus(signal?: AbortSignal): Promise<FleetStatus> {
      const report = await send('status', undefined, signal);
      if (!object(report.hosts) || !object(report.devices) || !object(report.slots)) throw new FleetError();
      return report as unknown as FleetStatus;
    },
    async create(id: string, selection: Selection, signal?: AbortSignal) {
      const { sessionId, revision, require, preloadBuildId, leaseSeconds, maxLeaseSeconds, waitSeconds, untilMyTurn, follows, runId, metadata, serviceTier, label, meta } = selection;
      if (runId !== undefined) checkId(runId);
      check(require === undefined || (typeof require === 'string' && require.length > 0 && require.length <= 512));
      const which = chosen(selection);
      check(preloadBuildId === undefined || (sessionId !== undefined && count(preloadBuildId) && preloadBuildId > 0));
      check(serviceTier === undefined || tier(serviceTier));
      check(label === undefined || (typeof label === 'string' && label.trim() === label
        && !/\p{Cc}/u.test(label) && label.length > 0 && Array.from(label).length <= 80));
      check(leaseSeconds === undefined || duration(leaseSeconds) > 0);
      check(maxLeaseSeconds === undefined || duration(maxLeaseSeconds) >= (leaseSeconds ?? 1));
      check(waitSeconds === undefined || (Number.isInteger(waitSeconds) && waitSeconds >= 0 && waitSeconds <= 3600));
      check(untilMyTurn === undefined || untilMyTurn === false
        || (untilMyTurn === true && selection.match !== undefined && waitSeconds === undefined));
      if (follows !== undefined) {
        check(untilMyTurn === true);
        checkId(follows);
      }
      check(metadata === undefined || pairs(metadata));
      check(meta === undefined || shortPairs(meta));
      const result = await booking(id, '', { ...which, require, preloadBuildId, leaseSeconds, maxLeaseSeconds, waitSeconds, untilMyTurn: untilMyTurn || undefined, follows, runId, metadata, serviceTier, label, meta }, signal);
      if (result.status !== 'interrupted' && result.preloadBuildId !== preloadBuildId) throw new FleetError();
      if (sessionId !== undefined && result.status !== 'interrupted' && (result.sessionId !== sessionId || result.revision !== revision)) throw new FleetError();
      return result;
    },
    status: (id: string, signal?: AbortSignal) => booking(id, '', undefined, signal),
    async waitForBooking(id: string, seconds: number, signal?: AbortSignal) {
      checkId(id);
      check(Number.isInteger(seconds) && seconds >= 1 && seconds <= 5);
      return parseReceipt(id, await send('bookings/' + id + '?wait=' + seconds, undefined, signal));
    },
    /** With a pin, a receipt that names another device is an error. Leave it out when the hub chooses. */
    reservationUpdates(id: string, pin?: Pin, signal?: AbortSignal) {
      checkId(id);
      check(pin === undefined || (validId(pin.sessionId) && validId(pin.revision)));
      return updates(id, pin?.sessionId, pin?.revision, signal);
    },
    /**
     * What happens to a booking, as it happens, until it is over. A lost connection is made again
     * and goes on after the last event; `after` does the same for a process that starts anew.
     * Following a booking does not keep it. Needs a hub with the feature `booking-events`.
     */
    follow(id: string, after = 0, signal?: AbortSignal) {
      checkId(id);
      check(count(after));
      return listen('/api/v1/bookings/' + id + '/events', after > 0 ? String(after) : undefined, event, signal);
    },
    /**
     * A secret with which somebody else attaches this booking, once: it works in place of the token
     * in `fleetClient` and `attach`, for this booking only. The hub shows it only now, and asking
     * again replaces it. Needs a hub with the feature `booking-handover`.
     */
    async handover(id: string, allow: HandoverRight[] = [], signal?: AbortSignal) {
      checkId(id);
      check(names(allow) && allow.every(one => ['files', 'ports', 'adb', 'commands', 'screen', 'egress'].includes(one)) && new Set(allow).size === allow.length);
      const { secret } = await send('bookings/' + id + '/handover', { allow }, signal);
      if (typeof secret !== 'string' || !/^thub_hold_[A-Za-z0-9_-]{16,128}$/.test(secret)) throw new FleetError();
      return { secret, allow: [...allow] };
    },
    /** Ends a handover. If the other side holds the device already, the booking ends too. */
    revokeHandover: (id: string, signal?: AbortSignal) => booking(id, '/handover/revoke', {}, signal),
    cancel: (id: string, signal?: AbortSignal) => booking(id, '/cancel', {}, signal),
    async listBookings(runId?: string, signal?: AbortSignal) {
      if (runId !== undefined) checkId(runId);
      const { items } = await send('bookings/active' + (runId ? '?runId=' + runId : ''), undefined, signal);
      if (!Array.isArray(items)) throw new FleetError();
      return items.map(item => {
        if (!object(item) || typeof item.requestId !== 'string' ||
            (item.runId !== null && typeof item.runId !== 'string') ||
            (runId !== undefined && item.runId !== runId)) throw new FleetError();
        try {
          checkId(item.requestId);
          if (item.runId !== null) checkId(item.runId);
        } catch { throw new FleetError(); }
        const receipt = parseReceipt(item.requestId, item);
        if (!['pending', 'preparing', 'reserved', 'attaching', 'attached', 'cancelling'].includes(receipt.status)) throw new FleetError();
        return { ...receipt, runId: item.runId };
      });
    },
    /** Devices this token holds without a booking. A hub from before does not list them. */
    async directHolds(signal?: AbortSignal): Promise<DirectHold[]> {
      const { direct = [] } = await send('bookings/active', undefined, signal);
      if (!Array.isArray(direct) || !direct.every(one => object(one) && validId(one.sessionId) && object(one.device))) throw new FleetError();
      return direct;
    },
    async bookingStats(signal?: AbortSignal) {
      const { items, windowSeconds, minimumSamples } = await send('bookings/stats', undefined, signal);
      if (!Array.isArray(items) || !items.every(stats) || !count(windowSeconds) || !count(minimumSamples)) throw new FleetError();
      return { items, windowSeconds, minimumSamples };
    },
    async closeRun(runId: string, signal?: AbortSignal) {
      checkId(runId);
      const data = await send('bookings/' + runId + '/close-run', {}, signal);
      const matched = data.matched;
      if (data.status !== 'closed' || typeof matched !== 'number' || !Number.isSafeInteger(matched) || matched < 0) throw new FleetError();
      return { runId, status: 'closed' as const, matched };
    },
    /** Pin every call to the address supplied by the Mac. Never retry a lost request implicitly. */
    buildProject(project: string) {
      check(typeof project === 'string' && /^[A-Za-z0-9][A-Za-z0-9._-]{0,47}@[A-Za-z0-9_-]{22}$/.test(project));
      const job = async (action: 'request' | 'status' | 'cancel', id: string, commit?: string,
        signal?: AbortSignal): Promise<BuildRequest> => {
        check(typeof id === 'string' && /^[0-9a-f]{32}$/.test(id));
        if (action === 'request') check(buildCommit(commit));
        const { job } = await send('builders', { action, id, project, commit }, signal);
        if (!buildRequest(job) || job.id !== id || job.project !== project
          || (commit !== undefined && job.commit !== commit)
          || (action === 'cancel' && (job.state !== 'failed' || job.reason !== 'cancelled'))) throw new FleetError();
        return job;
      };
      return {
        async check(commit?: string, signal?: AbortSignal): Promise<BuildAccess> {
          if (commit !== undefined) check(buildCommit(commit));
          const result = await send('builders', { action: 'check', project, commit }, signal);
          const { agentId, availability } = result;
          if (result.project !== project || typeof agentId !== 'string' || !/^[A-Za-z0-9_-]{22}$/.test(agentId)
            || (availability !== 'ready' && availability !== 'notSeen' && availability !== 'busy'
              && availability !== 'otherRevision')) throw new FleetError();
          return { project, agentId, availability };
        },
        request: (id: string, commit: string, signal?: AbortSignal) => job('request', id, commit, signal),
        status: (id: string, signal?: AbortSignal) => job('status', id, undefined, signal),
        cancel: (id: string, signal?: AbortSignal) => job('cancel', id, undefined, signal),
      };
    },
    /** A page of the builds in the library, newest first unless sorted. */
    async builds(filters: BuildQuery = {}, signal?: AbortSignal): Promise<{ items: Build[]; total: number }> {
      const keys = ['limit', 'page', 'app_id', 'q', 'platform', 'target', 'status', 'sort', 'dir'];
      const { items, total } = await send('builds' + listQuery(filters, keys), undefined, signal);
      if (!Array.isArray(items) || !items.every(build) || !count(total)) throw new FleetError();
      return { items, total };
    },
    async build(id: number, signal?: AbortSignal): Promise<Build> {
      check(count(id));
      const found = await send('builds/' + id, undefined, signal);
      if (!build(found) || found.id !== id) throw new FleetError();
      return found;
    },
    /** A page of test runs, newest first, without their flows. */
    async runs(filters: RunQuery = {}, signal?: AbortSignal): Promise<{ items: Run[]; nextCursor: number | null; prevCursor: number | null }> {
      const keys = ['limit', 'before', 'after', 'ci', 'build', 'status', 'flow', 'failureKind', 'flowFailureKind', 'flaky', 'hasSelectorPatch', 'context'];
      const { items, nextCursor, prevCursor } = await send('runs' + listQuery(filters, keys), undefined, signal);
      if (!Array.isArray(items) || !items.every(run)) throw new FleetError();
      if ((nextCursor !== null && !count(nextCursor)) || (prevCursor !== null && !count(prevCursor))) throw new FleetError();
      return { items, nextCursor, prevCursor };
    },
    /** One run with its flows and their steps. */
    async run(id: string, signal?: AbortSignal): Promise<Run> {
      check(typeof id === 'string' && /^[A-Za-z0-9_-]{1,64}$/.test(id));
      const found = await send('runs/' + id, undefined, signal, 30_000, LARGEST_RUN);
      if (!run(found) || found.id !== id) throw new FleetError();
      return found;
    },
    /**
     * The hub's operational history, oldest first. It takes an operations token or an
     * administrator token; a device token is refused.
     */
    async history(filters: HistoryQuery = {}, signal?: AbortSignal): Promise<{ entries: HistoryEvent[]; cursor: string; truncated: boolean; more: boolean }> {
      const asked = '/api/operations/events' + listQuery(filters, ['lines', 'since', 'after', 'event', 'host']);
      const { entries, cursor, truncated, more } = await send(asked, undefined, signal);
      if (!Array.isArray(entries) || !entries.every(one => object(one) && count(one.sequence) && typeof one.event === 'string')
        || typeof cursor !== 'string' || typeof truncated !== 'boolean' || typeof more !== 'boolean') throw new FleetError();
      return { entries: entries as unknown as HistoryEvent[], cursor, truncated, more };
    },
    async renew(id: string, leaseSeconds: number, signal?: AbortSignal) {
      return booking(id, '/renew', { leaseSeconds: duration(leaseSeconds) }, signal);
    },
  };
}
