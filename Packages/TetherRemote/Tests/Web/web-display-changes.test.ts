import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { displayFps, followDisplayRate } from '../../Web/src/lib/displayRate.ts';
import { Mirror } from '../../Web/src/lib/mirror.ts';
import { holdStream } from '../../Web/src/lib/streamHold.ts';

/** A page whose window can move to another display, with one mirror on it. */
class Page {
  display = { width: 1920, height: 1080, availLeft: 0, availTop: 0, hz: 60 };
  pixelRatio = 1;
  wideGamut = false;
  /** Whether a finger is on the device's screen. */
  touching = false;
  /** What the host says of itself. */
  config: object = {};
  stage = { clientWidth: 600, clientHeight: 800 };
  /** The size of the pictures the decoder gives. */
  picturePixels = { displayWidth: 120, displayHeight: 240 };
  /** The style of the canvas the mirror draws on. */
  canvasStyle: Record<string, string> = {};
  /** Whether the device is drawn around its screen. */
  drawsFrame = false;
  /** How often a mirror said that something about it changed. */
  changes = 0;
  /** The length of the device's screen: no stream has more pixels. */
  native = Infinity;
  /** The device's screen, in points. */
  points = { pointWidth: 120, pointHeight: 240 };
  /** What the host's answers to requests for a stream wait for. */
  answering?: Promise<void>;
  /** The stream the page took last. */
  running = 0;
  now = 1_000;
  requests: Array<{ maxFps: number; maxLongSide: number }> = [];
  sent: Array<{ type: string }> = [];
  queries: Array<{ media: string; listeners: Set<() => void> }> = [];
  decoder?: { fail(): void; show(primaries?: string): void };
  #callbacks = new Map<number, (time: number) => void>();
  #handles = 0;
  #saved = new Map<string, PropertyDescriptor | undefined>();
  #deliver?: (frame: object) => void;
  #reports = new Map<string, (report: object) => void>();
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
            timestamp: page.#timestamp, ...page.picturePixels, colorSpace: { primaries }, close() {},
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

  /** Lets `ms` go by, for the display, the page's timers and what the host answers alike. */
  async pass(t: TestContext, ms: number) {
    const refresh = 1000 / this.display.hz;
    for (let passed = 0; passed < ms; passed += refresh) {
      this.refresh(1);
      t.mock.timers.tick(refresh);
      await new Promise((resolve) => setImmediate(resolve));
    }
  }

  /** What the browser tells queries that match `media` no more, or now do. */
  mediaChanged(media: string) {
    for (const query of this.queries.filter((query) => query.media === media)) {
      for (const listener of [...query.listeners]) listener();
    }
  }

