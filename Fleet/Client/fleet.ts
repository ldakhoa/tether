// A dependency-free client for Fleet's bearer API. No browser cookies, saved
// profile or implicit retries. The caller keeps the ID across interruptions.
export interface DeviceFilter {
  platform?: 'ios' | 'android';
  kind?: 'simulator' | 'emulator';
  model?: string;
  minOs?: string;
  maxOs?: string;
  capabilities?: string;
}

export interface Pin {
  sessionId: string;
  revision: string;
}

export interface Device extends Pin {
  host: string;
  name: string;
  platform: string;
  busy: boolean;
  agentDraining?: boolean;
  agentHeld?: boolean;
  workerImage?: string;
  /** What the Mac measured of the device. A trait it did not measure is left out. */
  traits?: Traits;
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
  requirements: Record<string, { actual: string | null; source: 'connector' | 'operator' | 'unknown'; declared?: string; conflict?: boolean }>;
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
}

/** The caller's own token, and the hub's version and features. */
export interface TokenStatus {
  kind: 'device' | 'library';
  scope: string;
  label: string;
  expiresAt: number | null;
  /** null when the hub does not divide its Macs into pools. */
  pools: { host: string; mode: string; maxLeaseSeconds: number | null }[] | null;
  limits: Record<string, number | null>;
  hub: { version: string; features: string[] };
}

/** How many Macs and devices the token may use. */
export interface FleetStatus {
  hosts: { online: number; paused: number; offline: number };
  devices: { total: number; free: number; busy: number; unknown: number };
  slots: NonNullable<Explanation['slots']>;
}

export interface Selection extends Pin {
  runId?: string;
  /** Left out, the hub's own default length applies; a hub without one refuses the booking. */
  leaseSeconds?: number;
  maxLeaseSeconds?: number;
  /**
   * How long to queue for a busy device, 0 to 3600 as the hub allows. Left out, the hub's
   * `queue-wait`, which is none unless its operator set one.
   */
  waitSeconds?: number;
  /**
   * For the hub's admission program: at most 16 pairs, with keys from a-z, 0-9, _, . and - and
   * values of at most 256 characters. The receipt says whether the hub used them.
   */
  metadata?: Record<string, string>;
}

export interface Receipt {
  /** Only from create, when metadata was sent: 'ignored' by a hub without an admission program. */
  metadata?: 'used' | 'ignored';
  requestId: string;
  status: 'pending' | 'reserved' | 'attaching' | 'attached' | 'cancelling' | 'cancelled'
    | 'expired' | 'busy' | 'revoked' | 'ended' | 'unconfirmed' | 'unavailable' | 'interrupted';
  sessionId?: string;
  revision?: string;
  maxLeaseSeconds?: number;
  leaseSeconds?: number | null;
  expiresAt?: number | null;
  attachBy?: number | null;
  queuePosition?: number | null;
  /** Only when the booking named no wait and the hub's `queue-wait` gave it one. */
  waitSeconds?: number;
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
  /** Whether the Mac let the device go after the booking ended. */
  release?: { state: 'pending' | 'done' | 'unconfirmed'; at: number } | null;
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
  }
}

interface Reason {
  sentence?: string;
  code?: string;
  retryable?: boolean;
  retryAfterSeconds?: number;
  requiredVersion?: string;
}

/** Sent as `x-tether-client`, so that a hub can say when this client is too old for it. The version
 *  is Tether's own; a test compares them. */
