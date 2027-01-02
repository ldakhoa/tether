import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import vm from 'node:vm';
import { crc32, inflateRawSync } from 'node:zlib';
import type { Dashboard, FleetView } from '../Web/src/dashboard.ts';
import { byComputer, filterSessions, previewStep, runDuration, sessionNeighbors, sessionSearch, sessionSearchLink, sharedReading, type MacRow } from '../Web/src/dashboard.ts';
import { adjacentFailure, commands, destinations, elapsed, expectationEdit, failureReview, filterMembers, firstFailedStep, linkedRunTarget, memberFocusOrder, outcomeLabel, previewGroups, requestedServices, reviewFailures, runFailureLinks, runLink, runSearchLink, selectorPatchLink, selectorReviews, shareSessionURL, waitingForYou } from '../Web/src/dashboard.ts';

test('review commands contain only bounded step and check positions and a known edit', () => {
  const check = { group: 'gone', entry: 2, before: false, numeric: true } as const;
  assert.equal(expectationEdit(3, check, 'ignore-numbers'),
    'tether-fleet flow check original.yaml --edit-expect 3:gone:2:ignore-numbers --write-copy review.yaml');
  assert.equal(expectationEdit(3, { ...check, numeric: false }, 'ignore-numbers'), null);
  assert.match(expectationEdit(1, { ...check, group: 'appear', entry: 64 }, 'remove')!, /1:appear:64:remove/);
  for (const entry of [0, -1, 1.5, NaN, 65, '1; echo' as never]) {
    assert.equal(expectationEdit(3, { ...check, entry }, 'remove'), null);
  }
  assert.equal(expectationEdit(10001, check, 'remove'), null);
  assert.equal(expectationEdit(1, { ...check, group: 'gone; echo' as never }, 'remove'), null);
  assert.equal(expectationEdit(1, check, 'other' as never), null);
});

test('member focus returns by identity, then forward and back through only actionable search results', () => {
  const people = ['first', 'self', 'second', 'third', 'fourth'].map(id => ({
    id, name: 'Alex', role: id === 'third' ? 'viewer' : 'qa', email: id + '@example.com', joined: 'Today',
    change: id === 'self' ? null : async () => true,
  }));
  assert.deepEqual(memberFocusOrder(people, 'second'), ['second', 'third', 'fourth', 'first']);
  assert.deepEqual(memberFocusOrder(people, 'fourth'), ['fourth', 'third', 'second', 'first']);
  const results = filterMembers(people, 'qa');
  assert.deepEqual(memberFocusOrder(results, 'second'), ['second', 'fourth', 'first']);
  assert.deepEqual(memberFocusOrder(results, 'third'), []);
  assert.deepEqual(memberFocusOrder(results, 'self'), []);
  assert.deepEqual(memberFocusOrder([], 'first'), []);
});

test('member search combines words across names, email and role without matching hidden IDs', () => {
  const members = [
    { id: 'private', name: 'Test One', role: 'admin', email: 'one@example.com', joined: 'Yesterday', change: null },
    { id: 'second', name: 'Test One', role: 'qa', email: 'two@example.com', joined: 'Yesterday', change: null },
  ];
  assert.equal(filterMembers(members, '   '), members);
  assert.deepEqual(filterMembers(members, '  QA   test TWO@'), [members[1]]);
  assert.deepEqual(filterMembers(members, 'ONE@ admin'), [members[0]]);
  assert.deepEqual(filterMembers(members, 'example.com'), members);
  for (const query of ['private', 'Yesterday', '.*', 'two@ admin']) assert.deepEqual(filterMembers(members, query), []);
});

test('the sidebar and quick switcher offer the same pages without exposing account-only views', () => {
  const shared = destinations({ view: 'resources', accounts: false, total: 0 });
  assert.deepEqual(shared.map(item => item.href), ['#macs', '#resources']);
  assert.equal(shared[0].count, 0);
  assert.deepEqual(shared.filter(item => item.active).map(item => item.label), ['Resources']);
  const member = destinations({ view: 'runs', accounts: true, total: 7 });
  assert.deepEqual(member.map(item => item.href), ['#macs', '/#builds', '/#runs', '#resources', '/account']);
  assert.equal(member[0].count, 7);
  assert.deepEqual(member.filter(item => item.active).map(item => item.label), ['Runs']);
});

test('settings navigation follows the visible tabs after a role change', () => {
  const profile = { href: '#profile', label: 'Profile', active: true };
  const team = { href: '#team', label: 'Team', active: false };
  const tabs = [profile, team];
  assert.deepEqual(destinations({ view: 'settings', tabs }).map(item => item.href), ['/', '#profile', '#team']);
  assert.deepEqual(destinations({ view: 'settings', tabs: [profile] }), [{ href: '/', label: 'Fleet' }, profile]);
  assert.deepEqual(tabs, [profile, team]);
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
  toggleAttribute(name: string, on: boolean): void;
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
    toggleAttribute(name, on) {
      if (on) this.attributes.set(name, '');
      else this.attributes.delete(name);
    },
    focus() {
      focus.active = this;
      this.listeners.get('focus')?.({});
    },
  };
}

type Answer = { status: number; body: unknown; headers?: Headers };

