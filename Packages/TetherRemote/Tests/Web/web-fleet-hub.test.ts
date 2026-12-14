// The page under a fleet hub: what it says when it and Tether on a Mac share no protocol version,
// and how it keeps one Mac from reaching what the browser keeps for another, since every Mac
// shares the hub's origin there.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { Connection, versionsMessage } from '../../Web/src/lib/connection.ts';
import { Credentials } from '../../Web/src/lib/credentials.ts';
import { HostUnreachable, loadConfig } from '../../Web/src/lib/transport.ts';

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

/** A node of the small document the fleet page renders into: what it shows and what it holds. */
type FakeNode = {
  tag: string;
  className: string;
  textContent: string;
  hidden: boolean;
  disabled: boolean;
  type: string;
  value: string;
  id: string;
  children: FakeNode[];
  attributes: Map<string, string>;
  listeners: Map<string, (event: unknown) => void>;
  append(...nodes: FakeNode[]): void;
  replaceChildren(...nodes: FakeNode[]): void;
  addEventListener(type: string, listener: (event: unknown) => void): void;
  setAttribute(name: string, value: string): void;
  getAttribute(name: string): string | null;
  removeAttribute(name: string): void;
  focus(): void;
};

/** The node that has focus in the fake document. */
const focus: { active: FakeNode | null } = { active: null };

function fakeNode(tag: string): FakeNode {
  return {
    tag,
    className: '',
    textContent: '',
    hidden: false,
    disabled: false,
    type: '',
    value: '',
    id: '',
    children: [],
    attributes: new Map(),
    listeners: new Map(),
    append(...nodes) {
      this.children.push(...nodes);
    },
    replaceChildren(...nodes) {
      // As Chrome does, a node that leaves the page with focus loses it first.
      const holds = (node: FakeNode): boolean => node === focus.active || node.children.some(holds);
      const leaving = this.children.some(holds) ? focus.active : null;
      if (leaving) {
        focus.active = null;
        leaving.listeners.get('blur')?.({});
      }
      this.children = nodes;
    },
    addEventListener(type, listener) {
      this.listeners.set(type, listener);
    },
    setAttribute(name, value) {
      this.attributes.set(name, value);
    },
    getAttribute(name) {
      return this.attributes.get(name) ?? null;
    },
    removeAttribute(name) {
      this.attributes.delete(name);
    },
    focus() {
      focus.active = this;
      this.listeners.get('focus')?.({});
    },
  };
}

/** The fleet page's script with its own `render`, and the parts of the page it writes. */
function fleetPage(
  answer: (address: string, body?: unknown) => { status: number; body: unknown } = () => ({ status: 401, body: {} }),
  search = '',
) {
  const byId = new Map<string, FakeNode>();
  const asked: string[] = [];
  const posted: Array<{ address: string; body: unknown }> = [];
  const location = { pathname: '/', hash: '', search, assign() {} };
  const history = {
    replaceState(_state: unknown, _title: string, address: string) {
      const [path, query = ''] = address.split('#')[0].split('?');
      location.pathname = path;
      location.search = query ? `?${query}` : '';
    },
  };
  const context = vm.createContext({
    document: {
      getElementById: (id: string) => byId.get(id) ?? byId.set(id, fakeNode(`#${id}`)).get(id),
      createElement: fakeNode,
      createElementNS: (_namespace: string, tag: string) => fakeNode(tag),
      get activeElement() {
        return focus.active;
      },
    },
    localStorage: { getItem: () => null },
    location,
    navigator: { userAgent: 'Chrome/140 Mac OS X' },
    setInterval: () => 0,
    Intl,
    URLSearchParams,
    history,
    // The first refresh: not a member yet, unless the test answers otherwise.
    fetch: async (address: string, options?: { method?: string; body?: string }) => {
      asked.push(address);
      const sent = options?.body ? JSON.parse(options.body) : undefined;
      if (options?.method === 'POST') posted.push({ address, body: sent });
      const { status, body } = answer(address, sent);
      return { ok: status === 200, status, json: async () => body };
    },
  });
  const script = new URL('../../../../Core/crates/tether-hub/web/fleet.js', import.meta.url);
  vm.runInContext(readFileSync(script, 'utf8'), context);
  const element = (id: string) => context.document.getElementById(id) as FakeNode;
  return {
    context,
    asked,
    posted,
    location,
    element,
    render: context.render as (fleet: unknown) => void,
    renderResources: context.renderResources as (resources: unknown) => void,
    showView: context.showView as () => void,
    hosts: () => element('hosts').children,
    groups: () => element('devices').children,
    found: () => element('found').textContent,
    waiting: () => element('waiting-list').children,
    charts: () => element('charts').children,
    ranges: () => element('ranges').children,
    message: () => element('message').textContent,
    member: () => element('member'),
    memberName: () => element('member-name').textContent,
  };
}

/** Every text a node and the nodes in it show, in order. */
function texts(node: FakeNode): string[] {
  return [...(node.textContent ? [node.textContent] : []), ...node.children.flatMap(texts)];
}

