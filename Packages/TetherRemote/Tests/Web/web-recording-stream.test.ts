import assert from 'node:assert/strict';
import test, { type TestContext } from 'node:test';
import { Mirror } from '../../Web/src/lib/mirror.ts';
import type { Device, StreamInfo } from '../../Web/src/types.ts';

async function fixture(context: TestContext, platform: Device['platform'] = 'ios', limit?: number, link = 'local') {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const events = new Map<string, (event: object) => void>();
  const requests: { longSide: number; fps: number; signal: AbortSignal; accept: () => boolean; reject: (error: Error) => void }[] = [];
  const stops: number[] = [];
  const device = { id: 'test', platform, name: 'Test Phone', kind: 'simulator', state: 'booted', canBoot: true } as Device;
  const connection = {
    protocolVersion: 5,
    isConnected: true,
    config: { fleetHub: link !== 'direct', fleetVideoLink: link, streamSizes: platform === 'android' ? { android: limit, ios: 600 } : { ios: limit } },
    transit: 0,
    hostTimeToPageMs() { return performance.now() - this.transit; },
    roundTripMs() { return 40; },
    onVideoFrame(streamId: number, callback: (event: object) => void) {
      return this.on(`videoFrame-${streamId}`, callback);
    },
    on(name: string, callback: (event: object) => void) {
      events.set(name, callback);
      return () => events.delete(name);
    },
    startStream(options: { maxLongSide: number; maxFps: number }, signal: AbortSignal, started: (info: StreamInfo) => boolean) {
      const longSide = options.maxLongSide;
      const height = Math.min(longSide || 2880, 2880);
      const streamId = requests.length + 1;
      return new Promise<void>((resolve, reject) => {
        requests.push({
          longSide, fps: options.maxFps, signal, reject,
          accept() {
            const accepted = started({
              streamId, deviceId: device.id, codec: 'mjpeg', orientation: 'portrait',
              width: height / 2, height, pointWidth: 360, pointHeight: 720,
            } as StreamInfo);
            resolve();
            return accepted;
          },
        });
      });
    },
    send(message: {type: string; streamId: number}) {
      if (message.type === 'stopStream') stops.push(message.streamId);
    },
    frameDisplayed() {}, frameSkipped() {}, framesDiscarded() {},
  };
  let bitmap = { width: 0, height: 0 };
  let refresh: FrameRequestCallback | null = null;
  const globals = {
    window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame(callback: FrameRequestCallback) { refresh = callback; return 1; },
    cancelAnimationFrame() {},
    createImageBitmap: async () => ({ ...bitmap, close() {} }),
  };
  let mirror: Mirror;
  context.after(() => mirror?.destroy());
  for (const [key, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true });
    context.after(() => {
      if (original) Object.defineProperty(globalThis, key, original);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  const canvas = {
    width: 0, height: 0, style: {}, hidden: true,
    getContext: () => ({ setTransform() {}, drawImage() {}, rotate() {} }),
  };
  const stage = { dataset: {}, clientWidth: 240, clientHeight: 400 };
  mirror = new Mirror({
    connection: connection as never, protocol: { quarterTurns: () => 0 } as never,
    canvas: canvas as never, stage: stage as never, codecPreference: 'mjpeg',
  });
  let timestamp = 0;
  const draw = async (streamId: number, height: number, width = height / 2) => {
    bitmap = { width, height };
    events.get(`videoFrame-${streamId}`)?.({ streamId, keyframe: true, captureTimeUs: ++timestamp * 33_333, data: new Uint8Array(4) });
    await new Promise(resolve => setImmediate(resolve));
    const next = refresh;
    refresh = null;
    next?.(performance.now() + 100);
    await Promise.resolve();
  };
  const shown = mirror.show(device.id, device);
  requests[0].accept();
  await shown;
  await draw(1, requests[0].longSide);
  assert.equal(mirror.status, 'live');
  return { mirror, requests, draw, stops, canvas, stage, events, connection };
}

test('Fleet backs off during sustained delay, locks recording quality and restores the previous limit', async context => {
  let now = 0;
  context.mock.method(performance, 'now', () => now);
  const { requests, draw, stops, mirror, connection } = await fixture(context, 'android', 400);
  connection.transit = 300;
  async function send(streamId: number, count: number) {
    for (let frame = 0; frame < count; frame++) {
      now += 100;
      await draw(streamId, 400);
    }
  }
  await send(1, 31);
  assert.equal(requests[1].fps, 24);
  await send(1, 50);
  assert.equal(requests.length, 2);
  requests[1].accept();
  await send(2, 1);
  const recording = new AbortController();
  const prepared = mirror.prepareRecording(recording.signal);
  assert.equal(requests[2].fps, 60);
  assert.equal(requests[2].longSide, 400);
  requests[2].accept();
  await send(3, 60);
  assert.equal(await prepared, true);
  assert.equal(requests.length, 3);
  recording.abort();
  assert.equal(requests[3].fps, 24);
  requests[3].accept();
  connection.transit = 10;
  await send(4, 110);
  assert.equal(requests[4].fps, 60);
  assert.deepEqual(stops, [1, 2, 3]);
});

test('hidden tabs discard pressure samples and start fresh on return', async context => {
  let now = 0;
  context.mock.method(performance, 'now', () => now);
  const { requests, draw, connection } = await fixture(context);
  connection.transit = 300;
  for (let frame = 0; frame < 110; frame++) {
    if (frame === 25 || frame === 75) {
      Object.assign(document, { visibilityState: frame === 25 ? 'hidden' : 'visible' });
      document.dispatchEvent(new Event('visibilitychange'));
    }
    now += 100;
    await draw(1, 400);
    if (frame < 105) assert.equal(requests.length, 1);
  }
  assert.equal(requests[1].fps, 24);
});

test('a refused downgrade keeps painting the live stream and retries the same step after cooldown', async context => {
  let now = 0;
  context.mock.method(performance, 'now', () => now);
  const { requests, draw, stops, connection, mirror, canvas } = await fixture(context);
  connection.transit = 300;
  for (let frame = 0; frame < 215; frame++) {
    now += 100;
    await draw(1, 400);
    if (frame === 30) {
      requests[1].reject(new Error('Busy'));
      await new Promise(resolve => setImmediate(resolve));
    }
    if (frame >= 30 && frame < 210) assert.equal(requests.length, 2);
    assert.equal(mirror.status, 'live');
    assert.equal(canvas.hidden, false);
  }
  assert.deepEqual(requests.map(request => request.fps), [60, 24, 24]);
  assert.deepEqual(stops, []);
});

test('direct mirrors never change quality under fleet pressure', async context => {
  let now = 0;
  context.mock.method(performance, 'now', () => now);
  const { requests, draw, connection } = await fixture(context, 'ios', undefined, 'direct');
  connection.transit = 500;
  for (let frame = 0; frame < 100; frame++) {
    now += 100;
    await draw(1, 400);
  }
  assert.equal(requests.length, 1);
});

test('native recording waits for the replacement stream to paint, ignores zoom and restores the latest layout', async context => {
  const { mirror, requests, canvas, stops, draw, stage } = await fixture(context);
  const controller = new AbortController();
  let ready = false;
  const prepared = mirror.prepareRecording(controller.signal).then(result => { ready = result; });
  assert.deepEqual(requests.map(request => request.longSide), [400, 0]);
  await draw(1, 400);
  assert.equal(ready, false);
  assert.equal(requests[1].accept(), true);
  await draw(1, 400);
  await draw(2, 1440, 2880);
  assert.equal(ready, false);
  assert.equal(canvas.height, 400);
  await draw(2, 2880);
  await prepared;
  assert.equal(ready, true);
  assert.equal(canvas.height, 2880);
  assert.deepEqual(stops, [1]);
  stage.clientWidth = 500;
  stage.clientHeight = 840;
  mirror.layout();
  context.mock.timers.tick(1000);
  assert.equal(requests.length, 2);
  controller.abort();
  assert.ok(requests[2].longSide > 400 && requests[2].longSide <= 840);
  requests[2].accept();
  assert.deepEqual(stops, [1, 2]);
});

test('a late adaptive replacement cannot steal a recording and cancelling returns to the current picture', async context => {
  const { mirror, requests, stage, canvas, stops } = await fixture(context);
  stage.clientWidth = 700;
  stage.clientHeight = 1000;
  mirror.layout();
  context.mock.timers.tick(500);
  const controller = new AbortController();
  const prepared = mirror.prepareRecording(controller.signal);
  assert.equal(requests[1].signal.aborted, true);
  assert.equal(requests[1].accept(), false);
  assert.equal(requests[2].longSide, 0);
  controller.abort();
  await assert.rejects(prepared, { name: 'AbortError' });
  assert.equal(requests[2].signal.aborted, true);
  assert.equal(requests[2].accept(), false);
  assert.equal(requests[3].longSide, requests[1].longSide);
  assert.equal(canvas.height, 400);
  assert.deepEqual(stops, []);
});

test('iPad records at the operator limit and a capped static picture never waits for a new frame', async context => {
  const { mirror, requests, draw, canvas } = await fixture(context, 'ipadOs', 1200);
  const controller = new AbortController();
  const prepared = mirror.prepareRecording(controller.signal);
  assert.equal(requests[1].longSide, 1200);
  requests[1].accept();
  await draw(2, 1200);
  assert.equal(await prepared, true);
  assert.equal(canvas.height, 1200);
  controller.abort();
  const retry = new AbortController();
  assert.equal(await mirror.prepareRecording(retry.signal), true);
  assert.equal(requests[2].signal.aborted, true);
  assert.equal(requests.length, 3);
  retry.abort();
});

test('failed upgrades leave the working stream in place and disconnects reject preparation', async context => {
  const { mirror, requests, events } = await fixture(context);
  const controller = new AbortController();
  const prepared = mirror.prepareRecording(controller.signal);
  requests[1].reject(new Error('Device no longer available'));
  await assert.rejects(prepared, /no longer available/);
  controller.abort();
  assert.equal(mirror.streamId, 1);
  const retry = new AbortController();
  const pending = mirror.prepareRecording(retry.signal);
  requests.at(-1)!.accept();
  events.get('disconnected')!({});
  await assert.rejects(pending, /connection.*lost/);
  retry.abort();
  assert.equal(mirror.status, 'ended');
  assert.equal(mirror.recordingFrame(), null);
});

for (const [link, limit, expected] of [
  ['local', undefined, 4096], ['external', undefined, 1000], ['lan', undefined, 1280],
  ['local', 1600, 1600], ['external', 0, 4096], ['local', 8192, 4096],
] as const) {
  test(`Android recording respects ${link} and operator size ${limit} before restoring adaptive sizing`, async context => {
    const { mirror, requests, draw, canvas, stops } = await fixture(context, 'android', limit, link);
    const controller = new AbortController();
    const pending = mirror.prepareRecording(controller.signal);
    assert.deepEqual(requests.map(request => request.longSide), [400, expected]);
    requests[1].accept();
    const height = Math.min(2880, expected);
    await draw(2, height);
    assert.equal(await pending, true);
    assert.equal(canvas.height, height);
    assert.equal(mirror.recordingFrame()?.image.height, height);
    controller.abort();
    assert.ok(requests[2].longSide <= 400);
    requests[2].accept();
    assert.deepEqual(stops, [1, 2]);
  });
}

test('Android cancellation before the first sharp frame rejects late stream replacements', async context => {
  const { mirror, requests, canvas } = await fixture(context, 'android');
  const controller = new AbortController();
  const pending = mirror.prepareRecording(controller.signal);
  controller.abort();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.equal(requests[1].accept(), false);
  assert.equal(canvas.height, 400);
  assert.equal(mirror.streamId, 1);
});