/** The fleet page's script with its own `render`, and the parts of the page it writes. */
function fleetPage(
  answer: (address: string, body?: unknown) => Answer | Promise<Answer> = () => ({ status: 401, body: {} }),
  search = '',
  hash = '',
  hidden = false,
) {
  const byId = new Map<string, FakeNode>();
  const asked: string[] = [];
  const posted: Array<{ address: string; body: unknown }> = [];
  const location = { pathname: '/', hash, search, assign() {}, replace(_address: string) {} };
  const history = {
    replaceState(_state: unknown, _title: string, address: string) {
      const [path, query = ''] = address.split('#')[0].split('?');
      location.pathname = path;
      location.search = query ? `?${query}` : '';
    },
  };
  // The page's timers and its tab's visibility, both moved only by a test.
  const tab = { hidden, now: 0 };
  const intervals: Array<{ run: () => void; every: number; due: number }> = [];
  const documentListeners: Array<{ type: string; listener: () => void }> = [];
  const context = vm.createContext({
    document: {
      get hidden() {
        return tab.hidden;
      },
      set hidden(value: boolean) {
        tab.hidden = value;
      },
      addEventListener: (type: string, listener: () => void) => documentListeners.push({ type, listener }),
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
    TextEncoder,
    setInterval: (run: () => void, every: number) => intervals.push({ run, every, due: tab.now + every }),
    Intl,
    URL,
    URLSearchParams,
    history,
    // The first refresh: not a member yet, unless the test answers otherwise.
    fetch: async (address: string, options?: { method?: string; body?: string }) => {
      asked.push(address);
      const sent = options?.body ? JSON.parse(options.body) : undefined;
      if (options?.method === 'POST') posted.push({ address, body: sent });
      const { status, body, headers } = await answer(address, sent);
      return { ok: status >= 200 && status < 300, status, headers, json: async () => body };
    },
  });
  const script = new URL('../../Core/crates/tether-hub/web/fleet.js', import.meta.url);
  vm.runInContext(readFileSync(script, 'utf8'), context);
  const element = (id: string) => context.document.getElementById(id) as FakeNode;
  /** Runs every timer that falls due in the next `milliseconds`, in order. */
  const elapse = (milliseconds: number) => {
    const end = tab.now + milliseconds;
    for (;;) {
      const next = intervals.filter((timer) => timer.due <= end).sort((a, b) => a.due - b.due)[0];
      if (!next) break;
      tab.now = next.due;
      next.due += next.every;
      next.run();
    }
    tab.now = end;
  };
  const setHidden = (value: boolean) => {
    tab.hidden = value;
    for (const { type, listener } of documentListeners) if (type === 'visibilitychange') listener();
  };
  return {
    context,
    documentListeners,
    elapse,
    setHidden,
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

test('runtime inventory distinguishes an empty catalog from offline, legacy and non-admin views', async () => {
  const page = fleetPage();
  await settle();
  const runtimes = { available: ['iOS 27', 'iOS 27', ' ', null, 'Android 16 · Google APIs'], missing: ['watchOS'] };
  const hosts = [mac('studio', { runtimes }), mac('old', {}), mac('gone', { connected: false, runtimes }),
    mac('empty', { runtimes: { available: [], missing: ['Android'] } })];
  page.render(mixedFleet({ hosts, role: 'admin', accounts: true }));
  assert.ok(texts(page.hosts()[0]).includes('iOS 27 · Android 16 · Google APIs'));
  assert.ok(texts(page.hosts()[3]).includes('No compatible runtimes or images.'));
  const view = dashboard(page);
  const [studio, old, gone, empty] = view.workspace().hosts;
  assert.equal(studio.inventory?.label, 'Runtimes and images · 2');
  assert.match(studio.inventory!.missing[0], /watchOS.*Xcode/);
  assert.equal(old.inventory, null);
  assert.equal(gone.inventory, null);
  assert.match(empty.inventory!.missing[0], /Android Studio/);
  page.render(mixedFleet({ hosts, role: 'viewer', accounts: true }));
  assert.ok(view.workspace().hosts.every(host => host.inventory === null));
});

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
  assert.equal(byClass(drawing, 'threshold t70').length + byClass(drawing, 'threshold t90').length, 2);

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

test('a focused chart accepts vertical arrows for earlier and later samples', async () => {
  const page = fleetPage();
  await new Promise(resolve => setTimeout(resolve, 0));
  page.renderResources(resources());
  const studio = page.charts()[0];
  const drawing = svgOf(studio);
  const reading = byClass(studio, 'reading')[0];
  let prevented = 0;
  const press = (key: string, options = {}) => drawing.listeners.get('keydown')!({
    key, preventDefault: () => { prevented += 1; }, ...options,
  });
  drawing.focus();
  press('ArrowDown');
  assert.match(reading.textContent, /Processor 35%/);
  press('ArrowUp');
  assert.match(reading.textContent, /Processor 25%/);
  assert.match(drawing.getAttribute('aria-label')!, /Down and Up/);
  for (const key of ['altKey', 'ctrlKey', 'shiftKey', 'metaKey', 'isComposing', 'defaultPrevented']) {
    press('ArrowDown', { [key]: true });
  }
  assert.match(reading.textContent, /Processor 25%/);
  assert.equal(prevented, 2);
  press('Home');
  press('ArrowDown');
  assert.match(reading.textContent, /Processor 10%/);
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

test('the connections of one Mac are together in the dashboard and share a chart that adds up their devices', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  page.render(mixedFleet({ hosts: [
    mac('worker', { computer: 'worker', browser_disabled: true }), mac('spare', {}), mac('people', { computer: 'worker' }),
  ] }));
  page.location.hash = '#resources';
  page.showView();
  const hosts = view.workspace().hosts;
  assert.deepEqual(byComputer(hosts).map(macs => macs.map(({ id }) => id)), [['worker', 'people'], ['spare']]);

  const data = resources();
  const [first] = data.hosts[0].samples;
  page.renderResources({ ...data, hosts: [
    { id: 'worker', name: 'Worker', connected: false, samples: [{ ...first, free: 0, devices: 0 }] },
    { id: 'spare', name: 'Spare', connected: true, samples: [first] },
    { id: 'people', name: 'People', connected: true, samples: [{ ...first, t: first.t + 60 }, { ...first, cpu_max: 90 }] },
  ] });
  assert.equal(page.charts().length, 2);
  const merged = (page.context.chartHosts as (hosts: unknown[]) => typeof data.hosts)([
    { id: 'worker', name: 'Worker', connected: false, samples: [{ ...first, free: 0, devices: 0 }] },
    { id: 'people', name: 'People', connected: true, samples: [{ ...first, t: first.t + 60 }, { ...first, cpu_max: 90 }] },
  ]);
  assert.equal(merged.length, 1);
  assert.equal(merged[0].name, 'Worker, People');
  assert.equal(merged[0].connected, true);
  assert.deepEqual([...merged[0].samples].map(({ t, cpu, cpu_max, free, devices }) => [t - first.t, cpu, cpu_max, free, devices]),
    [[0, 10, 90, 2, 4], [60, 10, 10, 2, 4]]);
});

test('one computer shows the reading that needs attention, and one inventory only when its connections agree', () => {
  const row = (id: string, more: object) => ({ id, over: false, level: 'unknown', inventory: null, ...more }) as unknown as MacRow;
  const inventory = { label: 'Runtimes and images · 1', available: ['iOS 26'], missing: [] };
  const stale = row('a', { inventory });
  const calm = row('b', { level: 'calm', inventory: { ...inventory } });
  const over = row('c', { level: 'overloaded', over: true });
  assert.equal(sharedReading([stale, calm]).reading, calm);
  assert.deepEqual(sharedReading([stale, calm]).inventory, inventory);
  assert.equal(sharedReading([stale, calm, over]).reading, over);
  // One that says nothing of what is installed, as while it is away, does not split the list.
  assert.deepEqual(sharedReading([stale, calm, over]).inventory, inventory);
  assert.equal(sharedReading([stale, row('d', { inventory: { ...inventory, available: [] } })]).inventory, null);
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

test('Resources includes current Mac cards and refreshes disconnected hosts without a device action', async () => {
  const fleet = mixedFleet({ hosts: [mac('Lab', {}), mac('Studio', { connected: false })] });
  const page = fleetPage(address => address.startsWith('/api/resources')
    ? { status: 200, body: resources() } : { status: 200, body: fleet });
  await settle();
  const view = dashboard(page);
  page.location.hash = '#resources';
  page.showView();
  await settle();
  assert.equal(view.workspace().view, 'resources');
  assert.deepEqual(view.workspace().hosts.map(host => [host.name, host.connected]), [['Lab', true], ['Studio', false]]);
  page.render({ ...fleet, hosts: [mac('Lab', { connected: false })] });
  assert.deepEqual(view.workspace().hosts.map(host => [host.name, host.connected]), [['Lab', false]]);
  assert.ok(page.asked.every(path => !path.includes('/pairing') && !path.startsWith('/h/')));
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

function loadLibrary(page: ReturnType<typeof fleetPage>) {
  Object.assign(page.context, { FormData, AbortController, clearTimeout, setTimeout, addEventListener() {} });
  Object.assign(page.element('comment-form'), { reset() {} });
  Object.assign(page.element('library-dialog'), { showModal() {}, close() {} });
  const source = (name: string) => readFileSync(new URL(`../../Core/crates/tether-hub/web/${name}`, import.meta.url), 'utf8');
  vm.runInContext(`${source('app-archive.js')}\n${source('library.js')}`, page.context);
  page.location.hash = '#builds';
}

const sampleBuild = {
  id: 23, app_id: 4, name: 'Notes', platform: 'ios', version_name: '2.0', build_number: '11',
  version_label: 'Review', status_label: 'In Progress', uploader: 'Tester', uploaded_at: NOW,
  binary: { version_name: '2.0', build_number: '11' }, bytes: 1024,
};

async function uploadingBuild() {
  const page = fleetPage(address => address === '/api/v1/apps' ? { status: 200, body: [] } : { status: 401, body: {} });
  await settle();
  loadLibrary(page);
  const fleet = mixedFleet({ accounts: true, role: 'qa', max_build_bytes: 524288000, max_unpacked_build_bytes: 1048576000 });
  page.render(fleet);
  await settle();
  const requests: RequestStub[] = [];
  let size = 524288000;
  class RequestStub {
    source: FormDataEntryValue | null = null;
    upload = {
      onprogress(_event: { lengthComputable: boolean; loaded: number; total: number }) {},
      onload() {},
    };
    status = 201;
    response: unknown = sampleBuild;
    onload() {}
    onerror() {}
    onabort() {}
    ontimeout() {}
    open(method: string, path: string) { assert.deepEqual([method, path], ['POST', '/api/v1/builds']); }
    send(body: FormData) {
      assert.equal(body.get('label'), 'nightly');
      this.source = body.has('url') ? body.get('url') : null;
      requests.push(this);
    }
    abort() { this.onabort(); }
  }
  page.context.FormData = class {
    has(key: string) { return key === 'file'; }
    get(key: string) { return key === 'file' ? { size, name: 'Test <1>.apk' } : 'nightly'; }
  };
  page.context.XMLHttpRequest = RequestStub;
  const links: string[] = [];
  page.context.history.pushState = (_data: unknown, _title: string, href: string) => links.push(href);
  const control = page.context.document.getElementById;
  const submit = () => control('library-form').onsubmit({ preventDefault() {} });
  control('upload-build').onclick();
  return { page, control, submit, requests, fleet, links, resize: (next: number) => { size = next; } };
}

test('build links are explicit, mutually exclusive with files and kept out of progress and history', async () => {
  const { page, control, requests, submit, links } = await uploadingBuild();
  const fields = control('library-fields');
  const [file, url] = byClass(fields, 'build-source-choice');
  const [drop] = byClass(fields, 'build-drop');
  const [remote] = byClass(fields, 'build-url');
  assert.equal(file.getAttribute('aria-pressed'), 'true');
  url.listeners.get('click')!({});
  assert.equal(control('library-submit').textContent, 'Import');
  assert.equal(drop.children.at(-1)?.disabled, true);
  assert.equal(remote.children[0].children[0].disabled, false);
  assert.equal(requests.length, 0);

  let value = '';
  let both = false;
  page.context.URL = URL;
  page.context.FormData = class extends FormData {
    constructor() {
      super();
      this.set('label', 'nightly');
      this.set('url', value);
      if (both) this.set('file', new Blob(['file']));
    }
  };
  for (value of ['bad link', 'https://localhost/test.zip', 'http://files.example.org/demo.zip',
    'https://files.example.org/demo.app/', 'https://files.example.org/demo.ipa#fragment']) {
    await submit();
    assert.equal(control('library-feedback').className, 'detail failure');
    assert.equal(requests.length, 0);
  }
  value = 'https://files.example.org/Notes.app?test=a%2Bb';
  both = true;
  await submit();
  assert.equal(requests.length, 0);
  both = false;
  const waiting = submit();
  assert.equal(requests[0].source, value);
  assert.equal(control('build-filename').textContent, 'files.example.org');
  assert.equal(control('library-cancel').textContent, 'Stop waiting');
  control('library-cancel').onclick();
  await waiting;
  assert.match(control('library-feedback').textContent, /Check Builds before retrying/);
  assert.deepEqual(links, []);
  assert.equal(requests.length, 1);
  value = 'https://files.example.org/demo.ipa';
  const confirmed = submit();
  assert.equal(requests[1].source, value);
  requests[1].onload();
  await confirmed;
  assert.deepEqual(links, ['/?build=23#builds']);
  assert.equal(fields.children.length, 0);
});

test('dropping a build updates the picker without submitting or replacing it on an ambiguous drop', async () => {
  const { control, requests } = await uploadingBuild();
  const fields = control('library-fields');
  const area = fields.children.find((node: FakeNode) => node.className === 'build-drop');
  const picker = area.children.find((node: FakeNode) => node.type === 'file');
  const caption = area.children.find((node: FakeNode) => node.className === 'build-caption');
  assert.equal(focus.active, picker);
  assert.equal(picker.required, true);
  assert.ok(picker.accept.split(',').includes('.ipa'));
  assert.match(texts(area).join(' '), /500 MiB/);
  const first = { name: 'Test <1>.apk', size: 2048 };
  const second = { name: 'Notes.app.zip', size: 4096 };
  const drop = (...files: (typeof first)[]) => {
    let prevented = false;
    area.ondrop({ preventDefault() { prevented = true; }, dataTransfer: { files } });
    assert.equal(prevented, true);
  };
  drop(first);
  assert.equal(caption.textContent, first.name);
  assert.match(texts(area).join(' '), /2 KB/);
  for (const invalid of [[], [first, second]]) {
    drop(...invalid);
    assert.match(control('library-feedback').textContent, /one build file/);
    assert.deepEqual(picker.files, [first]);
  }
  picker.files = [second];
  picker.onchange();
  assert.equal(caption.textContent, second.name);
  assert.equal(control('library-feedback').textContent, '');
  fields.disabled = true;
  drop(first);
  assert.deepEqual(picker.files, [second]);
  assert.equal(requests.length, 0);
});

test('a file that cannot be a build is refused when it is chosen, and the page takes a drop anywhere', async () => {
  const { page, control, requests } = await uploadingBuild();
  const fields = control('library-fields');
  const feedback = control('library-feedback');
  const [area] = byClass(fields, 'build-drop');
  const picker = area.children.find((node: FakeNode) => node.type === 'file');
  const choose = (name: string, size = 2048) => { picker.files = [{ name, size }]; picker.onchange(); };
  for (const [name, size, reason] of [['Notes.aab', 1, /Choose the APK/], ['notes.txt', 1, /signed .ipa/], ['Notes.app', 96, /Compress it/],
    ['Notes.apk', 0, /empty/], ['Notes.apk', 524288001, /500 MiB/]] as const) {
    choose(name, size);
    assert.match(feedback.textContent, reason);
    assert.equal(feedback.className, 'detail failure');
    assert.equal(picker.value, '');
  }
  choose('notes-build.zip');
  assert.equal(feedback.textContent, '');

  const send = (type: string, event: object) => {
    let prevented = false;
    const sent = { type, defaultPrevented: false, preventDefault() { prevented = true; }, ...event };
    for (const entry of page.documentListeners) if (entry.type === type) (entry.listener as (event: unknown) => void)(sent);
    return prevented;
  };
  const dataTransfer = { types: ['Files'], files: [{ name: 'Other.apk', size: 10 }] };
  assert.equal(send('dragover', { dataTransfer: { types: ['text/plain'] } }), false);
  assert.equal(send('dragover', { dataTransfer }), true);
  assert.equal(send('drop', { dataTransfer }), true);
  const [opened] = byClass(control('library-fields'), 'build-caption');
  assert.equal(opened.textContent, 'Other.apk');
  const large = { name: 'Notes', isDirectory: false, file: (done: (file: object) => void) => done({ size: 1048576001 }) };
  const parts = [[large], []];
  const folder = { name: 'Notes.app', isDirectory: true, createReader: () => ({ readEntries: (done: (part: object[]) => void) => done(parts.shift()!) }) };
  const [target] = byClass(control('library-fields'), 'build-drop');
  Object.assign(target, { isConnected: true });
  control('library-dialog').open = true;
  send('drop', { dataTransfer: { ...dataTransfer, items: [{ webkitGetAsEntry: () => folder }] } });
  assert.match(texts(target).join(' '), /Preparing the app/);
  await settle();
  assert.match(feedback.textContent, /1000 MiB for an unpacked app/);
  control('upload-build').hidden = true;
  control('library-dialog').open = false;
  assert.equal(send('drop', { dataTransfer }), false);
  assert.equal(requests.length, 0);
});

test('an uploaded build goes to the app its identifier names, not to the app that is open', async () => {
  const page = fleetPage(address => address === '/api/v1/apps'
    ? { status: 200, body: [{ id: 4, name: 'Notes', bundle_ids: {}, build_platforms: [] }] }
    : { status: 200, body: { items: [], total: 0 } });
  await settle();
  loadLibrary(page);
  page.render(mixedFleet({ accounts: true, role: 'qa' }));
  await settle();
  page.element('upload-build').onclick!();
  const [properties] = byClass(page.element('library-fields'), 'build-properties');
  const app = properties.children[0].children[0];
  assert.equal(app.name, 'app_id');
  assert.equal(app.value, '');
  assert.deepEqual(app.children.map(choice => choice.textContent), ['Detect from the build', 'Notes']);
});

test('a dropped .app folder is packed with its paths, contents and executables', async () => {
  const source = readFileSync(new URL('../../Core/crates/tether-hub/web/app-archive.js', import.meta.url), 'utf8');
  const { pack } = vm.runInNewContext(`${source}\nappArchive`, { TextEncoder, File, Response, CompressionStream, Uint8Array, Uint32Array, DataView, ArrayBuffer });
  const file = (name: string, data: Uint8Array | string) => ({ name, isDirectory: false, file: (done: (file: File) => void) => done(new File([data as BlobPart], name)) });
  const folder = (name: string, ...entries: object[]) => ({
    name, isDirectory: true,
    createReader: () => ({ readEntries: (done: (part: object[]) => void) => done(entries.splice(0, 1)) }),
  });
  const contents = new Map<string, Uint8Array>([
    ['Notes.app/Notes', new Uint8Array([0xcf, 0xfa, 0xed, 0xfe, 1, 2])],
    ['Notes.app/en.lproj/Größe.strings', new TextEncoder().encode('text')],
    ['Notes.app/empty', new Uint8Array()],
  ]);
  contents.set('Notes.app/Assets.car', new Uint8Array(5000000).fill(7));
  const app = () => folder('Notes.app', file('.DS_Store', 'x'), file('Notes', contents.get('Notes.app/Notes')!),
    folder('en.lproj', file('Größe.strings', 'text')), file('empty', ''), file('Assets.car', contents.get('Notes.app/Assets.car')!));
  assert.equal(await pack(app(), (size: number) => size > 5), null);
  const zip: File = await pack(app(), () => false);
  assert.equal(zip.name, 'Notes.app.zip');
  assert.ok(zip.size < 100000);
  const bytes = Buffer.from(await zip.arrayBuffer());
  const end = bytes.length - 22;
  assert.equal(bytes.readUInt32LE(end), 0x06054b50);
  const modes = new Map<string, number>();
  let at = bytes.readUInt32LE(end + 16);
  for (let left = bytes.readUInt16LE(end + 10); left; left--) {
    assert.equal(bytes.readUInt32LE(at), 0x02014b50);
    const length = bytes.readUInt16LE(at + 28);
    const name = bytes.toString('utf8', at + 46, at + 46 + length);
    const local = bytes.readUInt32LE(at + 42);
    assert.equal(bytes.readUInt32LE(local), 0x04034b50);
    const sent = bytes.subarray(local + 30 + length, local + 30 + length + bytes.readUInt32LE(at + 20));
    const method = bytes.readUInt16LE(at + 10);
    assert.equal(method, name.endsWith('Assets.car') ? 8 : 0);
    const data = method ? inflateRawSync(sent) : sent;
    assert.equal(data.length, bytes.readUInt32LE(at + 24));
    assert.equal(bytes.readUInt32LE(at + 16), crc32(data));
    if (contents.has(name)) assert.ok(data.equals(contents.get(name)!));
    modes.set(name, bytes.readUInt32LE(at + 38) >>> 16);
    at += 46 + length;
  }
  assert.equal(at, end);
  assert.deepEqual([...modes], [['Notes.app/', 0o40755], ['Notes.app/Notes', 0o100755], ['Notes.app/en.lproj/', 0o40755],
    ['Notes.app/en.lproj/Größe.strings', 0o100644], ['Notes.app/empty', 0o100644], ['Notes.app/Assets.car', 0o100644]]);
});

test('build upload checks the hub limit, cancels once and waits for a confirmed build before navigating', async () => {
  const { control, submit, requests, resize, links } = await uploadingBuild();
  const feedback = control('library-feedback');
  const cancel = control('library-cancel');
  for (const invalid of [0, 524288001]) {
    resize(invalid);
    await submit();
    assert.match(feedback.textContent, /nonempty|500 MiB/);
    assert.equal(requests.length, 0);
  }
  resize(524288000);
  const first = submit();
  await submit();
  assert.equal(requests.length, 1);
  assert.equal(control('library-fields').disabled, true);
  assert.equal(control('library-scroll').hidden, true);
  assert.equal(control('library-submit').hidden, true);
  assert.equal(cancel.disabled, false);
  assert.equal(focus.active, cancel);
  assert.equal(control('build-transfer').hidden, false);
  assert.equal(control('build-filename').textContent, 'Test <1>.apk');
  const update = (loaded: number, total = 100) => requests[0].upload.onprogress({ lengthComputable: true, loaded, total });
  update(1, 0);
  assert.equal(control('build-percent').textContent, '');
  update(45);
  assert.equal(control('build-percent').textContent, '45%');
  assert.equal(control('build-progress').value, 45);
  cancel.onclick();
  await first;
  assert.match(feedback.textContent, /cancelled/);
  assert.equal(control('build-filename').textContent, '');
  assert.equal(feedback.className, 'detail');
  assert.equal(control('library-fields').disabled, false);
  assert.equal(control('library-scroll').hidden, false);
  assert.equal(control('library-submit').hidden, false);
  assert.equal(control('build-transfer').hidden, true);
  const retry = submit();
  update(90);
  requests[0].onload();
  assert.equal(control('build-percent').textContent, '');
  requests[1].upload.onload();
  assert.equal(cancel.textContent, 'Stop waiting');
  assert.match(feedback.textContent, /Uploaded. The hub is checking the build/);
  assert.equal(control('build-progress').getAttribute('value'), null);
  assert.deepEqual(links, []);
  requests[1].onload();
  await retry;
  assert.deepEqual(links, ['/?build=23#builds']);
});

test('build upload reports uncertain outcomes, server errors and Escape without automatic retries', async () => {
  const { control, submit, requests, links } = await uploadingBuild();
  for (const problem of ['timeout', 'connection', 'invalid', 'limit', 'rejected', 'escape']) {
    const count = requests.length;
    const pending = submit();
    const request = requests[count];
    request.upload.onprogress({ lengthComputable: true, loaded: 100, total: 100 });
    if (problem === 'timeout') request.ontimeout();
    else if (problem === 'connection') request.onerror();
    else if (problem === 'escape') {
      let prevented = false;
      control('library-dialog').oncancel({ preventDefault: () => { prevented = true; } });
      assert.equal(prevented, true);
    } else {
      request.status = problem === 'limit' ? 413 : problem === 'rejected' ? 400 : 201;
      request.response = problem === 'rejected' ? { error: 'Invalid archive' } : null;
      request.onload();
    }
    await pending;
    assert.match(control('library-feedback').textContent,
      problem === 'limit' ? /upload limit/ : problem === 'rejected' ? /Invalid archive/ : /Check Builds before retrying/);
    assert.equal(control('library-submit').disabled, false);
    assert.equal(requests.length, count + 1);
    assert.deepEqual(links, []);
  }
});

test('leaving Builds, losing write access and signing out discard pending build responses', async () => {
  for (const reason of ['navigate', 'viewer', 'signed-out']) {
    const { page, control, submit, requests, fleet, links } = await uploadingBuild();
    const pending = submit();
    if (reason === 'navigate') {
      page.location.hash = '#macs';
      page.showView();
    } else if (reason === 'viewer') page.render({ ...fleet, role: 'viewer' });
    else {
      requests[0].status = 401;
      requests[0].onload();
    }
    await pending;
    requests[0].upload.onload();
    requests[0].onload();
    assert.equal(control('build-transfer').hidden, true);
    assert.equal(control('library-submit').disabled, false);
    assert.deepEqual(links, []);
  }
});

test('a previous library refresh cannot lock or reset the next upload dialog', async () => {
  const { page, control, submit, requests } = await uploadingBuild();
  const form = page.context.FormData;
  page.context.FormData = FormData;
  const refresh = Promise.withResolvers<Response>();
  page.context.fetch = async (_url: string, options: RequestInit) => options.method === 'POST'
    ? Response.json({ id: 4 }) : refresh.promise;
  control('add-app').onclick();
  const creating = submit();
  await settle();
  page.context.FormData = form;
  control('upload-build').onclick();
  assert.equal(control('library-submit').disabled, false);
  const pending = submit();
  refresh.resolve(Response.json([]));
  await creating;
  assert.equal(control('library-submit').disabled, true);
  assert.equal(control('build-transfer').hidden, false);
  requests[0].abort();
  await pending;
  assert.equal(control('library-submit').disabled, false);
});

test('service labels distinguish requests from the profile of a running simulator', async () => {
  assert.equal(requestedServices(undefined, true), null);
  assert.equal(requestedServices(null, false), null);
  assert.equal(requestedServices({ name: 'stock', keep: [] }, true), 'Requested services: stock');
  assert.equal(requestedServices({ name: 'lean', keep: ['push'] }, false), 'Requested services: lean');
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  for (const [kind, state, tier, label] of [
    ['simulator', 'booted', 'slim', 'Slim'], ['simulator', 'booted', 'lean', 'Lean'],
    ['simulator', 'booted', 'reduced', 'Reduced'], ['simulator', 'shutdown', 'slim', ''],
    ['simulator', 'booted', 'unexpected', ''], ['emulator', 'booted', 'lean', ''],
  ]) {
    page.render(mixedFleet({ hosts: [mac('studio', { devices: [{ ...device('A', state), kind, service_tier: tier }] })] }));
    const detail = view.workspace().groups[0].entries[0].detail;
    assert.equal(detail.includes('services until restart'), !!label);
    if (label) assert.ok(detail.includes(`${label} services until restart`));
  }
});

test('failure links use public ordinals and resolve against the right run, even with missing uploads', () => {
  const id = '00000000-0000-0000-0000-00000000a001';
  const flow = { idx: 3, name: 'Private flow', status: 'failed', steps: [
    { name: 'Private step', status: 'passed', durationMs: 4 },
    { name: 'Private step', status: 'failed', durationMs: 1 },
  ] };
  const run = { id, flows: [flow] };
  const href = runLink(id, flow.idx, firstFailedStep(flow));
  assert.equal(href, `/?run=${id}&case=4&step=2#runs`);
  const search = new URL(href!, 'https://example.com').search;
  assert.equal(linkedRunTarget(run, search), 'flow-3-step-1');
  assert.equal(linkedRunTarget({ id, flows: [{ ...flow, steps: [] }] }, search), 'flow-3');
  assert.equal(linkedRunTarget(run, `?run=${id}&case=4`), 'flow-3');
  assert.equal(runLink(id, 499), `/?run=${id}&case=500#runs`);
  assert.equal(runLink(id, 0, 9999), `/?run=${id}&case=1&step=10000#runs`);
  for (const invalid of ['case=0', 'case=4&step=0', 'case=4&step=10001', 'case=4&step=1&step=2',
    'case=4&case=4', 'case=1', 'case=04', 'case=4&step=-1', 'case=4&step=2.0', 'case=4&run=other', 'case=4&step=2%23other']) {
    assert.equal(linkedRunTarget(run, `?run=${id}&${invalid}`), null, invalid);
  }
  assert.equal(linkedRunTarget(run, '?run=other&case=4'), null);
  assert.equal(runLink(`${id}&key=secret`, 0), null);
  for (const invalid of [-1, 0.5, Infinity, NaN, 10000]) {
    assert.equal(runLink(id, invalid), null);
    assert.equal(runLink(id, 1, invalid), null);
  }
});

test('review jumps to the first failed step, preserving sparse flow IDs and mixed causes', () => {
  const step = { name: 'Tap', status: 'failed', durationMs: 1, failureKind: 'product' };
  assert.deepEqual(reviewFailures([
    { idx: 3, name: 'Login', status: 'failed', steps: [{ ...step, status: 'passed' }, step, step] },
    { idx: 5, name: 'Retry', status: 'failed', failureKind: 'product', flaky: true, steps: [step] },
    { idx: 8, name: 'Login', status: 'aborted', failureKind: 'environment', flaky: true, steps: [step] },
    { idx: 9, name: 'Checkout', status: 'failed', failureKind: 'future' },
  ]), [
    { flow: 3, cause: 'product', target: 'flow-3-step-1', label: 'Login · Tap' },
    { flow: 5, cause: 'flaky', target: 'flow-5-step-0', label: 'Retry · Tap' },
    { flow: 8, cause: 'environment', target: 'flow-8-step-0', label: 'Login · Tap' },
    { flow: 9, cause: 'unknown', target: 'flow-9', label: 'Checkout' },
  ]);
});

test('suite playback stays available when the recorded case is outside the failure filter', () => {
  const movie = { play: () => {} };
  const recorded = { idx: 0, name: 'Passed', status: 'passed', suiteRecording: true, movie };
  const failed = { idx: 1, name: 'Failed', status: 'failed', failureKind: 'product' };
  for (const filter of [null, '', 'product']) {
    const review = failureReview([recorded, failed], filter);
    assert.equal(review.suite?.movie, movie);
    assert.equal(review.visible.includes(recorded), filter === null);
  }
  assert.equal(failureReview([{ ...recorded, suiteRecording: false }, failed], '').suite, undefined);
  assert.equal(failureReview([{ ...recorded, steps: [{ name: 'Tap', durationMs: 1, status: 'passed' }] }], null).suite, undefined);
});

test('failure review keeps navigation and counts scoped to the selected cause across retries and missing steps', () => {
  const flows = [
    { idx: 0, name: 'Retry', status: 'failed', failureKind: 'product', flaky: true },
    { idx: 1, name: 'Checkout', status: 'failed', failureKind: 'product' },
    { idx: 3, name: 'Device', status: 'aborted', failureKind: 'environment' },
    { idx: 4, name: 'Passed', status: 'passed' },
    { idx: 8, name: 'Checkout', status: 'failed', steps: [{ name: 'Tap', status: 'failed', failureKind: 'product', durationMs: 1 }] },
    { idx: 10, name: 'Stopped', status: 'failed' },
  ];
  const { visible, failures, positions, causes } = failureReview(flows, 'product');
  assert.deepEqual(visible.map(flow => flow.idx), [1, 8]);
  assert.deepEqual([...positions], [[1, 0], [8, 1]]);
  assert.deepEqual(causes.map(item => [item.value, item.count, item.first.flow]),
    [['product', 2, 1], ['flaky', 1, 0], ['environment', 1, 3], ['unknown', 1, 10]]);
  assert.equal(adjacentFailure(failures, null, 'j'), 'flow-1');
  assert.equal(adjacentFailure(failures, null, 'k'), 'flow-8-step-0');
  assert.equal(adjacentFailure(failures, 1, 'j'), 'flow-8-step-0');
  assert.equal(adjacentFailure(failures, 8, 'k'), 'flow-1');
  assert.equal(adjacentFailure(failures, 1, 'k'), undefined);
  assert.equal(adjacentFailure(failures, 8, 'j'), undefined);
  assert.equal(adjacentFailure(failures, null, 'g'), undefined);
  assert.equal(adjacentFailure([], null, 'k'), undefined);
  assert.equal(failureReview(flows, null).visible.length, 6);
  assert.equal(failureReview(flows, '').visible.length, 5);
  assert.equal(failureReview(flows, 'flaky').visible[0].idx, 0);
  assert.equal(failureReview(flows, 'unknown').visible[0].idx, 10);
});

test('run previews lead with grouped failures, preserving identities, step links and original report order', () => {
  const flows = [
    { idx: 0, name: 'Home', status: 'passed' },
    { idx: 1, name: 'Boot', status: 'aborted', failureKind: 'environment' },
    { idx: 3, name: 'Retry', status: 'failed', failureKind: 'product', flaky: true },
    { idx: 5, name: 'Login', status: 'failed', steps: [{ name: 'Tap', status: 'failed', failureKind: 'product', durationMs: 2 }] },
    { idx: 6, name: 'Timeout', status: 'failed' },
    { idx: 7, name: 'Login', status: 'failed', failureKind: 'product' },
    { idx: 9, name: 'Settings', status: 'running' },
  ];
  const { groups, remaining } = previewGroups(flows);
  assert.deepEqual(groups.map(group => [group.label, group.flows.map(flow => flow.idx)]),
    [['Product', [5, 7]], ['Flaky', [3]], ['Environment', [1]], ['Unclassified', [6]]]);
  assert.equal(firstFailedStep(groups[0].flows[0]), 0);
  assert.deepEqual(remaining.map(flow => flow.idx), [0, 9]);
  assert.deepEqual(flows.map(flow => flow.idx), [0, 1, 3, 5, 6, 7, 9]);
  assert.deepEqual(previewGroups(remaining), { groups: [], remaining });
  assert.deepEqual(previewGroups([]), { groups: [], remaining: [] });
  assert.deepEqual(previewGroups(groups[0].flows).remaining, []);
});

test('a live run stays readable when the selected cause disappears and navigation skips passed flows', () => {
  const flows = [
    { idx: 0, name: 'Checkout', status: 'failed', failureKind: 'product' },
    { idx: 3, name: 'Device', status: 'passed' },
    { idx: 8, name: 'Retry', status: 'failed' },
  ];
  const review = failureReview(flows, 'environment');
  assert.equal(review.cause, '');
  assert.deepEqual(review.visible.map(flow => flow.idx), [0, 8]);
  assert.equal(adjacentFailure(review.failures, 3, 'j'), 'flow-8');
  assert.equal(adjacentFailure(review.failures, 3, 'k'), 'flow-0');
  assert.deepEqual(failureReview([flows[1]], '').visible, [flows[1]]);
});

test('review ignores stale causes, unfinished flows and ordinary cancellations', () => {
  assert.deepEqual(reviewFailures([]), []);
  assert.deepEqual(reviewFailures(['passed', 'running', 'not-run', 'skipped', 'aborted'].map((status, idx) => ({
    idx, name: 'Search', status, failureKind: status === 'aborted' ? null : 'environment',
  }))), []);
});

test('a shared run distinguishes environment failures and presents suggestions without applying them', async () => {
  const page = fleetPage(address => address === '/api/v1/runs/sample' ? { status: 200, body: {
    id: 'sample', status: 'aborted', failureKind: 'environment', errorMessage: 'Device disconnected',
    serviceTier: { name: 'slim', keep: ['contacts', 'push'] },
    createdAt: NOW, finishedAt: NOW + 10, total: 2, passed: 0, failed: 1, skipped: 0,
    flows: [
      { idx: 0, name: 'Search', status: 'failed', steps: [{ name: 'tap', status: 'failed', durationMs: 12, suggestions: [{ yaml: 'tap: Continue' }] }] },
      { idx: 1, name: 'Checkout', status: 'not-run' },
    ],
  } } : { status: 401, body: {} }, '?run=sample');
  await settle();
  loadLibrary(page);
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const visible = texts(page.element('run-content'));
  assert.ok(visible.includes('Environment problem'));
  assert.ok(visible.includes('tap: Continue'));
  assert.ok(visible.includes('Not run'));
  assert.deepEqual(page.posted, []);
  const view = dashboard(page);
  const results = view.workspace().runs;
  assert.ok(results && 'run' in results);
  assert.equal(outcomeLabel(results.run), 'Environment problem');
  assert.equal(requestedServices(results.run.serviceTier, true), 'Requested services: slim · Keep: contacts, push');
  assert.ok(visible.includes('Requested services: slim · Keep: contacts, push'));
  assert.equal(outcomeLabel(results.run.flows[1]), 'Not run');
  assert.equal(results.run.flows[0].steps![0].suggestions![0].yaml, 'tap: Continue');
  assert.deepEqual(page.element('run-content').children, []);
  page.location.hash = '#macs';
  page.showView();
  assert.equal(view.workspace().runs, null);
});

test('the run preview links to the first failure, otherwise the step currently running', () => {
  const flow = { idx: 0, name: 'Booking', status: 'running', steps: [
    { status: 'passed', name: 'launch', durationMs: 80 },
    { status: 'running', name: 'tap', durationMs: 0 },
  ] };
  assert.equal(previewStep(flow), 1);
  assert.equal(previewStep({ ...flow, status: 'aborted' }), undefined);
  assert.equal(previewStep({ ...flow, steps: [] }), undefined);
  assert.equal(previewStep({ ...flow, steps: undefined }), undefined);
  flow.steps[0].status = 'failed';
  assert.equal(previewStep(flow), 0);
});

test('the timeline distinguishes waiting for a measurement from a zero-duration step', () => {
  for (const status of ['pending', 'not-run', 'running', 'skipped']) assert.equal(runDuration({ status, durationMs: 0 }), '');
  assert.equal(runDuration({ status: 'running', durationMs: 2350 }), '2.4 s');
  assert.equal(runDuration({ status: 'passed', durationMs: 0 }), '0 ms');
  assert.equal(runDuration({ status: 'failed' }), '');
});

test('live links on a run are local and follow the running flow on each device', async () => {
  const first = '00000000-0000-4000-8000-00000000a001';
  const second = '00000000-0000-4000-8000-00000000a002';
  const page = fleetPage(address => address === '/api/v1/runs/active' ? { status: 200, body: {
    id: 'active', status: 'running', createdAt: NOW,
    watchDevices: [{ id: first, sessionId: 'one', slot: 0 }, { id: second, sessionId: 'two', slot: 15 },
      { id: second, sessionId: 'two', slot: 16 }, { id: first, sessionId: 'one', slot: -1 },
      { id: 'https://example.com/other', sessionId: 'three', slot: 2 }],
    flows: [
      { idx: 0, name: 'Ready', status: 'passed', device: { sessionId: 'one' } },
      { idx: 1, name: 'Login', status: 'running', device: { sessionId: 'one', deviceName: 'Test phone', platform: 'android' } },
      { idx: 2, name: 'Search', status: 'running', device: { sessionId: 'two', deviceName: 'Test tablet' } },
    ],
  } } : { status: 401, body: {} }, '?run=active');
  await settle();
  loadLibrary(page);
  page.context.setTimeout = () => 0;
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  assert.equal(texts(page.element('run-content')).filter(text => text === 'Watch').length, 2);
  const result = dashboard(page).workspace().runs;
  assert.ok(result && 'run' in result);
  assert.deepEqual(JSON.parse(JSON.stringify(result.run.live)), [
    { href: `/watch#${first}`, name: 'Test phone', platform: 'android', flow: 'Login' },
    { href: `/watch#${second}`, name: 'Test tablet', flow: 'Search' },
  ]);
  assert.deepEqual(page.posted, []);
});

const watchAccount = async () => Response.json({ profile: { id: 'member' } });

function watchHarness(fetch = watchAccount) {
  const id = '00000000-0000-4000-8000-00000000a001';
  const node = (tag: string) => Object.assign(fakeNode(tag), { dataset: {}, querySelectorAll: () => [] });
  const nodes = new Map<string, ReturnType<typeof node>>();
  const get = (key: string) => {
    if (!nodes.has(key)) nodes.set(key, node(key));
    return nodes.get(key)!;
  };
  const line: number[][] = [];
  const canvas = get('watch-canvas');
  canvas.hidden = true;
  Object.assign(canvas, { getContext: () => ({
    drawImage() {}, beginPath() {}, stroke() {}, arc() {}, fill() {},
    moveTo(...point: number[]) { line.push(point); }, lineTo(...point: number[]) { line.push(point); },
  }) });
  const sockets: WatchSocket[] = [];
  class WatchSocket {
    onmessage?: (event: { data: unknown }) => void;
    onclose?: (event: { target: WatchSocket }) => void;
    constructor(url: URL) {
      assert.equal(url.href, `wss://fleet.example.com/api/watch/${id}`);
      sockets.push(this);
    }
    close() {}
    emit(message: unknown) { this.onmessage!({ data: JSON.stringify(message) }); }
  }
  const timers = new Map<number, () => void>();
  const lifecycle = new Map<string, () => void>();
  const document = Object.assign(new EventTarget(), { hidden: false, getElementById: get, createElement: node });
  const setHidden = (hidden: boolean) => {
    document.hidden = hidden;
    document.dispatchEvent(new Event('visibilitychange'));
  };
  const context = vm.createContext({
    document, URL, Blob, WebSocket: WatchSocket, AbortSignal,
    location: { href: `https://fleet.example.com/watch#${id}`, protocol: 'https:', hash: `#${id}` },
    setTimeout: (task: () => void, delay: number) => { timers.set(delay, task); return delay; },
    clearTimeout: (delay: number) => timers.delete(delay),
    addEventListener(name: string, handler: () => void) { lifecycle.set(name, handler); },
    createImageBitmap: async () => ({ width: 100, height: 200, close() {} }),
    fetch,
  });
  const script = new URL('../../Core/crates/tether-hub/web/watch.js', import.meta.url);
  vm.runInContext(readFileSync(script, 'utf8'), context);
  return { context, sockets, canvas, line, timers, get, lifecycle, setHidden };
}

async function watchPage() {
  const page = watchHarness();
  await settle();
  const socket = page.sockets[0];
  socket.emit({ state: 'live' });
  return { ...page, socket };
}

test('only hub watch states link a run, including late attachment and recovery after dropped events', async () => {
  const runId = '0362c1a2-7476-455f-beef-657eabe89a39';
  for (const state of ['live', 'lagged']) {
    const { socket, get } = await watchPage();
    const report = get('watch-report');
    socket.emit({ action: 'tap', flow: 1, step: 1, status: 'passed', runId });
    for (const value of [null, [runId], '//example.net', runId + '&case=1', runId + '#runs']) {
      socket.emit({ state, runId: value });
    }
    assert.equal(report.getAttribute('href'), null);
    socket.emit({ state, runId });
    assert.equal(report.hidden, false);
    assert.equal(report.getAttribute('href'), `/?run=${runId}#runs`);
    socket.emit({ state: 'ended' });
    assert.equal(report.getAttribute('href'), `/?run=${runId}#runs`);
  }
});

test('watch is receive-only, coalesces steps, draws gestures and keeps the last screen on reconnect', async () => {
  const { context, socket, sockets, canvas, line, timers, get } = await watchPage();
  socket.onmessage!({ data: new ArrayBuffer(8) });
  await settle();
  const event = { flow: 1, step: 1, action: 'type', characters: 9, text: 'sensitive' };
  socket.emit(null);
  socket.onmessage!({ data: '{' });
  for (const invalid of [{ step: 0 }, { flow: -1 }, { characters: -1 }, { action: 'unknown' },
    { point: [2, 0] }, { point: [0] }, { point: ['0', 1] }, { action: 'swipe', end: [1, 1] }]) {
    socket.emit({ ...event, status: 'running', ...invalid });
  }
  assert.ok(texts(get('watch-activity')).includes('No steps received yet.'));
  socket.emit({ ...event, status: 'running' });
  socket.emit({ ...event, status: 'passed' });
  assert.ok(texts(get('watch-activity')).includes('1. Type 9 characters'));
  assert.ok(!texts(get('watch-activity')).includes('Running'));
  socket.emit({ flow: 1, step: 1, direct: true, action: 'install', status: 'running', name: 'sensitive' });
  socket.emit({ flow: 1, step: 1, direct: true, action: 'install', status: 'passed', name: 'sensitive' });
  const labels = texts(get('watch-activity'));
  assert.ok(labels.includes('Flow 1') && labels.includes('Device actions'));
  assert.ok(labels.includes('1. Type 9 characters') && labels.includes('1. Install build'));
  assert.ok(!labels.includes('Running') && !labels.includes('sensitive'));
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  for (let step = 2; step <= 103; step++) socket.emit({ flow: 1, step, action: 'key', key: 'sensitive', status: 'passed' });
  socket.emit({ flow: 1, step: 104, action: 'swipe', point: [0.5, 0.9], end: [0.2, 0.1], status: 'passed' });
  assert.deepEqual(line, [[50, 180], [20, 20]]);
  assert.equal(context.latest.groups[0].rows.length, 100);
  assert.equal(context.latest.groups[0].rows[0].step, 5);
  assert.doesNotMatch(JSON.stringify(context.latest), /sensitive/);
  socket.onclose!({ target: socket });
  await settle();
  assert.equal(canvas.hidden, false);
  timers.get(1000)!();
  await settle();
  assert.equal(sockets.length, 2);
  sockets[1].emit({ state: 'ended' });
  await settle();
  assert.equal(get('watch-status').textContent, 'Session ended');
  assert.equal(canvas.hidden, false);
  assert.equal(context.latest.groups[0].rows.length, 100);
  assert.equal(timers.has(1000), false);
});

test('Watch reports a stalled source and resumes on the same read-only connection', async () => {
  const { socket, sockets, get, timers } = await watchPage();
  socket.emit({ state: 'stalled' });
  assert.equal(get('watch-status').textContent, 'Waiting for updates');
  assert.equal(get('watch-placeholder').textContent, 'Waiting for updates');
  assert.equal(get('watch-retry').hidden, true);
  socket.emit({ state: 'live' });
  assert.equal(get('watch-status').textContent, 'Live');
  assert.equal(get('watch-placeholder').textContent, 'Waiting for the device screen…');
  assert.equal(sockets.length, 1);
  assert.equal(timers.size, 0);
});

test('Watch discards a pending and queued picture after takeover, leaving or reconnecting', async () => {
  for (const end of ['takeover', 'pagehide', 'reconnect']) {
    const { context, socket, sockets, canvas, lifecycle, timers } = await watchPage();
    let release!: () => void;
    let closed = 0, started = 0;
    context.createImageBitmap = () => new Promise(resolve => {
      started++;
      release = () => resolve({ width: 100, height: 200, close() { closed++; } });
    });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    if (end === 'takeover') socket.emit({ state: 'ended' });
    if (end === 'pagehide') lifecycle.get('pagehide')!();
    if (end === 'reconnect') {
      socket.onclose!({ target: socket });
      await settle();
      timers.get(1000)!();
      await settle();
      sockets[1].emit({ state: 'live' });
    }
    release();
    await settle();
    assert.equal(canvas.hidden, true, end);
    assert.equal(closed, 1, end);
    assert.equal(started, 1, end);
    if (end === 'reconnect') {
      sockets[1].onmessage!({ data: new ArrayBuffer(8) });
      release();
      await settle();
      assert.equal(canvas.hidden, false);
    }
  }
});

test('Watch stops retrying and clears the previous account’s picture and activity on lost access', async () => {
  for (const status of [200, 401, 403]) {
    const { context, socket, canvas, get, timers } = await watchPage();
    socket.emit({ state: 'live', runId: '0362c1a2-7476-455f-beef-657eabe89a39' });
    socket.emit({ flow: 1, step: 1, action: 'tap', status: 'running' });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    await settle();
    assert.equal(canvas.hidden, false);
    context.fetch = async () => Response.json({}, { status });
    socket.onclose!({ target: socket });
    await settle();
    assert.equal(get('watch-status').textContent, 'Sign in to watch.');
    assert.equal(get('watch-report').getAttribute('href'), null);
    assert.equal(canvas.hidden, true);
    assert.ok(texts(get('watch-activity')).includes('No steps received yet.'));
    assert.equal(timers.has(1000), false);
  }
});

test('Watch checks access when sign-out arrives as an end notice or while an ended tab is away', async () => {
  for (const away of [false, true]) {
    const { context, socket, canvas, get, timers, sockets, lifecycle } = await watchPage();
    socket.emit({ state: 'live', runId: '0362c1a2-7476-455f-beef-657eabe89a39' });
    socket.emit({ flow: 1, step: 1, action: 'tap', status: 'passed' });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    await settle();
    const signedOut = async () => Response.json({ profile: null });
    if (!away) context.fetch = signedOut;
    socket.emit({ state: 'ended' });
    await settle();
    if (away) {
      assert.equal(canvas.hidden, false);
      assert.equal(get('watch-status').textContent, 'Session ended');
      lifecycle.get('pagehide')!();
      context.fetch = signedOut;
      lifecycle.get('pageshow')!();
      await settle();
    }
    assert.equal(get('watch-status').textContent, 'Sign in to watch.');
    assert.equal(canvas.hidden, true);
    assert.equal(get('watch-report').getAttribute('href'), null);
    assert.ok(texts(get('watch-activity')).includes('No steps received yet.'));
    assert.equal(timers.has(1000), false);
    assert.equal(sockets.length, 1);
  }
});

const verification = { flow: 3, attempt: 2, steps: 3, refined: false };
const verifiedSource = '# MCP capture verified on try 2 (2 recorded steps).\nname: Demo\nsteps: [clear_state, launch, back]\n';

test('Watch needs a member even on an unconfigured local hub and ignores a superseded first check', async () => {
  for (const account of [{ initialized: false, setup: true }, { initialized: true, setup: false }, { profile: null }]) {
    const page = watchHarness(async () => Response.json(account));
    await settle();
    assert.equal(page.sockets.length, 0);
    assert.equal(page.get('watch-status').textContent, 'Sign in to watch.');
  }

  const first = Promise.withResolvers<Response>();
  const page = watchHarness(() => first.promise);
  assert.equal(page.sockets.length, 0);
  page.lifecycle.get('pagehide')!();
  page.context.fetch = watchAccount;
  page.lifecycle.get('pageshow')!();
  await settle();
  assert.equal(page.sockets.length, 1);
  page.sockets[0].emit({ state: 'live' });
  first.resolve(new Response(null, { status: 401 }));
  await settle();
  assert.equal(page.sockets.length, 1);
  assert.equal(page.get('watch-status').textContent, 'Live');
});

test('Watch binds the first viewer before an end, reconnect or return can change accounts', async () => {
  for (const change of ['end', 'reconnect', 'pageshow', 'visible']) {
    const { context, socket, sockets, canvas, get, setHidden, lifecycle, timers } = await watchPage();
    const oldMessage = socket.onmessage!;
    const oldClose = socket.onclose!;
    socket.emit({ state: 'live', runId: '0362c1a2-7476-455f-beef-657eabe89a39' });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    socket.emit({ verification, result: { status: 'passed', yaml: verifiedSource } });
    await settle();
    vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
    const file = context.latest.groups[0].file;
    let exports = 0;
    context.navigator = { clipboard: { writeText: () => { exports++; } } };
    context.document.createElement = () => ({ click() { exports++; } });
    context.URL = class extends URL { static createObjectURL() { return 'blob:local'; } };
    assert.equal(canvas.hidden, false);
    assert.equal(get('watch-report').hidden, false);
    await file.copy();
    file.download();
    assert.equal(exports, 2);

    const account = Promise.withResolvers<Response>();
    context.fetch = () => account.promise;
    if (change === 'end') socket.emit({ state: 'ended' });
    if (change === 'reconnect') oldClose({ target: socket });
    if (change === 'pageshow') {
      lifecycle.get('pagehide')!();
      lifecycle.get('pageshow')!();
    }
    if (change === 'visible') { setHidden(true); setHidden(false); }
    const concealed = canvas.hidden && get('watch-activity').hidden && get('watch-report').hidden;
    await file.copy();
    file.download();
    account.resolve(Response.json({ profile: { id: 'other' } }));
    await settle();
    assert.equal(get('watch-status').textContent, 'Sign in to watch.', change);
    assert.ok(concealed, 'previous contents stayed hidden while the account check was pending');
    assert.equal(exports, 2);
    assert.equal(get('watch-report').getAttribute('href'), null);
    assert.equal(context.latest.groups.length, 0);
    await file.copy();
    file.download();
    assert.equal(exports, 2);
    oldMessage({ data: JSON.stringify({ state: 'live' }) });
    oldMessage({ data: new ArrayBuffer(8) });
    oldClose({ target: socket });
    await settle();
    assert.equal(get('watch-status').textContent, 'Sign in to watch.');
    assert.equal(canvas.hidden, true);
    assert.equal(sockets.length, 1);
    assert.deepEqual([...timers.keys()], [30000], 'only the blob cleanup timer remains');
  }
});

test('Watch keeps private activity in the background but only paints and exports after confirming the same viewer', async () => {
  const { context, socket, sockets, canvas, get, line, setHidden } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  let copies = 0;
  context.navigator = { clipboard: { writeText: () => { copies++; } } };
  const account = Promise.withResolvers<Response>();
  context.fetch = () => account.promise;
  setHidden(true);
  socket.emit({ verification, result: { status: 'passed', yaml: verifiedSource } });
  socket.onmessage!({ data: new ArrayBuffer(8) });
  await settle();
  const file = context.latest.groups[0].file;
  await file.copy();
  assert.equal(copies, 0);
  assert.ok(canvas.hidden && get('watch-activity').hidden);

  setHidden(false);
  socket.emit({ state: 'live', runId: '0362c1a2-7476-455f-beef-657eabe89a39' });
  socket.emit({ flow: 4, step: 1, action: 'swipe', status: 'passed', point: [0.5, 0.9], end: [0.2, 0.1] });
  socket.onmessage!({ data: new ArrayBuffer(8) });
  await settle();
  await file.copy();
  assert.equal(copies, 0);
  assert.ok(canvas.hidden && get('watch-activity').hidden && get('watch-report').hidden);
  assert.deepEqual(line, []);
  assert.equal(get('watch-placeholder').textContent, 'Checking sign-in…');

  account.resolve(await watchAccount());
  await settle();
  assert.equal(sockets.length, 1);
  assert.ok(!canvas.hidden && !get('watch-activity').hidden && !get('watch-report').hidden);
  assert.deepEqual(line, [[50, 180], [20, 20]]);
  await file.copy();
  assert.equal(copies, 1);
});

test('a viewer limit cannot cancel the account check when returning to Watch', async () => {
  for (const allowed of [true, false]) {
    const { context, sockets, setHidden, get } = watchHarness();
    await settle();
    setHidden(true);
    context.fetch = allowed ? watchAccount : async () => new Response(null, { status: 401 });
    setHidden(false);
    sockets[0].emit({ state: 'full' });
    await settle();
    const reason = allowed ? 'Four viewers are already connected.' : 'Sign in to watch.';
    assert.equal(get('watch-placeholder').textContent, reason);
    assert.equal(get('watch-status').textContent, reason);
    assert.equal(sockets.length, 1);
  }
});

test('Watch checks again after temporary failure and never runs an obsolete reconnect timer', async () => {
  const page = watchHarness(async () => new Response(null, { status: 503 }));
  await settle();
  assert.equal(page.sockets.length, 0);
  page.context.fetch = watchAccount;
  page.timers.get(1000)!();
  await settle();
  assert.equal(page.sockets.length, 1);
  const socket = page.sockets[0];
  socket.emit({ state: 'live' });
  socket.onmessage!({ data: new ArrayBuffer(8) });
  await settle();
  socket.onclose!({ target: socket });
  await settle();
  const obsolete = page.timers.get(1000)!;
  page.lifecycle.get('pagehide')!();
  page.context.fetch = async () => Response.json({ profile: { id: 'other' } });
  page.lifecycle.get('pageshow')!();
  await settle();
  obsolete();
  await settle();
  assert.equal(page.sockets.length, 1);
  assert.equal(page.get('watch-status').textContent, 'Sign in to watch.');
  assert.equal(page.canvas.hidden, true);
});

test('Watch rechecks an ended tab on return and clears the last picture, activity and YAML on lost access', async () => {
  for (const next of [null, { id: 'other' }]) {
    const { context, socket, sockets, canvas, get, setHidden, lifecycle, timers } = await watchPage();
    let checks = 0;
    let profile: { id: string } | null = { id: 'member' };
    context.fetch = async () => { checks++; return Response.json({ profile }); };
    setHidden(true);
    setHidden(false);
    await settle();
    assert.equal(checks, 1);
    assert.equal(sockets.length, 1);
    assert.equal(get('watch-status').textContent, 'Live');
    socket.emit({ state: 'live', runId: '0362c1a2-7476-455f-beef-657eabe89a39' });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    socket.emit({ flow: 1, step: 1, action: 'tap', status: 'passed' });
    socket.emit({ verification, result: { status: 'passed', yaml: verifiedSource } });
    await settle();
    socket.emit({ state: 'ended' });
    await settle();
    setHidden(true);
    assert.equal(checks, 2);
    setHidden(false);
    await settle();
    assert.equal(checks, 3);
    assert.equal(get('watch-status').textContent, 'Session ended');
    assert.equal(canvas.hidden, false);
    assert.ok(texts(get('watch-activity')).includes('1. Tap'));
    assert.deepEqual(buttons(get('watch-activity')).map(button => button.textContent), ['Copy YAML', 'Download']);
    vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
    const file = context.latest.groups[1].file;
    setHidden(true);
    profile = next;
    setHidden(false);
    await settle();
    assert.equal(checks, 4);
    assert.equal(get('watch-status').textContent, 'Sign in to watch.');
    assert.equal(get('watch-report').getAttribute('href'), null);
    assert.equal(canvas.hidden, true);
    assert.equal(context.latest.groups.length, 0);
    assert.equal(context.latest.received, 0);
    let exports = 0;
    context.navigator = { clipboard: { writeText: () => { exports++; } } };
    context.document.createElement = () => ({ click() { exports++; } });
    context.URL = class extends URL { static createObjectURL() { return 'blob:local'; } };
    await file.copy();
    file.download();
    assert.equal(exports, 0);
    lifecycle.get('pagehide')!();
    lifecycle.get('pageshow')!();
    assert.equal(timers.has(1000), false);
    assert.equal(sockets.length, 1);
  }
});

test('Watch ignores an older ended-tab check that completes after the current verdict', async () => {
  for (const allowed of [true, false]) {
    const { context, socket, sockets, canvas, setHidden, get } = await watchPage();
    let release!: (reply: Response) => void;
    context.fetch = () => new Promise(resolve => { release = resolve; });
    socket.onmessage!({ data: new ArrayBuffer(8) });
    await settle();
    socket.emit({ state: 'ended' });
    setHidden(true);
    const signedIn = () => Response.json({ profile: { id: 'member' } });
    const signedOut = () => new Response(null, { status: 401 });
    context.fetch = allowed ? signedIn : signedOut;
    setHidden(false);
    await settle();
    release(allowed ? signedOut() : signedIn());
    await settle();
    assert.equal(get('watch-status').textContent, allowed ? 'Session ended' : 'Sign in to watch.');
    assert.equal(canvas.hidden, !allowed);
    assert.equal(sockets.length, 1);
  }
});

test('Watch distinguishes missing outcomes from actual failures and accepts late results after a gap', async () => {
  const { context, socket, get } = await watchPage();
  const event = { flow: 1, step: 1, action: 'tap', status: 'running' };
  socket.emit(event);
  socket.emit({ ...event, step: 2, status: 'passed' });
  socket.emit({ state: 'lagged' });
  const labels = texts(get('watch-activity'));
  assert.ok(labels.includes('Unknown') && labels.includes('Passed') && !labels.includes('Running'));
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const rows = () => context.latest.groups[0].rows.map((row: { outcome: string }) => row.outcome).join(',');
  assert.equal(rows(), 'Unknown,Passed');
  assert.equal(context.latest.failure, undefined);
  socket.emit({ ...event, status: 'failed' });
  socket.emit({ ...event, step: 3 });
  assert.equal(rows(), 'Failed,Passed,Running');
  socket.emit({ state: 'ended' });
  assert.equal(rows(), 'Failed,Passed,No result');
  assert.equal(context.latest.failure.step, 1);
  assert.equal(context.latest.received, 3);
});

test('Watch tracks a retry at the same flow and step even when its result goes missing', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const event = { flow: 1, step: 1, action: 'tap', status: 'running' };
  socket.emit({ ...event, status: 'failed' });
  assert.equal(context.latest.failure.step, 1);
  socket.emit(event);
  assert.equal(context.latest.groups[0].rows[0].status, 'failed');
  assert.equal(context.latest.groups[1].rows[0].status, 'running');
  socket.emit({ state: 'ended' });
  assert.equal(context.latest.groups[1].rows[0].outcome, 'No result');
  assert.equal(context.latest.failure.id, context.latest.groups[0].id);
  assert.equal(context.latest.received, 2);
});

test('Watch keeps failures in their own flow attempts after a shorter retry and a recovery', async () => {
  const { context, socket, get } = await watchPage();
  const first = { flow: 1, step: 1, action: 'turn_on', status: 'running' };
  const second = { flow: 1, step: 2, action: 'visible', status: 'failed' };
  socket.emit(first);
  socket.emit({ ...first, status: 'passed' });
  socket.emit(second);
  socket.emit(second);
  socket.emit(first);
  socket.emit({ ...first, point: [0.3, 0.7] });
  socket.emit({ ...first, status: 'failed' });
  assert.ok(texts(get('watch-activity')).includes('Flow 1 · Attempt 2'));
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  socket.emit(first);
  socket.emit({ ...first, status: 'passed' });
  socket.emit({ ...second, status: 'passed' });
  const { groups, targets, received } = context.latest;
  assert.equal(received, 5);
  assert.equal(groups.length, 3);
  assert.equal(groups[0].rows[1].status, 'failed');
  assert.equal(groups[1].rows.length, 1);
  assert.equal(groups[1].rows[0].status, 'failed');
  assert.equal(groups[2].title, 'Flow 1 · Attempt 3');
  assert.equal(groups[2].rows[1].status, 'passed');
  assert.notEqual(groups[0].id, groups[1].id);
  assert.deepEqual(Array.from(targets, (target: { id: string; step: number }) => [target.id, target.step]),
    [[groups[0].id, 2], [groups[1].id, 1]]);
});

test('Watch keeps the first failure seen by a viewer who missed step 1', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const first = { flow: 1, step: 1, action: 'tap', status: 'running' };
  const second = { ...first, step: 2 };
  socket.emit({ ...second, status: 'failed' });
  socket.emit(first);
  socket.emit({ ...first, point: [0.3, 0.7] });
  socket.emit({ ...first, status: 'passed' });
  socket.emit(second);
  socket.emit({ ...second, status: 'passed' });
  const { groups, failure, received } = context.latest;
  assert.equal(received, 3);
  assert.equal(groups.length, 2);
  assert.equal(groups[0].rows[0].status, 'failed');
  assert.equal(groups[1].rows[1].status, 'passed');
  assert.equal(failure.id, groups[0].id);
  assert.equal(failure.step, 2);
});

test('Watch coalesces interrupted and non-flow updates without creating retries', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const first = { flow: 1, step: 1, action: 'tap', status: 'running' };
  socket.emit(first);
  socket.emit({ state: 'lagged' });
  socket.emit(first);
  socket.emit({ ...first, status: 'passed' });
  for (const extra of [{ direct: true }, { test: 1 }, { verification, flow: verification.flow }]) {
    socket.emit({ ...first, ...extra, status: 'failed' });
    socket.emit({ ...first, ...extra });
    socket.emit({ ...first, ...extra, status: 'passed' });
  }
  assert.equal(context.latest.received, 4);
  assert.equal(context.latest.groups.length, 4);
  assert.equal(context.latest.targets.length, 0);
});

test('Watch bounds flow attempts even after their first steps leave the timeline', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const first = { flow: 1, step: 1, action: 'tap', status: 'running' };
  for (let step = 1; step <= 101; step++) socket.emit({ ...first, step, status: step === 101 ? 'failed' : 'passed' });
  socket.emit(first);
  assert.equal(context.latest.groups.length, 2);
  assert.equal(context.latest.groups[0].rows.length, 99);
  assert.equal(context.latest.targets[0].step, 101);
  for (let step = 1; step <= 100; step++) socket.emit({ ...first, step, status: 'passed' });
  assert.equal(context.latest.groups.length, 1);
  assert.equal(context.latest.groups[0].title, 'Flow 1 · Attempt 2');
  assert.equal(context.latest.groups[0].rows.length, 100);
  assert.equal(context.latest.targets.length, 0);
  assert.equal(context.latest.received, 201);
});

test('Watch accepts a verification result after restoring the page and preserves explicit failure locations', async () => {
  const { context, socket, sockets, lifecycle } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const event = { verification, flow: verification.flow, step: 1, action: 'clear_state', status: 'running' };
  socket.emit(event);
  lifecycle.get('pagehide')!();
  lifecycle.get('pageshow')!();
  await settle();
  const group = () => context.latest.groups[0];
  assert.equal(group().result.status, 'unknown');
  assert.equal(group().rows[0].status, 'unknown');
  sockets[1].emit({ ...event, step: 2, action: 'tap' });
  sockets[1].emit({ verification, result: { status: 'failed', step: 2 } });
  assert.equal(group().result.status, 'failed');
  assert.equal(group().rows[0].outcome, 'No result');
  assert.equal(group().rows[1].outcome, 'Failed');
  assert.equal(context.latest.failure.step, 2);
  assert.equal(context.latest.received, 2);
});

test('Watch reconnect marks an interrupted step unknown without confusing it with new activity', async () => {
  const { context, socket, sockets, timers } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const event = { flow: 1, step: 1, action: 'tap', status: 'running' };
  socket.emit(event);
  socket.onclose!({ target: socket });
  await settle();
  assert.equal(context.latest.groups[0].rows[0].status, 'unknown');
  timers.get(1000)!();
  await settle();
  sockets[1].emit({ ...event, status: 'passed' });
  assert.equal(context.latest.groups[0].rows[0].status, 'passed');
  assert.equal(context.latest.received, 1);
  assert.equal(context.latest.failure, undefined);
});

test('watch groups captured actions, preserves distinct flow steps and closes Test on verification', async () => {
  const { context, socket, get } = await watchPage();
  const activity = get('watch-activity');
  const direct = { flow: 1, step: 1, test: 1, action: 'tap', direct: true };
  socket.emit({ ...direct, status: 'running' });
  socket.emit({ ...direct, status: 'passed' });
  socket.emit({ ...direct, direct: false, action: 'visible', status: 'passed' });
  socket.emit({ ...direct, flow: 2, action: 'query', status: 'passed' });
  assert.deepEqual(texts(activity).filter(text => /^\d+\./.test(text)), ['1. Tap', '2. Flow 1 · Check visible', '3. Read UI tree']);
  socket.emit({ verification });
  assert.equal(Reflect.get(activity.children[1], 'open'), false);
  socket.emit({ verification, flow: 3, step: 1, action: 'clear_state', status: 'failed' });
  socket.emit({ verification, result: { status: 'failed', step: 1 } });
  assert.ok(texts(activity).includes('Reset failed'));
  assert.equal(buttons(activity).length, 0);
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  socket.emit({ ...direct, test: 2, flow: 4, status: 'passed' });
  const next = { ...verification, flow: 4, attempt: 3, name: 'Demo' };
  socket.emit({ verification: next, flow: 4, step: 3, action: 'tap', status: 'failed' });
  socket.emit({ verification: next, result: { status: 'failed', step: 3 } });
  const groups = context.latest.groups;
  assert.equal(groups.length, 4);
  assert.equal(groups[0].collapsed, true);
  assert.equal(groups[1].title, 'Verify · try 2');
  assert.equal(groups[2].collapsed, true);
  assert.equal(groups[2].rows[0].step, 1);
  assert.equal(groups[3].title, 'Verify · try 3 · Demo');
  assert.equal(groups[3].result.label, 'Failed at step 3');
  assert.equal(groups[3].file, undefined);
});

test('watch counts distinct arrivals and finds the latest failure across interleaved and pruned groups', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const first = { flow: 1, step: 1, action: 'tap', status: 'running' };
  socket.emit(first);
  socket.emit({ ...first, flow: 2, status: 'failed' });
  socket.emit({ ...first, status: 'failed' });
  socket.emit({ ...first, flow: 2, status: 'failed' });
  socket.emit({ state: 'lagged' });
  socket.emit({ ...first, step: -1 });
  assert.equal(context.latest.received, 2);
  assert.equal(context.latest.failure.id, 'flow:1');
  assert.equal(context.latest.targets.map((target: { id: string }) => target.id).join(','), 'flow:2,flow:1');
  assert.equal(context.latest.failure.step, 1);
  for (let step = 2; step <= 100; step++) socket.emit({ ...first, step, status: 'passed' });
  assert.equal(context.latest.received, 101);
  assert.equal(context.latest.failure.id, 'flow:2');
  assert.equal(context.latest.targets.length, 1);
  socket.emit({ ...first, step: 101, status: 'passed' });
  assert.equal(context.latest.failure, undefined);
  assert.equal(context.latest.targets.length, 0);
  socket.emit({ verification, result: { status: 'unavailable' } });
  assert.equal(context.latest.failure.id, 'verify:3');
  assert.equal(context.latest.failure.step, undefined);
  socket.emit({ verification: { ...verification, flow: 4 }, result: { status: 'failed', step: 2 } });
  socket.emit({ state: 'ended' });
  assert.equal(context.latest.failure.id, 'verify:4');
  assert.equal(context.latest.failure.step, 2);
  assert.equal(context.latest.received, 102);
  assert.equal(context.latest.targets.length, 2);
});

test('watch failure navigation merges verification reports and removes recovered attempts', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const event = { verification, flow: verification.flow, step: 2, action: 'tap', status: 'failed' };
  const other = { flow: verification.flow, step: 2, action: 'visible', status: 'failed' };
  socket.emit(event);
  socket.emit(other);
  socket.emit({ verification, result: { status: 'failed', step: 2 } });
  const locations = () => Array.from(context.latest.targets, (target: { id: string; step: number }) => [target.id, target.step]);
  assert.deepEqual(locations(), [['flow:3', 2], ['verify:3', 2]]);
  socket.emit({ ...other, status: 'running' });
  assert.deepEqual(locations(), [['verify:3', 2]]);
  socket.emit({ ...other, status: 'passed' });
  socket.emit({ ...other, step: 3, status: 'running' });
  socket.emit({ state: 'lagged' });
  assert.deepEqual(locations(), [['verify:3', 2]]);
  socket.emit({ ...other, step: 3 });
  assert.deepEqual(locations(), [['verify:3', 2], ['flow:3', 3]]);
});

test('watch retains verified files after 100 rows and uses only explicit local copy and download actions', async () => {
  const { context, socket, timers, get } = await watchPage();
  const copies: string[] = [];
  const downloads: string[] = [];
  const revoked: string[] = [];
  let content: Blob | undefined;
  context.navigator = { clipboard: { writeText: async (text: string) => { copies.push(text); } } };
  context.URL = class extends URL {
    static createObjectURL(blob: Blob) { content = blob; return 'blob:local'; }
    static revokeObjectURL(url: string) { revoked.push(url); }
  };
  const create = context.document.createElement;
  context.document.createElement = (tag: string) => tag === 'a' ? {
    download: '', href: '', click() { downloads.push(`${this.href}:${this.download}`); },
  } : create(tag);
  socket.emit({ verification, result: { status: 'passed', yaml: verifiedSource } });
  assert.deepEqual(buttons(get('watch-activity')).map(button => button.textContent), ['Copy YAML', 'Download']);
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  for (let step = 1; step <= 135; step++) {
    socket.emit({ flow: 4, step, action: 'scroll', point: [0.5, 0.8], end: [0.5, 0.2], status: 'passed' });
  }
  socket.emit({ state: 'ended' });
  await settle();
  const [kept, recent] = context.latest.groups;
  assert.equal(kept.result.label, 'Passed');
  assert.equal(kept.rows.length, 0);
  assert.equal(recent.rows.length, 100);
  assert.equal(recent.rows[0].step, 36);
  assert.equal(copies.length + downloads.length, 0);
  await kept.file.copy();
  assert.deepEqual(copies, [verifiedSource]);
  assert.equal(context.latest.groups[0].notice, 'Copied');
  context.navigator = {};
  await kept.file.copy();
  assert.match(context.latest.groups[0].notice, /Cannot copy/);
  kept.file.download();
  assert.deepEqual(downloads, ['blob:local:verified-flow-3.yaml']);
  assert.equal(await content?.text(), verifiedSource);
  timers.get(30000)!();
  assert.deepEqual(revoked, ['blob:local']);
});

test('watch ignores malformed capture metadata and never adds YAML actions to rejected or oversized attempts', async () => {
  const { context, socket } = await watchPage();
  vm.runInContext('connectWatchDashboard(view => globalThis.latest = view)', context);
  const passed = { status: 'passed', yaml: verifiedSource };
  for (const invalid of [{ flow: 0 }, { attempt: 1.5 }, { steps: -1 }, { refined: 'yes' }, { name: 'a\nb' }, { name: 'é'.repeat(65) }]) {
    socket.emit({ verification: { ...verification, ...invalid }, result: passed });
  }
  for (const result of [null, { ...passed, status: 'failed', step: 1 }, { ...passed, oversized: true },
    { ...passed, yaml: verifiedSource + '\n'.repeat(16384) }, { ...passed, yaml: 'arbitrary' },
    { status: 'failed', step: 4 }, { status: 'unavailable', yaml: verifiedSource }]) {
    socket.emit({ verification, result });
  }
  assert.equal(context.latest.groups.length, 0);
  socket.emit({ verification, result: { status: 'unavailable' } });
  socket.emit({ verification, result: passed });
  socket.emit({ verification: { ...verification, flow: 4, refined: true }, result: { status: 'passed', oversized: true } });
  assert.match(context.latest.groups[0].result.label, /Preflight failed/);
  assert.match(context.latest.groups[1].result.label, /too large/);
  assert.equal(context.latest.groups[0].file, undefined);
  assert.equal(context.latest.groups[1].file, undefined);
  socket.emit({ verification: { ...verification, flow: 5, attempt: 3 } });
  socket.emit({ state: 'ended' });
  assert.equal(context.latest.groups[2].result.status, 'unknown');
  assert.equal(context.latest.groups[2].file, undefined);
});

test('patch links open the matching step and reject stale or invalid targets', () => {
  const id = '00000000-0000-0000-0000-00000000a001';
  const run = { id, total: 4 };
  assert.equal(selectorPatchLink(run), null);
  assert.equal(selectorPatchLink({ ...run, selectorPatchTarget: { flow: 2, step: 0 } }), `/?run=${id}&case=3&step=1#runs`);
  for (const [flow, step] of [[-1, 0], [4, 1], [0, -1], [2, NaN], [0, 10000]]) {
    assert.equal(selectorPatchLink({ ...run, selectorPatchTarget: { flow, step } }), null);
  }
});

test('selector reviews preserve original step positions and keep outdated patches copy-only', () => {
  const patch = [{ op: 'replace', path: '/steps/1/tap', value: { id: 'submit' } }] as const;
  const yaml = JSON.stringify(patch[0].value);
  const first = { name: 'launch', status: 'passed', durationMs: 5 };
  const failed: Parameters<typeof selectorReviews>[0][number] = { name: 'tap', status: 'failed', durationMs: 10, suggestions: [{ yaml, patch: [patch[0]] }, { yaml: 'legacy' }] };
  const copyOnly = [{ yaml }, { yaml: 'legacy' }];
  assert.deepEqual(selectorReviews([first, failed], 1), failed.suggestions);
  assert.deepEqual(selectorReviews([failed], 0), copyOnly);
  assert.deepEqual(selectorReviews([first, failed, first], 1), copyOnly);
  assert.deepEqual(selectorReviews([first, { ...failed, name: 'pinch' }], 1), copyOnly);
  assert.deepEqual(selectorReviews([first, { ...failed, status: 'passed' }], 1), []);
  assert.deepEqual(selectorReviews([], 0), []);
});

test('selector patch review copies only the selected operation, never an entire flow', async () => {
  const id = '00000000-0000-0000-0000-00000000a001';
  const patch = [{ op: 'replace', path: '/steps/0/long_press/target', value: { id: 'submit', within: 3 } }];
  const yaml = JSON.stringify(patch[0].value);
  const suggestions = [{ yaml, patch }, { yaml: 'legacy selector' }];
  const page = fleetPage(address => address === `/api/v1/runs/${id}` ? { status: 200, body: {
    id, status: 'failed', createdAt: NOW, flows: [
      { idx: 0, name: 'Submit', status: 'failed', steps: [{ name: 'long_press', status: 'failed', durationMs: 1, suggestions }] },
    ],
  } } : { status: 401, body: {} }, `?run=${id}`);
  await settle();
  loadLibrary(page);
  const writes: string[] = [];
  page.context.navigator.clipboard = { writeText: async (text: string) => { writes.push(text); } };
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const content = page.element('run-content');
  assert.ok(texts(content).includes('Review patch · /steps/0/long_press/target'));
  const controls = buttons(content).filter(button => button.textContent.startsWith('Copy'));
  assert.deepEqual(controls.map(button => button.textContent), ['Copy Selector', 'Copy Patch', 'Copy Selector']);
  assert.deepEqual(writes, []);
  await controls[1].listeners.get('click')!({});
  await controls[0].listeners.get('click')!({});
  assert.deepEqual(writes, [JSON.stringify(patch, null, 2), yaml]);
  page.context.navigator.clipboard = undefined;
  await controls[2].listeners.get('click')!({});
  assert.equal(controls[2].textContent, 'Select the text to copy it');
  assert.deepEqual(page.posted, []);
});

test('Runs show switch outcomes without inferring a press from status or echoing unknown evidence', async () => {
  const id = '00000000-0000-0000-0000-00000000a001';
  const rows = [
    { name: 'turn_on', status: 'passed', stateChange: 'already_satisfied' },
    { name: 'turn_off', status: 'passed', stateChange: 'changed', reach: 'verified', effect: 'confirmed' },
    { name: 'turn_off', status: 'failed', stateChange: 'refused' },
    { name: 'turn_on', status: 'failed', stateChange: 'failed', reach: 'verified', effect: 'failed' },
    { name: 'turn_on', status: 'failed', stateChange: 'uncertain' },
    { name: 'turn_off', status: 'failed', stateChange: 'uncertain', reach: 'verified' },
    { name: 'turn_on', status: 'passed' },
    { name: 'turn_off', status: 'failed', stateChange: 'private value' },
    { name: 'tap', status: 'passed', stateChange: 'already_satisfied' },
    { name: 'turn_on', status: 'failed', stateChange: 'already_satisfied' },
  ];
  const page = fleetPage(address => address === `/api/v1/runs/${id}` ? { status: 200, body: {
    id, status: 'failed', createdAt: NOW, flows: rows.map((step, idx) => ({
      idx, name: 'Setting', status: step.status, steps: [{ durationMs: 1, ...step }],
    })),
  } } : { status: 401, body: {} }, `?run=${id}`);
  await settle();
  loadLibrary(page);
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const content = texts(page.element('run-content')).join(' ');
  const results = dashboard(page).workspace().runs;
  assert.ok(results && 'run' in results);
  const expected = [
    'Already on · No press needed', 'Target verified · Turned off', 'Press refused · No input sent',
    'Target verified · Did not turn on', 'Switch state uncertain', 'Target verified · Switch state uncertain',
    '', '', '', '',
  ];
  assert.deepEqual(Array.from(results.run.flows, flow => flow.steps![0].evidence), expected);
  for (const label of expected.filter(Boolean)) assert.ok(content.includes(label), label);
  assert.ok(!content.includes('private value'));
  assert.deepEqual(page.posted, []);
});

test('run screenshots are scoped to completed flows and supplied hub paths cannot override previews', async () => {
  const id = '00000000-0000-0000-0000-00000000a001';
  const page = fleetPage(address => address === `/api/v1/runs/${id}` ? { status: 200, body: {
    id, status: 'failed', createdAt: NOW, flows: [
      { idx: 0, name: 'Login', status: 'failed', hasScreenshot: true, preview: { src: 'https://example.com/private' } },
      { idx: 1, name: 'Welcome', status: 'passed', hasScreenshot: true,
        steps: [{ name: 'tap', status: 'passed', durationMs: 10, reach: 'unchecked', effect: 'confirmed' }] },
      { idx: 2, name: 'Search', status: 'failed', screenshotNote: 'too-large' },
      { idx: '../', name: 'Invalid', status: 'passed', hasScreenshot: true },
      { idx: 4, name: 'Skipped', status: 'skipped', hasScreenshot: true },
      { idx: 5, name: 'Completed', status: 'passed', screenshotNote: 'connection-lost' },
      { idx: 6, name: 'Pending', status: 'running', screenshotNote: 'connection-lost' },
    ],
  } } : { status: 401, body: {} }, `?run=${id}`);
  await settle();
  loadLibrary(page);
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  assert.ok(texts(page.element('run-content')).includes('The screenshot exceeded 5 MiB.'));
  const results = dashboard(page).workspace().runs;
  assert.ok(results && 'run' in results);
  const previews = results.run.flows.map(flow => flow.preview);
  assert.equal(results.run.flows[1].steps![0].evidence, 'Target not verified · Expected change confirmed');
  assert.deepEqual(JSON.parse(JSON.stringify(previews)), [
    { src: `/api/v1/runs/${id}/flows/0/screenshot`, label: 'Screen at failure' },
    { src: `/api/v1/runs/${id}/flows/1/screenshot`, label: 'Final screen' },
    { note: 'The screenshot exceeded 5 MiB.' }, null, null,
    { note: 'The device connection ended before the screenshot arrived.' }, null,
  ]);
  assert.deepEqual(page.posted, []);
});

function videoScript() {
  return readFileSync(new URL('../../Core/crates/tether-hub/web/flow-video.js', import.meta.url), 'utf8');
}

/** The runs script as the hub serves it: the video player, then the page. */
function runsScript() {
  return `${videoScript()}\n${readFileSync(new URL('../../Core/crates/tether-hub/web/runs.js', import.meta.url), 'utf8')}`;
}

test('video markers follow the runner clock, estimate absent starts and skip missing or invalid input', () => {
  const player = vm.runInNewContext(`${videoScript()}\nflowPlayer`);
  const flow = { steps: [
    { name: 'Open', durationMs: 200 }, { name: 'Continue', durationMs: 100 },
    { name: 'Save', durationMs: 400, status: 'failed' }, { name: 'Too late', durationMs: 20 },
  ] };
  const index = { meta: { flowStartMs: 50, stepStartsMs: [null, 300, -1] },
    chunks: [{ seq: 0, startMs: 0 }, { seq: 2, startMs: 500 }], gaps: [1, 3] };
  const timeline = player.timeline(flow, index, 780);
  assert.deepEqual(JSON.parse(JSON.stringify(timeline.steps)), [
    { label: '1. Open', start: 50, failed: false, attempt: 0, position: 0, estimated: true },
    { label: '2. Continue', start: 300, failed: false, attempt: 0, position: 1, estimated: false },
    { label: '3. Save', start: 400, failed: true, attempt: 0, position: 2, estimated: true },
  ]);
  assert.deepEqual(JSON.parse(JSON.stringify(timeline.gaps)), [{ start: 250, end: 500 }, { start: 500, end: 780 }]);
  const pinch = { startMs: 123, durationMs: 500, paths: [[0.5, 0.4, 0.5, 0], [0.5, 0.6, 0.5, 1]] };
  assert.deepEqual(player.gestures({ gestures: [pinch, null, { ...pinch, startMs: '22' }, { ...pinch, paths: [] },
    { ...pinch, paths: [[-1, 0, 1, 0]] }, { ...pinch, paths: [[1, 0, NaN, 0]] }] }), [pinch]);
  assert.equal(player.gestures({}).length, 0);
});

test('retry markers use the recorded step offsets without inventing names, times or later failures', () => {
  const player = vm.runInNewContext(`${videoScript()}\nflowPlayer`);
  const flow = {
    steps: [{ name: 'tap', status: 'failed', durationMs: 600 }],
    attempts: [{ steps: 1, outcome: 'product' }, { steps: 2, outcome: 'product' }, { steps: 2, outcome: 'passed' }],
  };
  const markers = (stepStartsMs: unknown[]) => JSON.parse(JSON.stringify(
    player.timeline(flow, { meta: { stepStartsMs }, chunks: [], gaps: [] }, 5000).steps));
  assert.deepEqual(markers([20, 950, 1300, 1600, 2450]).slice(1), [
    { label: '1. tap', start: 950, attempt: 1, position: 0, failed: false, estimated: false },
    { label: 'Step 2', start: 1300, attempt: 1, position: 1, failed: true, estimated: false },
    { label: '1. tap', start: 1600, attempt: 2, position: 0, failed: false, estimated: false },
    { label: 'Step 2', start: 2450, attempt: 2, position: 1, failed: false, estimated: false },
  ]);
  for (const invalid of [null, '2000', 0, -10, 5000, 9000, 1900.5]) {
    assert.equal(markers([20, 950, invalid, 2500, 3000]).length, 2);
  }
  assert.equal(markers([]).length, 1);
  assert.equal(markers([5100, 900]).length, 0);
  flow.attempts[0].steps = 2;
  assert.equal(markers([20, 950]).length, 1);
});

test('step video opens paused at a marker, handles gaps and honours keyboard preferences', async () => {
  for (const mode of ['complete', 'gap', 'short', 'shortcuts-off', 'whole', 'equal']) {
    const dialog = Object.assign(fakeNode('dialog'), { showModal() {}, close() {} });
    const video = Object.assign(fakeNode('video'), {
      duration: mode === 'short' ? 1 : 4, paused: true, currentTime: 0,
      pause() { this.paused = true; }, load() {}, async play() { this.paused = false; },
    });
    const element = (tag: string, className = '', textContent = '') => tag === 'video' ? video :
      Object.assign(fakeNode(tag), { className, textContent, style: {} });
    const button = (label: string, enabled: boolean, action: () => void) => Object.assign(fakeNode('button'), {
      disabled: !enabled, textContent: label, style: {}, click() { if (!this.disabled) action(); },
    });
    const gap = mode === 'gap';
    const index = { ended: true, bytes: 8, meta: { formatVersion: 1, stepStartsMs: [0, 1200, mode === 'equal' ? 1200 : 2000] },
      chunks: [{ seq: 0, startMs: 0 }, { seq: gap ? 2 : 1, startMs: 2000 }], gaps: gap ? [1] : [] };
    const player = vm.runInNewContext(`${videoScript()}\nflowPlayer`, {
      element, button, svg: fakeNode, AbortController, document: {}, window: new EventTarget(), cancelAnimationFrame() {}, URL,
      fetch: async (path: string) => path.endsWith('/index') ? Response.json(index) :
        new Response('0000ftyp', { headers: { 'Content-Length': '8' } }),
    });
    const flow = { name: 'Cart', video: { bytes: 8 }, steps: [{ name: 'tap' }, { name: 'back' }, { name: 'tap' }] };
    const close = player.open(dialog, '/video', flow, '', () => {}, mode === 'whole' ? undefined : { attempt: 0, step: 1 }, mode !== 'shortcuts-off');
    await settle();
    video.listeners.get('loadedmetadata')!({});
    assert.equal(video.paused, mode !== 'whole');
    if (mode === 'short' || gap) {
      assert.equal(video.currentTime, 0);
      assert.match(texts(dialog).join(' '), gap ? /Footage is missing/ : /No video marker/);
    } else if (mode !== 'whole') {
      assert.equal(video.currentTime, 1.2);
      const move = dialog.listeners.get('keydown');
      if (mode === 'shortcuts-off') assert.equal(move, undefined);
      else {
        const next = { key: 'j', target: { closest: () => null }, preventDefault() {} };
        for (const override of [{ repeat: true }, { ctrlKey: true }, { isComposing: true }, { target: { closest: () => true } }]) {
          move!({ ...next, ...override });
          assert.equal(video.currentTime, 1.2);
        }
        move!(next);
        assert.equal(video.currentTime, mode === 'equal' ? 1.2 : 2);
        move!({ ...next, key: 'k' });
        assert.equal(video.currentTime, 1.2);
        move!({ ...next, key: 'k' });
        assert.equal(video.currentTime, 0);
      }
    }
    close();
    assert.equal(dialog.children.length, 0);
  }
});

test('flow videos ignore supplied URLs and callbacks, load on demand and stop on sign-out', async () => {
  const id = '00000000-0000-0000-0000-00000000a001';
  const path = `/api/v1/runs/${id}`;
  const clip = { ended: true, bytes: 2048, url: 'https://example.com/untrusted' };
  const videos = [
    { ...clip, endReason: 'size-limit' }, { ...clip, evicted: true }, { ...clip, bytes: 0, endReason: 'storage-full' },
    { ...clip, ended: false }, { ...clip, notRecorded: 'jpeg' }, { ...clip, notRecorded: 'no-keyframe' },
    { ...clip, bytes: 100 * 1024 * 1024 + 1 }, null, clip,
  ];
  const page = fleetPage(address => address === path ? { status: 200, body: {
    id, status: 'failed', createdAt: NOW, flows: videos.map((video, index) => ({
      idx: index === 8 ? '../' : index, name: 'Search', status: 'failed', video, movie: { play: 'not a function' },
    })),
  } } : { status: 401, body: {} }, `?run=${id}`);
  await settle();
  loadLibrary(page);
  let scheduled = 0;
  Object.assign(page.context, { AbortController, window: new EventTarget(), setTimeout: (_task: unknown, delay: number) => { scheduled = delay; } });
  const modal = Object.assign(page.element('flow-video'), {
    open: false, showModal() { this.open = true; }, close() { this.open = false; },
  });
  page.context.document.createElement = (tag: string) => Object.assign(fakeNode(tag), { pause() {}, load() {} });
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  assert.equal(scheduled, 5000);
  assert.equal(texts(page.element('run-content')).filter(text => text === 'Play Video').length, 1);
  const view = dashboard(page);
  const results = view.workspace().runs;
  assert.ok(results && 'run' in results);
  const movies = results.run.flows.map(flow => flow.movie);
  assert.equal(movies.filter(movie => movie?.play).length, 1);
  assert.match(movies[0]!.note!, /100 MiB/);
  assert.match(movies[1]!.note!, /removed/);
  assert.match(movies[2]!.note!, /storage was full/);
  assert.match(movies[3]!.note!, /in progress/);
  assert.match(movies[4]!.note!, /still images/);
  assert.match(movies[5]!.note!, /keyframe/);
  assert.equal(movies[7], null);
  assert.equal(movies[8], null);
  assert.equal(page.asked.some(address => address.includes('/video') || address.startsWith('http')), false);
  const requests: AbortSignal[] = [];
  const normal = page.context.fetch;
  page.context.fetch = (address: string, options: RequestInit) => {
    if (address !== `${path}/flows/0/video/index`) return normal(address, options);
    requests.push(options.signal!);
    return new Promise((_resolve, reject) => options.signal!.addEventListener('abort', () => reject(new Error('aborted'))));
  };
  const play = movies[0]!.play!;
  play();
  assert.equal(modal.open, true);
  assert.equal(requests[0].aborted, false);
  await view.workspace().refresh();
  assert.equal(requests[0].aborted, true);
  assert.equal(modal.open, false);
  assert.equal(modal.children.length, 0);
  play();
  assert.equal(requests.length, 1);
});

/** The player on its own, with a hub that counts what it is asked and object URLs that are tracked. */
function videoPlayer(size = 2048) {
  const clip = new Uint8Array(size);
  clip.set(new TextEncoder().encode('0000ftyp'));
  const hub = {
    status: 200,
    index: { ended: true, bytes: size, meta: { formatVersion: 1 }, chunks: [{ seq: 0, startMs: 0 }], gaps: [] as number[] } as
      Record<string, unknown>,
    requests: [] as string[],
    received: 0,
  };
  const live = new Set<string>();
  const played: Blob[] = [];
  let revoked = 0;
  const window = new EventTarget();
  const player = vm.runInNewContext(`${videoScript()}\nflowPlayer`, {
    element: (tag: string) => Object.assign(fakeNode(tag), tag === 'video' ? { pause() {}, load() {} } : {}),
    button: () => fakeNode('button'), svg: fakeNode, signedOut: async () => {}, AbortController, window,
    URL: {
      createObjectURL: (blob: Blob) => { played.push(blob); const url = `blob:${played.length}`; live.add(url); return url; },
      revokeObjectURL: (url: string) => { assert.ok(live.delete(url)); revoked++; },
    },
    fetch: async (address: string, options: RequestInit) => {
      assert.equal(options.cache, 'no-store');
      hub.requests.push(address);
      if (hub.status !== 200) return new Response('{}', { status: hub.status });
      const body = address.endsWith('/index') ? new TextEncoder().encode(JSON.stringify(hub.index)) : clip;
      hub.received += body.length;
      return new Response(body, { headers: { 'Content-Length': String(body.length) } });
    },
  });
  /** Opens the player, closes it again and says whether it played and what it asked for. */
  async function watch(path = '/video') {
    const dialog = Object.assign(fakeNode('dialog'), { showModal() {}, close() {} });
    const before = { requests: hub.requests.length, played: played.length };
    const close = player.open(dialog, path, { name: 'Cart', video: { bytes: size }, steps: [] }, '', () => {});
    for (let turn = 0; turn < 5; turn++) await settle();
    const asked = hub.requests.slice(before.requests);
    const message = texts(dialog).join(' ');
    close();
    assert.equal(live.size, 0);
    return { asked, message, played: played.length > before.played };
  }
  return { hub, watch, played, window, revoked: () => revoked };
}

const reused = ['/video/index'];
const downloaded = ['/video/index', '/video'];

test('opening a clip again asks only for its index and revokes each object URL', async context => {
  const page = videoPlayer(20 * 1000 * 1000);
  for (let open = 0; open < 5; open++) assert.equal((await page.watch()).played, true);
  context.diagnostic(`five opens: ${page.hub.requests.length} requests, ${page.hub.received} bytes`);
  assert.deepEqual(page.hub.requests, [...downloaded, ...reused, ...reused, ...reused, ...reused]);
  assert.equal(page.played[4].size, 20 * 1000 * 1000);
  assert.equal(page.played[4].type, 'video/mp4');
  assert.equal(page.revoked(), 5);
});

test('a kept clip is dropped when the hub refuses it or no longer describes it', async () => {
  for (const status of [401, 403, 404, 410]) {
    const page = videoPlayer();
    await page.watch();
    page.hub.status = status;
    const refused = await page.watch();
    assert.deepEqual(refused.asked, reused);
    assert.equal(refused.played, false);
    assert.match(refused.message, /missing, incomplete or not supported/);
    page.hub.status = 200;
    assert.deepEqual((await page.watch()).asked, downloaded);
  }
  for (const change of [{ evicted: true }, { ended: false }, { bytes: 1024 }]) {
    const page = videoPlayer();
    const index = page.hub.index;
    await page.watch();
    page.hub.index = { ...index, ...change };
    assert.equal((await page.watch()).played, false);
    page.hub.index = index;
    assert.deepEqual((await page.watch()).asked, downloaded);
  }
  const page = videoPlayer();
  await page.watch();
  page.hub.index = { ...page.hub.index, chunks: [{ seq: 0, startMs: 40 }] };
  assert.deepEqual((await page.watch()).asked, downloaded);
});

test('an unfinished video is never reused, one clip is held and leaving the page drops it', async () => {
  const page = videoPlayer();
  page.hub.index.ended = false;
  for (let open = 0; open < 2; open++) assert.equal((await page.watch()).played, false);
  page.hub.index.ended = true;
  assert.deepEqual((await page.watch()).asked, downloaded);
  assert.deepEqual((await page.watch('/other')).asked, ['/other/index', '/other']);
  assert.deepEqual((await page.watch()).asked, downloaded);
  assert.deepEqual((await page.watch()).asked, reused);
  page.window.dispatchEvent(new Event('pagehide'));
  assert.deepEqual((await page.watch()).asked, downloaded);
});

test('another run, leaving the run, signing out and changing account drop the kept clip', async () => {
  const first = '00000000-0000-0000-0000-00000000a001';
  const second = '00000000-0000-0000-0000-00000000a002';
  let signedIn = true;
  const fleet = (member: string) => mixedFleet({ accounts: true, member_id: member, role: 'viewer' });
  const page = fleetPage(address => {
    const run = [first, second].find(id => address === `/api/v1/runs/${id}`);
    return signedIn && run ? { status: 200, body: { id: run, status: 'failed', createdAt: NOW,
      flows: [{ idx: 0, name: 'Search', status: 'failed', video: { ended: true, bytes: 8 } }] } } : { status: 401, body: {} };
  }, `?run=${first}`);
  await settle();
  loadLibrary(page);
  Object.assign(page.context, { window: new EventTarget() });
  Object.assign(page.element('flow-video'), { showModal() {}, close() {} });
  page.context.document.createElement = (tag: string) => Object.assign(fakeNode(tag), { pause() {}, load() {} });
  const requests: string[] = [];
  const normal = page.context.fetch;
  page.context.fetch = async (address: string, options: RequestInit) => {
    if (!address.includes('/video')) return normal(address, options);
    requests.push(address.endsWith('/index') ? 'index' : 'clip');
    return address.endsWith('/index')
      ? Response.json({ ended: true, bytes: 8, meta: { formatVersion: 1 }, chunks: [], gaps: [] })
      : new Response('0000ftyp', { headers: { 'Content-Length': '8' } });
  };
  vm.runInContext(runsScript(), page.context);
  const view = dashboard(page);
  const visit = async (hash: string, run = first) => {
    page.location.hash = hash;
    page.location.search = `?run=${run}`;
    page.showView();
    await settle();
  };
  const watch = async () => {
    const results = view.workspace().runs;
    assert.ok(results && 'run' in results);
    const before = requests.length;
    results.run.flows[0].movie!.play!();
    for (let turn = 0; turn < 5; turn++) await settle();
    return requests.slice(before);
  };
  const fresh = ['index', 'clip'];
  page.location.hash = '#runs';
  page.render(fleet('one'));
  await settle();
  assert.deepEqual(await watch(), fresh);
  assert.deepEqual(await watch(), ['index']);

  await visit('#runs', second);
  await visit('#runs');
  assert.deepEqual(await watch(), fresh);

  await visit('#macs');
  await visit('#runs');
  assert.deepEqual(await watch(), fresh);

  signedIn = false;
  await view.workspace().refresh();
  signedIn = true;
  page.render(fleet('one'));
  await settle();
  assert.deepEqual(await watch(), fresh);

  page.render(fleet('two'));
  await settle();
  assert.deepEqual(await watch(), fresh);
  assert.deepEqual(await watch(), ['index']);
});

async function liveRunPage() {
  const timers = new Map<number, () => void>();
  const items: { id: string; status: string }[] = [];
  let status = 200;
  const page = fleetPage(address => address.startsWith('/api/v1/runs?')
    ? { status, body: status === 200 ? { items: structuredClone(items) } : { error: 'Offline' } }
    : { status: 401, body: {} }, '?ci=1&flow=Search');
  await settle();
  loadLibrary(page);
  const events = new EventTarget();
  const viewport = { scrollY: 0 };
  Object.assign(page.context.document, { hidden: false, addEventListener: events.addEventListener.bind(events), querySelector: () => null });
  Object.assign(page.element('run-results'), { contains: () => false });
  Object.assign(page.context, { window: viewport,
    setTimeout: (task: () => void, delay: number) => { timers.set(delay, task); return delay; },
    clearTimeout: (delay: number) => timers.delete(delay),
  });
  vm.runInContext(runsScript(), page.context);
  const view = dashboard(page, false, false, true);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const list = () => {
    const result = view.workspace().runs;
    assert.ok(result && 'items' in result);
    return result;
  };
  const tick = async (delay: number) => {
    assert.deepEqual([...timers.keys()], [delay]);
    timers.get(delay)!();
    await settle();
  };
  const hide = (hidden: boolean) => {
    page.context.document.hidden = hidden;
    events.dispatchEvent(new Event('visibilitychange'));
  };
  return { items, page, list, timers, tick, view, hide, viewport, respond: (code: number) => { status = code; } };
}

test('run filters keep the current rows visible but inactive until the new list or an error arrives', async () => {
  const { items, page, list, tick, view, respond } = await liveRunPage();
  const id = '328ab384-d108-46dc-88c0-713b7ec800ab';
  items.push({ id, status: 'failed' });
  await tick(15000);
  const old = list();
  const status = page.element('run-status') as FakeNode & { onchange(): void };
  for (const value of ['running', 'passed']) {
    status.value = value;
    status.onchange();
    assert.equal(list().filtering, true);
    assert.equal(list().items, old.items);
    assert.equal(old.open!(`/?run=${id}#runs`), true);
    assert.equal(page.location.search.includes('run='), false);
    await assert.rejects(old.preview!(id, new AbortController().signal), /no longer available/);
  }
  items.length = 0;
  await tick(200);
  assert.equal(list().filtering, undefined);
  assert.equal(list().items.length, 0);
  assert.equal(page.asked.some(path => path.includes('status=running')), false);
  assert.ok(page.asked.at(-1)?.includes('status=passed'));
  status.value = 'failed';
  status.onchange();
  respond(503);
  await tick(200);
  assert.equal(view.workspace().runs, null);
  respond(200);
  items.push({ id, status: 'failed' });
  await tick(5000);
  assert.equal(list().items[0].id, id);
});

test('live history discovers new CI runs after idle periods, pauses in hidden tabs and respects manual pause', async () => {
  const { items, page, list, timers, tick, hide } = await liveRunPage();
  assert.equal(list().live, true);
  items.push({ id: 'first', status: 'running' });
  await tick(15000);
  assert.equal(list().items[0].status, 'running');
  items[0].status = 'passed';
  await tick(5000);
  assert.equal(list().items[0].status, 'passed');
  hide(true);
  assert.equal(timers.size, 0);
  items.unshift({ id: 'second', status: 'failed' });
  hide(false);
  await settle();
  assert.equal(list().items[0].id, 'second');
  list().toggle!(false);
  assert.equal(list().live, false);
  assert.equal(timers.size, 0);
  hide(true);
  hide(false);
  await settle();
  assert.equal(timers.size, 0);
  items.length = 0;
  list().toggle!(true);
  await settle();
  assert.equal(list().items.length, 0);
  assert.ok(page.asked.filter(url => url.startsWith('/api/v1/runs?')).every(url => url.includes('ci=1&flow=Search')));
  page.location.hash = '#macs';
  page.showView();
  assert.equal(timers.size, 0);
});

test('hiding or pausing cancels an automatic request and late replies cannot restore an old result', async () => {
  const { page, timers, tick, hide, list } = await liveRunPage();
  const requests: AbortSignal[] = [];
  const replies: Array<() => void> = [];
  page.context.fetch = (_url: string, options: RequestInit) => new Promise(resolve => {
    requests.push(options.signal!);
    const id = String(requests.length);
    replies.push(() => resolve({ ok: true, json: async () => ({ items: [{ id, status: 'running' }] }) }));
  });
  await tick(15000);
  assert.equal(timers.size, 0);
  hide(true);
  assert.equal(requests[0].aborted, true);
  hide(false);
  assert.equal(requests.length, 2);
  replies[1]();
  await settle();
  replies[0]();
  await settle();
  assert.equal(list().items[0].id, '2');
  await tick(5000);
  list().toggle!(false);
  assert.equal(requests[2].aborted, true);
  replies[2]();
  await settle();
  assert.equal(list().items[0].id, '2');
  assert.equal(timers.size, 0);
});

test('rows stay put while reading and old update actions cannot replace a newer page', async () => {
  const { items, list, viewport, tick, page, view } = await liveRunPage();
  items.push({ id: 'first', status: 'passed' });
  await tick(15000);
  viewport.scrollY = 420;
  items.unshift({ id: 'next', status: 'running' });
  await tick(15000);
  const stale = list().updates!;
  assert.equal(list().items[0].id, 'first');
  items.unshift({ id: 'latest', status: 'running' });
  await tick(5000);
  stale();
  assert.equal(list().items[0].id, 'first');
  list().updates!();
  assert.equal(list().items[0].id, 'latest');
  assert.ok(!list().updates);
  items.unshift({ id: 'more', status: 'passed' });
  await tick(5000);
  const departed = list().updates!;
  page.location.hash = '#macs';
  page.showView();
  departed();
  assert.equal(view.workspace().runs, null);
});

test('live history backs off after temporary errors, resets on success and stops on revoked access', async () => {
  const { timers, tick, respond, page, view } = await liveRunPage();
  respond(503);
  await tick(15000);
  assert.match(page.element('runs-message').textContent, /Retrying/);
  for (const delay of [5000, 10000, 20000, 40000, 60000]) await tick(delay);
  respond(200);
  await tick(60000);
  assert.equal(page.element('runs-message').textContent, '');
  respond(429);
  await tick(15000);
  respond(403);
  await tick(5000);
  assert.equal(timers.size, 0);
  assert.equal(view.workspace().runs, null);
  assert.doesNotMatch(page.element('runs-message').textContent, /Retrying/);
});

test('run preview stays on the current page and refuses stale, cancelled and mismatched results', async () => {
  const id = '00000000-0000-4000-8000-00000000a001';
  const other = '00000000-0000-4000-8000-00000000a002';
  const query = '?flow=Search&before=123';
  const page = fleetPage(address => address.startsWith('/api/v1/runs?') ? { status: 200, body: {
    items: [{ id, status: 'failed' }, { id: '../account', status: 'failed' }],
  } } : { status: 401, body: {} }, query);
  await settle();
  loadLibrary(page);
  page.context.setTimeout = () => 0;
  vm.runInContext(runsScript(), page.context);
  const view = dashboard(page);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const results = view.workspace().runs;
  assert.ok(results && 'items' in results && results.preview);
  const { preview } = results;
  const calls: AbortSignal[] = [];
  let returned = id;
  page.context.fetch = async (url: string, options: RequestInit) => {
    assert.equal(url, `/api/v1/runs/${id}`);
    assert.equal(options.method, 'GET');
    calls.push(options.signal!);
    return { ok: true, json: async () => ({ id: returned, flows: [{ idx: 0, name: 'Search', hasScreenshot: true }] }) };
  };
  const request = new AbortController();
  await assert.rejects(preview('../account', request.signal));
  await assert.rejects(preview(other, request.signal));
  assert.equal(calls.length, 0);
  assert.equal((await preview(id, request.signal)).flows[0].name, 'Search');
  assert.deepEqual(calls, [request.signal]);
  assert.equal(page.location.search, query);
  assert.equal(view.workspace().runs, results);
  returned = other;
  await assert.rejects(preview(id, request.signal));
  returned = id;
  const late = preview(id, request.signal);
  request.abort();
  await assert.rejects(late);
  await assert.rejects(preview(id, request.signal));
  assert.equal(calls.length, 3);
  const stale = preview(id, new AbortController().signal);
  page.location.hash = '#macs';
  page.showView();
  await assert.rejects(stale);
  await assert.rejects(preview(id, new AbortController().signal));
  assert.equal(calls.length, 4);
});

test('opening a list from a filtered tab keeps the dashboard and adds a clean history entry', async () => {
  const page = fleetPage(undefined, '?status=failed', '#runs');
  await settle();
  const pushed: string[] = [];
  page.context.history.pushState = (state: unknown, title: string, href: string) => {
    pushed.push(href);
    page.context.history.replaceState(state, title, href);
    page.location.hash = href.slice(href.indexOf('#'));
  };
  const view = dashboard(page);
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  const open = view.workspace().openList;
  assert.ok(open);
  assert.equal(open('/?build=128#builds'), false);
  assert.equal(open('/account'), false);
  assert.equal(open('#macs'), false);
  assert.equal(open('/#builds'), true);
  assert.equal(view.workspace().view, 'builds');
  assert.equal(page.location.search, '');
  // A repeated click on the current page is handled without another history entry or load.
  const current = view.workspace();
  assert.equal(open('/#builds'), true);
  assert.equal(view.workspace(), current);
  assert.equal(open('/#runs'), false);
  page.location.search = '?build=128';
  assert.equal(open('/#runs'), true);
  assert.equal(view.workspace().view, 'runs');
  page.location.search = '?status=failed';
  page.render(mixedFleet({ accounts: false }));
  assert.equal(open('/#builds'), false);
  assert.deepEqual(pushed, ['/#builds', '/#runs']);
  assert.deepEqual(page.posted, []);
});

test('run navigation remembers the list only in the current account history and rejects stale opens', async () => {
  const id = '00000000-0000-4000-8000-00000000a001';
  const page = fleetPage(address => address.startsWith('/api/v1/runs') ? { status: 200, body: address.includes('?')
    ? { items: [{ id, status: 'failed' }] } : { id, status: 'failed', flows: [] } } : { status: 401, body: {} },
    '?build=3&context=qa%2Fmain&before=4&extra=omit');
  await settle();
  loadLibrary(page);
  page.context.setTimeout = () => 0;
  const history = page.context.history;
  const replace = history.replaceState;
  let previous: unknown;
  history.replaceState = (state, title, href) => { history.state = state; replace(state, title, href); };
  history.pushState = (state, title, href) => { previous = history.state; history.replaceState(state, title, href); };
  vm.runInContext(runsScript(), page.context);
  const view = dashboard(page);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const list = view.workspace().runs;
  assert.ok(list && 'items' in list && list.open);
  assert.equal(list.open('//example.test'), false);
  assert.equal(list.open('/?run=../#runs'), false);
  const target = runLink(id, 1, 2)!;
  assert.ok(list.open(target));
  await settle();
  assert.equal(page.location.search, `?run=${id}&case=2&step=3`);
  assert.equal(history.state.returnTo, '/?build=3&context=qa%2Fmain&before=4#runs');
  assert.equal(page.element('all-runs').textContent, 'Back to results');
  history.replaceState(previous, '', history.state.returnTo);
  page.showView();
  await settle();
  const restored = view.workspace().runs;
  assert.ok(restored && 'items' in restored && restored.restore === id);
  list.open(target);
  assert.equal(page.location.search, '?build=3&context=qa%2Fmain&before=4');
  page.render(mixedFleet({ accounts: true, member_id: 'two', role: 'viewer' }));
  await settle();
  const changed = view.workspace().runs;
  assert.ok(changed && 'items' in changed && !changed.restore);
});

test('failure links group affected flows in review order and skip older or inconsistent reports', () => {
  const id = '00000000-0000-4000-8000-00000000a001';
  const run = { id, failed: 5, total: 6 };
  const failureGroups = { environment: { first: 0, count: 2 }, unknown: { first: 4, count: 1 },
    product: { first: 2, count: 1 }, flaky: { first: 3, count: 1 } };
  assert.deepEqual(runFailureLinks({ ...run, failureGroups }).map(link => [link.label, link.count, link.href]), [
    ['Product', 1, `/?run=${id}&case=3#runs`], ['Flaky', 1, `/?run=${id}&case=4#runs`],
    ['Environment', 2, `/?run=${id}&case=1#runs`], ['Unclassified', 1, `/?run=${id}&case=5#runs`],
  ]);
  assert.deepEqual(runFailureLinks(run), []);
  assert.deepEqual(runFailureLinks({ ...run, id: '../', failureGroups }), []);
  assert.deepEqual(runFailureLinks({ ...run, failed: 4, failureGroups }), []);
  for (const first of [-1, 6, 0.5, NaN, '2' as never]) {
    assert.deepEqual(runFailureLinks({ ...run, failureGroups: { ...failureGroups, product: { count: 1, first } } }), []);
  }
});

test('Runs retains list filters in paging links and discards detail on sign-out', async () => {
  const page = fleetPage(address => address.startsWith('/api/v1/runs?') ? { status: 200, body: {
    items: [{ id: 'sample', status: 'failed', failureKind: 'product' }], nextCursor: 10, prevCursor: 23,
  } } : { status: 401, body: {} }, '?status=failed&failureKind=product&flowFailureKind=environment&hasSelectorPatch=0&flaky=0&ci=1&flow=Search&context=fix%2FQA&before=21');
  await settle();
  loadLibrary(page);
  page.context.setTimeout = () => 0;
  vm.runInContext(runsScript(), page.context);
  const view = dashboard(page);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, role: 'viewer' }));
  await settle();
  const results = view.workspace().runs;
  assert.ok(results && 'items' in results);
  assert.equal(outcomeLabel(results.items[0]), 'Product failure');
  assert.equal(results.older, '/?status=failed&failureKind=product&flowFailureKind=environment&hasSelectorPatch=0&flaky=0&ci=1&flow=Search&context=fix%2FQA&limit=25&before=10#runs');
  assert.equal(results.newer, '/?status=failed&failureKind=product&flowFailureKind=environment&hasSelectorPatch=0&flaky=0&ci=1&flow=Search&context=fix%2FQA&limit=25&after=23#runs');
  assert.equal(page.element('run-patch').value, '0');
  assert.equal(page.element('run-flaky').value, '0');
  assert.equal(page.element('flow-cause').value, 'environment');
  assert.equal(page.element('run-cause').value, 'product');
  assert.equal(page.element('flow-name').value, 'Search');
  assert.equal(page.element('run-context').value, 'fix/QA');
  const context = page.element('run-context') as FakeNode & { oninput(): void };
  context.value = '  hotfix & #runs  ';
  context.oninput();
  assert.equal(page.location.search, '?status=failed&failureKind=product&flowFailureKind=environment&hasSelectorPatch=0&flaky=0&ci=1&flow=Search&context=hotfix+%26+%23runs');
  assert.equal(view.workspace().runs, null);
  await view.workspace().refresh();
  assert.equal(view.latest().view, 'welcome');
  assert.equal('runs' in view.latest(), false);
  assert.deepEqual(page.posted, []);
});

