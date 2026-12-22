import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { displayFps, followDisplayRate } from '../../Web/src/lib/displayRate.ts';
import { Mirror } from '../../Web/src/lib/mirror.ts';

/** A page whose window can move to another display, with one mirror on it. */
class Page {
  display = { width: 1920, height: 1080, availLeft: 0, availTop: 0, hz: 60 };
  pixelRatio = 1;
  wideGamut = false;
  now = 1_000;
  requests: Array<{ maxFps: number; maxLongSide: number }> = [];
  sent: Array<{ type: string }> = [];
  queries: Array<{ media: string; listeners: Set<() => void> }> = [];
  decoder?: { fail(): void; show(primaries?: string): void };
  #callbacks = new Map<number, (time: number) => void>();
  #handles = 0;
  #saved = new Map<string, PropertyDescriptor | undefined>();
  #deliver?: (frame: object) => void;
  #timestamp = 0;

  constructor(t: TestContext) {
    const page = this;
    t.mock.method(performance, 'now', () => page.now);
    t.mock.method(console, 'warn', () => {});
    t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
    class NativeDecoder {
      state = 'unconfigured';
      decodeQueueSize = 0;
      constructor({ output, error }: { output: (picture: object) => void; error: (error: Error) => void }) {
        page.decoder = {
          fail: () => error(Object.assign(new Error('Unsupported profile'), { name: 'NotSupportedError' })),
          show: (primaries = 'bt709') => output({
            timestamp: page.#timestamp, displayWidth: 120, displayHeight: 240, colorSpace: { primaries }, close() {},
          }),
        };
      }
      configure() { this.state = 'configured'; }
      decode() {}
      close() { this.state = 'closed'; }
    }
    const globals: Record<string, unknown> = {
      VideoDecoder: NativeDecoder, EncodedVideoChunk: class {},
      Worker: class { postMessage() {} terminate() {} }, ImageData: class {}, createImageBitmap: async () => ({}),
      window: new EventTarget(), document: Object.assign(new EventTarget(), { visibilityState: 'visible' }),
      ResizeObserver: class { observe() {} disconnect() {} },
      requestAnimationFrame: (callback: (time: number) => void) => {
        page.#callbacks.set(++page.#handles, callback);
        return page.#handles;
      },
      cancelAnimationFrame: (handle: number) => page.#callbacks.delete(handle),
      matchMedia: (media: string) => {
        const query = { media, listeners: new Set<() => void>() };
        page.queries.push(query);
        return {
          get matches() { return media === '(color-gamut: p3)' && page.wideGamut; },
          addEventListener: (_type: string, listener: () => void) => query.listeners.add(listener),
          removeEventListener: (_type: string, listener: () => void) => query.listeners.delete(listener),
        };
      },
    };
    for (const [key, value] of Object.entries(globals)) this.#define(key, { value, writable: true });
    this.#define('screen', { get: () => page.display });
    this.#define('devicePixelRatio', { get: () => page.pixelRatio });
    t.after(() => {
      for (const [key, descriptor] of this.#saved) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else delete (globalThis as Record<string, unknown>)[key];
      }
    });
  }

  #define(key: string, descriptor: PropertyDescriptor) {
    this.#saved.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, { ...descriptor, configurable: true });
  }

  /** Lets the display refresh `count` times. */
  refresh(count: number) {
    for (let index = 0; index < count; index += 1) {
      this.now += 1000 / this.display.hz;
      const callbacks = [...this.#callbacks.values()];
      this.#callbacks.clear();
      for (const callback of callbacks) callback(this.now);
    }
  }

  /** What the browser tells queries that match `media` no more, or now do. */
  mediaChanged(media: string) {
    for (const query of this.queries.filter((query) => query.media === media)) {
      for (const listener of [...query.listeners]) listener();
    }
  }

  mirror(): Mirror {
    const connection = {
      protocolVersion: 5, config: {},
      on: () => () => {},
      onVideoFrame: (_streamId: number, handler: (frame: object) => void) => { this.#deliver = handler; return () => {}; },
      startStream: async (
        options: { maxFps: number; maxLongSide: number }, _signal: AbortSignal, started: (info: object) => void,
      ) => {
        this.requests.push({ maxFps: options.maxFps, maxLongSide: options.maxLongSide });
        started({
          streamId: this.requests.length, deviceId: 'DEV-1', codec: 'h264', orientation: 'portrait',
          width: options.maxLongSide / 2, height: options.maxLongSide, pointWidth: 120, pointHeight: 240,
        });
      },
      hostTimeToPageMs: () => undefined, roundTripMs: () => undefined,
      frameDisplayed() {}, frameSkipped() {}, frameDropped() {}, framesDiscarded() {},
      send: (message: { type: string }) => this.sent.push(message),
    };
    const context = { setTransform() {}, rotate() {}, drawImage() {} };
    return new Mirror({
      connection: connection as never,
      protocol: { quarterTurns: () => 0, decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }) } as never,
      canvas: { getContext: () => context, style: {}, hidden: true, width: 0, height: 0 } as never,
      stage: { dataset: {}, clientWidth: 600, clientHeight: 800 } as never,
      codecPreference: 'h264',
      followsDisplayRate: true,
    });
  }

  /** Gives the page a keyframe of its stream, for its decoder to show or fail on. */
  keyframe() {
    this.#deliver?.({
      type: 'videoFrame', streamId: this.requests.length, keyframe: true, captureTimeUs: (this.#timestamp += 1000),
      parameterSets: [new Uint8Array([1])], data: new Uint8Array(3),
    });
  }

  /** Starts a mirror and shows its first picture. */
  async live(primaries?: string): Promise<Mirror> {
    const mirror = this.mirror();
    await mirror.show('DEV-1');
    this.keyframe();
    this.decoder!.show(primaries);
    this.refresh(3);
    assert.equal(mirror.status, 'live');
    return mirror;
  }
}

