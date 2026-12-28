import assert from 'node:assert/strict';
import test, { type TestContext } from 'node:test';
import { DEFAULT_FRAME_COLORS } from '../../Web/src/lib/framedScreenshot.ts';
import { shapeForDevice } from '../../Web/src/lib/frame.ts';
import { paintRecording, recordingSize, recordSession, saveRecording, startSessionRecording } from '../../Web/src/lib/sessionRecording.ts';
import { shortcutFor } from '../../Web/src/lib/shortcuts.ts';

const source = {
  image: { width: 800, height: 400 } as HTMLCanvasElement,
  frame: null,
  bounds: { x: 20, y: 10, width: 400, height: 200 },
};

test('Command-Shift-Y records; an extra modifier or no Command does not', () => {
  const keys = { code: 'KeyY', key: 'Y', metaKey: true, shiftKey: true, ctrlKey: false, altKey: false };
  assert.equal(shortcutFor(keys, true), 'record');
  assert.equal(shortcutFor(keys, false), null);
  for (const change of [{ metaKey: false }, { shiftKey: false }, { ctrlKey: true }, { altKey: true }]) {
    assert.equal(shortcutFor({ ...keys, ...change }, true), null);
  }
});

function drawing() {
  const calls: Array<[string, ...unknown[]]> = [];
  const canvas = { width: 800, height: 400 };
  const context = new Proxy({ canvas }, {
    get(target, key) {
      if (key === 'canvas') return target.canvas;
      if (key === 'createLinearGradient') return () => ({ addColorStop() {} });
      return (...args) => calls.push([String(key), ...args]);
    },
  }) as unknown as CanvasRenderingContext2D;
  return { context, calls, canvas };
}

test('rotation and folding fit the first canvas; white touch marks follow the screen, not the page', () => {
  assert.deepEqual(recordingSize(source.image), { width: 800, height: 400 });
  assert.deepEqual(recordingSize({ width: 1440, height: 2880 }), { width: 960, height: 1920 });
  assert.deepEqual(recordingSize({ width: 2048, height: 2732 }, true), { width: 2048, height: 2732 });
  assert.deepEqual(recordingSize({ width: 2723, height: 1307 }, true), { width: 2724, height: 1308 });
  assert.deepEqual(recordingSize({ width: 4098, height: 800 }, true), { width: 4096, height: 800 });
  assert.deepEqual(recordingSize({ width: 4096, height: 4096 }, true), { width: 2896, height: 2896 });
  assert.deepEqual(recordingSize({ width: 3840, height: 2160 }, true), { width: 3840, height: 2160 });
  for (const width of [0, -1, 1.5, NaN, Infinity]) {
    assert.throws(() => recordingSize({ width, height: 100 }, true), /live picture/);
  }
  const { context, calls, canvas } = drawing();
  const image = { width: 400, height: 800 } as HTMLCanvasElement;
  const touches = [{ id: 1, x: 120, y: 110 }, { id: 2, x: 120, y: 110, hover: true }, { id: 3, x: 0, y: 0 }];
  paintRecording(context, { ...source, image }, touches, DEFAULT_FRAME_COLORS);
  assert.deepEqual(calls.find(([name]) => name === 'translate'), ['translate', 300, 0]);
  assert.deepEqual(calls.find(([name]) => name === 'scale'), ['scale', 0.5, 0.5]);
  assert.deepEqual(calls.filter(([name]) => name === 'arc').map((call) => call.slice(1, 3)), [[100, 400]]);
  paintRecording(context, { ...source, image: { width: 800, height: 800 } as HTMLCanvasElement }, [], DEFAULT_FRAME_COLORS);
  assert.deepEqual(calls.filter(([name]) => name === 'translate').at(-1), ['translate', 200, 0]);
  assert.deepEqual(canvas, { width: 800, height: 400 });
});

