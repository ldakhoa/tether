import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { DeviceCopier, type CopyAnswer } from '../../Web/src/lib/clipboard.ts';
import { InputController } from '../../Web/src/lib/input.ts';
import { optionFingers, pinchFingers, pinchStartSpan, pinchWheelFactor } from '../../Web/src/lib/pinch.ts';
import * as wasm from '../../Web/src/pkg/tether_remote_wasm.js';

wasm.initSync({
  module: readFileSync(new URL('../../Web/src/pkg/tether_remote_wasm_bg.wasm', import.meta.url)),
});

class Stage extends EventTarget {
  dataset = {};
  scrollLeft = 0;
  scrollTop = 0;
  clientWidth = 300;
  clientHeight = 400;
  wheelOptions?: AddEventListenerOptions;

  addEventListener(type, listener, options) {
    if (type === 'wheel') this.wheelOptions = options;
    super.addEventListener(type, listener, options);
  }

  getBoundingClientRect() {
    return { left: 100, top: 50 };
  }

  focus() {}
  setPointerCapture() {}
}

const screen = { x: 20, y: 40, width: 100, height: 200 };
const touchTarget = { type: 'touches', deviceId: 'test-phone' };

function fixture(t, onViewOnlyTap?) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const frames = new Map<number, () => void>();
  let nextFrame = 0;
  Object.assign(globalThis, {
    window: new EventTarget(),
    document: new EventTarget(),
    requestAnimationFrame: (callback) => {
      frames.set(++nextFrame, callback);
      return nextFrame;
    },
    cancelAnimationFrame: (id) => frames.delete(id),
  });
  const stage = new Stage();
  const sent = [];
  const rings = [];
  const visuals = { enabled: true, set: (touches) => rings.push(touches) };
  const mirror = {
    deviceId: 'test-phone',
    capabilities: { touch: true, multiTouch: true },
    streamId: 1,
    orientation: 'portrait',
    isModel3D: false,
    allowsHomeGesture: true,
    homeGestureChin: 24,
    frame: screen,
    screenBounds: screen,
    info: { pointWidth: 100, pointHeight: 200 },
    touchTarget: touchTarget,
    acceptsPoint: () => true,
    flatPoint: (x, y) => ({ x, y }),
    inputSent() {},
  };
  const input = new InputController({
    protocol: wasm, connection: { send: (message) => sent.push(message) }, mirror, stage,
    touchVisuals: visuals, onViewOnlyTap,
  });
  t.after(() => input.destroy());

  const dispatch = (type, fields = {}) => {
    const event = Object.assign(new Event(type, { cancelable: true }), fields);
    stage.dispatchEvent(event);
    return event.defaultPrevented;
  };
  return {
    input, stage, frames, mirror, sent, rings, visuals, dispatch,
    touches: () => sent.flatMap((message) => message.touches),
    wheel: (fields = {}) => dispatch('wheel', {
      clientX: 170, clientY: 190, deltaX: 0, deltaY: 20, deltaMode: 0, ctrlKey: false, ...fields,
    }),
    refresh() {
      const callbacks = [...frames.values()];
      frames.clear();
      for (const callback of callbacks) callback();
    },
  };
}

function finger(phase, x, y) {
  return { finger: 0, phase, x, y };
}

test('wheel coalesces deltas in both axes and ends 120 ms after the last event', (t) => {
  const f = fixture(t);
  assert.equal(f.stage.wheelOptions?.passive, false);
  assert.equal(f.wheel({ deltaX: 5 }), true);
  assert.equal(f.wheel({ deltaX: 5, deltaY: 30, clientX: 175 }), true);
  assert.equal(f.frames.size, 1);
  assert.deepEqual(f.sent, []);
  f.refresh();
  assert.deepEqual(f.touches(), [finger('began', 0.5, 0.5), finger('moved', 0.4, 0.25)]);
  t.mock.timers.tick(119);
  f.wheel({ deltaX: -10, deltaY: 10 });
  t.mock.timers.tick(119);
  assert.equal(f.sent.length, 2);
  t.mock.timers.tick(1);
  assert.deepEqual(f.touches().slice(2), [finger('moved', 0.5, 0.2), finger('ended', 0.5, 0.2)]);
  assert.equal(f.frames.size, 0);
});

test('the first scroll reaches the device before refresh and successive deltas still coalesce', async (t) => {
  const f = fixture(t);
  f.wheel();
  await Promise.resolve();
  assert.deepEqual(f.touches(), [finger('began', 0.5, 0.5), finger('moved', 0.5, 0.4)]);
  f.wheel();
  await Promise.resolve();
  f.wheel();
  await Promise.resolve();
  assert.equal(f.sent.length, 2);
  f.refresh();
  t.mock.timers.tick(120);
  assert.deepEqual(f.touches().slice(2), [finger('moved', 0.5, 0.2), finger('ended', 0.5, 0.2)]);
});

test('a pending scroll cannot cross a stream change, cancellation or destruction', async (t) => {
  const f = fixture(t);
  f.wheel();
  f.mirror.streamId++;
  await Promise.resolve();
  f.wheel();
  f.input.cancelAll();
  f.wheel();
  f.input.destroy();
  await Promise.resolve();
  f.refresh();
  t.mock.timers.tick(200);
  assert.deepEqual(f.sent, []);
});

test('a gesture is under way from its first contact until its fingers have lifted', (t) => {
  const f = fixture(t);
  assert.equal(f.input.isTouching, false);
  const pointer = { pointerId: 1, button: 0, isPrimary: true, clientX: 150, clientY: 150 };
  f.dispatch('pointerdown', pointer);
  assert.equal(f.input.isTouching, true);
  t.mock.timers.tick(60_000);
  assert.equal(f.input.isTouching, true);
  f.dispatch('pointerup', pointer);
  assert.equal(f.input.isTouching, false);

  f.wheel();
  assert.equal(f.input.isTouching, true);
  t.mock.timers.tick(120);
  assert.equal(f.input.isTouching, false);

  f.wheel({ ctrlKey: true, deltaY: -10 });
  assert.equal(f.input.isTouching, true);
  t.mock.timers.tick(1000);
  assert.equal(f.input.isTouching, false);

  assert.equal(f.input.tapAt({ x: 50, y: 100 }, { width: 100, height: 200 }), true);
  assert.equal(f.input.isTouching, true);
  t.mock.timers.tick(1000);
  assert.equal(f.input.isTouching, false);
});

test('wheel clamps both axes, converts line and page deltas and reverses immediately at the edge', (t) => {
  const f = fixture(t);
  f.wheel({ deltaMode: 2, deltaX: 1, deltaY: -1 });
  f.refresh();
  f.wheel({ deltaMode: 1, deltaX: -1, deltaY: 2 });
  f.refresh();
  assert.deepEqual(f.touches(), [
    finger('began', 0.5, 0.5), finger('moved', 0, 1), finger('moved', 0.16, 0.84),
  ]);
});