export const CLIENT = 'fleet-node/0.7.0';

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
      for (let bytes = 0; bytes < 16384;) {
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

function pairs(value: unknown): boolean {
  return object(value) && Object.keys(value).length <= 16 && Object.entries(value).every(([key, text]) =>
    /^[a-z0-9_.-]{1,64}$/.test(key) && typeof text === 'string' && Array.from(text).length <= 256);
}

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function validId(value: unknown): value is string {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{43}$/.test(value);
}

function pinned(value: Record<string, unknown>): boolean {
  return validId(value.sessionId) && validId(value.revision);
}

function device(value: unknown): value is Device {
  return object(value) && pinned(value) && typeof value.host === 'string' && typeof value.name === 'string'
    && typeof value.platform === 'string' && typeof value.busy === 'boolean'
    && (value.agentDraining === undefined || typeof value.agentDraining === 'boolean')
    && (value.agentHeld === undefined || typeof value.agentHeld === 'boolean')
    && (value.workerImage === undefined || typeof value.workerImage === 'string')
    && (value.traits === undefined || object(value.traits))
    && (value.conflicts === undefined || names(value.conflicts));
}

function readiness(value: unknown): value is Readiness {
  return value === 'ready' || value === 'busy' || value === 'unknown' || value === 'incompatible';
}

function names(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(item => typeof item === 'string');
}

function blocker(value: unknown): value is Blocker {
  return object(value) && typeof value.code === 'string' && typeof value.message === 'string' && typeof value.retryable === 'boolean';
}

function assessment(value: unknown): value is Assessment {
  return object(value) && device(value) && readiness(value.status) && typeof value.reason === 'string'
    && (value.blockers === undefined || (Array.isArray(value.blockers) && value.blockers.every(blocker)))
    && names(value.missing) && names(value.unknown) && object(value.requirements)
    && Object.values(value.requirements).every(e => object(e) && (e.actual === null || typeof e.actual === 'string')
      && (e.source === 'operator' || e.source === 'connector' || e.source === 'unknown'));
}

function count(value: unknown): value is number {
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

function check(ok: boolean): asserts ok {
  if (!ok) throw new TypeError('Check the Fleet origin, token and request parameters.');
}

/** The longest a hub may allow a booking (its `lease-max` goes up to 12 hours); the hub decides. */
const LONGEST_LEASE = 43200;

function duration(value: number): number {
  check(Number.isInteger(value) && value >= 1 && value <= LONGEST_LEASE);
  return value;
}

type Query = DeviceFilter & Partial<Pin> & { require?: string };

function query(input: Query, explain: boolean): string {
  const keys = ['platform', 'kind', 'model', 'minOs', 'maxOs', 'capabilities'];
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

async function read(response: Response, asked: URL) {
  if (asksForSignIn(response, asked)) {
    await response.body?.cancel();
    throw new FleetError(response.status, SIGN_IN);
  }
  if (!response.ok || !response.body) {
    const reason = response.ok ? undefined : await refusal(response);
    if (!reason) await response.body?.cancel().catch(() => undefined);
    throw new FleetError(response.status, undefined, reason?.sentence, reason);
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let bytes = 0;
  let text = '';
  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      bytes += value.byteLength;
      if (bytes > 2 * 1024 * 1024) throw new FleetError();
      text += decoder.decode(value, { stream: true });
    }
    const data: unknown = JSON.parse(text + decoder.decode());
    if (!object(data)) throw new FleetError();
    return data;
  } finally {
    await reader.cancel();
  }
}

export function fleetClient(origin: string, token: string, options: ClientOptions = {}) {
  let url: URL;
  try { url = new URL(origin); } catch { throw new TypeError('Check the Fleet origin.'); }
  check((origin === url.origin || origin === url.origin + '/') && (url.protocol === 'https:' ||
    (url.protocol === 'http:' && ['127.0.0.1', '[::1]', 'localhost'].includes(url.hostname))));
  check(typeof token === 'string' && /^[A-Za-z0-9_-]+$/.test(token));
  // Sent only to this origin, with every request; the redirect is never followed.
  const extra = serviceHeaders(options.headers);

  async function send(path: string, body?: object, signal?: AbortSignal, limit = 30_000) {
    try {
      const timeout = AbortSignal.timeout(limit);
      const asked = new URL(url.origin + '/api/v1/' + path);
      const response = await fetch(asked, {
        method: body ? 'POST' : 'GET',
        headers: { ...extra, 'x-tether-client': CLIENT, authorization: 'Bearer ' + token, 'content-type': 'application/json' },
        credentials: 'omit', cache: 'no-store', redirect: 'manual',
        signal: signal ? AbortSignal.any([timeout, signal]) : timeout,
        body: body ? JSON.stringify(body) : undefined,
      });
      return await read(response, asked);
    } catch (error) {
      if (error instanceof FleetError) throw error;
      throw new FleetError();
    }
  }

  function checkId(id: string) {
    check(typeof id === 'string' && /^\d{10}-[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(id));
  }

  async function booking(id: string, suffix: '' | '/cancel' | '/renew', body?: object, signal?: AbortSignal): Promise<Receipt> {
    checkId(id);
    // A new booking can wait up to 90 seconds more for the hub's admission program.
    const data = await send('bookings/' + id + suffix, body, signal, body && !suffix ? 120_000 : undefined);
    return parseReceipt(id, data);
  }

  function parseReceipt(id: string, data: Record<string, unknown>): Receipt {
    const states: Receipt['status'][] = ['pending', 'reserved', 'attaching', 'attached', 'cancelling', 'cancelled',
      'expired', 'busy', 'revoked', 'ended', 'unconfirmed', 'unavailable'];
    if (data.status === 'interrupted') return { requestId: id, status: 'interrupted' };
    if (!states.some(s => s === data.status) || !pinned(data)) throw new FleetError();
    if (data.grant != null && data.grant !== 'ready' && data.grant !== 'waiting' && data.grant !== 'refused') throw new FleetError();
    for (const key of ['leaseSeconds', 'maxLeaseSeconds', 'attachBy', 'expiresAt', 'queuePosition', 'waitSeconds', 'queueMs', 'attachMs', 'readyMs', 'firstReplyMs', 'bootReplyMs', 'firstFrameMs', 'grantedMs']) {
      const value = data[key];
      if (value != null && (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0)) throw new FleetError();
    }
    return { ...data, requestId: id, status: data.status as Receipt['status'] };
  }

  async function* updates(id: string, session: string, revision: string, signal?: AbortSignal): AsyncGenerator<Receipt, void> {
    // No hub queues for longer than an hour. Bound the observer independently
    // in case a stale or incompatible server stays pending.
    const limit = AbortSignal.timeout(3_610_000);
    const stop = signal ? AbortSignal.any([signal, limit]) : limit;
    for (;;) {
      if (stop.aborted) throw new FleetError();
      const result = await booking(id, '', undefined, stop);
      if (result.status !== 'interrupted' && (result.sessionId !== session || result.revision !== revision)) throw new FleetError();
      const pending = result.status === 'pending';
      yield result;
      if (!pending) return;
      await new Promise<void>((resolve, reject) => {
        if (stop.aborted) return reject(new FleetError());
        const cancel = () => { clearTimeout(timer); reject(new FleetError()); };
        const timer = setTimeout(() => {
          stop.removeEventListener('abort', cancel);
          resolve();
        }, 1000);
        stop.addEventListener('abort', cancel, { once: true });
      });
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
      const { sessionId, revision, leaseSeconds, maxLeaseSeconds, waitSeconds, runId, metadata } = selection;
      if (runId !== undefined) checkId(runId);
      check(validId(sessionId) && validId(revision));
      check(leaseSeconds === undefined || duration(leaseSeconds) > 0);
      check(maxLeaseSeconds === undefined || duration(maxLeaseSeconds) >= (leaseSeconds ?? 1));
      check(waitSeconds === undefined || (Number.isInteger(waitSeconds) && waitSeconds >= 0 && waitSeconds <= 3600));
      check(metadata === undefined || pairs(metadata));
      const result = await booking(id, '', { sessionId, revision, leaseSeconds, maxLeaseSeconds, waitSeconds, runId, metadata }, signal);
      if (result.status !== 'interrupted' && (result.sessionId !== sessionId || result.revision !== revision)) throw new FleetError();
      return result;
    },
    status: (id: string, signal?: AbortSignal) => booking(id, '', undefined, signal),
    async waitForBooking(id: string, seconds: number, signal?: AbortSignal) {
      checkId(id);
      check(Number.isInteger(seconds) && seconds >= 1 && seconds <= 5);
      return parseReceipt(id, await send('bookings/' + id + '?wait=' + seconds, undefined, signal));
    },
    reservationUpdates(id: string, { sessionId, revision }: Pin, signal?: AbortSignal) {
      checkId(id);
      check(validId(sessionId) && validId(revision));
      return updates(id, sessionId, revision, signal);
    },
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
        if (!['pending', 'reserved', 'attaching', 'attached', 'cancelling'].includes(receipt.status)) throw new FleetError();
        return { ...receipt, runId: item.runId };
      });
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
    async renew(id: string, leaseSeconds: number, signal?: AbortSignal) {
      return booking(id, '/renew', { leaseSeconds: duration(leaseSeconds) }, signal);
    },
  };
}
