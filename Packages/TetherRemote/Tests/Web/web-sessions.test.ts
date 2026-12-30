import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';
import { deliverScreenshot, toolbarClipboard } from '../../Web/src/lib/clipboard.ts';
import {
  SessionBook,
  ShownDevicesSender,
  deviceControlState,
  heldCover,
  heldReason,
  endedStays,
  mayPreview,
  mayShow,
  minutesLeft,
  sessionAccess,
  sessionBar,
  sessionEndedNotice,
  sessionLabel,
  shownDevices,
  streamStep,
  takeControlStreamStep,
  takeOverQuestion,
  tickInterval,
} from '../../Web/src/lib/sessions.ts';
import type { DeviceSessionMessage } from '../../Web/src/lib/sessions.ts';

const A = '00000000-0000-0000-0000-00000000A001';
const B = '00000000-0000-0000-0000-00000000A002';
const C = '00000000-0000-0000-0000-00000000A003';
const D = '00000000-0000-0000-0000-00000000A004';
const NOW = 1_800_000_000_000;
const time = (ms: number) => `${new Date(ms).getUTCHours()}:${String(new Date(ms).getUTCMinutes()).padStart(2, '0')}`;

function book(sessions: DeviceSessionMessage[], at = NOW) {
  const store = new SessionBook();
  store.apply(sessions, at, 14);
  return store;
}

const fromHost: DeviceSessionMessage[] = [
  { deviceId: A, holder: { kind: 'you' }, sinceMs: NOW - 12 * 60_000 },
  { deviceId: B, holder: { kind: 'person', name: 'Test team' }, sinceMs: NOW - 65 * 60_000 },
  { deviceId: C, takeoverId: 'person', holder: { kind: 'person', name: 'Other team' }, sinceMs: NOW - 3 * 60_000, waitingMsLeft: 4 * 60_000 - 1 },
  { deviceId: D, takeoverId: 'agent', holder: { kind: 'agent' }, sinceMs: NOW - 30_000 },
];

test('a host that never says who holds its devices keeps no sessions, and nothing is labelled', () => {
  const store = new SessionBook();
  const snapshot = store.getSnapshot();
  assert.equal(snapshot.kept, false);
  assert.equal(sessionLabel(snapshot, A, NOW), null);
  assert.equal(sessionAccess(store.session(A)), 'free');
  assert.equal(mayShow(store.session(A)), true);
  assert.equal(tickInterval(snapshot), null);
});

test('each state reads in words, not only colour', () => {
  const snapshot = book(fromHost).getSnapshot();
  assert.equal(snapshot.kept, true);
  assert.equal(sessionLabel(snapshot, A, NOW), 'Yours');
  assert.equal(sessionLabel(snapshot, B, NOW), 'In use by Test team');
  assert.equal(sessionLabel(snapshot, C, NOW), 'Waiting for Other team, 4 min left');
  assert.equal(sessionLabel(snapshot, D, NOW), 'An agent is driving it');
  assert.equal(sessionLabel(snapshot, 'free-one', NOW), 'Free');
  // An unavailable device nobody holds is not offered as free; one somebody holds still says who.
  assert.equal(sessionLabel(snapshot, 'free-one', NOW, false), null);
  assert.equal(sessionLabel(snapshot, B, NOW, false), 'In use by Test team');
  // The countdown runs on the page's clock from when the list arrived.
  assert.equal(sessionLabel(snapshot, C, NOW + 3 * 60_000 + 30_000), 'Waiting for Other team, under a minute left');
  const yoursAway = book([{ deviceId: A, holder: { kind: 'you' }, sinceMs: NOW, waitingMsLeft: 90_000 }]).getSnapshot();
  assert.equal(sessionLabel(yoursAway, A, NOW), 'Yours, kept for 2 min');
});

test('only someone else’s device is kept from the page; an agent’s may be watched', () => {
  const store = book(fromHost);
  assert.deepEqual([A, B, C, D, 'x'].map((id) => sessionAccess(store.session(id))), ['yours', 'blocked', 'blocked', 'watch', 'free']);
  assert.deepEqual([A, B, C, D, 'x'].map((id) => mayShow(store.session(id))), [true, false, false, true, true]);
});

test('a held device shows who has it and since when; a waiting one offers Take Over', () => {
  const store = book(fromHost);
  const held = heldCover('Test iPhone', store.session(B), NOW, time);
  assert.ok(held);
  assert.equal(held.title, 'In Use by Test team');
  assert.match(held.text, /^Test team has had Test iPhone since \d+:\d\d\./);
  assert.equal(held.takeOver, false);
  const waiting = heldCover('Test iPhone', store.session(C), NOW, time);
  assert.ok(waiting);
  assert.equal(waiting.title, 'Waiting for Other team');
  assert.match(waiting.text, /stays theirs for 4 min more, unless you take it over\. They will be told\./);
  assert.equal(waiting.takeOver, true);
  assert.equal(heldCover('Test iPhone', store.session(A), NOW), null);
  assert.equal(heldCover('Test iPhone', store.session(D), NOW), null);
  assert.equal(heldCover('Test iPhone', undefined, NOW), null);
});

test('the line above a device offers End Session on one’s own and Take Control on an agent’s', () => {
  const store = book(fromHost);
  const own = sessionBar('Test iPhone', store.session(A), time);
  assert.equal(own?.action?.kind, 'end');
  assert.equal(own?.action?.label, 'End Session');
  assert.match(own?.text ?? '', /^Test iPhone is yours since \d+:\d\d\./);
  const agent = sessionBar('Test iPhone', store.session(D), time);
  assert.equal(agent?.action?.kind, 'takeControl');
  assert.equal(agent?.text, 'An agent is driving Test iPhone. You can watch it; to use it yourself, take control.');
  assert.equal(sessionBar('Test iPhone', store.session(B), time), null);
  assert.equal(sessionBar('Test iPhone', undefined, time), null);
});

test('taking a device asks first, and only a waiting or agent-driven one can be taken', () => {
  const store = book(fromHost);
  const person = takeOverQuestion('Test iPhone', store.session(C)!, NOW);
  assert.deepEqual(person, {
    title: 'Take Over Test iPhone?',
    text: 'Other team is away, and it stays theirs for 4 min more. Other team will be told that you took it over, and when.',
    confirm: 'Take Over',
  });
  assert.equal(takeOverQuestion('Test iPhone', store.session(D)!, NOW)?.confirm, 'Take Control');
  assert.equal(takeOverQuestion('Test iPhone', store.session(B)!, NOW), null, 'a connected person keeps their device');
  assert.equal(takeOverQuestion('Test iPhone', store.session(A)!, NOW), null);
});

test('a session that ended while its person was away is told once, saying who and when', () => {
  const at = Date.UTC(2026, 11, 13, 10, 42);
  const base = { deviceId: A, deviceName: 'Test iPhone', atMs: at };
  assert.equal(
    sessionEndedNotice({ ...base, reason: { kind: 'takenOver', by: 'Test team' } }, time),
    'Test team took over Test iPhone at 10:42.',
  );
  assert.match(sessionEndedNotice({ ...base, reason: { kind: 'expired' } }, time), /ended at 10:42: you were away longer/);
  assert.match(sessionEndedNotice({ ...base, reason: { kind: 'revoked' } }, time), /pairing was removed/);
  assert.match(sessionEndedNotice({ ...base, reason: { kind: 'stopped' } }, time), /when Tether stopped/);
});

test('minutes left round up, so a session about to end never reads none', () => {
  assert.equal(minutesLeft(0), 'under a minute');
  assert.equal(minutesLeft(59_999), 'under a minute');
  assert.equal(minutesLeft(60_000), '1 min');
  assert.equal(minutesLeft(60_001), '2 min');
  assert.equal(minutesLeft(65 * 60_000), '1 h 5 min');
  assert.equal(minutesLeft(120 * 60_000), '2 h');
});

test('the page shows the selected device alone, every device of the canvas, and in the Grid only what is already its own or an agent’s', () => {
  const snapshot = book(fromHost).getSnapshot();
  const view = { selectedId: B, canvasIds: [C, A, A, 'free'], gridIds: [A, B, C, D, 'free'] };
  assert.deepEqual(shownDevices({ ...view, view: 'single' }, snapshot), [B]);
  assert.deepEqual(shownDevices({ ...view, view: 'single', selectedId: null }, snapshot), []);
  assert.deepEqual(shownDevices({ ...view, view: 'canvas' }, snapshot), [A, C, 'free'].sort());
  assert.deepEqual(shownDevices({ ...view, view: 'grid' }, snapshot), [A, D]);
});

test('a device whose stream ended is not shown to the host, whatever the view, until it is started again', () => {
  // The host hands a free device the page newly shows to the person, so naming an ended one would take it.
  const snapshot = book(fromHost).getSnapshot();
  const view = { selectedId: B, canvasIds: [C, A, 'free'], gridIds: [A, D] };
  const ended = new Map([[B, 'ended'], ['free', 'The hub ended it.']]);
  assert.deepEqual(shownDevices({ ...view, view: 'single' }, snapshot, ended), []);
  assert.deepEqual(shownDevices({ ...view, view: 'canvas' }, snapshot, ended), [A, C].sort());
  assert.deepEqual(shownDevices({ ...view, view: 'grid' }, snapshot, new Map([[A, 'ended']])), [D]);
  assert.deepEqual(shownDevices({ ...view, view: 'single' }, snapshot, new Map()), [B], 'started again: shown');
});