test('run durations retain sub-second precision and distinguish cancellations from steps not reached', () => {
  assert.deepEqual([34, 1234, 500000, 3600000, 3720000].map(elapsed), ['34 ms', '1.2 s', '8 min', '1 h', '1 h 2 min']);
  assert.deepEqual([undefined, null, NaN, Infinity, -1, 0].map(elapsed), ['—', '—', '—', '—', '—', '0 ms']);
  assert.equal(outcomeLabel({ status: 'aborted' }), 'Cancelled');
  assert.equal(outcomeLabel({ status: 'failed', failureKind: 'environment' }), 'Environment problem');
  assert.equal(outcomeLabel({ status: 'aborted', failureKind: 'environment' }), 'Environment problem');
  assert.equal(outcomeLabel({ status: 'passed', failureKind: 'product' }), 'Passed');
  assert.equal(outcomeLabel({ status: 'failed', failureKind: 'product', flaky: true }), 'Flaky');
  assert.equal(outcomeLabel({ status: 'failed', failureKind: 'environment', flaky: true }), 'Environment problem');
  assert.equal(outcomeLabel({ status: 'passed', flaky: true }), 'Passed');
  assert.equal(outcomeLabel({ status: 'not-run' }), 'Not run');
});

test('build preview is lazy, page-scoped and rejects late, malformed and cross-app reviews', async () => {
  const page = fleetPage(address => {
    if (address === '/api/v1/apps') return { status: 200, body: [{ id: 4, name: 'Notes' }] };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [sampleBuild], total: 1 } };
    return { status: 401, body: {} };
  });
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  const fleet = mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' });
  page.render(fleet);
  await settle();
  const catalog = view.workspace().library;
  assert.ok(catalog && 'items' in catalog && catalog.items && catalog.preview);
  const { preview } = catalog;
  const calls: AbortSignal[] = [];
  const result = { build: sampleBuild, total: 1, recordings: 2,
    comments: [{ id: 45, author: 'QA', createdAt: NOW, body: 'Try this', image: true, truncated: false }] };
  let response = result;
  page.context.fetch = async (url: string, options: RequestInit) => {
    assert.equal(url, '/api/v1/builds/23/preview');
    assert.equal(options.method, 'GET');
    calls.push(options.signal!);
    return { ok: true, json: async () => response };
  };
  const request = new AbortController();
  for (const invalid of [0, -1, 23.5, 24, NaN]) await assert.rejects(preview(invalid, request.signal));
  assert.equal(calls.length, 0);
  const review = await preview(23, request.signal);
  assert.equal(review.comments[0].body, 'Try this');
  assert.equal(review.recordings, 2);
  assert.equal(view.workspace().library, catalog);
  assert.deepEqual(calls, [request.signal]);
  for (const invalid of [{ build: { ...sampleBuild, id: 24 } }, { build: { ...sampleBuild, app_id: 5 } },
    { total: 0 }, { recordings: -1 }, { comments: [{ ...result.comments[0], id: -1 }] }]) {
    response = { ...result, ...invalid };
    await assert.rejects(preview(23, request.signal));
  }
  response = result;
  const late = preview(23, request.signal);
  request.abort();
  await assert.rejects(late);
  const stale = preview(23, new AbortController().signal);
  page.location.hash = '#macs';
  page.showView();
  await assert.rejects(stale);
  await assert.rejects(preview(23, new AbortController().signal));
  assert.equal(calls.length, 8);
});

