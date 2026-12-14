// Pure helpers for the Network tab: reading the `network_*` tools' JSON (`format: "json"`),
// keeping a live list in step with the capture, filtering it the way the Mac's Network tab does,
// and the text for sizes, durations, statuses and bodies. Checked under Node without a browser;
// rendered by NetworkTab.tsx.

import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

/** How often the list asks for changes while capture runs. */
export const NETWORK_POLL_MS = 1000;
/** How many requests one `network_requests` call returns at most (the tool's own limit). */
export const NETWORK_PAGE_LIMIT = 200;
/** How many requests the list keeps, as the Mac keeps per device. */
export const NETWORK_KEEP = 2000;
/** How much of a body the detail asks for first, and the most it can ask for. */
export const BODY_FIRST_BYTES = 65_536;
export const BODY_MAX_BYTES = 262_144;
/** How far back a poll looks again, for requests whose times were set just before the last read. */
export const CHANGE_OVERLAP_MS = 2000;

export interface NetworkConditions {
  label: string;
  latencyMs: number;
  downloadKbps: number | null;
  uploadKbps: number | null;
  failurePercent: number;
  offline: boolean;
  hosts: string[];
  summary: string;
}

export interface NetworkPreset {
  id: string;
  title: string;
}

export interface NetworkStatus {
  capturing: boolean;
  routing: 'automatic' | 'manual';
  android: boolean;
  proxyHost: string | null;
  proxyPort: number | null;
  certificateUrl: string | null;
  certificateTrust: 'unknown' | 'trusted' | 'rejected';
  seenTraffic: boolean;
  downloadedCertificate: boolean;
  certificateStep: string | null;
  conditions: NetworkConditions | null;
  presets: NetworkPreset[];
  recorded: number;
  text: string;
}

export type NetworkKind = 'http' | 'websocket' | 'tunnel';
export type NetworkState = 'pending' | 'receiving' | 'completed' | 'failed';

/** One request as the list shows it, without headers or bodies. */
export interface NetworkEntry {
  id: number;
  kind: NetworkKind;
  state: NetworkState;
  error: string | null;
  method: string;
  url: string;
  host: string;
  path: string;
  status: number | null;
  httpVersion: string | null;
  mediaType: string | null;
  requestBodySize: number;
  responseBodySize: number;
  startedAt: string;
  timeToResponseMs: number | null;
  durationMs: number | null;
  conditions: string | null;
}

export interface NetworkPage {
  /** When the host read the requests, to ask for what changed since. */
  now: string;
  recorded: number;
  oldestId: number | null;
  newestId: number | null;
  matching: number;
  capturing: boolean | null;
  requests: NetworkEntry[];
}

export interface NetworkHeader {
  name: string;
  value: string;
}

export interface NetworkBody {
  size: number;
  mediaType: string | null;
  captureTruncated: boolean;
  kind: 'empty' | 'text' | 'binary' | 'image';
  shownBytes: number;
  cut: boolean;
  text: string | null;
}

export interface NetworkImage {
  mimeType: string;
  data: Uint8Array;
}

export interface NetworkDetail extends NetworkEntry {
  requestHeaders: NetworkHeader[];
  responseHeaders: NetworkHeader[];
  /** Undefined when not asked for, null when there is none. */
  requestBody?: NetworkBody | null;
  responseBody?: NetworkBody | null;
  requestImage: NetworkImage | null;
  responseImage: NetworkImage | null;
  curl: string | null;
}

/**
 * Why the tab cannot capture: the Mac's setting is off, a standalone host was started without
 * browser capture, or this host offers none.
 */
export type NetworkUnavailable = 'off' | 'off-standalone' | 'unsupported';

// MARK: Reading

const isObject = (value: unknown): value is Record<string, unknown> =>
  Boolean(value) && typeof value === 'object' && !Array.isArray(value);
const text = (value: unknown): string | null => (typeof value === 'string' ? value : null);
const count = (value: unknown): number | null => (typeof value === 'number' && Number.isFinite(value) ? value : null);