test('browser zoom, off-screen wheel and an empty mirror stay available to the browser', (t) => {
  const f = fixture(t);
  assert.equal(f.wheel({ ctrlKey: true, clientX: 110 }), false);
  assert.equal(f.wheel({ clientX: 110 }), false);
  assert.equal(f.wheel({ deltaY: 0 }), false);
  f.mirror.touchTarget = null;
  assert.equal(f.wheel(), false);
  f.refresh();
  t.mock.timers.tick(120);
  assert.deepEqual(f.sent, []);
});

for (const button of ['.side-button', '[data-unlock-screen]']) test(`pressing a button on the stage touches nothing and takes no keyboard: ${button}`, (t) => {
  const f = fixture(t);
  let focused = 0;
  f.stage.focus = () => { focused += 1; };
  // On the chin, where a press that reached the stage would start the Home gesture.
  const event = Object.assign(new Event('pointerdown', { cancelable: true }), {
    button: 0, pointerType: 'mouse', pointerId: 1, clientX: 170, clientY: 295,
  });
  Object.defineProperty(event, 'target', {
    value: { closest: (selectors: string) => (selectors.split(', ').includes(button) ? {} : null) },
  });
  f.stage.dispatchEvent(event);
  f.refresh();
  assert.equal(focused, 0);
  assert.deepEqual(f.sent, []);
});

test('leaving the screen cancels an active drag and discards unflushed movement', (t) => {
  const f = fixture(t);
  f.wheel();
  f.refresh();
  f.wheel();
  f.dispatch('pointermove', { clientX: 110, clientY: 190 });
  f.refresh();
  t.mock.timers.tick(120);
  assert.deepEqual(f.touches(), [
    finger('began', 0.5, 0.5), finger('moved', 0.5, 0.4), finger('cancelled', 0.5, 0.4),
  ]);
  // Leave the stage before a queued gesture has put a finger down.
  f.wheel();
  f.dispatch('pointerleave');
  t.mock.timers.tick(120);
  assert.equal(f.sent.length, 3);
});

test('display revision changes cancel 3D scrolling on the original foldable target', (t) => {
  const f = fixture(t);
  f.mirror.isModel3D = true;
  f.mirror.touchTarget = { type: 'foldableTouches', streamId: 1, displayRevision: 2 };
  f.mirror.viewToNative3D = (x, y) => ({ x: (x - screen.x) / screen.width, y: 1 - (y - screen.y) / screen.height });
  f.wheel();
  f.refresh();
  f.mirror.touchTarget = { ...f.mirror.touchTarget, displayRevision: 3 };
  f.input.syncDisplay();
  t.mock.timers.tick(120);
  assert.deepEqual(f.touches(), [
    finger('began', 0.5, 0.5), finger('moved', 0.5, 0.6), finger('cancelled', 0.5, 0.6),
  ]);
  assert.ok(f.sent.every((message) => message.type === 'foldableTouches' && message.displayRevision === 2));
});

test('stream stop and destruction cancel wheel input and remove pending callbacks and listeners', (t) => {
  const f = fixture(t);
  f.wheel();
  f.refresh();
  f.mirror.touchTarget = null;
  f.input.syncDisplay();
  f.mirror.touchTarget = touchTarget;
  f.wheel({ deltaY: -10 });
  f.refresh();
  f.wheel({ deltaY: -10 });
  f.input.destroy();
  assert.equal(f.wheel(), false);
  assert.equal(f.frames.size, 0);
  t.mock.timers.tick(120);
  assert.deepEqual(f.touches().map(({ phase }) => phase), [
    'began', 'moved', 'cancelled', 'began', 'moved', 'cancelled',
  ]);
});

test('Alt-drag can take over from wheel input and continues to send a two-finger pinch', (t) => {
  const f = fixture(t);
  f.wheel();
  f.refresh();
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: true };
  assert.equal(f.dispatch('pointerdown', pointer), true);
  assert.equal(f.wheel(), false);
  f.dispatch('pointermove', { ...pointer, clientX: 180 });
  f.dispatch('pointerup', pointer);
  assert.deepEqual(f.sent.map(({ touches }) => touches.map(({ phase }) => phase)), [
    ['began'], ['moved'], ['cancelled'], ['began', 'began'], ['moved', 'moved'], ['ended', 'ended'],
  ]);
});

test('Option marks a pinch before it starts, mirrored about the screen, and letting go ends it', (t) => {
  const f = fixture(t);
  const key = (type: string) => window.dispatchEvent(Object.assign(new Event(type), { key: 'Alt' }));
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: true };
  // The screen is 100 by 200 at (20, 40), so its middle is (70, 140).
  const hover = [
    { id: -10, x: 70, y: 100, option: true, hover: true },
    { id: -11, x: 70, y: 180, option: true, hover: true },
  ];
  f.dispatch('pointermove', { ...pointer, clientY: 150, altKey: false });
  assert.deepEqual(f.rings, []);
  key('keydown');
  assert.deepEqual(f.rings.at(-1), hover);
  key('keyup');
  assert.deepEqual(f.rings.at(-1), []);
  assert.deepEqual(f.sent, []);

  f.dispatch('pointerdown', pointer);
  f.dispatch('pointermove', { ...pointer, clientX: 180 });
  assert.deepEqual(f.rings.at(-1), [
    { id: 2, x: 80, y: 140, option: true }, { id: 3, x: 60, y: 140, option: true },
  ]);
  key('keyup');
  assert.deepEqual(f.sent.at(-1)!.touches.map(({ finger: at, phase, x, y }) => [at, phase, x, y]),
    [[0, 'ended', 0.6, 0.5], [1, 'ended', 0.4, 0.5]]);
  assert.deepEqual(f.rings.at(-1), []);
  const count = f.sent.length;
  f.dispatch('pointermove', { ...pointer, clientX: 190, altKey: false });
  f.dispatch('pointerup', { ...pointer, clientX: 190, altKey: false });
  assert.equal(f.sent.length, count);
});

test('Shift moves both fingers of an Option pinch, and the point between them, until Option is let go', (t) => {
  const f = fixture(t);
  const at = (clientX: number, clientY: number, shiftKey = false) =>
    ({ pointerType: 'mouse', pointerId: 1, button: 0, clientX, clientY, altKey: true, shiftKey });
  const places = () => f.sent.at(-1)!.touches.map(({ phase, x, y }) =>
    [phase, Math.round(x * 1000) / 1000, Math.round(y * 1000) / 1000]);
  // The screen is 100 by 200 with its corner at (120, 90) on the page, and its middle at (170, 190).
  f.dispatch('pointermove', at(150, 190));
  f.dispatch('pointermove', at(160, 170, true));
  assert.deepEqual(f.rings.at(-1).map(({ x, y }) => [x, y]), [[60, 120], [100, 120]]);
  assert.deepEqual(f.sent, []);
  f.dispatch('pointerdown', at(160, 170, true));
  assert.deepEqual(places(), [['began', 0.4, 0.4], ['began', 0.8, 0.4]]);
  // Without Shift they mirror each other about where they were moved to.
  f.dispatch('pointermove', at(170, 170));
  assert.deepEqual(places(), [['moved', 0.5, 0.4], ['moved', 0.7, 0.4]]);
  f.dispatch('pointermove', at(180, 190, true));
  assert.deepEqual(places(), [['moved', 0.6, 0.5], ['moved', 0.8, 0.5]]);
  f.dispatch('pointerup', at(180, 190, true));
  assert.deepEqual(places(), [['ended', 0.6, 0.5], ['ended', 0.8, 0.5]]);
  window.dispatchEvent(Object.assign(new Event('keyup'), { key: 'Alt' }));
  f.dispatch('pointermove', at(150, 190));
  assert.deepEqual(f.rings.at(-1).map(({ x, y }) => [x, y]), [[50, 140], [90, 140]]);
});

