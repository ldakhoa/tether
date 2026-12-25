// How long the page waits between attempts while its host is away.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { TestContext } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';

const nextTurn = () => new Promise<void>((resolve) => setImmediate(resolve));

/** A page whose host is away: every attempt fails at the first request until `host.up` is set. */
function harness(t: TestContext, visibilityState = 'visible') {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const host = { up: false, hangs: false };
  const sockets: Socket[] = [];
  const listeners = new Set<() => void>();
  const page = {
    visibilityState,
    addEventListener: (type: string, listener: () => void) => { if (type === 'visibilitychange') listeners.add(listener); },
    removeEventListener: (type: string, listener: () => void) => { if (type === 'visibilitychange') listeners.delete(listener); },
  };
  const show = (state: 'visible' | 'hidden') => {
    page.visibilityState = state;
    for (const listener of listeners) listener();
  };
  const incoming: object[] = [];
  class Socket {
    static OPEN = 1;
    readyState = 1;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    onclose?: () => void;
    constructor() { sockets.push(this); }
    close() { this.readyState = 3; }
    deliver(...events: object[]) {
      incoming.push(...events);
      this.onmessage?.({ data: new ArrayBuffer(0) });
    }
  }
  const client = {
    send() {}, ping() {}, sendFeedback() {}, roundTripMs: () => 2,
    takeOutgoing: () => new Uint8Array(), receive: () => incoming.splice(0), free() {},
  };
  const protocol = { Client: { connect: () => client }, protocolVersion: () => 5 };
  const connection = new Connection(protocol as never, { host: () => ({}), renameHost() {}, forgetHost() {} } as never);
  const globals = { document: page, WebSocket: Socket, location: { protocol: 'https:', host: 'example.com' } };
  for (const [key, value] of Object.entries(globals)) {
    const saved = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => {
      if (saved) Object.defineProperty(globalThis, key, saved);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  const tries: number[] = [];
  t.mock.method(globalThis, 'fetch', (_url: string, { signal }: RequestInit) => {
    tries.push(Date.now());
    if (host.hangs) {
      return new Promise((_, reject) => signal!.addEventListener('abort', () => reject(new TypeError('aborted'))));
    }
    return host.up ? Promise.resolve({ ok: true, json: async () => ({ hostId: 'host' }) })
      : Promise.reject(new TypeError('refused'));
  });
  t.after(() => connection.leave());
  /** Lets time pass in small steps, so that each failed attempt can schedule the next. */
  const pass = async (ms: number) => {
    for (let passed = 0; passed < ms; passed += 100) {
      t.mock.timers.tick(100);
      await nextTurn();
    }
  };
  const start = async () => {
    connection.start();
    await nextTurn();
  };
  const gaps = () => tries.slice(1).map((time, i) => time - tries[i]);
  /** The wait the page announces, which its countdown shows. */
  const announced = () => connection.state.retryAt! - Date.now();
  return { connection, host, sockets, listeners, show, tries, gaps, pass, start, announced };
}

for (const [random, expected] of [[0, [800, 1600, 2000, 2000]], [0.5, [1000, 2000, 2500, 2500]], [1, [1200, 2400, 3000, 3000]]] as const) {
  test(`a visible page waits no longer than 3 s, with jitter (random ${random})`, async (t) => {
    t.mock.method(Math, 'random', () => random);
    const { start, pass, gaps } = harness(t);
    await start();
    await pass(30_000);
    assert.deepEqual(gaps().slice(0, 4), expected);
    assert.ok(gaps().slice(4).every((gap) => gap === expected[3]));
  });
}

test('a hidden page keeps the long waits', async (t) => {
  const { start, pass, gaps } = harness(t, 'hidden');
  await start();
  await pass(120_000);
  assert.deepEqual(gaps(), [1000, 2000, 4000, 8000, 15000, 30000, 30000, 30000]);
});

test('after 10 minutes without an answer the waits grow to 10 s, until the page is asked to try again', async (t) => {
  t.mock.method(Math, 'random', () => 1);
  const { connection, start, pass, gaps, tries, show, announced } = harness(t);
  await start();
  await pass(9 * 60_000);
  assert.ok(gaps().every((gap) => gap <= 3000));
  await pass(2 * 60_000);
  assert.equal(gaps().at(-1), 10_000);
  // Try Now, and the browser's online event, which calls the same.
  connection.retryNow();
  await nextTurn();
  assert.equal(announced(), 3000);
  await pass(11 * 60_000);
  assert.equal(gaps().at(-1), 10_000);
  // Looking at the page again starts the 10 minutes anew too.
  show('hidden');
  show('visible');
  const before = tries.length;
  await pass(20_000);
  assert.ok(gaps().slice(before).every((gap) => gap <= 3000));
});

test('a waiting page tries at once when it is shown, and says so', async (t) => {
  const { connection, host, sockets, start, pass, show, tries } = harness(t, 'hidden');
  await start();
  await pass(40_000);
  assert.equal(connection.state.name, 'waiting');
  host.up = true;
  const before = tries.length;
  show('visible');
  assert.equal(connection.state.name, 'connecting');
  await nextTurn();
  assert.equal(tries.length, before + 1);
  assert.equal(sockets.length, 1);
});

test('showing the page starts no second attempt while one is running', async (t) => {
  const { host, start, pass, show, tries, connection } = harness(t, 'hidden');
  host.hangs = true;
  await start();
  await pass(5000);
  show('visible');
  show('hidden');
  show('visible');
  assert.equal(tries.length, 1);
  assert.equal(connection.state.name, 'connecting');
});

test('switching tabs quickly starts at most one attempt a second', async (t) => {
  const { start, pass, show, tries, announced } = harness(t, 'hidden');
  await start();
  for (let i = 0; i < 30; i += 1) {
    show('hidden');
    show('visible');
    assert.ok(announced() <= 1000);
    await pass(100);
  }
  assert.ok(tries.length >= 3 && tries.length <= 4, `${tries.length} attempts in 3 s`);
  assert.ok(tries.slice(1).every((time, i) => time - tries[i] >= 1000));
});

test('a refusal that retrying cannot fix stays final when the page is shown or asked to try', async (t) => {
  const { connection, host, sockets, start, pass, show, tries } = harness(t);
  host.up = true;
  await start();
  sockets[0].deliver({ type: 'rejected', reason: 'versionMismatch', minVersion: 9, maxVersion: 9 });
  assert.equal(connection.state.name, 'failed');
  show('hidden');
  show('visible');
  connection.retryNow();
  await pass(60_000);
  assert.equal(connection.state.name, 'failed');
  assert.equal(tries.length, 1);
});

test('a host that answers and loses every session is asked less and less often', async (t) => {
  t.mock.method(Math, 'random', () => 0.5);
  const { host, sockets, start, pass, announced } = harness(t);
  await start();
  // Away for a while first: those tries must not count against the host once it answers.
  await pass(60_000);
  host.up = true;
  const waits: number[] = [];
  for (let i = 0; i < 7; i += 1) {
    const opened = sockets.length;
    while (sockets.length === opened) await pass(100);
    sockets.at(-1)!.deliver({ type: 'established', version: 5 });
    sockets.at(-1)!.onclose!();
    waits.push(announced());
  }
  assert.deepEqual(waits, [1000, 2000, 4000, 8000, 15000, 30000, 30000]);
  // A session that lasts is trusted again: the next drop reconnects at once.
  const opened = sockets.length;
  while (sockets.length === opened) await pass(100);
  sockets.at(-1)!.deliver({ type: 'established', version: 5 }, ...Array.from({ length: 5 }, () => ({ type: 'pong' })));
  sockets.at(-1)!.onclose!();
  assert.equal(announced(), 0);
});

test('a removed pairing stops the attempts', async (t) => {
  const { connection, host, sockets, start, pass, show, tries } = harness(t);
  host.up = true;
  await start();
  sockets[0].deliver({ type: 'established', version: 5 }, { type: 'goodbye', reason: 'revoked' });
  show('visible');
  await pass(60_000);
  assert.equal(connection.state.name, 'needsPairing');
  assert.equal(tries.length, 1);
});

test('a page that has left no longer follows visibility', async (t) => {
  const { connection, start, pass, show, tries, listeners } = harness(t);
  await start();
  assert.equal(listeners.size, 1);
  connection.leave();
  assert.equal(listeners.size, 0);
  show('visible');
  await pass(60_000);
  assert.equal(tries.length, 1);
});
