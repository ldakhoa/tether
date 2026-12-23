import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import { GRID_PREVIEW, gridPage } from '../../Web/src/lib/grid.ts';
import { holdStream, restartOver } from '../../Web/src/lib/streamHold.ts';
import type { Device } from '../../Web/src/types.ts';

class Decoder {
  static instances: Decoder[] = [];
  state = 'unconfigured';
  decodeQueueSize = 0;
  chunks = [];
  output;

  constructor({ output }) {
    this.output = output;
    Decoder.instances.push(this);
  }

  configure() { this.state = 'configured'; }
  decode(chunk) { this.chunks.push(chunk); }
  close() { this.state = 'closed'; }

  deliver(close = () => {}, displayWidth = 100, displayHeight = 200) {
    const { timestamp } = this.chunks.shift();
    this.output({ timestamp, displayWidth, displayHeight, close });
  }
}

Object.assign(globalThis, {
  VideoDecoder: Decoder,
  EncodedVideoChunk: class {
    constructor(fields) { Object.assign(this, fields); }
  },
});
const { Mirror } = await import('../../Web/src/lib/mirror.ts');

function device(index: number, state: Device['state'] = 'booted'): Device {
  return {
    id: `test-device-${index}`, name: `Test Device ${index}`, kind: 'simulator',
    platform: 'ios', state, canBoot: true,
  };
}

test('only booted devices fill pages, by name whatever order they arrive in, four to a page', () => {
  const booted = Array.from({ length: 10 }, (_, index) => device(index));
  const devices = [...booted.slice(3), device(10, 'shutdown'), device(11, 'booting'), ...booted.slice(0, 3)];
  assert.deepEqual(gridPage(devices, 0), { page: 0, pageCount: 3, devices: booted.slice(0, 4) });
  assert.deepEqual(gridPage(devices, 1), { page: 1, pageCount: 3, devices: booted.slice(4, 8) });
  assert.deepEqual(gridPage(devices, 2), { page: 2, pageCount: 3, devices: booted.slice(8) });
});

test('paging clamps when a page disappears and has an empty state without booted devices', () => {
  const booted = [device(0), device(1), device(2), device(3)];
  assert.deepEqual(gridPage(booted, 2), { page: 0, pageCount: 1, devices: booted });
  assert.deepEqual(gridPage(booted, -1), gridPage(booted, 0));
  assert.deepEqual(gridPage([device(0, 'shutdown')], 1), { page: 0, pageCount: 1, devices: [] });
});

async function session(t) {
  Decoder.instances = [];
  const sent = [];
  const events = [];
  const frames = new Map<number, (time: number) => void>();
  let nextFrame = 0;
  let opened;
  const opening = new Promise((resolve) => { opened = resolve; });
  class Socket {
    static OPEN = 1;
    readyState = Socket.OPEN;
    onmessage;

    constructor() { opened(this); }
    close() {}
  }
  Object.assign(globalThis, {
    WebSocket: Socket,
    location: { protocol: 'https:', host: 'example.com' },
    window: new EventTarget(),
    document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame: (callback) => { frames.set(++nextFrame, callback); return nextFrame; },
    cancelAnimationFrame: (id) => frames.delete(id),
  });
  t.mock.method(globalThis, 'fetch', async () => ({
    ok: true,
    json: async () => ({ hostId: 'test-host', versions: { min: 1, max: 4 } }),
  }));
  const client = {
    send: (message) => sent.push(message),
    receive: () => events.splice(0),
    takeOutgoing: () => new Uint8Array(),
    free() {},
    frameDisplayed() {},
    hostToClientUs() { return undefined; },
    frameSkipped() {},
  };
  const protocol = {
    Client: { connect: () => client },
    protocolVersion: () => 4,
    quarterTurns: () => 0,
    decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }),
  };
  const connection = new Connection(protocol, {
    host: () => ({ hostId: 'test-host' }),
    renameHost() {},
  });
  t.after(() => connection.leave());
  connection.start();
  const socket = await opening;
  const deliver = (...batch) => {
    events.push(...batch);
    socket.onmessage({ data: new ArrayBuffer(0) });
  };
  deliver({ type: 'established', version: 4 });

  const tile = (preview = true, stageId = '', keepsEnded?: () => boolean, onEnded?: (deviceId: string, reason: string | null) => void, inUse?: () => boolean) => {
    const changes = [];
    const context = { setTransform() {}, rotate() {}, drawImage() {} };
    const canvas = { getContext: () => context, style: {}, hidden: true };
    const mirror = new Mirror({
      connection, protocol, canvas, stage: { id: stageId, dataset: {}, clientWidth: 300, clientHeight: 400 },
      preview: preview ? GRID_PREVIEW : undefined,
      keepsEnded,
      inUse,
      onEnded,
      onChange: () => {
        if (changes.at(-1) !== mirror.status) changes.push(mirror.status);
      },
    });
    t.after(() => mirror.destroy());
    return { mirror, canvas, changes };
  };
  return {
    sent, socket, frames, deliver, tile, connection,
    requests: () => sent.filter((message) => message.type === 'startStream'),
    refresh: (timestamp = performance.now() + 50) => {
      const callbacks = [...frames.values()];
      frames.clear();
      for (const callback of callbacks) callback(timestamp);
    },
  };
}

