import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { Comparison } from '../../Web/src/lib/comparisonState.ts';
import { compare, currentTarget, pin, readChecks } from '../../Web/src/lib/comparison.ts';

const file = readFileSync(new URL('../../../../Tools/LakesideDemo/checkout.yaml', import.meta.url), 'utf8');
const steps = readChecks(file);
function fixture() {
  const devices = ['ios', 'android', 'other'].map(id => ({
    id, name: 'Test Phone', registrationId: id + '-first', kind: id === 'android' ? 'emulator' : 'simulator',
    platform: id === 'android' ? 'android' : 'ios', state: 'booted',
  }));
  const taps: string[] = [];
  const grants = new Map(devices.map(d => [d.id, d.id + '-control']));
  const flags = { invalid: false, reject: true, takeover: false };
  const link = {
    isConnected: true, config: { storageKey: 'test-host' },
    sessionAccess: { controlKey: id => grants.get(id), followControl: () => () => {} },
    request: async build => {
      const { deviceId, argumentsJson } = build(1);
      const { mode, step } = JSON.parse(argumentsJson);
      let result = { status: 'passed', elapsed_ms: 1 };
      if (mode === 'check') {
        result.status = flags.invalid && deviceId === 'android' && step.visible?.label === 'You’re booked!' ? 'invalid' : 'ready';
      } else if (step.tap) {
        taps.push(deviceId);
        if (flags.takeover && deviceId === 'android') grants.delete('android');
      } else if (step.visible?.label === 'View trip' && deviceId === 'android' && flags.reject) {
        result = { status: 'failed', kind: 'product', elapsed_ms: 13 };
      }
      return { type: 'tool', text: JSON.stringify(result) };
    },
  };
  const pair = devices.slice(0, 2).map(d => pin(link, d));
  const run = (targets = pair) => compare(link, () => devices, steps, targets, new AbortController().signal);
  return { run, pair, flags, taps, grants, link, devices };
}

test('every step and grant is checked before either device receives input', async () => {
  const f = fixture();
  f.flags.invalid = true;
  await assert.rejects(f.run());
  await assert.rejects(f.run([f.pair[0], f.pair[0]]));
  f.flags.invalid = false;
  f.grants.delete('android');
  await assert.rejects(f.run());
  assert.deepEqual(f.taps, []);
  for (const source of ['steps: [{tap: {id: reserve}, other: 1}]', 'steps: [unknown]', 'steps: [a]\nsteps: [b]', 'steps: [{tap: [1,2]}]']) {
    assert.throws(() => readChecks(source));
  }
});

test('a failed assertion can restart from the listing with only the original target', async () => {
  const f = fixture();
  const [left, right] = await f.run();
  assert.deepEqual(left.results.map(r => r.status), ['passed', 'passed', 'passed', 'passed']);
  assert.deepEqual(right.results.map(r => r.status), ['passed', 'passed', 'failed', 'not reached']);
  assert.equal(right.results[2].ms, 13);
  assert.equal(right.retry, true);
  assert.equal(left.retry, false);
  f.flags.reject = false;
  const confirmed = currentTarget(right.target, f.link, f.devices);
  assert.ok(confirmed);
  const [next] = await f.run([confirmed]);
  assert.ok(next.results.every(r => r.status === 'passed'));
  assert.deepEqual(f.taps, ['ios', 'android', 'android']);
  f.link.config.storageKey = 'replacement';
  await assert.rejects(f.run([confirmed]));
  assert.equal(currentTarget(right.target, f.link, f.devices), null);
});

test('takeover stops the affected run without repeating an uncertain tap', async () => {
  const f = fixture();
  f.flags.takeover = true;
  const [left, right] = await f.run();
  assert.equal(left.results[3].status, 'passed');
  assert.ok(right.results.some(r => r.status === 'stopped'));
  assert.equal(right.retry, false);
  assert.equal(f.taps.filter(id => id === 'android').length, 1);
});

