import assert from 'node:assert/strict';
import test, { type TestContext } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import { watchInView } from '../../Web/src/lib/inView.ts';
import { HIDDEN_RELEASE_MS, Mirror } from '../../Web/src/lib/mirror.ts';
import { holdStream } from '../../Web/src/lib/streamHold.ts';
import type { Device, StreamInfo } from '../../Web/src/types.ts';

function setGlobals(context: TestContext, globals: Record<string, unknown>) {
  for (const [key, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    context.after(() => {
      if (original) Object.defineProperty(globalThis, key, original);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
}

const device = { id: 'DEV-1', platform: 'ios', name: 'Test iPhone', kind: 'simulator', state: 'booted', canBoot: true } as Device;

/** A mirror that shows its first picture, on a connection that records what the page asks for. */
async function fixture(context: TestContext, { protocolVersion = 15, keepsEnded = true, inUse = () => false } = {}) {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const requests: { options: Record<string, unknown>; signal: AbortSignal; accept(changes?: Partial<StreamInfo>): boolean; reject(error: Error): void }[] = [];
  const messages: { type: string; streamId?: number }[] = [];
  const video = new Map<number, (frame: object) => void>();
  const listeners = new Map<string, (event: object) => void>();
  const connection = {
    protocolVersion, isConnected: true, config: {},
    hostTimeToPageMs: () => performance.now(), roundTripMs: () => 5, statistics: () => null,
    onVideoFrame(streamId: number, receive: (frame: object) => void) {
      video.set(streamId, receive);
      return () => video.delete(streamId);
    },
    on(name: string, listener: (event: object) => void) {
      listeners.set(name, listener);
      return () => listeners.delete(name);
    },
    startStream(options: Record<string, unknown>, signal: AbortSignal, started: (info: StreamInfo) => boolean) {
      const streamId = requests.length + 1;
      return new Promise<void>((resolve, reject) => {
        requests.push({
          options, signal, reject,
          accept(changes = {}) {
            const accepted = !signal.aborted && started({
              streamId, deviceId: device.id, codec: 'mjpeg', orientation: 'portrait',
              width: 200, height: 400, pointWidth: 360, pointHeight: 720, ...changes,
            } as StreamInfo);
            resolve();
            return accepted;
          },
        });
      });
    },
    send(message: { type: string; streamId?: number }) { messages.push(message); },
    frameDisplayed() {}, frameSkipped() {}, framesDiscarded() {}, frameDropped() {},
  };
  let decodes = 0;
  let refresh: FrameRequestCallback | null = null;
  const page = Object.assign(new EventTarget(), { visibilityState: 'visible' });
  // Registered first: the hooks run in order, and the mirror needs the page's globals to clean up.
  context.after(() => mirror.destroy());
  setGlobals(context, {
    window: new EventTarget(), document: page,
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame(callback: FrameRequestCallback) { refresh = callback; return 1; },
    cancelAnimationFrame() {},
    createImageBitmap: async () => { decodes += 1; return { width: 200, height: 400, close() {} }; },
  });
  let draws = 0;
  const canvas = {
    width: 0, height: 0, style: {}, hidden: true,
    getContext: () => ({ setTransform() {}, drawImage() { draws += 1; }, rotate() {} }),
  };
  const statuses: string[] = [];
  const ended: (string | null)[] = [];
  const mirror: Mirror = new Mirror({
    connection: connection as never, protocol: { quarterTurns: () => 0 } as never,
    canvas: canvas as never, stage: { dataset: {}, clientWidth: 240, clientHeight: 400 } as never,
    codecPreference: 'mjpeg', keepsEnded: () => keepsEnded, inUse,
    onChange: () => { statuses.push(mirror.status); },
    onEnded: (_, reason) => { ended.push(reason); },
  });
  let captured = 0;
  const send = async (streamId: number) => {
    video.get(streamId)?.({ streamId, keyframe: true, captureTimeUs: ++captured * 33_333, data: new Uint8Array(4) });
    await new Promise((resolve) => setImmediate(resolve));
    const next = refresh;
    refresh = null;
    next?.(performance.now() + 100);
  };
  const shown = mirror.show(device.id, device);
  requests[0].accept();
  await shown;
  await send(1);
  assert.equal(mirror.status, 'live');
  messages.length = statuses.length = ended.length = 0;
  return {
    mirror, requests, canvas, send, statuses, ended, listeners, messages,
    wait: (ms: number) => context.mock.timers.tick(ms),
    stops: () => messages.filter(({ type }) => type === 'stopStream').map(({ streamId }) => streamId),
    counts: () => ({ decodes, draws }),
    setPage(visibilityState: 'visible' | 'hidden') {
      page.visibilityState = visibilityState;
      page.dispatchEvent(new Event('visibilitychange'));
    },
  };
}

test('a device out of view gives its stream back after a while and returns behind its last picture', async (context) => {
  const { mirror, requests, canvas, send, statuses, ended, stops, counts, wait, messages } = await fixture(context);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS - 1);
  await send(1);
  assert.deepEqual(stops(), [], 'the stream goes on until the wait is over');
  assert.deepEqual(counts(), { decodes: 2, draws: 2 });

  wait(1);
  assert.deepEqual(stops(), [1]);
  for (let frame = 0; frame < 20; frame++) await send(1);
  wait(HIDDEN_RELEASE_MS * 6);
  assert.deepEqual(counts(), { decodes: 2, draws: 2 }, 'nothing is decoded or drawn out of view');
  assert.deepEqual(messages.map(({ type }) => type), ['stopStream'], 'the host hears nothing but the end of the stream');
  assert.equal(requests.length, 1);
  assert.equal(mirror.deviceId, device.id);
  assert.equal(canvas.hidden, false, 'the last picture stays up');

  mirror.setInView(true);
  assert.equal(requests.length, 2, 'the stream is asked for at once');
  assert.deepEqual(
    { ...requests[1].options, previewOnly: undefined }, { ...requests[0].options, previewOnly: undefined },
    'the stream is the same as before',
  );
  assert.equal(requests[1].options.previewOnly, true, 'coming back never opens a session');
  assert.equal(mirror.touchTarget, null, 'a touch waits for the current picture');
  assert.equal(mirror.recordingFrame(), null);
  assert.equal(requests[1].accept(), true);
  assert.equal(canvas.hidden, false);
  await send(2);
  assert.deepEqual(counts(), { decodes: 3, draws: 3 });
  assert.deepEqual(new Set(statuses), new Set(['live']), 'the page never says that it is connecting');
  assert.deepEqual(ended, []);
  assert.deepEqual(stops(), [1]);
});

test('a device that is back before the wait is over keeps its stream', async (context) => {
  const { mirror, requests, messages, wait } = await fixture(context);
  for (let pan = 0; pan < 20; pan++) {
    mirror.setInView(false);
    wait(HIDDEN_RELEASE_MS - 1);
    mirror.setInView(true);
    wait(1000);
  }
  assert.deepEqual(messages, []);
  assert.equal(requests.length, 1);
});

test('a device rests until both the page and its place show', async (context) => {
  const { mirror, requests, stops, setPage, wait } = await fixture(context);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS);
  assert.deepEqual(stops(), [1]);
  setPage('hidden');
  setPage('visible');
  assert.equal(requests.length, 1, 'the page shows, but not the device');
  setPage('hidden');
  mirror.setInView(true);
  assert.equal(requests.length, 1, 'the device is in view of a hidden page');
  setPage('visible');
  assert.equal(requests.length, 2);
});

test('a hidden page keeps the last picture for the return', async (context) => {
  const { mirror, requests, canvas, stops, setPage, wait } = await fixture(context);
  setPage('hidden');
  wait(HIDDEN_RELEASE_MS);
  assert.deepEqual(stops(), [1]);
  assert.equal(mirror.status, 'live');
  setPage('visible');
  assert.equal(requests.length, 2);
  assert.equal(canvas.hidden, false);
});

for (const [what, start] of [
  ['a flow that is recorded or replayed', () => holdStream(device.id)],
  ['a shared microphone', (mirror: Mirror) => {
    mirror.setSharingMicrophone(true);
    return () => mirror.setSharingMicrophone(false);
  }],
] as const) {
  test(`${what} keeps the stream until it is over`, async (context) => {
    const { mirror, stops, wait } = await fixture(context);
    const stop = start(mirror);
    context.after(stop);
    mirror.setInView(false);
    wait(HIDDEN_RELEASE_MS * 3);
    assert.deepEqual(stops(), []);
    stop();
    wait(HIDDEN_RELEASE_MS);
    assert.deepEqual(stops(), [1]);
  });
}

test('a touch in progress keeps the stream until it is over', async (context) => {
  let touching = true;
  const { mirror, stops, wait } = await fixture(context, { inUse: () => touching });
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS * 3);
  assert.deepEqual(stops(), []);
  touching = false;
  wait(HIDDEN_RELEASE_MS);
  assert.deepEqual(stops(), [1]);
});

test('a recording keeps the stream until it is over', async (context) => {
  const { mirror, requests, send, stops, wait } = await fixture(context);
  const recording = new AbortController();
  const prepared = mirror.prepareRecording(recording.signal);
  requests[1].accept();
  await send(2);
  assert.equal(await prepared, true);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS * 3);
  assert.deepEqual(stops(), [1], 'only the stream the recording replaced has ended');
  recording.abort();
  wait(HIDDEN_RELEASE_MS);
  assert.deepEqual(stops(), [1, 2]);
});