function started(request, streamId) {
  return {
    type: 'reply', requestId: request.requestId,
    result: {
      type: 'streamStarted',
      info: {
        streamId, deviceId: request.deviceId, orientation: 'portrait',
        width: 100, height: 200, pointWidth: 100, pointHeight: 200,
      },
    },
  };
}

function frame(streamId) {
  return {
    type: 'videoFrame', streamId, keyframe: true, captureTimeUs: streamId * 1000,
    parameterSets: [new Uint8Array([1])], data: new Uint8Array([1, 2, 3]),
  };
}

test('fleet limits hold through previews, resizing and replacing a stream at a different frame rate', async (context) => {
  const browser = await session(context);
  Object.assign(browser.connection.config, { fleetHub: true, fleetVideoLink: 'external', streamSizes: { ios: 480 } });
  const preview = browser.tile();
  const phone = device(0);
  const opening = preview.mirror.show(phone.id, phone);
  const first = browser.requests()[0];
  assert.equal(first.maxLongSide, 480);
  browser.deliver(started(first, 1));
  await opening;
  preview.mirror.destroy();

  context.mock.timers.enable({ apis: ['setTimeout'] });
  const { mirror } = browser.tile(false);
  const tablet = { ...device(1), platform: 'android' };
  const focusing = mirror.show(tablet.id, tablet);
  const initial = browser.requests()[1];
  assert.equal(initial.maxLongSide, 400);
  const reply = started(initial, 2);
  Object.assign(reply.result.info, { width: 200, height: 400 });
  browser.deliver(reply, frame(2));
  await focusing;
  Decoder.instances.at(-1).deliver();
  browser.refresh();
  mirror.layout();
  mirror.setDisplayScale(6);
  context.mock.timers.tick(500);
  const larger = browser.requests()[2];
  assert.equal(larger.maxLongSide, 1000);
  const resized = started(larger, 3);
  Object.assign(resized.result.info, { width: 500, height: 1000 });
  browser.deliver(resized);
  await Promise.resolve();
  await Promise.resolve();
  mirror.setDisplayScale(8);
  context.mock.timers.tick(500);
  assert.equal(browser.requests().length, 3);
  // Three consecutive seconds of slow decoding lower Fleet FPS without changing size.
  let now = performance.now();
  context.mock.method(performance, 'now', () => now);
  for (let i = 0; i < 18 && browser.requests().length === 3; i++) {
    browser.deliver({ ...frame(3), captureTimeUs: (i + 1) * 200_000 });
    now += 65;
    Decoder.instances.at(-1).deliver(undefined, 500, 1000);
    browser.refresh();
    now += 135;
  }
  context.mock.timers.tick(500);
  const slower = browser.requests()[3];
  assert.equal(slower.maxLongSide, 1000);
  assert.equal(slower.maxFps, 24);
  browser.deliver(started(slower, 4));
});