  mirror(stageId?: string): Mirror {
    const connection = {
      protocolVersion: 5, config: this.config,
      on: (type: string, handler: (report: object) => void) => {
        this.#reports.set(type, handler);
        return () => {};
      },
      onVideoFrame: (_streamId: number, handler: (frame: object) => void) => { this.#deliver = handler; return () => {}; },
      startStream: async (
        options: { maxFps: number; maxLongSide: number }, _signal: AbortSignal, started: (info: object) => boolean,
      ) => {
        this.requests.push({ maxFps: options.maxFps, maxLongSide: options.maxLongSide });
        const streamId = this.requests.length;
        if (this.answering) await this.answering;
        this.#longSide = Math.min(options.maxLongSide || Infinity, this.native);
        if (started(this.#info(streamId))) this.running = streamId;
      },
      hostTimeToPageMs: () => undefined, roundTripMs: () => undefined,
      frameDisplayed() {}, frameSkipped() {}, frameDropped() {}, framesDiscarded() {},
      send: (message: { type: string }) => this.sent.push(message),
    };
    const context = { setTransform() {}, rotate() {}, drawImage() {} };
    return new Mirror({
      connection: connection as never,
      protocol: { quarterTurns: () => 0, decoderConfig: () => ({ codec: 'avc1.640028', description: new Uint8Array() }) } as never,
      canvas: { getContext: () => context, style: this.canvasStyle, hidden: true, width: 0, height: 0 } as never,
      stage: { id: stageId, dataset: {}, ...this.stage } as never,
      codecPreference: 'h264',
      followsDisplayRate: true,
      inUse: () => this.touching,
      frame: this.drawsFrame ? { body: { hidden: true, style: { setProperty() {} } } as never } : {},
      onChange: () => { this.changes += 1; },
    });
  }

  #longSide = 0;

  #info(streamId: number) {
    const { pointWidth, pointHeight } = this.points;
    return {
      streamId, deviceId: 'DEV-1', codec: 'h264', orientation: 'portrait',
      width: Math.round(this.#longSide * pointWidth / pointHeight), height: this.#longSide, pointWidth, pointHeight,
    };
  }

  /** Gives the device a screen of `points`, and its pictures the shape of that screen. */
  showScreen(points: { pointWidth: number; pointHeight: number }) {
    this.points = points;
    this.picturePixels = { displayWidth: points.pointWidth, displayHeight: points.pointHeight };
  }

  /** Folds the device to a screen of `points`, whose first picture then comes. */
  fold(points: { pointWidth: number; pointHeight: number }, posture: 'open' | 'closed') {
    this.showScreen(points);
    this.#reports.get('streamFormat')!({ info: this.#info(this.running) });
    this.#reports.get('postureChanged')!({
      streamId: this.running, posture, hingeAngle: posture === 'open' ? 180 : 0, displayRevision: (this.#revision += 1),
    });
    this.picture();
  }

  #revision = 0;

  /** Gives the page a keyframe of its stream, for its decoder to show or fail on. */
  keyframe() {
    this.#deliver?.({
      type: 'videoFrame', streamId: this.running, keyframe: true, captureTimeUs: (this.#timestamp += 1000),
      parameterSets: [new Uint8Array([1])], data: new Uint8Array(3),
    });
  }

  /** Moves the window to a display with another refresh rate, and lets the page measure it. */
  move(t: TestContext, hz: number) {
    this.display = { ...this.display, availLeft: this.display.availLeft + 1920, hz };
    t.mock.timers.tick(2000);
    this.refresh(40);
  }

  /** Starts a mirror and shows its first picture. */
  async live(primaries?: string, stageId?: string, device?: object): Promise<Mirror> {
    const mirror = this.mirror(stageId);
    await mirror.show('DEV-1', device as never);
    this.picture(primaries);
    assert.equal(mirror.status, 'live');
    return mirror;
  }

  /** Shows a picture of the stream, `decodeMs` after it came. */
  picture(primaries?: string, decodeMs = 0) {
    this.keyframe();
    this.now += decodeMs;
    this.decoder!.show(primaries);
    this.refresh(3);
  }

  /** Shows pictures for `seconds` that take the page too long to decode, or that do not. */
  watch(seconds: number, { slow }: { slow: boolean }) {
    for (const end = this.now + seconds * 1000; this.now < end;) this.picture(undefined, slow ? 80 : 2);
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

test('a new refresh rate waits until nothing goes on with the stream', async (t) => {
  // A tile of the canvas, and the page's own stage, which asks for the exact size as well.
  for (const stageId of ['tile', 'stage']) {
    const page = new Page(t);
    page.display.availLeft = stageId === 'stage' ? -1920 : -3840;
    const stop = followDisplayRate();
    page.refresh(40);
    const mirror = await page.live(undefined, stageId);
    try {
      t.mock.timers.tick(3000);
      const before = page.requests.length;
      const rate = displayFps();
      assert.equal(page.requests.at(-1)!.maxFps, rate);
      const other = rate === 60 ? 120 : 60;

      // A flow is being recorded, which the host would end with the stream.
      const release = holdStream('DEV-1');
      page.move(t, other);
      assert.equal(displayFps(), other);
      t.mock.timers.tick(10_000);
      assert.equal(page.requests.length, before, `${stageId}: a held stream was replaced`);
      // And then a finger is down.
      mirror.inputSent();
      release();
      t.mock.timers.tick(1000);
      assert.equal(page.requests.length, before, `${stageId}: a gesture was cut off`);

      page.refresh(300);
      t.mock.timers.tick(3000);
      assert.deepEqual(page.requests.slice(before).map(({ maxFps }) => maxFps), [other], stageId);
    } finally {
      mirror.destroy();
      stop();
      t.mock.reset();
      t.mock.timers.reset();
    }
  }
});

test('a display with another pixel ratio is measured in time for the stream asked for at its size', async (t) => {
  const page = new Page(t);
  page.display = { ...page.display, availLeft: 9000 };
  const stop = followDisplayRate();
  page.refresh(40);
  assert.equal(displayFps(), 60);
  const mirror = await page.live(undefined, 'stage');
  try {
    await page.pass(t, 3000);
    // To a sharper and quicker display, and back.
    for (const [ratio, hz] of [[2, 120], [1, 60]] as const) {
      const before = page.requests.length;
      const old = page.pixelRatio;
      page.display = { ...page.display, availLeft: page.display.availLeft + 1920, hz };
      page.pixelRatio = ratio;
      page.mediaChanged(`(resolution: ${old}dppx)`);
      await page.pass(t, 3000);
      assert.deepEqual(page.requests.slice(before).map(({ maxFps }) => maxFps), [hz]);
      // The new stream's first picture, without which the page asks for nothing else.
      page.keyframe();
      page.decoder!.show();
      page.refresh(3);
    }
  } finally {
    mirror.destroy();
    stop();
  }
  assert.ok(page.queries.every(({ listeners }) => listeners.size === 0), 'a page that is gone listens to nothing');
});

test('another size waits for a flow and for a gesture, but not until the device is not in use', async (t) => {
  const page = new Page(t);
  const mirror = await page.live(undefined, 'stage');
  const sharper = () => {
    const old = page.pixelRatio;
    page.pixelRatio += 1;
    page.mediaChanged(`(resolution: ${old}dppx)`);
  };
  const next = () => {
    page.keyframe();
    page.decoder!.show();
    page.refresh(3);
  };
  try {
    await page.pass(t, 3000);
    let before = page.requests.length;
    const release = holdStream('DEV-1');
    sharper();
    await page.pass(t, 10_000);
    assert.equal(page.requests.length, before, 'a flow was cut off');
    page.touching = true;
    release();
    await page.pass(t, 10_000);
    assert.equal(page.requests.length, before, 'a gesture was cut off');
    page.touching = false;
    await page.pass(t, 500);
    assert.equal(page.requests.length, before + 1);
    next();

    before = page.requests.length;
    sharper();
    for (let tap = 0; tap < 5; tap += 1) {
      mirror.inputSent();
      await page.pass(t, 100);
    }
    assert.equal(page.requests.length, before + 1, 'a device used again and again kept a picture of the wrong size');
  } finally {
    mirror.destroy();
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
    // A flow goes on with the stream it began on, with fewer of its pictures shown.
    const release = holdStream('DEV-1');
    page.keyframe();
    page.decoder!.fail();
    assert.equal(mirror.softwareDecoding, true);
    t.mock.timers.tick(10_000);
    assert.equal(page.requests.at(-1)!.maxFps, 120);
    release();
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

/** A page of a hub, which gives its stream another quality on its own. */
async function hosted(t: TestContext, change: (page: Page) => void = () => {}, device?: object) {
  const page = new Page(t);
  page.config = { fleetHub: true };
  change(page);
  // Not the page's own stage, which asks for the exact size on its own.
  const mirror = await page.live(undefined, 'tile', device);
  await page.pass(t, 1000);
  return { page, mirror };
}

test('another quality waits for a flow and for a gesture, and is asked for once they are over', async (t) => {
  const { page, mirror } = await hosted(t);
  try {
    const before = page.requests.length;
    const release = holdStream('DEV-1');
    // However long it takes, the next stream is one step down: none of the others was tried.
    page.watch(20, { slow: true });
    await page.pass(t, 1000);
    assert.equal(page.requests.length, before, 'a flow was cut off');
    page.touching = true;
    release();
    await page.pass(t, 1000);
    assert.equal(page.requests.length, before, 'a gesture was cut off');
    page.touching = false;
    await page.pass(t, 1000);
    assert.deepEqual(page.requests.slice(before).map(({ maxFps }) => maxFps), [24]);
  } finally {
    mirror.destroy();
  }
});

test('a quality that is no longer wanted when the device is let go of is not asked for', async (t) => {
  const { page, mirror } = await hosted(t);
  try {
    const before = page.requests.length;
    const release = holdStream('DEV-1');
    page.watch(6, { slow: true });
    page.watch(15, { slow: false });
    release();
    await page.pass(t, 3000);
    assert.equal(page.requests.length, before);
    // The page still judges its stream after that.
    page.watch(6, { slow: true });
    assert.equal(page.requests.at(-1)!.maxFps, 24);
  } finally {
    mirror.destroy();
  }
});

test('a finger that goes down before the host answers keeps the stream, and the quality comes after it', async (t) => {
  const { page, mirror } = await hosted(t);
  try {
    const running = page.running;
    const before = page.requests.length;
    let answer!: () => void;
    page.answering = new Promise((resolve) => { answer = resolve; });
    page.watch(6, { slow: true });
    assert.equal(page.requests.length, before + 1);
    page.touching = true;
    answer();
    await page.pass(t, 1000);
    assert.equal(page.running, running, 'the new stream ended the gesture');
    assert.equal(page.requests.length, before + 1);
    page.touching = false;
    await page.pass(t, 1000);
    assert.deepEqual(page.requests.slice(before).map(({ maxFps }) => maxFps), [24, 24]);
    assert.equal(page.running, before + 2);
  } finally {
    mirror.destroy();
  }
});

test('a smaller size that had to wait is still asked for when it is only a little smaller', async (t) => {
  const { page, mirror } = await hosted(t, (page) => { page.stage = { clientWidth: 300, clientHeight: 380 }; });
  try {
    const size = mirror.frame!.height;
    assert.ok(size > 320 && size < 320 * 1.25, `the screen is shown ${size} long`);
    for (const fps of [24, 15]) {
      page.watch(6, { slow: true });
      await page.pass(t, 100);
      assert.deepEqual(page.requests.at(-1), { maxFps: fps, maxLongSide: size });
      page.picture();
    }
    const before = page.requests.length;
    const release = holdStream('DEV-1');
    page.watch(8, { slow: true });
    release();
    await page.pass(t, 1000);
    assert.deepEqual(page.requests.slice(before), [{ maxFps: 15, maxLongSide: 320 }]);
  } finally {
    mirror.destroy();
  }
});

test('the stream of a recording that ends during a flow goes back to the size shown after it', async (t) => {
  const { page, mirror } = await hosted(t, (page) => {
    page.config = {};
    page.native = 900;
  }, { id: 'DEV-1', platform: 'ios', kind: 'simulator', name: 'Test iPhone' });
  try {
    const shown = mirror.frame!.height;
    assert.ok(shown < 900 && shown * 1.25 > 900, `the screen is shown ${shown} long`);
    const recording = new AbortController();
    const ready = mirror.prepareRecording(recording.signal);
    await page.pass(t, 100);
    page.picture();
    await ready;
    assert.equal(page.requests.at(-1)!.maxLongSide, 0);
    const before = page.requests.length;
    const release = holdStream('DEV-1');
    recording.abort();
    await page.pass(t, 3000);
    assert.equal(page.requests.length, before, 'a flow was cut off');
    release();
    await page.pass(t, 1000);
    assert.deepEqual(page.requests.slice(before).map(({ maxLongSide }) => maxLongSide), [shown]);
  } finally {
    mirror.destroy();
  }
});

test('the place of the picture is the canvas\'s, which is not quite the screen\'s', async (t) => {
  const page = new Page(t);
  page.pixelRatio = 2;
  const mirror = await page.live();
  try {
    const screen = mirror.frame!;
    // Until the host sends the size asked for, the picture is scaled to the screen.
    assert.deepEqual(mirror.pictureFrame, screen);
    page.picturePixels = { displayWidth: screen.width * 2 + 2, displayHeight: screen.height * 2 };
    page.picture();
    const place = mirror.pictureFrame!;
    assert.deepEqual(place, { ...screen, x: screen.x - 0.5, width: screen.width + 1 });
    assert.deepEqual([page.canvasStyle.left, page.canvasStyle.width], [`${place.x}px`, `${place.width}px`]);
    assert.deepEqual(mirror.frame, screen, 'touches and highlights keep the screen\'s place');
  } finally {
    mirror.destroy();
  }
});

test('a device whose looks change is drawn anew on the stream it has', async (t) => {
  const page = new Page(t);
  page.drawsFrame = true;
  const device = {
    id: 'DEV-1', platform: 'ios', kind: 'physical', name: 'Test iPhone', state: 'booted', canBoot: false,
    modelIdentifier: 'iPhone18,2', enclosureColor: '8',
  } as const;
  const mirror = await page.live(undefined, undefined, device);
  const metal = () => mirror.screenshotFrame('portrait')!.shape.metal;
  try {
    await page.pass(t, 1000);
    const { requests: { length: requests }, changes } = page;
    const first = metal();
    // The same list again.
    mirror.updateDevice({ ...device });
    assert.equal(page.changes, changes);
    // Another device, such as the one the page goes to next, is not this one.
    mirror.updateDevice({ ...device, id: 'DEV-2', enclosureColor: '9' });
    assert.equal(metal(), first);

    mirror.updateDevice({ ...device, enclosureColor: '9' });
    assert.notEqual(metal(), first);
    assert.equal(page.changes, changes + 1);
    assert.equal(mirror.recordingFrame()!.frame!.shape.metal, metal(), 'a recording is framed in the new colour');

    const place = mirror.frame!;
    mirror.updateDevice({ ...device, modelIdentifier: 'iPhone10,1' });
    assert.notDeepEqual(mirror.frame, place, 'the frame of another model leaves the screen another place');
    mirror.updateDevice(device);
    assert.deepEqual(mirror.frame, place);
    await page.pass(t, 1000);
    assert.equal(page.requests.length, requests, 'the stream was started again');
    assert.equal(mirror.status, 'live');
  } finally {
    mirror.destroy();
  }
});

test('a foldable\'s stream the page did not take leaves the size for both screens to be asked for', async (t) => {
  const page = new Page(t);
  // The width decides the size of both screens, and the cover is the longer one by a little.
  page.stage = { clientWidth: 500, clientHeight: 900 };
  const inner = { pointWidth: 669, pointHeight: 951 };
  page.showScreen(inner);
  const mirror = await page.live(undefined, 'tile', {
    id: 'DEV-1', platform: 'ios', kind: 'simulator', name: 'Test iPhone', modelIdentifier: 'iPhone19,4',
  });
  try {
    page.fold(inner, 'open');
    await page.pass(t, 1000);
    page.picture();
    await page.pass(t, 1000);
    const before = page.requests.length;
    const running = page.running;
    const shown = page.requests.at(-1)!.maxLongSide;

    let answer!: () => void;
    page.answering = new Promise((resolve) => { answer = resolve; });
    page.fold({ pointWidth: 466, pointHeight: 678 }, 'closed');
    await page.pass(t, 1000);
    const wanted = page.requests.at(-1)!.maxLongSide;
    assert.equal(page.requests.length, before + 1);
    assert.ok(wanted > shown + 2 && wanted < shown * 1.15, `asked for ${shown}, then ${wanted}`);
    // A finger is down by the time the host answers.
    page.touching = true;
    answer();
    await page.pass(t, 1000);
    assert.equal(page.running, running, 'the new stream ended the gesture');
    page.touching = false;
    await page.pass(t, 1000);
    assert.deepEqual(page.requests.slice(before).map(({ maxLongSide }) => maxLongSide), [wanted, wanted]);
    assert.equal(page.running, before + 2);
    page.picture();
    await page.pass(t, 3000);
    assert.equal(page.requests.length, before + 2, 'a stream sized for both screens was asked for again');
  } finally {
    mirror.destroy();
  }
});