test('a device an older host would not give back does not rest while the page shows', async (context) => {
  const { mirror, stops, wait } = await fixture(context, { protocolVersion: 14 });
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS * 3);
  assert.deepEqual(stops(), []);
});

test('leaving again before the stream has started rests once more', async (context) => {
  const { mirror, requests, canvas, send, stops, wait } = await fixture(context);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS);
  mirror.setInView(true);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS);
  assert.equal(requests[1].signal.aborted, true);
  mirror.setInView(true);
  assert.equal(requests.length, 3);
  requests[2].accept();
  await send(3);
  assert.deepEqual(stops(), [1]);
  assert.equal(canvas.hidden, false);
  assert.notEqual(mirror.recordingFrame(), null);
});

test('a device that shows its other screen after a rest does not show the old picture as that screen', async (context) => {
  const { mirror, requests, canvas, wait } = await fixture(context);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS);
  mirror.setInView(true);
  assert.equal(requests[1].accept({ pointWidth: 640, pointHeight: 720 }), true);
  assert.equal(canvas.hidden, true);
  assert.equal(mirror.status, 'starting');
  assert.equal(mirror.info?.pointWidth, 640);
});

test('a device the host will not show again ends with the reason', async (context) => {
  const { mirror, requests, canvas, ended, wait } = await fixture(context);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS);
  mirror.setInView(true);
  requests[1].reject(new Error('The device is off.'));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(mirror.status, 'ended');
  assert.equal(mirror.reason, 'The device is off.');
  assert.deepEqual(ended, ['The device is off.']);
  assert.equal(canvas.hidden, true);
});