test('Option fingers moving together stop where the second reaches the edge', () => {
  const area = { x: 0, y: 0, width: 400, height: 800 };
  const start = optionFingers(area, { x: 100, y: 400 }, null, true);
  assert.deepEqual(start.fingers, [{ x: 100, y: 400 }, { x: 300, y: 400 }]);
  const moved = optionFingers(area, { x: 300, y: 400 }, start, true);
  assert.deepEqual(moved.fingers, [{ x: 200, y: 400 }, { x: 400, y: 400 }]);
  // Mirrored about the new middle, the second finger still stays on the screen.
  assert.deepEqual(optionFingers(area, { x: 100, y: 400 }, moved, false).fingers[1], { x: 400, y: 400 });
});

test('a pinch also ends when the pointer says Option is no longer held, and on blur', (t) => {
  const f = fixture(t);
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: true };
  f.dispatch('pointerdown', pointer);
  f.dispatch('pointermove', { ...pointer, clientX: 180, altKey: false });
  assert.deepEqual(f.sent.map(({ touches }) => touches.map(({ phase }) => phase)), [['began', 'began'], ['ended', 'ended']]);

  f.sent.length = 0;
  f.dispatch('pointerdown', pointer);
  window.dispatchEvent(new Event('blur'));
  assert.deepEqual(f.sent.map(({ touches }) => touches.map(({ phase }) => phase)), [['began', 'began'], ['ended', 'ended']]);
});

test('Option marks nothing on a device with one finger or while a tool holds the screen', (t) => {
  const f = fixture(t);
  const hover = () => f.dispatch('pointermove',
    { pointerType: 'mouse', pointerId: 1, clientX: 170, clientY: 150, altKey: true });
  f.mirror.capabilities = { touch: true, multiTouch: false };
  hover();
  assert.deepEqual(f.rings.flat(), []);
  f.mirror.capabilities = { touch: true, multiTouch: true };
  f.input.setHeld(true);
  hover();
  assert.deepEqual(f.rings.at(-1), []);
  f.input.setHeld(false);
  hover();
  assert.equal(f.rings.at(-1)!.length, 2);
  f.dispatch('pointerleave');
  assert.deepEqual(f.rings.at(-1), []);
});

test('scrolling up from the bottom Home strip or chin triggers Home and absorbs trackpad momentum', (t) => {
  const f = fixture(t);
  f.mirror.capabilities = { touch: true, multiTouch: true, buttons: true };

  // Bottom Home-indicator strip: screen bottom is view.y = 240 -> clientY = 290; strip covers 278..290.
  assert.equal(f.wheel({ clientY: 285, deltaY: 16 }), true);
  assert.deepEqual(f.sent, []);
  assert.equal(f.wheel({ clientY: 285, deltaY: 16 }), true);
  assert.deepEqual(f.sent, [{ type: 'button', deviceId: 'test-phone', button: 'home' }]);

  // Residual momentum events during cooldown are swallowed and extend the 180 ms window.
  t.mock.timers.tick(100);
  assert.equal(f.wheel({ clientY: 260, deltaY: 25 }), true);
  t.mock.timers.tick(100);
  assert.equal(f.wheel({ clientY: 260, deltaY: 25 }), true);
  f.refresh();
  assert.equal(f.sent.length, 1);

  // After cooldown expires, scrolling up from the bottom chin triggers Home again.
  t.mock.timers.tick(180);
  assert.equal(f.wheel({ clientY: 300, deltaY: 30 }), true);
  assert.deepEqual(f.sent, [
    { type: 'button', deviceId: 'test-phone', button: 'home' },
    { type: 'button', deviceId: 'test-phone', button: 'home' },
  ]);

  // After cooldown expires, normal mid-screen scrolling works again.
  t.mock.timers.tick(180);
  assert.equal(f.wheel({ clientY: 190, deltaY: 20 }), true);
  f.refresh();
  assert.equal(f.sent.length, 4);
  assert.equal(f.sent[2].type, 'touches');
});

test('bottom-edge scroll up falls back to an upward touch swipe when button input is unavailable', (t) => {
  const f = fixture(t);
  // Default fixture has no buttons capability.
  assert.equal(f.wheel({ clientY: 285, deltaY: 30 }), true);
  assert.equal(f.sent.length, 3);
  assert.deepEqual(f.touches().map(({ phase }) => phase), ['began', 'moved', 'ended']);
  assert.ok(f.touches()[0].y >= 0.99);
  assert.ok(f.touches()[1].y < 0.5);
  assert.equal(f.touches()[2].y, f.touches()[1].y);
});

test('non-upward bottom scrolls, active drags and devices without Home gesture stay normal', (t) => {
  const f = fixture(t);
  f.mirror.capabilities = { touch: true, multiTouch: true, buttons: true };

  // Scrolling down in the bottom strip scrolls app content normally.
  assert.equal(f.wheel({ clientY: 285, deltaY: -20 }), true);
  f.refresh();
  assert.equal(f.sent[0].type, 'touches');
  t.mock.timers.tick(120);

  // Horizontal scroll in the bottom strip scrolls horizontally rather than triggering Home.
  f.sent.length = 0;
  assert.equal(f.wheel({ clientY: 285, deltaX: 30, deltaY: 10 }), true);
  f.refresh();
  assert.equal(f.sent[0].type, 'touches');
  t.mock.timers.tick(120);

  // Scrolling down on the chin outside the screen is ignored without sending touches or Home.
  f.sent.length = 0;
  assert.equal(f.wheel({ clientY: 300, deltaY: -20 }), false);
  f.refresh();
  assert.deepEqual(f.sent, []);

  // Devices with a Home button or watchOS ignore bottom-edge Home scroll.
  f.mirror.allowsHomeGesture = false;
  assert.equal(f.wheel({ clientY: 285, deltaY: 40 }), true);
  f.refresh();
  assert.equal(f.sent[0].type, 'touches');
  t.mock.timers.tick(120);
  f.sent.length = 0;
  assert.equal(f.wheel({ clientY: 300, deltaY: 40 }), false);
  assert.deepEqual(f.sent, []);
});

