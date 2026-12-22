// A TCP proxy that stands for a poor link between the host and the browser page, for the
// benchmark (scripts/bench.ts): the page connects to the proxy, the proxy to the host, and the
// bytes from the host to the page are shaped on the way. Nothing is changed in what is sent: the
// protocol's encryption and framing pass through untouched.
//
// - Bursts (`holdMs`, `everyMs`): once in every `everyMs`, at a place in it drawn from a seeded
//   generator, nothing reaches the page for `holdMs`, then everything held arrives at once, as a
//   Wi-Fi link delivers after a moment of contention.
// - Bandwidth (`megabitsPerSecond`): bytes leave no faster than this, queueing behind each other.
//   The link holds a limited amount (`LINK_BUFFER_BYTES`) and then stops reading, as a full link
//   does: what the host sends beyond that waits in the host, which can then see it.
// - Delay (`delayMs`): every byte arrives this much later, in order.
// - Stalls (`stallMs`, `stallEveryMs`): like bursts, but long, as a link that stops for a moment.
// - A dropped connection (`dropAfterMs`): every connection open at that moment is cut once.
//
// Only the direction from the host to the page is shaped: what the page sends (input, acknowledgements)
// is small and its delays are a separate question.

import { createConnection, createServer } from 'node:net';
import type { Server } from 'node:net';

/** The most bytes from the host a connection holds before it stops reading more. */
const LINK_BUFFER_BYTES = 128 * 1024;

export interface LinkShape {
  holdMs?: number;
  everyMs?: number;
  megabitsPerSecond?: number;
  delayMs?: number;
  stallMs?: number;
  stallEveryMs?: number;
  dropAfterMs?: number;
  seed?: number;
}

export interface Link {
  port: number;
  /** How often bytes were held back, and for how long in all, in ms. */
  holds: number;
  heldMs: number;
  drops: number;
  /** Cuts every connection the link has accepted, once, as `dropAfterMs` does at its time. */
  drop(): void;
  close(): Promise<void>;
}

/** A repeatable generator (mulberry32), so a shaped run can be repeated. */
export function seeded(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * The windows in which the link holds bytes back, from `0` to `untilMs`: one of `holdMs` in each
 * stretch of `everyMs`, starting at a place drawn from `random` (so that holds do not fall on the
 * same phase of the stream's cadence every time).
 */
export function holdWindows(holdMs: number, everyMs: number, untilMs: number, random: () => number): Array<[number, number]> {
  const windows: Array<[number, number]> = [];
  if (!(holdMs > 0) || !(everyMs > holdMs)) return windows;
  for (let start = 0; start < untilMs; start += everyMs) {
    const from = start + random() * (everyMs - holdMs);
    windows.push([from, from + holdMs]);
  }
  return windows;
}

/** Starts the proxy on a free loopback port, forwarding to `targetPort` on this Mac. */
export async function startLink(targetPort: number, shape: LinkShape): Promise<Link> {
  const started = performance.now();
  const random = seeded(shape.seed ?? 1);
  const horizon = 3_600_000;
  const holds = [
    ...holdWindows(shape.holdMs ?? 0, shape.everyMs ?? 500, horizon, random),
    ...holdWindows(shape.stallMs ?? 0, shape.stallEveryMs ?? 10_000, horizon, random),
  ].sort((a, b) => a[0] - b[0]);
  const bytesPerMs = shape.megabitsPerSecond ? (shape.megabitsPerSecond * 1e6) / 8 / 1000 : Infinity;
  const delayMs = shape.delayMs ?? 0;
  /** Ends each open connection: both of its sockets, its timer and what it still holds. */
  const connections = new Set<() => void>();
  let closed = false;
  const link: Link = { port: 0, holds: 0, heldMs: 0, drops: 0, drop: () => {}, close: async () => {} };

  /** The end of the hold that covers `t`, or `t` itself. */
  const releaseAt = (t: number): number => {
    for (const [from, to] of holds) {
      if (from > t) break;
      if (t < to) return to;
    }
    return t;
  };

  const server: Server = createServer((client) => {
    // Accepted while the link was closing: nothing would end it later.
    if (closed) {
      client.destroy();
      return;
    }
    const upstream = createConnection({ port: targetPort, host: 'localhost' });
    client.on('data', (chunk) => upstream.write(chunk));
    // Each chunk from the host leaves at the latest of: its arrival plus the delay, the end of a
    // hold that covers that time, and the moment the bytes before it have gone at the link's rate.
    // Chunks wait in one queue per connection and leave strictly in order.
    let free = 0;
    let lastHold = -1;
    const queue: Array<{ at: number; chunk: Buffer }> = [];
    let queuedBytes = 0;
    let hostEnded = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const drain = () => {
      timer = undefined;
      const now = performance.now() - started;
      while (queue.length && queue[0].at <= now + 0.5) {
        const { chunk } = queue.shift()!;
        queuedBytes -= chunk.length;
        if (!client.destroyed) client.write(chunk);
      }
      if (queuedBytes < LINK_BUFFER_BYTES) upstream.resume();
      if (queue.length) timer = setTimeout(drain, Math.max(0, queue[0].at - now));
      else if (hostEnded) client.end();
    };
    upstream.on('data', (chunk: Buffer) => {
      const now = performance.now() - started;
      let at = now + delayMs;
      const released = releaseAt(at);
      if (released > at) {
        const hold = holds.findIndex(([from, to]) => from <= at && at < to);
        if (hold !== lastHold) {
          lastHold = hold;
          link.holds += 1;
          link.heldMs += released - at;
        }
        at = released;
      }
      if (Number.isFinite(bytesPerMs)) {
        at = Math.max(at, free);
        free = at + chunk.length / bytesPerMs;
      }
      if (queue.length) at = Math.max(at, queue[queue.length - 1].at);
      queue.push({ at, chunk });
      queuedBytes += chunk.length;
      if (queuedBytes >= LINK_BUFFER_BYTES) upstream.pause();
      if (!timer) drain();
    });
    // The host closes a connection when it has sent everything: what the link holds still arrives.
    upstream.on('close', () => {
      hostEnded = true;
      if (!queue.length) client.end();
    });
    const end = () => {
      connections.delete(end);
      if (timer) clearTimeout(timer);
      timer = undefined;
      queue.length = 0;
      client.destroy();
      upstream.destroy();
    };
    connections.add(end);
    client.on('error', end);
    upstream.on('error', end);
    client.on('close', end);
  });
  await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
  const address = server.address();
  link.port = typeof address === 'object' && address ? address.port : 0;
  let dropTimer: ReturnType<typeof setTimeout> | undefined;
  link.drop = () => {
    link.drops += 1;
    for (const end of [...connections]) end();
  };
  if (shape.dropAfterMs !== undefined) dropTimer = setTimeout(link.drop, shape.dropAfterMs);
  link.close = async () => {
    closed = true;
    if (dropTimer) clearTimeout(dropTimer);
    for (const end of [...connections]) end();
    await new Promise<void>((done) => server.close(() => done()));
  };
  return link;
}
