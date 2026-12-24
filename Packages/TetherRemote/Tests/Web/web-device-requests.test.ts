import assert from 'node:assert/strict';
import { test } from 'node:test';
import { inspect } from 'node:util';
import { DemoRequests } from '../../Web/src/demo/requests.ts';
import {
  FEED_RETRIES_MS, RequestFeed, readRequestReply, requestMarks, shownRequest, type DeviceRequest, type RequestCall,
} from '../../Web/src/lib/deviceRequests.ts';
import { flowInput } from '../../Web/src/lib/flowCapture.ts';
import { RequestNotifier, notificationNote, type NotificationClass } from '../../Web/src/lib/requestNotifications.ts';
import { callToolMessage } from '../../Web/src/lib/tools.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const IPHONE = '00000000-0000-0000-0000-00000000A001';
const OTHER = '00000000-0000-0000-0000-00000000A002';
const tool = (text: string, isError = false) => ({ type: 'tool', text, images: [], isError, truncated: false }) as unknown as RemoteResult;
const raw = (id: string, fields: Record<string, unknown> = {}) => ({
  id, device: IPHONE, device_name: 'Test iPhone', kind: 'passcode', title: 'Passcode needed', message: 'The device asks.',
  asked_by: null, waiting: false, passcode: { can_remember: true, saved: 'none' }, working: false, ...fields,
});
const list = (revision: string, requests: unknown[], fields: Record<string, unknown> = {}) => tool(JSON.stringify({ revision, requests, ...fields }));
const settle = () => new Promise((resolve) => setImmediate(resolve));

/** A feed whose calls the test answers, on a clock the test moves. */
function harness() {
  const calls: { request: RequestCall; answer: (value: RemoteResult) => void; refuse: (error: Error) => void }[] = [];
  const timers: { run: () => void; at: number }[] = [];
  let now = 0;
  const feed = new RequestFeed({
    call: (request) => new Promise((answer, refuse) => { calls.push({ request, answer, refuse }); }),
    now: () => now,
    setTimer: (run, ms) => {
      const timer = { run, at: now + ms };
      timers.push(timer);
      return timer;
    },
    clearTimer: (timer) => { timers.splice(timers.indexOf(timer as (typeof timers)[number]), 1); },
  });
  return {
    feed, calls, timers,
    async pass(ms: number) {
      now += ms;
      for (const timer of timers.filter((entry) => entry.at <= now)) {
        timers.splice(timers.indexOf(timer), 1);
        timer.run();
      }
      await settle();
    },
    async answer(value: RemoteResult, index = calls.length - 1) {
      calls[index].answer(value);
      await settle();
    },
    async refuse(index = calls.length - 1) {
      calls[index].refuse(new Error('Lost.'));
      await settle();
    },
    ids: () => feed.getSnapshot().requests.map((request) => request.id),
  };
}

test('one wait follows another, each with the revision seen last', async () => {
  const h = harness();
  h.feed.setActive(true);
  assert.deepEqual(h.calls.map((call) => call.request), [{ action: 'wait' }]);
  assert.equal(h.feed.getSnapshot().live, false);
  await h.answer(list('7', [raw('a')]));
  assert.deepEqual(h.ids(), ['a']);
  assert.deepEqual(h.calls[1].request, { action: 'wait', seen: '7' });
  await h.pass(25_000);
  assert.equal(h.calls.length, 2, 'one at a time');
  await h.answer(list('7', [raw('a')]));
  assert.equal(h.calls.length, 3);
  await h.answer(list('8', []));
  assert.deepEqual(h.ids(), []);
  h.feed.setActive(false);
});

test('errors are followed by 5, 10, 20 and then 30 seconds, and an answer starts over', async () => {
  const h = harness();
  h.feed.setActive(true);
  await h.answer(list('1', [raw('a')]));
  for (const wait of [...FEED_RETRIES_MS, 30_000]) {
    const before = h.calls.length;
    await h.refuse();
    assert.deepEqual(h.ids(), ['a'], 'what is open stays');
    await h.pass(wait - 1);
    assert.equal(h.calls.length, before);
    await h.pass(1);
    assert.equal(h.calls.length, before + 1);
  }
  await h.answer(list('2', []));
  await h.refuse();
  await h.pass(FEED_RETRIES_MS[0]);
  assert.deepEqual(h.calls.at(-1)?.request, { action: 'wait', seen: '2' });
  h.feed.setActive(false);
});

test('a host that keeps answering at once with nothing new is not asked in a loop', async () => {
  const h = harness();
  h.feed.setActive(true);
  await h.answer(list('1', []));
  await h.answer(list('1', []));
  assert.equal(h.calls.length, 2);
  await h.pass(FEED_RETRIES_MS[0]);
  assert.equal(h.calls.length, 3);
  h.feed.setActive(false);
});