test('the page sends a fresh view once per change, never replaying a list from another connection', () => {
  const sent: string[][] = [];
  let version = 9;
  let connected = true;
  const sender = new ShownDevicesSender((message) => {
    if (!connected) return false;
    sent.push(message.deviceIds);
    return true;
  }, () => version);
  sender.set([A]);
  assert.deepEqual(sent, [], 'a host before version 10 cannot read it');
  version = 10;
  sender.established();
  assert.deepEqual(sent, [], 'wait for this connection to say what is visible');
  sender.set([A]);
  assert.deepEqual(sent, [[A]]);
  sender.set([A]);
  assert.deepEqual(sent, [[A]], 'the same devices again say nothing');
  sender.set([A, B]);
  assert.deepEqual(sent, [[A], [A, B]]);
  connected = false;
  sender.set([B]);
  assert.equal(sent.length, 2);
  // Reopening the page or its device link within the grace period shows the device again, which
  // resumes the session.
  connected = true;
  sender.established();
  assert.deepEqual(sent, [[A], [A, B]], 'neither the old list nor the disconnected update can take a device');
  sender.set([B]);
  assert.deepEqual(sent, [[A], [A, B], [B]]);
});

test('a passive declaration stays passive, including a version change and promotion of one visible device', () => {
  const sent: object[] = [];
  let version = 15;
  const sender = new ShownDevicesSender(message => { sent.push(message); return true; }, () => version);
  sender.set([A, D], [A, D]);
  sender.set([A, D], [A, D]);
  sender.set([A, D], [D]);
  version = 14;
  sender.established();
  sender.set([A, D], [D]);
  assert.deepEqual(sent, [
    { type: 'showDevices', deviceIds: [A, D], previewIds: [A, D] },
    { type: 'showDevices', deviceIds: [A, D], previewIds: [D] },
    { type: 'showDevices', deviceIds: [A] },
  ]);
});

test('a saved layout waits for fresh devices and holds, then omits a released agent and an ended picture', () => {
  const { page, link, report, emit } = control(15);
  const sent: object[] = [];
  Object.assign(link, { config: { fleetHub: true }, send(message: object) { sent.push(message); return true; } });
  const devices = [A, B, C, D].map(id => ({ id }));
  const show = () => page.show([A, B, C, D]);
  emit('devices', { devices });
  report(...fromHost);
  show();
  assert.deepEqual(sent, [{ type: 'showDevices', deviceIds: [A, C, D], previewIds: [A, C, D] }]);
  assert.equal(page.view(C), 'idle', 'only the waiting cover can be shown');
  page.open('free');
  emit('disconnected');
  emit('established');
  show();
  assert.equal(sent.length, 1);
  emit('devices', { devices });
  show();
  assert.deepEqual(sent.at(-1), { type: 'showDevices', deviceIds: [] });
  report(fromHost[0]);
  show();
  assert.deepEqual(sent.at(-1), { type: 'showDevices', deviceIds: [A], previewIds: [A] });
  assert.equal(page.view(D), 'idle');
  page.open(D);
  show();
  assert.deepEqual(sent.at(-1), { type: 'showDevices', deviceIds: [A, D], previewIds: [A] });
  report(fromHost[0], { ...fromHost[0], deviceId: D });
  assert.equal(page.view(D), 'preview');
  page.streamEnded(D, 'Ended');
  show();
  assert.deepEqual(sent.at(-1), { type: 'showDevices', deviceIds: [A], previewIds: [A] });
  report(fromHost[0]);
  assert.equal(page.view(D), 'idle');
  page.open(D);
  assert.equal(page.endedStreams.getSnapshot().has(D), false);
  emit('devices', { devices: [{ id: A }] });
  emit('devices', { devices });
  assert.equal(page.view(D), 'idle', 'returning device needs another choice');
});

test('an explicit legacy Add lasts through its own hold only', () => {
  const { page, link, report, emit } = control(14);
  const sent: object[] = [];
  Object.assign(link, { send(message: object) { sent.push(message); return true; } });
  emit('devices', { devices: [{ id: A }, { id: D }] });
  const show = () => page.show([A, D]);
  report(fromHost[3]);
  show();
  page.open(A);
  report(fromHost[0], fromHost[3]);
  show();
  report(...fromHost);
  show();
  assert.equal(page.view(A), 'open');
  assert.deepEqual(sent, [
    { type: 'showDevices', deviceIds: [] },
    { type: 'showDevices', deviceIds: [A] },
  ]);
  report(fromHost[3]);
  show();
  assert.equal(page.view(A), 'idle');
  assert.deepEqual(sent.at(-1), { type: 'showDevices', deviceIds: [] });
  report({ ...fromHost[0], sinceMs: NOW });
  assert.equal(page.view(A), 'idle');
  page.open(A);
  assert.equal(page.view(A), 'open');
  report({ ...fromHost[0], sinceMs: NOW + 1 });
  assert.equal(page.view(A), 'idle');
  page.open(A);
  page.leave(A);
  assert.equal(page.view(A), 'idle');
  page.open(A);
  page.streamEnded(A, 'Ended');
  assert.equal(page.view(A), 'idle');
});

test('a waiting cover is visible to the host without starting a picture or claiming the device', () => {
  const { page, link, report, emit } = control(15);
  const sent: object[] = [];
  Object.assign(link, { send(message: object) { sent.push(message); return true; } });
  emit('devices', { devices: [{ id: C }] });
  report(fromHost[2]);
  page.show([C]);
  assert.equal(page.view(C), 'idle');
  assert.deepEqual(sent, [{ type: 'showDevices', deviceIds: [C], previewIds: [C] }]);
  report();
  page.show([C]);
  assert.equal(page.view(C), 'idle');
  assert.deepEqual(sent.at(-1), { type: 'showDevices', deviceIds: [] });
});

test('the book changes only when the sessions do, and redraws minutes only while something waits', () => {
  const store = book(fromHost);
  let changes = 0;
  store.subscribe(() => { changes += 1; });
  store.apply(fromHost, NOW + 200, 14);
  assert.equal(changes, 0, 'the same list a moment later is the same');
  store.apply(fromHost.slice(0, 2), NOW + 300, 14);
  assert.equal(changes, 1);
  assert.equal(tickInterval(store.getSnapshot()), null);
  assert.equal(tickInterval(book(fromHost).getSnapshot()), 15_000);
  store.clear();
  assert.equal(store.getSnapshot().kept, false);
});

test('the reason controls that act are off names who has the device, and is none for one\'s own', () => {
  assert.equal(heldReason('Test iPhone', undefined), null);
  assert.equal(heldReason('Test iPhone', { holder: { kind: 'you' }, sinceMs: NOW }), null);
  assert.equal(
    heldReason('Test iPhone', { holder: { kind: 'agent' }, sinceMs: NOW, takeoverId: 'agent' }),
    'An agent is driving Test iPhone. Take control to use it.',
  );
  assert.equal(
    heldReason('Test iPhone', { holder: { kind: 'person', name: 'Ana' }, sinceMs: NOW }),
    'Ana is using Test iPhone.',
  );
  assert.equal(
    heldReason('Test iPhone', { holder: { kind: 'person', name: 'Ana' }, sinceMs: NOW, waitingUntilMs: NOW + 60_000 }),
    'Test iPhone is kept for Ana, who is away.',
  );
});

function control(protocolVersion = 14) {
  const listeners = new Map<string, (event: unknown) => void>();
  const requests: object[] = [];
  const page = new PageSessions();
  const link = {
    isConnected: true, protocolVersion,
    on(type: string, handler: (event: unknown) => void) {
      listeners.set(type, handler);
      return () => { listeners.delete(type); };
    },
    send() { return true; },
    async request(build: (requestId: number) => object) {
      requests.push(build(requests.length + 1));
      return { type: 'done' as const };
    },
  };
  const detach = page.attach(link, assert.fail);
  const emit = (type: string, event: unknown = {}) => listeners.get(type)?.(event);
  const report = (...sessions: DeviceSessionMessage[]) => emit('deviceSessions', { sessions });
  const ask = (id: string) => {
    page.askTakeOver({ id, name: 'Phone' }, page.book.session(id));
    return page.question.getSnapshot();
  };
  emit('established');
  return { page, link, requests, detach, emit, report, ask };
}

test('an end notice stops input before the new roster, but leaves a newer grant alone', t => {
  const { page, emit, report, detach } = control(15);
  t.after(detach);
  emit('devices', { devices: [{ id: A, name: 'Phone' }, { id: B, name: 'Phone' }] });
  const first = { deviceId: A, holder: { kind: 'you' as const }, sinceMs: NOW };
  const other = { ...first, deviceId: B };
  report(first, other);
  const key = page.controlKey(A);
  const sibling = page.controlKey(B);
  assert.ok(key && sibling);
  report({ ...other }, { ...first });
  assert.equal(page.controlKey(A), key);
  const ended = { deviceId: A, deviceName: 'Phone', reason: { kind: 'revoked' }, atMs: NOW };
  emit('sessionEnded', { ...ended, atMs: NOW - 1 });
  assert.equal(page.controlKey(A), key);
  emit('sessionEnded', ended);
  assert.equal(page.maySendInput(A, false), false);
  assert.equal(page.maySendInput(A, true), false);
  assert.equal(page.controlKey(A), null);
  assert.equal(page.controlKey(B), sibling);
  report(first, other);
  assert.ok(page.controlKey(A));
  assert.notEqual(page.controlKey(A), key);
});