test('reversing a zoom keeps the decoder while a settled zoom requests the sharper size', async (t) => {
  const f = await session(t);
  const { mirror } = f.tile(false, 'stage');
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const opening = mirror.show('phone');
  const reply = started(f.requests()[0], 1);
  Object.assign(reply.result.info, { width: 200, height: 400 });
  f.deliver(reply, frame(1));
  await opening;
  Decoder.instances[0].deliver();
  f.refresh();
  const advance = (ms: number) => {
    for (let n = 0; n < ms; n += 10) t.mock.timers.tick(10);
  };
  mirror.zoomIn();
  advance(500);
  mirror.zoomOut();
  advance(800);
  assert.equal(f.requests().length, 1);
  assert.equal(Decoder.instances[0].state, 'configured');
  mirror.zoomIn();
  advance(800);
  assert.equal(f.requests().length, 2);
  assert.ok(f.requests()[1].maxLongSide > 400);
});

test('a stream a little off the size shown is asked for again once nothing moves, and drawn pixel for pixel', async (t) => {
  const f = await session(t);
  Object.assign(globalThis, { devicePixelRatio: 2 });
  t.after(() => { Reflect.deleteProperty(globalThis, 'devicePixelRatio'); });
  let clock = performance.now();
  t.mock.method(performance, 'now', () => clock);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const advance = (ms: number) => {
    for (let n = 0; n < ms; n += 10) {
      clock += 10;
      t.mock.timers.tick(10);
    }
  };
  const answer = (index: number, width: number, height: number) => {
    const reply = started(f.requests()[index], index + 1);
    Object.assign(reply.result.info, { width, height, pointWidth: 99 });
    f.deliver(reply, frame(index + 1));
  };
  const { mirror, canvas } = f.tile(false, 'stage');
  const opening = mirror.show('phone');
  assert.equal(f.requests()[0].maxLongSide, 800);
  answer(0, 396, 800);
  await opening;
  Decoder.instances[0].deliver(undefined, 396, 800);
  f.refresh();
  // The screen is laid out 186.12 by 376 CSS pixels: 372.24 by 752 of the display's.
  assert.ok(Math.abs(Number.parseFloat(canvas.style.width) - 186.12) < 1e-9);

  // A gesture that goes on is not interrupted by a new stream.
  for (let n = 0; n < 5; n += 1) {
    mirror.inputSent();
    advance(700);
  }
  assert.equal(f.requests().length, 1);
  advance(1800);
  assert.equal(f.requests().length, 2);
  assert.equal(f.requests()[1].maxLongSide, 752);

  answer(1, 372, 752);
  await Promise.resolve();
  Decoder.instances.at(-1).deliver(undefined, 372, 752);
  f.refresh();
  assert.equal(canvas.width, 372);
  assert.deepEqual([canvas.style.left, canvas.style.top, canvas.style.width, canvas.style.height],
    ['57px', '12px', '186px', '376px']);
  advance(5000);
  assert.equal(f.requests().length, 2);
});