function readConditions(value: unknown): NetworkConditions | null {
  if (!isObject(value)) return null;
  return {
    label: text(value.label) ?? 'Custom',
    latencyMs: count(value.latencyMs) ?? 0,
    downloadKbps: count(value.downloadKbps),
    uploadKbps: count(value.uploadKbps),
    failurePercent: count(value.failurePercent) ?? 0,
    offline: value.offline === true,
    hosts: Array.isArray(value.hosts) ? value.hosts.filter((host): host is string => typeof host === 'string') : [],
    summary: text(value.summary) ?? '',
  };
}

/** Reads `network_status` with `format: "json"`. */
export function parseNetworkStatus(result: RemoteResult): NetworkStatus {
  const data = parseJSON<unknown>(result, 'capture status');
  if (!isObject(data) || typeof data.capturing !== 'boolean') {
    throw new Error('Tether sent a capture status the page cannot read.');
  }
  const trust = data.certificateTrust;
  return {
    capturing: data.capturing,
    routing: data.routing === 'manual' ? 'manual' : 'automatic',
    android: data.android === true,
    proxyHost: text(data.proxyHost),
    proxyPort: count(data.proxyPort),
    certificateUrl: text(data.certificateUrl),
    certificateTrust: trust === 'trusted' || trust === 'rejected' ? trust : 'unknown',
    seenTraffic: data.seenTraffic === true,
    downloadedCertificate: data.downloadedCertificate === true,
    certificateStep: text(data.certificateStep),
    conditions: readConditions(data.conditions),
    presets: Array.isArray(data.presets)
      ? data.presets.filter((p): p is NetworkPreset => isObject(p) && typeof p.id === 'string' && typeof p.title === 'string')
      : [],
    recorded: count(data.recorded) ?? 0,
    text: text(data.text) ?? '',
  };
}

const KINDS: readonly NetworkKind[] = ['http', 'websocket', 'tunnel'];
const STATES: readonly NetworkState[] = ['pending', 'receiving', 'completed', 'failed'];

function readEntry(value: unknown): NetworkEntry | null {
  if (!isObject(value) || typeof value.id !== 'number' || typeof value.url !== 'string') return null;
  return {
    id: value.id,
    kind: KINDS.includes(value.kind as NetworkKind) ? value.kind as NetworkKind : 'http',
    state: STATES.includes(value.state as NetworkState) ? value.state as NetworkState : 'pending',
    error: text(value.error),
    method: text(value.method) ?? 'GET',
    url: value.url,
    host: text(value.host) ?? '',
    path: text(value.path) ?? '',
    status: count(value.status),
    httpVersion: text(value.httpVersion),
    mediaType: text(value.mediaType),
    requestBodySize: count(value.requestBodySize) ?? 0,
    responseBodySize: count(value.responseBodySize) ?? 0,
    startedAt: text(value.startedAt) ?? '',
    timeToResponseMs: count(value.timeToResponseMs),
    durationMs: count(value.durationMs),
    conditions: text(value.conditions),
  };
}

/** Reads `network_requests` with `format: "json"`. */
export function parseNetworkPage(result: RemoteResult): NetworkPage {
  const data = parseJSON<unknown>(result, 'request list');
  if (!isObject(data) || !Array.isArray(data.requests) || typeof data.now !== 'string') {
    throw new Error('Tether sent a request list the page cannot read.');
  }
  return {
    now: data.now,
    recorded: count(data.recorded) ?? 0,
    oldestId: count(data.oldestId),
    newestId: count(data.newestId),
    matching: count(data.matching) ?? 0,
    capturing: typeof data.capturing === 'boolean' ? data.capturing : null,
    requests: data.requests.map(readEntry).filter((entry): entry is NetworkEntry => entry !== null),
  };
}

function readHeaders(value: unknown): NetworkHeader[] {
  if (!Array.isArray(value)) return [];
  return value.filter((h): h is NetworkHeader => isObject(h) && typeof h.name === 'string' && typeof h.value === 'string');
}

function readBody(value: unknown): NetworkBody | null | undefined {
  if (value === undefined) return undefined;
  if (!isObject(value)) return null;
  const kind = value.kind;
  return {
    size: count(value.size) ?? 0,
    mediaType: text(value.mediaType),
    captureTruncated: value.captureTruncated === true,
    kind: kind === 'empty' || kind === 'text' || kind === 'image' ? kind : 'binary',
    shownBytes: count(value.shownBytes) ?? 0,
    cut: value.cut === true,
    text: text(value.text),
  };
}

