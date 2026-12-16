import assert from 'node:assert/strict';
import test from 'node:test';
import {
  GET_JEV, SET_JEV, SET_JEV_KEY, jevChange, jevStatus, offersJev,
} from '../../Web/src/lib/jev.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

function reply(value: unknown): RemoteResult {
  return { type: 'tool', text: JSON.stringify(value), isError: false, truncated: false };
}

test('Jev requires both browser settings operations, including when the key tool is missing', () => {
  assert.equal(offersJev(new Set([GET_JEV, SET_JEV])), true);
  assert.equal(offersJev(new Set([GET_JEV, SET_JEV_KEY])), false);
  assert.equal(offersJev(new Set([SET_JEV])), false);
  assert.equal(offersJev(new Set()), false);
});

test('One switch applies to every app without a selected device or bundle ID', () => {
  const off = jevStatus(reply({ scope: 'off', keychain: true }));
  const on = jevStatus(reply({ scope: 'all', keychain: true, hasKey: false }));
  assert.deepEqual(jevChange(off, true), { expected: 'off', scope: 'all' });
  assert.deepEqual(jevChange(on, false), { expected: 'all', scope: 'off' });
});

test('Older grants require an explicit change before they include more apps', () => {
  const scope = 'app:org.example.Sample';
  const grant = jevStatus(reply({ scope, keychain: true }));
  assert.equal(grant.scope, scope);
  assert.deepEqual(jevChange(grant, true), { expected: scope, scope: 'all' });
  assert.deepEqual(jevChange(grant, false), { expected: scope, scope: 'off' });
});

test('Only Jev status fields are retained, including when the keychain is locked', () => {
  const valid = { scope: 'off', keychain: true, hasKey: true };
  assert.deepEqual(jevStatus(reply({ ...valid, apiKey: 'should-never-appear' })), valid);
  assert.equal(jevStatus(reply({ scope: 'off', keychain: true })).hasKey, undefined);
  for (const bad of [null, {}, { ...valid, hasKey: 'yes' }, { ...valid, scope: '*' }, { ...valid, scope: 'app:' }, { ...valid, keychain: 1 }]) {
    assert.throws(() => jevStatus(reply(bad)));
  }
  assert.throws(() => jevStatus({ type: 'done' }));
});