test('screenshots follow the view grant, including standalone and an agent watched without control', t => {
  const { page, emit, report, detach } = control(15);
  t.after(detach);
  emit('devices', { devices: [{ id: A, name: 'Phone' }] });
  const standalone = page.screenshotKey(A);
  assert.ok(standalone);
  assert.equal(page.controlKey(A), standalone);
  report();
  assert.equal(page.screenshotKey(A), null, 'do not acquire a free device');
  const person = { deviceId: A, holder: { kind: 'person' as const, name: 'Ana' }, sinceMs: NOW };
  report(person);
  assert.equal(page.screenshotKey(A), null);
  const owner = { ...person, holder: { kind: 'you' as const } };
  report(owner, person);
  assert.equal(page.screenshotKey(A), null);
  assert.equal(page.controlKey(A), null);
  report({ ...owner, waitingMsLeft: 500 });
  assert.equal(page.screenshotKey(A), null);
  report(owner);
  const mine = page.screenshotKey(A);
  assert.ok(mine && mine !== standalone);
  assert.equal(page.controlKey(A), mine);
  page.streamEnded(A, 'Live video disabled');
  assert.equal(page.screenshotKey(A), mine);
  page.streamEnded(A, null);
  const agent = { ...person, holder: { kind: 'agent' as const }, takeoverId: 'offer-a' };
  report(agent);
  const watching = page.screenshotKey(A);
  assert.ok(watching && watching !== mine);
  assert.equal(page.controlKey(A), null);
  report({ ...agent }, { ...owner, deviceId: B });
  assert.equal(page.screenshotKey(A), watching);
  report({ ...agent, takeoverId: 'offer-b' });
  assert.notEqual(page.screenshotKey(A), watching);
  emit('disconnected');
  assert.equal(page.screenshotKey(A), null);
});

test('Copy Screen dispatch and delivery stay with the original selection and view', async t => {
  const { page, emit, report, detach } = control(15);
  t.after(detach);
  emit('devices', { devices: [{ id: A, name: 'Phone' }, { id: B, name: 'Other' }] });
  const owner = { deviceId: A, holder: { kind: 'you' as const }, sinceMs: NOW };
  const agent = { ...owner, holder: { kind: 'agent' as const }, takeoverId: 'offer' };
  const answer = { type: 'screenshot' as const, png: new Uint8Array([1, 2]), orientation: 'portrait' as const };
  for (const change of ['same', 'watch', 'selection', 'notice', 'replacement', 'takeover', 'disconnect']) {
    let selected = A;
    report(change === 'watch' || change === 'takeover' ? agent : owner);
    const grant = page.screenshotKey(A);
    assert.ok(grant);
    const writes: Blob[] = [];
    let requests = 0;
    const copy = () => deliverScreenshot(
      () => selected === A && page.screenshotKey(A) === grant,
      async () => { requests++; return answer; },
      async blob => { writes.push(blob); },
    );
    const pending = copy();
    if (change === 'same') report({ ...owner });
    if (change === 'selection') selected = B;
    if (change === 'notice') emit('sessionEnded', { deviceId: A, atMs: NOW, reason: { kind: 'expired' } });
    if (change === 'replacement') { report(); report(owner); }
    if (change === 'takeover') report(owner);
    if (change === 'disconnect') emit('disconnected');
    await pending;
    if (change === 'same' || change === 'watch') {
      assert.equal(writes.length, 1);
      assert.equal(writes[0].type, 'image/png');
      assert.deepEqual(new Uint8Array(await writes[0].arrayBuffer()), answer.png);
    } else {
      await copy();
      assert.equal(writes.length, 0, change);
    }
    assert.equal(requests, 1, change);
  }
});

test('Send and Get Clipboard keep the original hold through browser permission, tool replies and fallback sheets', async t => {
  const { page, emit, report, detach } = control(15);
  t.after(detach);
  emit('devices', { devices: [{ id: A, name: 'Phone' }] });
  const grant = () => report({ deviceId: A, holder: { kind: 'you' }, sinceMs: NOW });
  const end = () => emit('sessionEnded', { deviceId: A, atMs: NOW, reason: { kind: 'expired' } });
  const calls: object[] = [], sheets: object[] = [];
  const notices: string[] = [], writes: string[] = [];
  let allowed = true;
  const actions = () => {
    const key = page.controlKey(A);
    assert.ok(key);
    return toolbarClipboard({
      name: 'Phone',
      current: () => page.controlKey(A) === key,
      call: async (tool, args) => {
        calls.push({ tool, args });
        return { type: 'tool', text: '{"text":"from device"}', isError: false, images: [], truncated: false };
      },
      clipboard: () => allowed ? {
        readText: async () => 'from browser',
        writeText: async text => { writes.push(text); },
      } : null,
      show: sheet => sheets.push(sheet),
      say: text => notices.push(text),
    });
  };
  grant();
  const first = actions();
  await first.send();
  await first.get();
  assert.deepEqual(calls, [
    { tool: 'paste_text', args: { text: 'from browser', insert: false } },
    { tool: 'get_pasteboard', args: undefined },
  ]);
  assert.deepEqual(writes, ['from device']);
  assert.equal(notices.length, 2);
  allowed = false;
  await first.send();
  await first.get();
  assert.deepEqual(sheets, [{ mode: 'send' }, { mode: 'get', text: 'from device' }]);
  await first.sendText('manually entered');
  assert.deepEqual(calls.at(-1), { tool: 'paste_text', args: { text: 'manually entered', insert: false } });
  allowed = true;
  assert.equal(await first.copy('from sheet'), true);
  const updates: (string | null)[] = [];
  t.after(page.subscribeControls(() => updates.push(page.controlKey(A))));
  for (const permission of [false, true]) {
    allowed = permission;
    const before = actions();
    const count = calls.length;
    const send = before.send();
    const get = before.get();
    end(); // Both answers are in flight, and the old roster still says 'you'.
    assert.equal(updates.at(-1), null);
    if (permission) grant(); // Same timestamp, different hold before either answer.
    await Promise.all([send, get]);
    await before.sendText('previous sheet');
    assert.equal(await before.copy('previous sheet'), false);
    assert.deepEqual(calls.slice(count), [{ tool: 'get_pasteboard', args: undefined }]);
    assert.deepEqual(writes, ['from device', 'from sheet']);
    assert.equal(sheets.length, 2);
    assert.equal(notices.length, 3);
    if (!permission) grant();
    assert.ok(updates.at(-1));
  }
  await actions().send();
  assert.equal(notices.length, 4, 'only a new request can use the replacement hold');
});

test('Take Control requests a fresh picture only after the host confirms the new holder', async () => {
  const { page, report, ask } = control();
  const starts: string[] = [];
  report(fromHost[3]);
  const question = ask(D);
  assert.ok(question);
  const taken = page.takeOver(question, id => starts.push(id));
  page.streamEnded(D, 'The spectator stream ended.');
  report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
  assert.deepEqual(starts, [], 'the holder update alone does not start a stream');
  await taken;
  assert.deepEqual(starts, [D]);
  await page.takeOver(question, id => starts.push(id));
  assert.deepEqual(starts, [D], 'a second submit cannot restart the picture');
});

function deferredControl(protocolVersion = 14) {
  const listeners = new Map<string, (event: unknown) => void>();
  const requests: Array<{ message: object; resolve: (value: unknown) => void; reject: (error: unknown) => void }> = [];
  const toasts: string[] = [];
  const sent: object[] = [];
  const page = new PageSessions();
  const link = {
    isConnected: true,
    protocolVersion,
    on(type: string, handler: (event: unknown) => void) {
      listeners.set(type, handler);
      return () => { listeners.delete(type); };
    },
    send(message: object) {
      sent.push(message);
      return true;
    },
    request(build: (requestId: number) => object) {
      const message = build(requests.length + 1);
      return new Promise((resolve, reject) => {
        requests.push({ message, resolve, reject });
      });
    },
  };
  const detach = page.attach(link, message => toasts.push(message));
  const emit = (type: string, event: unknown = {}) => listeners.get(type)?.(event);
  const report = (...sessions: DeviceSessionMessage[]) => emit('deviceSessions', { sessions });
  const ask = (id: string) => {
    page.askTakeOver({ id, name: 'Phone' }, page.book.session(id));
    return page.question.getSnapshot();
  };
  emit('established');
  return { page, link, requests, toasts, sent, detach, emit, report, ask };
}

test('returning to my waiting device keeps only the same active legacy hold', () => {
  const { page, emit, report, sent } = deferredControl(14);
  emit('devices', { devices: [{ id: A }] });
  const mine: DeviceSessionMessage = { deviceId: A, holder: { kind: 'you' }, sinceMs: NOW };
  const waiting = { ...mine, waitingMsLeft: 30_000 };
  report(waiting);
  page.open(A);
  page.show([A]);
  report(mine);
  page.show([A]);
  assert.equal(page.view(A), 'open');
  assert.deepEqual(sent, [{ type: 'showDevices', deviceIds: [A] }]);
  report(waiting);
  assert.equal(page.view(A), 'idle', 'a new waiting period needs another choice');
  page.open(A);
  report({ ...mine, sinceMs: NOW + 1 });
  assert.equal(page.view(A), 'idle', 'a different hold cannot inherit the choice');
  page.open(A);
  report();
  assert.equal(page.view(A), 'idle');
});

