// Record only the app display's own loopback requests. Never retain the
// session header, pointer locations, keyboard text, response data or URLs.
import type { NetworkEntry } from '../lib/network.ts';

export class ScreenNetwork {
  entries: NetworkEntry[] = [];
  capturing = false;
  #next = 0;

  record(start: number, response: Response, length: number) {
    if (!this.capturing) return;
    this.entries.push({
      id: ++this.#next, kind: 'http', state: 'completed', method: 'POST',
      url: location.origin + '/screen', host: location.host, path: '/screen',
      status: response.status, error: null, httpVersion: null, conditions: null,
      mediaType: response.headers.get('content-type'), requestBodySize: 0, responseBodySize: length,
      startedAt: new Date(performance.timeOrigin + start).toISOString(),
      durationMs: performance.now() - start, timeToResponseMs: null,
    });
    if (this.entries.length > 500) this.entries.shift();
  }

  call(tool: string, args: Record<string, unknown>) {
    const { entries, capturing } = this;
    const recorded = entries.length;
    switch (tool) {
      case 'network_start':
      case 'network_stop':
        this.capturing = tool === 'network_start';
        return this.capturing ? 'Recording Tether display timings.' : 'Stopped capture.';
      case 'network_clear':
        this.entries = [];
        return 'Cleared display timings.';
      case 'network_status':
        return JSON.stringify({ capturing, recorded, seenTraffic: recorded > 0, routing: 'automatic' });
      case 'network_requests': {
        const requests = entries.filter(entry => entry.id > Number(args.after_id ?? 0)
          && entry.id < Number(args.before_id ?? Infinity)
          && (!args.changed_after || entry.startedAt >= String(args.changed_after)));
        return JSON.stringify({
          now: new Date().toISOString(), capturing, recorded,
          oldestId: entries[0]?.id, newestId: entries.at(-1)?.id,
          matching: requests.length, requests: requests.slice(-Number(args.limit ?? 100)),
        });
      }
      case 'network_request': {
        const entry = entries.find(item => item.id === args.id);
        if (!entry) throw new Error('This request is no longer in the capture.');
        return JSON.stringify(entry);
      }
      default: throw new Error('Only display timings are available.');
    }
  }
}