test('a stream is not asked for again only for sharpness while something goes on with the one there is', async (t) => {
  const f = await session(t);
  Object.assign(globalThis, { devicePixelRatio: 2 });
  t.after(() => { Reflect.deleteProperty(globalThis, 'devicePixelRatio'); });
  let clock = performance.now();
  t.mock.method(performance, 'now', () => clock);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const advance = async (ms: number) => {
    for (let n = 0; n < ms; n += 10) {
      clock += 10;
      t.mock.timers.tick(10);
    }
    for (let n = 0; n < 10; n += 1) await Promise.resolve();
  };
  const answer = (index: number, width: number, height: number) => {
    const reply = started(f.requests()[index], index + 1);
    Object.assign(reply.result.info, { width, height, pointWidth: 99 });
    f.deliver(reply, frame(index + 1));
  };
  const stopped = () => f.sent.filter((message) => message.type === 'stopStream').map((message) => message.streamId);
  let inUse = true;
  const { mirror } = f.tile(false, 'stage', undefined, undefined, () => inUse);
  const opening = mirror.show('phone');
  answer(0, 396, 800);
  await opening;
  Decoder.instances[0].deliver(undefined, 396, 800);
  f.refresh();

  // A finger rests on the screen: it went down once, and nothing is sent while it does not move.
  mirror.inputSent();
  await advance(10_000);
  assert.equal(f.requests().length, 1);
  // It lifts, and a flow is recorded or replayed.
  inUse = false;
  const release = holdStream('phone');
  await advance(10_000);
  assert.equal(f.requests().length, 1);
  release();
  await advance(1500);
  assert.equal(f.requests().length, 2);

  // The screen is touched again before the host has answered: the finger keeps its stream.
  inUse = true;
  answer(1, 372, 752);
  await advance(10);
  assert.equal(mirror.streamId, 1);
  assert.deepEqual(stopped(), [2]);
  await advance(10_000);
  assert.equal(f.requests().length, 2);
  inUse = false;
  await advance(2000);
  assert.equal(f.requests().length, 3);

  // A replay that starts now waits for the host's answer, which it has the page refuse.
  const releaseReplay = holdStream('phone');
  let waiting = true;
  const wait = restartOver('phone', new AbortController().signal).then(() => { waiting = false; });
  await advance(10);
  assert.equal(waiting, true);
  answer(2, 372, 752);
  await wait;
  assert.equal(mirror.streamId, 1);
  assert.deepEqual(stopped(), [2, 3]);
  releaseReplay();

  await advance(2000);
  assert.equal(f.requests().length, 4);
  answer(3, 372, 752);
  await advance(10);
  assert.equal(mirror.streamId, 4);
  assert.deepEqual(stopped(), [2, 3, 1]);
  await advance(5000);
  assert.equal(f.requests().length, 4);
});

test('on the canvas a stream a little off the size shown stays as it is', async (t) => {
  const f = await session(t);
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const { mirror } = f.tile(false);
  const opening = mirror.show('phone');
  const reply = started(f.requests()[0], 1);
  Object.assign(reply.result.info, { width: 200, height: 400 });
  f.deliver(reply, frame(1));
  await opening;
  Decoder.instances[0].deliver(undefined, 200, 400);
  f.refresh();
  for (let n = 0; n < 500; n += 1) t.mock.timers.tick(10);
  assert.equal(f.requests().length, 1);
});

test('the first picture of a newly selected device fills the empty stage and subsequent frames wait for refresh', async (t) => {
  const f = await session(t);
  const { mirror, canvas } = f.tile(false, 'stage');
  const first = mirror.show('ios');
  f.deliver(started(f.requests()[0], 1), frame(1));
  await first;
  Decoder.instances[0].deliver();
  f.refresh();
  assert.equal(mirror.status, 'live');

  const second = mirror.show('android');
  assert.equal(canvas.hidden, true);
  f.deliver(started(f.requests()[1], 2), frame(1), frame(2));
  await second;
  let closed = 0;
  Decoder.instances[1].deliver(() => { closed += 1; });
  assert.equal(canvas.hidden, false);
  assert.equal(mirror.status, 'live');
  assert.equal(closed, 1);
  f.deliver({ ...frame(2), captureTimeUs: 19000, keyframe: false, parameterSets: [] });
  Decoder.instances[1].deliver(() => { closed += 1; });
  assert.equal(closed, 1);
  f.refresh();
  assert.equal(closed, 2);
});