function buttons(node: FakeNode): FakeNode[] {
  return [...(node.tag === 'button' ? [node] : []), ...node.children.flatMap(buttons)];
}

const device = (id: string, state: string) => ({
  id, name: `Test iPhone ${id}`, platform: 'iOS', os_version: '26.0', state,
});

test('the fleet page shows a connected Mac with each device state, and one not connected', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  page.render({
    member: 'Design team',
    page: true,
    hosts: [
      {
        id: 'studio-mac',
        name: 'Studio Mac',
        connected: true,
        tether_version: '0.3.1',
        devices: [
          device('A', 'booted'),
          device('B', 'booting'),
          device('C', 'shutdown'),
          device('D', 'shuttingDown'),
          device('E', 'unavailable'),
          device('F', 'creating'),
        ],
      },
      { id: 'test-mac', name: 'Test Mac', connected: false, devices: [device('G', 'booted')] },
    ],
  });
  assert.equal(page.member().hidden, false);
  assert.equal(page.memberName(), 'Joined as Design team');
  assert.doesNotMatch(page.message(), /browser page/);
  const [studio, other] = page.hosts();
  assert.deepEqual(texts(studio), [
    'Studio Mac', 'Connected · Tether 0.3.1', 'Open Mac',
    // A Mac from before load reports.
    'Load', 'No recent report', 'Processor', '—', 'Memory', '—', 'Free devices', '—',
    'This Mac does not report its load',
  ]);
  // Its devices are in the list above the Macs, under their version.
  assert.deepEqual(page.groups().flatMap(texts), [
    'iOS 26.0',
    'Test iPhone A', 'iOS 26.0 · Studio Mac', 'On', 'Open',
    'Test iPhone B', 'iOS 26.0 · Studio Mac', 'Starting', 'Open',
    'Test iPhone C', 'iOS 26.0 · Studio Mac', 'Off', 'Open',
    'Test iPhone D', 'iOS 26.0 · Studio Mac', 'Shutting down', 'Open',
    'Test iPhone E', 'iOS 26.0 · Studio Mac', 'Unavailable', 'Open',
    // A state this page does not know yet is shown as the hub names it.
    'Test iPhone F', 'iOS 26.0 · Studio Mac', 'creating', 'Open',
  ]);
  assert.equal(page.found(), '6 devices');
  assert.ok([...buttons(studio), ...page.groups().flatMap(buttons)].every((node) => !node.disabled && node.type === 'button'));
  // Not connected: no devices, as the Mac's list may be stale, and nothing to open.
  assert.deepEqual(texts(other), [
    'Test Mac', 'Not connected', 'Open Mac',
    'Load', 'No recent report', 'Processor', '—', 'Memory', '—', 'Free devices', '—',
  ]);
  assert.deepEqual(buttons(other).map((node) => node.disabled), [true]);
});

test('the fleet page says who holds each device of a Mac that keeps sessions, in words', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const now = 1_800_000_000;
  const held = (id: string, session: unknown) => ({ ...device(id, 'booted'), session });
  page.render({
    member: 'Design team',
    member_id: 'm_me',
    page: true,
    now,
    hosts: [
      {
        id: 'studio-mac', name: 'Studio Mac', connected: true, sessions: true, free: 1, total: 7,
        devices: [
          held('A', { state: 'held', holder: 'member', member: { id: 'm_me', name: 'Design team' }, since: now - 720 }),
          held('B', { state: 'waiting', holder: 'member', member: { id: 'm_me', name: 'Design team' }, since: now - 900, until: now + 250 }),
          held('C', { state: 'held', holder: 'member', member: { id: 'm_2', name: 'Test team' }, since: now - 3900 }),
          held('D', { state: 'waiting', holder: 'member', member: { id: 'm_2', name: 'Test team' }, since: now - 60, until: now + 30 }),
          held('E', { state: 'held', holder: 'local', since: now - 120 }),
          held('F', { state: 'held', holder: 'agent', since: now - 10 }),
          device('G', 'shutdown'),
        ],
      },
      // A Mac from before sessions says nothing about them.
      { id: 'old-mac', name: 'Old Mac', connected: true, devices: [device('H', 'booted')] },
    ],
  });
  const shown = page.groups().flatMap(texts);
  const sessions = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'].map((id) => shown[shown.indexOf(`Test iPhone ${id}`) + 2]);
  assert.deepEqual(sessions, [
    'Yours for 12 min',
    'Your session is waiting for you, 4 min left',
    'In use by Test team for 1 h 5 min',
    'Waiting for Test team, under a minute left',
    'In use by someone at that Mac for 2 min',
    'An agent is driving it for under a minute',
    'Off and free: open it to start it',
    // A Mac from before sessions says only the device's state.
    'On',
  ]);
});

