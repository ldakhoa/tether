import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { Connection } from '../../Web/src/lib/connection.ts';
import {
  MJPEG_PROTOCOL_VERSION,
  readStreamCodec,
  saveStreamCodec,
  streamCodecs,
} from '../../Web/src/lib/streamCodec.ts';
import { Mirror } from '../../Web/src/lib/mirror.ts';

function withGlobals(overrides: Record<string, unknown>, run: () => void | Promise<void>) {
  const saved = new Map<string, PropertyDescriptor | undefined>();
  for (const [key, value] of Object.entries(overrides)) {
    saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    if (value === undefined) {
      delete (globalThis as Record<string, unknown>)[key];
    } else {
      Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
    }
  }
  const restore = () => {
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete (globalThis as Record<string, unknown>)[key];
    }
  };
  try {
    const result = run();
    if (result && typeof (result as Promise<void>).finally === 'function') {
      return (result as Promise<void>).finally(restore);
    }
    restore();
    return result;
  } catch (error) {
    restore();
    throw error;
  }
}

test('streamCodecs negotiates H.264 and MJPEG based on WebCodecs, preference and protocol version', () => {
  const fakeCodec = { VideoDecoder: class {}, EncodedVideoChunk: class {} };
  withGlobals(fakeCodec, () => {
    assert.deepEqual(streamCodecs('auto', MJPEG_PROTOCOL_VERSION), ['h264', 'mjpeg']);
    assert.deepEqual(streamCodecs('auto', 4), ['h264']);
    assert.deepEqual(streamCodecs('h264', MJPEG_PROTOCOL_VERSION), ['h264']);
    assert.deepEqual(streamCodecs('mjpeg', MJPEG_PROTOCOL_VERSION), ['mjpeg']);
    assert.deepEqual(streamCodecs('mjpeg', 4), []);
  });
  withGlobals({ VideoDecoder: undefined, EncodedVideoChunk: undefined }, () => {
    assert.deepEqual(streamCodecs('auto', MJPEG_PROTOCOL_VERSION), ['mjpeg']);
    assert.deepEqual(streamCodecs('auto', 4), []);
    assert.deepEqual(streamCodecs('h264', MJPEG_PROTOCOL_VERSION), []);
    assert.deepEqual(streamCodecs('mjpeg', MJPEG_PROTOCOL_VERSION), ['mjpeg']);
  });
});

test('H.264 without WebCodecs needs the complete software path, including bitmap conversion', () => {
  const browser = {
    VideoDecoder: undefined, EncodedVideoChunk: undefined,
    Worker: class {}, ImageData: class {}, createImageBitmap: async () => ({}),
  };
  withGlobals(browser, () => {
    assert.deepEqual(streamCodecs('auto', 5), ['h264', 'mjpeg']);
    assert.deepEqual(streamCodecs('auto', 4), ['h264']);
    assert.deepEqual(streamCodecs('h264', 5), ['h264']);
    assert.deepEqual(streamCodecs('mjpeg', 5), ['mjpeg']);
    for (const missing of ['Worker', 'ImageData', 'WebAssembly', 'createImageBitmap']) {
      withGlobals({ [missing]: undefined }, () => {
        assert.deepEqual(streamCodecs('auto', 5), ['mjpeg']);
        assert.deepEqual(streamCodecs('auto', 4), []);
        assert.deepEqual(streamCodecs('h264', 5), []);
      });
    }
  });
});