for (const platform of ['ios', 'android'] as const) {
  test(`a mismatched first picture cannot reveal the previous device while switching to ${platform}`, async (t) => {
    const f = await session(t);
    const { mirror, canvas } = f.tile(false, 'stage');
    const first = mirror.show('old');
    f.deliver(started(f.requests()[0], 1), frame(1));
    await first;
    Decoder.instances[0].deliver();
    f.refresh();
    assert.equal(canvas.hidden, false);

    const shown = t.mock.method(f.connection, 'frameDisplayed');
    const skipped = t.mock.method(f.connection, 'frameSkipped');
    const next = mirror.show('next', {
      ...device(1), id: 'next', platform, kind: platform === 'ios' ? 'simulator' : 'emulator',
    });
    f.deliver(started(f.requests()[1], 2), frame(2));
    await next;
    let closed = 0;
    Decoder.instances[1].deliver(() => { closed += 1; }, 200, 100);
    assert.equal(closed, 1);
    assert.equal(canvas.hidden, true);
    assert.equal(mirror.status, 'starting');
    assert.deepEqual(skipped.mock.calls.map(call => call.arguments), [[2, 3]]);
    f.refresh();
    assert.equal(shown.mock.callCount(), 0);

    f.deliver({ ...frame(2), captureTimeUs: 19000, keyframe: false, parameterSets: [] });
    Decoder.instances[1].deliver(() => { closed += 1; });
    assert.equal(closed, 2);
    assert.equal(canvas.hidden, false);
    assert.equal(mirror.status, 'live');
    f.refresh();
    assert.deepEqual(shown.mock.calls.map(call => call.arguments), [[2, 19000, 3]]);
  });
}

test('early painting releases the picture now but counts it only on refresh, never after switching', async (t) => {
  const f = await session(t);
  const { mirror } = f.tile(false);
  const shown = t.mock.method(f.connection, 'frameDisplayed');
  const skipped = t.mock.method(f.connection, 'frameSkipped');
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  const opening = mirror.show('phone', { ...device(0), id: 'phone' });
  const reply = started(f.requests()[0], 1);
  reply.result.info.codec = 'h264';
  f.deliver(reply);
  await opening;
  let closed = 0;
  const decode = (index: number) => {
    now = index * 1000 / 60 + 2;
    f.deliver({ ...frame(1), captureTimeUs: Math.round(index * 1_000_000 / 60) });
    Decoder.instances[0].deliver(() => { closed += 1; });
  };
  for (let i = 0; i < 30; i++) {
    decode(i);
    now += 3;
    f.refresh(now);
  }
  assert.equal(shown.mock.callCount(), 30);
  decode(30);
  assert.equal(closed, 31);
  assert.equal(shown.mock.callCount(), 30);
  now += 3;
  f.refresh(now);
  assert.equal(shown.mock.callCount(), 31);
  assert.deepEqual(shown.mock.calls.at(-1).arguments, [1, 500_000, 3]);
  decode(31);
  assert.equal(closed, 32);
  mirror.stop();
  f.refresh(now + 3);
  assert.equal(shown.mock.callCount(), 31);
  assert.equal(skipped.mock.callCount(), 1);
});