test('the fleet page says when a Mac has no devices and when the fleet has no Macs', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  page.render({
    member: 'Design team',
    hosts: [{ id: 'studio-mac', name: 'Studio Mac', connected: true, devices: [] }],
  });
  assert.deepEqual(texts(page.hosts()[0]), [
    'Studio Mac', 'Connected', 'Open Mac',
    'Load', 'No recent report', 'Processor', '—', 'Memory', '—', 'Free devices', '—',
    'This Mac does not report its load',
  ]);
  assert.deepEqual(page.groups(), []);
  assert.equal(page.found(), 'No connected Mac has a device to offer.');
  page.render({ member: 'Design team', page: true, hosts: [] });
  assert.deepEqual(page.hosts().flatMap(texts), ['No Macs have been added to this fleet yet.']);
});

test('a hub without the browser page lists its Macs but opens none, and says who can fix it', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  page.render({
    member: 'Design team',
    page: false,
    hosts: [
      { id: 'studio-mac', name: 'Studio Mac', connected: true, devices: [device('A', 'booted')] },
    ],
  });
  assert.match(page.message(), /started without Tether’s browser page/);
  assert.match(page.message(), /Whoever runs the hub .* --web-root/);
  assert.deepEqual(texts(page.hosts()[0]), [
    'Studio Mac', 'Connected', 'Open Mac',
    'Load', 'No recent report', 'Processor', '—', 'Memory', '—', 'Free devices', '—',
    'This Mac does not report its load',
  ]);
  assert.deepEqual([...buttons(page.hosts()[0]), ...page.groups().flatMap(buttons)].map((node) => node.disabled), [true, true]);
});

// MARK: Load

const NOW = 1_797_156_000;
const GB32 = 32 * 2 ** 30;

const loaded = (cpu: number, memory: number, extra: Record<string, unknown> = {}) => ({
  cpu, memory, memory_total_bytes: GB32, starting_device: false, reported_at: NOW - 3, stale: false, ...extra,
});

function mac(id: string, fields: Record<string, unknown>) {
  return {
    id, name: id, connected: true, tether_version: '0.3.1', free: 2, total: 4, last_seen: NOW,
    devices: [], level: 'unknown', load: null, ...fields,
  };
}

/** Where every node of a card sits, without what it says: the same for every state of a Mac. */
function shape(node: FakeNode): string {
  const marks = /\b(calm|busy|overloaded|unknown|connected)\b/g;
  return `${node.tag}.${node.className.replace(marks, '').trim()}(${node.children.map(shape).join(',')})`;
}

function mark(card: FakeNode): FakeNode {
  const found = (node: FakeNode): FakeNode | undefined =>
    node.className.startsWith('mark') ? node : node.children.map(found).find(Boolean);
  return found(card)!;
}

test('a Mac’s card shows its load as numbers and one mark, in four states', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  page.render({
    member: 'Design team',
    page: true,
    now: NOW,
    hosts: [
      mac('calm-mac', { level: 'calm', load: loaded(23.4, 61) }),
      mac('busy-mac', { level: 'busy', load: loaded(72, 40, { starting_device: true }), free: 0 }),
      mac('overloaded-mac', { level: 'overloaded', load: loaded(35, 93.6, { memory_total_bytes: 18.5 * 2 ** 30 }) }),
      // Its reports stopped: its last numbers are not shown as if they were current.
      mac('quiet-mac', { level: 'unknown', load: loaded(90, 90, { stale: true, reported_at: NOW - 300 }) }),
      { id: 'gone-mac', name: 'gone-mac', connected: false, last_seen: NOW - 3 * 3600, level: 'unknown', load: null, free: 0, total: 0, devices: [] },
    ],
  });
  const [calm, busy, overloaded, quiet, gone] = page.hosts();
  assert.deepEqual(texts(calm), [
    'calm-mac', 'Connected · Tether 0.3.1', 'Open Mac',
    'Load', 'Calm', 'Processor', '23%', 'Memory', '61% of 32 GB', 'Free devices', '2 of 4',
  ]);
  assert.deepEqual(texts(busy).slice(1, 11), [
    'Connected · Tether 0.3.1 · Starting a device', 'Open Mac',
    'Load', 'Busy', 'Processor', '72%', 'Memory', '40% of 32 GB', 'Free devices', '0 of 4',
  ]);
  assert.deepEqual(texts(overloaded).slice(3, 11), [
    'Load', 'Overloaded', 'Processor', '35%', 'Memory', '94% of 18.5 GB', 'Free devices', '2 of 4',
  ]);
  assert.deepEqual(texts(quiet).slice(3, 12), [
    'Load', 'No recent report', 'Processor', '—', 'Memory', '—', 'Free devices', '2 of 4', 'Last report 5 min ago',
  ]);
  assert.deepEqual(texts(gone), [
    'gone-mac', 'Not connected · last seen 3 h ago', 'Open Mac',
    'Load', 'No recent report', 'Processor', '—', 'Memory', '—', 'Free devices', '—',
  ]);
  assert.deepEqual([calm, busy, overloaded, quiet, gone].map((card) => mark(card).className), [
    'mark calm', 'mark busy', 'mark overloaded', 'mark unknown', 'mark unknown',
  ]);
  // Whatever the state, the card is built of the same boxes: numbers changing never move the page.
  const shapes = new Set([calm, busy, overloaded, quiet].map(shape));
  assert.equal(shapes.size, 1, [...shapes].join('\n'));
});