test('a connection lost during a rest ends the mirror as it does a stream', async (context) => {
  const { mirror, requests, listeners, wait } = await fixture(context);
  mirror.setInView(false);
  wait(HIDDEN_RELEASE_MS);
  listeners.get('disconnected')?.({});
  assert.equal(mirror.status, 'ended');
  assert.equal(mirror.endedByConnection, true);
  mirror.setInView(true);
  assert.equal(requests.length, 1, 'the page starts it again once it is connected');
});

/** A page on a real connection to a host whose messages the test writes. */
async function connectedPage(context: TestContext) {
  const page = { sockets: 0, answers: true, lost: 0 };
  const sent: { type: string; requestId?: number; deviceId?: string; streamId?: number }[] = [];
  const events: Record<string, unknown>[] = [];
  let opened!: () => void;
  const opening = new Promise<void>((resolve) => { opened = resolve; });
  let socket!: Socket;
  class Socket {
    static OPEN = 1;
    readyState = Socket.OPEN;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    onclose?: () => void;
    constructor() { page.sockets += 1; socket = this; opened(); }
    close() {}
  }
  const deliver = (event: Record<string, unknown>) => {
    events.push(event);
    socket.onmessage?.({ data: new ArrayBuffer(0) });
  };
  let refreshes: FrameRequestCallback[] = [];
  setGlobals(context, {
    WebSocket: Socket, location: { protocol: 'https:', host: 'example.com' },
    window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame: (callback: FrameRequestCallback) => refreshes.push(callback), cancelAnimationFrame() {},
    createImageBitmap: async () => ({ width: 200, height: 400, close() {} }),
  });
  context.mock.method(globalThis, 'fetch', async () => ({
    ok: true, json: async () => ({ hostId: 'test-host', versions: { min: 1, max: 15 } }),
  }) as unknown as Response);
  const client = {
    send: (message: { type: string }) => sent.push(message), receive: () => events.splice(0),
    takeOutgoing: () => new Uint8Array(), free() {}, sendFeedback() {}, roundTripMs: () => 5,
    hostToClientUs: () => (performance.timeOrigin + performance.now()) * 1000,
    frameDisplayed() {}, frameSkipped() {}, framesDiscarded() {}, frameDropped() {},
    ping() { if (page.answers) queueMicrotask(() => deliver({ type: 'pong' })); },
  };
  const protocol = { Client: { connect: () => client }, protocolVersion: () => 15, quarterTurns: () => 0 };
  const connection = new Connection(protocol as never, { host: () => ({ hostId: 'test-host' }), renameHost() {} } as never);
  connection.on('disconnected', () => { page.lost += 1; });
  connection.start();
  await opening;
  context.mock.timers.enable({ apis: ['setTimeout'] });
  deliver({ type: 'established', version: 15 });
  const starts = (deviceId = device.id) => sent.filter((message) => message.type === 'startStream' && message.deviceId === deviceId);
  return {
    page, sent, connection, starts,
    mirror: () => new Mirror({
      connection, protocol: protocol as never, codecPreference: 'mjpeg', keepsEnded: () => true,
      canvas: {
        width: 0, height: 0, style: {}, hidden: true,
        getContext: () => ({ setTransform() {}, drawImage() {}, rotate() {} }),
      } as never,
      stage: { dataset: {}, clientWidth: 240, clientHeight: 400 } as never,
    }),
    /** Sends a picture of the stream and draws it. */
    async picture(streamId: number) {
      deliver({
        type: 'videoFrame', streamId, keyframe: true, captureTimeUs: streamId * 33_333,
        parameterSets: [], data: new Uint8Array(4),
      });
      await new Promise((resolve) => setImmediate(resolve));
      const callbacks = refreshes;
      refreshes = [];
      for (const callback of callbacks) callback(performance.now() + 100);
    },
    /** Answers the latest request for a stream of the device. */
    answer(streamId: number, deviceId = device.id) {
      deliver({
        type: 'reply', requestId: starts(deviceId).at(-1)!.requestId,
        result: {
          type: 'streamStarted',
          info: {
            streamId, deviceId, codec: 'mjpeg', orientation: 'portrait',
            width: 200, height: 400, pointWidth: 360, pointHeight: 720,
          },
        },
      });
    },
    /** Loses the connection and lets the page connect again. */
    async reconnect() {
      const sockets = page.sockets;
      socket.onclose!();
      for (let turn = 0; turn < 50 && page.sockets === sockets; turn++) {
        context.mock.timers.tick(100);
        await new Promise((resolve) => setImmediate(resolve));
      }
      assert.equal(page.sockets, sockets + 1);
      deliver({ type: 'established', version: 15 });
    },
    async seconds(count: number) {
      for (let step = 0; step < count * 10; step++) {
        context.mock.timers.tick(100);
        await Promise.resolve();
      }
    },
  };
}

