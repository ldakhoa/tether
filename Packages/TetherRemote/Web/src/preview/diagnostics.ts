import { inspectorTabs, type LogEntry } from '../lib/tools.ts';
import type { NetworkEntry } from '../lib/network.ts';

// Browser capabilities are local. Do not advertise device tools or create a pairing.
export const previewTabs = inspectorTabs(['settings', 'apps', 'logs', 'network', 'review'], { hasSelection: true });

export type LogLevel = 'debug' | 'info' | 'notice' | 'error' | 'fault';
export type LogEvent = (message: string, level?: LogLevel) => void;

export function previewEvent(message: string, level: LogLevel = 'info', now = new Date()): LogEntry {
  const time = now.toISOString();
  const process = 'Tether';
  return {
    time, level, message, process, pid: undefined, subsystem: undefined,
    text: [time, process, level, message].join(' '),
  };
}

export function recentEvents(lines: LogEntry[], minimum: string, seconds: number, now: number) {
  const levels = ['debug', 'info', 'notice', 'error', 'fault'];
  const cutoff = now - 1000 * seconds;
  return lines.filter(line => !line.note && Date.parse(line.time) >= cutoff
    && levels.indexOf(line.level) >= levels.indexOf(minimum));
}

type Timing = Pick<PerformanceResourceTiming, 'name' | 'startTime' | 'responseStart' | 'duration'
  | 'encodedBodySize' | 'nextHopProtocol'> & { responseStatus?: number; contentType?: string; initiatorType?: string };

// Only report resources belonging to the outer Tether page. Discard queries, fragments
// and any other host's routes. The sandbox cannot supply device proxy or console data.
export function previewRequest(entry: Timing, id: number, origin: string, timeOrigin: number): NetworkEntry | null {
  let url: URL;
  try { url = new URL(entry.name); } catch { return null; }
  const path = url.pathname.replace(/^\/builds\/[a-f0-9]{64}\/simulator$/, '/simulator');
  if (url.origin !== origin || !(path === '/preview.json' || path === '/simulator' || path === '/reviews'
    || /^\/assets\/[\w.-]+$/.test(path))) return null;
  // Tether probes a build with fetch(HEAD) before setting the iframe's src.
  const install = path === '/simulator' && entry.initiatorType === 'fetch';
  const method = path === '/reviews' ? 'POST' : install ? 'HEAD' : 'GET';
  return {
    id, kind: 'http', state: 'completed', method, url: origin + path, host: url.host, path,
    status: entry.responseStatus || null, httpVersion: entry.nextHopProtocol || null,
    mediaType: entry.contentType || null, error: null, conditions: null,
    requestBodySize: 0, responseBodySize: entry.encodedBodySize,
    startedAt: new Date(timeOrigin + entry.startTime).toISOString(), durationMs: entry.duration,
    timeToResponseMs: entry.responseStart > 0 ? Math.max(0, entry.responseStart - entry.startTime) : null,
  };
}
