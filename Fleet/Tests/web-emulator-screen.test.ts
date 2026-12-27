import assert from 'node:assert/strict';
import test from 'node:test';
import { display, jpeg, position, screenPath } from '../Web/src/emulatorScreen.ts';

test('open only a reserved screen with both identifiers and no handover', () => {
  const row = { status: 'reserved', sessionId: 'one', revision: 'r2', browserScreen: true };
  const url = screenPath('booking', 'mine', row);
  assert.equal(url, '/api/account/bookings/booking/mine/screen?sessionId=one&revision=r2');
  for (const extra of [{ status: 'attached' }, { browserScreen: false }, { sessionId: null },
    { revision: null }, { handover: 'open' }, { retention: 'none' as const }]) {
    assert.equal(screenPath('booking', 'mine', { ...row, ...extra }), undefined);
  }
});

test('map the rotated canvas to fractions of the unturned screen, including drags outside', () => {
  const box = { left: 20, top: 30, width: 120, height: 200 } as DOMRectReadOnly;
  assert.deepEqual(position(box, 50, 130), { x: 0.25, y: 0.5 });
  assert.deepEqual(position(box, 50, 130, -1), { x: 0.5, y: 0.25 });
  assert.deepEqual(position(box, 50, 130, 1), { x: 0.5, y: 0.75 });
  assert.deepEqual(position(box, 0, 250, 2), { x: 1, y: 0 });
});

function frame(n: number) {
  return Uint8Array.of(1, 2, 1, ...new Array(13).fill(0), 255, 216, n).buffer;
}

test('strip the header only from JPEG pictures', async () => {
  assert.deepEqual([...await jpeg(frame(9)).bytes()], [255, 216, 9]);
  assert.throws(() => jpeg(new ArrayBuffer(16)));
  const h264 = frame(9);
  new Uint8Array(h264)[1] = 1;
  assert.throws(() => jpeg(h264));
});

test('a slow decode keeps only the newest frame and a late decode cannot repaint a closed lease', async t => {
  const saved = new Map<string, PropertyDescriptor | undefined>();
  function replace(name: string, value: unknown) {
    saved.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true });
  }
  t.after(() => {
    viewer.close();
    for (const [name, old] of saved) {
      if (old) Object.defineProperty(globalThis, name, old);
      else Reflect.deleteProperty(globalThis, name);
    }
  });
  let socket: Socket;
  const inputs: unknown[] = [], draws: number[] = [], decoded: number[] = [], closed: number[] = [];
  class Socket {
    static OPEN = 1;
    readyState = 1;
    bufferedAmount = 0;
    onmessage!: (event: { data: unknown }) => void;
    constructor() { socket = this; }
    send(text: string) { inputs.push(JSON.parse(text)); }
    close() { this.readyState = 3; }
  }
  replace('WebSocket', Socket);
  replace('window', { setTimeout, addEventListener() {}, removeEventListener() {} });
  let finish: () => void;
  replace('createImageBitmap', async (blob: Blob) => {
    const n = (await blob.bytes())[2];
    decoded.push(n);
    await new Promise<void>(resolve => { finish = resolve; });
    return { n, width: 20, height: 40, close() { closed.push(n); } };
  });
  const context = { save() {}, restore() {}, translate() {}, rotate() {}, drawImage({ n }: { n: number }) { draws.push(n); } };
  const canvas = { getContext: () => context, setPointerCapture() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 20, height: 40 }) } as unknown as HTMLCanvasElement;
  const viewer = display(canvas, '/screen', () => {});
  viewer.send({ type: 'key', key: 'return' });
  assert.equal(inputs.length, 0);
  for (const n of [1, 2, 3]) socket!.onmessage({ data: frame(n) });
  await new Promise(resolve => setImmediate(resolve));
  finish!();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(decoded, [1, 3]);
  const tap = { button: 0, pointerId: 4, clientX: 5, clientY: 20 } as PointerEvent;
  canvas.onpointerdown!(tap);
  canvas.onpointerup!(tap);
  assert.deepEqual(inputs, ['begin', 'end'].map((phase, i) => ({
    seq: i + 1, type: 'touch', touches: [{ phase, finger: 0, x: 0.25, y: 0.5 }],
  })));
  viewer.close();
  finish!();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(draws, [1]);
  assert.deepEqual(closed, [1, 3]);
  assert.equal(canvas.width, 1);
  assert.equal(socket!.readyState, 3);
});