test('readStreamCodec prefers ?codec=, falls back to localStorage, and saveStreamCodec strips ?codec=', () => {
  const store = new Map<string, string>();
  const replaced: string[] = [];
  withGlobals({
    location: { search: '?codec=mjpeg', href: 'https://example.com/?codec=mjpeg&foo=1' },
    localStorage: {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => { store.set(key, value); },
    },
    history: {
      state: null,
      replaceState: (_state: unknown, _title: string, url: URL) => { replaced.push(url.toString()); },
    },
  }, () => {
    assert.equal(readStreamCodec(), 'mjpeg');
    saveStreamCodec('h264');
    assert.equal(store.get('tether.remote.streamCodec'), 'h264');
    assert.deepEqual(replaced, ['https://example.com/?foo=1']);
  });
  withGlobals({
    location: { search: '', href: 'https://example.com/' },
    localStorage: { getItem: (key: string) => store.get(key) ?? null },
  }, () => {
    assert.equal(readStreamCodec(), 'h264');
  });
});

for (const preference of ['auto', 'h264'] as const) {
  test(`Mirror tries software on the same stream after native failure and respects ${preference}`, async (context) => {
    const requests: string[][] = [];
    const dropped: number[] = [];
    const discarded: number[][] = [];
    const closed: number[] = [];
    const workers: FakeWorker[] = [];
    let deliver!: (frame: object) => void;
    class FakeWorker {
      onmessage!: (message: { data: object }) => void;
      terminated = false;
      samples = 0;
      constructor() { workers.push(this); }
      postMessage() { this.samples++; }
      terminate() { this.terminated = true; }
    }
    class NativeDecoder {
      state = 'unconfigured';
      configure() { throw Object.assign(new Error('Unsupported profile'), { name: 'NotSupportedError' }); }
      close() { this.state = 'closed'; }
    }
    const connection = {
      protocolVersion: 5,
      config: { fleetHub: true, fleetVideoLink: 'external', streamSizes: { external: 300 } },
      on() { return () => {}; },
      onVideoFrame(streamId: number, handler: (frame: object) => void) {
        deliver = handler;
        return () => {};
      },
      async startStream({ codecs, maxLongSide }, signal, started) {
        assert.equal(maxLongSide, 300);
        requests.push(codecs);
        started({
          streamId: requests.length, deviceId: 'DEV-1', codec: codecs[0], orientation: 'portrait',
          width: 120, height: 240, pointWidth: 120, pointHeight: 240,
        });
      },
      frameDropped: (streamId: number, size: number) => dropped.push(size),
      framesDiscarded: (...args: number[]) => discarded.push(args),
      send() {},
    };
    let timestamp = 0;
    const frame = (keyframe: boolean) => deliver({
      type: 'videoFrame', streamId: 1, keyframe, captureTimeUs: ++timestamp * 1000,
      parameterSets: keyframe ? [new Uint8Array([1])] : [], data: new Uint8Array(3),
    });
    context.mock.method(console, 'warn', () => {});
    await withGlobals({
      VideoDecoder: NativeDecoder, EncodedVideoChunk: class {},
      Worker: FakeWorker, ImageData: class {}, createImageBitmap: async () => ({}),
      window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
      ResizeObserver: class { observe() {} disconnect() {} }, cancelAnimationFrame() {},
    }, async () => {
      const mirror = new Mirror({
        connection: connection as never,
        protocol: { quarterTurns: () => 0, decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }) } as never,
        canvas: { getContext: () => null, style: {}, hidden: true } as never,
        stage: { dataset: {}, clientWidth: 300, clientHeight: 400 } as never,
        codecPreference: preference,
      });
      try {
        await mirror.show('DEV-1');
        assert.equal(mirror.softwareDecoding, false);
        frame(true);
        assert.equal(mirror.softwareDecoding, true);
        frame(false);
        assert.equal(workers.length, 0);
        assert.deepEqual(dropped, [3, 3]);
        frame(true);
        frame(false);
        frame(false);
        frame(false);
        assert.equal(workers[0].samples, 1);
        assert.deepEqual(dropped, [3, 3, 3]);
        frame(true);
        assert.deepEqual(discarded, [[1, 3, 9]]);
        workers[0].onmessage({ data: { bitmap: { close: () => closed.push(1) } } });
        assert.deepEqual(closed, [1]);
        assert.equal(workers[0].samples, 2);
        for (let attempt = 0; attempt < 3; attempt++) {
          if (attempt) frame(true);
          assert.equal(requests.length, 1);
          workers[attempt].onmessage({ data: { error: 'Invalid picture', unsupported: false } });
          assert.equal(workers[attempt].terminated, true);
        }
        if (preference === 'auto') {
          assert.deepEqual(requests, [['h264', 'mjpeg'], ['mjpeg']]);
          assert.equal(mirror.decoderFailed, true);
          assert.equal(mirror.softwareDecoding, false);
        } else {
          assert.deepEqual(requests, [['h264']]);
          assert.equal(mirror.status, 'ended');
          assert.match(mirror.reason, /Invalid picture/);
        }
        await mirror.show('DEV-1');
        assert.equal(mirror.decoderFailed, false);
        assert.equal(mirror.softwareDecoding, false);
      } finally {
        mirror.destroy();
      }
    });
  });
}

