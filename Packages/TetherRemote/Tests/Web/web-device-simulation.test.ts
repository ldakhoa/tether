import assert from 'node:assert/strict';
import test from 'node:test';
import { canClearAppData, canInspectNotifications, clearAppDataPrompt } from '../../Web/src/lib/apps.ts';
import { deviceRowMenu, eraseCandidate, eraseSimulatorPrompt, stoppedSimulator } from '../../Web/src/lib/deviceActions.ts';
import {
  BIOMETRIC_ACTIONS, COMMON_TIME_ZONES, FOLD_SEQUENCES, GESTURES, RADIOS, foldArguments, simulationFeatures, splitActions,
  timeZoneArguments,
} from '../../Web/src/lib/deviceSimulation.ts';
import { createdSimulatorId } from '../../Web/src/lib/newSimulator.ts';
import { clearedNotifications, parseNotifications } from '../../Web/src/lib/simulatorTools.ts';
import type { Device, MirrorView, RemoteResult } from '../../Web/src/types.ts';

const ios: Device = { id: 'A', name: 'Test', kind: 'simulator', platform: 'ios', state: 'booted', canBoot: true };
const ipad: Device = { ...ios, platform: 'ipadOs' };
const duo: Device = { ...ios, modelName: 'iPhone Duo' };
const pixel: Device = { ...ios, kind: 'emulator', platform: 'android' };
const phone: Device = { ...ios, kind: 'physical' };
const tools = new Set(['simulate_biometric', 'set_time_zone', 'set_radio', 'split_view', 'gesture', 'fold_timeline',
  'clear_app_data', 'clone_simulator', 'erase_simulator']);
const live: MirrorView = {
  deviceId: ios.id, status: 'live', reason: '', orientation: 'landscapeLeft', isModel3D: false, info: null,
  capabilities: { touch: true, multiTouch: true, keyboard: true, buttons: true, rotation: true },
  posture: { angleSettable: true, posture: 'open', settable: ['open', 'closed'], streamId: 1, displayRevision: 1 },
};

test('simulation controls follow host availability, device kind and live capabilities', () => {
  const enabled = (device: Device, mirror: MirrorView = { ...live, posture: null, capabilities: undefined }, offered = tools) =>
    Object.entries(simulationFeatures(device, offered, mirror)).filter(([, supported]) => supported).map(([feature]) => feature);
  assert.deepEqual(enabled(ios), ['biometric', 'zone']);
  assert.deepEqual(enabled(ipad), ['biometric', 'zone', 'split']);
  assert.deepEqual(enabled(duo, live), ['biometric', 'zone', 'split', 'gesture', 'fold']);
  assert.deepEqual(enabled(pixel), ['radio', 'zone']);
  assert.deepEqual(enabled(phone), []);
  assert.deepEqual(enabled({ ...pixel, kind: 'physical' }), []);
  assert.deepEqual(enabled({ ...ios, platform: 'watchOs' }), []);
  assert.deepEqual(enabled({ ...duo, state: 'shutdown' }, live), []);
  assert.deepEqual(enabled(duo, live, new Set()), []);
  assert.deepEqual(enabled(duo, { ...live, deviceId: 'another' }), ['biometric', 'zone', 'split']);
  assert.deepEqual(enabled(duo, { ...live, status: 'starting' }), ['biometric', 'zone', 'split']);
  assert.deepEqual(enabled(duo, {
    ...live, capabilities: { ...live.capabilities!, multiTouch: false }, posture: { ...live.posture!, angleSettable: false },
  }), ['biometric', 'zone', 'split']);
  assert.deepEqual(BIOMETRIC_ACTIONS.map(([action]) => action), ['enroll', 'unenroll', 'match', 'nonmatch']);
  assert.deepEqual(RADIOS.map(([radio]) => radio), ['wifi', 'bluetooth', 'mobile_data', 'airplane']);
});