for (const rests of [true, false]) {
  test(`a quiet link ${rests ? 'does not drop' : 'drops'} the connection of a device that ${rests ? 'rests' : 'streams'}`, async (context) => {
    const { page, sent, connection, answer, seconds, ...made } = await connectedPage(context);
    const mirror = made.mirror();
    const shown = mirror.show(device.id, device);
    answer(1);
    await shown;
    sent.length = 0;
    if (rests) mirror.setInView(false);
    await seconds(HIDDEN_RELEASE_MS / 1000 + 5);
    page.answers = false;
    await seconds(6);
    assert.equal(page.lost, rests ? 0 : 1);
    if (rests) {
      page.answers = true;
      await seconds(60);
      assert.equal(page.lost, 0);
      assert.equal(page.sockets, 1);
      assert.deepEqual(sent.map(({ type }) => type), ['stopStream'], 'no session is ended, held longer or taken over');
    }
    mirror.destroy();
    connection.leave();
  });
}

const slow = { ...device, id: 'DEV-2', name: 'Slow iPhone' } as Device;

for (const [what, leave] of [
  ['is taken off the canvas', (mirror: Mirror) => mirror.destroy()],
  ['rests too', () => {}],
] as const) {
  for (const pictured of [true, false]) {
    test(`a device ${pictured ? 'with' : 'without'} a picture comes back while another one, slow to start, ${what}`, async (context) => {
      const { sent, connection, answer, picture, seconds, starts, ...made } = await connectedPage(context);
      const mirror = made.mirror();
      const shown = mirror.show(device.id, device);
      answer(1);
      await shown;
      if (pictured) await picture(1);
      const status = pictured ? 'live' : 'starting';
      assert.equal(mirror.status, status);
      const other = made.mirror();
      void other.show(slow.id, slow);
      mirror.setInView(false);
      other.setInView(false);
      await seconds(HIDDEN_RELEASE_MS / 1000);
      leave(other);
      mirror.setInView(true);
      await seconds(1);
      assert.equal(mirror.status, status);
      assert.equal(starts(slow.id).length, 1);
      assert.equal(starts().length, 2, 'the host has not answered for the other device, and this one is in view');
      answer(2);
      await seconds(1);
      assert.equal(mirror.streamId, 2);

      // The answer that nobody waits for any more ends that stream, and only that one.
      answer(3, slow.id);
      await seconds(1);
      assert.deepEqual(sent.filter(({ type }) => type === 'stopStream').map(({ streamId }) => streamId), [1, 3]);
      other.destroy();
      mirror.destroy();
      connection.leave();
    });
  }
}