test('a refresh puts keyboard focus back on the button that had it', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const fleet = { member: 'Design team', page: true, now: NOW, hosts: [mac('studio-mac', { devices: [device('A', 'booted')] })] };
  page.render(fleet);
  const openDevice = page.groups().flatMap(buttons)[0];
  openDevice.focus();
  page.render(fleet);
  const again = page.groups().flatMap(buttons)[0];
  assert.notEqual(again, openDevice);
  assert.equal(focus.active, again);
  assert.equal(again.getAttribute('data-key'), 'open:studio-mac:A');
});

// MARK: Resources

const sample = (t: number, cpu: number, memory: number, extra: Record<string, unknown> = {}) => ({
  t, cpu, cpu_max: cpu, memory, memory_max: memory, memory_total_bytes: GB32, starting: false, free: 2, devices: 4, ...extra,
});

function resources(range = '1h', step = 60) {
  const to = NOW + 60;
  return {
    range, step, from: to - 3600, to, now: NOW,
    hosts: [
      {
        id: 'studio-mac', name: 'Studio Mac', connected: true,
        samples: [
          sample(to - 3600, 10, 50),
          sample(to - 3540, 20, 52),
          // A gap: the Mac was away for two minutes.
          sample(to - 3360, 40, 55, { cpu_max: 70, starting: true, free: 1 }),
          sample(to - 600, 30, 60),
          sample(to - 540, 35, 61),
          sample(to - 60, 25, 58),
        ],
      },
      { id: 'spare-mac', name: 'Spare Mac', connected: false, samples: [] },
    ],
  };
}

function svgOf(chart: FakeNode): FakeNode {
  const found = (node: FakeNode): FakeNode | undefined =>
    node.tag === 'svg' ? node : node.children.map(found).find(Boolean);
  return found(chart)!;
}

function byClass(node: FakeNode, className: string): FakeNode[] {
  return [
    ...(node.getAttribute('class') === className || node.className === className ? [node] : []),
    ...node.children.flatMap((child) => byClass(child, className)),
  ];
}

test('a chart breaks its lines where readings are missing and draws a lone reading as a dot', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const chartModel = page.context.chartModel as (samples: unknown[], from: number, to: number, step: number, width: number) => {
    points: { x: number; cpu: number }[]; cpu: string; memory: string;
  };
  const data = resources();
  const model = chartModel(data.hosts[0].samples, data.from, data.to, 60, 760);
  assert.equal(model.points.length, 6);
  const moves = model.cpu.split(' ').filter((part) => /^[ML]/.test(part)).map((part) => part[0]);
  assert.deepEqual(moves, ['M', 'L', 'M', 'M', 'L', 'M']);
  // The reading alone between two gaps, and the last one, are drawn as dots.
  assert.equal(model.cpu.match(/l0\.01 0/g)?.length, 2);
  // Time runs left to right across the width; 100% is at the top.
  assert.ok(model.points.every((point, index) => index === 0 || point.x > model.points[index - 1].x));
  assert.ok(model.points[0].x > 40 && model.points.at(-1)!.x < 760 - 8);
  assert.ok(model.points[2].cpu < model.points[0].cpu);
});

test('the Resources view lists the Macs with a chart each, and a range to choose', async () => {
  const page = fleetPage((address) => address.startsWith('/api/resources')
    ? { status: 200, body: resources('7d', 3600) }
    : { status: 401, body: {} });
  await new Promise((resolve) => setTimeout(resolve, 0));
  page.renderResources(resources());
  const [studio, spare] = page.charts();
  assert.deepEqual(texts(studio).slice(0, 4), ['Studio Mac', 'Connected', 'Processor', 'Memory']);
  assert.deepEqual(texts(spare).filter((text) => !/%|:/.test(text)), ['Spare Mac', 'Not connected', 'Processor', 'Memory', 'No readings in this range.']);
  const drawing = svgOf(studio);
  assert.equal(drawing.getAttribute('tabindex'), '0');
  assert.match(drawing.getAttribute('aria-label')!, /Studio Mac: processor and memory use over the last 1 hour\. Left and Right/);
  assert.match(svgOf(spare).getAttribute('aria-label')!, /no readings in this range/);
  assert.deepEqual(byClass(drawing, 'axis').slice(0, 3).map((node) => node.textContent), ['0%', '50%', '100%']);
  assert.equal(byClass(drawing, 'threshold t70').length + byClass(drawing, 'threshold t80').length, 2);

  // The four ranges, 24 hours chosen unless another was.
  assert.deepEqual(page.ranges().map((node) => node.textContent), ['1 hour', '6 hours', '24 hours', '7 days']);
  assert.deepEqual(page.ranges().map((node) => node.getAttribute('aria-pressed')), ['false', 'false', 'true', 'false']);
  page.element('resources').hidden = false;
  page.ranges()[3].listeners.get('click')!({});
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(page.asked.at(-1), '/api/resources?range=7d');
  assert.deepEqual(page.ranges().map((node) => node.getAttribute('aria-pressed')), ['false', 'false', 'false', 'true']);
  assert.match(svgOf(page.charts()[0]).getAttribute('aria-label')!, /over the last 7 days/);
});