test('the build library groups versions, gates edits and only offers compatible free devices', async () => {
  const page = fleetPage(address => {
    if (address === '/api/v1/apps') return { status: 200, body: [{ id: 4, name: 'Notes' }] };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [sampleBuild, { ...sampleBuild, id: 24, status_label: 'Done' }], total: 2 } };
    if (address.endsWith('config.json')) return { status: 200, body: { hostId: 'studio' } };
    if (address.endsWith('pairing')) return { status: 200, body: { code: '123456' } };
    return { status: 401, body: {} };
  });
  await settle();
  loadLibrary(page);
  const opened: string[] = [];
  Object.assign(page.location, { assign: (address: string) => opened.push(address) });
  const fleet = mixedFleet({ accounts: true, member_id: 'one', role: 'viewer', hosts: [mac('studio', { sessions: true, devices: [
    { ...device('A', 'booted'), kind: 'simulator' },
    { ...device('B', 'booted'), kind: 'simulator', session: { holder: 'agent', state: 'held' } },
    { ...device('C', 'booted'), kind: 'physical' },
    { ...device('D', 'booted'), kind: 'emulator', platform: 'android' },
  ] })] });
  page.render(fleet);
  await settle();
  assert.equal(page.element('builds').hidden, false);
  assert.equal(page.element('macs').hidden, true);
  assert.equal(page.element('upload-build').hidden, true);
  assert.equal(page.element('build-list').children.length, 1);
  const actions = buttons(page.element('build-list'));
  assert.equal(actions.some(control => control.textContent === 'Edit…'), false);
  const tests = actions.filter(control => control.textContent === 'Test…');
  assert.deepEqual(tests.map(control => control.disabled), [false, true]);
  tests[0].listeners.get('click')!({});
  const choices = buttons(page.element('library-fields'));
  assert.deepEqual(choices.map(control => control.disabled), [false, true]);
  choices[0].listeners.get('click')!({});
  await settle();
  assert.deepEqual(opened, ['/h/studio/?device=A&build=23#pair=123456']);
  page.render({ ...fleet, role: 'qa' });
  await settle();
  assert.equal(page.element('upload-build').hidden, false);
  assert.ok(texts(page.element('build-list')).includes('Edit…'));
  const view = dashboard(page);
  const catalog = view.workspace().library;
  assert.ok(catalog && 'items' in catalog && catalog.items);
  assert.equal(catalog.selected, 4);
  assert.equal(catalog.items[0].title, 'iOS · 2.0 · (11) · Review');
  assert.equal(typeof catalog.items[0].edit, 'function');
  assert.equal(typeof catalog.items[0].test, 'function');
  assert.equal(catalog.items[1].test, null);
  page.render(fleet);
  assert.equal(view.workspace().library, null);
  await settle();
  const readOnly = view.workspace().library;
  assert.ok(readOnly && 'items' in readOnly && readOnly.items);
  assert.equal(readOnly.items[0].edit, null);
  assert.equal(readOnly.items[0].schedule, null);
  assert.equal(page.element('manage-app').hidden, true);
  assert.equal(page.element('upload-build').hidden, true);
});

