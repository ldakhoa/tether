// The page under a fleet hub: what it says when it and Tether on a Mac share no protocol version,
// and how it keeps one Mac from reaching what the browser keeps for another, since every Mac
// shares the hub's origin there.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { Connection, versionsMessage } from '../../Web/src/lib/connection.ts';
import { Credentials } from '../../Web/src/lib/credentials.ts';
import { loadConfig } from '../../Web/src/lib/transport.ts';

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

  // Studio Mac's pairing is not offered to it: it is asked to pair.
  connection.start();
  await settle();
  assert.deepEqual(opened, []);
  assert.equal(states.at(-1), 'needsPairing');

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
  const node = () => ({ textContent: '', hidden: false, replaceChildren() {}, append() {}, addEventListener() {} });
  const answer = (status: number, body: unknown) => ({ ok: status === 200, status, json: async () => body });
  const context = vm.createContext({
    document: { getElementById: node, createElement: node },
    localStorage: storage,
    location: { pathname: '/', hash: '', assign: (address: string) => { went.push(address); } },
    navigator: { userAgent: 'Chrome/140 Mac OS X' },
    setInterval: () => 0,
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
