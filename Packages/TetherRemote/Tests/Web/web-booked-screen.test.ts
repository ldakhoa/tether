import assert from 'node:assert/strict';
import { test } from 'node:test';
import { BookedScreen, EMULATOR, picture, screenInput, takeOpening } from '../../Web/src/lib/bookedScreen.ts';
import { openBooking } from '../../../TetherWebShared/bookingPage.ts';
import { Connection } from '../../Web/src/lib/connection.ts';

function frame(n: number) {
  return Uint8Array.of(1, 2, 1, ...new Array(12).fill(0), n, 255, 216, n).buffer;
}

test('the pairing reader cannot clear a dashboard fragment before the device page consumes it', t => {
  const entries = new Map<string, string>();
  const storage = {
    setItem: (key: string, value: string) => entries.set(key, value),
    getItem: (key: string) => entries.get(key) ?? null,
    removeItem: (key: string) => entries.delete(key),
  } as unknown as Storage;
  const path = '/api/account/bookings/test/own/screen?sessionId=one&revision=two';
  const address = new URL(openBooking(storage, path, 'abc'), 'https://example.test/');
  const properties = {
    sessionStorage: storage, location: address, history: { replaceState: () => { address.hash = ''; } },
  };
  for (const [key, value] of Object.entries(properties)) {
    const old = Object.getOwnPropertyDescriptor(globalThis, key);
    t.after(() => {
      if (old) Object.defineProperty(globalThis, key, old);
      else Reflect.deleteProperty(globalThis, key);
    });
    Object.defineProperty(globalThis, key, { configurable: true, value });
  }
  const pair = () => { address.hash = ''; return '123456'; };
  assert.deepEqual(takeOpening(pair), { booking: path, pairing: null });
  assert.equal(address.hash, '');
  assert.deepEqual(takeOpening(pair), { booking: null, pairing: null });
  address.pathname = '/';
  assert.deepEqual(takeOpening(pair), { booking: undefined, pairing: '123456' });
});

test('give only the JPEG payload and the worker clock to the existing decoder', () => {
  const one = picture(frame(7));
  assert.equal(one.captureTimeUs, 7);
  assert.equal(one.keyframe, true);
  assert.deepEqual([...one.data], [255, 216, 7]);
  assert.throws(() => picture(new ArrayBuffer(16)));
  const h264 = frame(9);
  new Uint8Array(h264)[1] = 1;
  assert.throws(() => picture(h264));
});

test('send only the chosen screen’s inputs, including ends after pointer cancellation', () => {
  const input = (fields: object) => screenInput({ deviceId: EMULATOR, ...fields });
  assert.equal(input({ deviceId: 'other', type: 'text', text: 'a' }), undefined);
  assert.equal(input({ type: 'callTool', tool: 'launch_app' }), undefined);
  assert.equal(input({ type: 'requestKeyframe', streamId: 2 }), undefined);
  assert.deepEqual(input({ type: 'button', button: 'back' }), { type: 'button', button: 'back' });
  assert.deepEqual(input({ type: 'button', button: 'appSwitcher' }), { type: 'button', button: 'app_switcher' });
  assert.deepEqual(input({ type: 'key', usage: 4, modifiers: 2 }), { type: 'key', key: 'control+a' });
  assert.deepEqual(input({ type: 'key', usage: 40, modifiers: 0 }), { type: 'key', key: 'return' });
  assert.deepEqual(input({ type: 'text', text: 'chào' }), { type: 'text', text: 'chào' });
  assert.deepEqual(input({ type: 'setOrientation', orientation: 'landscapeLeft' }),
    { type: 'orientation', orientation: 'landscape_left' });
  const phases = ['began', 'moved', 'ended', 'cancelled'];
  const fingers = phases.map((phase, finger) => ({ phase, finger, x: 0.2, y: 0.8 }));
  assert.deepEqual(input({ type: 'touches', touches: fingers }), {
    type: 'touch', touches: fingers.map((point, i) => ({ ...point, phase: ['begin', 'move', 'end', 'end'][i] })),
  });
});

class Socket {
  static OPEN = 1;
  static opened: Socket[] = [];
  readyState = 1;
  bufferedAmount = 0;
  sent: string[] = [];
  onmessage?: (event: { data: unknown }) => void;
  url: string;
  constructor(url: string) { this.url = url; Socket.opened.push(this); }
  reply(data: unknown) { this.onmessage?.({ data: data instanceof ArrayBuffer ? data : JSON.stringify(data) }); }
  send(text: string) { this.sent.push(JSON.parse(text)); }
  close() { this.readyState = 3; }
}