test('devices that come back never ask for more streams at once than the host starts', async (context) => {
  const { connection, answer, picture, seconds, sent, ...made } = await connectedPage(context);
  const ids = Array.from({ length: 9 }, (_, index) => `DEV-${index + 1}`);
  const mirrors = ids.map(() => made.mirror());
  const shown = mirrors.map((mirror, index) => mirror.show(ids[index], { ...device, id: ids[index] }));
  ids.forEach((id, index) => answer(index + 1, id));
  await Promise.all(shown);
  for (const index of ids.keys()) await picture(index + 1);
  assert.ok(mirrors.every(({ status }) => status === 'live'));
  const others = ['SLOW-1', 'SLOW-2'].map((id) => {
    const mirror = made.mirror();
    void mirror.show(id, { ...device, id });
    return mirror;
  });
  for (const mirror of mirrors) mirror.setInView(false);
  await seconds(HIDDEN_RELEASE_MS / 1000);
  for (const mirror of others) mirror.destroy();
  sent.length = 0;
  for (const mirror of mirrors) mirror.setInView(true);
  await seconds(1);
  const asked = () => sent.filter(({ type }) => type === 'startStream').map(({ deviceId }) => deviceId);
  assert.deepEqual(asked(), ids.slice(0, 7), 'the two slow ones take two of the nine places');
  answer(21, ids[0]);
  await seconds(1);
  assert.deepEqual(asked(), ids.slice(0, 8));
  answer(22, ids[1]);
  await seconds(1);
  assert.deepEqual(asked(), ids);
  for (const mirror of mirrors) mirror.destroy();
  connection.leave();
});