test('a reply that arrives after a disconnect is dropped, and the next connection starts afresh', async () => {
  const h = harness();
  h.feed.setActive(true);
  await h.answer(list('3', [raw('a')]));
  h.feed.setActive(false);
  assert.deepEqual([h.feed.getSnapshot().live, h.ids()], [false, []]);
  await h.answer(list('4', [raw('b')]));
  assert.deepEqual(h.ids(), []);
  assert.equal(h.calls.length, 2);
  h.feed.setActive(true);
  assert.deepEqual(h.calls[2].request, { action: 'wait' });
  h.feed.setActive(false);
  assert.equal(h.timers.length, 0);
});

test('an answer goes in its own call beside the wait, and its list counts at once', async () => {
  const h = harness();
  h.feed.setActive(true);
  await h.answer(list('1', [raw('a'), raw('b')]));
  const answered = h.feed.answer('a', 'declined');
  assert.deepEqual(h.calls[2].request, { action: 'answer', id: 'a', answer: 'declined' });
  assert.equal(h.feed.getSnapshot().busy.has('a'), true);
  void h.feed.answer('a', 'done');
  assert.equal(h.calls.length, 3, 'not twice');
  await h.answer(list('2', [raw('b')]), 2);
  await answered;
  assert.deepEqual(h.ids(), ['b']);
  assert.equal(h.feed.getSnapshot().busy.size, 0);
  h.feed.setActive(false);
});

test('a passcode is sent once and is in no state, log or error', async (t) => {
  const written: unknown[] = [];
  for (const method of ['log', 'info', 'warn', 'error', 'debug'] as const) {
    t.mock.method(console, method, (...args: unknown[]) => { written.push(args); });
  }
  const code = 'hunter-4821';
  const h = harness();
  const seen: string[] = [];
  h.feed.subscribe(() => seen.push(inspect(h.feed.getSnapshot(), { depth: 9 })));
  h.feed.setActive(true);
  await h.answer(list('1', [raw('a')]));

  const wrong = h.feed.enter('a', code, false);
  assert.deepEqual(h.calls[2].request, { action: 'enter', id: 'a', code });
  await h.answer(tool(`${code} was not right.`, true), 2);
  assert.equal(await wrong, false);
  assert.equal(h.feed.getSnapshot().failures.get('a'), 'The passcode was not entered.');
  await h.pass(60_000);
  assert.equal(h.calls.filter((call) => call.request.action === 'enter').length, 1, 'nothing sends it again');

  const right = h.feed.enter('a', code, true);
  assert.equal(h.feed.getSnapshot().failures.size, 0);
  assert.deepEqual(h.calls[3].request, { action: 'enter', id: 'a', code, remember: true });
  await h.answer(list('2', [], { result: 'accepted_not_saved' }), 3);
  assert.equal(await right, true, 'the page says that it was not kept');

  assert.equal([...seen, inspect(h.feed, { depth: 9, showHidden: true }), inspect(written)].some((text) => text.includes(code)), false);
  assert.equal(flowInput(callToolMessage(1, '', 'device_requests', { action: 'enter', id: 'a', code })), null);
  h.feed.setActive(false);
});

test('replies are read strictly, and an unknown kind still needs the person', () => {
  const [request] = readRequestReply(list('1', [raw('a', { kind: 'new', device: null, device_name: null, passcode: null }), { id: 'b' }, null])).requests;
  assert.deepEqual([request.kind, request.device, request.passcode], ['turn', null, null]);
  assert.equal(readRequestReply(list('1', [{ id: 'b' }])).requests.length, 0);
  assert.throws(() => readRequestReply(tool('secret text')), (error: Error) => !error.message.includes('secret'));
});

const parsed = (...requests: unknown[]): DeviceRequest[] => readRequestReply(list('1', requests)).requests;

test('the card shows the oldest request of the device shown, or of none in particular', () => {
  const requests = parsed(raw('other', { device: OTHER, title: 'Elsewhere' }), raw('a'), raw('any', { device: null }), raw('late', { device: OTHER }));
  assert.deepEqual([shownRequest(requests, IPHONE)?.request.id, shownRequest(requests, IPHONE)?.more], ['a', 1]);
  assert.deepEqual([shownRequest(requests, OTHER)?.request.id, shownRequest(requests, OTHER)?.more], ['other', 2]);
  assert.equal(shownRequest(requests, null)?.request.id, 'any');
  assert.equal(shownRequest(parsed(raw('a')), OTHER), null);
  assert.deepEqual([...requestMarks(requests, IPHONE)], [[OTHER, 'Elsewhere']]);
});