test('Split View requires touch to arrange apps and supports pairing only on an open Duo', () => {
  const common = ['left', 'right', 'swap', 'full_left', 'full_right', 'home_left', 'home_right'];
  assert.deepEqual(splitActions(ios, live), []);
  assert.deepEqual(splitActions(ipad, live).map(([action]) => action), common);
  assert.deepEqual(splitActions(duo, live).map(([action]) => action), [...common, 'pin', 'unpin']);
  assert.deepEqual(splitActions(duo, { ...live, posture: { ...live.posture!, posture: 'closed' } }), []);
  assert.deepEqual(splitActions(ipad, { ...live, capabilities: { ...live.capabilities!, touch: false } }), []);
});

test('device time zones accept presets, custom IANA names and reset, excluding offsets and paths', () => {
  for (const zone of [...COMMON_TIME_ZONES.map(({ value }) => value), 'America/Argentina/Buenos_Aires', 'Etc/GMT+4', 'reset']) {
    assert.deepEqual(timeZoneArguments(`  ${zone} `), { zone });
  }
  for (const zone of ['', 'Not/AZone', '+02:00', '-03', '/etc/localtime', '../UTC', 'UTC\nmore']) {
    assert.equal(timeZoneArguments(zone), null);
  }
});

test('gesture presets send only the arguments for their kind and fold offsets start at zero', () => {
  assert.deepEqual(GESTURES.map(([, args]) => args), [
    { kind: 'tap' }, { kind: 'pan', dy: -80 }, { kind: 'transform', scale: 0.5 }, { kind: 'transform', scale: 2 },
    { kind: 'rotate', degrees: -90 }, { kind: 'rotate', degrees: 90 },
  ]);
  const sequences = FOLD_SEQUENCES.map(([, angles]) => foldArguments(angles, 500).keyframes);
  assert.deepEqual(sequences[0].map(({ at_ms }) => at_ms), [0, 500, 1000, 1500, 2000]);
  assert.deepEqual(sequences[0].map(({ angle }) => angle), [180, 90, 0, 90, 180]);
  assert.deepEqual(sequences[1].map(({ angle }) => angle), [0, 90, 180, 90, 0]);
});

test('clone and erase only target stopped Apple handheld simulators, even if one starts during confirmation', () => {
  const stopped: Device = { ...ios, state: 'shutdown' };
  const options = (device: Device, busy = false) => deviceRowMenu(device, { tools, canCopy: false, busy, mirroring: false })
    .filter((entry) => entry !== 'separator' && (entry.action === 'clone' || entry.action === 'erase'));
  assert.deepEqual(options(stopped), [
    { action: 'clone', label: 'Duplicate…', disabled: false },
    { action: 'erase', label: 'Erase All Content and Settings…', disabled: false, destructive: true },
  ]);
  for (const entries of [options(ios), options(stopped, true)]) {
    assert.equal(entries.length, 2);
    assert.ok(entries.every((item) => item !== 'separator' && item.disabled));
  }
  const asked = { id: stopped.id, kind: 'erase' } as const;
  assert.equal(eraseCandidate([stopped], asked), stopped);
  assert.equal(stoppedSimulator([stopped], stopped.id), stopped);
  assert.equal(eraseCandidate([ios], asked), null);
  assert.equal(eraseCandidate([], asked), null);
  assert.equal(stoppedSimulator([ios], ios.id), null);
  for (const other of [pixel, phone, { ...stopped, platform: 'watchOs' } as Device]) {
    assert.deepEqual(options(other), []);
    assert.equal(eraseCandidate([{ ...other, state: 'shutdown' }], asked), null);
  }
  const prompt = eraseSimulatorPrompt(stopped);
  assert.equal(prompt.tool, 'erase_simulator');
  assert.match(prompt.title, /Test/);
  assert.match(prompt.message, /can’t be undone/);
  assert.equal(createdSimulatorId('Cloned the simulator "Test" as "Copy", id COPY-ID. It is shut down. Use boot_device to start it.'), 'COPY-ID');
});