test('pointer drag starting on the bottom chin begins at the bottom screen edge', (t) => {
  const f = fixture(t);
  const base = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170 };

  // Below the 24 px chin (screen bottom clientY = 290, chin ends at 314) is ignored.
  assert.equal(f.dispatch('pointerdown', { ...base, clientY: 320 }), false);
  assert.deepEqual(f.sent, []);

  // Starting on the chin clamps the initial touch to the bottom edge (y = 1) and tracks upward.
  assert.equal(f.dispatch('pointerdown', { ...base, clientY: 300 }), true);
  assert.equal(f.dispatch('pointermove', { ...base, clientY: 210 }), true);
  f.dispatch('pointerup', { ...base, clientY: 210 });
  assert.deepEqual(f.touches(), [
    finger('began', 0.5, 1),
    finger('moved', 0.5, 0.6),
    finger('ended', 0.5, 0.6),
  ]);

  // Devices with a Home button reject chin drags.
  f.sent.length = 0;
  f.mirror.allowsHomeGesture = false;
  assert.equal(f.dispatch('pointerdown', { ...base, clientY: 300 }), false);
  assert.deepEqual(f.sent, []);
});

// A pinch's two fingers as [finger, phase, x, y], rounded so factors can be written by hand.
function pinched(message) {
  return message.touches.map(({ finger, phase, x, y }) => [finger, phase, Math.round(x * 1000) / 1000,
    Math.round(y * 1000) / 1000]);
}

test('pinch fingers start apart in proportion to the screen and move inwards at an edge', () => {
  assert.equal(pinchStartSpan({ width: 402, height: 874 }), 140);
  assert.equal(pinchStartSpan({ width: 874, height: 402 }), 140);
  assert.equal(pinchStartSpan({ width: 200, height: 245 }), 80);
  assert.equal(pinchStartSpan({ width: 50, height: 60 }), 30);
  const area = { width: 400, height: 800 };
  assert.deepEqual(pinchFingers(area, { x: 200, y: 300 }, 100),
    { span: 100, fingers: [{ x: 150, y: 300 }, { x: 250, y: 300 }] });
  // Near the left, right, top and bottom edges the pair moves and keeps its distance.
  assert.deepEqual(pinchFingers(area, { x: 4, y: -20 }, 100),
    { span: 100, fingers: [{ x: 1, y: 1 }, { x: 101, y: 1 }] });
  assert.deepEqual(pinchFingers(area, { x: 399, y: 900 }, 100),
    { span: 100, fingers: [{ x: 299, y: 799 }, { x: 399, y: 799 }] });
  // The distance stays between the closest the fingers come and the width of the screen.
  assert.equal(pinchFingers(area, { x: 200, y: 300 }, 2).span, 16);
  assert.deepEqual(pinchFingers(area, { x: 40, y: 300 }, 5000),
    { span: 398, fingers: [{ x: 1, y: 300 }, { x: 399, y: 300 }] });
});

test('a wheel event of a pinch zooms by its delta, and a wheel mouse notch only by a step', () => {
  assert.equal(pinchWheelFactor(0), 1);
  assert.ok(Math.abs(pinchWheelFactor(-100 * Math.log(1.1)) - 1.1) < 1e-9);
  assert.ok(Math.abs(pinchWheelFactor(10) * pinchWheelFactor(-10) - 1) < 1e-9);
  assert.equal(pinchWheelFactor(-120), pinchWheelFactor(-25));
});

test('Control-wheel pinches two fingers about the pointer and lifts them after a pause', (t) => {
  const f = fixture(t);
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25 }), true);
  // 40 points apart at first (two fifths of the 100 point width), then 40 × e^0.25.
  assert.deepEqual(f.sent.map(pinched), [
    [[0, 'began', 0.3, 0.5], [1, 'began', 0.7, 0.5]],
    [[0, 'moved', 0.243, 0.5], [1, 'moved', 0.757, 0.5]],
  ]);
  assert.deepEqual(f.rings.at(-1).map(({ id }) => id), [-1, -2]);
  assert.ok(Math.abs(f.rings.at(-1)[0].x - (screen.x + 24.32)) < 0.01);
  t.mock.timers.tick(159);
  assert.equal(f.wheel({ ctrlKey: true, deltaY: 25 }), true);
  t.mock.timers.tick(159);
  assert.equal(f.sent.length, 3);
  assert.deepEqual(pinched(f.sent[2]), [[0, 'moved', 0.3, 0.5], [1, 'moved', 0.7, 0.5]]);
  t.mock.timers.tick(1);
  assert.deepEqual(pinched(f.sent[3]), [[0, 'ended', 0.3, 0.5], [1, 'ended', 0.7, 0.5]]);
  assert.deepEqual(f.rings.at(-1), []);
  assert.ok(f.sent.every((message) => message.type === 'touches' && message.deviceId === 'test-phone'));
});

test('a pinch that hardly moves never touches the screen, so it is no two-finger tap', (t) => {
  const f = fixture(t);
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -2 }), true);
  assert.equal(f.wheel({ ctrlKey: true, deltaY: 0 }), true);
  t.mock.timers.tick(160);
  assert.deepEqual(f.sent, []);
});

test('a pinch near an edge keeps both fingers on the screen without closing them', (t) => {
  const f = fixture(t);
  f.wheel({ ctrlKey: true, deltaY: -25, clientX: 124, clientY: 90 });
  assert.deepEqual(pinched(f.sent[0]), [[0, 'began', 0.01, 0.005], [1, 'began', 0.41, 0.005]]);
  assert.deepEqual(pinched(f.sent[1]), [[0, 'moved', 0.01, 0.005], [1, 'moved', 0.524, 0.005]]);
});

test('a pinch is left to the browser off the picture, without multi-touch or without a mirror', (t) => {
  const f = fixture(t);
  const gesture = (type, fields = {}) => f.dispatch(type, { clientX: 170, clientY: 190, scale: 2, ...fields });
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25, clientY: 300 }), false);
  assert.equal(gesture('gesturestart', { clientX: 110 }), false);
  assert.equal(gesture('gesturechange', { clientX: 110 }), false);
  f.mirror.capabilities = { touch: true, multiTouch: false };
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25 }), false);
  assert.equal(gesture('gesturestart'), false);
  assert.equal(gesture('gesturechange'), false);
  assert.equal(gesture('gestureend'), false);
  f.mirror.capabilities = { touch: true, multiTouch: true };
  f.mirror.touchTarget = null;
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25 }), false);
  t.mock.timers.tick(160);
  assert.deepEqual(f.sent, []);
});

test('Safari gesture events pinch by their scale until the gesture ends', (t) => {
  const f = fixture(t);
  const gesture = (type, scale) => f.dispatch(type, { clientX: 170, clientY: 190, scale });
  assert.equal(gesture('gesturestart', 1), true);
  assert.deepEqual(f.sent, []);
  assert.equal(gesture('gesturechange', 1.5), true);
  // A wheel with Control while Safari reports the gesture adds nothing.
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25 }), true);
  assert.equal(gesture('gesturechange', 0.5), true);
  t.mock.timers.tick(1000);
  assert.equal(gesture('gestureend', 0.5), true);
  assert.deepEqual(f.sent.map(pinched), [
    [[0, 'began', 0.3, 0.5], [1, 'began', 0.7, 0.5]],
    [[0, 'moved', 0.2, 0.5], [1, 'moved', 0.8, 0.5]],
    [[0, 'moved', 0.4, 0.5], [1, 'moved', 0.6, 0.5]],
    [[0, 'ended', 0.4, 0.5], [1, 'ended', 0.6, 0.5]],
  ]);
});

