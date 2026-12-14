// Network capture on a demo device: Lakeside's bookings, `POST /bookings` to its fixture server,
// recorded as Tether's proxy records requests, and answered through the `network_*` tools in the
// JSON the core gives with `"format": "json"` (the same shapes as the Swift demo host's
// DemoNetwork). Lakeside loads nothing else: its listing is built in.
//
// Conditions set from the Network tab apply to the bookings: added latency and slower links
// delay them, "Offline" or a failed request make Lakeside show its offline screen.

export interface ToolOutput {
  text: string;
  isError?: boolean;
  images?: Array<{ mimeType: string; data: Uint8Array }>;
}

interface Conditions {
  label: string;
  latencyMs: number;
  downloadKbps: number | null;
  uploadKbps: number | null;
  failurePercent: number;
  offline: boolean;
  hosts: string[];
  summary: string;
}

interface Booking {
  id: number;
  attempt: number;
  startedAt: number;
  /** Milliseconds to the response's headers and to its end. */
  respondMs: number;
  finishMs: number;
  /** Why it failed, for a request that did. */
  error: string | null;
  conditions: string | null;
}

const PRESETS: ReadonlyArray<{ id: string; title: string; latency: number; down?: number; up?: number; failure: number; offline: boolean }> = [
  { id: 'wifi', title: 'Wi-Fi', latency: 0, failure: 0, offline: false },
  { id: 'lte', title: 'Good 4G (LTE)', latency: 50, down: 20_000, up: 5_000, failure: 0, offline: false },
  { id: '3g', title: '3G', latency: 100, down: 780, up: 330, failure: 0, offline: false },
  { id: 'edge', title: 'Edge', latency: 400, down: 240, up: 200, failure: 0, offline: false },
  { id: 'very-bad', title: 'Very Bad Network', latency: 500, down: 1_000, up: 1_000, failure: 10, offline: false },
  { id: 'offline', title: 'Offline', latency: 0, failure: 0, offline: true },
];

export const SERVER = 'http://127.0.0.1:8787';
const OFFLINE_ERROR = 'The Internet connection appears to be offline.';
const FAILED_ERROR = 'The network connection was lost.';
/** How long Lakeside's fixture server takes, as on a Mac. */
const SERVER_MS = 12;

function conditions(label: string, latency: number, down: number | null, up: number | null, failure: number,
  offline: boolean, hosts: string[]): Conditions {
  const parts: string[] = [];
  if (offline) parts.push('offline');
  if (latency > 0) parts.push(`${latency} ms latency`);
  if (down !== null) parts.push(`${down} kbit/s down`);
  if (up !== null) parts.push(`${up} kbit/s up`);
  if (failure > 0) parts.push(`${failure}% of requests fail`);
  if (hosts.length) parts.push(`only ${hosts.join(', ')}`);
  return {
    label, latencyMs: latency, downloadKbps: down, uploadKbps: up, failurePercent: failure, offline, hosts,
    summary: label + (parts.length ? ` (${parts.join(', ')})` : ''),
  };
}

function integer(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : null;
}

export function json(value: unknown): string {
  return JSON.stringify(value);
}

export class NetworkCapture {
  capturing = true;
  #platform: 'ios' | 'android';
  #requests: Booking[] = [];
  #conditions: Conditions | null = null;
  #now: () => number;
  #random: () => number;
  static #nextId = 1;

  constructor(platform: 'ios' | 'android', now: () => number = Date.now, random: () => number = Math.random) {
    this.#platform = platform;
    this.#now = now;
    this.#random = random;
  }

