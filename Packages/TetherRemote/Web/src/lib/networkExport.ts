// What the Network tab copies and saves: a request's URL and headers as text, one body as a file
// and the requests shown as a HAR file, all made in the browser from what `network_request`
// sends. Tether's `network_export_har` tool is not used because it writes its file on the Mac;
// the HAR here follows the same layout (HAR 1.2, Tether's own `_id`, `_kind`, `_error` and
// `_truncated` fields), with bodies cut at the size the page may read.

import { isJSONType, queryItems } from './network.ts';
import type { NetworkBody, NetworkDetail, NetworkEntry, NetworkHeader, NetworkImage } from './network.ts';
import { safeFileName } from './saving.ts';

/** "Name: value", as Copy Header puts it. */
export function headerLine(header: NetworkHeader): string {
  return `${header.name}: ${header.value}`;
}

/** Every header, one "Name: value" per line, as Copy All Headers puts them. */
export function headerLines(headers: readonly NetworkHeader[]): string {
  return headers.map(headerLine).join('\n');
}

const EXTENSIONS: Record<string, string> = {
  'text/plain': 'txt',
  'text/html': 'html',
  'text/css': 'css',
  'text/csv': 'csv',
  'text/javascript': 'js',
  'application/javascript': 'js',
  'text/xml': 'xml',
  'application/xml': 'xml',
  'application/pdf': 'pdf',
  'application/x-www-form-urlencoded': 'txt',
  'image/png': 'png',
  'image/jpeg': 'jpg',
  'image/gif': 'gif',
  'image/webp': 'webp',
  'image/heic': 'heic',
  'image/svg+xml': 'svg',
};

/** The bare media type of a Content-Type value, lowercased: "application/json". */
function bareType(mediaType: string | null | undefined): string {
  return (mediaType ?? '').split(';')[0].trim().toLowerCase();
}

/** "json" for JSON, the usual extension for other known types, else null (the Mac's rule). */
export function fileExtension(mediaType: string | null | undefined): string | null {
  const type = bareType(mediaType);
  if (!type) return null;
  if (isJSONType(type)) return 'json';
  if (EXTENSIONS[type]) return EXTENSIONS[type];
  if (type.endsWith('+xml')) return 'xml';
  return null;
}

/** "response.json": the part and the body's type, or ".bin" when the type is unknown, as on the Mac. */
export function bodyFileName(part: 'request' | 'response', mediaType: string | null | undefined): string {
  return `${part}.${fileExtension(mediaType) ?? 'bin'}`;
}

/** What Save Body… writes, or null when the page has nothing it can save for this body. */
export function savedBody(
  body: NetworkBody | null | undefined,
  image: NetworkImage | null,
): { bytes: Uint8Array | string; type: string; cut: boolean } | null {
  if (!body || body.kind === 'empty') return null;
  if (body.kind === 'image' && image) {
    return { bytes: image.data, type: image.mimeType, cut: false };
  }
  if (body.text === null) return null;
  return {
    bytes: body.text,
    type: bareType(body.mediaType) || 'text/plain',
    cut: body.cut || body.captureTruncated,
  };
}

/** The HAR file's name for the requests of `deviceName`, as the Mac suggests it. */
export function harFileName(deviceName: string): string {
  return safeFileName(`${deviceName.replace(/[\\/]+/g, ' ')}.har`, 'Requests.har');
}

const REASONS: Record<number, string> = {
  100: 'Continue', 101: 'Switching Protocols', 200: 'OK', 201: 'Created', 202: 'Accepted',
  204: 'No Content', 206: 'Partial Content', 301: 'Moved Permanently', 302: 'Found',
  303: 'See Other', 304: 'Not Modified', 307: 'Temporary Redirect', 308: 'Permanent Redirect',
  400: 'Bad Request', 401: 'Unauthorized', 403: 'Forbidden', 404: 'Not Found',
  405: 'Method Not Allowed', 408: 'Request Timeout', 409: 'Conflict', 410: 'Gone',
  413: 'Payload Too Large', 415: 'Unsupported Media Type', 422: 'Unprocessable Entity',
  429: 'Too Many Requests', 500: 'Internal Server Error', 501: 'Not Implemented',
  502: 'Bad Gateway', 503: 'Service Unavailable', 504: 'Gateway Timeout',
};

function headerValue(headers: readonly NetworkHeader[], name: string): string {
  const wanted = name.toLowerCase();
  return headers.find((header) => header.name.toLowerCase() === wanted)?.value ?? '';
}

