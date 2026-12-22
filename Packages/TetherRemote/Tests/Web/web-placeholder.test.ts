// A device that is not running: the advice shown when it is unavailable, and the typical screen
// it is drawn with, both as the Mac app has them (`UnavailabilityAdvice`, `placeholderScreenSize`).
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-placeholder.test.ts

import assert from 'node:assert/strict';
import test from 'node:test';

import { startingText, unavailabilityAdvice } from '../../Web/src/lib/devices.ts';
import {
  frameLayout,
  frameMargin,
  placeholderLayout,
  placeholderScreenSize,
  shapeForDevice,
} from '../../Web/src/lib/frame.ts';
import type { Device } from '../../Web/src/types.ts';

const simulator = (reason?: string) => ({ kind: 'simulator' as const, unavailabilityReason: reason });
const physical = (reason?: string) => ({ kind: 'physical' as const, unavailabilityReason: reason });

test('a device waiting for its turn to start says why, in place of Starting…', () => {
  const waiting = 'Another device is starting on this Mac; yours is next.';
  assert.equal(startingText({ state: 'booting', unavailabilityReason: waiting }), waiting);
  assert.equal(startingText({ state: 'booting', unavailabilityReason: '  ' }), 'Starting…');
  assert.equal(startingText({ state: 'booting' }), 'Starting…');
  // A shut-down device's reason is not a wait: it only starts once the person asks.
  assert.equal(startingText({ state: 'shutdown', unavailabilityReason: waiting }), 'Starting…');
});

test('the advice follows the reason, whatever its case', () => {
  const cases: Array<[reason: string, advice: string]> = [
    ['USB debugging is not allowed', 'Unlock the Android device and tap Allow on the “Allow USB debugging?” prompt.'],
    ['Unauthorized', 'Unlock the Android device and tap Allow on the “Allow USB debugging?” prompt.'],
    ['Device is offline', 'Reconnect the USB cable, or toggle USB debugging off and back on in Developer Options.'],
    ['In recovery mode', 'Restart the Android device normally into Android so Tether can connect.'],
    ['Sideload', 'Restart the Android device normally into Android so Tether can connect.'],
    ['In the bootloader', 'Restart the Android device normally into Android so Tether can connect.'],
    ['Developer Mode is off',
      'On the device, open Settings › Privacy & Security › Developer Mode, turn it on and restart when asked.'],
    ['Not trusted', 'Unlock the device and tap Trust when it asks whether to trust this Mac.'],
    ['Not paired', 'Unlock the device and tap Trust when it asks whether to trust this Mac.'],
    ['Device is locked', 'Unlock the device, then keep it awake while Tether connects.'],
    ['Passcode required', 'Unlock the device, then keep it awake while Tether connects.'],
    ['Runtime is missing', 'Install the matching platform in Xcode › Settings › Components.'],
    ['iOS 27.0 is not installed', 'Install the matching platform in Xcode › Settings › Components.'],
  ];
  for (const [reason, advice] of cases) {
    assert.equal(unavailabilityAdvice(physical(reason)), advice, reason);
  }
});

test('the first matching reason wins, in the Mac’s order', () => {
  // "unauthorized" and "locked" both appear: the USB debugging advice comes first.
  assert.match(unavailabilityAdvice(physical('Unauthorized while locked')), /Allow USB debugging/);
  // "pair" comes before "lock".
  assert.match(unavailabilityAdvice(physical('Locked, pairing needed')), /tap Trust/);
});

test('a lost connection is advised by the kind of device', () => {
  assert.equal(unavailabilityAdvice(physical('Disconnected')),
    'Connect the device with a cable, or put it on the same Wi-Fi network as this Mac.');
  assert.equal(unavailabilityAdvice(simulator('Not connected')), 'Start the device again.');
  assert.equal(unavailabilityAdvice(simulator('Host unreachable')), 'Start the device again.');
});

test('without a known reason the advice is general', () => {
  for (const reason of [undefined, '', 'Something else']) {
    assert.equal(unavailabilityAdvice(physical(reason)),
      'Unlock the device and check its cable. If it still doesn’t appear, unplug it and plug it in again.');
    assert.equal(unavailabilityAdvice(simulator(reason)), 'Tether will connect as soon as the device is ready.');
  }
});

const device = (platform: Device['platform'], name: string, modelName?: string) => ({ platform, name, modelName });

test('a device that is not running is drawn with a typical screen for its kind', () => {
  const cases: Array<[ReturnType<typeof device>, number, number]> = [
    [device('ios', 'iPhone 17 Pro'), 402, 874],
    [device('ipadOs', 'iPad Air 11-inch (M3)'), 820, 1180],
    [device('watchOs', 'Apple Watch Series 11 (46mm)'), 205, 251],
    [device('tvOs', 'Apple TV 4K (3rd generation)'), 960, 540],
    [device('visionOs', 'Apple Vision Pro'), 1280, 720],
    [device('android', 'Pixel 9'), 1080 * 160 / 420, 2424 * 160 / 420],
    [device('android', 'Pixel Tablet'), 800, 1280],
    [device('android', 'Galaxy Z Flip 6'), 400, 420],
    [device('android', 'Pixel 9 Pro Fold'), 1080 * 160 / 390, 2424 * 160 / 390],
    [device('android', 'Galaxy Z Fold'), 411, 923],
    [device('ios', 'Test iPhone', 'iPhone Duo'), 466, 678],
  ];
  for (const [hint, width, height] of cases) {
    assert.deepEqual(placeholderScreenSize(hint), { width, height }, hint.name);
  }
});

test('the iPhone Duo is drawn closed, with its cover display', () => {
  const duo = device('ios', 'iPhone Duo');
  const layout = placeholderLayout(duo, true, 800, 900);
  assert.ok(layout);
  assert.equal(layout.hingeKind, 'spine');
});

test('the drawn device sits where the mirror puts a screen of the same size', () => {
  const phone = device('ios', 'iPhone 17 Pro');
  const placeholder = placeholderLayout(phone, true, 700, 900);
  const mirror = frameLayout(shapeForDevice(phone, 402, 874), 402, 874, 0, 700, 900);
  assert.deepEqual(placeholder, mirror);
});

test('a short phone viewport with the inspector open leaves room for the picture without shifting on launch', () => {
  const phone = device('ios', 'iPhone 17 Pro');
  const margin = frameMargin(phone, true, true, 84);
  const mirror = frameLayout(shapeForDevice(phone, 402, 874), 402, 874, 0, 312, 84, margin);
  assert.ok(mirror && mirror.body.height >= 70);
  assert.deepEqual(placeholderLayout(phone, true, 312, 84), mirror);
  assert.equal(frameMargin(phone, true, false, 84), frameMargin(phone, true, false));
  assert.equal(frameMargin(device('android', 'Pixel 9'), true, true, 84), 0);
});

test('without the device frame only the screen is drawn', () => {
  const layout = placeholderLayout(device('ipadOs', 'iPad Pro 13-inch (M5)'), false, 1000, 800);
  assert.ok(layout);
  assert.deepEqual(layout.body, layout.screen);
  assert.equal(layout.screenRadius, 0);
  assert.equal(layout.cutout, null);
  assert.equal(layout.homeButton, null);
  // The screen alone keeps a 12 pixel margin, as the mirror's does.
  assert.equal(layout.screen.y, 12);
});
