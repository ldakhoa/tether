// Drive one booked device over the hub's attach WebSocket (docs/fleet-device-protocol.md),
// and hold one device per CI worker with guaranteed cleanup. Dependency-free, Node 22 or newer:
// Node's WebSocket accepts an authorization header, which browsers cannot send.
import { bookingId, CLIENT, fleetClient, FleetError, serviceHeaders, type ClientOptions, type DeviceFilter, type Match, type Pin, type Receipt, type ServiceTier } from './fleet.ts';

const MAX_REQUEST = 64 * 1024;
const MAX_REPLY = 12 * 1024 * 1024;

export type Reply =
  | { status: 'done'; text: string }
  | { status: 'image'; mime: string; data: string }
  /** The Mac refused the action, or it failed. Part of it may have happened: look at the device before repeating it. */
  | { status: 'failed'; message: string }
  /** Only to `boot_device` with `admission: 'immediate'`: the Mac started nothing, try again later. */
  | { status: 'waiting'; reason: string }
  | { status: 'released' };

/** The request may or may not have run on the device. Never send it again on its own. */
export class OutcomeUnknownError extends Error {
  readonly tool: string;

  constructor(tool: string) {
    super(tool === 'save_baseline'
      ? 'The outcome of save_baseline is unknown. Check the booking receipt with fleet.status(id). Do not repeat the save.'
      : 'The connection ended during ' + tool + '; its outcome is unknown. Check the device before repeating it.');
    this.name = 'OutcomeUnknownError';
    this.tool = tool;
  }
}

export interface SavedBaseline {
  /** The version, as later bookings name it. */
  baseline: string;
  /** The complete 64-digit hexadecimal digest of that version. */
  digest: string;
}

export interface AttachedDevice {
  /**
   * Send one request and read its reply. One at a time: a second call while one runs is refused.
   * A signal that is already aborted refuses before sending; aborting later ends the connection,
   * and the call rejects with OutcomeUnknownError.
   */
  call(tool: string, args?: Record<string, unknown>, signal?: AbortSignal): Promise<Reply>;
  /**
   * Save this disposable device as a new version such as `shop@1`. Every token whose pool has the
   * saved device can read its contents, so use test accounts. A FleetError with code
   * `baseline_save_refused` leaves the hold open. An accepted save ends the hold. The method
   * waits up to `waitSeconds` (default 1200).
   * For `baseline_save_failed`, check the booking receipt and ask the operator to verify the version
   * and confirm slot cleanup. An OutcomeUnknownError means the save may still be running.
   * Check `fleet.status(id)` for the result.
   */
  saveBaseline(name: string, options?: { waitSeconds?: number; signal?: AbortSignal }): Promise<SavedBaseline>;
  /** Release the device (disconnect_device) and close. Safe to call more than once. */
  close(): Promise<void>;
  readonly closed: boolean;
}

// The hub's sentences for a Mac that cannot start the device now (tether_hub_link::agent::Admission).
const WAITING: Record<string, string> = {
  load: 'The Mac is over its CPU or memory limit.',
  another_starting: 'Another device has the next turn to start on this Mac.',
  low_memory: 'The Mac is critically short of memory.',
  capacity: 'The Mac has reached its limit for agent devices.',
};

/**
 * Seconds a call may take where it is not the usual 180. A restart with a build is up to 120
 * seconds of the hub sending the build and then up to 630 on the Mac.
 */
const LONG_CALLS: Record<string, number | undefined> = { boot_device: 360, restart_with_build: 750 };

function check(ok: boolean, message = 'Check the Fleet origin, token and request parameters.'): asserts ok {
  if (!ok) throw new TypeError(message);
}

function socketUrl(origin: string): URL {
  let url: URL;
  try { url = new URL(origin); } catch { throw new TypeError('Check the Fleet origin.'); }
  check((origin === url.origin || origin === url.origin + '/') && (url.protocol === 'https:' ||
    (url.protocol === 'http:' && ['127.0.0.1', '[::1]', 'localhost'].includes(url.hostname))));
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  return url;
}

function frame(value: unknown): Uint8Array {
  const body = new TextEncoder().encode(JSON.stringify(value));
  check(body.length > 0 && body.length <= MAX_REQUEST, 'The request is larger than 64 KiB.');
  const out = new Uint8Array(4 + body.length);
  new DataView(out.buffer).setUint32(0, body.length);
  out.set(body, 4);
  return out;
}

type First = Reply | { status: 'ready' } | { status: 'waiting'; reason: string };