function notifications({ permission = 'granted' as NotificationPermission, throws = false, secure = true, session = new Map<string, string>(), local = new Map<string, string>() } = {}) {
  const posted: { title: string; body?: string; tag?: string; closed: boolean; onclick: ((event: Event) => void) | null; close(): void }[] = [];
  class FakeNotification {
    static permission = permission;
    static asked = 0;
    static requestPermission() {
      FakeNotification.asked += 1;
      FakeNotification.permission = 'granted';
      return Promise.resolve(FakeNotification.permission);
    }
    constructor(title: string, options: { body?: string; tag?: string } = {}) {
      if (throws) throw new TypeError('Illegal constructor.');
      const entry = { title, ...options, closed: false, onclick: null, close() { this.closed = true; } };
      posted.push(entry);
      return entry as unknown as FakeNotification;
    }
  }
  const opened: string[] = [];
  const storage = (map: Map<string, string>) => ({ getItem: (key: string) => map.get(key) ?? null, setItem: (key: string, value: string) => { map.set(key, value); } });
  const notifier = new RequestNotifier({
    Notification: FakeNotification as unknown as NotificationClass, secure,
    session: storage(session), local: storage(local), open: (request) => opened.push(request.id),
  });
  return { notifier, posted, opened, session, local, FakeNotification };
}

test('a new request is announced while the page is hidden or shows another device', () => {
  const n = notifications();
  n.notifier.update(parsed(raw('shown')), false, IPHONE);
  assert.equal(n.posted.length, 0, 'its card is in front of the person');
  n.notifier.update(parsed(raw('shown')), true, IPHONE);
  assert.equal(n.posted.length, 0, 'it is not new when the page hides');
  n.notifier.update(parsed(raw('shown'), raw('hidden')), true, IPHONE);
  n.notifier.update(parsed(raw('shown'), raw('hidden'), raw('other', { device: OTHER })), false, IPHONE);
  assert.deepEqual(n.posted.map(({ title, body, tag }) => [title, body, tag]), [
    ['Passcode needed', 'Test iPhone · The device asks.', 'hidden'], ['Passcode needed', 'Test iPhone · The device asks.', 'other'],
  ]);
  n.posted[1].onclick?.(new Event('click'));
  assert.deepEqual([n.opened, n.posted[1].closed], [['other'], true]);
  n.notifier.update(parsed(raw('other', { device: OTHER })), true, IPHONE);
  assert.equal(n.posted[0].closed, true, 'closed when the request goes');
  n.notifier.update(parsed(raw('hidden')), true, IPHONE);
  assert.equal(n.posted.length, 2);
});

test('a request is not announced again after a reload', () => {
  const first = notifications();
  first.notifier.update(parsed(raw('a')), true, IPHONE);
  assert.equal(first.posted.length, 1);
  const second = notifications({ session: first.session });
  second.notifier.update(parsed(raw('a'), raw('b')), true, IPHONE);
  assert.deepEqual(second.posted.map((entry) => entry.tag), ['b']);
});

test('the browser is asked only from a click, and the switch is remembered', async () => {
  const n = notifications({ permission: 'default' });
  assert.equal(n.notifier.getSnapshot(), 'default');
  n.notifier.update(parsed(raw('a')), true, IPHONE);
  assert.deepEqual([n.FakeNotification.asked, n.posted.length], [0, 0]);
  await n.notifier.setOn(true);
  assert.deepEqual([n.FakeNotification.asked, n.notifier.getSnapshot()], [1, 'on']);
  await n.notifier.setOn(false);
  n.notifier.update(parsed(raw('b')), true, IPHONE);
  assert.equal(n.posted.length, 0);
  assert.equal(notifications({ local: n.local }).notifier.getSnapshot(), 'off');
});

test('without notifications the settings say what they need', () => {
  assert.equal(notifications({ secure: false }).notifier.getSnapshot(), 'unsupported');
  const n = notifications({ throws: true });
  let changes = 0;
  n.notifier.subscribe(() => { changes += 1; });
  n.notifier.update(parsed(raw('a')), true, IPHONE);
  assert.deepEqual([n.notifier.getSnapshot(), changes], ['unsupported', 1]);
  assert.match(notificationNote('unsupported'), /HTTPS or localhost/);
});

test('the demo answers in the same shapes', async () => {
  const demo = new DemoRequests('several');
  const read = async (args: Record<string, unknown>) => {
    const { text, isError } = await demo.call(args);
    return readRequestReply(tool(text, isError));
  };
  const first = await read({ action: 'wait' });
  assert.deepEqual(first.requests.map((request) => [request.id, request.waiting]), [['passcode', false], ['turn', true]]);
  const held = read({ action: 'wait', seen: first.revision });
  assert.deepEqual((await read({ action: 'answer', id: 'turn', answer: 'done' })).requests.map((request) => request.id), ['passcode']);
  assert.equal((await held).requests.length, 1);
  await assert.rejects(read({ action: 'enter', id: 'passcode', code: '0000' }), /did not accept/);
  assert.equal((await read({ action: 'enter', id: 'passcode', code: '1234' })).requests.length, 0);
});