test('a comparison requires a registration and never saves a control grant in the results', async () => {
  const f = fixture();
  assert.throws(() => pin(f.link, { ...f.devices[0], registrationId: undefined }));
  assert.throws(() => pin(f.link, { ...f.devices[1], registrationId: ' ' }));
  const [left, right] = await f.run();
  assert.equal(left.target.name, right.target.name);
  assert.notEqual(left.target.id, right.target.id);
  assert.equal('grant' in left.target, false);
  assert.equal('grant' in right.target, false);
});

test('preflight and every action carry the same device registration', async () => {
  const f = fixture();
  const original = f.link.request;
  const sent = [];
  f.link.request = async build => {
    const message = build(1);
    const { mode, registration } = JSON.parse(message.argumentsJson);
    sent.push([mode, message.deviceId, registration]);
    return original(() => message);
  };
  await f.run();
  assert.ok(sent.some(([mode]) => mode === 'check'));
  assert.ok(sent.some(([mode]) => mode === 'verify'));
  for (const [, id, registration] of sent) assert.equal(registration, id + '-first');
});

function page(f) {
  const state = new Comparison(f.link.config.storageKey);
  state.show(true);
  state.choose(0, f.devices[0]);
  state.choose(1, f.devices[1]);
  state.edit(file);
  return state;
}

test('reconnect retains both cards and the reviewed flow but requires fresh control and confirmation', async () => {
  const f = fixture();
  const state = page(f);
  const run = (retry?, confirmation?) => state.run(f.link, () => f.devices, retry, confirmation);
  await run();
  const [left, right] = state.getSnapshot().attempts;
  const before = currentTarget(right.target, f.link, f.devices);
  f.link.isConnected = false;
  f.grants.clear();
  state.stop();
  assert.equal(currentTarget(right.target, f.link, f.devices), null);
  assert.deepEqual(state.getSnapshot().choices.map(c => c.id), ['ios', 'android']);
  assert.equal(state.getSnapshot().source, file);
  assert.deepEqual(state.getSnapshot().attempts, [left, right]);
  f.link.isConnected = true;
  assert.equal(currentTarget(right.target, f.link, f.devices), null);
  f.grants.set('android', 'new-control');
  await run(right, before);
  await run(right);
  assert.equal(currentTarget(right.target, f.link, [f.devices[0]]), null);
  const fresh = currentTarget(right.target, f.link, f.devices);
  assert.ok(fresh);
  f.devices[1].registrationId = 'replacement';
  assert.equal(currentTarget(right.target, f.link, f.devices), null);
  await run(right, fresh);
  f.devices[1].registrationId = 'android-first';
  f.link.config.storageKey = 'another';
  await run(right, fresh);
  assert.deepEqual(f.taps, ['ios', 'android']);
  f.link.config.storageKey = 'test-host';
  f.flags.reject = false;
  await Promise.all([run(right, fresh), run(right, fresh)]);
  await run(right, fresh);
  const attempts = state.getSnapshot().attempts;
  assert.deepEqual(f.taps, ['ios', 'android', 'android']);
  assert.equal(attempts.length, 3);
  assert.equal(attempts[0], left);
  assert.equal(attempts[1].retry, false);
  assert.ok(attempts[2].results.every(r => r.status === 'passed'));
});

