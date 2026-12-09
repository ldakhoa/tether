import assert from 'node:assert/strict';
import { test } from 'node:test';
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
      const showH264 = mirror.show('DEV-2');
      const firstReq = sent.find((m) => m.type === 'startStream') as { requestId: number; codecs: string[] };
      assert.deepEqual(firstReq.codecs, ['h264', 'mjpeg']);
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
      const fallbackReq = sent.filter((m) => m.type === 'startStream').at(-1) as { requestId: number; codecs: string[] };
      assert.notEqual(fallbackReq.requestId, firstReq.requestId);
      assert.deepEqual(fallbackReq.codecs, ['mjpeg']);
    });
    } finally {
      mirror.destroy();
      connection.leave();
    }
  });
});