test('native iPhone recordings place pixels and touches inside the bezel across all rotations', () => {
  const phone = { name: 'Test iPhone', model: 'iPhone 17 Pro', platform: 'ios', kind: 'simulator' };
  const shape = shapeForDevice(phone as never, 402, 874, false);
  for (const turns of [0, 1, 2, 3]) {
    const { context, calls, canvas } = drawing();
    Object.assign(canvas, { width: 1308, height: 2724 });
    const landscape = turns % 2 === 1;
    const width = landscape ? 2622 : 1206;
    const height = landscape ? 1206 : 2622;
    const image = { width, height } as HTMLCanvasElement;
    const bounds = { x: 20, y: 10, width: width / 6, height: height / 6 };
    const frame = { shape, pointWidth: 402, pointHeight: 874, turns };
    const touches = [{ id: 1, x: bounds.x + bounds.width / 4, y: bounds.y + bounds.height / 2 }];
    paintRecording(context, { image, bounds, frame }, touches, DEFAULT_FRAME_COLORS);
    const scale = landscape ? 1308 / 2724 : 1;
    assert.deepEqual(calls.find(([name]) => name === 'scale'), ['scale', scale, scale]);
    assert.deepEqual(calls.find(([name]) => name === 'drawImage'), ['drawImage', image, 51, 51, width, height]);
    assert.deepEqual(calls.find(([name]) => name === 'arc')?.slice(1, 3), [51 + width / 4, 51 + height / 2]);
  }
});

test('odd Pixel bezel dimensions pad without blurring the screen or displacing touches', () => {
  const phone = { name: 'Pixel 9', modelName: 'Pixel 9', platform: 'android', kind: 'emulator' };
  const shape = shapeForDevice(phone as never, 360, 808, false);
  for (const turns of [0, 1, 2, 3]) {
    const { context, calls, canvas } = drawing();
    const landscape = turns % 2 === 1;
    Object.assign(canvas, landscape ? { width: 2532, height: 1198 } : { width: 1198, height: 2532 });
    const image = (landscape ? { width: 2424, height: 1080 } : { width: 1080, height: 2424 }) as HTMLCanvasElement;
    const frame = { shape, pointWidth: 360, pointHeight: 808, turns };
    paintRecording(context, { ...source, image, frame }, [{ id: 1, x: 120, y: 110 }], DEFAULT_FRAME_COLORS);
    const translation = calls.find(([name]) => name === 'translate')!;
    const drawn = calls.find(([name]) => name === 'drawImage')!;
    assert.deepEqual(calls.find(([name]) => name === 'scale'), ['scale', 1, 1]);
    assert.deepEqual(drawn.slice(4), [image.width, image.height]);
    for (const axis of [1, 2]) assert.ok(Number.isInteger(Number(translation[axis]) + Number(drawn[axis + 1])));
    assert.deepEqual(calls.find(([name]) => name === 'arc')?.slice(1, 3),
      [Number(drawn[2]) + image.width / 4, Number(drawn[3]) + image.height / 2]);
  }
});

test('size fitting respects encoder limits in both orientations around block boundaries', () => {
  for (const width of [1, 719, 2049, 2896, 2897, 3840, 4095, 4096, 4097, 8192, Number.MAX_SAFE_INTEGER]) {
    for (const height of [1, 2160, 2896, 2897, 4096, 8193]) {
      const size = recordingSize({ width, height }, true);
      assert.deepEqual(recordingSize({ width: height, height: width }, true), { width: size.height, height: size.width });
      for (const side of Object.values(size)) assert.ok(side >= 2 && side <= 4096 && side % 2 === 0);
      assert.ok(Math.ceil(size.width / 16) * Math.ceil(size.height / 16) * 30 <= 983_040);
    }
  }
});

test('large square displays start at the capped bitrate', async context => {
  const capture = browser(context);
  const image = { width: 4096, height: 4096 } as HTMLCanvasElement;
  const session = capture.prepare(async () => true, () => ({ ...source, image }));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(capture.canvas.width, 2896);
  assert.equal(capture.canvas.height, 2896);
  assert.deepEqual(capture.rates, [24_000_000]);
  session.stop();
  capture.flush();
});