function reply(value: unknown): First | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  const only = (...keys: string[]) => Object.keys(v).every(k => k === 'status' || keys.includes(k));
  switch (v.status) {
    case 'ready': case 'released': return only() ? v as First : null;
    case 'done': return only('text') && typeof v.text === 'string' ? v as First : null;
    case 'failed': return only('message') && typeof v.message === 'string' ? v as First : null;
    case 'waiting': return only('reason') && typeof v.reason === 'string' ? v as First : null;
    case 'image': return only('mime', 'data') && typeof v.mime === 'string' && typeof v.data === 'string' ? v as First : null;
    default: return null;
  }
}

/** Bytes received but not yet read, kept as chunks and joined once per frame. */
class Received {
  private chunks: Uint8Array[] = [];
  length = 0;

  push(chunk: Uint8Array) {
    this.chunks.push(chunk);
    this.length += chunk.length;
  }

  /** Remove and return the first `n` bytes. */
  take(n: number): Uint8Array {
    const out = new Uint8Array(n);
    let filled = 0;
    while (filled < n) {
      const chunk = this.chunks[0];
      const part = Math.min(chunk.length, n - filled);
      out.set(chunk.subarray(0, part), filled);
      filled += part;
      if (part === chunk.length) this.chunks.shift();
      else this.chunks[0] = chunk.subarray(part);
    }
    this.length -= n;
    return out;
  }

  /** The next frame's length, without removing it. */
  size(): number {
    const head = this.take(4);
    this.chunks.unshift(head);
    this.length += 4;
    return new DataView(head.buffer).getUint32(0);
  }
}

/**
 * Attach a reserved booking. Resolves once the Mac has the device; rejects with FleetError, with
 * the Mac's or hub's sentence when there is one. A booking attaches once: after a refusal, make a
 * new one. Aborting `signal` later ends the connection, also in the middle of a call.
 * `options.headers` are the service headers of an access proxy, as for `fleetClient`.
 */