/** Reads `network_request` with `format: "json"`, with the images that came with it. */
export function parseNetworkDetail(result: RemoteResult): NetworkDetail {
  const data = parseJSON<unknown>(result, 'request');
  const entry = readEntry(data);
  if (!entry || !isObject(data)) throw new Error('Tether sent a request the page cannot read.');
  const images = result.type === 'tool' ? result.images ?? [] : [];
  const image = (index: unknown): NetworkImage | null => {
    const found = typeof index === 'number' ? images[index] : undefined;
    return found && found.data instanceof Uint8Array ? { mimeType: found.mimeType, data: found.data } : null;
  };
  return {
    ...entry,
    requestHeaders: readHeaders(data.requestHeaders),
    responseHeaders: readHeaders(data.responseHeaders),
    requestBody: readBody(data.requestBody),
    responseBody: readBody(data.responseBody),
    requestImage: image(data.requestBodyImage),
    responseImage: image(data.responseBodyImage),
    curl: text(data.curl),
  };
}

/** Why a network call was refused, when it says the tab cannot capture here; null otherwise. */
export function networkUnavailable(message: string): NetworkUnavailable | null {
  if (message.includes('Allow Network Capture in the Browser')) return 'off';
  if (message.includes('--browser-network-capture')) return 'off-standalone';
  if (/not one of the tools|not available in this Tether|Debugging tools in the browser are turned off/.test(message)) {
    return 'unsupported';
  }
  return null;
}

// MARK: Following the capture

/** Arguments for the next poll: what changed since a little before the last read. */
export function changesSince(now: string): Record<string, unknown> {
  const time = Date.parse(now);
  const since = Number.isFinite(time) ? new Date(time - CHANGE_OVERLAP_MS).toISOString() : now;
  return { format: 'json', changed_after: since, limit: NETWORK_PAGE_LIMIT };
}

function sameEntry(a: NetworkEntry, b: NetworkEntry): boolean {
  for (const key of Object.keys(a) as Array<keyof NetworkEntry>) {
    if (a[key] !== b[key]) return false;
  }
  return true;
}

/**
 * The list with `incoming` merged in by id, oldest first, without requests the host no longer
 * keeps (below `oldestId`) and at most `NETWORK_KEEP` of them. Entries that did not change keep
 * their object, and an unchanged list is returned as is, so rows that did not change are not
 * drawn again.
 */
export function mergeRequests(
  current: readonly NetworkEntry[],
  incoming: readonly NetworkEntry[],
  oldestId: number | null = null,
): readonly NetworkEntry[] {
  let changed = false;
  const byId = new Map(current.map((entry) => [entry.id, entry]));
  for (const entry of incoming) {
    const existing = byId.get(entry.id);
    if (existing && sameEntry(existing, entry)) continue;
    byId.set(entry.id, entry);
    changed = true;
  }
  let list = changed ? [...byId.values()].sort((a, b) => a.id - b.id) : [...current];
  const before = list.length;
  if (oldestId !== null) list = list.filter((entry) => entry.id >= oldestId);
  if (list.length > NETWORK_KEEP) list = list.slice(list.length - NETWORK_KEEP);
  if (!changed && list.length === before) return current;
  return list;
}

/**
 * A list read again from the start, keeping the objects of entries that did not change so their
 * rows are not drawn again.
 */
export function replaceRequests(current: readonly NetworkEntry[], incoming: readonly NetworkEntry[]): readonly NetworkEntry[] {
  const byId = new Map(current.map((entry) => [entry.id, entry]));
  const list = incoming.map((entry) => {
    const existing = byId.get(entry.id);
    return existing && sameEntry(existing, entry) ? existing : entry;
  });
  const same = list.length === current.length && list.every((entry, index) => entry === current[index]);
  return same ? current : list;
}

/**
 * Whether a poll's answer means the list must be read again from the start: the capture was
 * cleared (fewer recorded than the list holds, or nothing at all), or more changed than one
 * answer carries.
 */