test('while a simulator is touched, its answers are painted over the ticks, which count as passed over', async (t) => {
  const f = await session(t);
  const { mirror } = f.tile(false);
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  const opening = mirror.show('phone', { ...device(0), id: 'phone' });
  const reply = started(f.requests()[0], 1);
  reply.result.info.codec = 'h264';
  f.deliver(reply);
  await opening;
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const shown = t.mock.method(f.connection, 'frameDisplayed');
  const skipped = t.mock.method(f.connection, 'frameSkipped');
  let painted = 0;
  const tickUs = (index: number) => Math.round(index * 1_000_000 / 60);
  // The screen was still: the stream begins with a tick that has an answer.
  for (let index = 0; index < 60; index += 1) {
    if (index === 40) {
      shown.mock.resetCalls();
      skipped.mock.resetCalls();
      painted = 0;
    }
    const start = index * 1000 / 60;
    const decode = (afterMs: number, captureTimeUs: number) => {
      now = start + afterMs;
      f.deliver({ ...frame(1), captureTimeUs });
      Decoder.instances[0].deliver(() => { painted += 1; });
    };
    mirror.inputSent();
    decode(2, tickUs(index));
    now = start + 6;
    t.mock.timers.tick(4);
    if (index >= 40) assert.equal(painted, (index - 40) * 2 + 1);
    decode(7, tickUs(index) + 5000);
    if (index >= 40) assert.equal(painted, (index - 40) * 2 + 2);
    now = start + 10;
    f.refresh(now);
  }
  const answers = Array.from({ length: 20 }, (_, n) => [1, tickUs(40 + n) + 5000, 3]);
  assert.deepEqual(shown.mock.calls.map((call) => call.arguments), answers);
  assert.equal(skipped.mock.callCount(), 20);
});

test('canvas mirrors keep both platforms at full rate and accept deltas after a short absence', async (t) => {
  const f = await session(t);
  const ios = f.tile(false).mirror;
  const android = f.tile(false).mirror;
  const opens = [
    ios.show('sim', { ...device(0), id: 'sim' }),
    android.show('avd', { ...device(1), id: 'avd', kind: 'emulator', platform: 'android' }),
  ];
  const [a, b] = f.requests();
  assert.deepEqual([a.maxFps, b.maxFps], [60, 60]);
  f.deliver(started(a, 1), frame(1), started(b, 2), frame(2));
  await Promise.all(opens);
  for (const decoder of Decoder.instances) decoder.deliver();
  f.refresh();
  document.visibilityState = 'hidden';
  document.dispatchEvent(new Event('visibilitychange'));
  document.visibilityState = 'visible';
  document.dispatchEvent(new Event('visibilitychange'));
  f.deliver({ ...frame(2), captureTimeUs: 3000, keyframe: false, parameterSets: [] });
  assert.deepEqual(Decoder.instances.map((decoder) => decoder.chunks.length), [0, 1]);
  assert.equal(f.requests().length, 2);
  assert.equal(f.sent.filter((message) => message.type === 'requestKeyframe').length, 2);
  assert.equal(ios.status, 'live');
  assert.equal(android.status, 'live');
});

test('grid previews start concurrently, decode only their own frames and become live independently', async (t) => {
  const f = await session(t);
  const left = f.tile();
  const right = f.tile();
  const opens = [left.mirror.show(device(0).id), right.mirror.show(device(1).id)];
  const [a, b] = f.requests();
  assert.equal(f.requests().length, 2);
  for (const request of [a, b]) {
    assert.equal(request.maxLongSide, 576);
    assert.equal(request.maxFps, 20);
    assert.deepEqual(request.codecs, ['h264']);
  }
  assert.equal(left.mirror.status, 'starting');

  f.deliver(started(b, 2), frame(2), started(a, 1), frame(1));
  await Promise.all(opens);
  assert.equal(left.mirror.streamId, 1);
  assert.equal(right.mirror.streamId, 2);
  assert.equal(Decoder.instances.length, 2);
  assert.equal(f.sent.some((message) => message.type === 'stopStream'), false);
  Decoder.instances[0].deliver();
  f.refresh();
  assert.deepEqual(left.changes, ['idle', 'starting']);
  assert.deepEqual(right.changes, ['idle', 'starting', 'live']);
  Decoder.instances[1].deliver();
  f.refresh();
  assert.deepEqual(left.changes, ['idle', 'starting', 'live']);
  assert.equal(left.canvas.hidden, false);
  assert.equal(right.canvas.hidden, false);
});

