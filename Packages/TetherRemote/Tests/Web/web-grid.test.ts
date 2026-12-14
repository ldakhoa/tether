import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import { GRID_PREVIEW, gridPage } from '../../Web/src/lib/grid.ts';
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

  deliver(close = () => {}) {
    const { timestamp } = this.chunks.shift();
    this.output({ timestamp, displayWidth: 100, displayHeight: 200, close });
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

  const tile = (preview = true) => {
    const changes = [];
    const context = { setTransform() {}, rotate() {}, drawImage() {} };
    const canvas = { getContext: () => context, style: {}, hidden: true };
    const mirror = new Mirror({
      connection, protocol, canvas, stage: { dataset: {}, clientWidth: 300, clientHeight: 400 },
      preview: preview ? GRID_PREVIEW : undefined,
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
    refresh: () => {
      const callbacks = [...frames.values()];
      frames.clear();
      for (const callback of callbacks) callback(performance.now() + 50);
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
  mirror.setStreamLimits({ displayScale: 6 });
  context.mock.timers.tick(500);
  const larger = browser.requests()[2];
  assert.equal(larger.maxLongSide, 1000);
  const resized = started(larger, 3);
  Object.assign(resized.result.info, { width: 500, height: 1000 });
  browser.deliver(resized);
  await Promise.resolve();
  await Promise.resolve();
  mirror.setStreamLimits({ displayScale: 8 });
  context.mock.timers.tick(500);
  assert.equal(browser.requests().length, 3);
  mirror.setStreamLimits({ maxFps: 24 });
  context.mock.timers.tick(500);
  const slower = browser.requests()[3];
  assert.equal(slower.maxLongSide, 1000);
  assert.equal(slower.maxFps, 24);
  browser.deliver(started(slower, 4));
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