test('Mirror decodes MJPEG without WebCodecs and falls back to MJPEG when H.264 decoder is unsupported', async (t) => {
  const sent: Array<Record<string, unknown>> = [];
  const events: Array<Record<string, unknown>> = [];
  const skipped: Array<{ streamId: number; size: number }> = [];
  const frames = new Map<number, (time: number) => void>();
  let nextFrame = 0;
  let opened!: (socket: Socket) => void;
  const opening = new Promise<Socket>((resolve) => { opened = resolve; });
  class Socket {
    static OPEN = 1;
    readyState = Socket.OPEN;
    onmessage?: (event: { data: ArrayBuffer }) => void;
    constructor() { opened(this); }
    close() {}
  }
  const bitmapsClosed: number[] = [];
  let pendingBitmapResolve: (() => void) | null = null;
  let decodeCalls = 0;

  await withGlobals({
    WebSocket: Socket,
    VideoDecoder: undefined,
    EncodedVideoChunk: undefined,
    createImageBitmap: async () => {
      const id = ++decodeCalls;
      if (id === 1) {
        await new Promise<void>((resolve) => { pendingBitmapResolve = resolve; });
      }
      return { width: 120, height: 240, close: () => { bitmapsClosed.push(id); } };
    },
    location: { protocol: 'https:', host: 'example.com' },
    window: new EventTarget(),
    document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame: (callback: (time: number) => void) => { frames.set(++nextFrame, callback); return nextFrame; },
    cancelAnimationFrame: (id: number) => frames.delete(id),
  }, async () => {
    t.mock.method(globalThis, 'fetch', async () => ({
      ok: true,
      json: async () => ({ hostId: 'test-host', versions: { min: 1, max: 5 } }),
    }) as unknown as Response);
    const client = {
      send: (message: Record<string, unknown>) => sent.push(message),
      receive: () => events.splice(0),
      takeOutgoing: () => new Uint8Array(),
      free() {},
      frameDisplayed() {},
      frameSkipped: (streamId: number, size: number) => skipped.push({ streamId, size }),
      frameDropped: () => false,
    };
    const protocol = {
      Client: { connect: () => client },
      protocolVersion: () => 5,
      quarterTurns: () => 0,
      decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }),
    };
    const connection = new Connection(protocol as never, {
      host: () => ({ hostId: 'test-host' }),
      renameHost() {},
    } as never);
    connection.start();
    const socket = await opening;
    const deliver = (...batch: Array<Record<string, unknown>>) => {
      events.push(...batch);
      socket.onmessage?.({ data: new ArrayBuffer(0) });
    };
    deliver({ type: 'established', version: 5 });

    const drawn: number[] = [];
    const context = { setTransform() {}, rotate() {}, drawImage: () => drawn.push(1) };
    const canvas = { getContext: () => context, style: {}, hidden: true, width: 0, height: 0 };
    const mirror = new Mirror({
      connection,
      protocol: protocol as never,
      canvas: canvas as never,
      stage: { dataset: {}, clientWidth: 300, clientHeight: 400 } as never,
      codecPreference: 'auto',
      onChange() {},
    });
    try {

    const showPromise = mirror.show('DEV-1');
    const request = sent.find((m) => m.type === 'startStream') as { requestId: number; codecs: string[] };
    assert.deepEqual(request.codecs, ['mjpeg']);
    deliver({
      type: 'reply',
      requestId: request.requestId,
      result: {
        type: 'streamStarted',
        info: {
          streamId: 10, deviceId: 'DEV-1', codec: 'mjpeg', orientation: 'portrait',
          width: 120, height: 240, pointWidth: 120, pointHeight: 240,
        },
      },
    });
    await showPromise;

    // Send 3 JPEG frames while decode 1 is still in flight; frame 2 must be skipped in favor of 3.
    deliver(
      { type: 'videoFrame', streamId: 10, keyframe: true, captureTimeUs: 1000, parameterSets: [], data: new Uint8Array([0xff, 0xd8, 1]) },
      { type: 'videoFrame', streamId: 10, keyframe: true, captureTimeUs: 2000, parameterSets: [], data: new Uint8Array([0xff, 0xd8, 2, 2]) },
      { type: 'videoFrame', streamId: 10, keyframe: true, captureTimeUs: 3000, parameterSets: [], data: new Uint8Array([0xff, 0xd8, 3, 3, 3]) },
    );
    assert.deepEqual(skipped, [{ streamId: 10, size: 4 }]);
    pendingBitmapResolve?.();
    await new Promise((resolve) => setTimeout(resolve, 10));
    for (const cb of [...frames.values()]) {
      frames.clear();
      cb(performance.now() + 50);
    }
    assert.equal(mirror.status, 'live');
    assert.ok(drawn.length >= 1);
    assert.equal(decodeCalls, 2);
    assert.ok(bitmapsClosed.length >= 1);

    // Now test automatic H.264 -> MJPEG fallback when VideoDecoder.configure throws NotSupportedError.
    const unsupported = Object.assign(new Error('Unsupported profile'), { name: 'NotSupportedError' });
    class FailingDecoder {
      state = 'unconfigured';
      decodeQueueSize = 0;
      configure() { throw unsupported; }
      close() { this.state = 'closed'; }
    }
    await withGlobals({
      VideoDecoder: FailingDecoder,
      EncodedVideoChunk: class {},
    }, async () => {
      sent.length = 0;
      Object.assign(connection.config!, { fleetHub: true, fleetVideoLink: 'external', streamSizes: { external: 300 } });
      const showH264 = mirror.show('DEV-2');
      const firstReq = sent.find((m) => m.type === 'startStream') as { requestId: number; codecs: string[]; maxLongSide: number };
      assert.deepEqual(firstReq.codecs, ['h264', 'mjpeg']);
      assert.equal(firstReq.maxLongSide, 300);
      deliver({
        type: 'reply',
        requestId: firstReq.requestId,
        result: {
          type: 'streamStarted',
          info: {
            streamId: 20, deviceId: 'DEV-2', codec: 'h264', orientation: 'portrait',
            width: 120, height: 240, pointWidth: 120, pointHeight: 240,
          },
        },
      });
      await showH264;
      deliver({
        type: 'videoFrame', streamId: 20, keyframe: true, captureTimeUs: 4000,
        parameterSets: [new Uint8Array([1])], data: new Uint8Array([1, 2, 3]),
      });
      const fallbackReq = sent.filter((m) => m.type === 'startStream').at(-1) as { requestId: number; codecs: string[]; maxLongSide: number };
      assert.notEqual(fallbackReq.requestId, firstReq.requestId);
      assert.deepEqual(fallbackReq.codecs, ['mjpeg']);
      assert.equal(fallbackReq.maxLongSide, 300);
    });
    } finally {
      mirror.destroy();
      connection.leave();
    }
  });
});

