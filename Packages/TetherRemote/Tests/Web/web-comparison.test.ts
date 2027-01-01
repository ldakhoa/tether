import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { compare, pin, readChecks } from '../../Web/src/lib/comparison.ts';

const file = readFileSync(new URL('../../../../Tools/LakesideDemo/checkout.yaml', import.meta.url), 'utf8');
const steps = readChecks(file);
function fixture() {
  const devices = ['ios', 'android', 'other'].map(id => ({
    id, name: id, kind: id === 'android' ? 'emulator' : 'simulator',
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
  return { run, pair, flags, taps, grants, link };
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
  const [next] = await f.run([right.target]);
  assert.ok(next.results.every(r => r.status === 'passed'));
  assert.deepEqual(f.taps, ['ios', 'android', 'android']);
  f.link.config.storageKey = 'replacement';
  await assert.rejects(f.run([right.target]));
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