test('confirmed Take Control from a continuously visible saved Single cover opens its v14 picture', async () => {
  for (const left of [false, true]) {
    const { page, emit, report, requests, ask, sent } = deferredControl(14);
    emit('devices', { devices: [{ id: D }] });
    report(fromHost[3]);
    page.show([D], D);
    assert.equal(page.view(D), 'idle');
    const question = ask(D);
    assert.ok(question);
    const pending = page.takeOver(question);
    if (left) {
      page.show([]);
      page.show([D], D);
    }
    report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
    page.show([D], D);
    assert.equal(page.view(D), 'idle');
    assert.deepEqual(sent, [{ type: 'showDevices', deviceIds: [] }]);
    requests[0].resolve({ type: 'done' });
    await pending;
    assert.equal(page.view(D), left ? 'idle' : 'open');
  }
});

for (const version of [14, 15]) {
  for (const offer of [fromHost[2], fromHost[3]]) {
    test(`a new ${offer.holder.kind} offer in Single after End on v${version} needs one visible transfer`, async () => {
      for (const outcome of ['success', 'refused', 'left', 'replaced']) {
        const { page, requests, report, ask, emit, sent } = deferredControl(version);
        const id = offer.deviceId;
        emit('devices', { devices: [{ id, name: 'Phone' }] });
        const mine: DeviceSessionMessage = { deviceId: id, holder: { kind: 'you' }, sinceMs: NOW - 100 };
        report(mine);
        page.open(id);
        const show = () => page.show(shownDevices({
          view: 'single', selectedId: id, gridIds: [], canvasIds: [],
        }, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()), id);
        show();
        const ending = page.endSession(id);
        page.streamEnded(id, 'You ended your session.');
        report();
        requests[0].resolve({ type: 'done' });
        await ending;
        show();
        report(offer);
        show();
        assert.deepEqual((sent.at(-1) as { deviceIds: string[] }).deviceIds, []);
        const question = ask(id);
        assert.ok(question);
        const restarted: string[] = [];
        const transfer = page.takeOver(question, target => {
          restarted.push(target);
          page.streamEnded(target, null);
        });
        show();
        if (outcome === 'left') {
          page.leave(id);
          page.show([]);
          show();
        }
        report({ ...mine, sinceMs: NOW + 1 });
        show();
        assert.deepEqual(restarted, []);
        if (outcome === 'replaced') report({ ...mine, sinceMs: NOW + 2 });
        requests[1].resolve(outcome === 'refused' ? { type: 'failed', message: 'Refused' } : { type: 'done' });
        await transfer;
        show();
        assert.deepEqual(restarted, outcome === 'success' ? [id] : [], outcome);
        assert.equal(page.endedStreams.getSnapshot().has(id), outcome !== 'success', outcome);
        if (outcome === 'success') {
          assert.equal(page.view(id), version === 14 ? 'open' : 'preview');
          assert.deepEqual((sent.at(-1) as { deviceIds: string[] }).deviceIds, [id]);
        }
      }
    });
  }
}

test('a legacy waiting cover opens only its confirmed hold while still visible', async () => {
  for (const result of ['success', 'refusal', 'replacement', 'left', 'never shown', 'reconnect', 'no report']) {
    const { page, requests, report, ask, emit, sent } = deferredControl(14);
    const list = () => emit('devices', { devices: [{ id: C }] });
    list();
    report(fromHost[2]);
    page.open(C);
    const ids = result === 'never shown' ? [] : [C];
    page.show(ids);
    const empty = { type: 'showDevices', deviceIds: [] };
    assert.deepEqual(sent, [empty], 'a waiting cover must not claim a device');
    const question = ask(C);
    assert.ok(question);
    const pending = page.takeOver(question, () => assert.fail('no spectator stream to restart'));
    if (result === 'left') {
      page.leave(C);
      page.show([]);
    }
    if (result === 'reconnect') {
      emit('disconnected');
      emit('established');
      list();
    }
    const mine: DeviceSessionMessage = { deviceId: C, holder: { kind: 'you' }, sinceMs: NOW };
    if (result !== 'no report') report(mine);
    page.show([C]);
    assert.deepEqual(sent.at(-1), empty);
    assert.equal(page.view(C), 'idle', 'wait for the final host reply');
    if (result === 'replacement') report({ ...mine, sinceMs: NOW + 1 });
    requests[0].resolve(result === 'refusal' ? { type: 'failed', message: 'Refused.' } : { type: 'done' });
    await pending;
    if (result === 'no report') report(mine);
    page.show([C]);
    assert.equal(page.view(C), result === 'success' ? 'open' : 'idle', result);
    assert.deepEqual(sent.at(-1), result === 'success' ? { type: 'showDevices', deviceIds: [C] } : empty);
    assert.equal(requests.length, 1);
    report();
    assert.equal(page.view(C), 'idle', 'a later release does not invite a new claim');
  }
});

test('an explicitly shown legacy tile stays declared through the exact transfer only', async () => {
  for (const result of ['success', 'refusal', 'replacement', 'leave', 'never shown']) {
    const { page, requests, report, ask, emit, sent } = deferredControl(14);
    const show = (ids = [D]) => page.show(ids);
    emit('devices', { devices: [{ id: D }] });
    report(fromHost[3]);
    const shown = { type: 'showDevices', deviceIds: [D] };
    const empty = { type: 'showDevices', deviceIds: [] };
    const initial = result === 'never shown' ? empty : shown;
    if (result !== 'never shown') page.open(D);
    show();
    assert.deepEqual(sent, [initial]);
    const question = ask(D);
    assert.ok(question);
    const starts: string[] = [];
    const pending = page.takeOver(question, id => starts.push(id));
    page.streamEnded(D, 'The spectator stream ended.');
    show();
    const claimed: DeviceSessionMessage = { deviceId: D, holder: { kind: 'you' }, sinceMs: NOW };
    report(claimed);
    show();
    assert.deepEqual(sent, [initial], 'changing holder before confirmation must not change the view');
    if (result === 'replacement') report({ ...claimed, sinceMs: NOW + 1 });
    if (result === 'leave') {
      page.leave(D);
      show([]);
      show();
      assert.deepEqual(sent.at(-1), empty, 'a tile that left must not be opened again');
    }
    requests[0].resolve(result === 'refusal' ? { type: 'failed', message: 'Refused.' } : { type: 'done' });
    await pending;
    show();
    if (result === 'success') {
      assert.deepEqual(starts, [D]);
    } else if (result === 'replacement' || result === 'refusal') {
      assert.deepEqual(starts, []);
      assert.deepEqual(sent.at(-1), empty);
    } else {
      assert.deepEqual(sent.at(-1), empty);
    }
    assert.equal(requests.length, 1);
  }
});

test('cancelling Take Control sends nothing and keeps the cancelled prompt inert even after reopening', async () => {
  const { page, requests, toasts, report, ask } = deferredControl();
  const starts: string[] = [];
  report(fromHost[3]);
  const cancelled = ask(D);
  assert.ok(cancelled);
  page.question.set(null);
  await page.takeOver(cancelled, id => starts.push(id));
  assert.deepEqual(requests, []);
  assert.deepEqual(starts, []);
  assert.deepEqual(toasts, []);

  const reopened = ask(D);
  assert.ok(reopened);
  assert.notEqual(reopened, cancelled);
  await page.takeOver(cancelled, id => starts.push(id));
  assert.equal(page.question.getSnapshot(), reopened);
  assert.deepEqual(requests, []);
  assert.deepEqual(starts, []);
});

test('refused, rejected, or non-done Take Control replies never restart the picture and detached rejections stay silent', async () => {
  const { page, requests, toasts, report, ask } = deferredControl();
  const starts: string[] = [];
  report(fromHost[3]);

  const first = ask(D);
  assert.ok(first);
  const failed = page.takeOver(first, id => starts.push(id));
  requests[0].resolve({ type: 'failed', code: 'busy', message: 'The session changed.' });
  await failed;
  assert.deepEqual(starts, []);
  assert.deepEqual(toasts, ['The session changed.']);

  const second = ask(D);
  assert.ok(second);
  const rejected = page.takeOver(second, id => starts.push(id));
  requests[1].reject(new Error('Connection lost.'));
  await rejected;
  assert.deepEqual(starts, []);
  assert.deepEqual(toasts, ['The session changed.', 'Connection lost.']);

  const third = ask(D);
  assert.ok(third);
  const unexpected = page.takeOver(third, id => starts.push(id));
  report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
  requests[2].resolve({ type: 'tool', text: 'unexpected' });
  await unexpected;
  assert.deepEqual(starts, [], 'only an explicit done reply may restart the picture');

  const detached = deferredControl();
  detached.report(fromHost[3]);
  const fourth = detached.ask(D);
  assert.ok(fourth);
  const pending = detached.page.takeOver(fourth, id => starts.push(id));
  detached.detach();
  detached.requests[0].reject(new Error('Late failure after detach'));
  await pending;
  assert.deepEqual(detached.toasts, []);
  assert.deepEqual(starts, []);
});

test('repeated Take Control or Take Over confirmation while in flight sends only one request and restarts once', async () => {
  for (const row of [fromHost[2], fromHost[3]]) {
    const { page, requests, report, ask } = deferredControl();
    const starts: string[] = [];
    report(row);
    const first = ask(row.deviceId);
    assert.ok(first);
    const pending = page.takeOver(first, id => starts.push(id));
    assert.equal(requests.length, 1);
    assert.equal(ask(row.deviceId), null, 'cannot reopen confirmation while takeover is already in flight');
    report({ deviceId: row.deviceId, holder: { kind: 'you' }, sinceMs: NOW });
    requests[0].resolve({ type: 'done' });
    await pending;
    assert.equal(requests.length, 1);
    assert.deepEqual(starts, row.holder.kind === 'agent' ? [row.deviceId] : []);
  }
});