function browser(context: TestContext, mp4 = true) {
  context.mock.timers.enable({ apis: ['setInterval', 'setTimeout'] });
  const { context: brush, canvas, calls } = drawing();
  const track = { kind: 'video', stop: context.mock.fn() };
  const stream = { getTracks: () => [track] };
  const document = Object.assign(new EventTarget(), {
    hidden: false,
    createElement(tag: string) {
      assert.equal(tag, 'canvas');
      return Object.assign(canvas, { getContext: () => brush, captureStream: () => stream });
    },
  });
  const attempts: string[] = [];
  const rates: number[] = [];
  let recorder;
  class Recorder {
    static isTypeSupported = (type: string) => mp4 || type.startsWith('video/webm');
    state = 'inactive';
    constructor(received, { mimeType, videoBitsPerSecond }) {
      assert.equal(received, stream);
      attempts.push(mimeType);
      rates.push(videoBitsPerSecond);
      recorder = this;
    }
    start() { this.state = 'recording'; }
    stop() { this.state = 'inactive'; }
  }
  Object.assign(globalThis, {
    document, MediaRecorder: Recorder, getComputedStyle: () => ({ getPropertyValue: () => '' }),
  });
  context.after(() => {
    for (const key of ['document', 'MediaRecorder', 'getComputedStyle']) Reflect.deleteProperty(globalThis, key);
  });
  const input = { recordingTouches: null };
  const finished = context.mock.fn();
  const failed = context.mock.fn();
  const saving = context.mock.fn();
  const started = context.mock.fn();
  const cancelled = context.mock.fn();
  const start = (maxBytes?: number) => recordSession({ maxBytes, name: 'Test Phone', frame: () => source, input, finished, failed, saving });
  const prepare = (prepareRecording: (signal: AbortSignal) => Promise<boolean>, frame = () => source) =>
    startSessionRecording({
      name: 'Test Phone', mirror: { prepareRecording }, frame, input, finished, failed, saving, started, cancelled,
    });
  function flush() {
    recorder.ondataavailable({ data: new Blob(['movie']) });
    recorder.onstop();
  }
  function chunk(text: string, size: number) {
    recorder.ondataavailable({ data: Object.defineProperty(new Blob([text]), 'size', { value: size }) });
  }
  return { start, prepare, started, cancelled, canvas, rates, flush, chunk, input, calls, track, finished, failed, saving, attempts, document, error: () => recorder.onerror() };
}

test('large recordings save once at the cumulative threshold including the encoder tail', async context => {
  const capture = browser(context);
  const session = capture.start();
  capture.chunk('first', 512 * 1024 * 1024 - 1);
  capture.chunk('ignored', 0);
  assert.equal(capture.saving.mock.callCount(), 0);
  capture.chunk('second', 1);
  assert.equal(capture.saving.mock.callCount(), 1);
  assert.equal(capture.track.stop.mock.callCount(), 1);
  assert.equal(capture.input.recordingTouches, null);
  session.stop();
  capture.flush();
  capture.flush();
  assert.equal(capture.finished.mock.callCount(), 1);
  const [file, limited] = capture.finished.mock.calls[0].arguments;
  assert.equal(await file.text(), 'firstsecondmovie');
  assert.equal(limited, true);
});

for (const mib of [64, 1024]) {
  test('the hub can set a ' + mib + ' MiB threshold and the last chunk still arrives', async context => {
    const capture = browser(context);
    capture.start(mib * 1024 * 1024);
    capture.chunk('first', mib * 1024 * 1024 - 1);
    assert.equal(capture.saving.mock.callCount(), 0);
    capture.chunk('second', 2);
    assert.equal(capture.saving.mock.callCount(), 1);
    capture.flush();
    const [file, limited] = capture.finished.mock.calls[0].arguments;
    assert.equal(limited, true);
    assert.equal(await file.text(), 'firstsecondmovie');
  });
}

test('a manual stop stays manual if the final data crosses the limit', context => {
  const capture = browser(context);
  capture.start().stop();
  capture.chunk('tail', 513 * 1024 * 1024);
  capture.flush();
  assert.equal(capture.finished.mock.calls[0].arguments[1], false);
  assert.equal(capture.saving.mock.callCount(), 1);
});