export function needsFullReload(current: readonly NetworkEntry[], page: NetworkPage): boolean {
  if (page.recorded === 0) return current.length > 0;
  if (page.matching > page.requests.length) return true;
  const newest = current.at(-1)?.id;
  return newest !== undefined && page.newestId !== null && page.newestId < newest;
}

// MARK: Filtering

/** Failed, or a status of 400 and above: what Errors Only shows. */
export function isErrorEntry(entry: NetworkEntry): boolean {
  return entry.state === 'failed' || (entry.status ?? 0) >= 400;
}

/** The Mac's filter: URL or host contains the text, the method is it, or the status starts with it. */
export function matchesFilter(entry: NetworkEntry, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return entry.url.toLowerCase().includes(needle)
    || entry.host.toLowerCase().includes(needle)
    || entry.method.toLowerCase() === needle
    || (entry.status !== null && String(entry.status).startsWith(needle));
}

export function filterRequests(list: readonly NetworkEntry[], query: string, errorsOnly: boolean): readonly NetworkEntry[] {
  if (!query.trim() && !errorsOnly) return list;
  return list.filter((entry) => (!errorsOnly || isErrorEntry(entry)) && matchesFilter(entry, query));
}

// MARK: Text

/** "0 B", "512 B", "4.2 KB", "1.3 MB", as the Mac writes them (1000 bytes to the kilobyte). */
export function formatBytes(bytes: number): string {
  const value = Math.max(0, bytes);
  if (value < 1000) return `${Math.round(value)} B`;
  const units = ['KB', 'MB', 'GB'];
  let scaled = value / 1000;
  let unit = 0;
  while (scaled >= 1000 && unit < units.length - 1) {
    scaled /= 1000;
    unit += 1;
  }
  const digits = scaled >= 100 ? 0 : 1;
  return `${scaled.toFixed(digits).replace(/\.0$/, '')} ${units[unit]}`;
}

/** "85 ms", "1.24 s", "12.5 s", "2 min 5 s". */
export function formatDurationMs(ms: number): string {
  const seconds = Math.max(0, ms) / 1000;
  if (seconds < 1) return `${Math.round(seconds * 1000)} ms`;
  if (seconds < 10) return `${seconds.toFixed(2)} s`;
  if (seconds < 60) return `${seconds.toFixed(1)} s`;
  const whole = Math.round(seconds);
  return `${Math.floor(whole / 60)} min ${whole % 60} s`;
}

const REASONS: Record<number, string> = {
  101: 'Switching Protocols', 200: 'OK', 201: 'Created', 202: 'Accepted', 204: 'No Content',
  206: 'Partial Content', 301: 'Moved Permanently', 302: 'Found', 303: 'See Other', 304: 'Not Modified',
  307: 'Temporary Redirect', 308: 'Permanent Redirect', 400: 'Bad Request', 401: 'Unauthorized',
  403: 'Forbidden', 404: 'Not Found', 405: 'Method Not Allowed', 408: 'Request Timeout', 409: 'Conflict',
  410: 'Gone', 413: 'Content Too Large', 415: 'Unsupported Media Type', 422: 'Unprocessable Content',
  429: 'Too Many Requests', 500: 'Internal Server Error', 501: 'Not Implemented', 502: 'Bad Gateway',
  503: 'Service Unavailable', 504: 'Gateway Timeout',
};

/** "404 Not Found", "Pending", "Failed", "Encrypted, not read". */
export function statusDescription(entry: NetworkEntry): string {
  if (entry.kind === 'tunnel') return 'Encrypted, not read';
  if (entry.state === 'failed') return 'Failed';
  if (entry.status === null) return 'Pending';
  const reason = REASONS[entry.status];
  return reason ? `${entry.status} ${reason}` : String(entry.status);
}

/** The status column of a row: "200", "Pending", "Failed", "Not decrypted". */
export function rowStatus(entry: NetworkEntry): string {
  if (entry.kind === 'tunnel') return 'Not decrypted';
  if (entry.state === 'failed') return 'Failed';
  return entry.status === null ? 'Pending' : String(entry.status);
}

export type StatusTone = 'success' | 'redirect' | 'warning' | 'error' | 'pending' | 'tunnel';