test('a focused chart steps through its readings with the keyboard', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  page.renderResources(resources());
  const studio = page.charts()[0];
  const drawing = svgOf(studio);
  const reading = byClass(studio, 'reading')[0];
  const marker = byClass(drawing, 'marker')[0];
  let prevented = 0;
  const press = (key: string) => drawing.listeners.get('keydown')!({ key, preventDefault: () => { prevented += 1; } });

  // Focus shows the latest reading.
  drawing.focus();
  assert.equal(marker.getAttribute('visibility'), 'visible');
  assert.match(reading.textContent, /: Processor 25%, memory 58%, 2 of 4 devices free\.$/);
  press('ArrowRight');
  assert.match(reading.textContent, /Processor 25%/, 'the latest is as far right as it goes');
  press('ArrowLeft');
  assert.match(reading.textContent, /Processor 35%, memory 61%/);
  press('Home');
  assert.match(reading.textContent, /Processor 10%, memory 50%/);
  press('ArrowRight');
  press('ArrowRight');
  assert.match(reading.textContent, /Processor 40%, at most 70%, memory 55%, 1 of 4 devices free, a device was starting\.$/);
  press('End');
  assert.match(reading.textContent, /Processor 25%/);
  press('Escape');
  assert.equal(reading.textContent, '');
  assert.equal(marker.getAttribute('visibility'), 'hidden');
  assert.equal(reading.getAttribute('aria-live'), 'polite');
  press('Tab');
  assert.equal(prevented, 7, 'only the chart’s own keys are taken');
  // An arrow brings the reading back, at the latest.
  press('ArrowLeft');
  assert.match(reading.textContent, /Processor 25%/);

  press('ArrowLeft');
  assert.match(reading.textContent, /Processor 35%/);

  // A refresh keeps the reading shown and the focus on the chart, though the browser takes focus
  // from the chart it removes.
  page.renderResources(resources());
  const again = svgOf(page.charts()[0]);
  assert.equal(focus.active, again);
  assert.match(byClass(page.charts()[0], 'reading')[0].textContent, /Processor 35%/);
});

test('a reading over several minutes names its span', async () => {
  const page = fleetPage();
  await new Promise((resolve) => setTimeout(resolve, 0));
  const readingText = page.context.readingText as (sample: unknown, step: number) => string;
  assert.match(readingText(sample(NOW, 12, 40), 600), /^.+–.+: Processor 12%, memory 40%, 2 of 4 devices free\.$/);
  assert.doesNotMatch(readingText(sample(NOW, 12, 40), 60), /–/);
  const stepReading = page.context.stepReading as (index: number | undefined, key: string, count: number) => number | undefined;
  assert.equal(stepReading(undefined, 'ArrowLeft', 5), 4);
  assert.equal(stepReading(0, 'ArrowLeft', 5), 0);
  assert.equal(stepReading(2, 'Home', 5), 0);
  assert.equal(stepReading(2, 'Escape', 5), undefined);
  assert.equal(stepReading(undefined, 'End', 0), undefined);
});

test('the page shows the Macs or the Resources view by its address', async () => {
  const page = fleetPage((address) => address.startsWith('/api/resources')
    ? { status: 200, body: resources() }
    : { status: 401, body: {} });
  await new Promise((resolve) => setTimeout(resolve, 0));
  // Neither view shows before this browser is a member.
  assert.equal(page.element('macs').hidden, true);
  assert.equal(page.element('resources').hidden, true);
  page.render({ member: 'Design team', page: true, hosts: [] });
  assert.equal(page.element('macs').hidden, false);
  page.location.hash = '#resources';
  page.showView();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(page.element('macs').hidden, true);
  assert.equal(page.element('resources').hidden, false);
  assert.equal(page.element('tab-resources').getAttribute('aria-current'), 'page');
  assert.equal(page.element('tab-macs').getAttribute('aria-current'), null);
  assert.equal(page.asked.at(-1), '/api/resources?range=24h');
  assert.equal(page.charts().length, 2);
  page.location.hash = '#macs';
  page.showView();
  assert.equal(page.element('macs').hidden, false);
  assert.equal(page.element('resources').hidden, true);
});

// MARK: Finding a device

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const model = (id: string, fields: Record<string, unknown>) => ({ id, state: 'booted', ...fields });

