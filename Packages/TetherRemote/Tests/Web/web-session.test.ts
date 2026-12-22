// What the page says about a session beside the mirror, and the buttons on the drawn device: where
// keys go, whether the picture moves, how it is decoded, and what a click on a side button sends.

import assert from 'node:assert/strict';
import test from 'node:test';
import { frameLayout, frameShape } from '../../Web/src/lib/frame.ts';
import {
  HOLD_THRESHOLD_MS,
  MAX_HOLD_MS,
  canHoldButtons,
  frameClick,
  placeSideButtons,
  sideButtons,
  supportsButton,
  toolButtonName,
} from '../../Web/src/lib/frameButtons.ts';
import {
  decoding,
  keysGoToDevice,
  pictureActivity,
  sessionLatency,
  streamStatus,
} from '../../Web/src/lib/sessionStatus.ts';
import type { DecodingState, KeyboardState } from '../../Web/src/lib/sessionStatus.ts';

const typing: KeyboardState = {
  ready: true, screenFocused: true, captures: false, typingElsewhere: false, windowFocused: true,
};

test('keys go to the device while its screen has the focus, or while the page captures them', () => {
  assert.equal(keysGoToDevice(typing), true);
  assert.equal(keysGoToDevice({ ...typing, screenFocused: false }), false);
  assert.equal(keysGoToDevice({ ...typing, screenFocused: false, captures: true }), true);
  assert.equal(keysGoToDevice({ ...typing, screenFocused: false, captures: true, typingElsewhere: true }), false);
  assert.equal(keysGoToDevice({ ...typing, windowFocused: false }), false);
  assert.equal(keysGoToDevice({ ...typing, ready: false }), false);
});

test('a screen that sends next to no frames is idle', () => {
  assert.equal(pictureActivity(0), 'Idle');
  assert.equal(pictureActivity(1.4), 'Idle');
  assert.equal(pictureActivity(2), 'Live');
  assert.equal(pictureActivity(60), 'Live');
});

test('session latency distinguishes a missing sample from a fast frame', () => {
  assert.equal(sessionLatency(), '–');
  assert.equal(sessionLatency(0), '0 ms');
  assert.equal(sessionLatency(7.6), '8 ms');
  assert.equal(sessionLatency(7.6, 15.1), '8 ms (p95 15 ms)');
  assert.equal(sessionLatency(undefined, 15.1), '–');
});

test('the decoder indicator says H.264 or JPEG, and for JPEG what would get H.264', () => {
  const state: DecodingState = {
    codec: 'h264', preference: 'auto', secure: true, webCodecs: true, decoderFailed: false,
  };
  assert.equal(decoding(state).label, 'H.264');
  assert.equal(decoding(state).advice, null);
  assert.equal(decoding({ ...state, codec: null }).label, '–');

  const jpeg = { ...state, codec: 'mjpeg' };
  assert.equal(decoding(jpeg).label, 'JPEG');
  assert.match(decoding({ ...jpeg, preference: 'mjpeg' }).advice ?? '', /Choose Auto/);
  assert.match(decoding({ ...jpeg, secure: false, webCodecs: false }).advice ?? '', /HTTPS/);
  assert.match(decoding({ ...jpeg, webCodecs: false }).advice ?? '', /no WebCodecs/);
  assert.match(decoding({ ...jpeg, decoderFailed: true }).advice ?? '', /failed/);
  assert.match(decoding(jpeg).advice ?? '', /sends this screen as JPEG/);
});

test('Fleet names the decoder profile and explains how to leave software decoding', () => {
  const state: DecodingState = {
    codec: 'h264', preference: 'auto', secure: true, webCodecs: true, decoderFailed: false, fleet: true,
  };
  assert.equal(decoding(state).label, 'Smooth');
  const fallback = { ...state, software: true };
  assert.equal(decoding(fallback).label, 'Standard');
  assert.equal(decoding({ ...fallback, fleet: false }).label, 'H.264 SW');
  assert.match(decoding(fallback).advice ?? '', /Reconnect/);
  assert.match(decoding({ ...fallback, webCodecs: false }).advice ?? '', /WebCodecs/);
  assert.match(decoding({ ...fallback, secure: false }).advice ?? '', /HTTPS/);
  assert.equal(decoding({ ...fallback, codec: 'mjpeg' }).label, 'JPEG');
  assert.equal(decoding({ ...fallback, codec: null }).label, '–');
});

const phone = frameShape('phoneWithIsland', 402, 874);