test('gesture events while fingers are down on a touch screen add no fingers of their own', (t) => {
  const f = fixture(t);
  const touch = { pointerType: 'touch', button: 0, clientY: 190 };
  f.dispatch('pointerdown', { ...touch, pointerId: 1, clientX: 150 });
  f.dispatch('pointerdown', { ...touch, pointerId: 2, clientX: 190 });
  assert.equal(f.dispatch('gesturestart', { clientX: 170, clientY: 190, scale: 1 }), true);
  assert.equal(f.dispatch('gesturechange', { clientX: 170, clientY: 190, scale: 2 }), true);
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25 }), true);
  assert.deepEqual(f.touches().map(({ finger, phase }) => [finger, phase]), [[0, 'began'], [1, 'began']]);
});

test('a drag or a scroll takes over from a pinch, which lifts first', (t) => {
  const f = fixture(t);
  f.wheel({ ctrlKey: true, deltaY: -25 });
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: false };
  f.dispatch('pointerdown', pointer);
  f.dispatch('pointerup', pointer);
  f.wheel({ ctrlKey: true, deltaY: -25 });
  f.wheel();
  f.refresh();
  assert.deepEqual(f.sent.map(({ touches }) => `${touches.length} ${touches[0].phase}`), [
    '2 began', '2 moved', '2 ended', '1 began', '1 ended',
    '2 began', '2 moved', '2 ended', '1 began', '1 moved',
  ]);
});

test('a pinch on a turned device spreads across the picture as it is shown', (t) => {
  const f = fixture(t);
  const wide = { x: 20, y: 40, width: 200, height: 100 };
  Object.assign(f.mirror, { orientation: 'landscapeLeft', frame: wide, screenBounds: wide });
  f.wheel({ ctrlKey: true, deltaY: -25, clientX: 220, clientY: 140 });
  const [a, b] = f.touches();
  // Across the picture is along the native display, which is 100 × 200 points.
  assert.equal(a.x, b.x);
  assert.ok(Math.abs(Math.abs(a.y - b.y) - 0.2) < 1e-9, `${a.y} ${b.y}`);
});

test('a changed display cancels a pinch on the foldable target it began on', (t) => {
  const f = fixture(t);
  f.mirror.isModel3D = true;
  f.mirror.touchTarget = { type: 'foldableTouches', streamId: 1, displayRevision: 2 };
  f.mirror.viewToNative3D = (x, y) => ({ x: (x - screen.x) / screen.width, y: (y - screen.y) / screen.height });
  f.wheel({ ctrlKey: true, deltaY: -25 });
  f.mirror.touchTarget = { ...f.mirror.touchTarget, displayRevision: 3 };
  f.input.syncDisplay();
  t.mock.timers.tick(160);
  assert.deepEqual(f.touches().map(({ phase }) => phase), ['began', 'began', 'moved', 'moved', 'cancelled', 'cancelled']);
  assert.ok(f.sent.every((message) => message.type === 'foldableTouches' && message.displayRevision === 2));
});

test('stopping the input cancels a pinch and leaves no timer', (t) => {
  const f = fixture(t);
  f.wheel({ ctrlKey: true, deltaY: -25 });
  f.input.destroy();
  t.mock.timers.tick(160);
  assert.deepEqual(f.touches().map(({ phase }) => phase), ['began', 'began', 'moved', 'moved', 'cancelled', 'cancelled']);
});

// Every way the stage has of reaching the device, so a held screen is checked against all of them.
function useStage(f) {
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: false };
  f.dispatch('pointerdown', pointer);
  f.dispatch('pointermove', { ...pointer, clientX: 180 });
  f.dispatch('pointerup', pointer);
  f.wheel();
  f.refresh();
  f.wheel({ clientY: 285, deltaY: 40 });
  f.wheel({ ctrlKey: true, deltaY: -25 });
  f.dispatch('gesturestart', { clientX: 170, clientY: 190, scale: 1 });
  f.dispatch('gesturechange', { clientX: 170, clientY: 190, scale: 2 });
  f.dispatch('gestureend', { clientX: 170, clientY: 190, scale: 2 });
  const key = { code: 'KeyA', key: 'a', isComposing: false, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false };
  f.dispatch('keydown', key);
  // A key with Capture Keyboard on arrives at the window instead.
  (globalThis as any).window.dispatchEvent(Object.assign(new Event('keydown', { cancelable: true }), key));
  (globalThis as any).document.activeElement = f.stage;
  (globalThis as any).document.dispatchEvent(Object.assign(new Event('paste', { cancelable: true }), {
    clipboardData: { getData: () => 'text' },
  }));
}

test('a modal keeps Escape and paste when its disabled submit button drops focus to the body', (t) => {
  const f = fixture(t);
  f.mirror.capabilities.keyboard = true;
  f.input.setCapturesKeyboard(true);

  let modal = true;
  class Body extends EventTarget {
    tagName = 'BODY';
    ownerDocument = { querySelector: () => modal ? {} : null };
    closest() { return null; }
  }
  const original = Object.getOwnPropertyDescriptor(globalThis, 'HTMLElement');
  Object.defineProperty(globalThis, 'HTMLElement', { value: Body, configurable: true, writable: true });
  t.after(() => {
    if (original) Object.defineProperty(globalThis, 'HTMLElement', original);
    else Reflect.deleteProperty(globalThis, 'HTMLElement');
  });
  const body = new Body();
  Object.assign(document, { activeElement: body });
  function type() {
    const key = Object.assign(new Event('keydown', { cancelable: true }), { key: 'Escape', code: 'Escape' });
    const paste = Object.assign(new Event('paste', { cancelable: true }), { clipboardData: { getData: () => 'hello' } });
    for (const event of [key, paste]) Object.defineProperty(event, 'target', { value: body });
    window.dispatchEvent(key);
    document.dispatchEvent(paste);
    return [key.defaultPrevented, paste.defaultPrevented];
  }

  assert.deepEqual(type(), [false, false]);
  assert.deepEqual(f.sent, []);
  modal = false;
  assert.deepEqual(type(), [true, true]);
  assert.deepEqual(f.sent.map(({ type }) => type), ['key', 'text']);
});

test('while the screen is held, nothing done on the stage reaches the device', (t) => {
  const f = fixture(t);
  f.mirror.capabilities = { touch: true, multiTouch: true, buttons: true, keyboard: true };
  f.mirror.isModel3D = true;
  f.mirror.viewToNative3D = (x, y) => ({ x: (x - screen.x) / screen.width, y: (y - screen.y) / screen.height });
  // A side button of the 3D model under the pointer.
  f.mirror.model3DHitButton = () => 'lock';
  (globalThis as any).HTMLElement = class {};
  f.input.setCapturesKeyboard(true);

  f.input.setHeld(true);
  useStage(f);
  t.mock.timers.tick(1000);
  assert.deepEqual(f.sent, []);

  // The same events reach the device once the screen is let go, so they were really tried.
  f.input.setHeld(false);
  useStage(f);
  t.mock.timers.tick(1000);
  assert.deepEqual([...new Set(f.sent.map(({ type }) => type))].sort(), ['button', 'key', 'text', 'touches']);
});

