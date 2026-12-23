import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test, type TestContext } from 'node:test';
import { SoftwareVideoDecoder, type SoftwareSample } from '../../Web/src/lib/softwareVideo.ts';
import { SoftwareDecoder, initSync } from '../../Web/src/pkg/tether_h264_wasm.js';
import * as protocol from '../../Web/src/pkg/tether_remote_wasm.js';

initSync({ module: readFileSync(new URL('../../Web/src/pkg/tether_h264_wasm_bg.wasm', import.meta.url)) });
protocol.initSync({ module: readFileSync(new URL('../../Web/src/pkg/tether_remote_wasm_bg.wasm', import.meta.url)) });

const bytes = (hex: string) => new Uint8Array(Buffer.from(hex, 'hex'));
const config = protocol.decoderConfig([
  bytes('6764000aacb44bf11350202064000003000400000300f23c489a80'), bytes('68ee0f2c8b'),
]);
const red = bytes('0000001a65888404bffee8c9fccb2b2fe3d437b34629b349a71bb0702fe1');
const blue = bytes('0000001d419a22087fd1dbfe49d9fff884b874de6595eec1dccfa58fcc0608f7c0');

test('the two WASM modules agree on AVCC, picture cropping, keyframes and deltas', () => {
  assert.throws(() => new SoftwareDecoder(new Uint8Array()));
  const decoder = new SoftwareDecoder(config.description);
  try {
    assert.deepEqual([decoder.width, decoder.height], [32, 18]);
    assert.throws(() => decoder.decode(blue));
    const first = decoder.decode(red);
    const second = decoder.decode(blue);
    assert.equal(first.length, 32 * 18 * 4);
    assert.equal(second.length, first.length);
    assert.ok(first[0] > 245 && first[2] < 10 && first[3] === 255);
    assert.ok(second[2] > 245 && second[0] < 10 && second[3] === 255);
    assert.throws(() => decoder.decode(red.subarray(0, -1)));
  } finally {
    decoder.free();
  }
});

test('the WASM decoder accepts a constrained high keyframe from the demo host', () => {
  const demo = protocol.decoderConfig([bytes('27640c1eac1314110e0f79249a80808083c2010846'), bytes('28ee3cb0')]);
  const decoder = new SoftwareDecoder(demo.description);
  try {
    const picture = decoder.decode(bytes(
      '0000010a25b80040008cffc224dc77ff8c25f07039d664fd64692edcb6a86da987c8b719cabfaf452cdebb9c1ac58183'
      + '91900005c3f81055acdb672edf80001217777291842ea5cf4b45befbcf9c8f6aa003b6380b06cbacef2aa83c133f6800'
      + '40dcc74c8785ca99d1467899064dfffef68e5e0f42c2fad47afef96ce26e5d3174a4e88d4878724c34df239f04211f1c'
      + 'd44185f0df42d7040b2251db6d6277d5f7f482a13a053b38600495acd017f7cf32764e2a69935d058594a599fc27d40c'
      + '948194bd629f325c348ab6f1d0f5f7a63baca747a0ad10259b632d04ea5269c216abcfc2294a780779ebfdfc305d1292'
      + '58d16e5c8fc76368d6cf3930169635c2cd31cbee64469514f4580fa38d30',
    ));
    assert.deepEqual([decoder.width, decoder.height, picture.length], [218, 474, 218 * 474 * 4]);
    assert.equal(picture.at(-1), 255);
  } finally {
    decoder.free();
  }
});

function fixture(context: TestContext) {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const saved = Object.getOwnPropertyDescriptor(globalThis, 'Worker');
  const sent: SoftwareSample[] = [];
  const drawn: number[] = [];
  const spaces: Array<PredefinedColorSpace | undefined> = [];
  const errors: Error[] = [];
  const closed: number[] = [];
  let worker: FakeWorker;
  class FakeWorker {
    terminations = 0;
    onmessage!: (event: { data: unknown }) => void;
    onmessageerror!: () => void;
    onerror!: () => void;
    constructor() { worker = this; }
    postMessage(sample: SoftwareSample) { sent.push(sample); }
    terminate() { this.terminations++; }
    picture(id: number, colorSpace?: PredefinedColorSpace) {
      this.onmessage({ data: { bitmap: { width: 32, height: 18, close: () => closed.push(id) }, colorSpace } });
    }
  }
  Object.defineProperty(globalThis, 'Worker', { value: FakeWorker, configurable: true });
  const decoder = new SoftwareVideoDecoder({
    output(timestamp, picture) {
      drawn.push(timestamp);
      spaces.push(picture.colorSpace);
      picture.close();
    },
    error: (error) => errors.push(error),
  });
  context.after(() => {
    decoder.close();
    if (saved) Object.defineProperty(globalThis, 'Worker', saved);
    else Reflect.deleteProperty(globalThis, 'Worker');
  });
  return { decoder, worker: worker!, sent, drawn, spaces, errors, closed };
}