test('an iPhone’s buttons stand on its left and right edges, as in the Mac window', () => {
  const specs = sideButtons(phone, 402, 874);
  assert.deepEqual(specs.map(({ edge, control, holds }) => [edge, control, holds]), [
    ['left', 'mute', false],
    ['left', 'volumeUp', false],
    ['left', 'volumeDown', false],
    ['right', 'lock', true],
  ]);
  const layout = frameLayout(phone, 402, 874, 0, 500, 1000);
  assert.ok(layout);
  const [mute, , , lock] = placeSideButtons(specs, phone, 402, 874, layout);
  assert.ok(mute.rect.x < layout.body.x, 'the left buttons stand out from the body');
  assert.ok(lock.rect.x + lock.rect.width > layout.body.x + layout.body.width);
  assert.ok(mute.rect.y < lock.rect.y);
});

test('the buttons turn with the device', () => {
  const layout = frameLayout(phone, 402, 874, 1, 1000, 500);
  assert.ok(layout);
  const placed = placeSideButtons(sideButtons(phone, 402, 874), phone, 402, 874, layout);
  const lock = placed.find((button) => button.control === 'lock');
  const mute = placed.find((button) => button.control === 'mute');
  assert.ok(lock && mute);
  // A quarter turn clockwise: the right edge is the bottom, the left edge the top.
  assert.equal(lock.edge, 'bottom');
  assert.equal(mute.edge, 'top');
  assert.ok(lock.rect.y + lock.rect.height > layout.body.y + layout.body.height);
  assert.ok(mute.rect.y < layout.body.y);
  assert.ok(lock.rect.width > lock.rect.height, 'a button lies along its edge');
});

test('a tablet, a foldable and an Android phone have their own, and a watch and a bare screen none', () => {
  const edges = (family: Parameters<typeof frameShape>[0], width: number, height: number) =>
    sideButtons(frameShape(family, width, height), width, height).map(({ edge, control }) => `${edge} ${control}`);
  assert.deepEqual(edges('tablet', 820, 1180), ['top lock', 'right volumeUp', 'right volumeDown']);
  assert.deepEqual(edges('androidPhone', 412, 915), ['right volumeUp', 'right volumeDown', 'right lock']);
  assert.deepEqual(edges('foldableCover', 466, 678), ['top volumeDown', 'top volumeUp', 'right lock']);
  assert.deepEqual(edges('foldableInner', 669, 951), ['left volumeUp', 'left volumeDown', 'top lock']);
  assert.deepEqual(edges('watch', 205, 251), []);
  assert.deepEqual(edges('generic', 400, 800), []);
  const tablet = sideButtons(frameShape('tablet', 820, 1180), 820, 1180)[0];
  assert.equal(Math.round(tablet.center), 820 + 60 - 120);
});

test('a device is offered only the buttons it has a way to press', () => {
  const real = { kind: 'physical', platform: 'ios' } as const;
  assert.equal(supportsButton(real, 'lock'), false);
  assert.equal(supportsButton(real, 'volumeUp'), true);
  assert.equal(supportsButton({ kind: 'physical', platform: 'android' }, 'lock'), true);
  assert.equal(supportsButton({ kind: 'simulator', platform: 'watchOs' }, 'volumeUp'), false);
  assert.equal(supportsButton({ kind: 'simulator', platform: 'ipadOs' }, 'lock'), true);
});

test('a held click holds a simulator’s button for as long, and presses anything else', () => {
  assert.equal(canHoldButtons({ kind: 'simulator', platform: 'ios' }), true);
  assert.equal(canHoldButtons({ kind: 'emulator', platform: 'android' }), false);
  assert.equal(canHoldButtons({ kind: 'physical', platform: 'ios' }), false);
  const side = { holds: true };
  assert.deepEqual(frameClick(side, HOLD_THRESHOLD_MS - 1, true), { type: 'press' });
  assert.deepEqual(frameClick(side, 1_234.6, true), { type: 'hold', ms: 1_235 });
  assert.deepEqual(frameClick(side, 60_000, true), { type: 'hold', ms: MAX_HOLD_MS });
  assert.deepEqual(frameClick(side, 3_000, false), { type: 'press' });
  assert.deepEqual(frameClick({ holds: false }, 3_000, true), { type: 'press' });
  assert.equal(toolButtonName('volumeUp'), 'volume_up');
  assert.equal(toolButtonName('lock'), 'lock');
});

test('a quiet picture belongs in Info and only a detected stall interrupts mirroring', () => {
  assert.equal(streamStatus(null).activity, 'Live');
  assert.equal(streamStatus({ fps: 0 }).activity, 'Idle');
  for (const fps of [0, 1, 30]) {
    assert.equal(streamStatus({ fps }).warning, null);
    for (const stall of ['host', 'picture'] as const) {
      const state = streamStatus({ fps, stall });
      assert.equal(state.activity, 'Stalled');
      assert.ok(state.warning);
      assert.equal(state.warning, state.note);
    }
  }
});