test('losing access during automatic save still discards the movie', context => {
  const capture = browser(context, false);
  const session = capture.start();
  capture.chunk('large', 513 * 1024 * 1024);
  session.discard();
  capture.flush();
  assert.equal(capture.finished.mock.callCount(), 0);
  assert.equal(capture.saving.mock.callCount(), 1);
  assert.equal(capture.track.stop.mock.callCount(), 1);
});

test('recording waits for the new picture, keeps its pixels and releases resolution before saving', async (context) => {
  const capture = browser(context);
  const ready = Promise.withResolvers<boolean>();
  let signal!: AbortSignal;
  const frame = context.mock.fn(() => ({ ...source, image: { width: 1206, height: 2622 } as HTMLCanvasElement }));
  const session = capture.prepare(async (request) => { signal = request; return ready.promise; }, frame);
  assert.equal(capture.started.mock.callCount(), 0);
  assert.equal(frame.mock.callCount(), 0);
  assert.equal(capture.input.recordingTouches, null);
  ready.resolve(true);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(capture.started.mock.callCount(), 1);
  assert.equal(capture.canvas.width, 1206);
  assert.equal(capture.canvas.height, 2622);
  assert.equal(capture.rates[0], 1206 * 2622 * 3);
  assert.match(capture.attempts[0], /avc1\.42E033/);
  assert.equal(signal.aborted, false);
  session.stop();
  assert.equal(signal.aborted, true);
  assert.equal(capture.finished.mock.callCount(), 0);
  capture.flush();
  assert.equal(capture.finished.mock.callCount(), 1);
  assert.equal(capture.failed.mock.callCount(), 0);
});

for (const action of ['stop', 'discard', 'hide', 'timeout'] as const) {
  test(`${action} during setup prevents a late picture from starting a movie`, async (context) => {
    const capture = browser(context);
    const ready = Promise.withResolvers<boolean>();
    let signal!: AbortSignal;
    const session = capture.prepare(request => { signal = request; return ready.promise; });
    if (action === 'hide') {
      capture.document.hidden = true;
      capture.document.dispatchEvent(new Event('visibilitychange'));
    } else if (action === 'timeout') context.mock.timers.tick(10_000);
    else session[action]();
    assert.equal(signal.aborted, true);
    ready.resolve(true);
    await ready.promise;
    context.mock.timers.tick(20_000);
    assert.equal(capture.cancelled.mock.callCount(), action === 'stop' || action === 'hide' ? 1 : 0);
    assert.equal(capture.failed.mock.callCount(), action === 'timeout' ? 1 : 0);
    assert.equal(capture.started.mock.callCount(), 0);
    assert.deepEqual(capture.attempts, []);
    assert.equal(capture.input.recordingTouches, null);
  });
}

test('denied streams, unsupported encoders and loss of session access return the full-size stream', async (context) => {
  const capture = browser(context);
  const signals: AbortSignal[] = [];
  const prepare = async (signal: AbortSignal) => { signals.push(signal); return true; };
  capture.prepare(async signal => { signals.push(signal); throw new Error('Stream denied'); });
  await Promise.resolve();
  assert.equal(capture.failed.mock.calls[0].arguments[0], 'Stream denied');
  const formats = context.mock.method(MediaRecorder, 'isTypeSupported', () => false);
  capture.prepare(prepare);
  await Promise.resolve();
  assert.match(capture.failed.mock.calls[1].arguments[0], /browser can’t record/);
  formats.mock.restore();
  let allowed = true;
  capture.prepare(prepare, () => {
    if (!allowed) throw new Error('Session ended');
    return source;
  });
  await Promise.resolve();
  allowed = false;
  context.mock.timers.tick(40);
  capture.flush();
  assert.equal(capture.failed.mock.calls[2].arguments[0], 'Session ended');
  assert.equal(capture.started.mock.callCount(), 1);
  assert.equal(capture.finished.mock.callCount(), 0);
  assert.equal(capture.input.recordingTouches, null);
  assert.deepEqual(signals.map(signal => signal.aborted), [true, true, true]);
});