  #requestBody(attempt: number): string {
    return json({
      listingId: 'lakeside-cabin', checkIn: '2027-06-12', checkOut: '2027-06-15', guests: 2, total: 384,
      currency: 'USD', platform: this.#platform, attempt,
    });
  }

  static readonly RESPONSE_BODY = json({
    id: 'LK-2048', status: 'confirmed', listingId: 'lakeside-cabin', checkIn: '2027-06-12', checkOut: '2027-06-15',
    guests: 2, total: 384, currency: 'USD',
  });

  /**
   * Lakeside sends a booking. Returns how long the network takes with it and whether it fails;
   * the request is recorded while capture is on.
   */
  book(attempt: number): { offline: boolean; delayMs: number } {
    const applied = this.capturing ? this.#conditions : null;
    const hostAllowed = !applied || !applied.hosts.length || applied.hosts.includes('127.0.0.1');
    const offline = Boolean(applied && hostAllowed && applied.offline);
    const failed = !offline && Boolean(applied && hostAllowed && applied.failurePercent > 0
      && this.#random() * 100 < applied.failurePercent);
    let delayMs = 0;
    if (applied && hostAllowed && !applied.offline) {
      const up = applied.uploadKbps ? (this.#requestBody(attempt).length * 8) / applied.uploadKbps : 0;
      const down = applied.downloadKbps ? (NetworkCapture.RESPONSE_BODY.length * 8) / applied.downloadKbps : 0;
      delayMs = applied.latencyMs * 2 + up + down;
    }
    if (this.capturing) {
      const respondMs = offline ? 0 : SERVER_MS + delayMs;
      this.#requests.push({
        id: NetworkCapture.#nextId++,
        attempt,
        startedAt: this.#now(),
        respondMs,
        finishMs: offline ? 2 : failed ? respondMs : respondMs + 2,
        error: offline ? OFFLINE_ERROR : failed ? FAILED_ERROR : null,
        conditions: applied?.label ?? null,
      });
      if (this.#requests.length > 2000) this.#requests.splice(0, this.#requests.length - 2000);
    }
    return { offline: offline || failed, delayMs };
  }

  call(tool: string, args: Record<string, unknown>): ToolOutput {
    switch (tool) {
      case 'network_status':
        return { text: json(this.#status()) };
      case 'network_start':
        this.capturing = true;
        return { text: 'Started network capture.' };
      case 'network_stop':
        this.capturing = false;
        return { text: 'Stopped network capture.' };
      case 'network_clear':
        this.#requests = [];
        return { text: 'Cleared the recorded requests.' };
      case 'network_set_conditions':
        return this.#setConditions(args);
      case 'network_requests':
        return { text: json(this.#list(args)) };
      case 'network_request':
        return this.#detail(args);
      default:
        return { text: `${tool} is not one of the network tools.`, isError: true };
    }
  }

  #status(): Record<string, unknown> {
    return {
      capturing: this.capturing,
      routing: 'automatic',
      android: this.#platform === 'android',
      proxyHost: this.capturing ? '127.0.0.1' : null,
      proxyPort: this.capturing ? 49152 : null,
      certificateUrl: null,
      certificateTrust: 'trusted',
      seenTraffic: this.#requests.length > 0,
      downloadedCertificate: false,
      certificateStep: null,
      conditions: this.#conditions,
      presets: PRESETS.map(({ id, title }) => ({ id, title })),
      recorded: this.#requests.length,
      text: this.capturing
        ? 'Network capture is on. Lakeside’s requests appear here as it makes them.'
        : 'Network capture is off.',
    };
  }

  #setConditions(args: Record<string, unknown>): ToolOutput {
    if (!this.capturing) {
      return { text: 'Network capture is off. Conditions apply to traffic through Tether’s proxy, so start capture first.', isError: true };
    }
    if (typeof args.preset === 'string') {
      if (args.preset === 'off') {
        this.#conditions = null;
        return { text: 'Lifted network conditions.' };
      }
      const preset = PRESETS.find((entry) => entry.id === args.preset);
      if (!preset) return { text: `network_set_conditions: unknown preset "${args.preset}".`, isError: true };
      this.#conditions = conditions(preset.title, preset.latency, preset.down ?? null, preset.up ?? null,
        preset.failure, preset.offline, []);
    } else {
      const hosts = Array.isArray(args.hosts) ? args.hosts.filter((host): host is string => typeof host === 'string') : [];
      this.#conditions = conditions('Custom', integer(args.latency_ms) ?? 0, integer(args.download_kbps),
        integer(args.upload_kbps), integer(args.failure_percent) ?? 0, args.offline === true, hosts);
    }
    return { text: `Applied network conditions: ${this.#conditions.summary}.` };
  }

  #entry(request: Booking, now: number): Record<string, unknown> {
    const elapsed = now - request.startedAt;
    const finished = elapsed >= request.finishMs;
    const responded = request.error === null && elapsed >= request.respondMs;
    const state = !finished ? (responded ? 'receiving' : 'pending') : request.error ? 'failed' : 'completed';
    return {
      id: request.id,
      kind: 'http',
      state,
      error: finished ? request.error : null,
      method: 'POST',
      url: `${SERVER}/bookings`,
      host: '127.0.0.1',
      path: '/bookings',
      status: responded ? 201 : null,
      httpVersion: 'HTTP/1.1',
      mediaType: responded ? 'application/json' : null,
      requestBodySize: this.#requestBody(request.attempt).length,
      responseBodySize: finished && !request.error ? NetworkCapture.RESPONSE_BODY.length : 0,
      startedAt: new Date(request.startedAt).toISOString(),
      timeToResponseMs: responded ? Math.round(request.respondMs) : null,
      durationMs: finished ? Math.round(request.finishMs) : null,
      conditions: request.conditions,
    };
  }

  #list(args: Record<string, unknown>): Record<string, unknown> {
    const now = this.#now();
    const urlText = typeof args.url_contains === 'string' ? args.url_contains.toLowerCase() : null;
    const method = typeof args.method === 'string' ? args.method.toUpperCase() : null;
    const statusText = typeof args.status === 'string' ? args.status.toLowerCase() : null;
    const afterId = integer(args.after_id);
    const beforeId = integer(args.before_id);
    const changedAfter = typeof args.changed_after === 'string' ? Date.parse(args.changed_after) : Number.NaN;
    const limit = Math.min(Math.max(integer(args.limit) ?? 50, 1), 200);
    const matching = this.#requests.filter((request) => {
      const entry = this.#entry(request, now);
      if (urlText && !String(entry.url).toLowerCase().includes(urlText)) return false;
      if (method && entry.method !== method) return false;
      if (statusText) {
        const status = entry.status as number | null;
        const failed = entry.state === 'failed';
        if (statusText === 'error') {
          if (!(failed || (status ?? 0) >= 400)) return false;
        } else if (statusText.endsWith('xx')) {
          if (status === null || String(Math.floor(status / 100)) !== statusText[0]) return false;
        } else if (String(status) !== statusText) {
          return false;
        }
      }
      if (afterId !== null && request.id <= afterId) return false;
      if (beforeId !== null && request.id >= beforeId) return false;
      if (!Number.isNaN(changedAfter)) {
        const changes = [request.startedAt, request.startedAt + request.respondMs, request.startedAt + request.finishMs]
          .filter((time) => time <= now);
        if (!changes.some((time) => time > changedAfter)) return false;
      }
      return true;
    });
    return {
      now: new Date(now).toISOString(),
      recorded: this.#requests.length,
      oldestId: this.#requests[0]?.id ?? null,
      newestId: this.#requests.at(-1)?.id ?? null,
      matching: matching.length,
      capturing: this.capturing,
      requests: matching.slice(-limit).map((request) => this.#entry(request, now)),
    };
  }

  #requestHeaders(attempt: number): Array<{ name: string; value: string }> {
    return [
      { name: 'Content-Type', value: 'application/json' },
      { name: 'X-Lakeside-Platform', value: this.#platform },
      { name: 'X-Lakeside-Scenario', value: 'success' },
      { name: 'X-Lakeside-Attempt', value: String(attempt) },
    ];
  }

  #detail(args: Record<string, unknown>): ToolOutput {
    const idText = String(args.id ?? '').replace(/^[#\s]+|\s+$/g, '');
    const request = this.#requests.find((entry) => String(entry.id) === idText);
    if (!request) return { text: `There is no request #${idText} recorded on this device.`, isError: true };
    const now = this.#now();
    const maxBytes = Math.min(Math.max(integer(args.max_body_bytes) ?? 16_384, 1), 262_144);
    const bodies = typeof args.body === 'string' ? args.body : 'both';
    const entry = this.#entry(request, now);
    const finished = entry.state === 'completed';
    entry.requestHeaders = this.#requestHeaders(request.attempt);
    entry.responseHeaders = finished
      ? [
        { name: 'Content-Type', value: 'application/json; charset=utf-8' },
        { name: 'Content-Length', value: String(NetworkCapture.RESPONSE_BODY.length) },
        { name: 'Server', value: 'LakesideFixture/1.0' },
      ]
      : [];
    const body = (text: string) => ({
      size: text.length, mediaType: 'application/json', captureTruncated: false, kind: 'text',
      shownBytes: Math.min(text.length, maxBytes), cut: text.length > maxBytes, text: text.slice(0, maxBytes),
    });
    if (bodies === 'both' || bodies === 'request') entry.requestBody = body(this.#requestBody(request.attempt));
    if (bodies === 'both' || bodies === 'response') {
      entry.responseBody = finished ? body(NetworkCapture.RESPONSE_BODY) : null;
    }
    if (args.curl === true) {
      entry.curl = `curl -X POST '${SERVER}/bookings'`
        + this.#requestHeaders(request.attempt).map(({ name, value }) => ` -H '${name}: ${value}'`).join('')
        + ` --data-raw '${this.#requestBody(request.attempt)}'`;
    }
    return { text: json(entry) };
  }
}