for (const [what, slowIds] of [
  ['a place', Array.from({ length: 9 }, (_, index) => `SLOW-${index + 1}`)],
  ['its own abandoned start', []],
] as const) {
  test(`a device that waits for ${what} stops waiting when the connection is lost`, async (context) => {
    const { page, connection, answer, seconds, starts, reconnect, ...made } = await connectedPage(context);
    const mirror = made.mirror();
    const shown = mirror.show(device.id, device);
    answer(1);
    await shown;
    mirror.setInView(false);
    await seconds(HIDDEN_RELEASE_MS / 1000);
    const others = slowIds.map((id) => {
      const other = made.mirror();
      void other.show(id, { ...device, id });
      return other;
    });
    mirror.setInView(true);
    if (!slowIds.length) {
      mirror.setInView(false);
      await seconds(HIDDEN_RELEASE_MS / 1000);
      mirror.setInView(true);
    }
    await seconds(1);
    const asked = starts().length;
    assert.equal(asked, slowIds.length ? 1 : 2, 'the last return still waits');

    await reconnect();
    await seconds(5);
    assert.equal(page.lost, 1);
    assert.equal(mirror.status, 'ended');
    assert.equal(mirror.endedByConnection, true);
    assert.equal(starts().length, asked, 'neither the lost connection nor the next one is asked');

    // The page shows the device again on the new connection, with nothing left to wait for.
    const again = mirror.show(device.id, device);
    assert.equal(starts().length, asked + 1);
    answer(1);
    await again;
    assert.equal(mirror.streamId, 1);
    for (const other of others) other.destroy();
    mirror.destroy();
    connection.leave();
  });
}

test('a device that leaves and comes back twice while it starts asks for one stream at a time', async (context) => {
  const { connection, answer, seconds, starts, ...made } = await connectedPage(context);
  const mirror = made.mirror();
  const shown = mirror.show(device.id, device);
  answer(1);
  await shown;
  for (let visit = 0; visit < 2; visit++) {
    mirror.setInView(false);
    await seconds(HIDDEN_RELEASE_MS / 1000);
    mirror.setInView(true);
    await seconds(1);
  }
  assert.equal(starts().length, 2, 'the second return waits for the answer to the first');
  answer(2);
  await seconds(1);
  assert.equal(starts().length, 3);
  answer(3);
  await seconds(1);
  assert.equal(mirror.streamId, 3);
  mirror.destroy();
  connection.leave();
});

test('the area a device is watched in reaches past its edges', (context) => {
  type Report = (entries: { isIntersecting: boolean }[]) => void;
  const observers: { options: IntersectionObserverInit; report: Report; watched: unknown[] }[] = [];
  setGlobals(context, {
    IntersectionObserver: class {
      watched: unknown[] = [];
      report: Report;
      options: IntersectionObserverInit;
      constructor(report: Report, options: IntersectionObserverInit) {
        this.report = report;
        this.options = options;
        observers.push(this);
      }
      observe(element: unknown) { this.watched.push(element); }
      disconnect() { this.watched = []; }
    },
  });
  const seen: boolean[] = [];
  const area = {} as Element;
  const stage = {} as Element;
  const stop = watchInView(stage, area, (inView) => seen.push(inView));
  assert.equal(observers[0].options.root, area);
  assert.ok(parseInt(String(observers[0].options.rootMargin), 10) > 0);
  assert.deepEqual(observers[0].watched, [stage]);
  observers[0].report([{ isIntersecting: false }, { isIntersecting: true }]);
  observers[0].report([{ isIntersecting: false }]);
  assert.deepEqual(seen, [true, false]);
  stop();
  assert.deepEqual(observers[0].watched, []);
});