export function attach(origin: string, token: string, id: string, pin: Pin, signal?: AbortSignal, options: ClientOptions = {}): Promise<AttachedDevice> {
  check(typeof token === 'string' && /^[A-Za-z0-9_-]+$/.test(token));
  check(/^\d{10}-[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(id));
  check(/^[A-Za-z0-9_-]{43}$/.test(pin.sessionId) && /^[A-Za-z0-9_-]{43}$/.test(pin.revision));
  const extra = serviceHeaders(options.headers);
  const url = socketUrl(origin);
  url.pathname = '/api/v1/bookings/' + id + '/attach';
  url.search = '?sessionId=' + pin.sessionId + '&revision=' + pin.revision;
  if (signal?.aborted) return Promise.reject(new FleetError(undefined, 'Aborted before attaching.'));
  // Node's WebSocket takes headers in its second argument; the type is not in the DOM library.
  const Socket = WebSocket as unknown as new (url: string, init: { headers: Record<string, string> }) => WebSocket;
  const socket = new Socket(url.href, { headers: { ...extra, 'x-tether-client': CLIENT, authorization: 'Bearer ' + token } });
  socket.binaryType = 'arraybuffer';

  const received = new Received();
  let waiter: ((value: unknown) => void) | null = null;
  let failer: ((error: Error) => void) | null = null;
  let ended = false;
  let running: string | null = null;

  const end = () => {
    if (ended) return;
    ended = true;
    signal?.removeEventListener('abort', fail);
    const reject = failer;
    waiter = failer = null;
    reject?.(new FleetError());
  };
  function fail() { end(); try { socket.close(); } catch { /* already closed */ } }
  signal?.addEventListener('abort', fail, { once: true });

  socket.addEventListener('message', event => {
    if (!(event.data instanceof ArrayBuffer)) return fail();
    received.push(new Uint8Array(event.data));
    while (received.length >= 4) {
      const size = received.size();
      if (size === 0 || size > MAX_REPLY) return fail();
      if (received.length < 4 + size) break;
      received.take(4);
      let value: unknown;
      try { value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(received.take(size))); } catch { return fail(); }
      if (!waiter) return fail();
      const take = waiter;
      waiter = failer = null;
      take(value);
    }
  });
  socket.addEventListener('close', end);
  socket.addEventListener('error', end);

  // Wait for the next frame. Registered only once nothing can throw before it is sent.
  const next = (limit: number, outer?: AbortSignal) => new Promise<unknown>((resolve, reject) => {
    if (ended) return reject(new FleetError());
    const timer = setTimeout(fail, limit);
    outer?.addEventListener('abort', fail, { once: true });
    const done = () => { clearTimeout(timer); outer?.removeEventListener('abort', fail); };
    waiter = value => { done(); resolve(value); };
    failer = error => { done(); reject(error); };
  });

  const device: AttachedDevice = {
    get closed() { return ended; },
    async call(tool, args = {}, callSignal) {
      check(typeof tool === 'string' && /^[a-z_]{1,64}$/.test(tool));
      check(running === null, 'Another call is still running on this device.');
      callSignal?.throwIfAborted();
      if (ended) throw new FleetError(undefined, 'The device connection has ended.');
      // Everything that can throw happens before the waiter and its timer exist.
      const data = frame({ tool, arguments: args });
      running = tool;
      try {
        const answer = next((LONG_CALLS[tool] ?? 180) * 1000 + 30_000, callSignal);
        socket.send(data);
        const value = reply(await answer);
        const refused = value?.status === 'waiting' && tool === 'boot_device' && args.admission === 'immediate';
        if (!value || value.status === 'ready' || (value.status === 'waiting' && !refused)) { fail(); throw new OutcomeUnknownError(tool); }
        return value;
      } catch (error) {
        if (error instanceof FleetError) throw new OutcomeUnknownError(tool);
        throw error;
      } finally {
        running = null;
      }
    },
    async saveBaseline(name, { waitSeconds = 1200, signal: stop } = {}) {
      check(/^[a-z](?:[a-z0-9-]{0,46}[a-z0-9])?@[1-9][0-9]{0,9}$/.test(name), 'Name the version as name@number, such as shop@1.');
      check(Number.isInteger(waitSeconds) && waitSeconds >= 1 && waitSeconds <= 3600, 'Wait 1 to 3600 seconds.');
      const fleet = fleetClient(origin, token, options);
      try {
        const answer = await device.call('save_baseline', { name }, stop);
        if (answer.status === 'failed') {
          const mark = 'baseline_save_refused: ';
          const refused = answer.message.startsWith(mark);
          const sentence = refused ? answer.message.slice(mark.length) : answer.message;
          throw new FleetError(undefined, sentence, sentence, refused ? { code: 'baseline_save_refused' } : {});
        }
        fail();
      } catch (error) {
        // The receipt knows whether a save whose answer was lost began.
        if (!(error instanceof OutcomeUnknownError)) throw error;
      }
      const deadline = Date.now() + waitSeconds * 1000;
      while (!stop?.aborted) {
        let receipt: Receipt | null = null;
        try { receipt = await fleet.status(id, stop); } catch (error) {
          // Without a status the hub was not reached, which can pass.
          if (!(error instanceof FleetError) || error.status !== undefined) break;
        }
        if (receipt && !receipt.baseline) break;
        const saved = receipt?.baseline;
        if (saved && saved.asked !== name) break;
        if (saved?.state === 'saved') {
          if (typeof saved.digest !== 'string' || !/^[a-f0-9]{64}$/i.test(saved.digest)) break;
          return { baseline: name, digest: saved.digest };
        }
        if (saved?.state === 'failed') {
          const sentence = 'The hold ended and the save failed' + (saved.reason ? ' (' + saved.reason + ').' : '.')
            + ' Check the booking receipt with fleet.status(id). Ask the operator to check ' + name
            + ' in the pool and confirm cleanup of the worker slot.';
          throw new FleetError(undefined, sentence, sentence, { code: 'baseline_save_failed' });
        }
        if (Date.now() >= deadline) break;
        await new Promise(resolve => setTimeout(resolve, 1000));
      }
      throw new OutcomeUnknownError('save_baseline');
    },
    async close() {
      if (ended) return;
      if (running === null) {
        try { await device.call('disconnect_device', {}, AbortSignal.timeout(15_000)); } catch { /* the hub releases it */ }
      }
      fail();
    },
  };

  return next(60_000).then(value => {
    const first = reply(value);
    if (first?.status === 'ready') return device;
    fail();
    if (first?.status === 'failed') throw new FleetError(undefined, first.message);
    if (first?.status === 'waiting') throw new FleetError(undefined, WAITING[first.reason] ?? 'The Mac cannot start the device now.');
    throw new FleetError();
  }, () => {
    throw new FleetError(undefined, signal?.aborted ? 'Aborted while attaching.'
      : 'The hub refused the attachment or could not be reached. A booking attaches once: check its status.');
  });
}

/** How long to wait for a device that a Mac makes, where the hub does not say its limit. */
const PREPARE_MS = 780_000;