test('page changes close decoders, discard queued pictures and stop late replies before starting replacements', async (t) => {
  const f = await session(t);
  const leaving = f.tile();
  const pending = f.tile();
  const opens = [leaving.mirror.show(device(0).id), pending.mirror.show(device(1).id)];
  const [a, b] = f.requests();
  f.deliver(started(a, 1), frame(1));
  let closed = 0;
  Decoder.instances[0].deliver(() => { closed += 1; });

  leaving.mirror.destroy();
  pending.mirror.destroy();
  assert.equal(closed, 1);
  assert.equal(Decoder.instances[0].state, 'closed');
  assert.equal(f.frames.size, 0);
  assert.deepEqual(f.sent.at(-1), { type: 'stopStream', streamId: 1 });

  const skipped = f.tile();
  const skippedOpen = skipped.mirror.show(device(2).id);
  skipped.mirror.destroy();
  const replacement = f.tile();
  const replacementOpen = replacement.mirror.show(device(3).id);
  assert.equal(f.requests().length, 2);
  f.deliver(started(b, 2), frame(2));
  await Promise.all([...opens, skippedOpen]);
  assert.deepEqual(f.sent.at(-2), { type: 'stopStream', streamId: 2 });
  assert.equal(f.sent.at(-1).deviceId, device(3).id);
  assert.equal(Decoder.instances.length, 1);
  f.deliver(started(f.requests().at(-1), 3), frame(3));
  await replacementOpen;
  Decoder.instances[1].deliver();
  f.refresh();
  assert.equal(replacement.mirror.status, 'live');
});

test('focusing a tile stops its preview before requesting a full-size stream of the same device', async (t) => {
  const f = await session(t);
  const preview = f.tile();
  const focused = f.tile(false);
  const id = device(0).id;
  const opening = preview.mirror.show(id);
  f.deliver(started(f.requests()[0], 1), frame(1));
  await opening;
  preview.mirror.destroy();
  const focusing = focused.mirror.show(id);
  assert.deepEqual(f.sent.at(-2), { type: 'stopStream', streamId: 1 });
  assert.equal(Decoder.instances[0].state, 'closed');
  const request = f.requests().at(-1);
  assert.equal(request.deviceId, id);
  assert.equal(request.maxFps, 60);
  f.deliver(started(request, 2), frame(2));
  await focusing;
  Decoder.instances[1].deliver();
  f.refresh();
  assert.equal(focused.mirror.status, 'live');
});

test('a stream ending, a start failing and a disconnect only affect the appropriate tiles', async (t) => {
  const f = await session(t);
  const first = f.tile();
  const second = f.tile();
  const failing = f.tile();
  const opens = [first.mirror.show(device(0).id), second.mirror.show(device(1).id), failing.mirror.show(device(2).id)];
  const [a, b, c] = f.requests();
  f.deliver(started(a, 1), frame(1), started(b, 2), frame(2), {
    type: 'reply', requestId: c.requestId, result: { type: 'failed', message: 'No screen.' },
  });
  await Promise.all(opens);
  assert.equal(failing.mirror.reason, 'No screen.');
  assert.equal(failing.mirror.status, 'ended');
  f.deliver({ type: 'streamEnded', streamId: 1, reason: 'The device stopped.' });
  assert.equal(first.mirror.status, 'ended');
  assert.equal(Decoder.instances[0].state, 'closed');
  assert.notEqual(Decoder.instances[1].state, 'closed');

  f.socket.onclose();
  assert.equal(second.mirror.status, 'ended');
  assert.equal(Decoder.instances[1].state, 'closed');
  assert.equal(second.canvas.hidden, true);
  assert.ok(f.sent.every(({ type }) => type !== 'stopStream'));
});