/** Longer than a mirror waits before it asks for another stream. */
const SETTLED_MS = 1000;

test('a stream follows the refresh rate of the display its window moves to', async (t) => {
  const page = new Page(t);
  const stop = followDisplayRate();
  page.refresh(40);
  assert.equal(displayFps(), 60);
  const mirror = await page.live();
  try {
    t.mock.timers.tick(SETTLED_MS);
    const before = page.requests.length;
    assert.deepEqual(page.requests.map(({ maxFps }) => maxFps), Array(before).fill(60));
    // The same size and pixel ratio, so nothing but the display's place tells it apart.
    page.display = { ...page.display, availLeft: 1920, hz: 120 };
    t.mock.timers.tick(2000);
    page.refresh(40);
    assert.equal(displayFps(), 120);
    t.mock.timers.tick(SETTLED_MS);
    assert.equal(page.requests.length, before + 1);
    assert.equal(page.requests.at(-1)!.maxFps, 120);
    // A display measured once is not measured again while the window stays on it.
    page.display.hz = 60;
    t.mock.timers.tick(10_000);
    page.refresh(40);
    assert.equal(displayFps(), 120);
  } finally {
    mirror.destroy();
    stop();
  }
});

test('the software decoder gets no more than 60 pictures a second, also when a page falls back to it', async (t) => {
  const page = new Page(t);
  page.display.hz = 120;
  page.display.availLeft = 5000;
  const stop = followDisplayRate();
  page.refresh(40);
  assert.equal(displayFps(), 120);
  const mirror = await page.live();
  try {
    t.mock.timers.tick(SETTLED_MS);
    assert.equal(page.requests.at(-1)!.maxFps, 120);
    page.keyframe();
    page.decoder!.fail();
    assert.equal(mirror.softwareDecoding, true);
    t.mock.timers.tick(SETTLED_MS);
    assert.equal(page.requests.at(-1)!.maxFps, 60);
    const settled = page.requests.length;
    t.mock.timers.tick(10_000);
    assert.equal(page.requests.length, settled);
  } finally {
    mirror.destroy();
    stop();
  }
});

test('a still Display P3 picture comes again when the display begins to show Display P3', async (t) => {
  for (const [primaries, asks] of [['smpte432', 1], ['bt709', 0]] as const) {
    const page = new Page(t);
    const mirror = await page.live(primaries);
    try {
      page.sent = [];
      page.wideGamut = true;
      page.mediaChanged('(color-gamut: p3)');
      assert.equal(page.sent.filter(({ type }) => type === 'requestKeyframe').length, asks, primaries);
    } finally {
      mirror.destroy();
      t.mock.reset();
      t.mock.timers.reset();
    }
    page.sent = [];
    page.mediaChanged('(color-gamut: p3)');
    assert.deepEqual(page.sent, []);
  }
});

test('the stream follows the pixel ratio when it changes without a resize, each time', async (t) => {
  const page = new Page(t);
  const mirror = await page.live();
  try {
    t.mock.timers.tick(SETTLED_MS);
    const sizes = [page.requests.at(-1)!.maxLongSide];
    for (const ratio of [2, 3]) {
      const old = page.pixelRatio;
      page.pixelRatio = ratio;
      page.mediaChanged(`(resolution: ${old}dppx)`);
      t.mock.timers.tick(SETTLED_MS);
      await new Promise((resolve) => setImmediate(resolve));
      page.keyframe();
      page.decoder!.show();
      page.refresh(3);
      sizes.push(page.requests.at(-1)!.maxLongSide);
    }
    assert.ok(sizes[1] > sizes[0] * 1.5 && sizes[2] > sizes[1], `asked for ${sizes}`);
  } finally {
    mirror.destroy();
  }
  assert.ok(page.queries.every(({ listeners }) => listeners.size === 0), 'a mirror that is gone listens to nothing');
});