/** 2xx green, 3xx secondary, 4xx orange, 5xx and failures red, as the Mac tints them. */
export function statusTone(entry: NetworkEntry): StatusTone {
  if (entry.kind === 'tunnel') return 'tunnel';
  if (entry.state === 'failed') return 'error';
  const status = entry.status;
  if (status === null) return 'pending';
  if (status >= 500) return 'error';
  if (status >= 400) return 'warning';
  if (status >= 200 && status < 300) return 'success';
  return 'redirect';
}

/** A short name for a media type: "json", "png", "html", "javascript". Empty when unknown. */
export function typeLabel(mediaType: string | null): string {
  if (!mediaType) return '';
  const subtype = mediaType.split('/')[1] ?? mediaType;
  if (subtype.endsWith('+json')) return 'json';
  if (subtype.endsWith('+xml')) return 'xml';
  return subtype.replace(/^x-/, '').replace(/^vnd\./, '');
}

/** "14:03:27" in the viewer's time zone, or the text as it came when it is not a time. */
export function timeLabel(startedAt: string): string {
  const date = new Date(startedAt);
  if (Number.isNaN(date.getTime())) return startedAt;
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** The query of a URL as name and value pairs, decoded; empty when it has none. */
export function queryItems(url: string): NetworkHeader[] {
  const mark = url.indexOf('?');
  if (mark < 0) return [];
  const query = url.slice(mark + 1).split('#')[0];
  const decode = (part: string) => {
    try {
      return decodeURIComponent(part.replace(/\+/g, ' '));
    } catch {
      return part;
    }
  };
  return query.split('&').filter(Boolean).map((pair) => {
    const equals = pair.indexOf('=');
    return equals < 0
      ? { name: decode(pair), value: '' }
      : { name: decode(pair.slice(0, equals)), value: decode(pair.slice(equals + 1)) };
  });
}

export function isJSONType(mediaType: string | null): boolean {
  return Boolean(mediaType && (mediaType === 'application/json' || mediaType.endsWith('+json') || mediaType === 'text/json'));
}

/** JSON indented with sorted keys, as the Mac shows it, or null when the text is not JSON. */
export function prettyJSON(source: string): string | null {
  let value: unknown;
  try {
    value = JSON.parse(source);
  } catch {
    return null;
  }
  const sorted = (item: unknown): unknown => {
    if (Array.isArray(item)) return item.map(sorted);
    if (isObject(item)) {
      return Object.fromEntries(Object.keys(item).sort().map((key) => [key, sorted(item[key])]));
    }
    return item;
  };
  return JSON.stringify(sorted(value), null, 2);
}

/** How the detail shows a body. */
export type BodyView =
  | { kind: 'none'; text: string }
  | { kind: 'json' | 'text'; text: string; notes: string[] }
  | { kind: 'image'; notes: string[] }
  | { kind: 'binary'; text: string; notes: string[] };

/**
 * The body as the detail shows it, with notes for what was left out. `body` undefined means it
 * was not read; `state` says whether a missing response is still to come.
 */
export function bodyView(
  body: NetworkBody | null | undefined,
  image: NetworkImage | null,
  part: 'request' | 'response',
  state: NetworkState,
): BodyView {
  if (body === undefined || body === null) {
    if (part === 'response' && state === 'pending') return { kind: 'none', text: 'Waiting for the response…' };
    if (part === 'response' && state === 'failed') return { kind: 'none', text: 'No response' };
    return { kind: 'none', text: 'No body' };
  }
  if (body.kind === 'empty' || body.size === 0) return { kind: 'none', text: 'No body' };
  const notes: string[] = [];
  if (body.captureTruncated) notes.push(`Only the first ${formatBytes(body.size)} were captured.`);
  if (body.kind === 'image' && image) return { kind: 'image', notes };
  if (body.kind === 'text' && body.text !== null) {
    if (body.cut) notes.unshift(`Showing the first ${formatBytes(body.shownBytes)} of ${formatBytes(body.size)}.`);
    const pretty = isJSONType(body.mediaType) && !body.cut && !body.captureTruncated ? prettyJSON(body.text) : null;
    return pretty !== null ? { kind: 'json', text: pretty, notes } : { kind: 'text', text: body.text, notes };
  }
  const type = body.mediaType ?? 'an unknown type';
  return { kind: 'binary', text: `${body.size.toLocaleString('en-US')} bytes of ${type}`, notes };
}

/** True when a larger read would show more of this body. */
export function canReadMore(body: NetworkBody | null | undefined, asked: number): boolean {
  return Boolean(body && body.kind === 'text' && body.cut && asked < BODY_MAX_BYTES);
}

// MARK: Status bar and hints

/** "Capturing", "Capturing · 3G", "Paused · 3 new", "Not capturing". */
export function captureLabel(status: NetworkStatus | null, paused: boolean, newWhilePaused: number): string {
  if (paused) return newWhilePaused === 0 ? 'Paused' : `Paused · ${newWhilePaused.toLocaleString('en-US')} new`;
  if (!status?.capturing) return 'Not capturing';
  return status.conditions ? `Capturing · ${status.conditions.label}` : 'Capturing';
}

/** "12 requests", or "3 of 12" while a filter or a pause hides some. */
export function countLabel(shown: number, total: number, filtering: boolean): string {
  if (!filtering) return `${total.toLocaleString('en-US')} ${total === 1 ? 'request' : 'requests'}`;
  return `${shown.toLocaleString('en-US')} of ${total.toLocaleString('en-US')}`;
}

/** Whether to suggest relaunching an app if its traffic is missing, as the Mac does. */
export function showsRelaunchHint(status: NetworkStatus | null): boolean {
  return Boolean(status && status.capturing && status.routing === 'automatic' && !status.android && !status.seenTraffic);
}

// MARK: Conditions

export interface CustomConditions {
  latency: string;
  download: string;
  upload: string;
  failure: string;
}

/**
 * The preset the switch turns on, as the Mac's card does: 3G, which slows traffic visibly. (The
 * Wi-Fi preset adds nothing, so the proxy treats it as no conditions at all.)
 */
export function switchOnChoice(presets: NetworkPreset[]): string {
  if (presets.some((preset) => preset.id === '3g')) return '3g';
  return presets.find((preset) => preset.id !== 'off' && preset.id !== 'wifi')?.id ?? 'custom';
}

/** The pop-up's choice and the custom fields for conditions in force (`"off"` when none). */
export function conditionsChoice(status: NetworkStatus | null): { choice: string; custom: CustomConditions } {
  const custom = { latency: '', download: '', upload: '', failure: '' };
  const conditions = status?.conditions;
  if (!conditions) return { choice: 'off', custom };
  const preset = status.presets.find((p) => p.title === conditions.label);
  if (preset) return { choice: preset.id, custom };
  return {
    choice: 'custom',
    custom: {
      latency: conditions.latencyMs ? String(conditions.latencyMs) : '',
      download: conditions.downloadKbps ? String(conditions.downloadKbps) : '',
      upload: conditions.uploadKbps ? String(conditions.uploadKbps) : '',
      failure: conditions.failurePercent ? String(conditions.failurePercent) : '',
    },
  };
}

/**
 * The `network_set_conditions` arguments for a preset (or `"custom"` with `custom`) and a hosts
 * list, or an Error that says what to fix.
 */
export function conditionsArgs(choice: string, custom: CustomConditions, hosts: string): Record<string, unknown> {
  if (choice === 'off') return { preset: 'off' };
  const args: Record<string, unknown> = {};
  if (choice === 'custom') {
    const field = (value: string, name: string, max: number, key: string) => {
      const trimmed = value.trim();
      if (!trimmed) return;
      const number = Number(trimmed);
      if (!Number.isInteger(number) || number < 0 || number > max) {
        throw new Error(`${name} must be a whole number from 0 to ${max.toLocaleString('en-US')}.`);
      }
      args[key] = number;
    };
    field(custom.latency, 'Latency', 60_000, 'latency_ms');
    field(custom.download, 'Download', 10_000_000, 'download_kbps');
    field(custom.upload, 'Upload', 10_000_000, 'upload_kbps');
    field(custom.failure, 'Failure rate', 100, 'failure_percent');
    if (Object.keys(args).length === 0) throw new Error('Enter a latency, a speed or a failure rate.');
  } else {
    args.preset = choice;
  }
  const list = hosts.split(',').map((host) => host.trim()).filter(Boolean);
  if (list.length) args.hosts = list;
  return args;
}