test('a stream the host ended keeps its end and its reason when the connection drops, on a host that keeps sessions', async (t) => {
  const f = await session(t);
  const kept = f.tile(true, '', () => true);
  const cut = f.tile(true, '', () => true);
  const unkept = f.tile(true, '', () => false);
  const opens = [kept.mirror.show(device(0).id), cut.mirror.show(device(1).id), unkept.mirror.show(device(2).id)];
  const [a, b, c] = f.requests();
  f.deliver(started(a, 1), frame(1), started(b, 2), frame(2), started(c, 3), frame(3));
  await Promise.all(opens);
  f.deliver({ type: 'streamEnded', streamId: 1, reason: 'A fleet administrator ended your session.' },
    { type: 'streamEnded', streamId: 3, reason: 'The host ended it too.' });
  assert.equal(kept.mirror.status, 'ended');
  assert.equal(kept.mirror.endedByConnection, false);

  f.socket.onclose();
  assert.equal(kept.mirror.status, 'ended');
  assert.equal(kept.mirror.reason, 'A fleet administrator ended your session.', 'the host\'s reason is not replaced by the lost connection');
  assert.equal(kept.mirror.endedByConnection, false, 'it did not end because the connection dropped');
  assert.equal(cut.mirror.reason, 'The connection to Tether was lost.', 'a stream that was running ended with the connection');
  assert.equal(cut.mirror.endedByConnection, true);
  assert.equal(unkept.mirror.reason, 'The connection to Tether was lost.', 'a host that keeps no sessions: as before, the connection is why');
  assert.equal(unkept.mirror.endedByConnection, true);

  // Starting it again is a choice: the flag is reset by it, and by stopping.
  void cut.mirror.show(device(1).id);
  assert.equal(cut.mirror.endedByConnection, false);
  cut.mirror.stop();
  assert.equal(cut.mirror.status, 'idle');
});

test('a mirror says which stream ended and which started again, and a mirror made again shows one as it ended', async (t) => {
  const f = await session(t);
  const told: [string, string | null][] = [];
  const first = f.tile(true, '', () => true, (deviceId, reason) => told.push([deviceId, reason]));
  const open = first.mirror.show(device(0).id);
  f.deliver(started(f.requests()[0], 1), frame(1));
  await open;
  assert.deepEqual(told, [[device(0).id, null]], 'starting a stream tells it is no longer ended');
  f.deliver({ type: 'streamEnded', streamId: 1, reason: 'This session has ended.' });
  assert.deepEqual(told.at(-1), [device(0).id, 'This session has ended.']);
  f.socket.onclose();
  assert.equal(told.length, 2, 'the connection dropping adds nothing, and does not undo it');
  first.mirror.destroy();
  assert.equal(told.length, 2, 'nor does taking the mirror down with its canvas');

  // The canvas makes the mirror again when the connection is back.
  const again = f.tile(true, '', () => true, (deviceId, reason) => told.push([deviceId, reason]));
  again.mirror.restoreEnded(device(0).id, 'This session has ended.');
  assert.equal(again.mirror.status, 'ended');
  assert.equal(again.mirror.deviceId, device(0).id);
  assert.equal(again.mirror.reason, 'This session has ended.');
  assert.equal(again.mirror.endedByConnection, false);
  assert.equal(f.requests().length, 1, 'nothing was asked of the host');
  void again.mirror.show(device(0).id);
  assert.equal(again.mirror.status, 'starting', 'choosing it again starts it');
  assert.deepEqual(told.at(-1), [device(0).id, null]);

  // A layout switch must keep the previous session's end until a deliberate choice.
  const leaving = f.tile(true, '', () => true, (deviceId, reason) => told.push([deviceId, reason]));
  leaving.mirror.restoreEnded(device(1).id, 'ended');
  leaving.mirror.setCodecPreference('mjpeg');
  assert.equal(leaving.mirror.status, 'ended');
  leaving.mirror.stop(true);
  assert.deepEqual(told.at(-1), [device(1).id, 'ended']);

  // Stopping an ended stream is also the person's: it no longer counts as ended.
  const stopped = f.tile(true, '', () => true, (deviceId, reason) => told.push([deviceId, reason]));
  stopped.mirror.restoreEnded(device(1).id, 'ended');
  stopped.mirror.stop();
  assert.deepEqual(told.at(-1), [device(1).id, null]);
});