function base64(bytes: Uint8Array): string {
  let binary = '';
  for (let index = 0; index < bytes.length; index += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(index, index + 0x8000));
  }
  return btoa(binary);
}

/** A body's HAR text and encoding: its text, or base64 for an image, or nothing. */
function harBody(body: NetworkBody | null | undefined, image: NetworkImage | null): { text?: string; encoding?: string } {
  if (body?.kind === 'image' && image) return { text: base64(image.data), encoding: 'base64' };
  if (body?.text) return { text: body.text };
  return {};
}

function harEntry(entry: NetworkEntry, detail: NetworkDetail | null): Record<string, unknown> {
  const version = entry.httpVersion ?? 'HTTP/1.1';
  const requestHeaders = detail?.requestHeaders ?? [];
  const responseHeaders = detail?.responseHeaders ?? [];
  const total = Math.max(0, entry.durationMs ?? 0);
  const wait = entry.timeToResponseMs ?? -1;
  const receive = entry.durationMs !== null && entry.timeToResponseMs !== null
    ? Math.max(0, entry.durationMs - entry.timeToResponseMs)
    : -1;

  const request: Record<string, unknown> = {
    method: entry.kind === 'tunnel' ? 'CONNECT' : entry.method,
    url: entry.url,
    httpVersion: version,
    cookies: [],
    headers: requestHeaders.map(({ name, value }) => ({ name, value })),
    queryString: queryItems(entry.url).map(({ name, value }) => ({ name, value })),
    headersSize: -1,
    bodySize: entry.requestBodySize,
  };
  if (entry.requestBodySize > 0) {
    request.postData = {
      mimeType: headerValue(requestHeaders, 'content-type'),
      ...harBody(detail?.requestBody, detail?.requestImage ?? null),
    };
  }
  const content: Record<string, unknown> = {
    size: entry.responseBodySize,
    mimeType: headerValue(responseHeaders, 'content-type'),
    ...harBody(detail?.responseBody, detail?.responseImage ?? null),
  };
  const result: Record<string, unknown> = {
    startedDateTime: entry.startedAt,
    time: total,
    request,
    response: {
      status: entry.status ?? 0,
      statusText: entry.status !== null ? REASONS[entry.status] ?? '' : '',
      httpVersion: version,
      cookies: [],
      headers: responseHeaders.map(({ name, value }) => ({ name, value })),
      content,
      redirectURL: headerValue(responseHeaders, 'location'),
      headersSize: -1,
      bodySize: entry.status !== null ? entry.responseBodySize : -1,
    },
    cache: {},
    timings: { send: 0, wait: Math.max(0, wait), receive },
    _id: entry.id,
    _kind: entry.kind,
  };
  if (entry.error) result._error = entry.error;
  if (entry.conditions) {
    result.comment = `Network conditions applied: ${entry.conditions}`;
    result._networkConditions = entry.conditions;
  }
  const bodies = [detail?.requestBody, detail?.responseBody];
  if (!detail || bodies.some((body) => body && (body.cut || body.captureTruncated || (body.kind === 'binary' && body.size > 0)))) {
    result._truncated = true;
  }
  return result;
}

/**
 * A HAR 1.2 document for `requests` (oldest first, as the file lists them), each with the detail
 * the page read for it, or null when it could not read one (the entry then has no headers or
 * bodies and is marked `_truncated`).
 */
export function harDocument(
  requests: ReadonlyArray<{ entry: NetworkEntry; detail: NetworkDetail | null }>,
  version = '',
): Record<string, unknown> {
  const ordered = [...requests].sort((a, b) => a.entry.id - b.entry.id);
  return {
    log: {
      version: '1.2',
      creator: { name: 'Tether', version },
      entries: ordered.map(({ entry, detail }) => harEntry(entry, detail)),
    },
  };
}

/** Runs `work` on every item, at most `limit` at a time, keeping the results in order. */
export async function mapLimit<T, R>(items: readonly T[], limit: number, work: (item: T) => Promise<R>): Promise<R[]> {
  const results = new Array<R>(items.length);
  let next = 0;
  const lanes = Array.from({ length: Math.max(1, Math.min(limit, items.length)) }, async () => {
    while (next < items.length) {
      const index = next;
      next += 1;
      results[index] = await work(items[index]);
    }
  });
  await Promise.all(lanes);
  return results;
}
