// The page under a fleet hub: what it says when it and Tether on a Mac share no protocol version,
// and how it keeps one Mac from reaching what the browser keeps for another, since every Mac
// shares the hub's origin there.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { Connection, sessionEndedMessage, unreachableMessage, versionsMessage } from '../../Web/src/lib/connection.ts';
import { RemoteRequestError } from '../../Web/src/types.ts';
import { Credentials } from '../../Web/src/lib/credentials.ts';
import { HostUnreachable, loadConfig, streamLongSide } from '../../Web/src/lib/transport.ts';

test('a resumed connection does not publish or subscribe before the encrypted host confirms the exact session', async context => {
  const sent: unknown[] = [];
  const reports: string[] = [];
  let events: unknown[] = [];
  let socket: Socket | undefined;
  class Socket {
    static OPEN = 1;
    readyState = Socket.OPEN;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    constructor() { socket = this; }
    close() {}
  }
  for (const [key, value] of Object.entries({ WebSocket: Socket, location: new URL('https://hub.test/h/studio/') })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    context.after(() => {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  context.mock.method(globalThis, 'fetch', async () => Response.json({ hostId: 'studio', fleetHub: true, versions: { min: 1, max: 13 } }));
  const client = { send: (message: unknown) => sent.push(message), receive: () => events.splice(0),
    takeOutgoing: () => new Uint8Array(), free() {}, ping() {} };
  const connection = new Connection({ protocolVersion: () => 13, Client: { connect: () => client } } as never,
    { host: () => ({ hostId: 'studio' }), renameHost() {} } as never);
  context.after(() => connection.leave());
  const target = { deviceId: 'A', sessionId: 'D49108EF-FEA6-4373-B131-ACC54B45E469' };
  connection.resumeTarget = target;
  for (const type of ['established', 'deviceSessions', 'sessionLinks']) connection.on(type, () => reports.push(type));
  const deliver = (...batch: unknown[]) => {
    events = batch;
    socket?.onmessage?.({ data: new ArrayBuffer(0) });
  };
  for (const result of ['older', 'failed', 'done']) {
    sent.length = 0;
    connection.start();
    await new Promise(resolve => setTimeout(resolve, 0));
    deliver({ type: 'established', version: result === 'older' ? 12 : 13 }, { type: 'deviceSessions' }, { type: 'sessionLinks' });
    assert.equal(connection.isConnected, false);
    assert.equal(connection.send({ type: 'showDevices', deviceIds: ['A'] }), false);
    assert.deepEqual(reports, []);
    if (result === 'older') {
      assert.equal(connection.state.name, 'failed');
      assert.deepEqual(sent, []);
      continue;
    }
    assert.deepEqual(sent, [{ type: 'resumeSession', requestId: 0, ...target }]);
    deliver({ type: 'reply', requestId: 0, result: { type: result } });
    assert.equal(connection.isConnected, result === 'done');
    assert.deepEqual(reports, result === 'done' ? ['established', 'deviceSessions', 'sessionLinks'] : []);
    assert.equal(sent.length, result === 'done' ? 2 : 1);
  }
  const request = connection.request(requestId => ({ type: 'callTool', requestId, tool: 'watch_app_logs' }));
  const { requestId } = sent.at(-1) as { requestId: number };
  deliver({ type: 'reply', requestId, result: { type: 'failed', code: 'busy', message: 'Wait a moment.' } });
  await assert.rejects(request, error => error instanceof RemoteRequestError && error.code === 'busy' && error.message === 'Wait a moment.');
});

test('served by Tether, a reload or a newer Tether is the cure', () => {
  for (const host of [{ min: 9, max: 12 }, { min: 1, max: 1 }]) {
    const message = versionsMessage(7, host, false);
    assert.match(message, /Reload the page/);
    assert.match(message, /update Tether/);
  }
});

test('under a fleet hub, the side that is behind is named, and who can update it', () => {
  const pageBehind = versionsMessage(7, { min: 9, max: 12 }, true);
  assert.match(pageBehind, /newer than the fleet hub’s copy of this page/);
  assert.match(pageBehind, /whoever runs the hub/);
  assert.doesNotMatch(pageBehind, /Reload/);
  const macBehind = versionsMessage(7, { min: 1, max: 1 }, true);
  assert.match(macBehind, /Update Tether on this Mac/);
  assert.doesNotMatch(macBehind, /Reload/);
});

test('the page is the hub’s copy only when config.json says so', async (t) => {
  const answers = [
    { hostId: 'host-a', hostName: 'Studio Mac', versions: { min: 1, max: 7 }, fleetHub: true },
    { hostId: 'host-a', hostName: 'Studio Mac', versions: { min: 1, max: 7 } },
    { hostId: 'host-a', fleetHub: 'yes' },
  ];
  const asked: string[] = [];
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  globalThis.fetch = (async (address: URL | string) => {
    asked.push(String(address));
    return new Response(JSON.stringify(answers.shift()), { headers: { 'content-type': 'application/json' } });
  }) as typeof fetch;
  const hub = await loadConfig('https://fleet.example.com/h/studio-mac/?device=A');
  assert.equal(hub.fleetHub, true);
  assert.deepEqual(hub.versions, { min: 1, max: 7 });
  // Filed under the Mac's folder on the hub, which the Mac cannot choose.
  assert.equal(hub.storageKey, '/h/studio-mac/host-a');
  const own = await loadConfig('http://localhost:52800/');
  assert.equal(own.fleetHub, false);
  assert.equal(own.storageKey, 'host-a');
  assert.equal((await loadConfig('http://localhost:52800/')).fleetHub, false);
  assert.deepEqual(asked, [
    'https://fleet.example.com/h/studio-mac/config.json',
    'http://localhost:52800/config.json',
    'http://localhost:52800/config.json',
  ]);
});

test('QA and capture require explicit support for a signed-in Fleet member', async (t) => {
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  const page = 'https://fleet.example.com/h/studio/';
  const base = { hostId: 'mac', fleetHub: true, fleetMember: 'alex' };
  const read = async (extra: object) => {
    globalThis.fetch = async () => Response.json({ ...base, ...extra });
    const { fleetQA, fleetCapture } = await loadConfig(page);
    return [fleetQA, fleetCapture];
  };
  assert.deepEqual(await read({}), [undefined, undefined]);
  assert.deepEqual(await read({ fleetCapture: 'yes', fleetQA: 1 }), [undefined, undefined]);
  assert.deepEqual(await read({ fleetHub: false, fleetQA: true, fleetCapture: true }), [undefined, undefined]);
  assert.deepEqual(await read({ fleetMember: '', fleetQA: true, fleetCapture: true }), [undefined, undefined]);
  assert.deepEqual(await read({ fleetQA: true }), [true, undefined]);
  assert.deepEqual(await read({ fleetCapture: true }), [undefined, true]);
});

test('only a fleet can set a positive recording threshold within the supported range', async context => {
  const page = 'https://fleet.example.com/h/studio/';
  let body: Record<string, unknown> = {};
  context.mock.method(globalThis, 'fetch', async () => Response.json({ hostId: 'mac', ...body }));
  const mib = 1024 * 1024;
  for (const value of [0, -1, 0.5, '64000', null, undefined, 2048 * mib + 1]) {
    body = { fleetHub: true, fleetMaxRecordingBytes: value };
    assert.equal((await loadConfig(page)).fleetMaxRecordingBytes, undefined);
  }
  for (const value of [64000, 64 * mib, 1024 * mib, 2048 * mib]) {
    body = { fleetHub: true, fleetMaxRecordingBytes: value };
    assert.equal((await loadConfig(page)).fleetMaxRecordingBytes, value);
  }
  body = { fleetHub: false, fleetMaxRecordingBytes: 64 * mib };
  assert.equal((await loadConfig(page)).fleetMaxRecordingBytes, undefined);
});

test('fleet stream limits use only known link classes and validated size overrides', async (context) => {
  const page = 'https://fleet.example.com/h/studio/';
  let body: Record<string, unknown> = {};
  context.mock.method(globalThis, 'fetch', async () => Response.json({ hostId: 'mac', ...body }));
  for (const [link, expected] of [['lan', 1280], ['local', 2400], ['external', 1000], ['unknown', 2400], [null, 2400]]) {
    body = { fleetHub: true, fleetVideoLink: link };
    const config = await loadConfig(page);
    assert.equal(streamLongSide(config, 'ios', 2400), expected);
    assert.equal(streamLongSide(config, 'ios', 0), expected === 2400 ? 0 : expected);
    assert.equal(streamLongSide(config, 'android', 576), 576);
  }
  body = { fleetVideoLink: 'external', streamSizes: { external: 800 } };
  const direct = await loadConfig(page);
  assert.equal(direct.fleetVideoLink, undefined);
  assert.equal(streamLongSide(direct, 'ios', 2400), 2400);
  assert.equal(streamLongSide(null, undefined, 576), 576);
  body = { fleetHub: true, fleetVideoLink: 'external', streamSizes: {
    all: -1, ios: '512', android: 800.5, lan: 16385, external: 159, other: 600,
  } };
  const invalid = await loadConfig(page);
  assert.equal(invalid.streamSizes, undefined);
  assert.equal(streamLongSide(invalid, 'ios', 2400), 1000);
  assert.equal(streamLongSide(invalid, 'ios', 0), 1000);
  body.streamSizes = { ios: 0, android: 16384, all: 801, external: 160, lan: 0, other: 600 };
  const tuned = await loadConfig(page);
  assert.deepEqual(tuned.streamSizes, { ios: 0, android: 16384, all: 800, external: 160, lan: 0 });
  assert.equal(streamLongSide(tuned, 'ios', 2400), 2400);
  assert.equal(streamLongSide(tuned, 'ipadOs', 1800), 1800);
  assert.equal(streamLongSide(tuned, 'ipadOs', 0), 0);
  assert.equal(streamLongSide(tuned, 'watchOs', 0), 800);
  assert.equal(streamLongSide(tuned, 'android', 2200), 2200);
  assert.equal(streamLongSide(tuned, 'watchOs', 1400), 800);
  assert.equal(streamLongSide(tuned, undefined, 576), 576);
  body.streamSizes = { external: 0, lan: 500 };
  assert.equal(streamLongSide(await loadConfig(page), 'android', 2400), 2400);
  body.fleetVideoLink = 'lan';
  assert.equal(streamLongSide(await loadConfig(page), 'android', 2400), 500);
  assert.equal(streamLongSide(await loadConfig(page), 'ios', 0), 500);
  body.streamSizes = { all: 0, lan: 500 };
  assert.equal(streamLongSide(await loadConfig(page), 'ios', 2400), 2400);
});

test('two accounts on the same browser never select each other’s saved pairing', async (t) => {
  const original = globalThis.fetch;
  t.after(() => { globalThis.fetch = original; });
  const page = 'https://fleet.example.com/h/studio/';
  const memberKey = async (fleetMember: string) => {
    globalThis.fetch = (async () => Response.json({ fleetHub: true, fleetMember, hostId: 'mac' })) as typeof fetch;
    return (await loadConfig(page)).storageKey;
  };
  assert.equal(await memberKey('m_first'), '/h/studio/m_first/mac');
  assert.notEqual(await memberKey('m_first'), await memberKey('m_second'));
  let serial = 0;
  const credentials = new Credentials(() => keys(++serial), memoryStorage());
  const first = credentials.forMember('m_first');
  const second = credentials.forMember('m_second');
  assert.notEqual(first.clientId, second.clientId);
  assert.notDeepEqual(first.privateKey, second.privateKey);
  assert.deepEqual(credentials.forMember('m_first').privateKey, first.privateKey);
});

test('a Mac away from its hub is named so, in the hub’s words, and a plain failure keeps its status', async (t) => {
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  globalThis.fetch = (async () => new Response(JSON.stringify({ error: 'This Mac is not connected to the hub right now.' }),
    { status: 503, headers: { 'content-type': 'application/json' } })) as typeof fetch;
  await assert.rejects(loadConfig('https://fleet.example.com/h/studio-mac/'), (error: unknown) =>
    error instanceof HostUnreachable && error.message === 'This Mac is not connected to the hub right now.');
  globalThis.fetch = (async () => new Response('Bad gateway', { status: 502 })) as typeof fetch;
  await assert.rejects(loadConfig('http://localhost:52800/'), (error: unknown) =>
    !(error instanceof HostUnreachable) && /could not read its settings \(HTTP 502\)/.test((error as Error).message));
});

function memoryStorage() {
  const items = new Map<string, string>();
  return {
    items,
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => { items.set(key, value); },
  };
}

function keys(seed: number) {
  return {
    clientId: `client-${seed}`,
    privateKey: new Uint8Array(32).fill(seed),
    publicKey: new Uint8Array(32).fill(seed + 1),
  };
}

test('keeps a pairing filed under its key and reads pairings stored before keys', () => {
  const storage = memoryStorage();
  const credentials = new Credentials(() => keys(1), storage);
  const studio = { hostId: 'host-a', hostName: 'Studio Mac', hostPublicKey: new Uint8Array(32).fill(7) };
  credentials.rememberHost(studio, '/h/studio-mac/host-a');
  credentials.rememberHost({ ...studio, hostName: 'Other Mac', hostPublicKey: new Uint8Array(32).fill(9) },
    '/h/other-mac/host-a');
  credentials.forgetHost('/h/other-mac/host-a');
  credentials.renameHost('/h/other-mac/host-a', 'Renamed');
  assert.deepEqual(new Credentials(() => keys(2), storage).host('/h/studio-mac/host-a'), studio);
  assert.equal(credentials.host('/h/other-mac/host-a'), null);

  // A pairing stored by an earlier version, under the host id alone.
  const earlier = memoryStorage();
  earlier.items.set('tether.remote.v1', JSON.stringify({
    clientId: 'client-1', clientName: 'Chrome on macOS', privateKey: 'AQ==', publicKey: 'Ag==',
    hosts: { 'host-a': { name: 'Studio Mac', publicKey: 'Bw==' } },
  }));
  const host = new Credentials(() => keys(3), earlier).host('host-a');
  assert.equal(host?.hostId, 'host-a');
  assert.equal(host?.hostName, 'Studio Mac');
});

test('a Mac under a fleet hub that claims another Mac’s host id reaches only its own pairing', async (t) => {
  const storage = memoryStorage();
  const credentials = new Credentials(() => keys(1), storage);
  const studio = { hostId: 'host-a', hostName: 'Studio Mac', hostPublicKey: new Uint8Array(32).fill(7) };
  credentials.rememberHost(studio, '/h/studio-mac/host-a');

  // The page opened at the other Mac's folder, which says it is host-a.
  const saved = new Map<string, PropertyDescriptor | undefined>();
  const sockets: Array<{ onmessage?: (event: { data: ArrayBuffer }) => void; onopen?: () => void }> = [];
  class Socket {
    static OPEN = 1;
    readyState = 1;
    binaryType = 'arraybuffer';
    onmessage?: (event: { data: ArrayBuffer }) => void;
    onopen?: () => void;
    onclose?: () => void;
    constructor() { sockets.push(this); }
    send() {}
    close() {}
  }
  const globals: Record<string, unknown> = {
    WebSocket: Socket,
    document: Object.assign(new EventTarget(), {
      baseURI: 'https://fleet.example.com/h/other-mac/', visibilityState: 'visible',
    }),
    location: { protocol: 'https:', host: 'fleet.example.com', href: 'https://fleet.example.com/h/other-mac/' },
    window: new EventTarget(),
    fetch: async () => new Response(JSON.stringify({
      hostId: 'host-a', hostName: 'Studio Mac', versions: { min: 1, max: 7 }, fleetHub: true,
    })),
  };
  for (const [key, value] of Object.entries(globals)) {
    saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
  }
  t.after(() => {
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete (globalThis as Record<string, unknown>)[key];
    }
  });

  const events: Array<Record<string, unknown>> = [];
  const opened: string[] = [];
  const client = { receive: () => events.splice(0), takeOutgoing: () => new Uint8Array(), send() {}, free() {} };
  const protocol = {
    Client: {
      pair: () => { opened.push('pair'); return client; },
      connect: () => { opened.push('connect'); return client; },
    },
    protocolVersion: () => 7,
    normalizeCode: (code: string) => code,
  };
  const connection = new Connection(protocol as never, credentials);
  const states: string[] = [];
  connection.on('state', (state: { name: string }) => states.push(state.name));
  const settle = async () => { for (let turn = 0; turn < 5; turn += 1) await new Promise((done) => setTimeout(done, 0)); };

  // Studio Mac's pairing is not offered to it, and under a hub the page does not ask the person
  // for a pairing code of their own: the link is no longer available.
  connection.start();
  await settle();
  assert.deepEqual(opened, []);
  assert.equal(states.at(-1), 'unavailable');

  // Pairing files it under its own folder, whatever host id it gives.
  connection.pair('123456');
  await settle();
  assert.deepEqual(opened, ['pair']);
  events.push({ type: 'paired', hostId: 'host-a', hostName: 'Not Studio Mac', hostPublicKey: new Uint8Array(32).fill(9) });
  sockets.at(-1)?.onmessage?.({ data: new ArrayBuffer(0) });
  assert.deepEqual(credentials.host('/h/studio-mac/host-a'), studio);
  assert.equal(credentials.host('/h/other-mac/host-a')?.hostName, 'Not Studio Mac');

  // Turning the browser away forgets only its own pairing.
  connection.leave();
  connection.start();
  await settle();
  assert.deepEqual(opened, ['pair', 'connect']);
  events.push({ type: 'rejected', reason: 'notPaired', message: 'Not paired.' });
  sockets.at(-1)?.onmessage?.({ data: new ArrayBuffer(0) });
  assert.equal(credentials.host('/h/other-mac/host-a'), null);
  assert.deepEqual(new Credentials(() => keys(2), storage).host('/h/studio-mac/host-a'), studio);
  connection.leave();
});

test('the hub’s fleet page asks a Mac for a code only when the page holds no pairing for its address', async (t) => {
  // The pairing, filed as the page files it: under the key it reads for the Mac's folder on the hub.
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  globalThis.fetch = (async () => new Response(JSON.stringify({
    hostId: 'host-a', hostName: 'Studio Mac', versions: { min: 1, max: 7 }, fleetHub: true,
  }))) as typeof fetch;
  const { storageKey } = await loadConfig('https://fleet.example.com/h/studio-mac/?device=A');
  const storage = memoryStorage();
  new Credentials(() => keys(1), storage).rememberHost(
    { hostId: 'host-a', hostName: 'Studio Mac', hostPublicKey: new Uint8Array(32).fill(7) }, storageKey);

  // The fleet page's own script, with just enough of a browser around it.
  const asked: string[] = [];
  const went: string[] = [];
  const node = () => ({
    textContent: '', hidden: false, replaceChildren() {}, append() {}, addEventListener() {},
    setAttribute() {}, getAttribute() { return null; }, removeAttribute() {},
  });
  const answer = (status: number, body: unknown) => ({ ok: status === 200, status, json: async () => body });
  const context = vm.createContext({
    document: { getElementById: node, createElement: node },
    localStorage: storage,
    location: { pathname: '/', hash: '', assign: (address: string) => { went.push(address); } },
    navigator: { userAgent: 'Chrome/140 Mac OS X' },
    setInterval: () => 0,
    URLSearchParams,
    fetch: async (address: string, options?: { method?: string }) => {
      asked.push(`${options?.method ?? 'GET'} ${address}`);
      // Both Macs state the same host id.
      if (address.endsWith('/config.json')) return answer(200, { hostId: 'host-a', fleetHub: true });
      if (address.endsWith('/pairing')) return answer(200, { code: '123456' });
      return answer(401, { error: 'Open the invite link you were given to join this fleet.' });
    },
  });
  const script = new URL('../../../../Core/crates/tether-hub/web/fleet.js', import.meta.url);
  vm.runInContext(readFileSync(script, 'utf8'), context);
  const open = context.open as (host: { id: string; name: string }, device: { id: string } | null) => Promise<void>;

  // Paired at this address: straight to the page, with no code asked for.
  await open({ id: 'studio-mac', name: 'Studio Mac' }, { id: 'A' });
  assert.deepEqual(went, ['/h/studio-mac/?device=A']);
  assert.deepEqual(asked.filter((request) => request.startsWith('POST')), []);

  // Another Mac's address has no pairing, whatever host id that Mac states, so it is asked for one.
  await open({ id: 'other-mac', name: 'Other Mac' }, null);
  assert.deepEqual(asked.filter((request) => request.startsWith('POST')), ['POST /api/hosts/other-mac/pairing']);
  assert.equal(went.at(-1), '/h/other-mac/#pair=123456');
});

/** A page whose socket and protocol client are made up, to see what the connection says as the host comes and goes. */
function pageWithHost(context: import('node:test').TestContext, { address, config }: { address: string; config: Record<string, unknown> }) {
  const sockets: Socket[] = [];
  let events: unknown[] = [];
  let hostUp = true;
  class Socket {
    static OPEN = 1;
    static CONNECTING = 0;
    readyState = Socket.OPEN;
    onclose?: () => void;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    constructor() { sockets.push(this); }
    close() {}
  }
  for (const [key, value] of Object.entries({ WebSocket: Socket, location: new URL(address) })) {
    const descriptor = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    context.after(() => {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  const sent: unknown[] = [];
  context.mock.method(globalThis, 'fetch', async () => {
    if (!hostUp) throw new TypeError('fetch failed');
    return Response.json(config);
  });
  const client = { send: (message: unknown) => sent.push(message), receive: () => events.splice(0),
    takeOutgoing: () => new Uint8Array(), free() {}, ping() {}, sendFeedback() {} };
  const connection = new Connection({ protocolVersion: () => 13, Client: { connect: () => client } } as never,
    { host: () => ({ hostId: 'studio' }), renameHost() {} } as never);
  context.after(() => connection.leave());
  const settle = () => new Promise(resolve => setTimeout(resolve, 20));
  return {
    connection, sent,
    deliver(...batch: unknown[]) {
      events = batch;
      sockets.at(-1)?.onmessage?.({ data: new ArrayBuffer(0) });
    },
    drop() { sockets.at(-1)?.onclose?.(); },
    setHost(up: boolean) { hostUp = up; },
    settle,
  };
}

test('when the page cannot reach where it was served, it names the hub under a fleet and Tether on its own address', async (context) => {
  const fleet = pageWithHost(context, { address: 'https://hub.test/h/studio/', config: { hostId: 'studio', fleetHub: true, versions: { min: 1, max: 13 } } });
  fleet.connection.start();
  await fleet.settle();
  fleet.deliver({ type: 'established', version: 13, hostName: 'Studio Mac' });
  assert.equal(fleet.connection.state.name, 'connected');
  fleet.setHost(false);
  fleet.drop();
  await fleet.settle();
  assert.equal(fleet.connection.state.name, 'waiting');
  assert.equal(fleet.connection.state.message, 'The fleet’s hub cannot be reached. This page reconnects by itself when it is back.');

  const own = pageWithHost(context, { address: 'http://localhost:52800/', config: { hostId: 'studio', versions: { min: 1, max: 13 } } });
  own.connection.start();
  await own.settle();
  own.deliver({ type: 'established', version: 13, hostName: 'Studio Mac' });
  own.setHost(false);
  own.drop();
  await own.settle();
  assert.equal(own.connection.state.message, 'Tether is not reachable. Is it running, with browser access on?');
});

test('a page opened on a fleet address with the hub down names the hub before it has read any settings', async (context) => {
  const fleet = pageWithHost(context, { address: 'https://hub.test/h/studio/', config: {} });
  fleet.setHost(false);
  fleet.connection.start();
  await fleet.settle();
  assert.equal(fleet.connection.state.message, 'The fleet’s hub cannot be reached. This page reconnects by itself when it is back.');
  const own = pageWithHost(context, { address: 'http://localhost:52800/', config: {} });
  own.setHost(false);
  own.connection.start();
  await own.settle();
  assert.equal(own.connection.state.message, 'Tether is not reachable. Is it running, with browser access on?');
});

test('what the page says by the cause when it cannot read its settings', () => {
  const failure = new Error('The page could not read its settings (HTTP 502).');
  assert.equal(unreachableMessage(new TypeError('x'), false), 'Tether is not reachable. Is it running, with browser access on?');
  assert.equal(unreachableMessage(failure, false), 'Tether is not reachable. The page could not read its settings (HTTP 502).');
  assert.equal(unreachableMessage(failure, true),
    'The fleet’s hub cannot be reached. The page could not read its settings (HTTP 502). This page reconnects by itself when it is back.');
  // The hub's own sentence about a Mac that is away is kept as it is.
  for (const fleetHub of [true, false]) {
    assert.equal(unreachableMessage(new HostUnreachable('this Mac is not connected to the hub right now'), fleetHub),
      'This Mac is not connected to the hub right now.');
  }
});

const resumed = { deviceId: 'A', sessionId: 'D49108EF-FEA6-4373-B131-ACC54B45E469' };

test('a session link that cannot be resumed after the connection had been up says it ended while the page was away', async (context) => {
  const page = pageWithHost(context, { address: 'https://hub.test/h/studio/', config: { hostId: 'studio', fleetHub: true, versions: { min: 1, max: 13 } } });
  page.connection.resumeTarget = resumed;
  page.connection.start();
  await page.settle();
  page.deliver({ type: 'established', version: 13, hostName: 'Studio Mac' });
  page.deliver({ type: 'reply', requestId: 0, result: { type: 'done' } });
  assert.equal(page.connection.state.name, 'connected');
  // The Mac restarts: the connection drops and the page reopens it by itself.
  page.drop();
  await page.settle();
  page.deliver({ type: 'established', version: 13, hostName: 'Studio Mac' });
  page.deliver({ type: 'reply', requestId: 0, result: { type: 'failed' } });
  assert.equal(page.connection.state.name, 'failed');
  assert.equal(page.connection.state.sessionEnded, true);
  assert.equal(page.connection.state.message,
    'This session ended while the page was disconnected, for example because the Mac restarted. Open the device to start a new one.');
});

test('a session link that is over when the page opens keeps its wording, and a Mac’s own address never resumes', async (context) => {
  const fresh = pageWithHost(context, { address: 'https://hub.test/h/studio/', config: { hostId: 'studio', fleetHub: true, versions: { min: 1, max: 13 } } });
  fresh.connection.resumeTarget = resumed;
  fresh.connection.start();
  await fresh.settle();
  fresh.deliver({ type: 'established', version: 13, hostName: 'Studio Mac' });
  fresh.deliver({ type: 'reply', requestId: 0, result: { type: 'failed' } });
  assert.equal(fresh.connection.state.message, 'This session has ended or is not yours. Open the device to start a new one.');
  assert.equal(sessionEndedMessage(false), fresh.connection.state.message);

  const own = pageWithHost(context, { address: 'http://localhost:52800/', config: { hostId: 'studio', versions: { min: 1, max: 13 } } });
  own.connection.resumeTarget = resumed;
  own.connection.start();
  await own.settle();
  assert.equal(own.connection.state.name, 'failed');
  assert.equal(own.connection.state.message, 'Update the Mac and Fleet to resume this session safely.');
});