/** The milliseconds until a hub that makes the device of `receipt` has said how it ended. */
function creationLeft({ creation }: Receipt): number {
  const limit = Math.min(creation?.limitMs ?? PREPARE_MS, 3_600_000);
  return Math.max(limit - (creation?.ms ?? 0), 0) + 30_000;
}

/**
 * What each worker's device must be, as in a booking's `match`. The hub chooses the devices. A hub
 * that cannot yet is asked for a list instead, and takes only the fields of `DeviceFilter`.
 */
export interface WorkerOptions extends Match {
  /**
   * The services each device runs with. It is started in this tier once the worker holds it, and
   * restarted if it runs in another.
   */
  serviceTier?: ServiceTier;
  /** How the bookings show in the lists of bookings, up to 80 characters. */
  label?: string;
  /** Number of CI workers: one booking and one device each. */
  workers: number;
  /**
   * Seconds of the first lease, 1 to 43200 as the hub allows. Without it, the hub's default
   * length applies; a hub without one refuses the booking.
   */
  leaseSeconds?: number;
  /** Renew up to this total from attachment. Without it, nothing is renewed. */
  maxLeaseSeconds?: number;
  /**
   * Queue up to this many seconds for a busy device, 0 to 3600 as the hub allows. Without it,
   * the hub's `queue-wait`, which is none unless its operator set one.
   */
  waitSeconds?: number;
  /** For the hub's admission program, sent with every booking. */
  metadata?: Record<string, string>;
  /** Run once per device after it is attached, before the work (install, launch). */
  setup?: (device: AttachedDevice, index: number) => Promise<void>;
  /** Service headers of an access proxy in front of the hub, as for `fleetClient`. */
  headers?: Record<string, string>;
  /** Aborting closes every device at once: running calls end with OutcomeUnknownError. */
  signal?: AbortSignal;
}

export interface WorkerResult<T> {
  index: number;
  bookingId: string;
  /** Empty when the hub never found a device for the worker. */
  sessionId: string;
  /** The booking's last status the hub reported, such as attached, busy or expired. */
  status: Receipt['status'] | null;
  /** Milliseconds the booking waited in the hub's queue, as the hub measured it. */
  queueMs: number | null;
  value?: T;
  error?: unknown;
}

/**
 * Hold one device per worker index, run `setup` and `work` on each, and always release them:
 * every booking shares one run ID, and the run is closed at the end, also after a failure or an
 * abort. An abort closes every device at once, so a running call ends and the function returns.
 */
