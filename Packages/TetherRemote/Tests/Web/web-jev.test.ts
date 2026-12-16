import assert from 'node:assert/strict';
import test from 'node:test';
import {
  GET_JEV, SET_JEV, SET_JEV_KEY, jevChange, jevSimulator, jevStatus, offersJev, validBundleId,
} from '../../Web/src/lib/jev.ts';
import type { Device, RemoteResult } from '../../Web/src/types.ts';

function reply(value: unknown): RemoteResult {
  return { type: 'tool', text: JSON.stringify(value), isError: false, truncated: false };
}

test('Jev requires both browser settings operations, including when the key tool is missing', () => {
  assert.equal(offersJev(new Set([GET_JEV, SET_JEV])), true);
  assert.equal(offersJev(new Set([GET_JEV, SET_JEV_KEY])), false);
  assert.equal(offersJev(new Set([SET_JEV])), false);
  assert.equal(offersJev(new Set()), false);
});

test('Jev changes carry the last app seen on this tab and revoke before switching apps', () => {
  const off = jevStatus(reply({ bundleId: '', keychain: true }));
  const on = jevStatus(reply({ bundleId: 'org.example.Sample', keychain: true, hasKey: false }));
  assert.deepEqual(jevChange(off, true, '  org.example.Sample  '), { expected: '', bundleId: 'org.example.Sample' });
  assert.deepEqual(jevChange(on, false, 'org.example.Other'), { expected: 'org.example.Sample', bundleId: '' });
  assert.throws(() => jevChange(on, true, 'org.example.Other'));
  for (const bad of ['', '*', 'com.apple.Safari', 'COM.APPLE.Preferences', '  ', 'a b', 'a..b', 'org.example.*']) {
    assert.equal(validBundleId(bad), false);
    assert.throws(() => jevChange(off, true, bad));
  }
});

test('Only Jev status fields are retained, including when the keychain is locked', () => {
  const valid = { bundleId: '', keychain: true, hasKey: true };
  assert.deepEqual(jevStatus(reply({ ...valid, apiKey: 'should-never-appear' })), valid);
  assert.equal(jevStatus(reply({ bundleId: '', keychain: true })).hasKey, undefined);
  for (const bad of [null, {}, { ...valid, hasKey: 'yes' }, { ...valid, bundleId: '*' }, { ...valid, keychain: 1 }]) {
    assert.throws(() => jevStatus(reply(bad)));
  }
  assert.throws(() => jevStatus({ type: 'done' }));
});

test('Use Current App requires a booted iOS simulator', () => {
  const sim: Device = { id: 'sim', name: 'Test iPhone', kind: 'simulator', platform: 'ios', state: 'booted', canBoot: false };
  assert.equal(jevSimulator(sim), 'sim');
  assert.equal(jevSimulator(null), null);
  assert.equal(jevSimulator({ ...sim, kind: 'physical' }), null);
  assert.equal(jevSimulator({ ...sim, platform: 'watchOs' }), null);
  assert.equal(jevSimulator({ ...sim, state: 'shutdown' }), null);
});
