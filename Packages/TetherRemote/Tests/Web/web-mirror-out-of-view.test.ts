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

for (const rests of [true, false]) {
  test(`a quiet link ${rests ? 'does not drop' : 'drops'} the connection of a device that ${rests ? 'rests' : 'streams'}`, async (context) => {
    let sockets = 0;
    let answers = true;
    const sent: { type: string }[] = [];
    const events: Record<string, unknown>[] = [];
    let opened!: (socket: Socket) => void;
    const opening = new Promise<Socket>((resolve) => { opened = resolve; });
    class Socket {
      static OPEN = 1;
      readyState = Socket.OPEN;
      onmessage?: (event: { data: ArrayBuffer }) => void;
      constructor() { sockets += 1; opened(this); }
      close() {}
    }
    const deliver = (event: Record<string, unknown>) => {
      events.push(event);
      socket.onmessage?.({ data: new ArrayBuffer(0) });
    };
    setGlobals(context, {
      WebSocket: Socket, location: { protocol: 'https:', host: 'example.com' },
      window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
      ResizeObserver: class { observe() {} disconnect() {} },
      requestAnimationFrame: () => 0, cancelAnimationFrame() {},
    });
    context.mock.method(globalThis, 'fetch', async () => ({
      ok: true, json: async () => ({ hostId: 'test-host', versions: { min: 1, max: 15 } }),
    }) as unknown as Response);
    const client = {
      send: (message: { type: string }) => sent.push(message), receive: () => events.splice(0),
      takeOutgoing: () => new Uint8Array(), free() {}, sendFeedback() {}, roundTripMs: () => 5,
      ping() { if (answers) queueMicrotask(() => deliver({ type: 'pong' })); },
    };
    const protocol = { Client: { connect: () => client }, protocolVersion: () => 15, quarterTurns: () => 0 };
    const connection = new Connection(protocol as never, { host: () => ({ hostId: 'test-host' }), renameHost() {} } as never);
    let lost = 0;
    connection.on('disconnected', () => { lost += 1; });
    connection.start();
    const socket = await opening;
    context.mock.timers.enable({ apis: ['setTimeout'] });
    const seconds = async (count: number) => {
      for (let step = 0; step < count * 10; step++) {
        context.mock.timers.tick(100);
        await Promise.resolve();
      }
    };
    deliver({ type: 'established', version: 15 });
    const mirror = new Mirror({
      connection, protocol: protocol as never, codecPreference: 'mjpeg', keepsEnded: () => true,
      canvas: { getContext: () => null, style: {}, hidden: true } as never,
      stage: { dataset: {}, clientWidth: 240, clientHeight: 400 } as never,
    });
    const shown = mirror.show(device.id, device);
    const request = sent.find(({ type }) => type === 'startStream') as unknown as { requestId: number };
    deliver({
      type: 'reply', requestId: request.requestId,
      result: {
        type: 'streamStarted',
        info: {
          streamId: 1, deviceId: device.id, codec: 'mjpeg', orientation: 'portrait',
          width: 200, height: 400, pointWidth: 360, pointHeight: 720,
        },
      },
    });
    await shown;
    sent.length = 0;
    if (rests) mirror.setInView(false);
    await seconds(HIDDEN_RELEASE_MS / 1000 + 5);
    answers = false;
    await seconds(6);
    assert.equal(lost, rests ? 0 : 1);
    if (rests) {
      answers = true;
      await seconds(60);
      assert.equal(lost, 0);
      assert.equal(sockets, 1);
      assert.deepEqual(sent.map(({ type }) => type), ['stopStream'], 'no session is ended, held longer or taken over');
    }
    mirror.destroy();
    connection.leave();
  });
}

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
