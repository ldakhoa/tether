import assert from 'node:assert/strict';
import test from 'node:test';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';
import {
  SessionBook,
  ShownDevicesSender,
  heldCover,
  heldReason,
  mayShow,
  minutesLeft,
  sessionAccess,
  sessionBar,
  sessionEndedNotice,
  sessionLabel,
  shownDevices,
  streamStep,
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

test('what the page shows is sent once per change, again after a reconnection, and never to an older host', () => {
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
  assert.deepEqual(sent, [[A], [A, B], [B]]);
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

// What a page's mirror does as other people take and free a device it showed. `shown` and `status`
// are the mirror's; `Mirror.show` starts a stream (live), `Mirror.stop` makes it idle.
function pageMirror(wanted: string) {
  const mirror: { shown: string | null; status: 'idle' | 'live' | 'ended' } = { shown: null, status: 'idle' };
  const starts: string[] = [];
  return {
    mirror,
    starts,
    /** The page's `syncMirror`, run after every change of who holds the device. */
    sync(session: Parameters<typeof streamStep>[0]['session'], streamable = true) {
      const step = streamStep({ wanted, streamable, session, shown: mirror.shown, status: mirror.status });
      if (step === 'start') { mirror.shown = wanted; mirror.status = 'live'; starts.push(wanted); }
      if (step === 'stop') { mirror.shown = null; mirror.status = 'idle'; }
      return step;
    },
    /** The host ended the stream: this person ended their session, or it expired. */
    streamEnded() { mirror.status = 'ended'; },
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
  assert.equal(page.sync(undefined, false), 'stop', 'a stream that cannot run, such as a lost connection, is still stopped');
  assert.deepEqual(page.starts, [A], 'the device was started once, when the person chose it');

  // Choosing the device again (the page stops an ended mirror first) starts it.
  page.mirror.shown = null; page.mirror.status = 'idle';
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