/** Two Macs with devices of several systems and versions, one with no version reported. */
function mixedFleet(extra: Record<string, unknown> = {}) {
  return {
    member: 'Design team', member_id: 'm_me', page: true, now: NOW,
    hosts: [
      mac('Studio Mac', {
        sessions: true,
        devices: [
          model('A', { name: 'Test iPhone', model: 'iPhone 17 Pro', platform: 'iOS', os_version: '26.0' }),
          model('B', { name: 'Old iPhone', model: 'iPhone 15', platform: 'iOS', os_version: '18.6' }),
          model('C', { name: 'Test Pixel', model: 'Pixel 9', platform: 'android', os_version: '16' }),
        ],
      }),
      mac('Lab Mac', {
        sessions: true,
        devices: [
          model('D', { name: 'Lab iPhone', model: 'iPhone 17', platform: 'iOS', os_version: '26.2' }),
          model('E', { name: 'Lab iPad', model: 'iPad Air', platform: 'iOS', os_version: '26.0' }),
          model('F', { name: 'Mystery', platform: 'iOS' }),
        ],
      }),
      // Not connected: its devices are not offered.
      { ...mac('Gone Mac', { connected: false }), devices: [model('G', { name: 'Gone iPhone', platform: 'iOS', os_version: '26.0' })] },
    ],
    ...extra,
  };
}

function groupsOf(page: ReturnType<typeof fleetPage>): Array<[string, string[]]> {
  return page.groups().map((group) => {
    const [heading, list] = group.children;
    return [heading.textContent, list.children.map((row) => row.children[0].children[0].textContent)];
  });
}

test('the device list groups every Mac’s devices by system version, newest first, unknown last', async () => {
  const page = fleetPage();
  await settle();
  page.render(mixedFleet());
  assert.deepEqual(groupsOf(page), [
    ['iOS 26.2', ['Lab iPhone']],
    ['iOS 26.0', ['Test iPhone', 'Lab iPad']],
    ['iOS 18.6', ['Old iPhone']],
    ['Android 16', ['Test Pixel']],
    ['Version not reported', ['Mystery']],
  ]);
  assert.equal(page.found(), '6 devices');
  // Each group is named for assistive technology by its heading.
  const [first] = page.groups();
  assert.equal(first.getAttribute('aria-labelledby'), first.children[0].id);
  // A row names the model, the system and the Mac.
  assert.deepEqual(texts(first).slice(1, 3), ['Lab iPhone', 'iPhone 17 · iOS 26.2 · Lab Mac']);
  // The version menu offers every version there is, after “Any version”.
  assert.deepEqual(page.element('version').children.map((node) => [node.value, node.textContent]), [
    ['', 'Any version'], ['iOS 26.2', 'iOS 26.2'], ['iOS 26.0', 'iOS 26.0'], ['iOS 18.6', 'iOS 18.6'],
    ['Android 16', 'Android 16'], ['unknown', 'Version not reported'],
  ]);
  // Devices with no version reported are a group of their own, not “any version”.
  const version = page.element('version');
  version.value = 'unknown';
  version.listeners.get('change')!({});
  assert.deepEqual(groupsOf(page), [['Version not reported', ['Mystery']]]);
  assert.equal(page.location.search, '?version=unknown');
});

test('words find a device by its name, model, system or Mac, and the search is kept in the address', async () => {
  const page = fleetPage();
  await settle();
  page.render(mixedFleet());
  const search = page.element('search');
  const find = (words: string) => {
    search.value = words;
    search.listeners.get('input')!({});
    return groupsOf(page).flatMap(([, names]) => names);
  };
  // By the Mac's name too: everything on Lab Mac.
  assert.deepEqual(find('lab'), ['Lab iPhone', 'Lab iPad', 'Mystery']);
  assert.equal(page.found(), '3 devices of 6');
  assert.equal(page.location.search, '?find=lab');
  assert.deepEqual(find('lab ipad'), ['Lab iPad']);
  assert.deepEqual(find('pro'), ['Test iPhone'], 'by model');
  assert.deepEqual(find('android'), ['Test Pixel'], 'by system');
  assert.deepEqual(find('18.6'), ['Old iPhone'], 'by version');
  assert.deepEqual(find('studio IPHONE'), ['Test iPhone', 'Old iPhone'], 'every word, in any case');
  assert.deepEqual(find('watch'), []);
  assert.equal(page.found(), 'No device matches. Try other words, or any version.');
  // A refresh while words are typed keeps them, and finds again in the new list.
  page.render(mixedFleet());
  assert.deepEqual(groupsOf(page), []);
  assert.deepEqual(find(''), ['Lab iPhone', 'Test iPhone', 'Lab iPad', 'Old iPhone', 'Test Pixel', 'Mystery']);
  assert.equal(page.location.search, '');
  assert.equal(page.found(), '6 devices');
});

