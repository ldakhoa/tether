// Take Offline and Bring Online from the page: who the button can act on, what it says, and how a
// change that is not answered in time is reported.

import assert from 'node:assert/strict';
import test from 'node:test';
import {
  OFFLINE_LATE_MS,
  OfflineMonitor,
  REAL_APPLE_REASON,
  SIMULATOR_REASON,
  SIMULATOR_NETWORK_TOOL,
  simulatorNetworkFrom,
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
const filterTools = new Set([...tools, SIMULATOR_NETWORK_TOOL]);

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

test('without the filter capability only a running Android device is asked about its network', () => {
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

test('only a fleet emulator describes restoration at the next start, and Wi-Fi still takes precedence', () => {
  const managed = { ...offline, fleetEmulator: true };
  assert.match(offlineControl(device(), tools, managed, false)!.tooltip, /starts or restarts/);
  assert.match(offlineControl(device(), tools, managed, false)!.tooltip, /before replay/);
  assert.match(outcome('Test Pixel', true, managed, null), /Leaving the session keeps airplane mode on/);
  assert.match(outcome('Test Pixel', true, { ...managed, wifiOn: true }, null), /still on the network/);
  assert.match(offlineControl(device(), tools, { ...managed, wifiOn: true }, false)!.tooltip, /still on the network/);
  assert.match(offlineControl(realAndroid, tools, offline, false)!.tooltip, /through a restart/);
  assert.match(outcome('Test Pixel', true, offline, null), /through a restart/);
});

test('without the filter a simulated or real iPhone has the button with the reason it does nothing', () => {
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

test('only a confirmed filter response offers simulator network control', () => {
  const filtered = simulatorNetworkFrom('{"offline":true}');
  const released = simulatorNetworkFrom('{"offline":false}');
  for (const invalid of ['null', 'true', '{}', '{"offline":"false"}', '{"airplane":true}', 'no']) {
    assert.throws(() => simulatorNetworkFrom(invalid));
  }
  for (const target of [simulator, device({ ...simulator, platform: 'ipadOs' })]) {
    assert.equal(readsNetwork(target, filterTools), true);
    assert.equal(readsNetwork({ ...target, state: 'shutdown' }, filterTools), false);
    assert.equal(offlineControl(target, filterTools, offline, false)?.pressed, false);
    assert.equal(offlineControl(target, filterTools, filtered, false, 'Held')?.unavailable, 'Held');
    assert.equal(offlineControl(target, filterTools, released, false)?.label, 'Take Offline');
    assert.match(offlineControl(target, filterTools, released, false)!.tooltip, /new external connections/);
    assert.equal(offlineControl(target, filterTools, filtered, false)?.label, 'Bring Online');
    assert.match(offlineControl(target, filterTools, filtered, false)!.tooltip, /session ends/);
  }
  for (const target of [phone, watch]) {
    assert.equal(readsNetwork(target, filterTools), false);
    assert.equal(offlineControl(target, filterTools, filtered, false)?.pressed, false);
  }
  assert.match(outcome('Phone', true, filtered, null), /open connections/);
  assert.doesNotMatch(outcome('Phone', true, filtered, null), /airplane|restart/);
  assert.match(outcome('Phone', true, released, 'Denied'), /not confirm.*Denied/);
});

test('the simulator filter covers new connections and an app-only notice stays with that app', () => {
  const whole = simulatorNetworkFrom('{"offline":true,"scope":"device","appTold":false}');
  const notice = simulatorNetworkFrom('{"offline":true,"scope":"app","appTold":true}');
  const uncertain = simulatorNetworkFrom('{"offline":true,"scope":"app","appTold":false}');
  assert.match(outcome('Phone', true, whole, null), /new connection.*open connections/);
  assert.doesNotMatch(outcome('Phone', true, whole, null), /new request|is offline/);
  for (const state of [notice, uncertain]) {
    const control = offlineControl(simulator, filterTools, state, false)!;
    assert.equal(control.label, 'Bring Online');
    assert.equal(control.take, false);
    assert.match(control.tooltip, /app only/);
    assert.doesNotMatch(outcome('Phone', true, state, null), /blocks new external connections|Phone” is offline/);
  }
  assert.match(outcome('Phone', true, notice, null), /app only/);
  assert.match(outcome('Phone', true, uncertain, null), /cannot confirm/);
  assert.throws(() => simulatorNetworkFrom('{"offline":true,"scope":"unknown"}'));
});

test('a filter that falls back to one app warns once and still permits release', async () => {
  let state = simulatorNetworkFrom('{"offline":true,"scope":"device"}');
  const { active, said, states } = monitor(async () => state);
  await active.refresh();
  state = simulatorNetworkFrom('{"offline":true,"scope":"app","appTold":true}');
  await active.refresh();
  await active.refresh();
  assert.equal(said.length, 1);
  assert.match(said[0], /app only.*Recheck/);
  state = simulatorNetworkFrom('{"offline":true,"scope":"app","appTold":false}');
  await active.refresh();
  await active.refresh();
  assert.equal(said.length, 2);
  assert.match(said[1], /cannot confirm.*Recheck/);
  await active.change(false, async () => { state = simulatorNetworkFrom('{"offline":false}'); });
  assert.equal(states.at(-1)?.state.filtered, false);
  assert.match(said.at(-1)!, /restriction.*released/);
});

test('replay waits for a read, blocks overlap, and publishes a confirmed change without a false warning', async () => {
  for (const kind of ['emulator', 'simulator'] as const) {
    const reading = Promise.withResolvers<NetworkState>();
    const gate = Promise.withResolvers<void>();
    const { active, states, said } = monitor(async () => reading.promise);
    const poll = active.refresh();
    let calls = 0;
    const prepare = active.prepareReplay(kind, async () => { calls++; await gate.promise; });
    assert.equal(calls, 0);
    reading.resolve(kind === 'emulator' ? offline : simulatorNetworkFrom('{"offline":true}'));
    await poll;
    assert.equal(calls, 1);
    assert.equal(states.at(-1)?.waiting, true);
    await assert.rejects(active.prepareReplay(kind, async () => assert.fail('overlapping replay')));
    await active.change(false, async () => assert.fail('concurrent toggle'));
    gate.resolve();
    await prepare;
    assert.equal(states.at(-1)?.waiting, false);
    assert.equal(kind === 'emulator' ? states.at(-1)?.state.airplane : states.at(-1)?.state.filtered, false);
    assert.deepEqual(said, []);
  }
});

test('a rejected or obsolete replay never reports the device online or renews access', async () => {
  for (const expired of [true, false]) {
    let reads = 0;
    const { active, states, said } = monitor(async () => { reads++; return offline; });
    await active.refresh();
    await assert.rejects(active.prepareReplay('emulator', async () => {
      if (expired) active.stop();
      else throw new Error('private');
    }));
    assert.equal(reads, 1);
    assert.deepEqual(said, []);
    assert.equal(states.at(-1)?.state.airplane, expired ? true : null);
    if (!expired) assert.equal(states.at(-1)?.state.retry, true);
  }
});

test('focus and polling share a read, and a filter change waits for it before writing once', async () => {
  const reading = Promise.withResolvers<NetworkState>();
  const released = simulatorNetworkFrom('{"offline":false}');
  let reads = 0;
  let writes = 0;
  const { active, states } = monitor(async () => {
    reads++;
    if (reads === 2) return reading.promise;
    return writes ? simulatorNetworkFrom('{"offline":true}') : released;
  });
  await active.refresh();
  const focus = active.refresh();
  const poll = active.refresh();
  const first = active.change(true, async () => { writes++; });
  const second = active.change(true, async () => { writes++; });
  assert.equal(reads, 2);
  assert.equal(writes, 0);
  reading.resolve(released);
  await Promise.all([focus, poll, first, second]);
  assert.equal(reads, 3);
  assert.equal(writes, 1);
  assert.equal(states.at(-1)?.state.filtered, true);
});

test('a queued filter change is abandoned when a refresh loses authority or the session ends', async () => {
  for (const stop of [true, false]) {
    const reading = Promise.withResolvers<NetworkState>();
    const released = simulatorNetworkFrom('{"offline":false}');
    let reads = 0;
    const { active } = monitor(async () => ++reads === 1 ? released : reading.promise);
    await active.refresh();
    const focus = active.refresh();
    const change = active.change(true, async () => assert.fail('stale filter write'));
    const poll = active.refresh();
    if (stop) {
      active.stop();
      reading.resolve(released);
    } else reading.reject(new Error('Session expired.'));
    await Promise.all([focus, change, poll]);
    assert.equal(reads, 2);
  }
});

test('a lost filter warns once and a retry cannot reapply it after a restart', async () => {
  let value: boolean | null = false;
  const { active, said, states } = monitor(async () => {
    if (value === null) throw new Error('Filter unavailable');
    return simulatorNetworkFrom(JSON.stringify({ offline: value }));
  });
  await active.refresh();
  await active.change(true, async () => { value = true; });
  assert.equal(states.at(-1)?.state.filtered, true);
  value = null;
  await active.refresh();
  await active.refresh();
  assert.equal(said.filter(text => /no longer confirm/.test(text)).length, 1);
  assert.equal(offlineControl(simulator, filterTools, states.at(-1)!.state, false)?.retry, true);
  await active.change(true, async () => assert.fail('must not take offline on an unknown state'));
  value = false;
  await active.refresh(true);
  assert.equal(states.at(-1)?.state.filtered, false);
  assert.match(said.at(-1)!, /network restriction.*ended.*Recheck/);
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

function monitor(read: () => Promise<NetworkState>) {
  const states: Array<{ state: NetworkState; waiting: boolean }> = [];
  const said: string[] = [];
  const active = new OfflineMonitor('Test Pixel', read,
    (state, waiting) => states.push({ state, waiting }), message => said.push(message));
  return { active, states, said };
}

test('a retry only reads the state; an unsupported device or a device held by someone else cannot retry', async () => {
  const failure = networkFrom(JSON.stringify({
    settings: { airplane_mode: { value: null, supported: true } }, readError: 'No reply.',
  }));
  const retry = offlineControl(device(), tools, failure, false)!;
  assert.equal(retry.label, 'Retry Network Check');
  assert.equal(retry.retry, true);
  assert.match(retry.tooltip, /No reply/);
  assert.equal(offlineControl(device(), tools, { ...online, reason: 'Use USB.' }, false)?.retry, undefined);
  const held = offlineControl(device(), tools, offline, false, 'Held elsewhere.')!;
  assert.equal(held.pressed, false);
  assert.equal(held.unavailable, 'Held elsewhere.');
  assert.equal(held.retry, undefined);
  const { active, states, said } = monitor(async () => { throw new Error('No connection.'); });
  await active.refresh();
  assert.equal(states[0].state.retry, true);
  assert.deepEqual(said, []);
  let writes = 0;
  await active.change(true, async () => { writes++; });
  await active.refresh(true);
  assert.deepEqual(said, ['No connection.']);
  assert.equal(writes, 0);
});

test('a passive return online warns once, including Wi-Fi enabled in airplane mode and an intervening read failure', async () => {
  for (const restored of [online, { ...offline, wifiOn: true }]) {
    let next: NetworkState = offline;
    const { active, said } = monitor(async () => next);
    await active.refresh();
    next = { airplane: null, wifiOn: false, reason: 'No reply.' };
    await active.refresh();
    assert.deepEqual(said, []);
    next = restored;
    await active.refresh();
    await active.refresh();
    assert.equal(said.length, 1);
    assert.match(said[0], /Test Pixel.*back online.*Recheck/);
  }
});

test('a late passive reply cannot undo a confirmed change, and simultaneous clicks write once', async () => {
  const old = Promise.withResolvers<NetworkState>();
  const writing = Promise.withResolvers<void>();
  let reads = 0;
  let writes = 0;
  const { active, states, said } = monitor(async () => {
    reads++;
    if (reads === 2) return old.promise;
    return reads === 3 ? offline : online;
  });
  await active.refresh();
  const focus = active.refresh();
  const set = async () => { writes++; await writing.promise; };
  const changing = active.change(true, set);
  assert.equal(states.at(-1)?.waiting, true);
  await active.change(true, set);
  await active.refresh();
  assert.equal(reads, 2);
  writing.resolve();
  await changing;
  old.resolve(online);
  await focus;
  assert.deepEqual(states.at(-1), { state: offline, waiting: false });
  await active.change(true, set);
  assert.equal(writes, 1);
  await active.change(false, set);
  assert.equal(writes, 2);
  assert.deepEqual(said, [outcome('Test Pixel', true, offline, null), outcome('Test Pixel', false, online, null)]);
});

test('leaving the session cancels timeout notices, follow-up reads and pending replies', async (context) => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  for (const pending of ['read', 'write', 'verify']) {
    const deferred = Promise.withResolvers<void>();
    let reads = 0;
    const { active, states, said } = monitor(async () => {
      reads++;
      if (reads > 1) await deferred.promise;
      return online;
    });
    await active.refresh();
    const operation = pending === 'read' ? active.refresh()
      : active.change(true, () => pending === 'write' ? deferred.promise : Promise.resolve());
    await Promise.resolve();
    active.stop();
    const before = states.length;
    context.mock.timers.tick(OFFLINE_LATE_MS + 1);
    deferred.resolve();
    await operation;
    await active.refresh();
    assert.deepEqual(said, []);
    assert.equal(states.length, before);
    assert.equal(reads, pending === 'write' ? 1 : 2);
  }
});

test('a rejected verification clears the late timer and never reports success', async (context) => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const said: string[] = [];
  const answer = await changeNetwork({
    name: 'Test Pixel', take: true, set: async () => {}, read: async () => { throw new Error('Not connected.'); },
    say: message => said.push(message),
  });
  context.mock.timers.tick(OFFLINE_LATE_MS + 1);
  assert.equal(answer, null);
  assert.deepEqual(said, [outcome('Test Pixel', true, null, 'Not connected.')]);
});