test('A hardware decoder works through what a stalled link delivers at once, and a stuck one drops', async (t) => {
  let now = 1_000;
  t.mock.method(performance, 'now', () => now);
  let deliver!: (frame: object) => void;
  const dropped: number[] = [];
  let decoder!: NativeDecoder;
  class NativeDecoder {
    state = 'unconfigured';
    decodeQueueSize = 0;
    output: (picture: object) => void;
    constructor({ output }: { output: (picture: object) => void }) {
      this.output = output;
      decoder = this;
    }
    configure() { this.state = 'configured'; }
    decode() { this.decodeQueueSize += 1; }
    close() { this.state = 'closed'; }
  }
  const connection = {
    protocolVersion: 5,
    config: {},
    on() { return () => {}; },
    onVideoFrame(_streamId: number, handler: (frame: object) => void) {
      deliver = handler;
      return () => {};
    },
    async startStream(_options: object, _signal: AbortSignal, started: (info: object) => void) {
      started({
        streamId: 1, deviceId: 'DEV-1', codec: 'h264', orientation: 'portrait',
        width: 120, height: 240, pointWidth: 120, pointHeight: 240,
      });
    },
    hostTimeToPageMs: () => undefined,
    roundTripMs: () => undefined,
    frameDisplayed() {},
    frameSkipped() {},
    frameDropped: (_streamId: number, size: number) => dropped.push(size),
    framesDiscarded() {},
    send() {},
  };
  let timestamp = 0;
  const frame = (keyframe: boolean) => deliver({
    type: 'videoFrame', streamId: 1, keyframe, captureTimeUs: (timestamp += 1000),
    parameterSets: keyframe ? [new Uint8Array([1])] : [], data: new Uint8Array(3),
  });
  await withGlobals({
    VideoDecoder: NativeDecoder, EncodedVideoChunk: class {},
    window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame: () => 1, cancelAnimationFrame() {},
  }, async () => {
    const mirror = new Mirror({
      connection: connection as never,
      protocol: { quarterTurns: () => 0, decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }) } as never,
      canvas: { getContext: () => ({ setTransform() {}, rotate() {}, drawImage() {} }), style: {}, hidden: true, width: 0, height: 0 } as never,
      stage: { dataset: {}, clientWidth: 300, clientHeight: 400 } as never,
      codecPreference: 'auto',
    });
    try {
      await mirror.show('DEV-1');
      frame(true);
      decoder.decodeQueueSize = 0;
      decoder.output({ timestamp, displayWidth: 120, displayHeight: 240, close() {} });
      for (let count = 0; count < 36; count += 1) frame(false);
      assert.equal(decoder.decodeQueueSize, 36);
      assert.deepEqual(dropped, []);
      // None of them has come out in the time a decoder needs for all: it is falling behind.
      now += 120;
      frame(false);
      assert.deepEqual(dropped, [3]);
      // What follows needs the dropped frame, so it waits for a keyframe.
      frame(false);
      assert.deepEqual(dropped, [3, 3]);
      assert.equal(decoder.decodeQueueSize, 36);
    } finally {
      mirror.destroy();
    }
  });
});