async function deletionPreviewPage() {
  const build = { ...sampleBuild, delete_after: NOW + 86400 };
  const page = fleetPage(address => address === '/api/v1/builds/23'
    ? { status: 200, body: build } : { status: 401, body: {} }, '?build=23');
  await settle();
  loadLibrary(page);
  const dialog = Object.assign(page.element('library-dialog'), {
    open: false, showModal() { this.open = true; }, close() { this.open = false; },
  });
  const view = dashboard(page, true);
  page.render(mixedFleet({ accounts: true, role: 'qa' }));
  await settle();
  const library = view.workspace().library;
  assert.ok(library && 'review' in library && library.review.previewDeletion);
  const result = { build, siblings: 3, comments: 4, images: 2, recordings: 5, runs: 6, running: 1,
    screenshots: 7, videos: 8, deliveries: 9, liveUse: 'unknown' };
  return { page, view, dialog, open: library.review.previewDeletion, result };
}

test('a deletion preview reads one version, warns about activity and only offers Close', async () => {
  const { page, dialog, open, result } = await deletionPreviewPage();
  const calls: string[] = [];
  page.context.fetch = async (url: string, options: RequestInit) => {
    calls.push(`${options.method} ${url}`);
    return Response.json(result);
  };
  open();
  await settle();
  assert.equal(dialog.open, true);
  assert.match(page.element('library-dialog-title').textContent, /#23/);
  const details = [...texts(page.element('library-fields')), page.element('library-feedback').textContent].join(' ');
  for (const part of ['Notes', '2.0', '(11)', 'In Progress', 'Scheduled for deletion', '3 other builds',
    '4 comments', '2 images', '5 recordings', '6 flow runs', '1 running', '7 screenshots', '8 videos',
    '9 queued', 'preloads', 'installs', 'downloads']) assert.ok(details.includes(part), details);
  assert.equal(buttons(page.element('library-fields')).length, 0);
  assert.equal(page.element('library-submit').hidden, true);
  assert.equal(page.element('library-cancel').textContent, 'Close');
  assert.equal(focus.active, page.element('library-cancel'));
  await page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
  page.context.document.getElementById('library-cancel').onclick();
  assert.equal(dialog.open, false);
  assert.deepEqual(calls, ['GET /api/v1/builds/23/deletion-preview']);
  assert.equal(page.location.search, '?build=23');
});

test('a deletion preview rejects changed versions, stale schedules and malformed counts', async () => {
  const { page, open, result } = await deletionPreviewPage();
  for (const delta of [{ id: 24 }, { app_id: 7 }, { build_number: '12' }, { version_name: '3.0' },
    { status_label: 'Done' }, { delete_after: null }, { binary: { version_name: '1', build_number: '11' } }]) {
    page.context.fetch = async () => Response.json({ ...result, build: { ...result.build, ...delta } });
    open();
    await settle();
    assert.match(page.element('library-feedback').textContent, /reopen/i);
    assert.deepEqual(texts(page.element('library-fields')), []);
  }
  for (const delta of [{ recordings: -1 }, { running: 7 }, { images: 5 }, { liveUse: 'clear' }]) {
    page.context.fetch = async () => Response.json({ ...result, ...delta });
    open();
    await settle();
    assert.match(page.element('library-feedback').textContent, /preview/i);
    assert.deepEqual(texts(page.element('library-fields')), []);
  }
});

test('a closed deletion preview and a change to Viewer both discard late responses', async () => {
  const { page, view, dialog, open, result } = await deletionPreviewPage();
  const pending: AbortSignal[] = [];
  const fetch = page.context.fetch;
  page.context.fetch = async (url: string, options: RequestInit) => {
    if (!url.endsWith('/deletion-preview')) return fetch(url, options);
    pending.push(options.signal!);
    return Response.json(result);
  };
  open();
  page.context.document.getElementById('library-dialog').oncancel({});
  dialog.close();
  await settle();
  assert.deepEqual(texts(page.element('library-fields')), []);
  open();
  page.render(mixedFleet({ accounts: true, role: 'viewer' }));
  await settle();
  assert.equal(dialog.open, false);
  assert.deepEqual(texts(page.element('library-fields')), []);
  const library = view.workspace().library;
  assert.ok(library && 'review' in library && !library.review.previewDeletion);
  open();
  assert.deepEqual(pending.map(signal => signal.aborted), [true, true]);
});

for (const [changed, status] of [[true, 200], [true, 401], [false, 401]] as const) {
  test(`a deletion preview returning ${status} belongs to the requesting member (changed: ${changed})`, async () => {
    const { page, view, dialog, open, result } = await deletionPreviewPage();
    const fetch = page.context.fetch;
    let signal: AbortSignal | undefined;
    page.context.fetch = async (url: string, options: RequestInit) => {
      if (!url.endsWith('/deletion-preview')) return fetch(url, options);
      assert.equal(options.method, 'GET');
      signal = options.signal!;
      return Response.json(status === 200 ? result : { error: 'Sign in again.' }, { status });
    };
    open();
    // A response may be queued before the account changes, but handled afterwards.
    if (changed) page.render(mixedFleet({ accounts: true, member_id: 'm_next', role: 'qa' }));
    await settle();
    assert.equal(dialog.open, false);
    assert.deepEqual(texts(page.element('library-fields')), []);
    assert.equal(signal?.aborted, true);
    assert.equal(page.member().hidden, !changed);
    if (changed) assert.equal(view.workspace().memberId, 'm_next');
  });
}

for (const action of ['previewDeletion', 'schedule'] as const) {
  test(`switching to a sibling build closes the old ${action} dialog`, async () => {
    const { page, view, dialog, result } = await deletionPreviewPage();
    const library = view.workspace().library;
    assert.ok(library && 'review' in library && library.review.deletion && library.review[action]);
    const requests: string[] = [];
    page.context.fetch = async (url: string, options: RequestInit) => {
      requests.push(options.method + ' ' + url);
      if (url.endsWith('/deletion-preview')) return Response.json(result);
      return Response.json({ ...result.build, id: 24, build_number: '12' });
    };
    library.review[action]!();
    await settle();
    assert.equal(dialog.open, true);
    if (action === 'schedule') assert.equal(page.element('library-submit').textContent, 'Keep Build');
    page.location.search = '?build=24';
    page.showView();
    await settle();
    const next = view.workspace().library;
    assert.ok(next && 'review' in next && next.review.id === 24);
    assert.equal(dialog.open, false);
    library.review[action]!();
    assert.equal(dialog.open, false);
    await page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
    assert.ok(requests.every(call => call.startsWith('GET ')));
  });
}

test('Keep Build and Schedule each need a fresh confirmation on the same review', async () => {
  const { page, view, dialog, result } = await deletionPreviewPage();
  const calls: string[] = [];
  page.context.fetch = async (url: string, options: RequestInit) => {
    if (options.method === 'GET') {
      return Response.json({ ...result.build, delete_after: calls.length === 1 ? null : result.build.delete_after });
    }
    calls.push(options.method + ' ' + url);
    return Response.json({ ok: true });
  };
  const confirm = () => page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
  for (const label of ['Keep Build', 'Schedule']) {
    const library = view.workspace().library;
    assert.ok(library && 'review' in library && library.review.schedule);
    library.review.schedule();
    assert.equal(page.element('library-submit').textContent, label);
    // A fresh list of hosts for this same member is not a new review.
    page.render(mixedFleet({ accounts: true, role: 'qa', hosts: [] }));
    assert.equal(dialog.open, true);
    await Promise.all([confirm(), confirm()]);
    assert.equal(dialog.open, false);
    await confirm();
  }
  assert.deepEqual(calls, ['DELETE /api/v1/builds/23/schedule-deletion', 'POST /api/v1/builds/23/schedule-deletion']);
});

test('a late schedule response cannot sign out the next member or cancel the confirmed request', async () => {
  const { page, view } = await deletionPreviewPage();
  const library = view.workspace().library;
  assert.ok(library && 'review' in library && library.review.schedule);
  const fetch = page.context.fetch;
  const requests: RequestInit[] = [];
  page.context.fetch = async (url: string, options: RequestInit) => {
    if (options.method === 'GET') return fetch(url, options);
    requests.push(options);
    return Response.json({ error: 'Sign in again.' }, { status: 401 });
  };
  library.review.schedule();
  const pending = page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
  page.render(mixedFleet({ accounts: true, member_id: 'm_next', role: 'qa' }));
  await pending;
  assert.equal(requests.length, 1);
  assert.ok(!requests[0].signal?.aborted);
  assert.equal(view.workspace().memberId, 'm_next');
});

for (const change of ['refresh', 'member', 'role', 'cancel']) {
  test(`a schedule confirmation is discarded on ${change}`, async () => {
    const { page, view, dialog } = await deletionPreviewPage();
    const library = view.workspace().library;
    assert.ok(library && 'review' in library && library.review.schedule);
    const fetch = page.context.fetch;
    const calls: string[] = [];
    page.context.fetch = async (url: string, options: RequestInit) => {
      if (options.method === 'GET') return fetch(url, options);
      calls.push(url);
      return Response.json({ ok: true });
    };
    library.review.schedule();
    assert.equal(dialog.open, true);
    if (change === 'refresh') page.context.document.getElementById('reload-library').onclick();
    if (change === 'member') page.render(mixedFleet({ accounts: true, member_id: 'm_next', role: 'qa' }));
    if (change === 'role') page.render(mixedFleet({ accounts: true, role: 'viewer' }));
    if (change === 'cancel') page.context.document.getElementById('library-cancel').onclick();
    if (change !== 'cancel') library.review.schedule();
    await page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
    await settle();
    assert.equal(dialog.open, false);
    assert.deepEqual(calls, []);
  });
}

test('deleting a build needs confirmation, handles a running flow and returns to its app', async () => {
  const page = fleetPage(address => {
    if (address === '/api/v1/builds/23') return { status: 200, body: sampleBuild };
    if (address === '/api/v1/apps') return { status: 200, body: [{ id: 4, name: 'Notes' }] };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [], total: 0 } };
    return { status: 401, body: {} };
  }, '?build=23');
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  page.render(mixedFleet({ accounts: true, role: 'qa' }));
  await settle();
  const library = view.workspace().library;
  assert.ok(library && 'review' in library && library.review.remove);
  const calls: string[] = [];
  const fetch = page.context.fetch;
  page.context.fetch = async (url: string, options: RequestInit) => {
    if (options.method !== 'DELETE') return fetch(url, options);
    calls.push(url);
    return calls.length === 1 ? Response.json({ error: 'Run in progress' }, { status: 409 }) : Response.json({ ok: true });
  };
  library.review.remove();
  assert.equal(focus.active, page.element('library-cancel'));
  assert.equal(page.element('library-dialog-title').textContent, 'Delete build #23?');
  assert.equal(calls.length, 0);
  const confirm = () => page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
  await confirm();
  assert.equal(page.element('library-feedback').textContent, 'Run in progress');
  assert.equal(page.location.search, '?build=23');
  await Promise.all([confirm(), confirm()]);
  assert.deepEqual(calls, ['/api/v1/builds/23', '/api/v1/builds/23']);
  assert.equal(page.location.search, '?app=4');
  assert.equal(page.element('library-message').textContent, 'Build #23 deleted.');
  assert.equal(focus.active, page.element('app-title'));
  const catalog = view.workspace().library;
  assert.ok(catalog && 'apps' in catalog && catalog.selected === 4);
});

test('a missing uploader leaves the build and recording details and download label intact', async () => {
  const date = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const posted = date.format(NOW * 1000);
  const expires = date.format((NOW + 7200) * 1000);
  for (const author of ['', 'Tester']) {
    const page = fleetPage(address => {
      if (address === '/api/v1/builds/23') return { status: 200, body: { ...sampleBuild, uploader: author } };
      if (address === '/api/v1/recordings?buildId=23') return { status: 200, body: [
        { createdAt: NOW, expiresAt: NOW + 7200, author, fileSize: 1024, url: '/api/v1/recordings/42' },
      ] };
      if (address === '/api/v1/comments?build_id=23') return { status: 200, body: [] };
      return { status: 401, body: {} };
    }, '?build=23');
    await settle();
    loadLibrary(page);
    page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'developer' }));
    await settle();
    const heading = author ? `Tester · ${posted}` : posted;
    const library = dashboard(page).workspace().library;
    assert.ok(library && 'review' in library);
    assert.equal(library.review.detail, `${heading} · 1 KB`);
    const recordings = page.element('recording-list');
    assert.deepEqual(texts(recordings), [heading, `1 KB · Expires ${expires}`, 'Download']);
    const link = recordings.children[0].children[0].children.find(node => node.tag === 'a')!;
    if (!author) assert.equal(link.getAttribute('aria-label'), `Download recording from ${posted}`);
  }
});

test('a build opened before the dashboard loads confirms comment deletion and keeps a refused comment', async () => {
  let attempts = 0;
  const note = { id: 19, author: 'Alex', body: 'Try again', attachments: [], created_at: NOW, can_delete: true };
  const page = fleetPage(address => {
    if (address === '/api/v1/builds/23') return { status: 200, body: sampleBuild };
    if (address === '/api/v1/recordings?buildId=23') return { status: 200, body: [] };
    if (address === '/api/v1/comments?build_id=23') return { status: 200, body: attempts < 2 ? [note] : [] };
    if (address === '/api/v1/comments/19') return ++attempts === 1
      ? { status: 403, body: { error: 'Cannot remove this comment.' } } : { status: 200, body: { ok: true } };
    return { status: 401, body: {} };
  }, '?build=23');
  await settle();
  loadLibrary(page);
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'developer' }));
  await settle();
  const list = page.element('comment-list');
  const remove = list.children.find(node => node.tag === 'article')!.children[0].children
    .find(node => node.getAttribute('aria-label') === 'Delete comment by Alex')!;
  remove.listeners.get('click')!({});
  assert.equal(page.element('library-dialog-title').textContent, 'Delete this comment?');
  assert.equal(attempts, 0);
  const submit = () => page.context.document.getElementById('library-form').onsubmit({ preventDefault() {} });
  await submit();
  assert.equal(page.element('library-feedback').textContent, 'Cannot remove this comment.');
  assert.ok(texts(list).includes(note.body));
  await submit();
  assert.equal(attempts, 2);
  assert.deepEqual(texts(list), ['No comments on this build yet.']);
});

test('a shared build opens its recordings and comments and sign-out clears the review', async () => {
  const page = fleetPage(address => {
    if (address === '/api/v1/builds/23') return { status: 200, body: sampleBuild };
    if (address === '/api/v1/recordings?buildId=23') return { status: 200, body: [{ createdAt: NOW, expiresAt: NOW + 7200, author: 'Tester', fileSize: 1024 }] };
    if (address === '/api/v1/comments?build_id=23') return { status: 200, body: [{ id: 19, body: '<script>test</script>', attachments: [], created_at: NOW }] };
    return { status: 401, body: {} };
  }, '?build=23');
  await settle();
  loadLibrary(page);
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'developer' }));
  await settle();
  assert.equal(page.element('review').hidden, false);
  assert.ok(texts(page.element('comment-list')).includes('<script>test</script>'));
  assert.ok(texts(page.element('recording-list')).includes('Download'));
  const view = dashboard(page);
  const library = view.workspace().library;
  assert.ok(library && 'review' in library);
  assert.equal(library.review.id, 23);
  assert.equal(typeof library.review.schedule, 'function');
  await page.context.refresh();
  assert.equal(view.latest().view, 'welcome');
  assert.equal(page.element('builds').hidden, true);
  assert.deepEqual(page.element('comment-list').children, []);
  assert.deepEqual(page.element('recording-list').children, []);
});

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

function dashboard(page: ReturnType<typeof fleetPage>, sharedBuilds = false, search = false, pendingRunFilters = false) {
  const history: Dashboard[] = [];
  page.context.connectFleetDashboard((snapshot: Dashboard) => history.push(snapshot), {
    buildReview: sharedBuilds, buildPicker: sharedBuilds, search, pendingRunFilters,
  });
  return {
    latest: () => history.at(-1)!,
    workspace(): FleetView {
      const snapshot = history.at(-1)!;
      assert.ok('groups' in snapshot);
      return snapshot;
    },
  };
}