test('a hidden tab finalizes a silent H.264 movie once and releases the stream and touch observer', async (context) => {
  const capture = browser(context);
  const session = capture.start();
  assert.match(capture.attempts[0], /^video\/mp4;codecs=avc1/);
  capture.input.recordingTouches.set([{ x: 110, y: 102, id: 3 }]);
  context.mock.timers.tick(40);
  assert.ok(capture.calls.some(([name]) => name === 'arc'));
  capture.document.hidden = true;
  capture.document.dispatchEvent(new Event('visibilitychange'));
  session.stop();
  assert.equal(capture.saving.mock.callCount(), 1);
  assert.equal(capture.input.recordingTouches, null);
  assert.equal(capture.track.stop.mock.callCount(), 1);
  capture.flush();
  const [file] = capture.finished.mock.calls[0].arguments;
  assert.match(file.name, /\.mp4$/);
  assert.equal(file.type, 'video/mp4');
  assert.equal(await file.text(), 'movie');
  const drawn = capture.calls.length;
  context.mock.timers.tick(100);
  assert.equal(capture.calls.length, drawn);
  assert.equal(capture.failed.mock.callCount(), 0);
});

test('leaving a session discards even a pending stop; recorder errors do not save or leak tracks', (context) => {
  const capture = browser(context);
  const session = capture.start();
  session.stop();
  session.discard();
  capture.flush();
  assert.equal(capture.finished.mock.callCount(), 0);
  capture.start();
  capture.error();
  capture.flush();
  assert.equal(capture.input.recordingTouches, null);
  assert.equal(capture.failed.mock.callCount(), 1);
  assert.equal(capture.finished.mock.callCount(), 0);
});

test('WebM is the fallback; an unsupported encoder releases the canvas stream', (context) => {
  const capture = browser(context, false);
  capture.start().stop();
  capture.flush();
  const [file] = capture.finished.mock.calls[0].arguments;
  assert.match(file.name, /\.webm$/);
  assert.equal(file.type, 'video/webm');
  context.mock.method(MediaRecorder, 'isTypeSupported', () => false);
  const previous = capture.track.stop.mock.callCount();
  assert.throws(capture.start, /browser can’t record/);
  assert.equal(capture.track.stop.mock.callCount(), previous + 1);
  assert.equal(capture.input.recordingTouches, null);
});

test('only a build recording is shared; a refused upload still downloads, and a blocked download still uploads', async (context) => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const click = context.mock.fn();
  const link = { click, remove() {} };
  Object.assign(globalThis, { document: { createElement: () => link, body: { append() {} } } });
  context.after(() => Reflect.deleteProperty(globalThis, 'document'));
  context.mock.method(URL, 'createObjectURL', () => 'blob:movie');
  const signal = new AbortController().signal;
  const file = new File(['movie'], 'Test Phone.webm', { type: 'video/webm' });
  const request = context.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(path, '/api/v1/recordings/upload?buildId=42');
    assert.equal(options.method, 'POST');
    assert.equal(options.credentials, 'same-origin');
    assert.equal(options.redirect, 'error');
    assert.deepEqual([...options.body.keys()], ['file']);
    assert.equal(await options.body.get('file').text(), 'movie');
    return Response.json({ error: 'Recording too large.' }, { status: 413 });
  });
  assert.equal((await saveRecording(file, null, signal)).error, false);
  assert.equal(request.mock.callCount(), 0);
  const denied = await saveRecording(file, 42, signal);
  assert.equal(denied.error, true);
  assert.equal(denied.uploaded, false);
  assert.equal(denied.unsaved, false);
  assert.match(denied.text, /Downloading.*Recording too large/);
  assert.equal(click.mock.callCount(), 2);
  click.mock.mockImplementation(() => { throw new Error('Disabled'); });
  // With no build to upload to, dismissing this notice would discard the only copy.
  assert.equal((await saveRecording(file, null, signal)).unsaved, true);
  request.mock.mockImplementation(async () => Response.json({ id: 7 }, { status: 201 }));
  const saved = await saveRecording(file, 42, signal);
  assert.equal(saved.error, true);
  assert.equal(saved.uploaded, true);
  assert.equal(saved.unsaved, false);
  assert.match(saved.text, /Couldn’t start the download.*Saved to the build/);
  assert.equal(request.mock.callCount(), 2);
});