test('keyboard capture leaves focused browser controls and handled keys alone', (t) => {
  const f = fixture(t);
  f.mirror.capabilities.keyboard = true;
  f.input.setCapturesKeyboard(true);
  class Target {
    ownerDocument = { querySelector: () => null };
    selector: string;
    constructor(selector: string) { this.selector = selector; }
    closest(selectors: string) { return selectors.split(', ').includes(this.selector) ? this : null; }
  }
  const previous = globalThis.HTMLElement;
  (globalThis as any).HTMLElement = Target;
  t.after(() => { (globalThis as any).HTMLElement = previous; });
  function press(selector: string, code = 'Space', handled = false) {
    const event = Object.assign(new Event('keydown', { cancelable: true }), { key: code === 'Space' ? ' ' : code, code });
    Object.defineProperty(event, 'target', { value: new Target(selector) });
    if (handled) event.preventDefault();
    window.dispatchEvent(event);
    return event.defaultPrevented;
  }
  for (const selector of ['input', '[role="checkbox"]', '[role="radio"]', '[role="switch"]', '[role="slider"]',
    '[role="combobox"]', '[role="listbox"]', '[role="menu"]', 'button[aria-expanded]', 'dialog[open]']) {
    assert.equal(press(selector), false, selector);
  }
  // A keyboard user can activate Release Keyboard and move to the next toolbar button.
  for (const selector of ['button', 'a[href]']) {
    for (const code of ['Enter', 'Space', 'Tab']) assert.equal(press(selector, code), false, code);
  }
  press('body', 'Space', true);
  assert.deepEqual(f.sent, []);
  assert.equal(press('body'), true);
  assert.deepEqual(f.sent.map(message => message.type), ['key']);
});

test('stage controls keep taps, scrolling and pinch gestures off the screen below them', (t) => {
  const f = fixture(t);
  const at = { clientX: 170, clientY: 190 };
  const pointer = { ...at, pointerId: 1, pointerType: 'mouse', button: 0 };
  for (const selector of ['[data-unlock-screen]', 'button', 'a[href]', '#stage-message']) {
    const target = { closest: (selectors: string) => selectors.split(', ').includes(selector) ? target : null };
    const send = (type: string, fields: object) => {
      const event = Object.assign(new Event(type, { cancelable: true }), fields);
      Object.defineProperty(event, 'target', { value: target });
      f.stage.dispatchEvent(event);
    };
    send('pointerdown', pointer);
    send('pointerup', pointer);
    send('wheel', { ...at, deltaMode: 0, deltaY: 20, deltaX: 0 });
    f.refresh();
    send('gesturestart', { ...at, scale: 1 });
    send('gesturechange', { ...at, scale: 1.5 });
    send('gestureend', { ...at, scale: 1.5 });
    t.mock.timers.tick(1000);
    assert.deepEqual(f.sent, [], selector);
  }
  // The same physical point is usable when the control is gone.
  f.dispatch('pointerdown', pointer);
  f.dispatch('pointerup', pointer);
  assert.deepEqual(f.touches().map(touch => touch.phase), ['began', 'ended']);
});

test('holding the screen lifts the fingers that are down first', (t) => {
  const f = fixture(t);
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: false };
  f.dispatch('pointerdown', pointer);
  f.input.setHeld(true);
  f.dispatch('pointermove', { ...pointer, clientX: 180 });
  f.dispatch('pointerup', pointer);
  assert.deepEqual(f.touches().map(({ phase }) => phase), ['began', 'cancelled']);
  // A held pinch is still kept from zooming the page.
  assert.equal(f.wheel({ ctrlKey: true, deltaY: -25 }), true);
  // A scroll is the page's again.
  assert.equal(f.wheel(), false);
});

test('pasted text is prepared before it is typed, and dropped when the device cannot type it', (t) => {
  const f = fixture(t);
  f.input.destroy();
  const sent = [];
  const asked = [];
  const input = new InputController({
    protocol: wasm, connection: { send: (message) => sent.push(message) }, mirror: f.mirror, stage: f.stage,
    prepareText: (text) => {
      asked.push(text);
      return text === 'no' ? null : text.toUpperCase();
    },
  } as any);
  t.after(() => input.destroy());
  f.mirror.capabilities = { keyboard: true };
  (globalThis as any).document.activeElement = f.stage;
  for (const text of ['no', 'yes']) {
    (globalThis as any).document.dispatchEvent(Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { getData: () => text },
    }));
  }
  assert.deepEqual(asked, ['no', 'yes']);
  assert.deepEqual(sent, [{ type: 'text', deviceId: 'test-phone', text: 'YES' }]);
});

test('a paste that starts while a copy is on its way types what that copy brings', async (t) => {
  const f = fixture(t);
  f.input.destroy();
  const sent = [];
  let pending: Promise<string | null> | null = null;
  const input = new InputController({
    protocol: wasm, connection: { send: (message) => sent.push(message) }, mirror: f.mirror, stage: f.stage,
    pendingCopy: () => pending && { text: pending, current: () => true },
  } as any);
  t.after(() => input.destroy());
  f.mirror.capabilities = { keyboard: true };
  (globalThis as any).document.activeElement = f.stage;
  const paste = () => {
    const event = Object.assign(new Event('paste', { cancelable: true }), { clipboardData: { getData: () => 'old' } });
    (globalThis as any).document.dispatchEvent(event);
    return event.defaultPrevented;
  };
  let arrive: (text: string | null) => void;
  pending = new Promise((resolve) => { arrive = resolve; });
  assert.equal(paste(), true);
  assert.deepEqual(sent, []);
  arrive!('new');
  await pending;
  assert.deepEqual(sent, [{ type: 'text', deviceId: 'test-phone', text: 'new' }]);
  // A copy that brought nothing leaves the paste what the browser held.
  pending = Promise.resolve(null);
  paste();
  await pending;
  await Promise.resolve();
  assert.deepEqual(sent.at(-1), { type: 'text', deviceId: 'test-phone', text: 'old' });
  // With no copy on its way the paste goes at once.
  pending = null;
  paste();
  assert.equal(sent.length, 3);
});

test('paste between two held devices needs the original source even before the paste starts', async t => {
  const { input, mirror, stage } = fixture(t);
  input.destroy();
  mirror.capabilities = { keyboard: true };
  Object.assign(document, { activeElement: stage });
  const sent: unknown[] = [];
  const written: string[] = [];
  let source = 'hold';
  const controlKey = (id: string) => id === 'tablet' ? source : 'phone hold';
  let finish: (reply: CopyAnswer) => void;
  const copier = new DeviceCopier({
    controlKey,
    offered: () => true,
    copy: () => new Promise(resolve => { finish = resolve; }),
    environment: () => ({ secure: true, clipboard: { writeText: async text => { written.push(text); } } }),
    deviceName: () => undefined,
    say() {},
  });
  const keyboard = new InputController({
    protocol: wasm, mirror, stage,
    connection: { sessionAccess: { controlKey }, send: (message: unknown) => sent.push(message) },
    pendingCopy: () => copier.pending(),
  } as never);
  t.after(() => keyboard.destroy());
  for (const change of ['before paste', 'after paste', 'none']) {
    assert.equal(copier.take('tablet', false, assert.fail), true);
    if (change === 'before paste') source = 'second';
    document.dispatchEvent(Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { getData: () => 'previous clipboard text' },
    }));
    const pending = copier.pending();
    assert.ok(pending);
    if (change === 'after paste') source = 'third';
    finish!({ copied: true, text: 'selection' });
    await pending.text;
    assert.deepEqual(sent, change === 'none' ? [{ type: 'text', deviceId: 'test-phone', text: 'selection' }] : []);
    assert.deepEqual(written, change === 'none' ? ['selection'] : []);
  }
});