test('bulk favorites target exact visible devices on each Mac and reject stale or oversized selections', async () => {
  const device = model('same', { name: 'Phone' });
  const hosts = [mac('Lab', { devices: [device, model('hidden', { name: 'Private', hidden: true })] }),
    mac('Studio', { devices: [device] })];
  const fleet = mixedFleet({ accounts: true, device_views: [], hosts });
  const page = fleetPage(address => address === '/api/account'
    ? { status: 400, body: { error: 'Favorite limit reached' } } : { status: 200, body: fleet });
  await settle();
  const view = dashboard(page);
  const current = view.workspace();
  const keys = current.groups.flatMap(group => group.entries.map(device => device.key));
  const views = current.deviceViews!;
  assert.match((await views.setFavorites([], true))!, /Select devices/);
  assert.match((await views.setFavorites([...keys, 'Lab\nhidden'], true))!, /no longer listed/);
  current.find({ words: 'Studio', version: '' }, false);
  assert.match((await views.setFavorites(keys, true))!, /no longer listed/);
  current.find({ words: '', version: '' }, false);
  assert.equal(await views.setFavorites([...keys, ...keys], false), 'Favorite limit reached');
  assert.deepEqual(page.posted, [{ address: '/api/account', body: {
    action: 'set_favorites', member: 'm_me', enabled: false, devices: { Lab: ['same'], Studio: ['same'] },
  } }]);
  const many = Array.from({ length: 30 }, (_, index) => model('試'.repeat(50) + index, { name: 'Tablet' }));
  page.render({ ...fleet, hosts: [mac('Lab', { devices: many })] });
  assert.match((await views.setFavorites(many.map(device => 'Lab\n' + device.id), true))!, /too large/);
  page.render({ ...fleet, member_id: 'other' });
  assert.match((await views.setFavorites(keys, true))!, /changed/);
  assert.equal(page.posted.length, 1);
});

test('only admins can distinguish an all-hidden inventory from an empty fleet', async () => {
  const hosts = [mac('Lab', { devices: [model('phone', { hidden: true })] })];
  const fleet = mixedFleet({ accounts: true, role: 'admin', hosts });
  const page = fleetPage(() => ({ status: 200, body: fleet }));
  await settle();
  const view = dashboard(page);
  assert.equal(view.workspace().allHidden, true);
  assert.match(view.workspace().found, /are hidden/);
  page.render({ ...fleet, role: 'viewer' });
  assert.equal(view.workspace().allHidden, false);
  assert.doesNotMatch(view.workspace().found, /hidden/);
  page.render({ ...fleet, hosts: [] });
  assert.equal(view.workspace().allHidden, false);
  page.render(fleet);
  view.workspace().find({ words: '', version: '' }, true);
  assert.equal(view.workspace().allHidden, false);
  assert.equal(view.workspace().total, 1);
});

test('bulk visibility checks current admin, filters, identity and visibility again before posting', async () => {
  const hosts = [mac('Lab', { devices: [model('same', { name: 'Phone' })] }),
    mac('Studio', { devices: [model('same', { name: 'Phone', hidden: true })] })];
  const fleet = mixedFleet({ accounts: true, role: 'admin', device_views: [], hosts });
  const page = fleetPage(address => address === '/api/account'
    ? { status: 200, body: {} } : { status: 200, body: fleet });
  await settle();
  const view = dashboard(page);
  const current = view.workspace();
  const views = current.deviceViews!;
  const lab = 'Lab\nsame', studio = 'Studio\nsame';
  assert.match((await views.setHidden!([studio], false))!, /no longer listed/);
  current.find({ words: '', version: '' }, true);
  const entries = view.workspace().groups.flatMap(group => group.entries);
  assert.equal(entries.find(item => item.key === lab)?.hidden, false);
  assert.equal(entries.find(item => item.key === studio)?.hidden, true);
  assert.match((await views.setHidden!([lab, studio], true))!, /no longer listed/);
  assert.equal(await views.setHidden!([lab, lab], true), null);
  assert.equal(await views.setHidden!([studio], false), null);
  assert.deepEqual(page.posted.map(post => post.body), [
    { action: 'set_visibility', member: 'm_me', hidden: true, devices: { Lab: ['same'] } },
    { action: 'set_visibility', member: 'm_me', hidden: false, devices: { Studio: ['same'] } },
  ]);
  page.render({ ...fleet, role: 'viewer' });
  assert.equal(view.workspace().deviceViews!.setHidden, undefined);
  assert.match((await views.setHidden!([lab], true))!, /changed/);
  page.render({ ...fleet, member_id: 'different' });
  assert.match((await views.setHidden!([lab], true))!, /changed/);
  assert.equal(page.posted.length, 2);
});

test('saved device views reopen live filters, keep names private and ignore old accounts', async () => {
  const filters = { words: 'Test Pixel', group: 'mac', availability: 'free', version: 'Android 16' };
  const record = { id: 'private-id', name: 'My private lab', filters };
  const fleet = mixedFleet({ accounts: true, role: 'admin', device_views: [record] });
  const page = fleetPage(address => address === '/api/account'
    ? { status: 400, body: { error: 'Name in use' } } : { status: 200, body: fleet });
  page.context.location.origin = 'https://fleet.example.com';
  await settle();
  const model = dashboard(page);
  model.workspace().find({ words: 'iPhone', version: '' }, true);
  const command = commands(model.workspace(), 'saved private lab')[0];
  assert.equal(command.label, record.name);
  command.run();
  const current = model.workspace();
  assert.equal(current.hidden, false);
  assert.equal(current.groups[0].entries[0].name, 'Test Pixel');
  const views = current.deviceViews!;
  assert.equal(views.items[0].active, true);
  assert.equal(views.link, 'https://fleet.example.com/?find=Test+Pixel&version=Android+16&availability=free&group=mac#macs');
  assert.equal(await views.change({ action: 'save_device_view', name: record.name, filters }), 'Name in use');
  assert.deepEqual(page.posted, [{ address: '/api/account', body: { action: 'save_device_view', name: record.name, filters, member: 'm_me' } }]);
  page.render(mixedFleet({ member_id: 'another' }));
  model.workspace().find({ words: '', version: '' }, false);
  assert.equal(model.workspace().deviceViews, undefined);
  assert.match((await views.change({ action: 'delete_device_view', id: record.id }))!, /account changed/);
  command.run();
  assert.equal(model.workspace().finding.words, '');
  assert.equal(page.posted.length, 1);
});

test('workspace search is opt-in for the dashboard and never opens a device on arrival or refresh', async () => {
  const page = fleetPage(undefined, '', '#search');
  await settle();
  const old = dashboard(page);
  page.render(mixedFleet({ accounts: false }));
  assert.equal(old.workspace().view, 'macs');
  const view = dashboard(page, false, true);
  assert.equal(view.workspace().view, 'search');
  assert.equal(page.element('macs').hidden, true);
  assert.equal(view.workspace().searchCatalog, undefined);
  const result = view.workspace().searchDevices?.('pixel')?.[0];
  assert.ok(result);
  page.render(mixedFleet({ accounts: false, page: false }));
  assert.equal(view.workspace().view, 'search');
  assert.equal(view.workspace().canOpen, false);
  await result.open();
  assert.deepEqual(page.asked, ['/api/fleet']);
  assert.deepEqual(page.posted, []);
  page.location.hash = '#macs';
  page.showView();
  assert.equal(view.workspace().view, 'macs');
});

test('command search spans device filters, matches all terms and never pairs on a stale result', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  page.render(mixedFleet());
  view.workspace().find({ words: 'no device', version: '', group: 'mac' }, false);
  const filtered = view.workspace();
  assert.equal(filtered.groups.length, 0);
  assert.deepEqual(commands(filtered, '  17  STUDIO pro ').map(item => item.label), ['Test iPhone']);
  assert.equal(commands(filtered, 'gone').length, 0);
  assert.equal(commands(filtered, 'builds').length, 0);
  assert.ok(commands(filtered, '').every(item => item.group !== 'Open device'));
  commands(filtered, 'clear filters')[0].run();
  assert.equal(view.workspace().finding.group, 'mac');
  assert.equal(view.workspace().finding.words, '');
  const previous = commands(view.workspace(), 'pixel')[0];
  page.render(mixedFleet({ page: false }));
  assert.equal(commands(view.workspace(), 'pixel').length, 0);
  await previous.run();
  assert.deepEqual(page.posted, []);
  assert.deepEqual(page.asked, ['/api/fleet']);
});

test('a device command opens the selected Mac through pairing only once even on repeated activation', async () => {
  const page = fleetPage(address => address.endsWith('/config.json') ? { status: 200, body: { hostId: 'host-a' } }
    : address.endsWith('/pairing') ? { status: 200, body: { code: '123456' } } : { status: 401, body: {} });
  await settle();
  const went: string[] = [];
  page.location.assign = (address: string) => { went.push(address); };
  page.location.hash = '#resources';
  const view = dashboard(page);
  const hosts = ['Mac A', 'Mac B'].map(name => mac(name, { devices: [model('A/#?', { name: 'Phone' })] }));
  page.render(mixedFleet({ hosts }));
  const options = commands(view.workspace(), 'Phone').filter(item => item.group === 'Open device');
  assert.deepEqual(went, []);
  const command = options.find(item => item.detail?.includes('Mac B'))!;
  await Promise.all([command.run(), command.run()]);
  assert.deepEqual(went, ['/h/Mac%20B/?device=A%2F%23%3F#pair=123456']);
  assert.deepEqual(page.posted.map(call => call.address), ['/api/hosts/Mac%20B/pairing']);
});

test('device commands respect visibility, holds, availability and duplicate names', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  const devices = [model('free', { name: 'Pixel' }), model('hidden', { name: 'Pixel', hidden: true }),
    model('busy', { name: 'Pixel', session: { holder: 'agent', state: 'held' } }),
    model('off', { name: 'Pixel', state: 'unavailable' })];
  const hosts = ['First', 'Second'].map(name => mac(name, { sessions: true, devices }));
  page.render(mixedFleet({ hosts, role: 'admin', accounts: true }));
  const available = () => commands(view.workspace(), 'pixel').filter(item => item.group === 'Open device');
  assert.equal(available().length, 2);
  assert.equal(new Set(available().map(item => item.key)).size, 2);
  assert.equal(new Set(available().map(item => item.detail)).size, 2);
  view.workspace().find({ words: '', version: '' }, true);
  assert.equal(available().length, 4);
  page.render(mixedFleet({ hosts, role: 'viewer', accounts: true }));
  assert.equal(available().length, 2);
});

test('run history searches are explicit and available across signed-in fleet pages', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  page.render(mixedFleet({ accounts: true, role: 'viewer' }));
  const fleet = view.workspace();
  const query = '  RuNs   fix/QA & ci=0#builds  ';
  const [search] = commands(fleet, query);
  assert.equal(search.key, 'search-runs');
  assert.equal(runSearchLink(search.detail!), '/?context=fix%2FQA+%26+ci%3D0%23builds#runs');
  assert.equal(search.detail, 'fix/QA & ci=0#builds');
  assert.equal(commands({ ...fleet, accounts: false }, query).some(item => item.key === search.key), false);
  for (const words of ['runs', 'runs   ', 'fix/QA', 'runs ' + 'x'.repeat(501), 'runs invalid\0']) {
    assert.ok(!commands(fleet, words).some(item => item.key === search.key));
  }
});

test('commands only act on the visible build or run list for account members', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  page.render(mixedFleet({ accounts: true }));
  let chosen = 0;
  const fleet: FleetView = { ...view.workspace(), view: 'builds', library: {
    apps: [{ id: 7, name: 'Example' }], selected: null, items: null, selectApp: id => { chosen = id; },
  } };
  commands(fleet, 'example')[0].run();
  assert.equal(chosen, 7);
  assert.equal(commands({ ...fleet, accounts: false }, 'example').length, 0);
  fleet.view = 'runs';
  assert.equal(commands(fleet, 'example').length, 0);
  fleet.runs = { items: [{ id: 'test-123', status: 'failed', createdAt: 1, finishedAt: 3, createdBy: 'QA',
    isCi: true, ci: { branch: 'release' }, total: 1, passed: 0, failed: 1, skipped: 0 }], newer: null, older: null };
  assert.equal(commands(fleet, 'release failed')[0].key, 'run:test-123');
});

test('a dashboard that arrives after a review keeps the comment link and respects work in the basic editor', async () => {
  for (const draft of ['none', 'text', 'attachment', 'posting', 'focused', 'confirming']) {
    const page = fleetPage(address => {
      if (address === '/api/v1/builds/23') return { status: 200, body: sampleBuild };
      if (address === '/api/v1/recordings?buildId=23') return { status: 200, body: [] };
      if (address === '/api/v1/comments?build_id=23') return {
        status: 200, body: [{ id: 20, body: 'A different comment', attachments: [], created_at: NOW }],
      };
      return { status: 401, body: {} };
    }, '?build=23');
    await settle();
    loadLibrary(page);
    page.location.hash = '#comment-19';
    page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'developer' }));
    await settle();
    const list = page.element('comment-list');
    assert.ok(texts(list).includes('A different comment'));
    Object.assign(page.element('library-dialog'), { open: draft === 'confirming' });
    Object.assign(page.element('review'), { contains: () => draft === 'focused' });
    Object.assign(page.element('comment-form'), {
      elements: { body: { value: draft === 'text' ? 'Still writing' : '' }, attachment: { files: draft === 'attachment' ? [{}] : [] } },
      querySelector: () => ({ disabled: draft === 'posting' }),
    });
    const library = dashboard(page, true).workspace().library;
    assert.ok(library && 'review' in library);
    assert.equal(library.linkedComment, 19);
    assert.equal(!!library.panel, draft === 'none', draft);
    assert.equal(texts(list).includes('A different comment'), draft !== 'none', draft);
    assert.equal(page.asked.filter(path => path === '/api/v1/builds/23').length, 1);
  }
});

test('a Viewer comment link hands one review to the shared inspector without fetching duplicate feeds', async () => {
  const page = fleetPage(address => address === '/api/v1/builds/23'
    ? { status: 200, body: sampleBuild } : { status: 401, body: {} }, '?build=23');
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  page.location.hash = '#comment-19';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const library = view.workspace().library;
  assert.ok(library && 'review' in library);
  assert.equal(library.review.id, 23);
  assert.equal(library.panel, true);
  assert.equal(library.linkedComment, 19);
  assert.equal(library.review.edit, null);
  assert.equal(library.review.remove, null);
  assert.deepEqual(page.asked.filter(path => path.startsWith('/api/v1/')), ['/api/v1/builds/23']);
  await page.context.refresh();
  assert.equal(view.latest().view, 'welcome');
});

test('build filters keep the list in place and accept another choice while results are pending', async () => {
  const page = fleetPage(address => {
    if (address === '/api/v1/apps') return { status: 200, body: [{ id: 4, name: 'Notes' }] };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [sampleBuild], total: 1 } };
    return { status: 401, body: {} };
  });
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  page.render(mixedFleet({ accounts: true, role: 'viewer' }));
  await settle();
  const initial = view.workspace().library;
  assert.ok(initial && 'items' in initial && initial.items?.length === 1 && initial.preview);
  const filter = page.context.document.getElementById('review-filter');
  const pending = new Map<string, (items: unknown[]) => void>();
  page.context.fetch = (url: string) => new Promise(resolve => {
    const query = new URL(url, 'https://example.com');
    assert.equal(query.pathname, '/api/v1/builds');
    assert.equal(query.searchParams.get('app_id'), '4');
    pending.set(query.searchParams.get('status')!, items => resolve({ ok: true, json: async () => ({ items, total: items.length }) }));
  });
  for (const value of ['Backlog', 'Done']) {
    filter.value = value;
    filter.onchange();
    const loading = view.workspace().library;
    assert.ok(loading && 'items' in loading && loading.loading);
    assert.equal(loading.items, initial.items);
    assert.equal(page.element('library-message').className, 'sr-only');
    assert.equal(page.context.document.getElementById('releases').inert, false);
    assert.ok(pending.has(value));
  }
  await assert.rejects(initial.preview(23, new AbortController().signal), /no longer available/);
  pending.get('Done')!([]);
  await settle();
  const latest = view.workspace().library;
  assert.ok(latest && 'items' in latest && !latest.loading && latest.items?.length === 0);
  assert.equal(latest.empty, 'No builds match these filters.');
  pending.get('Backlog')!([sampleBuild]);
  await settle();
  assert.equal(view.workspace().library, latest);
});

test('returning to Builds keeps the catalog still while rechecking apps and releases', async () => {
  const apps = [{ id: 4, name: 'Notes' }];
  const page = fleetPage(address => {
    if (address === '/api/v1/apps') return { status: 200, body: apps };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [sampleBuild], total: 1 } };
    return { status: 401, body: {} };
  });
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  const viewer = mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' });
  page.render(viewer);
  await settle();
  const catalog = view.workspace().library;
  assert.ok(catalog && 'items' in catalog && catalog.items?.length === 1 && catalog.preview);
  page.location.hash = '#sessions';
  page.showView();
  let finish: () => void;
  page.context.fetch = async (url: string) => {
    if (url === '/api/v1/apps') return { ok: true, json: async () => apps };
    assert.match(url, /builds\?app_id=4/);
    return new Promise(resolve => {
      finish = () => resolve({ ok: true, json: async () => ({ items: [], total: 0 }) });
    });
  };
  page.location.hash = '#builds';
  page.showView();
  const busy = () => {
    const loading = view.workspace().library;
    assert.ok(loading && 'items' in loading && loading.loading);
    assert.equal(loading.items, catalog.items);
    assert.equal(page.element('library-message').className, 'sr-only');
  };
  busy();
  await settle();
  busy();
  await assert.rejects(catalog.preview(23, new AbortController().signal), /no longer available/);
  finish!();
  await settle();
  const updated = view.workspace().library;
  assert.ok(updated && 'items' in updated && !updated.loading && updated.items?.length === 0);
  apps.length = 0;
  page.showView();
  await settle();
  const empty = view.workspace().library;
  assert.ok(empty && 'apps' in empty && !empty.loading && !empty.apps.length && !empty.items);
  page.render({ ...viewer, member_id: 'two' });
  assert.equal(view.workspace().library, null);
});

test('switching tabs during an app change cannot restore builds under the wrong app', async () => {
  const apps = [{ id: 4, name: 'Notes' }, { id: 5, name: 'Calendar' }];
  const page = fleetPage(address => {
    if (address === '/api/v1/apps') return { status: 200, body: apps };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [sampleBuild], total: 1 } };
    return { status: 401, body: {} };
  });
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const notes = view.workspace().library;
  assert.ok(notes && 'apps' in notes && notes.items?.length === 1);
  const pending: (() => void)[] = [];
  page.context.fetch = async (url: string) => {
    if (url === '/api/v1/apps') return { ok: true, json: async () => apps };
    assert.match(url, /builds\?app_id=5/);
    return new Promise(resolve => pending.push(() => resolve({ ok: true, json: async () => ({ items: [], total: 0 }) })));
  };
  notes.selectApp(5);
  page.location.hash = '#sessions';
  page.showView();
  page.location.hash = '#builds';
  page.showView();
  await settle();
  const calendar = view.workspace().library;
  assert.ok(calendar && 'apps' in calendar && calendar.selected === 5);
  assert.equal(page.element('app-title').textContent, 'Calendar');
  assert.equal(calendar.items, null);
  assert.equal(pending.length, 2);
  pending[1]();
  await settle();
  const loaded = view.workspace().library;
  assert.ok(loaded && 'items' in loaded && !loaded.loading && loaded.items?.length === 0);
  pending[0]();
  await settle();
  assert.equal(view.workspace().library, loaded);
});

test('the app breadcrumb selects its catalog and lets the user change apps', async () => {
  const page = fleetPage(address => {
    if (address.endsWith('/apps')) return { status: 200, body: [{ id: 3, name: 'Other' }, { id: 4, name: 'Notes' }] };
    if (address.startsWith('/api/v1/builds?')) return { status: 200, body: { items: [], total: 0 } };
    return { status: 401, body: {} };
  }, '?app=4');
  await settle();
  loadLibrary(page);
  const view = dashboard(page, true);
  page.render(mixedFleet({ accounts: true, role: 'viewer' }));
  await settle();
  const library = view.workspace().library;
  assert.ok(library && 'apps' in library);
  assert.equal(library.selected, 4);
  const previousRequests = page.asked.length;
  library.selectApp(4);
  assert.equal(page.asked.length, previousRequests);
  library.selectApp(3);
  const pending = view.workspace().library;
  assert.ok(pending && 'apps' in pending && pending.loading);
  assert.equal(pending.selected, 3);
  assert.equal(pending.items, library.items);
  assert.equal(page.element('app-title').textContent, 'Notes');
  assert.equal(page.element('library-message').className, 'sr-only');
  await settle();
  assert.equal(page.element('app-title').textContent, 'Other');
  assert.equal(page.asked.length, previousRequests + 1);
  assert.equal(page.location.search, '?app=3');
  assert.match(page.asked.at(-1)!, /app_id=3/);
});

async function testPicker(hosts: unknown[], platform = 'ios') {
  const page = fleetPage(address => {
    if (address === '/api/v1/builds/23') return { status: 200, body: { ...sampleBuild, platform } };
    if (address.endsWith('config.json')) return { status: 200, body: { hostId: 'test', versions: { max: 13 } } };
    if (address.endsWith('pairing')) return { status: 200, body: { code: '123456' } };
    return { status: 401, body: {} };
  }, '?build=23');
  await settle();
  const opened: string[] = [];
  Object.assign(page.location, { assign: (address: string) => opened.push(address) });
  loadLibrary(page);
  const view = dashboard(page, true);
  const render = (hosts: unknown[]) => page.render(mixedFleet({ accounts: true, role: 'viewer', hosts }));
  render(hosts);
  await settle();
  const library = view.workspace().library;
  assert.ok(library && 'review' in library && library.review.test);
  library.review.test();
  const machines = () => {
    const picker = view.workspace().picker;
    assert.ok(picker && 'hosts' in picker);
    return picker;
  };
  const devices = () => {
    const picker = view.workspace().picker;
    assert.ok(picker && 'groups' in picker);
    return picker;
  };
  return { page, render, opened, view, machines, devices };
}

test('automation-only Macs stay visible but cannot be used for manual builds or quick open', async () => {
  const phone = { ...device('A', 'booted'), kind: 'simulator' };
  const studio = mac('Studio', { sessions: true, devices: [phone] });
  const worker = { ...studio, browser_disabled: true };
  const { machines, devices, page, opened, view, render } = await testPicker([worker]);
  const host = machines().hosts[0];
  assert.equal(host.available, 0);
  assert.equal(host.blocked, true);
  assert.equal(host.note, 'Reserved for automation');
  machines().select('Studio');
  assert.equal(machines().hosts.length, 1);
  assert.equal(view.workspace().searchDevices('').length, 0);
  machines().browse!();
  const entry = devices().groups[0].entries[0];
  assert.equal(entry.available, false);
  assert.equal(entry.status.text, 'Reserved for automation');
  // Reserved is not broken: it has a tone of its own, not the one that is drawn in red.
  assert.equal(entry.status.tone, 'reserved');
  await entry.open();
  render([studio]);
  const previouslyAvailable = devices().groups[0].entries[0];
  assert.equal(previouslyAvailable.available, true);
  render([worker]);
  await previouslyAvailable.open();
  assert.deepEqual(opened, []);
  assert.deepEqual(page.posted, []);
});

test('the build picker respects platform, hiding, CPU admission, boot exceptions and memory-only limits', async () => {
  const phone = { ...device('A', 'booted'), kind: 'simulator' };
  const stopped = { ...phone, id: 'B', state: 'shutdown' };
  const busy = { sessions: true, load_limit: 80, level: 'overloaded', devices: [phone] };
  const memory = { ...busy, load: loaded(42, 93), overload: { memory: true } };
  const targets = [
    mac('CPU', { ...busy, load: loaded(95, 45), overload: { cpu: true } }),
    mac('Starting', { ...busy, load: loaded(95, 45, { starting_device: true }), overload: { cpu: false } }),
    mac('Memory', { ...memory, devices: [phone, stopped] }),
    mac('Full', { ...memory, devices: [stopped] }),
    mac('Hidden', { devices: [{ ...phone, hidden: true }] }),
    mac('Hardware', { devices: [{ ...phone, kind: 'physical' }] }),
    mac('Offline', { devices: [phone], connected: false }),
    mac('Other', { devices: [{ ...phone, platform: 'android', kind: 'emulator' }] }),
  ];
  const { machines, devices, page } = await testPicker(targets);
  assert.deepEqual(Array.from(machines().hosts, host => [host.id, host.blocked]),
    [['CPU', true], ['Starting', false], ['Memory', false], ['Full', true]]);
  assert.match(machines().hosts[0].note, /processor/);
  assert.match(machines().hosts[1].state, /Starting a device/);
  assert.equal(machines().hosts[1].free, '2 of 4');
  assert.deepEqual(Array.from(machines().hosts, item => [item.available, item.compatible]), [[0, 1], [1, 1], [1, 2], [0, 1]]);
  machines().select('CPU');
  assert.equal(machines().hosts.length, 4);
  machines().select('Memory');
  const entries = devices().groups[0].entries;
  assert.deepEqual(Array.from(entries, entry => entry.available), [true, false]);
  await entries[1].open();
  assert.deepEqual(page.posted, []);
  devices().select(null);
  assert.equal(machines().hosts.length, 4);
  const android = await testPicker(targets, 'android');
  assert.deepEqual(Array.from(android.machines().hosts, host => host.id), ['Other']);
});

test('the build picker accepts exactly the platform and device kinds supported by Start QA', async () => {
  const target = (id: string, platform: string, kind: string) =>
    mac(id, { sessions: true, devices: [{ ...device('phone', 'booted'), platform, kind }] });
  const hosts = [
    target('Phone', 'iOS', 'simulator'), target('Tablet', 'iPadOS', 'simulator'),
    target('First', 'android', 'emulator'), target('Second', 'Android', 'emulator'),
    target('Physical', 'android', 'physical'), target('Unknown', 'android', 'unknown'),
    target('Wrong', 'android', 'simulator'), target('Other', 'iOS', 'emulator'),
  ];
  const ios = await testPicker(hosts);
  assert.deepEqual(Array.from(ios.machines().hosts, host => host.id), ['Phone', 'Tablet']);
  const { machines, devices, render, page, opened } = await testPicker(hosts, 'android');
  assert.deepEqual(Array.from(machines().hosts, host => host.id), ['First', 'Second']);
  machines().select('Second');
  const chosen = devices().groups[0].entries[0];
  render([hosts[2], target('Second', 'Android', 'physical')]);
  assert.equal(devices().groups.length, 0);
  await chosen.open();
  assert.deepEqual(page.posted, []);
  assert.deepEqual(opened, []);
  render(hosts);
  await devices().groups[0].entries[0].open();
  assert.deepEqual(opened, ['/h/Second/?device=phone&build=23#pair=123456']);
});

test('all Macs build selection scopes identical device IDs and follows live eligibility and search', async () => {
  const phone = { ...device('A', 'booted'), kind: 'simulator', name: 'Office Phone' };
  const first = mac('First', { sessions: true, devices: [phone, { ...phone, id: 'x', hidden: true }] });
  const second = mac('Second', { sessions: true, devices: [phone, { ...phone, id: 'y', kind: 'physical' }] });
  const { machines, devices, render, page, opened } = await testPicker([first, second]);
  const stale = machines();
  render([first]);
  stale.browse!();
  assert.equal(machines().hosts.length, 1);
  render([first, second]);
  machines().browse!();
  assert.equal(devices().host, 'All Macs');
  const entries = devices().groups[0].entries;
  assert.equal(entries.length, 2);
  assert.notEqual(entries[0].key, entries[1].key);
  devices().find('office SECOND', 'iOS 26.0');
  assert.equal(devices().groups[0].entries.length, 1);
  const target = devices().groups[0].entries[0];
  assert.equal(target.host, 'Second');
  render([first, { ...second, overload: { cpu: true } }]);
  await target.open();
  await devices().groups[0].entries[0].open();
  assert.deepEqual(page.posted, []);
  render([first]);
  assert.equal(devices().groups.length, 0);
  render([first, second]);
  await devices().groups[0].entries[0].open();
  assert.deepEqual(opened, ['/h/Second/?device=A&build=23#pair=123456']);
});

test('the picker resumes the exact personal hold on an overloaded Mac and excludes expired holds', async () => {
  const session = { holder: 'member', member: { id: 'm_me' }, state: 'waiting', id: 'held', until: NOW + 60 };
  const phone = { ...device('A', 'booted'), kind: 'simulator', session };
  const host = mac('Lab', { sessions: true, overload: { cpu: true }, devices: [
    phone, { ...phone, id: 'B', session: { ...session, until: NOW } },
  ] });
  const { machines, devices, opened } = await testPicker([host]);
  assert.equal(machines().hosts[0].available, 1);
  machines().select('Lab');
  assert.equal(devices().groups[0].entries[1].available, false);
  await devices().groups[0].entries[0].open();
  assert.deepEqual(opened, ['/h/Lab/?device=A&build=23&session=held#pair=123456']);
});