export async function withWorkerDevices<T>(
  origin: string,
  token: string,
  options: WorkerOptions,
  work: (device: AttachedDevice, index: number) => Promise<T>,
): Promise<WorkerResult<T>[]> {
  const { workers, leaseSeconds, maxLeaseSeconds, waitSeconds, metadata, setup, headers, signal, serviceTier, label, ...match } = options;
  check(Number.isInteger(workers) && workers >= 1 && workers <= 64, 'Use 1 to 64 workers.');
  signal?.throwIfAborted();
  const fleet = fleetClient(origin, token, { headers });
  const runId = bookingId();
  const stop = new AbortController();
  const abort = () => stop.abort();
  signal?.addEventListener('abort', abort, { once: true });
  try {
    const features = await hubFeatures();
    if (match.create && !features.includes('booking-create')) {
      const sentence = 'This hub does not have devices made yet. Update the hub, or leave out create.';
      throw new FleetError(undefined, sentence, sentence, { code: 'hub_too_old' });
    }
    if (match.allowDownload && !features.includes('booking-download')) {
      const sentence = 'This hub has no Mac install a system for a booking yet. Update the hub, or leave out allowDownload.';
      throw new FleetError(undefined, sentence, sentence, { code: 'hub_too_old' });
    }
    if (features.includes('booking-match')) {
      return await Promise.all(Array.from({ length: workers }, (_, index) => one({ match }, index)));
    }
    const { osVersion, form, require, image, baseline, pool, kind, create: _, allowDownload: __, ...older } = match;
    if (kind === 'device' || [osVersion, form, require, image, baseline, pool, serviceTier, label].some(one => one !== undefined)) {
      const sentence = 'This hub does not book by these options yet. Update the hub, or leave out osVersion, form, require, image, baseline, pool, serviceTier, label and kind device.';
      throw new FleetError(undefined, sentence, sentence, { code: 'hub_too_old' });
    }
    const filter: DeviceFilter = kind === undefined ? older : { ...older, kind };
    const devices = (await fleet.devices(filter, stop.signal))
      .sort((a, b) => Number(a.busy) - Number(b.busy) || a.name.localeCompare(b.name));
    if (devices.length < workers) throw new TypeError('Only ' + devices.length + ' matching devices for ' + workers + ' workers.');
    return await Promise.all(devices.slice(0, workers).map(({ sessionId, revision }, index) => one({ sessionId, revision }, index)));
  } finally {
    signal?.removeEventListener('abort', abort);
    stop.abort();
    try { await fleet.closeRun(runId); } catch { /* bookings still end at their lease */ }
  }

  /** A hub from before it could say what it knows answers 404. */
  async function hubFeatures(): Promise<string[]> {
    try {
      const { features } = (await fleet.tokenStatus(stop.signal)).hub;
      return Array.isArray(features) ? features : [];
    } catch (error) {
      if (error instanceof FleetError && error.status === 404) return [];
      throw error;
    }
  }

  async function one(which: Pin | { match: Match }, index: number): Promise<WorkerResult<T>> {
    const id = bookingId();
    const result: WorkerResult<T> = { index, bookingId: id, sessionId: 'match' in which ? '' : which.sessionId, status: null, queueMs: null };
    let device: AttachedDevice | null = null;
    let renewal: ReturnType<typeof setInterval> | undefined;
    try {
      let receipt: Receipt = await fleet.create(id, {
        ...which, runId, leaseSeconds, maxLeaseSeconds, waitSeconds, metadata, serviceTier, label,
      }, stop.signal);
      let deadline = Date.now() + ((waitSeconds ?? receipt.waitSeconds ?? 0) + 30) * 1000;
      let preparing = false;
      while (receipt.status === 'pending' || receipt.status === 'preparing') {
        if (receipt.status === 'preparing' && !preparing) {
          preparing = true;
          deadline = Date.now() + creationLeft(receipt);
        }
        if (Date.now() >= deadline) break;
        receipt = await fleet.waitForBooking(id, 5, stop.signal);
      }
      result.status = receipt.status;
      result.queueMs = receipt.queueMs ?? null;
      const { sessionId, revision } = receipt;
      if (sessionId) result.sessionId = sessionId;
      if (receipt.status !== 'reserved') throw new FleetError(undefined, 'The booking ended ' + receipt.status + ' before it was attached.');
      if (!sessionId || !revision) throw new FleetError();
      // The lease counts from the hub's attachment, which is after this moment.
      const attaching = Date.now();
      device = await attach(origin, token, id, { sessionId, revision }, stop.signal, { headers });
      result.status = 'attached';
      // Without a length of its own, the booking has the one the hub chose.
      const lease = leaseSeconds ?? receipt.leaseSeconds ?? 0;
      let total = lease;
      let renewing = false;
      // The hub can allow less than was asked, and refuses a renewal past its own limit.
      const limit = Math.min(maxLeaseSeconds ?? lease, receipt.maxLeaseSeconds ?? Infinity);
      if (lease > 0 && limit > lease) {
        renewal = setInterval(() => {
          if (renewing || total >= limit) return;
          if (total - (Date.now() - attaching) / 1000 > lease / 2) return;
          const next = Math.min(total + lease, limit);
          renewing = true;
          fleet.renew(id, next, stop.signal).then(() => { total = next; }, () => undefined)
            .finally(() => { renewing = false; });
        }, 1000);
      }
      if (serviceTier) await startIn(serviceTier, device);
      await setup?.(device, index);
      result.value = await work(device, index);
    } catch (error) {
      result.error = error;
    } finally {
      clearInterval(renewal);
      await device?.close();
      await fleet.cancel(id).catch(() => undefined);
    }
    return result;
  }

  /** Starts the held device in its tier. Only a Mac that says it started nothing is asked again. */
  async function startIn({ name, keep = [], except = [] }: ServiceTier, device: AttachedDevice) {
    const args = { admission: 'immediate', serviceTier: { name, keep, ...(except.length ? { except } : {}) } };
    const deadline = Date.now() + 300_000;
    for (;;) {
      const answer = await device.call('boot_device', args, stop.signal);
      if (answer.status === 'done') return;
      if (answer.status !== 'waiting') {
        throw new FleetError(undefined, answer.status === 'failed' ? answer.message : 'The Mac did not start the device.');
      }
      if (Date.now() > deadline) throw new FleetError(undefined, WAITING[answer.reason] ?? 'The Mac cannot start the device now.');
      await new Promise<void>(resolve => {
        const go = () => { clearTimeout(timer); stop.signal.removeEventListener('abort', go); resolve(); };
        const timer = setTimeout(go, 2000);
        stop.signal.addEventListener('abort', go);
      });
    }
  }
}