for (const change of ['device', 'held', 'disconnect', 'destroy', 'blur', 'focus', 'keyboard', 'capture', 'grant', 'spectator', 'none']) {
  test(`pending paste and cut fallback stay with their keyboard target: ${change}`, async context => {
    const view = fixture(context);
    view.input.destroy();
    const sent: unknown[] = [];
    let control = change === 'spectator' ? null : 'original';
    let fallback: (() => void) | undefined;
    const pending = Promise.resolve('pending selection');
    const input = new InputController({
      protocol: wasm, mirror: view.mirror, stage: view.stage,
      connection: {
        sessionAccess: { controlKey: () => control },
        send: (message: unknown) => { if (control) sent.push(message); },
      },
      pendingCopy: () => ({ text: pending, current: () => true }),
      copy: (_device: string, _cut: boolean, press: () => void) => { fallback = press; return true; },
    } as never);
    context.after(() => input.destroy());
    view.mirror.capabilities = { keyboard: true };
    Object.assign(document, { activeElement: view.stage });
    input.setCapturesKeyboard(true);
    view.dispatch('keydown', { code: 'KeyX', key: 'x', metaKey: true });
    document.dispatchEvent(Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { getData: () => 'previous text' },
    }));
    switch (change) {
      case 'device': view.mirror.deviceId = 'other'; break;
      case 'held': input.setHeld(true); input.setHeld(false); break;
      case 'disconnect': input.cancelAll(); break;
      case 'destroy': input.destroy(); break;
      case 'blur': window.dispatchEvent(new Event('blur')); break;
      case 'focus': Object.assign(document, { activeElement: new Stage() }); break;
      case 'keyboard': view.mirror.capabilities.keyboard = false; break;
      case 'capture': input.setCapturesKeyboard(false); break;
      case 'grant': control = 'replacement'; break;
      case 'spectator': control = 'new hold'; break;
    }
    assert.equal(Boolean(fallback), change !== 'spectator');
    fallback?.();
    await pending;
    assert.equal(sent.length, change === 'none' ? 2 : 0);
  });
}

test('⌘C copies the page’s selected text, and goes to the device without one', (t) => {
  const f = fixture(t);
  f.mirror.capabilities = { keyboard: true };
  let selected = 'a log line';
  Object.assign(globalThis, { getSelection: () => ({ toString: () => selected }) });
  t.after(() => Reflect.deleteProperty(globalThis, 'getSelection'));
  const copy = { code: 'KeyC', key: 'c', metaKey: true, ctrlKey: false, altKey: false, shiftKey: false };
  assert.equal(f.dispatch('keydown', copy), false);
  assert.equal(f.sent.length, 0);
  selected = '';
  assert.equal(f.dispatch('keydown', copy), true);
  assert.equal(f.sent.length, 1);
});

test('Show Touches is told where the fingers are, and while it is off nothing is marked', (t) => {
  const f = fixture(t);
  // Marking one finger takes nothing from the picture's frame beyond what sending it reads.
  let frameReads = 0;
  Object.defineProperty(f.mirror, 'frame', { get: () => { frameReads += 1; return screen; } });
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: false };
  const drag = () => {
    f.dispatch('pointerdown', pointer);
    f.dispatch('pointermove', { ...pointer, clientX: 180 });
    f.dispatch('pointerup', { ...pointer, clientX: 180 });
  };
  drag();
  const shownReads = frameReads;
  assert.deepEqual(f.rings, [[{ id: 2, x: 70, y: 140 }], [{ id: 2, x: 80, y: 140 }], []]);

  f.visuals.enabled = false;
  f.rings.length = 0;
  frameReads = 0;
  drag();
  assert.equal(frameReads, shownReads);
  f.wheel({ ctrlKey: true, deltaY: -25 });
  f.input.cancelAll();
  assert.deepEqual(f.rings, []);
  // The device still gets every finger.
  assert.equal(f.touches().filter(({ phase }) => phase === 'moved').length, 4);
});

test('a recording gets clicks and drags without turning Show Touches on', (context) => {
  const { input, visuals, rings, dispatch } = fixture(context);
  visuals.enabled = false;
  const recorded = [];
  input.recordingTouches = { set: (touches) => recorded.push(touches) };
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: false };
  dispatch('pointerdown', pointer);
  dispatch('pointermove', { ...pointer, clientX: 180 });
  dispatch('pointerup', { ...pointer, clientX: 180 });
  input.recordingTouches = null;
  dispatch('pointerdown', pointer);
  assert.deepEqual(recorded, [[{ id: 2, x: 70, y: 140 }], [{ id: 2, x: 80, y: 140 }], []]);
  assert.deepEqual(rings, []);
});

test('a raw drag start beats the next animation frame without duplicating coalesced motion', (t) => {
  const f = fixture(t);
  Object.assign(window, { onpointerrawupdate: null });
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, buttons: 1, clientX: 170, clientY: 190, altKey: true };
  f.dispatch('pointerdown', pointer);
  f.dispatch('pointerrawupdate', { ...pointer, clientX: 180 });
  assert.deepEqual(f.touches().map(t => t.phase), ['began', 'began', 'moved', 'moved']);
  f.dispatch('pointermove', { ...pointer, clientX: 180 });
  f.dispatch('pointerrawupdate', { ...pointer, clientX: 185 });
  assert.equal(f.sent.length, 2);
  f.dispatch('pointermove', { ...pointer, clientX: 190 });
  assert.equal(f.touches()[4].x, 0.7);
  f.dispatch('pointerup', pointer);
  assert.equal(f.sent.length, 4);
});

test('a normal move, cancellation or release can come before the first raw sample', (t) => {
  const f = fixture(t);
  Object.assign(window, { onpointerrawupdate: null });
  const pointer = { pointerType: 'mouse', pointerId: 3, button: 0, buttons: 1, clientX: 170, clientY: 190 };
  f.dispatch('pointerdown', pointer);
  f.dispatch('pointermove', pointer);
  f.dispatch('pointerrawupdate', { ...pointer, clientX: 180 });
  f.dispatch('pointerup', pointer);
  f.dispatch('pointerdown', pointer);
  f.input.cancelAll();
  f.dispatch('pointerrawupdate', pointer);
  assert.deepEqual(f.touches().map(t => t.phase), ['began', 'moved', 'ended', 'began', 'cancelled']);
});