test('test devices filter by original name and version, update holds live and reject stale opens', async () => {
  const phone = { ...device('A', 'booted'), kind: 'simulator', name: 'Front desk', originalName: 'Test Phone', favorite: true };
  const waiting = { holder: 'member', member: { id: 'm_me' }, state: 'waiting', until: NOW + 60 };
  const host = mac('studio', { sessions: true, ends_sessions: true, devices: [
    { ...phone, id: 'B', os_version: '18.0', name: 'Other', originalName: 'Another', session: { holder: 'agent' } },
    { ...phone, id: 'C', os_version: '', session: waiting }, phone,
  ] });
  const { machines, devices, view, opened, page, render } = await testPicker([host]);
  assert.equal(view.workspace().waiting.length, 1);
  machines().select('studio');
  assert.deepEqual(Array.from(devices().groups, group => group.key), ['iOS 26.0', 'iOS 18.0', 'unknown']);
  assert.equal(devices().groups[1].entries[0].available, false);
  assert.equal(devices().groups[2].entries[0].available, true);
  devices().find('test phone', 'iOS 26.0');
  assert.equal(devices().groups.length, 1);
  const original = devices().groups[0].entries[0];
  assert.equal(original.name, 'Front desk');
  render([{ ...host, devices: [{ ...phone, session: { holder: 'local' } }] }]);
  await original.open();
  assert.equal(devices().groups[0].entries[0].available, false);
  render([]);
  assert.equal(devices().host, null);
  render([host]);
  assert.equal(devices().words, 'test phone');
  const cancelled = devices().groups[0].entries[0];
  devices().close();
  await cancelled.open();
  assert.equal(view.workspace().picker, null);
  assert.deepEqual(page.posted, []);
  const review = view.workspace().library;
  assert.ok(review && 'review' in review && review.review.test);
  review.review.test();
  machines().select('studio');
  await devices().groups[0].entries[0].open();
  assert.deepEqual(opened, ['/h/studio/?device=A&build=23#pair=123456']);
  assert.equal(page.posted.length, 1);
  assert.equal(view.workspace().picker, null);
});

test('rescan is per Mac, coalesces requests and honors role, capabilities and cooldown', async () => {
  const host = mac('My Mac', { rescan_after: 0 });
  const current = mixedFleet({ hosts: [host], role: 'admin', accounts: true });
  const page = fleetPage(address => {
    if (address.endsWith('/rescan')) return { status: 202, body: { ok: true } };
    return { status: 200, body: { ...current, hosts: [{ ...host, rescan_after: 15 }] } };
  });
  await settle();
  const view = dashboard(page);
  const control = () => view.workspace().hosts[0].rescan;
  page.render(current);
  const command = commands(view.workspace(), 'rescan my mac').find(item => item.key === 'rescan:My Mac');
  assert.ok(command);
  const stale = control()?.request;
  const sending = command.run();
  assert.equal(control()?.pending, true);
  assert.equal(control()?.request, null);
  await stale?.();
  await sending;
  assert.equal(control()?.pending, false);
  assert.equal(control()?.wait, 15);
  assert.equal(control()?.request, null);
  for (const override of [{ role: 'viewer' }, { role: 'qa' }, { hosts: [{ ...host, connected: false }] },
    ...[undefined, null, -1, 1.5, '0'].map(rescan_after => ({ hosts: [{ ...host, rescan_after }] }))]) {
    page.render({ ...current, ...override });
    assert.equal(control(), null);
    assert.ok(!commands(view.workspace(), 'rescan').some(item => item.key.startsWith('rescan:')));
    await stale?.();
  }
  assert.deepEqual(page.posted, [{ address: '/api/hosts/My%20Mac/rescan', body: {} }]);
});

test('rescan failures leave the Mac available for retry without pairing or navigating', async () => {
  const current = mixedFleet({ role: 'admin', accounts: true, hosts: [mac('studio', { rescan_after: 0 })] });
  const page = fleetPage(address => address.endsWith('/rescan') ? { status: 503, body: { error: 'The Mac is busy.' } }
    : { status: 200, body: current });
  await settle();
  const view = dashboard(page);
  await view.workspace().hosts[0].rescan?.request?.();
  assert.equal(page.message(), 'The Mac is busy.');
  assert.equal(typeof view.workspace().hosts[0].rescan?.request, 'function');
  assert.deepEqual(page.posted.map(item => item.address), ['/api/hosts/studio/rescan']);
});

test('management opens only a review dialog on an enabled Mac for an administrator and a free virtual device', async () => {
  const page = fleetPage(address => ({ status: 200, body: address.endsWith('/config.json') ? { hostId: 'studio' }
    : address.endsWith('/pairing') ? { code: '123456' } : mixedFleet() }));
  await settle();
  const went: string[] = [];
  page.location.assign = address => went.push(address);
  const view = dashboard(page);
  const devices = [model('A /?#', { name: 'Phone', kind: 'simulator', state: 'shutdown' }), model('B', { name: 'Pixel', kind: 'emulator' }),
    model('C', { name: 'Physical', kind: 'physical' }), model('D', { name: 'Held', kind: 'simulator', session: { holder: 'agent', state: 'held' } }),
    model('E', { name: 'Starting', kind: 'emulator', start: { reason: 'another_starting' } }), model('F', { name: 'Gone', kind: 'simulator', state: 'unavailable' })];
  const host = mac('My Mac', { sessions: true, manages_devices: true, devices });
  const current = mixedFleet({ hosts: [host], role: 'admin', accounts: true });
  page.render(current);
  const initial = view.workspace();
  const rows = initial.groups.flatMap(group => group.entries);
  assert.deepEqual(Array.from(rows.filter(row => row.remove), row => row.name).sort(), ['Phone', 'Pixel']);
  const create = commands(initial, 'create simulator my mac').find(item => item.key === 'create:My Mac');
  assert.equal(create?.detail, 'My Mac');
  await create?.run();
  await rows.find(row => row.name === 'Phone')?.remove?.();
  assert.deepEqual(went, ['/h/My%20Mac/?manage=create#pair=123456', '/h/My%20Mac/?manage=delete&target=A%20%2F%3F%23#pair=123456']);
  for (const override of [{ role: 'qa' }, { role: 'viewer' }, { page: false }, { hosts: [{ ...host, manages_devices: false }] },
    { hosts: [{ ...host, sessions: false }] }, { hosts: [{ ...host, connected: false }] }]) {
    page.render({ ...current, ...override });
    assert.equal(view.workspace().hosts[0].create, null);
    assert.ok(!commands(view.workspace(), 'create').some(item => item.key.startsWith('create:')));
    assert.ok(view.workspace().groups.flatMap(group => group.entries).every(row => !row.remove));
    await initial.hosts[0].create?.();
    assert.equal(went.length, 2);
  }
});

test('the workspace replaces the built-in list and keeps its filters, favorites and access rules', async () => {
  const page = fleetPage(undefined, '?find=iphone');
  await settle();
  const fleet = mixedFleet({ accounts: true, role: 'admin', workspace: 'Test fleet' });
  Object.assign(fleet.hosts[0].devices[1], { favorite: true });
  Object.assign(fleet.hosts[0].devices[2], { hidden: true });
  page.render(fleet);
  assert.ok(page.groups().length);
  const view = dashboard(page);
  assert.equal(page.groups().length, 0);
  assert.equal(page.hosts().length, 0);
  const initial = view.workspace();
  assert.equal(initial.title, 'Test fleet');
  assert.equal(initial.view, 'macs');
  assert.equal(initial.finding.words, 'iphone');
  assert.equal(initial.total, 5);
  assert.equal(initial.groups[0].label, 'Favorites');
  assert.equal(initial.groups[0].entries[0].name, 'Old iPhone');
  assert.equal(typeof initial.groups[0].entries[0].edit, 'function');
  assert.equal(initial.groups.flatMap(group => group.entries).length, 3);
  initial.find({ words: 'Pixel', version: '' }, true);
  const revealed = view.workspace();
  assert.equal(revealed.total, 6);
  assert.equal(revealed.groups[0].entries[0].name, 'Test Pixel');
  assert.equal(page.location.search, '?find=Pixel');
  page.render({ ...fleet, role: 'viewer' });
  assert.equal(view.workspace().hidden, false);
  assert.equal(view.workspace().groups.length, 0);
  view.workspace().find({ words: '', version: 'iOS 26.0' }, true);
  assert.equal(view.workspace().hidden, false);
  assert.equal(page.location.search, '?version=iOS+26.0');
  const entries = view.workspace().groups[0].entries;
  assert.equal(entries.length, 2);
  assert.equal(entries[0].edit, null);
  await entries[0].toggleFavorite!();
  assert.deepEqual(page.posted.at(-1), { address: '/api/account', body: {
    host: 'Studio Mac', device: 'A', action: 'favorite', enabled: true,
  } });
  assert.equal(view.latest().view, 'welcome');
  assert.equal('groups' in view.latest(), false);
});

test('the workspace restricts account-only views and clears a waiting session on sign-out', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  assert.equal(view.latest().view, 'welcome');
  page.location.hash = '#runs';
  page.render(mixedFleet());
  assert.equal(view.workspace().view, 'macs');
  assert.equal(view.workspace().groups[0].entries[0].toggleFavorite, null);
  const fleet = mixedFleet({ accounts: true, role: 'qa' });
  Object.assign(fleet.hosts[0], { ends_sessions: true });
  Object.assign(fleet.hosts[0].devices[0], { session: {
    holder: 'member', member: { id: fleet.member_id }, state: 'waiting', until: NOW + 120,
  } });
  page.render(fleet);
  assert.equal(view.workspace().view, 'runs');
  page.location.hash = '#builds';
  page.showView();
  assert.equal(view.workspace().view, 'builds');
  page.location.hash = '#macs';
  page.showView();
  const [waiting] = view.workspace().waiting;
  assert.equal(waiting.name, 'Test iPhone');
  assert.equal(typeof waiting.end, 'function');
  await view.workspace().refresh();
  assert.equal(view.latest().view, 'welcome');
  assert.equal('waiting' in view.latest(), false);
});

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

test('device groups keep favorites unique, overrides authoritative and independent of team aliases', async () => {
  const page = fleetPage(undefined, '?group=form');
  await settle();
  const fleet = mixedFleet();
  fleet.hosts[0].devices[0] = { ...fleet.hosts[0].devices[0], favorite: true };
  fleet.hosts[0].devices[2] = { ...fleet.hosts[0].devices[2], form_factor: 'watch' };
  fleet.hosts[1].devices[2] = model('F', { name: 'iPad tester', platform: 'android', form_factor: 'constructor' });
  fleet.hosts[1].devices.push(model('H', { name: 'Duo', model: 'iPhone Duo', platform: 'iOS' }),
    model('I', { name: 'Living room', platform: 'tvOS' }), model('J', { name: 'Vision', platform: 'visionOS' }));
  page.render(fleet);
  assert.deepEqual(groupsOf(page), [
    ['Favorites', ['Test iPhone']], ['Phone', ['Old iPhone', 'Lab iPhone']], ['Tablet', ['Lab iPad']],
    ['Foldable', ['Duo']], ['Watch', ['Test Pixel']], ['TV', ['Living room']], ['Headset', ['Vision']], ['Other', ['iPad tester']],
  ]);
  const select = page.element('group-by');
  select.value = 'mac';
  select.listeners.get('change')!({});
  assert.equal(page.location.search, '?group=mac');
  assert.deepEqual(groupsOf(page).map(([label]) => label), ['Favorites', 'Lab Mac', 'Studio Mac']);
  assert.equal(groupsOf(page).flatMap(([, names]) => names).length, 9);
  const version = page.element('version');
  version.value = 'iOS 26.0';
  version.listeners.get('change')!({});
  assert.equal(page.location.search, '?version=iOS+26.0&group=mac');
  assert.deepEqual(groupsOf(page), [['Favorites', ['Test iPhone']], ['Lab Mac', ['Lab iPad']]]);
});

test('device status filters distinguish unavailable, overloaded, unknown and held devices on refresh', async () => {
  const page = fleetPage(undefined, '?group=mac&availability=free');
  await settle();
  const fleet = mixedFleet();
  fleet.hosts[0] = { ...fleet.hosts[0], overload: { memory: true } };
  fleet.hosts[0].devices[1] = { ...fleet.hosts[0].devices[1], state: 'shutdown' };
  fleet.hosts[0].devices[2] = { ...fleet.hosts[0].devices[2], state: 'unavailable' };
  fleet.hosts[1].devices[0] = { ...fleet.hosts[1].devices[0], session: { state: 'held', holder: 'agent' } };
  fleet.hosts[1].devices[1] = { ...fleet.hosts[1].devices[1], session: { state: 'waiting', holder: 'member', member: { id: 'm_me' }, until: NOW + 30 } };
  fleet.hosts[1].devices[2] = { ...fleet.hosts[1].devices[2], hidden: true };
  fleet.hosts.push(mac('Legacy', { devices: [model('S', { name: 'Unknown' })] }));
  page.render(fleet);
  assert.deepEqual(groupsOf(page), [['Studio Mac', ['Test iPhone']]]);
  assert.equal(page.found(), '1 device of 6');
  const status = page.element('availability');
  status.value = 'mine';
  status.listeners.get('change')!({});
  assert.deepEqual(groupsOf(page), [['Lab Mac', ['Lab iPad']]]);
  const view = dashboard(page);
  const names = () => Array.from(view.workspace().groups.flatMap(group => group.entries), entry => entry.name);
  assert.equal(view.workspace().finding.availability, 'mine');
  view.workspace().find({ ...view.workspace().finding, availability: 'held' }, false);
  assert.deepEqual(names(), ['Lab iPhone']);
  view.workspace().find({ ...view.workspace().finding, availability: 'off' }, false);
  assert.deepEqual(names(), ['Old iPhone', 'Test Pixel']);
  fleet.hosts[0] = { ...fleet.hosts[0], overload: { cpu: true } };
  page.render(fleet);
  assert.deepEqual(names(), ['Test iPhone', 'Old iPhone', 'Test Pixel']);
  // A Mac kept for automation counts as unavailable, whoever holds its devices.
  page.render({ ...fleet, hosts: fleet.hosts.map((host: object, index: number) => index ? host : { ...host, overload: undefined, browser_disabled: true }) });
  assert.deepEqual(names(), ['Test iPhone', 'Old iPhone', 'Test Pixel']);
  page.render(fleet);
  assert.equal(page.location.search, '?availability=off&group=mac');
  assert.equal(view.workspace().versions.length, 5);
  view.workspace().find({ ...view.workspace().finding, group: 'form', words: 'Pixel', version: 'Android 16' }, false);
  assert.equal(view.workspace().groups[0].label, 'Phone');
  assert.equal(page.location.search, '?find=Pixel&version=Android+16&availability=off&group=form');
  assert.deepEqual(page.posted, []);
});

test('favorite-only links group matching devices by Mac and follow the current account and visibility', async () => {
  const page = fleetPage(undefined, '?factor=phone&favorites=1&group=mac');
  await settle();
  const fleet = mixedFleet({ accounts: true, role: 'admin' });
  Object.assign(fleet.hosts[0].devices[0], { favorite: true });
  Object.assign(fleet.hosts[0].devices[1], { favorite: true, hidden: true });
  Object.assign(fleet.hosts[0].devices[2], { favorite: true, form_factor: 'tablet' });
  Object.assign(fleet.hosts[1].devices[0], { favorite: true });
  page.render(fleet);
  assert.deepEqual(groupsOf(page), [['Lab Mac', ['Lab iPhone']], ['Studio Mac', ['Test iPhone']]]);
  assert.equal(page.found(), '2 devices of 5');
  const factor = page.element('device-factor');
  const favorites = page.element('favorites-only');
  assert.equal(factor.value, 'phone');
  assert.equal(favorites.checked, true);
  const visibility = page.element('show-hidden');
  Object.assign(visibility, { checked: true });
  visibility.listeners.get('change')!({});
  assert.equal(page.found(), '3 devices of 6');
  page.render(mixedFleet({ accounts: true, role: 'viewer', member_id: 'other' }));
  assert.equal(visibility.checked, false);
  assert.deepEqual(groupsOf(page), []);
  assert.match(page.found(), /No favorites match/);
  Object.assign(favorites, { checked: false });
  favorites.listeners.get('change')!({});
  assert.equal(page.location.search, '?factor=phone&group=mac');
  assert.equal(page.found(), '4 devices of 6');
  factor.value = 'tablet';
  factor.listeners.get('change')!({});
  assert.deepEqual(groupsOf(page), [['Lab Mac', ['Lab iPad']]]);
  factor.value = '';
  factor.listeners.get('change')!({});
  assert.equal(page.location.search, '?group=mac');
  assert.deepEqual(page.posted, []);
});

test('saved form and favorite filters combine with availability and clear without changing grouping', async () => {
  const page = fleetPage();
  await settle();
  page.context.location.origin = 'https://fleet.example.com';
  const filters = { words: '', version: '', availability: 'free', group: 'form', factor: 'tablet', favorites: true };
  const fleet = mixedFleet({ accounts: true, role: 'admin', device_views: [{ id: 'private', name: 'QA lab', filters }] });
  Object.assign(fleet.hosts[0].devices[2], { favorite: true, form_factor: 'tablet', name: 'Phone' });
  Object.assign(fleet.hosts[1].devices[1], { favorite: true, state: 'unavailable' });
  page.render(fleet);
  const view = dashboard(page);
  commands(view.workspace(), 'saved tablet favorites')[0].run();
  assert.equal(view.workspace().deviceViews!.items[0].active, true);
  assert.equal(view.workspace().deviceViews!.link, 'https://fleet.example.com/?availability=free&factor=tablet&favorites=1&group=form#macs');
  assert.equal(view.workspace().groups[0].label, 'Tablet');
  assert.deepEqual(Array.from(view.workspace().groups[0].entries, item => item.name), ['Phone']);
  commands(view.workspace(), 'starred')[0].run();
  assert.equal(view.workspace().deviceViews!.items[0].active, false);
  assert.equal(page.location.search, '?availability=free&factor=tablet&group=form');
  assert.equal(view.workspace().groups[0].label, 'Favorites');
  commands(view.workspace(), 'starred')[0].run();
  assert.equal(view.workspace().deviceViews!.items[0].active, true);
  commands(view.workspace(), 'clear filters')[0].run();
  assert.equal(page.location.search, '?group=form');
  assert.equal(view.workspace().found, '6 devices');
  assert.deepEqual(page.posted, []);
});

test('unknown grouping, factor, favorites and status parameters fall back to the full version list', async () => {
  const page = fleetPage(undefined, '?group=__proto__&availability=constructor&factor=toString&favorites=false');
  await settle();
  page.render(mixedFleet());
  assert.equal(page.found(), '6 devices');
  assert.equal(groupsOf(page)[0][0], 'iOS 26.2');
  assert.equal(page.element('group-by').value, '');
  assert.equal(page.element('availability').value, '');
  assert.equal(page.element('device-factor').value, '');
  assert.equal(page.element('favorites-only').checked, false);
  assert.equal(page.element('favorite-filter').hidden, true);
});

