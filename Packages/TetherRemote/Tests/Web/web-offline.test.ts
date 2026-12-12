// Take Offline and Bring Online from the page: who the button can act on, what it says, and how a
// change that is not answered in time is reported.

import assert from 'node:assert/strict';
import test from 'node:test';
import {
  REAL_APPLE_REASON,
  SIMULATOR_REASON,
  changeNetwork,
  lateNotice,
  networkFrom,
  offlineControl,
  outcome,
  readsNetwork,
} from '../../Web/src/lib/offline.ts';
import type { NetworkState } from '../../Web/src/lib/offline.ts';
import type { Device } from '../../Web/src/types.ts';

const tools = new Set(['get_device_settings', 'set_device_setting']);

const device = (overrides: Partial<Device> = {}): Device => ({
  id: '00000000-0000-0000-0000-00000000A001',
  name: 'Test Pixel',
  kind: 'emulator',
  platform: 'android',
  state: 'booted',
  canBoot: true,
  ...overrides,
});
const simulator = device({ name: 'Test iPhone', kind: 'simulator', platform: 'ios' });
const watch = device({ name: 'Test Watch', kind: 'simulator', platform: 'watchOs' });
const phone = device({ name: 'Test Phone', kind: 'physical', platform: 'ios' });
const realAndroid = device({ kind: 'physical' });

const online: NetworkState = { airplane: false, wifiOn: false, reason: null };
const offline: NetworkState = { airplane: true, wifiOn: false, reason: null };

test('only a running Android device is asked about its network', () => {
  assert.equal(readsNetwork(device(), tools), true);
  assert.equal(readsNetwork(realAndroid, tools), true);
  assert.equal(readsNetwork(device({ state: 'shutdown' }), tools), false);
  assert.equal(readsNetwork(simulator, tools), false);
  assert.equal(readsNetwork(phone, tools), false);
  assert.equal(readsNetwork(device(), new Set(['get_device_settings'])), false);
});

test('an Android device offers the change that its own state calls for', () => {
  const take = offlineControl(device(), tools, online, false);
  assert.deepEqual(
    [take?.label, take?.take, take?.pressed, take?.unavailable],
    ['Take Offline', true, false, null],
  );
  const bring = offlineControl(device(), tools, offline, false);
  assert.deepEqual(
    [bring?.label, bring?.take, bring?.pressed, bring?.unavailable],
    ['Bring Online', false, true, null],
  );
  assert.match(bring!.tooltip, /through a restart/);
  assert.match(offlineControl(device(), tools, { ...offline, wifiOn: true }, false)!.tooltip,
    /still on the network/);
});

test('an iPhone, simulated or real, has the button with the reason it does nothing', () => {
  for (const [target, reason] of [[simulator, SIMULATOR_REASON], [watch, SIMULATOR_REASON], [phone, REAL_APPLE_REASON]] as const) {
    const control = offlineControl(target, tools, undefined, false);
    assert.equal(control?.label, 'Take Offline');
    assert.equal(control?.unavailable, reason);
    assert.equal(control?.tooltip, reason);
    assert.equal(control?.pressed, false);
    // Whatever a host claims, the page does not show such a device as offline.
    assert.equal(offlineControl(target, tools, offline, false)?.pressed, false);
  }
});

test('the button says why it cannot act yet', () => {
  assert.equal(offlineControl(null, tools, undefined, false), null);
  assert.equal(offlineControl(device(), new Set(), online, false), null);
  assert.match(offlineControl(device({ state: 'shutdown' }), tools, undefined, false)!.unavailable!, /not running/);
  assert.match(offlineControl(device(), tools, undefined, false)!.unavailable!, /Reading/);
  assert.match(offlineControl(device(), tools, online, true)!.unavailable!, /Waiting/);
  assert.equal(offlineControl(device(), tools, { ...online, reason: 'Connected over Wi-Fi.' }, false)!.unavailable,
    'Connected over Wi-Fi.');
  assert.match(offlineControl(device(), tools, { ...online, airplane: null }, false)!.unavailable!, /has not said/);
});

test('the state is read from the settings answer', () => {
  const answer = (airplane: object, extra: object = {}) =>
    JSON.stringify({ settings: { airplane_mode: airplane }, ...extra });
  assert.deepEqual(networkFrom(answer({ value: true, supported: true, reason: null })), offline);
  assert.deepEqual(
    networkFrom(answer({ value: true, supported: true, reason: null }, { wifiOnInAirplaneMode: true })),
    { airplane: true, wifiOn: true, reason: null },
  );
  assert.deepEqual(
    networkFrom(answer({ value: false, supported: false, reason: 'Connected over Wi-Fi.' })),
    { airplane: false, wifiOn: false, reason: 'Connected over Wi-Fi.' },
  );
  assert.equal(networkFrom(answer({ value: null, supported: false, reason: null }, { readError: 'No answer.' })).reason,
    'No answer.');
  // A host that knows nothing of airplane mode, or says something else, offers no change.
  for (const text of ['{"settings":{}}', 'not JSON', 'null']) {
    const state = networkFrom(text);
    assert.equal(state.airplane, null);
    assert.ok(state.reason);
  }
});

test('the news after a change says what the device reports, not what was asked', () => {
  assert.match(outcome('Test Pixel', true, offline, null), /is offline\. It stays offline, through a restart/);
  assert.match(outcome('Test Pixel', false, online, null), /is back online/);
  assert.match(outcome('Test Pixel', true, { ...offline, wifiOn: true }, null), /still on the network/);
  assert.match(outcome('Test Pixel', true, online, null), /did not go offline: it still says airplane mode is off/);
  assert.match(outcome('Test Pixel', false, offline, 'adb gave up.'), /did not come back online.*adb gave up\./);
  assert.match(outcome('Test Pixel', true, null, 'No answer.'), /cannot tell whether “Test Pixel” went offline\. No answer\./);
  // The change failed but the device reports the state asked for: that is what is said.
  assert.match(outcome('Test Pixel', true, offline, 'The connection dropped.'), /is offline/);
});

test('a change answered in time says only how it ended', async () => {
  const said: string[] = [];
  const state = await changeNetwork({
    name: 'Test Pixel', take: true,
    set: async () => 'set', read: async () => offline,
    say: (message) => said.push(message),
  });
  assert.deepEqual(state, offline);
  assert.deepEqual(said, [outcome('Test Pixel', true, offline, null)]);
});

test('a change not answered in time is said to be unchanged, and the late answer is still shown', async () => {
  const said: string[] = [];
  let answer!: () => void;
  // The device answers only once the page has given up waiting, so no time has to be guessed.
  const change = changeNetwork({
    name: 'Test Pixel', take: true,
    set: () => new Promise<void>((resolve) => { answer = resolve; }),
    read: async () => offline,
    say: (message) => {
      said.push(message);
      if (said.length === 1) answer();
    },
    lateMs: 1,
  });
  await change;
  assert.deepEqual(said, [lateNotice('Test Pixel'), outcome('Test Pixel', true, offline, null)]);
  assert.match(said[0], /unchanged as far as Tether can tell/);
});

test('a change that fails reads the device again and says why', async () => {
  const said: string[] = [];
  await changeNetwork({
    name: 'Test Pixel', take: true,
    set: async () => { throw new Error('adb refused.'); },
    read: async () => online,
    say: (message) => said.push(message),
  });
  assert.deepEqual(said, ['“Test Pixel” did not go offline: it still says airplane mode is off. adb refused.']);
});