test('late Take Control completion after any intermediate holder or device change never restarts a newer session', async () => {
  const mine = { deviceId: D, holder: { kind: 'you' as const }, sinceMs: NOW };
  const newerMine = { deviceId: D, holder: { kind: 'you' as const }, sinceMs: NOW + 5_000 };
  const cases = [
    'other-then-you',
    'free-then-you',
    'replacement-agent-then-you',
    'you-waiting-then-you',
    'you-replaced-by-newer-you',
    'removed-then-relisted',
    'sessionEnded-then-you',
    'endSession-then-you',
  ] as const;
  for (const scenario of cases) {
    const { page, requests, emit, report, ask } = deferredControl();
    const starts: string[] = [];
    emit('devices', { devices: [{ id: D, name: 'Phone' }] });
    report(fromHost[3]);
    const question = ask(D);
    assert.ok(question);
    const pending = page.takeOver(question, id => starts.push(id));
    switch (scenario) {
      case 'other-then-you':
        report({ ...fromHost[1], deviceId: D });
        report(mine);
        break;
      case 'free-then-you':
        report();
        report(mine);
        break;
      case 'replacement-agent-then-you':
        report({ ...fromHost[3], takeoverId: 'agent-2' });
        report(mine);
        break;
      case 'you-waiting-then-you':
        report(mine);
        report({ ...mine, waitingMsLeft: 30_000 });
        report(mine);
        break;
      case 'you-replaced-by-newer-you':
        report(mine);
        report(newerMine);
        break;
      case 'removed-then-relisted':
        emit('devices', { devices: [] });
        emit('devices', { devices: [{ id: D, name: 'Phone' }] });
        report(mine);
        break;
      case 'sessionEnded-then-you':
        report(mine);
        emit('sessionEnded', { deviceId: D, deviceName: 'Phone', reason: { kind: 'expired' }, atMs: NOW + 1_000 });
        report(newerMine);
        break;
      case 'endSession-then-you': {
        report(mine);
        const ended = page.endSession(D);
        requests[1].resolve({ type: 'done' });
        await ended;
        report(newerMine);
        break;
      }
    }
    requests[0].resolve({ type: 'done' });
    await pending;
    assert.deepEqual(starts, [], scenario);
  }
});

test('a superseded Take Control finishing late after a newer Take Control never restarts twice', async () => {
  const { page, requests, report, ask } = deferredControl();
  const starts: string[] = [];
  report(fromHost[3]);
  const first = ask(D);
  assert.ok(first);
  const firstPending = page.takeOver(first, id => starts.push(id));

  // A new agent hold replaces the first while the first request is still on the wire.
  report({ ...fromHost[3], takeoverId: 'agent-2', sinceMs: NOW + 1_000 });
  const second = ask(D);
  assert.ok(second, 'a replacement agent hold can be taken over once the first attempt is outdated');
  const secondPending = page.takeOver(second, id => starts.push(id));
  report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW + 2_000 });
  requests[1].resolve({ type: 'done' });
  await secondPending;
  assert.deepEqual(starts, [D]);

  requests[0].resolve({ type: 'done' });
  await firstPending;
  assert.deepEqual(starts, [D], 'the late first completion must not restart the stream again');
});

test('a spectator stream ending during Take Control does not drop the device from shownDevices until takeover finishes', async () => {
  const { page, requests, report, ask } = deferredControl();
  const starts: string[] = [];
  const shownHistory: string[][] = [];
  const view = { view: 'single' as const, selectedId: D, canvasIds: [], gridIds: [D] };
  const recordShown = () => shownHistory.push(
    shownDevices(view, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()),
  );
  page.endedStreams.subscribe(recordShown);
  page.takingOver.subscribe(recordShown);

  report(fromHost[3]);
  const question = ask(D);
  assert.ok(question);
  const pending = page.takeOver(question, id => {
    starts.push(id);
    assert.equal(page.isTakingOver(id), false, 'syncMirror sees takeover finished before restarting');
    page.streamEnded(id, null);
  });
  assert.equal(page.takingOver.getSnapshot().has(D), true);
  page.streamEnded(D, 'You no longer have access to Phone.');
  assert.deepEqual(
    shownDevices(view, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()),
    [D],
    'the device stays shown while Take Control is in flight so the host does not mark it waiting',
  );
  // Switching to another device while Take Control is in flight still stops showing D.
  assert.deepEqual(
    shownDevices({ ...view, selectedId: A }, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()),
    [A],
  );
  report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
  requests[0].resolve({ type: 'done' });
  await pending;
  assert.deepEqual(starts, [D]);
  assert.equal(page.takingOver.getSnapshot().has(D), false);
  assert.ok(shownHistory.every(ids => ids.length === 1 && ids[0] === D), 'D never flickers out of shownDevices');

  // If Take Control is refused after a stream ended, D drops from shownDevices once the refusal settles.
  const refused = deferredControl();
  refused.report(fromHost[3]);
  const second = refused.ask(D);
  assert.ok(second);
  const refusedPending = refused.page.takeOver(second, id => starts.push(id));
  refused.page.streamEnded(D, 'The stream ended.');
  assert.deepEqual(
    shownDevices(view, refused.page.book.getSnapshot(), refused.page.endedStreams.getSnapshot(), refused.page.takingOver.getSnapshot()),
    [D],
  );
  refused.requests[0].resolve({ type: 'failed', code: 'busy', message: 'Refused.' });
  await refusedPending;
  assert.deepEqual(
    shownDevices(view, refused.page.book.getSnapshot(), refused.page.endedStreams.getSnapshot(), refused.page.takingOver.getSnapshot()),
    [],
  );
});