test('the worker receives one sample at a time and only the first carries configuration', (context) => {
  const { decoder, worker, sent, drawn, closed, errors } = fixture(context);
  assert.throws(() => decoder.decode(red, 100));
  assert.throws(() => decoder.configure({ ...config, codec: 'hevc' }));
  decoder.configure(config);
  decoder.decode(red, 100);
  decoder.decode(blue, 200);
  assert.equal(decoder.decodeQueueSize, 2);
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0].description, config.description);
  worker.picture(1);
  assert.equal(sent.length, 2);
  assert.equal(sent[1].description, undefined);
  worker.picture(2);
  context.mock.timers.tick(9000);
  assert.deepEqual(drawn, [100, 200]);
  assert.deepEqual(closed, [1, 2]);
  assert.deepEqual(errors, []);
  assert.equal(decoder.decodeQueueSize, 0);
});

test('the worker is told the colour space of a Display P3 stream, and its pictures carry it', (context) => {
  const { decoder, worker, sent, spaces } = fixture(context);
  decoder.configure(config);
  decoder.decode(red, 100);
  assert.equal(sent[0].colorSpace, 'srgb');
  worker.picture(1, 'srgb');
  decoder.configure({ ...config, colorSpace: { primaries: 'smpte432' as VideoColorPrimaries, transfer: 'bt709', matrix: 'bt709' } });
  decoder.decode(red, 200);
  decoder.decode(blue, 300);
  assert.equal(sent[1].colorSpace, 'display-p3');
  worker.picture(2, 'display-p3');
  // Only the sample that carries the configuration says it; the worker keeps it.
  assert.equal(sent[2].colorSpace, undefined);
  worker.picture(3, 'display-p3');
  assert.deepEqual(spaces, ['srgb', 'display-p3', 'display-p3']);
});

test('reconfiguration and close discard stale pictures, queued deltas and late errors', (context) => {
  const { decoder, worker, sent, drawn, closed, errors } = fixture(context);
  decoder.configure(config);
  decoder.decode(red, 100);
  decoder.decode(blue, 200);
  decoder.reset();
  assert.equal(decoder.decodeQueueSize, 0);
  decoder.configure(config);
  decoder.decode(red, 300);
  worker.picture(1);
  assert.equal(sent.length, 2);
  assert.deepEqual(sent[1].description, config.description);
  worker.picture(3);
  decoder.decode(blue, 400);
  decoder.close();
  decoder.close();
  worker.picture(4);
  worker.onerror();
  context.mock.timers.tick(9000);
  assert.deepEqual(drawn, [300]);
  assert.deepEqual(closed, [1, 3, 4]);
  assert.deepEqual(errors, []);
  assert.equal(worker.terminations, 1);
  assert.throws(() => decoder.configure(config));
});

for (const cause of ['timeout', 'message', 'load', 'send', 'decode']) {
  test(`software decoder reports a ${cause} failure once and releases the worker`, async (context) => {
    const { decoder, worker, errors } = fixture(context);
    decoder.configure(config);
    decoder.decode(red, 100);
    decoder.decode(blue, 200);
    if (cause === 'timeout') context.mock.timers.tick(8000);
    if (cause === 'message') worker.onmessageerror();
    if (cause === 'load') worker.onerror();
    if (cause === 'send') {
      worker.postMessage = () => { throw new Error('Could not clone'); };
      worker.picture(1);
      await Promise.resolve();
    }
    if (cause === 'decode') worker.onmessage({ data: { error: 'Invalid sample', unsupported: false } });
    assert.equal(decoder.state, 'closed');
    worker.onerror();
    context.mock.timers.tick(9000);
    assert.equal(decoder.decodeQueueSize, 0);
    assert.equal(worker.terminations, 1);
    assert.equal(errors.length, 1);
    assert.equal(errors[0].name, cause === 'decode' ? 'Error' : 'NotSupportedError');
  });
}