test('a version narrows the list, together with words, and comes back from the address', async () => {
  const page = fleetPage(undefined, '?find=lab&version=iOS+26.0');
  await settle();
  assert.equal(page.element('search').value, 'lab');
  page.render(mixedFleet());
  assert.deepEqual(groupsOf(page), [['iOS 26.0', ['Lab iPad']]]);
  assert.equal(page.element('version').value, 'iOS 26.0');
  assert.equal(page.found(), '1 device of 6');
  const version = page.element('version');
  version.value = '';
  version.listeners.get('change')!({});
  assert.deepEqual(groupsOf(page).map(([label]) => label), ['iOS 26.2', 'iOS 26.0', 'Version not reported']);
  assert.equal(page.location.search, '?find=lab');
  // A version no device has now stays chosen, and says nothing matches.
  version.value = 'iOS 17.0';
  version.listeners.get('change')!({});
  assert.deepEqual(groupsOf(page), []);
  assert.ok(page.element('version').children.some((node) => node.value === 'iOS 17.0'));
  assert.equal(page.location.search, '?find=lab&version=iOS+17.0');
});

test('each device says one thing about whether it can be had, and an unavailable one is never free', async () => {
  const page = fleetPage();
  await settle();
  const busy = { overload: { cpu: true, memory: false }, load_limit: 80 };
  const short = { overload: { cpu: false, memory: true }, load_limit: 80 };
  const status = (host: Record<string, unknown>, device: Record<string, unknown>) => {
    page.render({
      member: 'Design team', member_id: 'm_me', page: true, now: NOW,
      hosts: [mac('Studio Mac', { sessions: true, ...host, devices: [{ id: 'A', name: 'Test iPhone', platform: 'iOS', os_version: '26.0', ...device }] })],
    });
    return texts(page.groups()[0]).slice(3, -1);
  };
  assert.deepEqual(status({}, { state: 'booted' }), ['On and free']);
  assert.deepEqual(status({}, { state: 'shutdown' }), ['Off and free: open it to start it']);
  assert.deepEqual(status({}, { state: 'unavailable', unavailable_reason: 'Unlock the device to use it.' }),
    ['Unavailable: Unlock the device to use it.']);
  assert.deepEqual(status({}, { state: 'unavailable' }), ['Unavailable']);
  // On a Mac over its limit on memory alone, a person may still take a device that is on.
  assert.deepEqual(status(short, { state: 'shutdown' }), ['Cannot be started now: this Mac is short of memory']);
  assert.deepEqual(status(short, { state: 'booted' }), ['On and free']);
  // Over it on the processor, no free device is handed out; whoever holds one keeps it.
  assert.deepEqual(status(busy, { state: 'booted' }), ['Free, but cannot be taken now: this Mac is too busy']);
  assert.deepEqual(status(busy, { state: 'booted', session: { state: 'held', holder: 'agent', since: NOW - 30 } }),
    ['An agent is driving it for under a minute']);
  // Colour follows the words and never says more.
  const tone = (node: FakeNode) => byClass(node, 'status off').length;
  status(short, { state: 'shutdown' });
  assert.equal(tone(page.groups()[0]), 1);
});

test('a device waiting for its turn to start says why, in the Mac’s words to its holder', async () => {
  const page = fleetPage();
  await settle();
  const mine = { state: 'held', holder: 'member', member: { id: 'm_me', name: 'Design team' }, since: NOW - 5 };
  const theirs = { state: 'held', holder: 'member', member: { id: 'm_2', name: 'Test team' }, since: NOW - 5 };
  page.render({
    member: 'Design team', member_id: 'm_me', page: true, now: NOW,
    hosts: [mac('Studio Mac', {
      sessions: true,
      devices: [
        { ...device('A', 'booting'), session: mine, start: { reason: 'another_starting', until: NOW + 50 } },
        { ...device('B', 'booting'), session: theirs, start: { reason: 'low_memory', until: NOW + 50 } },
        { ...device('C', 'booting'), session: theirs, start: { reason: 'another_starting', until: NOW + 50 } },
      ],
    })],
  });
  const shown = page.groups().flatMap(texts);
  assert.deepEqual(shown.slice(1, 6), [
    'Test iPhone A', 'iOS 26.0 · Studio Mac', 'Yours for under a minute', 'Another device is starting on this Mac; yours is next.', 'Open',
  ]);
  assert.ok(shown.includes('Waits to start until this Mac has some memory free.'));
  assert.ok(shown.includes('Waits to start: another device is starting on this Mac.'));
});

test('an overloaded Mac’s card says why in words, as well as by its mark', async () => {
  const page = fleetPage();
  await settle();
  page.render({
    member: 'Design team', page: true, now: NOW,
    hosts: [
      mac('busy-mac', { level: 'overloaded', load: loaded(92, 40), admission: true, load_limit: 80, overload: { cpu: true, memory: false } }),
      mac('short-mac', { level: 'overloaded', load: loaded(20, 91), admission: true, load_limit: 80, overload: { cpu: false, memory: true } }),
      mac('both-mac', { level: 'overloaded', load: loaded(95, 95), admission: true, load_limit: 50, overload: { cpu: true, memory: true } }),
      mac('calm-mac', { level: 'calm', load: loaded(20, 40), admission: true, load_limit: 80, overload: null }),
    ],
  });
  const notes = page.hosts().map((card) => byClass(card, 'note over')[0]?.textContent ?? null);
  assert.deepEqual(notes, [
    'Too busy: its processor is over 80% in use, so it takes no free device until it calms down.',
    'Short of memory: over 80% of it is in use, so it starts no device, and only people can take one that is already on.',
    'Too busy: its processor and memory are over 50% in use, so it takes no free device until it calms down.',
    null,
  ]);
  // The card keeps its boxes whatever it says.
  assert.equal(new Set(page.hosts().map((card) => shape(card).replace('note over', 'note'))).size, 1);
});