test('favorites move to the top once; only administrators can reveal hidden devices', async () => {
  const page = fleetPage();
  await settle();
  const fleet = mixedFleet({ accounts: true, role: 'admin' });
  Object.assign(fleet.hosts[0].devices[1], { favorite: true });
  Object.assign(fleet.hosts[0].devices[2], { hidden: true, name: 'Release phone', originalName: 'Test Pixel' });
  page.render(fleet);
  assert.deepEqual(groupsOf(page)[0], ['Favorites', ['Old iPhone']]);
  assert.equal(page.found(), '5 devices');
  assert.equal(groupsOf(page).flatMap(([, names]) => names).filter(name => name === 'Old iPhone').length, 1);
  const visibility = page.element('show-hidden');
  Object.assign(visibility, { checked: true });
  visibility.listeners.get('change')!({});
  assert.equal(page.found(), '6 devices');
  const search = page.element('search');
  search.value = 'Pixel';
  search.listeners.get('input')!({});
  assert.deepEqual(groupsOf(page), [['Android 16', ['Release phone']]]);
  page.render({ ...fleet, role: 'viewer' });
  assert.equal(page.element('visibility').hidden, true);
  assert.deepEqual(groupsOf(page), []);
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

test('session list links restore only known filters and cannot open a device', async () => {
  const search = { filter: 'mine', words: 'Điện thoại #2 & + /?= 🧭' };
  const hash = sessionSearchLink(search);
  assert.deepEqual(sessionSearch(hash), search);
  assert.equal(shareSessionURL(hash, 'https://fleet.example/'), null);
  for (const invalid of ['#sessions', '#sessions/waiting', '#sessions/a/b/id-test', '#sessions?state=other&q=%00',
    '#macs?q=device', '#sessions?q=x%0ay', '#sessions?q=' + 'a'.repeat(501)]) {
    assert.equal(sessionSearchLink(sessionSearch(invalid)), '#sessions');
  }
  const session = { id: 'hold', holder: 'member', member: { id: 'm_me' }, state: 'held', since: NOW - 50 };
  const fleet = mixedFleet({ hosts: ['Studio', 'Office'].map(name => mac(name, { sessions: true, devices: [
    model('A', { name: 'Phone', session: name === 'Studio' ? session : { ...session, member: { id: 'other', name: 'Alex' }, state: 'waiting' } }),
    model('B', { name: 'Private', hidden: true, session: { ...session, member: { id: 'other' } } }),
  ] })) });
  const page = fleetPage(() => ({ status: 200, body: fleet }), '', '#sessions?q=phone&state=mine');
  await settle();
  const workspace = dashboard(page).workspace();
  assert.equal(workspace.view, 'sessions');
  assert.equal(workspace.sessions.selected, null);
  const rows = workspace.sessions.rows;
  assert.equal(rows.length, 2);
  for (const [filter, words, expected] of [['mine', 'PHONE', 'You'], ['held', 'Studio', 'You'],
    ['waiting', 'alex phone', 'Alex'], ['', 'phone OffICE', 'Alex']]) {
    assert.deepEqual(Array.from(filterSessions(rows, { filter, words }), row => row.holder), [expected]);
  }
  assert.equal(filterSessions(rows, { words: 'studio', filter: 'waiting' }).length, 0);
  assert.equal(commands(workspace, 'Alex Office phone').find(item => item.group === 'Sessions')?.key, '#sessions/Office/A/id-hold');
  assert.equal(commands(workspace, 'sessions studio phone')[0].key, 'search-sessions');
  assert.equal(commands(workspace, 'sessions ' + 'a'.repeat(501)).length, 0);
  assert.deepEqual(page.posted, []);
  assert.deepEqual(page.asked, ['/api/fleet']);
});

test('session browsing follows filtered identities, skipping expired, legacy and replaced holds', async () => {
  const page = fleetPage();
  await settle();
  const mine = { holder: 'member', member: { id: 'm_me' }, state: 'waiting', since: NOW - 30 };
  const devices = ['A', 'B', 'C', 'D', 'E'].map((id, i) => model(id, {
    name: 'Phone ' + id, session: { ...mine, id: i === 1 ? undefined : id, until: NOW + 10 + i,
      member: i === 4 ? { id: 'other' } : mine.member },
  }));
  devices.push(model('F', { session: { holder: 'agent', state: 'held' } }));
  page.render(mixedFleet({ hosts: [mac('Studio', { sessions: true, devices })] }));
  const rows = dashboard(page).workspace().sessions.rows;
  const now = rows[0].expires! - 1;
  const waiting = waitingForYou(rows, now);
  assert.equal(waiting.length, 4);
  const a = '#sessions/Studio/A/id-A', c = '#sessions/Studio/C/id-C', d = '#sessions/Studio/D/id-D';
  assert.deepEqual(sessionNeighbors(waiting, a, now), { position: 1, total: 3, previous: null, next: c });
  assert.deepEqual(sessionNeighbors(waiting, c, now), { position: 2, total: 3, previous: a, next: d });
  assert.deepEqual(sessionNeighbors(waiting, d, now + 1), { position: 2, total: 2, previous: c, next: null });
  assert.equal(sessionNeighbors(rows, a, now + 1), null);
  assert.equal(sessionNeighbors(rows, a + '-old', now), null);
  assert.equal(sessionNeighbors(rows, waiting[1].href!, now), null);
  assert.equal(sessionNeighbors(filterSessions(rows, { filter: 'mine', words: 'Phone A' }), a, now), null);
  assert.deepEqual(page.posted, []);
});

test('Sessions lists connected Macs only, prioritizes interrupted holds and gates actions by ownership', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  page.location.hash = '#sessions';
  const mine = { state: 'held', holder: 'member', member: { id: 'm_me' }, since: NOW - 30 };
  const theirs = { ...mine, member: { id: 'other', name: 'Other member' } };
  const devices = [
    model('A', { name: 'Other', session: theirs }),
    model('B', { name: 'Agent', session: { holder: 'agent', state: 'held' } }),
    model('C', { name: 'At Mac', session: { holder: 'local', state: 'held' } }),
    model('D', { name: 'Hidden', hidden: true, session: theirs }),
    model('E', { name: 'Mine', session: mine }),
    model('F#/?', { name: 'Waiting', session: { ...mine, state: 'waiting', until: NOW + 61 } }),
    model('G', { name: 'Unavailable', session: { state: 'unknown' } }),
  ];
  const hosts = [mac('My Mac', { sessions: true, ends_sessions: true, devices }),
    mac('Old', { devices }), mac('Away', { connected: false, sessions: true, devices })];
  page.render(mixedFleet({ hosts, session_grace_seconds: 90 }));
  const fleet = view.workspace();
  assert.equal(fleet.view, 'sessions');
  assert.equal(fleet.sessions.grace, '90 s');
  const rows = Array.from(fleet.sessions.rows);
  assert.deepEqual(rows.map(row => row.name), ['Waiting', 'Mine', 'Other', 'Agent', 'At Mac']);
  assert.equal(rows[0].state(rows[0].expires! - 61000), 'Disconnected · 1:01 left');
  assert.equal(rows[0].state(rows[0].expires! - 1), 'Disconnected · 0:01 left');
  assert.equal(rows[0].state(rows[0].expires!), 'Expiry pending');
  assert.equal(rows[0].href, `#sessions/My%20Mac/F%23%2F%3F/${NOW - 30}`);
  assert.equal(rows[1].state(Date.now()), 'Connected');
  assert.ok(rows[1].started && rows[1].end && rows[1].resume);
  assert.equal(rows[2].holder, 'Other member');
  assert.equal(rows[3].href, null);
  assert.ok(rows.slice(2).every(row => !row.end && !row.resume));
  assert.ok(rows.every(row => !row.review));
  assert.equal(destinations(fleet).find(item => item.active)?.count, 5);
  page.location.hash = rows[0].href!;
  page.showView();
  assert.equal(view.workspace().sessions.selected, rows[0].href);
  page.render(mixedFleet({ hosts, member_id: 'new', role: 'admin', accounts: true }));
  assert.equal(view.workspace().sessions.rows.length, 6);
  assert.deepEqual(Array.from(view.workspace().sessions.rows.filter(row => row.review), row => row.name), ['Waiting', 'Agent']);
  assert.ok(view.workspace().sessions.rows.every(row => !row.end && !row.resume));
  await rows[0].resume?.();
  await rows[0].end?.({} as HTMLButtonElement);
  assert.deepEqual(page.posted, []);
  assert.deepEqual(page.asked, ['/api/fleet']);
  await view.workspace().refresh();
  assert.equal(view.latest().view, 'welcome');
  assert.ok(!('sessions' in view.latest()));
});

test('session builds link to the review, match command searches and resume without installing', async () => {
  const page = fleetPage(address => address.endsWith('/config.json') ? { status: 200, body: { hostId: 'studio', versions: { max: 13 } } }
    : address.endsWith('/pairing') ? { status: 200, body: { code: '123456' } } : { status: 401, body: {} });
  await settle();
  const went: string[] = [];
  page.location.assign = address => { went.push(address); };
  const view = dashboard(page);
  page.location.hash = '#sessions';
  const build = { id: 35, name: 'Notes', version_name: '2.3', build_number: '17', version_label: 'Staging', bundle_id: 'com.example.notes' };
  const session = { id: 'D49108EF-FEA6-4373-B131-ACC54B45E469', holder: 'member', member: { id: 'm_me' },
    state: 'waiting', since: NOW - 45, until: NOW + 60, build };
  const display = (fields = {}, accounts = true) => page.render(mixedFleet({ accounts, hosts: [mac('Studio', {
    sessions: true, devices: [model('A', { name: 'Phone', session: { ...session, ...fields } })],
  })] }));
  display();
  const row = view.workspace().sessions.rows[0];
  assert.equal(row.build?.label, 'Notes 2.3 (17) Staging #35');
  assert.equal(row.build?.href, '/?build=35#builds');
  for (const query of ['notes phone', 'com.example.notes', 'staging 17', '#35 2.3']) {
    assert.ok(commands(view.workspace(), query).some(item => item.key === row.href), query);
  }
  await row.resume?.();
  assert.deepEqual(went, [`/h/Studio/?device=A&build=35&session=${session.id}#pair=123456`]);
  assert.deepEqual(page.posted.map(call => call.address), ['/api/hosts/Studio/pairing']);
  for (const fields of [{ id: null }, { holder: 'agent' }, { build: { ...build, id: 0 } },
    { build: { ...build, id: '35&other=1' } }, { build: { ...build, name: ' ' } }, { build: null }]) {
    display(fields);
    assert.equal(view.workspace().sessions.rows[0].build, null);
    assert.ok(!commands(view.workspace(), 'notes').some(item => item.group === 'Sessions'));
  }
  display({}, false);
  assert.equal(view.workspace().sessions.rows[0].build, null);
});

test('disconnect grace reports mixed Mac versions without shortening existing waits', async () => {
  const page = fleetPage();
  await settle();
  const view = dashboard(page);
  const session = { state: 'waiting', holder: 'member', member: { id: 'm_me' }, since: NOW - 30, until: NOW + 120 };
  const current = mac('Studio', { sessions: true, disconnect_grace: true, devices: [model('A', { session })] });
  const legacy = mac('Legacy', { sessions: true, devices: [] });
  const policy = { session_grace_seconds: 10, default_grace_seconds: 300 };
  const before = Date.now();
  page.render(mixedFleet({ ...policy, hosts: [current, legacy] }));
  const panel = view.workspace().sessions;
  assert.equal(panel.grace, '10 s · Older Macs: 5 min');
  assert.ok(panel.rows[0].expires! >= before + 120000);
  page.render(mixedFleet({ ...policy, hosts: [current, { ...legacy, connected: false }] }));
  assert.equal(view.workspace().sessions.grace, '10 s');
  page.render(mixedFleet({ ...policy, session_grace_seconds: 300, hosts: [current, legacy] }));
  assert.equal(view.workspace().sessions.grace, '5 min');
});

test('share only exact session links without carrying credentials, invites or prior navigation', () => {
  const current = 'https://user:password@fleet.example:8443/account?invite=private&build=2#pair=secret';
  const href = '#sessions/My%20Mac/F%23%2F%3F/id-hold%2F%231';
  assert.equal(shareSessionURL(href, current), `https://fleet.example:8443/${href}`);
  for (const invalid of [null, '#sessions', '#sessions/a/b/123', '#sessions/a/b/id-', '#sessions/a/b/id-x?invite=private', '//other.example']) {
    assert.equal(shareSessionURL(invalid, current), null);
  }
});

test('active takeover checks pairing before transfer and opens only the replacement session', async () => {
  for (const variant of ['success', 'oldMac', 'noPage', 'viewer', 'legacy', 'mine', 'agent', 'waiting', 'pairDenied', 'conflict', 'missing', 'stale']) {
    const session = { id: 'original', state: variant === 'waiting' ? 'waiting' : 'held', holder: variant === 'agent' ? 'agent' : 'member',
      member: { id: variant === 'mine' ? 'm_me' : 'other', name: 'Other' }, since: NOW };
    const hosts = [mac('Studio', { sessions: true, transfers_sessions: variant !== 'legacy', devices: [model('A', { name: 'Phone', session })] })];
    const current = mixedFleet({ hosts, role: variant === 'viewer' ? 'viewer' : 'admin', accounts: true, page: variant !== 'noPage' });
    const page = fleetPage(address => {
      if (address.endsWith('/config.json')) return { status: 200, body: { hostId: 'studio', versions: { max: variant === 'oldMac' ? 12 : 13 } } };
      if (address.endsWith('/pairing')) return { status: variant === 'pairDenied' ? 403 : 200, body: { code: '123456' } };
      if (address.endsWith('/take-over')) return { status: variant === 'conflict' ? 409 : 200, body: variant === 'missing' ? {} : { session: 'replacement' } };
      return { status: 200, body: current };
    });
    await settle();
    const went: string[] = [];
    page.location.assign = address => went.push(address);
    const view = dashboard(page);
    page.location.hash = '#sessions';
    page.render(current);
    const transfer = view.workspace().sessions.rows[0].transfer;
    assert.equal(!!transfer, !['noPage', 'viewer', 'legacy', 'mine', 'agent', 'waiting'].includes(variant), variant);
    if (variant === 'stale') page.render({ ...current, role: 'viewer' });
    await transfer?.();
    const requests = page.posted.filter(call => call.address.endsWith('/take-over'));
    assert.deepEqual(requests, ['success', 'conflict', 'missing'].includes(variant)
      ? [{ address: '/api/hosts/Studio/take-over', body: { device: 'A', session: 'original' } }] : [], variant);
    assert.deepEqual(went, variant === 'success' ? ['/h/Studio/?device=A&session=replacement#pair=123456'] : [], variant);
  }
});

test('admin confirmation targets a single member hold even when its replacement starts in the same second', async () => {
  const session = { id: 'hold/#1', state: 'held', holder: 'member', member: { id: 'other', name: 'Other' }, since: NOW };
  const hosts = [mac('Studio', { sessions: true, ends_sessions: true, devices: [model('A', { name: 'Phone', session })] })];
  const current = mixedFleet({ hosts, role: 'admin', accounts: true });
  const page = fleetPage(address => address.endsWith('/end-session')
    ? { status: 200, body: { ended: true } } : { status: 200, body: current });
  await settle();
  const view = dashboard(page);
  page.location.hash = '#sessions';
  page.showView();
  page.render({ ...current, role: 'viewer' });
  assert.equal(view.workspace().sessions.rows[0].end, null);
  page.render(current);
  const first = view.workspace().sessions.rows[0];
  assert.equal(first.href, '#sessions/Studio/A/id-hold%2F%231');
  assert.equal(first.resume, null);
  assert.equal(first.review, null);
  await first.end?.({} as HTMLButtonElement);
  assert.deepEqual(page.posted, [{ address: '/api/hosts/Studio/end-session', body: { device: 'A', session: 'hold/#1' } }]);
  assert.equal(view.workspace().sessions.rows.length, 0);
  session.id = 'hold-2';
  page.render(current);
  assert.notEqual(view.workspace().sessions.rows[0].href, first.href);
  session.holder = 'agent';
  page.render(current);
  assert.equal(view.workspace().sessions.rows[0].end, null);
  session.holder = 'local';
  page.render(current);
  assert.equal(view.workspace().sessions.rows[0].end, null);
});

test('ending a session suppresses the old report but not a new hold on the same device', async () => {
  const current = mixedFleet();
  const page = fleetPage(address => address.endsWith('/end-session')
    ? { status: 200, body: { ended: true } } : { status: 200, body: current });
  await settle();
  const view = dashboard(page);
  page.location.hash = '#sessions';
  page.showView();
  const session = { state: 'held', holder: 'member', member: { id: 'm_me' }, since: NOW - 30 };
  current.hosts[0] = { ...current.hosts[0], ends_sessions: true, devices: [model('A', { name: 'Phone', session })] };
  page.render(current);
  const first = view.workspace().sessions.rows[0];
  await first.end?.({} as HTMLButtonElement);
  assert.equal(view.workspace().sessions.rows.length, 0);
  assert.deepEqual(page.posted, [{ address: '/api/hosts/Studio%20Mac/end-session', body: { device: 'A' } }]);
  session.since++;
  page.render(current);
  assert.notEqual(view.workspace().sessions.rows[0].href, first.href);
  page.render({ ...current, page: false });
  assert.equal(view.workspace().sessions.rows[0].resume, null);
});

test('reviewing an interrupted session opens the device for confirmation without ending or claiming it', async () => {
  const page = fleetPage(address => address.endsWith('/config.json') ? { status: 200, body: { hostId: 'host-a' } }
    : address.endsWith('/pairing') ? { status: 200, body: { code: '123456' } } : { status: 401, body: {} });
  await settle();
  const went: string[] = [];
  page.location.assign = (address: string) => { went.push(address); };
  page.location.hash = '#sessions';
  const view = dashboard(page);
  const session = { state: 'waiting', holder: 'member', member: { id: 'other' }, since: NOW - 30, until: NOW + 90 };
  const hosts = [mac('My Mac', { sessions: true, ends_sessions: true, devices: [model('A', { name: 'Phone', session })] })];
  page.render(mixedFleet({ role: 'admin', accounts: true, hosts }));
  await view.workspace().sessions.rows[0].review?.();
  assert.deepEqual(went, ['/h/My%20Mac/?device=A#pair=123456']);
  assert.deepEqual(page.posted.map(call => call.address), ['/api/hosts/My%20Mac/pairing']);
  page.render(mixedFleet({ role: 'viewer', accounts: true, hosts }));
  assert.equal(view.workspace().sessions.rows[0].review, null);
});

test('only an initial live exact session link owned by the visitor resumes, once and with the hold ID', async () => {
  const identity = 'D49108EF-FEA6-4373-B131-ACC54B45E469';
  const hash = `#sessions/Studio/A/id-${identity}`;
  for (const variant of ['held', 'waiting', 'expired', 'replaced', 'other', 'legacy', 'oldMac', 'noPage']) {
    const session = { id: variant === 'replaced' ? 'different' : identity, holder: 'member', since: NOW,
      state: variant === 'held' ? 'held' : 'waiting', until: variant === 'expired' ? NOW : NOW + 60,
      member: { id: variant === 'other' ? 'm_other' : 'm_me' } };
    const hosts = [mac('Studio', { sessions: true, devices: [model('A', { name: 'Phone', session })] })];
    const current = mixedFleet({ hosts, page: variant !== 'noPage', accounts: true, role: 'admin' });
    const page = fleetPage(address => ({ status: 200, body: address.endsWith('/config.json')
      ? { hostId: 'studio', versions: { max: variant === 'oldMac' ? 12 : 13 } }
      : address.endsWith('/pairing') ? { code: '123456' } : current }), '', variant === 'legacy' ? `#sessions/Studio/A/${NOW}` : hash);
    const went: string[] = [];
    page.location.replace = address => went.push(address);
    await settle();
    page.render(current);
    await settle();
    const resume = variant === 'held' || variant === 'waiting';
    assert.deepEqual(went, resume ? [`/h/Studio/?device=A&session=${identity}#pair=123456`] : [], variant);
    assert.equal(page.posted.length, resume ? 1 : 0, variant);
  }
});

test('legacy session links never open a device automatically or select a replacement hold', async () => {
  const page = fleetPage();
  await settle();
  page.location.hash = `#sessions/Studio%20Mac/A/${NOW}`;
  const session = { state: 'waiting', holder: 'member', member: { id: 'm_me' }, since: NOW, until: NOW };
  const fleet = mixedFleet({ hosts: [mac('Studio Mac', { sessions: true, devices: [model('A', { name: 'My device', session })] })] });
  page.render(fleet);
  assert.equal(page.element('sessions').hidden, false);
  assert.equal(page.element('macs').hidden, true);
  assert.ok(texts(page.element('session-list')).includes('My device'));
  assert.equal(buttons(page.element('session-list')).length, 0);
  session.since++;
  page.render(fleet);
  assert.ok(texts(page.element('session-list')).includes('Session no longer available.'));
  page.location.hash = '#sessions/%ZZ';
  page.showView();
  assert.ok(texts(page.element('session-list')).includes('Session no longer available.'));
  assert.deepEqual(page.posted, []);
});

test('waiting actions reject expired or replaced sessions on Devices and Builds', async () => {
  for (const hash of ['#macs', '#builds']) {
    const page = fleetPage();
    await settle();
    const view = dashboard(page);
    page.location.hash = hash;
    let clock = Date.now();
    page.context.Date = class extends Date { static now() { return clock; } };
    const report = (id: string, until: number) => mixedFleet({ accounts: true, role: 'qa', hosts: [
      mac('Studio', { sessions: true, ends_sessions: true, devices: [model('A', {
        name: 'Phone', session: { id, state: 'waiting', holder: 'member', member: { id: 'm_me' },
          since: NOW - 60, until, build: { id: 12, name: 'Notes' } },
      })] }),
    ] });
    page.render(report('first', NOW + 2));
    const [first] = view.workspace().waiting;
    assert.equal(first, view.workspace().sessions.rows[0]);
    assert.equal(first.build?.href, '/?build=12#builds');
    assert.equal(first.state(clock), 'Disconnected · 0:02 left');
    assert.ok(first.end && first.resume);
    page.render(report('replacement', NOW + 2));
    const [next] = view.workspace().waiting;
    assert.notEqual(first.key, next.key);
    await first.end({} as HTMLButtonElement);
    await first.resume();
    clock += 1000;
    const workspace = view.workspace();
    workspace.find({ ...workspace.finding, words: 'Phone' }, false);
    assert.equal(view.workspace().waiting[0].expires, next.expires);
    clock += 1000;
    assert.equal(next.state(clock), 'Expiry pending');
    await next.end?.({} as HTMLButtonElement);
    await next.resume?.();
    page.render(report('replacement', NOW));
    assert.equal(view.workspace().waiting[0].end, null);
    assert.equal(view.workspace().waiting[0].resume, null);
    assert.deepEqual(page.asked, ['/api/fleet']);
    assert.deepEqual(page.posted, []);
  }
});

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
    ['Lab iPhone', 'iPhone 17 · iOS 26.2 · Lab Mac · Disconnected · 2:00 left', 'Resume', 'End…'],
    ['Test iPhone', 'iPhone 17 Pro · iOS 26.0 · Studio Mac · Disconnected · 10:00 left', 'Resume'],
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
  page.context.confirm = (message: string) => {
    assert.match(message, /End your session on Lab iPhone/);
    return false;
  };
  end.listeners.get('click')!({});
  assert.equal(ended, false);
  assert.equal(end.disabled, false);
  page.context.confirm = () => true;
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
  page.context.confirm = () => true;
  buttons(page.waiting()[0])[1].listeners.get('click')!({});
  await settle();
  await settle();
  assert.equal(page.message(), 'Lab Mac says: You have no session on Lab iPhone.');
});

test('waiting sessions across the workspace offer only live exact resumes and keep the installed build', async () => {
  const page = fleetPage(address => address.endsWith('/config.json') ? { status: 200, body: { hostId: 'studio', versions: { max: 13 } } }
    : address.endsWith('/pairing') ? { status: 200, body: { code: '123456' } } : { status: 401, body: {} });
  await settle();
  const went: string[] = [];
  page.location.assign = address => { went.push(address); };
  const view = dashboard(page);
  const session = { id: 'hold1', state: 'waiting', member: { id: 'm_me' }, holder: 'member', since: NOW - 50,
    until: NOW + 120, build: { id: 8, name: 'News', bundle_id: 'dev.sample.news' } };
  const display = (extra = {}) => page.render(mixedFleet({ accounts: true, hosts: [mac('Studio', { sessions: true, devices: [
    model('A', { name: 'Phone', session }), model('B', { name: 'Soon', session: { ...session, id: 'hold2', until: NOW + 15 } }),
    model('C', { name: 'Legacy', session: { ...session, id: null, until: undefined } }),
    model('D', { name: 'Shared', session: { ...session, member: { id: 'm_other' } } }),
    model('E', { name: 'Expired', session: { ...session, id: 'expired', until: NOW } }),
    model('F', { name: 'Connected', session: { ...session, state: 'held' } }),
  ] })], ...extra }));
  page.location.hash = '#runs';
  display();
  const fleet = view.workspace();
  const rows = fleet.sessions.rows;
  const deadline = rows.find(row => row.name === 'Soon')!.expires!;
  assert.deepEqual(Array.from(waitingForYou(rows, deadline - 1), row => row.name), ['Soon', 'Phone', 'Legacy']);
  assert.deepEqual(Array.from(waitingForYou(rows, deadline), row => row.name), ['Phone', 'Legacy']);
  assert.deepEqual(commands(fleet, '').filter(item => item.group === 'Waiting for you').map(item => item.label),
    ['Resume Soon', 'Resume Phone']);
  assert.equal(commands(fleet, 'phone').some(item => item.group === 'Open device'), false);
  const resume = commands(fleet, 'resume studio phone dev.sample.news')[0];
  assert.equal(resume.label, 'Resume Phone');
  await Promise.all([resume.run(), resume.run()]);
  assert.deepEqual(went, ['/h/Studio/?device=A&build=8&session=hold1#pair=123456']);
  display({ member_id: 'm_other' });
  await resume.run();
  assert.equal(went.length, 1);
  display({ page: false });
  assert.equal(commands(view.workspace(), 'resume').length, 0);
});

test('opening the waiting list never pairs, even with a single exact session', async () => {
  const session = { id: 'hold', state: 'waiting', member: { id: 'm_me' }, holder: 'member', since: NOW - 5, until: NOW + 60 };
  const fleet = mixedFleet({ hosts: [mac('Studio', { sessions: true, devices: [model('A', { name: 'My Phone', session }),
    model('B', { name: 'Other Phone', session: { ...session, member: { id: 'other' } } })] })] });
  const page = fleetPage(() => ({ status: 200, body: fleet }), '', '#sessions/waiting');
  await settle();
  assert.deepEqual(page.asked, ['/api/fleet']);
  assert.equal(shareSessionURL('#sessions/waiting', 'https://example.test'), null);
  const view = dashboard(page);
  page.render(fleet);
  assert.equal(view.workspace().sessions.selected, '#sessions/waiting');
  assert.equal(page.posted.length, 0);
});

test('the sign-in link on a signed-out dashboard returns to the page that was asked for', async () => {
  const page = fleetPage(undefined, '', '#builds');
  for (let turn = 0; turn < 10; turn++) await new Promise(resolve => setTimeout(resolve, 0));
  const link = page.element('account-link');
  assert.equal(link.hidden, false);
  assert.equal((link as unknown as { href: string }).href, '/account?next=%2F%23builds');

  // Someone who only opened the hub asked for no page, and gets the hub's first one.
  const front = fleetPage();
  for (let turn = 0; turn < 10; turn++) await new Promise(resolve => setTimeout(resolve, 0));
  assert.equal((front.element('account-link') as unknown as { href: string }).href, '/account');
});

test('leaving the dashboard visits the company sign-out page only after the hub signs out', async () => {
  for (const status of [200, 403]) {
    const fleet = mixedFleet({ accounts: true });
    const page = fleetPage(address => address === '/api/account'
      ? { status: 200, body: { signOutUrl: 'https://login.example.com/logout' } }
      : address === '/api/leave' ? { status, body: {} } : { status: 200, body: fleet });
    await settle();
    const visits: string[] = [];
    page.location.replace = address => { visits.push(address); };
    await page.element('leave').listeners.get('click')!({});
    assert.deepEqual(page.posted, [{ address: '/api/leave', body: {} }]);
    assert.deepEqual(visits, status === 200 ? ['https://login.example.com/logout'] : []);
  }
});

test('closed reviews and missing files explain why a build cannot be downloaded', async () => {
  for (const [status, headers, reason] of [
    [null, new Headers({ 'tether-build-file': 'unavailable' }), 'Build file unavailable.'],
    ['Done', new Headers(), 'Reopen the review to download this build.'],
    [null, new Headers(), null],
  ] as const) {
    const page = fleetPage(address => {
      if (address === '/api/v1/builds/23') return { status: 200, headers, body: { ...sampleBuild, status_label: status } };
      if (address.startsWith('/api/v1/')) return { status: 200, body: [] };
      return { status: 401, body: {} };
    }, '?build=23');
    await settle();
    loadLibrary(page);
    page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'developer' }));
    await settle();
    const library = dashboard(page).workspace().library;
    assert.ok(library && 'review' in library);
    assert.equal(library.review.unavailable, reason);
    if (reason) assert.equal(library.review.test, null);
    assert.ok(!page.asked.includes('/api/v1/builds/23/file'));
  }
});

test('device builds show their actual target and minimum system without opening a simulator', async () => {
  for (const target of ['device', 'simulator']) {
    const page = fleetPage(address => {
      if (address === '/api/v1/builds/23') return { status: 200, body: { ...sampleBuild, target, minimum_os: '18.0' } };
      if (address.startsWith('/api/v1/')) return { status: 200, body: [] };
      return { status: 401, body: {} };
    }, '?build=23');
    await settle();
    loadLibrary(page);
    page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'developer' }));
    await settle();
    const library = dashboard(page).workspace().library;
    assert.ok(library && 'review' in library);
    assert.match(library.review.detail, /iOS 18.0 or later/);
    assert.match(library.review.detail, target === 'device' ? /Lab device only/ : /Simulator/);
    assert.equal(library.review.test === null, target === 'device');
    assert.equal(page.posted.length, 0);
  }
});

test('Watch shows switch intent once per step and ignores noncanonical names', async () => {
  const { socket, get } = await watchPage();
  socket.emit({ flow: 1, step: 1, action: 'turn_on', status: 'running' });
  socket.emit({ flow: 1, step: 1, action: 'turn_on', status: 'passed', point: [0.2, 0.3] });
  socket.emit({ flow: 1, step: 2, action: 'turn_off', status: 'failed' });
  socket.emit({ flow: 1, step: 3, action: 'turnOn', status: 'passed' });
  socket.emit({ flow: 1, step: 4, action: 'turn_on', status: 'passed', characters: 2 });
  socket.emit({ flow: 1, step: 5, action: 'turn_off', status: 'passed', point: [1.2, 0.3] });
  const labels = texts(get('watch-activity'));
  assert.equal(labels.filter(label => label === '1. Turn on').length, 1);
  assert.ok(labels.includes('2. Turn off'));
  assert.ok(!labels.some(label => /^[345]\. /.test(label)));
});

test('Watch identifies commands and network changes without exposing their inputs', async () => {
  const { socket, get } = await watchPage();
  socket.emit({ flow: 1, step: 1, action: 'run_in_guest', status: 'passed', arguments: ['private'] });
  socket.emit({ flow: 1, step: 2, action: 'network', status: 'running' });
  const labels = texts(get('watch-activity'));
  assert.ok(labels.includes('1. Run device command') && labels.includes('2. Change network'));
  assert.ok(!labels.join(' ').includes('private'));
});

test('run reviews show expected selectors and valid removal lines without changing the flow', async () => {
  const failure = {
    name: 'tap', status: 'failed', durationMs: 12,
    expectations: [
      { group: 'appear', entry: 1, line: 8, expected: { id: 'next', text: '<Continue>', role: 'Button', other: 'private' } },
      { group: 'gone', entry: 1, expected: { text: 'Back' } },
    ],
    removeLines: [[7, 9], [11, 11]],
  };
  const page = fleetPage(address => address === '/api/v1/runs/sample' ? { status: 200, body: {
    id: 'sample', status: 'failed', createdAt: NOW, flows: [{
      idx: 0, name: 'Checkout', status: 'failed', steps: [
        { ...failure, status: 'passed' }, { ...failure, removeLines: [[4, 1]] }, failure,
        { ...failure, expectations: failure.expectations.map(check => ({ ...check, before: true })) },
      ],
    }],
  } } : { status: 401, body: {} }, '?run=sample');
  await settle();
  loadLibrary(page);
  vm.runInContext(runsScript(), page.context);
  page.location.hash = '#runs';
  page.render(mixedFleet({ accounts: true, member_id: 'one', role: 'viewer' }));
  await settle();
  const notes = [
    'Line 8 · Expected id "next" · text "<Continue>" · role "Button" to appear',
    'Expected text "Back" to disappear',
    'To accept this change, review removing these flow lines: 7–9, 11.',
  ];
  const visible = texts(page.element('run-content'));
  for (const note of notes) assert.ok(visible.includes(note));
  const results = dashboard(page).workspace().runs;
  assert.ok(results && 'run' in results);
  const steps = results.run.flows[0].steps!;
  assert.deepEqual(Array.from(steps[0].checkNotes!), []);
  assert.deepEqual(Array.from(steps[1].checkNotes!), notes.slice(0, 2));
  assert.deepEqual(Array.from(steps[2].checkNotes!), notes);
  const skipped = [
    'Line 8 · Already visible before the touch · id "next" · text "<Continue>" · role "Button". No touch was sent.',
    'Already absent before the touch · text "Back". No touch was sent.',
  ];
  assert.deepEqual(Array.from(steps[3].checkNotes!), skipped);
  for (const note of skipped) assert.ok(visible.includes(note));
  assert.deepEqual(page.posted, []);
});

test('copying a comment link says whether the clipboard took it, and a page without one says it did not', async () => {
  const panel = readFileSync(new URL('../../Packages/TetherWebShared/FleetReview.tsx', import.meta.url), 'utf8');
  const source = /^  async function copyLink\(id: number\) \{\n[\s\S]*?\n  \}$/m.exec(panel)?.[0];
  assert.ok(source, 'the comment list no longer declares copyLink where this test reads it');
  const copy = async (navigator: object) => {
    const said: string[] = [];
    await (new Function('navigator', 'location', 'commentPath', 'buildId', 'setFeedback',
      `${stripTypeScriptTypes(source)}; return copyLink;`)(navigator, { origin: 'http://hub.example.com' },
      (build: number, comment: number) => `/builds/${build}/comments/${comment}`, 7,
      (feedback: { text: string }) => said.push(feedback.text)))(3);
    return said;
  };
  const copied: string[] = [];
  assert.deepEqual(await copy({ clipboard: { writeText: async (text: string) => { copied.push(text); } } }), ['Link copied']);
  assert.deepEqual(copied, ['http://hub.example.com/builds/7/comments/3']);
  // A browser gives a page on plain HTTP no clipboard at all.
  assert.deepEqual(await copy({}), ['Could not copy link']);
  assert.deepEqual(await copy({ clipboard: { writeText: async () => { throw new Error('denied'); } } }), ['Could not copy link']);
});

const pause = () => new Promise((resolve) => setTimeout(resolve, 0));

/** A fleet with one Mac, told apart by the Mac's name. */
const fleetNamed = (name: string) => ({
  member: 'Design team',
  hosts: [{ id: 'studio-mac', name, connected: true, devices: [] }],
});

/** A fleet page whose requests are answered one at a time, when the test says so. */
function heldPage() {
  const held: Array<(answer: Answer) => void> = [];
  const page = fleetPage(() => new Promise<Answer>((resolve) => held.push(resolve)));
  return { page, held };
}

test('a hidden fleet page asks for nothing on its timers, and once when it is shown again', async () => {
  const page = fleetPage(address => address.startsWith('/api/resources')
    ? { status: 200, body: resources() } : { status: 200, body: fleetNamed('Studio') }, '', '#resources');
  await pause();
  page.asked.length = 0;
  page.setHidden(true);
  page.elapse(600_000);
  await pause();
  assert.deepEqual(page.asked, []);
  page.setHidden(false);
  await pause();
  assert.deepEqual(page.asked, ['/api/fleet', '/api/resources?range=24h']);
  page.asked.length = 0;
  page.elapse(60_000);
  await pause();
  assert.equal(page.asked.filter((address) => address === '/api/fleet').length, 12);
  assert.equal(page.asked.filter((address) => address.startsWith('/api/resources')).length, 1);
});

test('a fleet page opened in a background tab still loads, and follows an invite link', async () => {
  const page = fleetPage(() => ({ status: 200, body: fleetNamed('Studio') }), '', '', true);
  await pause();
  assert.deepEqual(page.asked, ['/api/fleet']);
  assert.equal(page.memberName(), 'Joined as Design team');
});

test('an answer older than the one shown is dropped, whatever it says', async () => {
  for (const late of [
    { status: 200, body: fleetNamed('Old') },
    { status: 401, body: {} },
    { status: 500, body: { error: 'Old trouble.' } },
  ]) {
    const { page, held } = heldPage();
    await pause();
    page.elapse(5000);
    await pause();
    held[1]({ status: 200, body: fleetNamed('New') });
    await pause();
    held[0](late);
    await pause();
    assert.equal(texts(page.hosts()[0])[0], 'New');
    assert.equal(page.member().hidden, false);
    assert.equal(page.message(), '');
  }
});

test('answers slower than the timer are still shown, each in turn', async () => {
  const { page, held } = heldPage();
  await pause();
  for (const [index, name] of ['First', 'Second', 'Third'].entries()) {
    // The next request has started before this one is answered.
    page.elapse(5000);
    await pause();
    held[index]({ status: 200, body: fleetNamed(name) });
    await pause();
    assert.equal(texts(page.hosts()[0])[0], name);
  }
});

test('a session that ended while the page was hidden signs the person out on return', async () => {
  let status = 200;
  const page = fleetPage(() => status === 200
    ? { status, body: fleetNamed('Studio') } : { status, body: { error: 'Sign in again.' } });
  await pause();
  page.setHidden(true);
  status = 401;
  page.elapse(600_000);
  await pause();
  assert.equal(page.member().hidden, false);
  page.setHidden(false);
  await pause();
  assert.equal(page.member().hidden, true);
  assert.deepEqual(page.hosts(), []);
  assert.equal(page.message(), 'Sign in again.');
});