/**
 * What a page does whose decoder gives its first picture `startMs` after it was started, and stays
 * as slow after each reset, while the host sends `frames` pictures at `fps`.
 */
async function withSlowDecoder(t: TestContext, { startMs, fps, frames }: { startMs: number; fps: number; frames: number }) {
  t.mock.method(console, 'warn', () => {});
  let now = 1_000;
  t.mock.method(performance, 'now', () => now);
  let deliver!: (frame: object) => void;
  let dropped = 0;
  let starts = 0;
  let software = false;
  let decoder!: NativeDecoder;
  class NativeDecoder {
    state = 'unconfigured';
    readyAt = 0;
    given: number[] = [];
    output: (picture: object) => void;
    constructor({ output }: { output: (picture: object) => void }) {
      this.output = output;
      decoder = this;
    }
    get decodeQueueSize() { return this.given.length; }
    configure() {
      this.state = 'configured';
      this.readyAt = now + startMs;
      starts += 1;
    }
    reset() { this.given = []; }
    decode(chunk: { timestamp: number }) { this.given.push(chunk.timestamp); }
    close() { this.state = 'closed'; }
    run() {
      if (now < this.readyAt) return;
      for (const timestamp of this.given.splice(0)) {
        this.output({ timestamp, displayWidth: 120, displayHeight: 240, close() {} });
      }
    }
  }
  const connection = {
    protocolVersion: 5,
    config: {},
    on() { return () => {}; },
    onVideoFrame(_streamId: number, handler: (frame: object) => void) {
      deliver = handler;
      return () => {};
    },
    async startStream(_options: object, _signal: AbortSignal, started: (info: object) => void) {
      started({
        streamId: 1, deviceId: 'DEV-1', codec: 'h264', orientation: 'portrait',
        width: 120, height: 240, pointWidth: 120, pointHeight: 240,
      });
    },
    hostTimeToPageMs: () => undefined,
    roundTripMs: () => undefined,
    frameDropped: () => { dropped += 1; },
    frameDisplayed() {},
    frameSkipped() {},
    framesDiscarded() {},
    send() {},
  };
  await withGlobals({
    VideoDecoder: NativeDecoder,
    EncodedVideoChunk: class { timestamp: number; constructor(init: { timestamp: number }) { this.timestamp = init.timestamp; } },
    window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    requestAnimationFrame: () => 1, cancelAnimationFrame() {},
    Worker: class { postMessage() {} terminate() {} }, ImageData: class {}, createImageBitmap: async () => ({}),
  }, async () => {
    const mirror = new Mirror({
      connection: connection as never,
      protocol: { quarterTurns: () => 0, decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }) } as never,
      canvas: { getContext: () => ({ setTransform() {}, rotate() {}, drawImage() {} }), style: {}, hidden: true, width: 0, height: 0 } as never,
      stage: { dataset: {}, clientWidth: 300, clientHeight: 400 } as never,
      codecPreference: 'auto',
    });
    try {
      await mirror.show('DEV-1');
      let keyframe = true;
      for (let count = 0; count < frames; count += 1) {
        now += 1000 / fps;
        if (decoder?.state === 'configured') decoder.run();
        const before = dropped;
        deliver({
          type: 'videoFrame', streamId: 1, keyframe, captureTimeUs: Math.round(now * 1000),
          parameterSets: keyframe ? [new Uint8Array([1])] : [], data: new Uint8Array(3),
        });
        // The host answers a dropped frame with a keyframe.
        keyframe = dropped > before;
      }
      software = mirror.softwareDecoding;
    } finally {
      mirror.destroy();
    }
  });
  return { starts, dropped, software };
}

test('A decoder that is slow to start is not started over and over', async (t) => {
  // On a busy computer a hardware decoder can take 200 ms to give its first picture, and more. Every
  // reset costs that again, so a page that resets one still starting would never show the device.
  assert.deepEqual(await withSlowDecoder(t, { startMs: 200, fps: 60, frames: 180 }),
    { starts: 1, dropped: 0, software: false });
});

test('A decoder may take its second to start, however many pictures come meanwhile', async (t) => {
  assert.deepEqual(await withSlowDecoder(t, { startMs: 750, fps: 120, frames: 600 }),
    { starts: 1, dropped: 0, software: false });
});

test('A decoder that never gives a picture is started three times, and then the page has its own decode', async (t) => {
  const { starts, software } = await withSlowDecoder(t, { startMs: Infinity, fps: 120, frames: 600 });
  assert.deepEqual({ starts, software }, { starts: 3, software: true });
});