// MARK: Sessions waiting for the member

test('a member sees their waiting sessions above the list, resumes one, and ends another through the hub', async () => {
  let ended = false;
  let current = mixedFleet();
  const page = fleetPage((address, body) => {
    if (address === '/api/fleet') return { status: 200, body: current };
    if (address === '/api/hosts/Lab%20Mac/end-session') {
      ended = true;
      return (body as { device?: string })?.device === 'D'
        ? { status: 200, body: { ended: true } }
        : { status: 409, body: { error: 'You have no session on that device.' } };
    }
    if (address.endsWith('/config.json')) return { status: 200, body: { hostId: 'host-a' } };
    if (address.endsWith('/pairing')) return { status: 200, body: { code: '123456' } };
    return { status: 401, body: {} };
  });
  await settle();
  const waits = (id: string, until: number, extra: Record<string, unknown> = {}) => ({
    state: 'waiting', holder: 'member', member: { id, name: id === 'm_me' ? 'Design team' : 'Test team' },
    since: NOW - 600, until, ...extra,
  });
  const fleet = mixedFleet();
  fleet.hosts[0].devices[0] = { ...fleet.hosts[0].devices[0], session: waits('m_me', NOW + 600) };
  // Someone else's waiting session is theirs alone.
  fleet.hosts[0].devices[1] = { ...fleet.hosts[0].devices[1], session: waits('m_2', NOW + 60) };
  fleet.hosts[1].devices[0] = { ...fleet.hosts[1].devices[0], session: waits('m_me', NOW + 120) };
  fleet.hosts[1] = { ...fleet.hosts[1], ends_sessions: true };
  page.render(fleet);
  assert.equal(page.element('waiting').hidden, false);
  // The one that ends soonest first; End only where the Mac lets the hub end a session.
  assert.deepEqual(page.waiting().map(texts), [
    ['Lab iPhone', 'Lab Mac · iOS 26.2, 2 min left', 'Resume', 'End'],
    ['Test iPhone', 'Studio Mac · iOS 26.0, 10 min left', 'Resume'],
  ]);
  const [lab] = page.waiting();
  const [resume, end] = buttons(lab);
  assert.equal(end.getAttribute('aria-label'), 'End your session on Lab iPhone');

  // Resume opens the device on the Mac's own page.
  const went: string[] = [];
  page.location.assign = (address: string) => { went.push(address); };
  resume.listeners.get('click')!({});
  await settle();
  await settle();
  assert.deepEqual(went, ['/h/Lab%20Mac/?device=D#pair=123456']);

  // End asks the hub, which asks the Mac, and says it is done. The refresh right after it comes
  // before the Mac's next report, so the hub still lists the session as waiting.
  current = fleet;
  end.listeners.get('click')!({});
  assert.equal(end.disabled, true);
  await settle();
  await settle();
  assert.ok(ended);
  assert.deepEqual(page.posted.at(-1), { address: '/api/hosts/Lab%20Mac/end-session', body: { device: 'D' } });
  assert.equal(page.message(), 'Your session on Lab iPhone has ended, and the device is free.');

  // The panel leaves the ended session out all the same.
  assert.deepEqual(page.waiting().map((row) => texts(row)[0]), ['Test iPhone']);
  // Once the Macs report both devices free, the section goes away.
  page.render(mixedFleet());
  assert.equal(page.element('waiting').hidden, true);
  assert.deepEqual(page.waiting(), []);
});

test('the Mac’s refusal to end a session is shown as the hub passes it on', async () => {
  const fleet = mixedFleet();
  const page = fleetPage((address) => address.endsWith('/end-session')
    ? { status: 409, body: { error: 'Lab Mac says: You have no session on Lab iPhone.' } }
    : { status: 200, body: fleet });
  await settle();
  fleet.hosts[1].devices[0] = {
    ...fleet.hosts[1].devices[0],
    session: { state: 'waiting', holder: 'member', member: { id: 'm_me', name: 'Design team' }, since: NOW - 60, until: NOW + 300 },
  };
  fleet.hosts[1] = { ...fleet.hosts[1], ends_sessions: true };
  page.render(fleet);
  buttons(page.waiting()[0])[1].listeners.get('click')!({});
  await settle();
  await settle();
  assert.equal(page.message(), 'Lab Mac says: You have no session on Lab iPhone.');
});