function attached(t) {
  const original = globalThis.WebSocket;
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  const images: number[] = [];
  const notices: string[] = [];
  const ended: string[] = [];
  const screen = new BookedScreen('/screen', {
    ready() {}, notice: name => notices.push(name),
    frame: image => images.push(image.captureTimeUs), ended: message => ended.push(message),
  });
  const socket = Socket.opened.at(-1)!;
  t.after(() => { screen.close(); globalThis.WebSocket = original; });
  socket.reply({ type: 'hello', version: 1, codec: 'jpeg', width: 581, height: 1281,
    point_width: 291, point_height: 641, orientation: 'portrait', features: ['touch', 'key'], fingers: 5 });
  return { socket, screen, images, notices, ended };
}

for (const change of ['format', 'orientation']) {
  test(`an early picture cannot cross a change of ${change} before the listener starts`, t => {
    const { socket, screen, images } = attached(t);
    socket.reply(frame(1));
    socket.reply({ type: change, codec: 'jpeg', width: 1281, height: 581,
      point_width: 641, point_height: 291, orientation: 'landscape_left' });
    screen.listen(EMULATOR, info => {
      assert.equal(info.orientation, 'landscapeLeft');
      assert.equal(info.width, change === 'format' ? 1281 : 581);
      return true;
    });
    assert.deepEqual(images, []);
    assert.deepEqual(socket.sent, [{ type: 'keyframe', seq: 1 }]);
    socket.reply(frame(2));
    assert.deepEqual(images, [2]);
  });
}

test('a large paste is refused locally and a full socket ends input without a replay', t => {
  const { socket, screen, images, notices, ended } = attached(t);
  socket.reply(frame(1));
  screen.listen(EMULATOR, () => true);
  const type = (text: string) => screen.send({ type: 'text', deviceId: EMULATOR, text });
  assert.equal(type('界'.repeat(6000)), false);
  assert.deepEqual(notices, ['inputRefused']);
  assert.equal(type('ready'), true);
  socket.bufferedAmount = 65_537;
  assert.equal(type('late'), false);
  socket.bufferedAmount = 0;
  assert.equal(type('after'), false);
  assert.equal(socket.readyState, 3);
  assert.equal(ended.length, 1);
  assert.deepEqual(socket.sent, [{ type: 'text', seq: 2, text: 'ready' }]);
  socket.reply(frame(2));
  assert.deepEqual(images, [1]);
});

test('a cold start outlives polls, a slow device and the initial three minutes', async t => {
  const original = globalThis.WebSocket;
  t.after(() => { globalThis.WebSocket = original; });
  globalThis.WebSocket = Socket as unknown as typeof WebSocket;
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const path = '/api/account/bookings/test/own/screen?sessionId=one&revision=two';
  const make = () => new Connection({} as never, {} as never, path);
  const refused = make();
  refused.start();
  Socket.opened.at(-1)!.reply({ type: 'ended', code: 'action_failed', message: 'Image is not installed.' });
  assert.equal(refused.state.message, 'Image is not installed.');
  assert.equal(refused.isConnected, false);
  const denied = make();
  denied.start();
  Socket.opened.at(-1)!.reply({ type: 'refused', message: 'Startup refused.' });
  assert.equal(denied.state.message, 'Startup refused.');
  assert.equal(denied.isConnected, false);
  const page = make();
  page.start();
  const socket = Socket.opened.at(-1)!;
  assert.equal(socket.url, path);
  t.mock.timers.tick(360_000);
  assert.equal(socket.readyState, 1);
  const device = { deviceId: EMULATOR };
  assert.equal(page.send({ ...device, type: 'button', button: 'home' }), false);
  socket.reply({ type: 'hello', version: 1, codec: 'jpeg', width: 580, height: 1280,
    point_width: 290, point_height: 640, orientation: 'portrait', features: ['touch', 'button', 'key'], fingers: 5 });
  assert.equal(page.isConnected, true);
  const images: number[] = [];
  socket.reply(frame(1));
  socket.reply(frame(2));
  const options = { ...device, maxFps: 15, maxLongSide: 1280, codecs: ['mjpeg' as const] };
  const signal = new AbortController().signal;
  await assert.rejects(page.startStream({ ...options, deviceId: 'other' }, signal, () => true));
  await page.startStream(options, signal, info => {
    assert.equal(info.pointWidth, 290);
    assert.equal(info.codec, 'mjpeg');
    assert.equal(info.capabilities.multiTouch, true);
    page.onVideoFrame(info.streamId, image => images.push(image.captureTimeUs));
    return true;
  });
  socket.reply(frame(3));
  assert.deepEqual(images, [2, 3]);
  await assert.rejects(page.request(() => ({ type: 'callTool' })));
  assert.ok(page.send({ ...device, type: 'button', button: 'home' }));
  assert.deepEqual(socket.sent, [{ type: 'button', button: 'home', seq: 1 }]);
  const count = Socket.opened.length;
  page.leave();
  page.start();
  assert.equal(Socket.opened.length, count, 'page restore cannot claim the booking again');
  assert.equal(page.isConnected, false);
  assert.equal(socket.readyState, 3);
  socket.reply(frame(4));
  assert.deepEqual(images, [2, 3]);
});
