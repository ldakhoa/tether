import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { TestContext } from 'node:test';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';
import { Connection } from '../../Web/src/lib/connection.ts';
import { HANDSHAKE_TIMEOUT_MS } from '../../Web/src/lib/transport.ts';
import type { Device } from '../../Web/src/types.ts';

const nextTurn = () => new Promise<void>((resolve) => setImmediate(resolve));

function harness(t: TestContext) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const sockets: Socket[] = [];
  const page = { visibilityState: 'visible' };
  const sent: any[] = [];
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
    send: (message: object) => sent.push(message), ping() {}, sendFeedback() {},
    roundTripMs: () => 2,
    takeOutgoing: () => new Uint8Array(), receive: () => incoming.splice(0), free() {},
  };
  const protocol = { Client: { connect: () => client }, protocolVersion: () => 5 };
  const connection = new Connection(protocol as never, { host: () => ({}), renameHost() {} } as never);
  const globals = { document: page, WebSocket: Socket, location: { protocol: 'https:', host: 'example.com' } };
  for (const [key, value] of Object.entries(globals)) {
    const saved = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => {
      if (saved) Object.defineProperty(globalThis, key, saved);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  t.mock.method(globalThis, 'fetch', async () => ({ ok: true, json: async () => ({ hostId: 'host' }) }));
  t.after(() => connection.leave());
  const start = async () => {
    connection.start();
    await nextTurn();
    const socket = sockets.at(-1)!;
    socket.deliver({ type: 'established', version: 5 });
    return socket;
  };
  return { connection, start, page, sockets, sent, client };
}

test('a quiet video session needs four unanswered probes in a row before a fast reconnect', async (t) => {
  const { connection, start, sockets, page, client } = harness(t);
  const socket = await start();
  connection.onVideoFrame(7, () => {});
  const advance = (seconds: number) => {
    for (let i = 0; i < seconds; ++i) t.mock.timers.tick(1000);
  };
  for (let i = 0; i < 5; ++i) {
    t.mock.timers.tick(100);
    socket.deliver({ type: 'pong' });
  }
  client.roundTripMs = () => 180;
  advance(6);
  assert.ok(connection.isConnected);
  client.roundTripMs = () => 2;
  socket.deliver({ type: 'pong' });
  const pending = connection.request((requestId) => ({ type: 'listTools', requestId }));
  advance(6);
  assert.ok(connection.isConnected);
  socket.deliver({ type: 'reply', requestId: 1, result: { type: 'tools', tools: [] } }, { type: 'pong' });
  await pending;
  advance(4);
  socket.deliver({ type: 'videoFrame', streamId: 7 });
  advance(2);
  assert.ok(connection.isConnected);
  page.visibilityState = 'hidden';
  advance(15);
  page.visibilityState = 'visible';
  advance(4);
  assert.ok(connection.isConnected);
  advance(1);
  await nextTurn();
  assert.equal(socket.readyState, 3);
  assert.equal(sockets.length, 2);
});

test('the device list says what each device looks like', async (t) => {
  const { connection, start, sockets } = harness(t);
  const lists: Device[][] = [];
  connection.on('devices', ({ devices }: { devices: Device[] }) => lists.push(devices));
  const socket = await start();
  const phone = { id: 'A', name: 'Test iPhone' }, tablet = { id: 'B', name: 'Test iPad' };
  const looks = { modelIdentifier: 'iPhone18,1', enclosureColor: '8' };
  socket.deliver(
    { type: 'deviceAppearances', devices: [{ deviceId: 'A', ...looks }] },
    { type: 'devices', devices: [phone, tablet] },
  );
  assert.deepEqual(lists.at(-1), [{ ...phone, ...looks }, tablet]);

  // The host repeats the looks only when they change.
  socket.deliver({ type: 'devices', devices: [phone] });
  assert.deepEqual(lists.at(-1), [{ ...phone, ...looks }]);
  socket.deliver({ type: 'deviceAppearances', devices: [] }, { type: 'devices', devices: [phone] });
  assert.deepEqual(lists.at(-1), [phone]);

  // Another host behind the same page may know less of the same device.
  socket.deliver({ type: 'deviceAppearances', devices: [{ deviceId: 'A', ...looks }] });
  socket.onclose!();
  t.mock.timers.tick(0);
  await nextTurn();
  sockets[1].deliver({ type: 'established', version: 5 }, { type: 'devices', devices: [phone] });
  assert.deepEqual(lists.at(-1), [phone]);
});

test('silent open sockets reconnect, but background throttling and a responsive idle screen do not', async (t) => {
  const { connection, start, sockets, page } = harness(t);
  const socket = await start();
  const seconds = (count: number) => {
    for (let i = 0; i < count; ++i) t.mock.timers.tick(1000);
  };
  page.visibilityState = 'hidden';
  seconds(45);
  page.visibilityState = 'visible';
  for (let i = 0; i < 30; i++) {
    seconds(1);
    socket.deliver({ type: 'pong' });
  }
  assert.ok(connection.isConnected);
  const pending = connection.request((requestId) => ({ type: 'listTools', requestId }));
  const rejected = assert.rejects(pending, /connection.*lost/i);
  seconds(7);
  assert.ok(connection.isConnected);
  seconds(3);
  await rejected;
  await nextTurn();
  assert.equal(socket.readyState, 3);
  assert.equal(sockets.length, 2);
  assert.equal(connection.isConnected, false);
});

test('a dropped connection retries immediately once, backs off on a flapping socket and respects leave', async (t) => {
  const { start, sockets, connection } = harness(t);
  const first = await start();
  first.onclose!();
  t.mock.timers.tick(0);
  await nextTurn();
  assert.equal(sockets.length, 2);
  const second = sockets[1];
  second.deliver({ type: 'established', version: 5 });
  second.onclose!();
  t.mock.timers.tick(500);
  await nextTurn();
  assert.equal(sockets.length, 2);
  connection.retryNow();
  await nextTurn();
  assert.equal(sockets.length, 3);
  connection.leave();
  t.mock.timers.tick(60_000);
  await nextTurn();
  assert.equal(sockets.length, 3);
});

test('a stuck config fetch times out and a cancelled attempt cannot reconnect after leave', async (t) => {
  const { connection, sockets } = harness(t);
  const requests: AbortSignal[] = [];
  t.mock.method(globalThis, 'fetch', (_url: string, { signal }: RequestInit) => new Promise((_, reject) => {
    requests.push(signal!);
    signal!.addEventListener('abort', () => reject(new Error('aborted')));
  }));
  connection.start();
  t.mock.timers.tick(HANDSHAKE_TIMEOUT_MS);
  await nextTurn();
  assert.ok(requests[0].aborted);
  assert.equal(connection.state.name, 'waiting');
  connection.retryNow();
  connection.leave();
  await nextTurn();
  assert.ok(requests[1].aborted);
  t.mock.timers.tick(60_000);
  assert.equal(requests.length, 2);
  assert.equal(sockets.length, 0);
});

test('a foreground switch can pass a slow start, closes its late reply and never draws its frames', async (t) => {
  const { connection, start, sent } = harness(t);
  const socket = await start();
  const shown: number[] = [];
  const open = (deviceId: string, owner: AbortController) => connection.startStream(
    { deviceId, maxLongSide: 720, maxFps: 60, codecs: ['h264'] }, owner.signal,
    ({ streamId }) => {
      connection.onVideoFrame(streamId, (frame) => shown.push(frame.streamId));
      return true;
    }, true,
  );
  const old = new AbortController();
  const first = open('slow', old);
  old.abort();
  const second = open('current', new AbortController());
  const starts = sent.filter((m) => m.type === 'startStream');
  assert.equal(starts.length, 2);
  function reply(index: number) {
    const { requestId, deviceId } = starts[index];
    return { type: 'reply', requestId, result: { type: 'streamStarted', info: { deviceId, streamId: index + 1 } } };
  }
  socket.deliver(reply(1), { type: 'videoFrame', streamId: 2 }, reply(0), { type: 'videoFrame', streamId: 1 });
  await Promise.all([first, second]);
  assert.deepEqual(shown, [2]);
  assert.deepEqual(sent.at(-1), { type: 'stopStream', streamId: 1 });
});

test('a watched key is refused locally without a race against release or replay after takeover', async t => {
  const { connection, start, sent } = harness(t);
  const sessions = new PageSessions();
  const toasts: string[] = [];
  t.after(sessions.attach(connection, message => toasts.push(message)));
  const socket = await start();
  connection.protocolVersion = 14;
  const report = (...rows: object[]) => socket.deliver({ type: 'deviceSessions', sessions: rows });
  report({ deviceId: 'B', holder: { kind: 'agent' }, sinceMs: 10, takeoverId: 'offer' });
  socket.deliver({ type: 'devices', devices: [{ id: 'B', name: 'Phone' }] });
  sessions.open('B');
  sessions.show(['B']);
  const key = { type: 'key', deviceId: 'B', usage: 4, modifiers: 0 };
  const before = sent.length;
  assert.equal(connection.send(key), false);
  assert.deepEqual(toasts, ['An agent is driving Phone. Take control to use it.']);
  for (const phase of ['moved', 'ended', 'cancelled']) {
    assert.equal(connection.send({ type: 'touches', deviceId: 'B', touches: [{ finger: 0, phase }] }), false);
  }
  assert.equal(toasts.length, 1);
  report();
  assert.equal(connection.send(key), false);
  report({ deviceId: 'B', holder: { kind: 'you' }, sinceMs: 11 });
  assert.deepEqual(sent.slice(before), []);
  const fresh = { ...key, usage: 5 };
  assert.equal(connection.send(fresh), true);
  assert.deepEqual(sent.slice(before), [fresh]);
});

test('a new personal hold in the same millisecond cannot reuse the old draft key', async t => {
  const { connection, start } = harness(t);
  const sessions = new PageSessions();
  t.after(sessions.attach(connection, () => {}));
  const socket = await start();
  connection.protocolVersion = 15;
  const report = (...ids: string[]) => socket.deliver({ type: 'deviceSessions',
    sessions: ids.map(deviceId => ({ deviceId, holder: { kind: 'you' }, sinceMs: 42 })) });
  socket.deliver({ type: 'devices', devices: [{ id: 'A' }, { id: 'B' }] });
  report('A', 'B');
  const a = sessions.controlKey('A');
  const b = sessions.controlKey('B');
  assert.ok(a && b);
  report('A', 'B');
  assert.equal(sessions.controlKey('B'), b);
  report('A');
  assert.equal(sessions.controlKey('B'), null);
  report('A', 'B');
  assert.equal(sessions.controlKey('A'), a);
  assert.ok(sessions.controlKey('B'));
  assert.notEqual(sessions.controlKey('B'), b);
  assert.notEqual(a, b);
});

for (const kept of [false, true]) {
  test('a replacement registration invalidates only its own pending copy on a ' + (kept ? 'kept' : 'direct') + ' connection', async t => {
    const { connection, start, sent } = harness(t);
    const page = new PageSessions();
    t.after(page.attach(connection, () => {}));
    const socket = await start();
    const list = (registrationId: string | null, name = 'Phone') => socket.deliver({
      type: 'devices',
      devices: [...(registrationId === null ? [] : [{ id: 'A', name, state: 'booted', registrationId }]),
        { id: 'B', name: 'Other', state: 'booted' }],
    });
    const report = () => {
      if (kept) socket.deliver({ type: 'deviceSessions',
        sessions: ['A', 'B'].map(deviceId => ({ deviceId, holder: { kind: 'you' }, sinceMs: 42 })) });
    };
    const copy = (deviceId: string) => {
      const promise = connection.request(requestId => ({
        type: 'callTool', requestId, deviceId, tool: 'copy_selection', argumentsJson: '{}',
      }));
      const requestId = sent.at(-1).requestId;
      const reply = () => socket.deliver({ type: 'reply', requestId,
        result: { type: 'tool', text: '{"copied":true,"text":"example"}' } });
      return { promise, reply };
    };
    list('first');
    report();
    const sibling = page.controlKey('B');
    const first = page.controlKey('A');
    assert.ok(first && sibling);
    const stops: string[] = [];
    t.after(page.followControl('A', first, () => stops.push('A')));
    t.after(page.followControl('B', sibling, () => stops.push('B')));
    const rename = copy('A');
    list('first', 'Renamed');
    rename.reply();
    assert.equal((await rename.promise).type, 'tool');
    assert.equal(page.controlKey('A'), first);
    assert.deepEqual(stops, []);
    const stale = copy('A');
    const valid = copy('B');
    list('second');
    report();
    stale.reply();
    await assert.rejects(stale.promise, /Open this device/);
    assert.deepEqual(stops, ['A']);
    const second = page.controlKey('A');
    assert.ok(second && second !== first);
    assert.equal(page.screenshotKey('A'), second);
    const removed = copy('A');
    list(null);
    list('second');
    removed.reply();
    await assert.rejects(removed.promise, /Open this device/);
    assert.notEqual(page.controlKey('A'), second);
    assert.equal(page.controlKey('B'), sibling);
    valid.reply();
    assert.equal((await valid.promise).type, 'tool');
    const fresh = copy('A');
    fresh.reply();
    assert.equal((await fresh.promise).type, 'tool');
    assert.deepEqual(stops, ['A']);
  });
}

test('a terminal notice blocks text and links before the roster catches up', async t => {
  const { connection, start, sent } = harness(t);
  const sessions = new PageSessions();
  t.after(sessions.attach(connection, () => {}));
  const socket = await start();
  const ask = (deviceId: string, tool: string) =>
    connection.request(requestId => ({ type: 'callTool', requestId, deviceId, tool, argumentsJson: '{}' }));
  const reply = () => socket.deliver({ type: 'reply', requestId: sent.at(-1).requestId,
    result: { type: 'tool', text: '{"text":"example"}' } });
  const succeeds = async (id: string, tool: string) => {
    const before = sent.length;
    const pending = ask(id, tool);
    assert.equal(sent.length, before + 1);
    assert.equal(sent.at(-1).deviceId, id);
    reply();
    assert.equal((await pending).type, 'tool');
  };
  socket.deliver({ type: 'devices', devices: [{ id: 'A' }, { id: 'B' }] });
  await succeeds('A', 'type_text'); // A direct connection without a session roster.
  const report = () => socket.deliver({ type: 'deviceSessions',
    sessions: ['A', 'B'].map(deviceId => ({ deviceId, holder: { kind: 'you' }, sinceMs: 42 })) });
  report();
  const old = sessions.controlKey('A');
  const pending = ask('A', 'get_pasteboard');
  socket.deliver({ type: 'sessionEnded', deviceId: 'A', atMs: 42, reason: { kind: 'expired' } });
  reply();
  await assert.rejects(pending, /Open this device/);
  for (const tool of ['paste_text', 'get_pasteboard', 'type_text', 'copy_selection', 'open_url']) {
    const before = sent.length;
    const denied = ask('A', tool);
    assert.equal(sent.length, before);
    await assert.rejects(denied, /Open this device/);
    await succeeds('B', tool);
  }
  report(); // A replacement in the same millisecond.
  assert.notEqual(sessions.controlKey('A'), old);
  await succeeds('A', 'paste_text');
  const opening = ask('A', 'open_url');
  socket.deliver({ type: 'devices', devices: [{ id: 'A', registrationId: 'replacement' }, { id: 'B' }] });
  reply();
  await assert.rejects(opening, /Open this device/);
  await succeeds('A', 'open_url');
});

test('a folded display sends input only for its own active device and stream', async t => {
  const { connection, start, sent } = harness(t);
  const sessions = new PageSessions();
  t.after(sessions.attach(connection, () => {}));
  const socket = await start();
  connection.protocolVersion = 15;
  const report = (...rows: object[]) => socket.deliver({ type: 'deviceSessions', sessions: rows });
  const owner = { deviceId: 'A', holder: { kind: 'you' }, sinceMs: 1 };
  report(owner, { deviceId: 'B', holder: { kind: 'agent' }, sinceMs: 2 });
  socket.deliver({ type: 'devices', devices: [{ id: 'A' }, { id: 'B' }] });
  const show = async (deviceId: string, streamId: number) => {
    const ready = connection.startStream(
      { deviceId, maxLongSide: 720, maxFps: 30, codecs: ['mjpeg'] }, new AbortController().signal, () => true,
    );
    socket.deliver({ type: 'reply', requestId: sent.at(-1).requestId,
      result: { type: 'streamStarted', info: { deviceId, streamId } } });
    await ready;
  };
  await show('A', 3);
  await show('B', 9);
  const touch = (streamId: number) => ({ type: 'foldableTouches', streamId, displayRevision: 4,
    touches: [{ finger: 0, phase: 'began', x: 0.5, y: 0.5 }] });
  const before = sent.length;
  assert.equal(connection.send(touch(9)), false);
  report(owner);
  assert.equal(connection.send(touch(9)), false);
  assert.equal(connection.send(touch(3)), true);
  assert.deepEqual(sent.slice(before), [touch(3)]);
  socket.deliver({ type: 'streamEnded', streamId: 9 });
  sessions.open('B');
  report(owner, { deviceId: 'B', holder: { kind: 'you' }, sinceMs: 3 });
  assert.equal(connection.send(touch(9)), false);
  await show('B', 10);
  assert.equal(connection.send(touch(10)), true);
  connection.send({ type: 'stopStream', streamId: 10 });
  assert.equal(connection.send(touch(10)), false);
  assert.deepEqual(sent.slice(before).filter(m => m.type === 'foldableTouches'), [touch(3), touch(10)]);
});

test('ending a session blocks automatic reads immediately and leaves other devices alone', async t => {
  const { connection, start, sent } = harness(t);
  const sessions = new PageSessions();
  t.after(sessions.attach(connection, () => {}));
  const socket = await start();
  connection.protocolVersion = 15;
  const mine = (deviceId: string) => ({ deviceId, holder: { kind: 'you' }, sinceMs: 11 });
  const report = (...rows: object[]) => socket.deliver({ type: 'deviceSessions', sessions: rows });
  report(mine('A'), mine('B'));
  socket.deliver({ type: 'devices', devices: [{ id: 'A' }, { id: 'B' }] });
  const read = (deviceId: string, tool = 'describe_simulator') =>
    connection.request(requestId => ({ type: 'callTool', requestId, deviceId, tool, argumentsJson: '{}' }));
  const reply = (requestId: number, result: object) => socket.deliver({ type: 'reply', requestId, result });
  const succeeds = async (id: string) => {
    const request = read(id);
    assert.equal(sent.at(-1).deviceId, id);
    assert.equal(sent.at(-1).tool, 'describe_simulator');
    reply(sent.at(-1).requestId, { type: 'tool', text: '{}' });
    await request;
  };
  const blocked = async () => {
    const before = sent.length;
    for (const tool of ['describe_simulator', 'list_reviews', 'describe_ui']) {
      const result = read('B', tool);
      assert.equal(sent.length, before);
      await assert.rejects(result, /Open this device/);
    }
    assert.equal(connection.send({ type: 'touches', deviceId: 'B', touches: [{ phase: 'cancelled' }] }), false);
    assert.equal(sent.length, before);
  };
  await succeeds('B');
  for (const result of [{ type: 'failed', message: 'Busy' }, { type: 'done' }]) {
    const ending = sessions.endSession('B');
    const end = sent.at(-1);
    assert.equal(end.type, 'endSession');
    await sessions.endSession('B');
    assert.equal(sent.at(-1), end);
    await blocked();
    await succeeds('A');
    reply(end.requestId, result);
    await ending;
    if (result.type === 'failed') await succeeds('B');
    else await blocked();
  }
  report(mine('A'));
  await blocked();
  sessions.open('B');
  report(mine('A'), { ...mine('B'), sinceMs: 12 });
  await succeeds('B');
});

for (const version of [14, 15]) {
  test(`a queued start rechecks the current session before sending on protocol ${version}`, async t => {
    const { connection, start, sent } = harness(t);
    const sessions = new PageSessions();
    t.after(sessions.attach(connection, () => {}));
    const socket = await start();
    connection.protocolVersion = version;
    const report = (...rows: object[]) => socket.deliver({ type: 'deviceSessions', sessions: rows });
    const mine = { deviceId: 'B', holder: { kind: 'you' }, sinceMs: 1 };
    const agent = { deviceId: 'B', holder: { kind: 'agent' }, sinceMs: 2, takeoverId: 'offer' };
    report(...(version === 14 ? [agent] : []));
    socket.deliver({ type: 'devices', devices: [{ id: 'A' }, { id: 'B' }] });
    const starts = () => sent.filter(m => m.type === 'startStream');
    const show = (deviceId: string, signal = new AbortController().signal) => connection.startStream(
      { deviceId, maxLongSide: 720, maxFps: 30, codecs: ['mjpeg'] }, signal, () => true,
    );
    const answer = (index: number) => {
      const { deviceId, requestId } = starts()[index];
      socket.deliver({ type: 'reply', requestId, result: { type: 'streamStarted', info: { deviceId, streamId: index + 1 } } });
    };
    sessions.open('A');
    sessions.open('B');
    const owner = new AbortController();
    const first = show(version === 14 ? 'B' : 'A', owner.signal);
    owner.abort();
    const queued = show('B').catch(() => {});
    assert.equal(starts().length, 1);
    if (version === 15) {
      report(mine);
      const ending = sessions.endSession('B');
      const end = sent.at(-1);
      assert.equal(end.type, 'endSession');
      socket.deliver({ type: 'reply', requestId: end.requestId, result: { type: 'done' } });
      await ending;
    }
    report();
    answer(0);
    await first;
    await nextTurn();
    assert.equal(starts().length, 1, 'the released device stays free');
    await queued;
    sessions.open('B');
    const retry = show('B');
    assert.equal(starts().length, 2);
    answer(1);
    await retry;
  });
}

test('rapid foreground changes bound pending starts and serialize a return to the same device', async (t) => {
  const { connection, start, sent } = harness(t);
  const socket = await start();
  const starts = () => sent.filter((message) => message.type === 'startStream');
  function show(deviceId: string) {
    const owner = new AbortController();
    const ready = connection.startStream(
      { deviceId, maxLongSide: 720, maxFps: 60, codecs: ['h264'] }, owner.signal, () => true, true,
    );
    return { owner, ready };
  }
  function reply(index: number) {
    const { requestId, deviceId } = starts()[index];
    socket.deliver({
      type: 'reply', requestId,
      result: { type: 'streamStarted', info: { deviceId, streamId: index + 1 } },
    });
  }
  const first = show('A');
  first.owner.abort();
  const second = show('B');
  second.owner.abort();
  const skipped = show('C');
  skipped.owner.abort();
  const last = show('A');
  assert.deepEqual(starts().map((message) => message.deviceId), ['A', 'B']);
  reply(1);
  await nextTurn();
  assert.equal(starts().length, 2);
  reply(0);
  await nextTurn();
  assert.deepEqual(starts().map((message) => message.deviceId), ['A', 'B', 'A']);
  assert.deepEqual(sent.filter((m) => m.type === 'stopStream').map((m) => m.streamId), [2, 1]);
  reply(2);
  await Promise.all([first.ready, second.ready, skipped.ready, last.ready]);
});