test('hosts offering both erase tools show a single power cycle confirmation action', () => {
  const options = (device: Device, busy = false) => deviceRowMenu(device, {
    tools: new Set(['erase_simulator', 'erase_device']), canCopy: false, busy, mirroring: false,
  }).filter((entry) => entry !== 'separator' && entry.action === 'erase');
  for (const state of ['booted', 'shutdown'] as const) {
    for (const busy of [false, true]) {
      assert.deepEqual(options({ ...ios, state }, busy), [
        { action: 'erase', label: 'Erase All Content and Settings…', disabled: busy, destructive: true },
      ]);
    }
  }
  assert.deepEqual(options(phone), []);
});

test('app data reset requires an eligible app on a virtual device and identifies the destructive target', () => {
  const app = { name: 'Sample', bundleId: 'com.example.sample', developer: true, running: true };
  for (const device of [ios, ipad, pixel]) {
    assert.ok(canClearAppData(device, app, tools));
    assert.equal(canClearAppData(device, { ...app, system: true }, tools), false);
    assert.equal(canClearAppData(device, app, new Set()), false);
    assert.equal(canClearAppData({ ...device, state: 'shutdown' }, app, tools), false);
    const prompt = clearAppDataPrompt(device, app);
    assert.match(prompt.title, /Sample/);
    assert.match(prompt.message, /com\.example\.sample.*Test.*can’t be undone/);
  }
  assert.equal(canClearAppData(ios, { ...app, developer: false }, tools), false);
  assert.equal(canClearAppData(phone, app, tools), false);
  assert.equal(canClearAppData({ ...pixel, kind: 'physical' }, app, tools), false);
});

test('each delivered-notifications action is available independently on a running iOS simulator', () => {
  for (const tool of ['list_notifications', 'clear_notifications']) {
    const names = new Set([tool]);
    assert.ok(canInspectNotifications(ios, names));
    assert.ok(canInspectNotifications(ipad, names));
    assert.equal(canInspectNotifications(phone, names), false);
    assert.equal(canInspectNotifications(pixel, names), false);
    assert.equal(canInspectNotifications({ ...ios, state: 'shutdown' }, names), false);
  }
  assert.equal(canInspectNotifications(ios, new Set()), false);
});

test('notification replies must identify the requested app and contain valid rows and counts', () => {
  const reply = (data: unknown): RemoteResult => ({ type: 'tool', text: JSON.stringify(data), isError: false, truncated: false });
  const id = 'com.example.sample';
  const row = { id: 'notice', title: 'Title', subtitle: '', body: 'Body', date: '2026-12-15T14:20:00Z' };
  const list = { bundle_id: id, count: 1, notifications: [row] };
  assert.deepEqual(parseNotifications(reply(list), id), [row]);
  const newer = { ...row, id: 'newer', date: '2026-12-15T14:30:00Z' };
  assert.deepEqual(parseNotifications(reply({ ...list, count: 2, notifications: [row, newer] }), id), [newer, row]);
  assert.throws(() => parseNotifications(reply({ ...list, notifications: [{ ...row, date: 'bad' }] }), id), /invalid list/);
  assert.throws(() => parseNotifications(reply(list), 'another.app'), /invalid list/);
  assert.throws(() => parseNotifications(reply({ ...list, notifications: [null] }), id), /invalid list/);
  assert.throws(() => parseNotifications(reply({ ...list, count: 9 }), id), /invalid list/);
  assert.equal(clearedNotifications(reply({ bundle_id: id, cleared: 2 }), id), 2);
  assert.throws(() => clearedNotifications(reply({ bundle_id: 'other', cleared: 1 }), id), /could not confirm/);
  assert.throws(() => clearedNotifications(reply({ bundle_id: id, cleared: -1 }), id), /could not confirm/);
});
