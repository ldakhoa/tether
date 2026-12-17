// A stream that has stopped for a reason the page can see reads "Stalled", not "Idle" as a still
// screen does.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import { UNANSWERED_PINGS, UNDRAWN_MS, pictureActivity, stall } from '../../Web/src/lib/sessionStatus.ts';

test('a silent host and a picture nobody drew are stalls, and a still screen is not', () => {
  assert.equal(stall({ unansweredPings: 0, undrawnMs: 0 }), null);
  assert.equal(stall({ unansweredPings: UNANSWERED_PINGS - 1, undrawnMs: UNDRAWN_MS - 1 }), null);
  assert.equal(stall({ unansweredPings: UNANSWERED_PINGS, undrawnMs: 0 }), 'host');
  assert.equal(stall({ unansweredPings: 0, undrawnMs: UNDRAWN_MS }), 'picture');
  assert.equal(pictureActivity(0), 'Idle');
  assert.equal(pictureActivity(0, 'host'), 'Stalled');
  assert.equal(pictureActivity(60, 'picture'), 'Stalled');
});

test('the connection counts the pings its host has not answered', async (t) => {
  let opened!: (socket: Socket) => void;
  const opening = new Promise<Socket>((resolve) => { opened = resolve; });
  class Socket {
    static OPEN = 1;
    readyState = Socket.OPEN;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    constructor() { opened(this); }
    send() {}
    close() {}
  }
  const saved = new Map<string, PropertyDescriptor | undefined>();
  const globals = {
    WebSocket: Socket,
    location: { protocol: 'https:', host: 'example.com' },
    window: new EventTarget(),
    document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
  };
  for (const [key, value] of Object.entries(globals)) {
    saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
  }
  t.mock.method(globalThis, 'fetch', async () => ({
    ok: true,
    json: async () => ({ hostId: 'test-host', versions: { min: 1, max: 5 } }),
  }) as unknown as Response);
  const events: Array<Record<string, unknown>> = [];
  let pings = 0;
  const client = {
    send() {},
    receive: () => events.splice(0),
    takeOutgoing: () => new Uint8Array(),
    free() {},
    ping() { pings += 1; },
    sendFeedback() {},
  };
  const connection = new Connection({ Client: { connect: () => client }, protocolVersion: () => 5 } as never, {
    host: () => ({ hostId: 'test-host' }),
    renameHost() {},
  } as never);
  try {
    connection.start();
    const socket = await opening;
    const deliver = (event: Record<string, unknown>) => {
      events.push(event);
      socket.onmessage?.({ data: new ArrayBuffer(0) });
    };
    t.mock.timers.enable({ apis: ['setTimeout'] });
    deliver({ type: 'established', version: 5 });
    // The first pings go close together and are not counted against the host.
    for (let i = 0; i < 5; i += 1) t.mock.timers.tick(100);
    assert.equal(pings, 5);
    assert.equal(connection.unansweredPings(), 0);
    for (let i = 0; i < UNANSWERED_PINGS; i += 1) t.mock.timers.tick(1000);
    assert.equal(connection.unansweredPings(), UNANSWERED_PINGS);
    deliver({ type: 'pong' });
    assert.equal(connection.unansweredPings(), 0);
  } finally {
    t.mock.timers.reset();
    connection.leave();
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete (globalThis as Record<string, unknown>)[key];
    }
  }
});