test('Take Control restarts only the stream that still shows that device across single, canvas and grid views', () => {
  const base = {
    deviceId: D,
    deviceState: 'booted' as const,
    gridActive: false,
    canvasActive: false,
    selectedId: D,
    stoppedMirrorId: null as string | null,
    cycling: false,
    mainMirror: { deviceId: D, status: 'ended' as const },
    hasCanvasEngine: false,
  };

  // Single view: restart only when D is still selected and not stopped or cycling.
  assert.deepEqual(takeControlStreamStep(base), { main: 'restart', canvasId: null, clearEndedStream: false });
  assert.deepEqual(takeControlStreamStep({ ...base, mainMirror: { deviceId: null, status: 'idle' } }), { main: 'restart', canvasId: null, clearEndedStream: false });
  assert.deepEqual(takeControlStreamStep({ ...base, selectedId: B, mainMirror: { deviceId: B, status: 'live' } }), { main: 'leave', canvasId: null, clearEndedStream: false });
  assert.deepEqual(takeControlStreamStep({ ...base, stoppedMirrorId: D }), { main: 'leave', canvasId: null, clearEndedStream: false });
  assert.deepEqual(takeControlStreamStep({ ...base, cycling: true }), { main: 'leave', canvasId: null, clearEndedStream: false });
  assert.deepEqual(takeControlStreamStep({ ...base, deviceState: 'shutdown' }), { main: 'leave', canvasId: null, clearEndedStream: false });

  // Canvas view: restart D's canvas engine even when another device is selected, never the selected device.
  assert.deepEqual(
    takeControlStreamStep({ ...base, canvasActive: true, selectedId: A, hasCanvasEngine: true, mainMirror: { deviceId: null, status: 'idle' } }),
    { main: 'leave', canvasId: D, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, canvasActive: true, selectedId: A, hasCanvasEngine: true, mainMirror: { deviceId: D, status: 'ended' } }),
    { main: 'clearEnded', canvasId: D, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, canvasActive: true, selectedId: A, hasCanvasEngine: false, mainMirror: { deviceId: null, status: 'idle' } }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
  // A device removed from Canvas never clears an ended stream or main mirror.
  assert.deepEqual(
    takeControlStreamStep({ ...base, canvasActive: true, selectedId: A, hasCanvasEngine: false, mainMirror: { deviceId: D, status: 'ended' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );

  // Grid view: clear an ended hidden single-view mirror for D without starting a hidden main stream,
  // or clear only D's orphaned endedStreams entry when the ended spectator was Canvas.
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, mainMirror: { deviceId: D, status: 'ended' }, endedStream: true }),
    { main: 'clearEnded', canvasId: null, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, mainMirror: { deviceId: null, status: 'idle' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: true },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, mainMirror: { deviceId: null, status: 'idle' }, endedStream: false }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, mainMirror: { deviceId: B, status: 'ended' }, endedStream: false }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, mainMirror: { deviceId: B, status: 'ended' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: true },
  );
  // Expressly stopped, cycling, or non-booted devices never clear endedStreams in Grid.
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, stoppedMirrorId: D, mainMirror: { deviceId: null, status: 'idle' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, cycling: true, mainMirror: { deviceId: null, status: 'idle' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: true, deviceState: 'shutdown', mainMirror: { deviceId: null, status: 'idle' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
  // Leaving Grid for another Single device never clears D's endedStreams.
  assert.deepEqual(
    takeControlStreamStep({ ...base, gridActive: false, selectedId: B, mainMirror: { deviceId: B, status: 'live' }, endedStream: true }),
    { main: 'leave', canvasId: null, clearEndedStream: false },
  );
});

test('Canvas spectator stream ending then moving to Grid before confirmed Take Control retains the device without touching other ended streams', async () => {
  const { page, requests, report, ask } = deferredControl();
  const shownHistory: string[][] = [];
  const mainActions: string[] = [];
  const gridView = { view: 'grid' as const, selectedId: D, canvasIds: [], gridIds: [A, B, D] };
  const recordShown = () => shownHistory.push(
    shownDevices(gridView, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()),
  );
  page.endedStreams.subscribe(recordShown);
  page.takingOver.subscribe(recordShown);

  // B is an unrelated ended device; A is free; D is agent-held on Canvas.
  report({ deviceId: B, holder: { kind: 'you' }, sinceMs: NOW - 5_000 }, fromHost[3]);
  page.streamEnded(B, 'Unrelated session ended.');
  const question = ask(D);
  assert.ok(question);
  const pending = page.takeOver(question, (id) => {
    const step = takeControlStreamStep({
      deviceId: id,
      deviceState: 'booted',
      gridActive: true,
      canvasActive: false,
      selectedId: D,
      stoppedMirrorId: null,
      cycling: false,
      mainMirror: { deviceId: null, status: 'idle' },
      hasCanvasEngine: false,
      endedStream: page.endedStreams.getSnapshot().has(id),
    });
    mainActions.push(step.main);
    if (step.clearEndedStream) page.streamEnded(id, null);
  });

  // Canvas spectator stream ends during Take Control, then user switches Canvas -> Grid before done.
  page.streamEnded(D, 'You no longer have access to Phone.');
  assert.deepEqual(
    shownDevices(gridView, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()),
    [D],
    'D stays shown in Grid while Take Control is in flight; free A and unrelated ended B stay out',
  );
  report({ deviceId: B, holder: { kind: 'you' }, sinceMs: NOW - 5_000 }, { deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
  requests[0].resolve({ type: 'done' });
  await pending;

  assert.deepEqual(mainActions, ['leave'], 'idle hidden single mirror is neither stopped nor restarted');
  assert.equal(page.endedStreams.getSnapshot().has(D), false, 'confirmed Take Control clears D from endedStreams');
  assert.equal(page.endedStreams.getSnapshot().has(B), true, 'unrelated ended device B stays ended');
  assert.deepEqual(
    shownDevices(gridView, page.book.getSnapshot(), page.endedStreams.getSnapshot(), page.takingOver.getSnapshot()),
    [D],
    'D remains shown in Grid after takingOver clears',
  );
  assert.ok(
    shownHistory.slice(-2).every((ids) => ids.length === 1 && ids[0] === D),
    'D never flickers out of shownDevices during handoff settlement',
  );
});

test('refused, stale, late, removed, or expressly ended Canvas->Grid takeovers never clear endedStreams or reclaim the device', async () => {
  const scenarios = ['refused', 'other-then-you', 'removed', 'endSession', 'reconnected'] as const;
  for (const kind of scenarios) {
    const { page, requests, emit, report, ask } = deferredControl();
    let callbacks = 0;
    emit('devices', { devices: [{ id: D, name: 'Phone' }] });
    report(fromHost[3]);
    const question = ask(D);
    assert.ok(question);
    const pending = page.takeOver(question, (id) => {
      callbacks += 1;
      const step = takeControlStreamStep({
        deviceId: id,
        deviceState: 'booted',
        gridActive: true,
        canvasActive: false,
        selectedId: D,
        stoppedMirrorId: null,
        cycling: false,
        mainMirror: { deviceId: null, status: 'idle' },
        hasCanvasEngine: false,
        endedStream: page.endedStreams.getSnapshot().has(id),
      });
      if (step.clearEndedStream) page.streamEnded(id, null);
    });
    page.streamEnded(D, 'You no longer have access to Phone.');
    if (kind === 'refused') {
      requests[0].resolve({ type: 'failed', code: 'busy', message: 'Refused.' });
    } else if (kind === 'other-then-you') {
      report({ ...fromHost[1], deviceId: D });
      report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
      requests[0].resolve({ type: 'done' });
    } else if (kind === 'removed') {
      emit('devices', { devices: [] });
      requests[0].resolve({ type: 'done' });
    } else if (kind === 'endSession') {
      report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
      const ended = page.endSession(D);
      requests[1].resolve({ type: 'done' });
      await ended;
      requests[0].resolve({ type: 'done' });
    } else if (kind === 'reconnected') {
      emit('disconnected');
      emit('established');
      report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
      requests[0].resolve({ type: 'done' });
    }
    await pending;
    assert.equal(callbacks, 0, `${kind}: onTakeControl must not run`);
    assert.equal(page.endedStreams.getSnapshot().has(D), true, `${kind}: endedStreams must keep D`);
    assert.deepEqual(
      shownDevices(
        { view: 'grid', selectedId: D, canvasIds: [], gridIds: [D] },
        page.book.getSnapshot(),
        page.endedStreams.getSnapshot(),
        page.takingOver.getSnapshot(),
      ),
      [],
      `${kind}: D must stay excluded from Grid shownDevices`,
    );
  }
});

test('Automatic previews take no free device on a sessions host, even before the first report', () => {
  const snapshot = book(fromHost);
  const free = snapshot.session('unlisted');
  assert.equal(mayPreview(free, false), true, 'a direct host keeps the running devices visible');
  assert.equal(mayPreview(free, true), false, 'an empty or pending report grants no preview');
  assert.equal(mayPreview(snapshot.session(A), true), true, 'your device');
  assert.equal(mayPreview(snapshot.session(B), true), false, 'another person');
  assert.equal(mayPreview(snapshot.session(C), true), false, 'waiting for someone else');
  assert.equal(mayPreview(snapshot.session(D), true), true, 'watch an agent');
});

test('GridPanel and App wire endedStreams and stoppedMirrorId guards alongside targeted clearEndedStream', () => {
  const gridSource = readFileSync(new URL('../../Web/src/components/GridPanel.tsx', import.meta.url), 'utf8');
  assert.match(gridSource, /useEndedStreams/, 'GridPanel reads endedStreams so ended devices do not resume in Grid');
  assert.match(gridSource, /stoppedMirrorId/, 'GridPanel respects stoppedMirrorId so expressly stopped devices do not resume in Grid');
  assert.match(gridSource, /keepsEnded:\s*\(\)\s*=>\s*pageSessions\.keepsSessions/, 'GridTile Mirror preserves host-ended streams on a sessions host');
  assert.match(gridSource, /onEnded:\s*\(deviceId,\s*reason\)\s*=>\s*pageSessions\.streamEnded\(deviceId,\s*reason\)/, 'GridTile Mirror reports stream ends to pageSessions');

  const appSource = readFileSync(new URL('../../Web/src/App.tsx', import.meta.url), 'utf8');
  assert.match(appSource, /endedStream:\s*pageSessions\.endedStreams\.getSnapshot\(\)\.has\(id\)/, 'App passes endedStream for targeted Canvas->Grid cleanup');
  assert.match(appSource, /if\s*\(step\.clearEndedStream\)\s*pageSessions\.streamEnded\(id,\s*null\)/, 'App clears only the confirmed device endedStreams entry');
  assert.match(appSource, /<GridPanel[^>]*waiting=\{!connected \|\| !devicesReady \|\| canvas\.waitingForSessions\}/, 'Grid waits for the same session report as Canvas');
  assert.match(appSource, /<GridPanel[\s\S]*stoppedMirrorId=\{stoppedMirrorId\}/, 'App passes stoppedMirrorId to GridPanel');
});

test('streamStep waits for in-flight Take Over cleanup before starting a previously unshown mirror', () => {
  const mine = book([{ deviceId: C, holder: { kind: 'you' }, sinceMs: NOW }]).session(C);
  const agent = book([fromHost[3]]).session(D);
  assert.equal(
    streamStep({ wanted: C, streamable: true, session: mine, shown: null, status: 'idle', lost: false, kept: true, takingOver: true }),
    'leave',
    'do not call startStream while Take Over cleanup is still running on the host',
  );
  assert.equal(
    streamStep({ wanted: C, streamable: true, session: mine, shown: null, status: 'idle', lost: false, kept: true, takingOver: false }),
    'start',
    'start once Take Over confirms',
  );
  assert.equal(
    streamStep({ wanted: D, streamable: true, session: agent, shown: D, status: 'live', lost: false, kept: true, takingOver: true }),
    'leave',
    'keep watching the spectator stream until the host answers Take Control',
  );
  assert.equal(
    streamStep({ wanted: A, streamable: true, session: undefined, shown: D, status: 'live', lost: false, kept: true, takingOver: false }),
    'start',
    'switching to another device is unaffected',
  );
});

test('Settings waits for Take Control cleanup and reloads under each current holder', () => {
  const phone = { name: 'Test iPhone' };
  const agent = book([fromHost[3]]).session(D);
  const other = book([fromHost[1]]).session(B);
  const waitingOther = book([fromHost[2]]).session(C);
  const mine1 = book([{ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW }]).session(D);
  const mine2 = book([{ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW + 10_000 }]).session(D);
  const waitingMine = book([{ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW, waitingMsLeft: 30_000 }]).session(D);
  const base = { connected: true, devicesReady: true, fleet: true, keepsSessions: true, device: phone, selectedHeld: null, takingOver: false };

  // Agent or another person holds the device: Settings stays off with who holds it.
  assert.deepEqual(deviceControlState({ ...base, session: agent }), {
    ready: false,
    settingsUnavailable: 'An agent is driving Test iPhone. Take control to use it.',
    settingsKey: null,
  });
  assert.deepEqual(deviceControlState({ ...base, session: other }), {
    ready: false,
    settingsUnavailable: 'Test team is using Test iPhone.',
    settingsKey: null,
  });
  assert.deepEqual(deviceControlState({ ...base, session: waitingOther }), {
    ready: false,
    settingsUnavailable: 'Test iPhone is kept for Other team, who is away.',
    settingsKey: null,
  });

  // During Take Control, even after deviceSessions reports holder: you, Settings waits for cleanup (.done).
  assert.deepEqual(deviceControlState({ ...base, session: mine1, takingOver: true }), {
    ready: false,
    settingsUnavailable: 'Taking control of Test iPhone…',
    settingsKey: null,
  });

  // Once Take Control confirms, Settings mounts under this holder's key and remounts if a new hold begins.
  assert.deepEqual(deviceControlState({ ...base, session: mine1, takingOver: false }), {
    ready: true,
    settingsUnavailable: null,
    settingsKey: `you:${NOW}`,
  });
  assert.deepEqual(deviceControlState({ ...base, session: mine2, takingOver: false }), {
    ready: true,
    settingsUnavailable: null,
    settingsKey: `you:${NOW + 10_000}`,
  });

  // Free, waiting-mine, or reconnecting to a sessions host waits for an active hold.
  for (const session of [undefined, waitingMine]) {
    assert.deepEqual(deviceControlState({ ...base, fleet: false, keepsSessions: true, session }), {
      ready: false,
      settingsUnavailable: 'Hold this device to read its settings.',
      settingsKey: null,
    });
  }

  // A standalone host without device sessions loads Settings directly.
  assert.deepEqual(deviceControlState({ ...base, fleet: false, keepsSessions: false, session: undefined }), {
    ready: true,
    settingsUnavailable: null,
    settingsKey: 'direct',
  });
});

test('end-to-end Take Control flow coordinates confirmation, stream restart and Settings under the current holder', async () => {
  const { page, requests, report, ask } = deferredControl();
  const canvasRestarts: string[] = [];
  const settingsFetches: string[] = [];
  let mountedSettingsKey: string | null = null;
  const syncSettings = () => {
    const state = deviceControlState({
      connected: true,
      devicesReady: true,
      fleet: true,
      keepsSessions: page.keepsSessions,
      device: { name: 'Phone' },
      selectedHeld: heldReason('Phone', page.book.session(D)),
      session: page.book.session(D),
      takingOver: page.takingOver.getSnapshot().has(D),
    });
    const nextKey = state.settingsUnavailable ? null : state.settingsKey;
    if (nextKey !== mountedSettingsKey) {
      mountedSettingsKey = nextKey;
      if (nextKey) settingsFetches.push(nextKey);
    }
  };
  page.book.subscribe(syncSettings);
  page.takingOver.subscribe(syncSettings);

  report(fromHost[3]);
  assert.equal(mountedSettingsKey, null);
  assert.deepEqual(settingsFetches, []);

  // User confirms Take Control on D while on a multi-device Canvas, then selects A before completion.
  const question = ask(D);
  assert.ok(question);
  const pending = page.takeOver(question, id => {
    const step = takeControlStreamStep({
      deviceId: id,
      deviceState: 'booted',
      gridActive: false,
      canvasActive: true,
      selectedId: A,
      stoppedMirrorId: null,
      cycling: false,
      mainMirror: { deviceId: null, status: 'idle' },
      hasCanvasEngine: true,
    });
    if (step.canvasId) {
      canvasRestarts.push(step.canvasId);
      page.streamEnded(step.canvasId, null);
    }
  });
  assert.equal(ask(D), null, 'repeated click cannot open a second prompt');
  page.streamEnded(D, 'You no longer have access to Phone.');
  report({ deviceId: D, holder: { kind: 'you' }, sinceMs: NOW });
  assert.equal(mountedSettingsKey, null, 'Settings does not fetch while host cleanup is still running');
  assert.deepEqual(settingsFetches, []);
  assert.deepEqual(canvasRestarts, []);

  requests[0].resolve({ type: 'done' });
  await pending;
  assert.deepEqual(canvasRestarts, [D], 'Canvas restarts D specifically even though A is selected');
  assert.equal(mountedSettingsKey, `you:${NOW}`);
  assert.deepEqual(settingsFetches, [`you:${NOW}`]);

  // If another person takes the device later, Settings unmounts immediately.
  report({ ...fromHost[1], deviceId: D });
  assert.equal(mountedSettingsKey, null);
});

test('SessionBar, SessionLayer and ToolsPanel wire repeat-confirmation guards and holder-keyed Settings', () => {
  const sessionsSource = readFileSync(new URL('../../Web/src/components/Sessions.tsx', import.meta.url), 'utf8');
  assert.match(sessionsSource, /key=\{bar\.action\.kind\}/, 'SessionBar keys its button by action kind so focus never morphs into End Session');
  assert.match(sessionsSource, /disabled=\{takingOver \|\| ending\}/, 'SessionBar disables the action button during Take Control and End Session');
  assert.match(sessionsSource, /onClose=\{\(\) => \{[\s\S]*pageSessions\.question\.set\(null\)/, 'SessionLayer clears stale questions when the dialog closes');

  const toolsSource = readFileSync(new URL('../../Web/src/components/ToolsPanel.tsx', import.meta.url), 'utf8');
  assert.match(toolsSource, /key=\{settingsKey \? `\$\{deviceId\}:\$\{settingsKey\}` : deviceId\}/, 'ToolsPanel keys DeviceSettings by the active holder');
});

test('an outdated Take Control never restarts the picture', async () => {
  for (const change of ['agent', 'free', 'other', 'waiting', 'removed', 'reconnected', 'detached']) {
    const { page, report, ask, emit, detach } = control();
    report(fromHost[3]);
    const question = ask(D);
    assert.ok(question);
    const starts: string[] = [];
    const taken = page.takeOver(question, id => starts.push(id));
    const mine = { ...fromHost[0], deviceId: D, sinceMs: NOW };
    if (change === 'reconnected') {
      emit('disconnected');
      emit('established');
    }
    if (change === 'free') report();
    else if (change === 'other') report({ ...fromHost[1], deviceId: D });
    else if (change === 'waiting') report({ ...mine, waitingMsLeft: 30_000 });
    else if (change !== 'agent') report(mine);
    if (change === 'removed') emit('devices', { devices: [] });
    if (change === 'detached') detach();
    await taken;
    assert.deepEqual(starts, [], change);
  }
});

test('only an eligible v14 hold with an exact marker offers a takeover', () => {
  for (const version of [10, 13, 14]) {
    const { page, report, ask } = control(version);
    for (const takeoverId of [undefined, '', '  ', 'original']) {
      report(...fromHost.map(row => ({ ...row, takeoverId })));
      const offered = version >= 14 && takeoverId === 'original';
      assert.equal(sessionBar('Phone', page.book.session(A))?.action?.kind, 'end');
      assert.equal(heldCover('Phone', page.book.session(B), Date.now())?.takeOver, false);
      assert.equal(heldCover('Phone', page.book.session(C), Date.now())?.takeOver, offered);
      assert.equal(sessionBar('Phone', page.book.session(D))?.action?.kind === 'takeControl', offered);
      assert.equal(Boolean(ask(C)), offered);
      page.question.set(null);
      assert.equal(Boolean(ask(D)), offered);
      page.question.set(null);
      if (!offered) assert.doesNotMatch(heldReason('Phone', page.book.session(D))!, /take control/i);
    }
    report(fromHost[3], fromHost[3]);
    assert.equal(ask(D), null, 'ambiguous device rows');
  }
});

test('confirmation binds the displayed holder even if the replacement has the same label and timestamp', async () => {
  for (const row of [fromHost[2], fromHost[3]]) {
    const { page, requests, report, ask } = control();
    report(row);
    const shown = page.book.session(row.deviceId);
    const original = ask(row.deviceId);
    assert.ok(original);
    report(row, fromHost[0]);
    assert.equal(page.question.getSnapshot(), original, 'unrelated activity keeps the dialog');
    report({ ...row, takeoverId: 'successor' });
    assert.equal(page.question.getSnapshot(), null);
    page.askTakeOver({ id: row.deviceId, name: 'Phone' }, shown);
    assert.equal(page.question.getSnapshot(), null, 'a queued click cannot target the replacement');
    const current = ask(row.deviceId);
    assert.ok(current);
    await page.takeOver(original);
    assert.equal(page.question.getSnapshot(), current);
    assert.deepEqual(requests, []);
    await Promise.all([page.takeOver(current), page.takeOver(current)]);
    assert.deepEqual(requests, [{ type: 'takeOverExact', requestId: 1, deviceId: row.deviceId, takeoverId: 'successor' }]);
  }
});

test('free, resumed, missing, demoted and disconnected targets invalidate pending confirmations', async () => {
  for (const change of ['free', 'resumed', 'missing', 'permission', 'disconnected', 'detach', 'reconnected']) {
    const { page, link, requests, emit, report, ask, detach } = control();
    const row = fromHost[2];
    report(row);
    const pending = ask(C);
    assert.ok(pending);
    switch (change) {
      case 'free': report(); break;
      case 'resumed': report({ ...row, waitingMsLeft: undefined }); break;
      case 'missing': emit('devices', { devices: [] }); break;
      case 'permission': report({ ...row, takeoverId: undefined }); break;
      case 'disconnected': link.isConnected = false; emit('disconnected'); break;
      case 'detach': detach(); break;
      case 'reconnected': emit('established'); break;
    }
    assert.equal(page.question.getSnapshot(), null, change);
    assert.equal(ask(C), null, 'a queued click cannot reopen an invalid dialog');
    link.isConnected = true;
    report(row);
    page.askTakeOver({ id: C, name: 'Phone' }, pending.hold);
    assert.equal(page.question.getSnapshot(), null, 'a queued click cannot cross state changes');
    await page.takeOver(pending);
    assert.deepEqual(requests, [], change);
  }
});

test('the submit handler rechecks the deadline and negotiated version without waiting for another report', async context => {
  const { page, link, requests, report, ask } = control();
  let now = NOW;
  context.mock.method(Date, 'now', () => now);
  report({ ...fromHost[2], waitingMsLeft: 10 }, fromHost[3]);
  const expired = ask(C);
  assert.ok(expired);
  report({ ...fromHost[2], waitingMsLeft: 0 }, fromHost[3]);
  assert.equal(page.question.getSnapshot(), null, 'expiry overrides rounding tolerance on deadlines');
  await page.takeOver(expired);
  report({ ...fromHost[2], waitingMsLeft: 10 }, fromHost[3]);
  const pending = ask(C);
  assert.ok(pending);
  now += 10;
  await page.takeOver(pending);
  assert.equal(heldCover('Phone', page.book.session(C), now)?.takeOver, false);
  assert.equal(ask(C), null);
  const agent = ask(D);
  assert.ok(agent);
  link.protocolVersion = 13;
  await page.takeOver(agent);
  assert.deepEqual(requests, []);
});

// What a page's mirror does as other people take and free a device it showed. `shown`, `status` and
// `lost` are the mirror's; `Mirror.show` starts a stream (live), `Mirror.stop` makes it idle.
function pageMirror(wanted: string) {
  const mirror: { shown: string | null; status: 'idle' | 'live' | 'ended'; lost: boolean } = { shown: null, status: 'idle', lost: false };
  const starts: string[] = [];
  return {
    mirror,
    starts,
    /**
     * The page's `syncMirror`, run after every change of who holds the device. `kept`: the host
     * keeps sessions (the page's `keepsSessions`, which a lost connection does not clear).
     */
    sync(session: Parameters<typeof streamStep>[0]['session'], streamable = true, kept = true) {
      const step = streamStep({ wanted, streamable, session, shown: mirror.shown, status: mirror.status, lost: mirror.lost, kept });
      if (step === 'start') { mirror.shown = wanted; mirror.status = 'live'; mirror.lost = false; starts.push(wanted); }
      if (step === 'stop') { mirror.shown = null; mirror.status = 'idle'; mirror.lost = false; }
      return step;
    },
    /** The host ended the stream: this person ended their session, or it expired. */
    streamEnded() { mirror.status = 'ended'; mirror.lost = false; },
    /** The connection dropped: a stream that was running ends with it; one the host ended keeps its end (`Mirror`'s own rule). */
    connectionLost(kept = true) {
      if (mirror.status === 'idle' || (mirror.status === 'ended' && kept)) return;
      mirror.status = 'ended'; mirror.lost = true;
    },
    /** The person chose the device again: the page stops an ended mirror first (Use Again, Try Again, the canvas's retry). */
    chooseAgain() { mirror.shown = null; mirror.status = 'idle'; mirror.lost = false; },
  };
}

test('a stream that ended is not started again when someone else has the device and then frees it', () => {
  const page = pageMirror(A);
  const other = book([{ deviceId: A, holder: { kind: 'person', name: 'Test team' }, sinceMs: NOW }]).session(A);
  const mine = book([{ deviceId: A, holder: { kind: 'you' }, sinceMs: NOW }]).session(A);

  assert.equal(page.sync(undefined), 'start', 'a free device is shown');
  assert.equal(page.sync(mine), 'leave');
  page.streamEnded();
  assert.equal(page.sync(undefined), 'leave', 'the session ended and the device is free: the page waits to be asked');

  assert.equal(page.sync(other), 'leave', 'someone else takes the device: the ended page stays as it is');
  assert.equal(page.mirror.status, 'ended');
  assert.equal(page.sync(undefined), 'leave', 'they end their session: still not started by the page');
  assert.equal(page.sync(undefined, false), 'leave', 'a stream that cannot run, such as a lost connection, does not change that');
  assert.equal(page.sync(undefined), 'leave');
  assert.deepEqual(page.starts, [A], 'the device was started once, when the person chose it');

  // Choosing the device again (the page stops an ended mirror first) starts it.
  page.chooseAgain();
  assert.equal(page.sync(undefined), 'start');
});

test('a stream that is not ended follows who holds the device: stopped while someone else has it, started when it is free', () => {
  const page = pageMirror(A);
  const other = book([{ deviceId: A, holder: { kind: 'person', name: 'Test team' }, sinceMs: NOW }]).session(A);
  assert.equal(page.sync(undefined), 'start');
  assert.equal(page.sync(other), 'stop', 'taken by someone else while it was live');
  assert.equal(page.sync(other), 'leave');
  assert.equal(page.sync(undefined), 'start', 'a page that only waited for the device takes it when it is free');
  // An ended mirror on another device does not keep the device that is shown now from the hold.
  const elsewhere = pageMirror(B);
  elsewhere.mirror.shown = A; elsewhere.mirror.status = 'ended';
  assert.equal(elsewhere.sync(book([{ deviceId: B, holder: { kind: 'person', name: 'Test team' }, sinceMs: NOW }]).session(B)), 'stop');
  assert.equal(elsewhere.sync(undefined), 'start');
});

test('a session that ended for any reason but the connection dropping stays ended when the connection drops and comes back', () => {
  const mine = book([{ deviceId: A, holder: { kind: 'you' }, sinceMs: NOW }]).session(A);
  const other = book([{ deviceId: A, holder: { kind: 'person', name: 'Test team' }, sinceMs: NOW }]).session(A);
  // This person ended their session, or the host did (its time ran out, an administrator ended it).
  // The page tells them apart only by what it says; it starts neither again.
  for (const [why, session] of [['the person ended it', undefined], ['the host ended it', undefined], ['someone else holds the device afterwards', other]] as const) {
    const page = pageMirror(A);
    assert.equal(page.sync(undefined), 'start', why);
    assert.equal(page.sync(mine), 'leave', why);
    page.streamEnded();
    assert.equal(page.sync(session), 'leave', why);
    // The connection drops: the page has no connection to start anything on (and the mirror is not stopped).
    assert.equal(page.sync(undefined, false), 'leave', `${why}: while the connection is away`);
    assert.equal(page.mirror.status, 'ended', `${why}: still says it ended`);
    page.connectionLost();
    assert.equal(page.mirror.lost, false, `${why}: it had ended already, the connection is not why`);
    assert.equal(page.sync(undefined, false), 'leave', why);
    // And it comes back, the book at first empty, then as the host says it is.
    assert.equal(page.sync(undefined), 'leave', `${why}: connected again`);
    assert.equal(page.sync(session), 'leave', `${why}: the host's report`);
    assert.deepEqual(page.starts, [A], `${why}: the device was started once, when the person chose it`);
    page.chooseAgain();
    assert.equal(page.sync(undefined), 'start', `${why}: the person chose it again`);
  }
});

test('a stream the connection cut starts again by itself when the connection is back', () => {
  const mine = book([{ deviceId: A, holder: { kind: 'you' }, sinceMs: NOW }]).session(A);
  const page = pageMirror(A);
  assert.equal(page.sync(undefined), 'start');
  assert.equal(page.sync(mine), 'leave');
  page.connectionLost();
  assert.equal(page.mirror.lost, true);
  assert.equal(page.sync(undefined, false), 'stop', 'the connection is away: the cut stream is stopped, as a stream that cannot run is');
  assert.equal(page.sync(mine), 'start', 'the connection is back and the host kept the device for them: it starts again');
  assert.deepEqual(page.starts, [A, A]);
});

test('a page whose host keeps no sessions restarts an ended stream after the connection returns, as it always did', () => {
  const page = pageMirror(A);
  assert.equal(page.sync(undefined, true, false), 'start');
  page.streamEnded();
  assert.equal(page.sync(undefined, true, false), 'leave', 'ended: left, as before');
  assert.equal(page.sync(undefined, false, false), 'stop', 'the connection is away: stopped');
  assert.equal(page.sync(undefined, true, false), 'start', 'and it starts again when the connection is back');
  assert.equal(endedStays({ kept: false, status: 'ended', lost: false }), false);
  assert.equal(endedStays({ kept: true, status: 'ended', lost: false }), true);
  assert.equal(endedStays({ kept: true, status: 'ended', lost: true }), false);
  assert.equal(endedStays({ kept: true, status: 'live', lost: false }), false);
});

test('someone who waited for a device another person held still gets it when it is free, after the connection dropped too', () => {
  const other = book([{ deviceId: A, holder: { kind: 'person', name: 'Test team' }, sinceMs: NOW }]).session(A);
  const page = pageMirror(A);
  assert.equal(page.sync(other), 'leave', 'they chose it while held: nothing to show');
  assert.equal(page.sync(undefined, false), 'leave');
  assert.equal(page.sync(other), 'leave');
  assert.equal(page.sync(undefined), 'start', 'it is free');
});