test('disconnect after a sibling finishes preserves its pass and never repeats an uncertain tap', async () => {
  const f = fixture();
  const state = page(f);
  const original = f.link.request;
  const finished = Promise.withResolvers();
  f.link.request = async build => {
    const message = build(1);
    const { mode, step } = JSON.parse(message.argumentsJson);
    const reply = await original(() => message);
    if (mode === 'verify' && message.deviceId === 'ios' && step.visible?.label === 'You’re booked!') {
      setImmediate(() => finished.resolve());
    }
    if (mode === 'verify' && message.deviceId === 'android' && step.tap) {
      await finished.promise;
      f.link.isConnected = false;
      state.stop();
      f.link.isConnected = true;
      f.grants.set('android', 'fresh');
    }
    return reply;
  };
  await state.run(f.link, () => f.devices);
  const [left, right] = state.getSnapshot().attempts;
  assert.ok(left.results.every(r => r.status === 'passed'));
  assert.equal(right.retry, false);
  assert.deepEqual(right.results.map(r => r.status), ['passed', 'stopped', 'not reached', 'not reached']);
  await state.run(f.link, () => f.devices);
  assert.deepEqual(f.taps, ['ios', 'android']);
});

test('a replacement before run refuses the whole pair and a failed retry cannot be repeated', async () => {
  const f = fixture();
  const state = page(f);
  f.devices[0].registrationId = 'other';
  await state.run(f.link, () => f.devices);
  assert.deepEqual(f.taps, []);
  state.choose(0, f.devices[0]);
  await state.run(f.link, () => f.devices);
  const failure = state.getSnapshot().attempts[1];
  const current = currentTarget(failure.target, f.link, f.devices);
  await state.run(f.link, () => f.devices, failure, current);
  const failedAgain = state.getSnapshot().attempts[2];
  assert.equal(failedAgain.retry, false);
  await state.run(f.link, () => f.devices, failedAgain, current);
  assert.deepEqual(f.taps, ['ios', 'android', 'android']);
});

test('a stopped choice never adopts the registration of a replacement after boot or reconnect', async () => {
  for (const registrationId of ['android-first', '', undefined]) {
    const f = fixture();
    Object.assign(f.devices[1], { state: 'shutdown', registrationId, canBoot: true });
    const state = page(f);
    f.link.isConnected = false;
    state.stop();
    Object.assign(f.devices[1], { state: 'booted', registrationId: 'replacement' });
    f.link.isConnected = true;
    f.grants.set('android', 'fresh-control');
    await state.run(f.link, () => f.devices);
    assert.deepEqual(f.taps, []);
    assert.equal(state.getSnapshot().attempts.length, 0);
    state.choose(1, f.devices[1]);
    await state.run(f.link, () => f.devices);
    assert.deepEqual(f.taps, ['ios', 'android']);
  }
});

test('a comparison starts only the selected stopped registration, with the whole pair under control', async () => {
  const f = fixture();
  Object.assign(f.devices[1], { state: 'shutdown', canBoot: true });
  const state = page(f);
  const boots: string[][] = [];
  const start = () => state.start(f.link, f.devices, new Set(), (d, token) => boots.push([d.id, token]));
  f.devices[1].registrationId = 'replacement';
  start();
  f.devices[1].registrationId = 'android-first';
  f.grants.delete('ios');
  start();
  f.grants.set('ios', 'returned');
  f.link.config.storageKey = 'different';
  start();
  f.link.config.storageKey = 'test-host';
  f.devices[0].registrationId = 'replacement';
  start();
  assert.deepEqual(boots, []);
  state.choose(0, f.devices[0]);
  start();
  assert.deepEqual(boots, [['android', 'android-first']]);
  f.devices[1].state = 'booted';
  await state.run(f.link, () => f.devices);
  assert.deepEqual(f.taps, ['ios', 'android']);
});

test('an unverified choice cannot borrow a registration from a later inventory for boot or control', () => {
  const f = fixture();
  Object.assign(f.devices[1], { state: 'shutdown', registrationId: undefined, canBoot: true });
  const state = page(f);
  f.devices[1].registrationId = 'later';
  assert.equal(state.pair(f.link, f.devices), null);
  state.start(f.link, f.devices, new Set(), () => assert.fail('unconfirmed start'));
  state.choose(1, f.devices[1]);
  assert.ok(state.pair(f.link, f.devices));
  f.devices[1].name = 'Different name';
  assert.equal(state.pair(f.link, f.devices), null);
});