test('changing stream or orientation cancels a two-finger drag even on the same device', (t) => {
  const f = fixture(t);
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190, altKey: true };
  for (const change of [{ orientation: 'landscapeLeft' }, { streamId: 2 }]) {
    f.sent.length = 0;
    f.dispatch('pointerdown', pointer);
    Object.assign(f.mirror, change);
    f.input.syncDisplay();
    f.dispatch('pointermove', pointer);
    f.dispatch('pointerup', pointer);
    assert.deepEqual(f.touches().map(t => t.phase), ['began', 'began', 'cancelled', 'cancelled']);
  }
});

test('an inspector tap lifts before the next drag, and its timer cannot lift that drag', (t) => {
  const f = fixture(t);
  const tap = () => f.input.tapAt({ x: 25, y: 150 }, { width: 100, height: 200 });
  const pointer = { pointerType: 'mouse', pointerId: 1, button: 0, clientX: 170, clientY: 190 };
  assert.ok(tap());
  f.dispatch('pointerdown', pointer);
  assert.equal(tap(), false);
  t.mock.timers.tick(120);
  assert.deepEqual(f.touches().map(t => t.phase), ['began', 'ended', 'began']);
  f.dispatch('pointerup', pointer);
  assert.ok(tap());
  f.mirror.touchTarget = { type: 'touches', deviceId: 'another' };
  f.input.syncDisplay();
  t.mock.timers.tick(120);
  assert.deepEqual(f.touches().slice(3).map(t => t.phase), ['ended', 'began', 'cancelled']);
  assert.ok(f.sent.every(message => message.deviceId === 'test-phone'));
});

test('a deselected Canvas stage with stale focus no longer receives keys or paste', (t) => {
  const f = fixture(t);
  f.mirror.capabilities.keyboard = true;
  (globalThis as any).document.activeElement = f.stage;
  const type = () => {
    f.dispatch('keydown', { key: 'a', code: 'KeyA' });
    document.dispatchEvent(Object.assign(new Event('paste', { cancelable: true }), {
      clipboardData: { getData: () => 'test' },
    }));
  };
  f.input.setCapturesKeyboard(false, false);
  type();
  assert.deepEqual(f.sent, []);
  f.input.setCapturesKeyboard(false, true);
  type();
  assert.deepEqual(f.sent.map(m => m.type), ['key', 'text']);
});

test('a tap the page makes goes where the element is, however the screen is turned', (t) => {
  const f = fixture(t);
  assert.equal(f.input.tapAt({ x: 25, y: 150 }, { width: 100, height: 200 }), true);
  t.mock.timers.tick(100);
  assert.deepEqual(f.touches().map((touch) => [touch.phase, touch.x, touch.y]), [['began', 0.25, 0.75], ['ended', 0.25, 0.75]]);

  f.sent.length = 0;
  f.mirror.orientation = 'landscapeLeft';
  assert.equal(f.input.tapAt({ x: 50, y: 25 }, { width: 200, height: 100 }), true);
  t.mock.timers.tick(100);
  const turned = f.touches()[0];
  assert.deepEqual(
    [turned.x, turned.y],
    [wasm.viewToNative(50, 25, 200, 100, 100, 200, 'landscapeLeft', true).x,
      wasm.viewToNative(50, 25, 200, 100, 100, 200, 'landscapeLeft', true).y],
  );

  f.sent.length = 0;
  f.input.setHeld(true);
  assert.equal(f.input.tapAt({ x: 1, y: 1 }, { width: 200, height: 100 }), false);
  assert.equal(f.sent.length, 0);
});

test('⌘C and ⌘X are taken for the clipboard, and ⌘V is left for the browser to paste', (t) => {
  const taken: string[] = [];
  let takes = true;
  const sent: any[] = [];
  Object.assign(globalThis, { window: new EventTarget(), document: new EventTarget() });
  const stage = new Stage();
  const input = new InputController({
    protocol: wasm, connection: { send: (message: unknown) => sent.push(message) },
    mirror: { deviceId: 'test-phone', capabilities: { keyboard: true }, inputSent() {} },
    stage, commandKey: false,
    copy: (deviceId: string, cut: boolean) => {
      taken.push(`${deviceId} ${cut ? 'cut' : 'copy'}`);
      return takes;
    },
  } as never);
  t.after(() => input.destroy());
  const press = (letter: string, fields = {}) => {
    const event = Object.assign(new Event('keydown', { cancelable: true }), {
      code: `Key${letter.toUpperCase()}`, key: letter, isComposing: false, repeat: false,
      metaKey: false, ctrlKey: true, altKey: false, shiftKey: false, ...fields,
    });
    stage.dispatchEvent(event);
    return event.defaultPrevented;
  };

  assert.equal(press('c'), true);
  assert.equal(press('x', { ctrlKey: false, metaKey: true }), true);
  // A held key copies once.
  assert.equal(press('c', { repeat: true }), true);
  assert.deepEqual(taken, ['test-phone copy', 'test-phone cut']);
  assert.deepEqual(sent, []);
  // Left alone, so that the browser fires its paste event.
  assert.equal(press('v'), false);
  input.setCapturesKeyboard(true);
  assert.equal(press('v', { ctrlKey: false, metaKey: true }), false);
  assert.deepEqual(sent, []);
  // Where nothing takes the key it goes to the device as before.
  takes = false;
  assert.equal(press('c'), true);
  assert.deepEqual(sent.map((message) => message.type), ['key']);
});

test('a view-only tap offers setup for that screen without sending input', t => {
  const ids = [];
  const f = fixture(t, id => ids.push(id));
  f.mirror.capabilities.touch = false;
  f.dispatch('pointerdown', { pointerType: 'mouse', button: 0, clientX: 170, clientY: 190 });
  f.mirror.acceptsPoint = () => false;
  f.dispatch('pointerdown', { pointerType: 'mouse', button: 0, clientX: 100, clientY: 50 });
  assert.deepEqual(ids, ['test-phone']);
  assert.deepEqual(f.sent, []);
});

test('a stage focused with a pointer says so until the focus moves to something else', (t) => {
  const f = fixture(t);
  f.dispatch('pointerdown', { pointerType: 'mouse', button: 2 });
  assert.equal(f.stage.dataset.pointerFocus, 'true');
  Object.assign(document, { activeElement: f.stage });
  f.stage.dispatchEvent(new Event('blur'));
  assert.equal(f.stage.dataset.pointerFocus, 'true', 'another window is in front');
  Object.assign(document, { activeElement: null });
  f.stage.dispatchEvent(new Event('blur'));
  assert.equal(f.stage.dataset.pointerFocus, undefined);
});

test('a press on a button in the stage does not mark the stage as focused with a pointer', (t) => {
  const f = fixture(t);
  const press = Object.assign(new Event('pointerdown'), { pointerType: 'mouse', button: 0 });
  Object.defineProperty(press, 'target', {
    value: { closest: (selectors: string) => (selectors.split(', ').includes('button') ? {} : null) },
  });
  f.stage.dispatchEvent(press);
  assert.equal(f.stage.dataset.pointerFocus, undefined);
});
