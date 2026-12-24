import assert from 'node:assert/strict';
import { test } from 'node:test';
import { allowedAccess, filterTokens, tokenRequest, tokenStatus } from '../Web/src/tokenSettings.ts';

test('token access matches the owner role and grants just the chosen scope', () => {
  for (const role of ['admin', 'developer', 'qa', 'viewer', 'unknown']) {
    const expected = ['view'];
    if (['admin', 'developer', 'qa'].includes(role)) expected.push('write', 'devices');
    if (role === 'admin') expected.push('host', 'operations', 'administrator');
    assert.deepEqual(allowedAccess(role).map(option => option.value), expected);
    for (const access of ['view', 'write', 'devices', 'host', 'other']) {
      assert.deepEqual(tokenRequest(role, '  Test  ', access, '30', '8'), expected.includes(access)
        ? { name: 'Test', days: 30, write: access === 'write', devices: access === 'devices', host: access === 'host' }
        : null);
    }
  }
});

test('custom lifetimes cannot accidentally become unlimited and switching away ignores stale days', () => {
  for (const invalid of ['', '0', '-1', '99.9', '366', '1e2', 'never', ' 1', 'Infinity']) {
    assert.equal(tokenRequest('viewer', 'Test', 'view', 'custom', invalid), null);
  }
  for (const days of [1, 365]) assert.equal(tokenRequest('qa', 'Test', 'write', 'custom', String(days))?.days, days);
  assert.equal(tokenRequest('qa', 'Test', 'devices', 'never', '10')?.days, null);
  assert.equal(tokenRequest('qa', 'Test', 'view', '90', '366')?.days, 90);
  for (const invalid of [' ', 'a'.repeat(61)]) assert.equal(tokenRequest('qa', invalid, 'view', '7', ''), null);
});

test('expiration filters respect the hub decision, inclusive cutoffs and duplicate names', () => {
  const now = 1800000000;
  const permanent = { id: 'internal', name: 'Build', write: false, devices: false, host: null, expires: null, expired: false };
  const soon = { ...permanent, id: 'soon', expires: now + 7 * 86400 };
  const active = { ...soon, id: 'active', name: 'CI', expires: soon.expires + 1 };
  const expired = { ...soon, id: 'old', expires: now };
  const serverExpired = { ...active, id: 'server', expired: true };
  const tokens = [permanent, soon, active, expired, serverExpired];
  assert.deepEqual(filterTokens(tokens, '', 'active', now), [permanent, soon, active]);
  assert.deepEqual(filterTokens(tokens, '', 'expired', now), [expired, serverExpired]);
  assert.deepEqual(filterTokens(tokens, ' BUILD ', 'soon', now), [soon]);
  assert.deepEqual(filterTokens(tokens, 'build', 'permanent', now), [permanent]);
  assert.deepEqual(filterTokens(tokens, 'internal', '', now), []);
  assert.equal(tokenStatus(soon, soon.expires), 'expired');
});

test('operations and short-lived administrator access are independent, administrator-only choices', () => {
  for (const role of ['viewer', 'developer', 'qa', 'unknown']) {
    for (const kind of ['administrator', 'operations']) assert.equal(tokenRequest(role, 'Test', kind, '7', ''), null);
  }
  assert.deepEqual(tokenRequest('admin', ' Test ', 'operations', '7', ''),
    { name: 'Test', days: 7, operations: true, host: false, write: false, devices: false });
  assert.deepEqual(tokenRequest('admin', ' Test ', 'administrator', 'custom', '90'),
    { name: 'Test', days: 90, administrator: true });
  for (const days of ['0', '91', '365', 'never', '1.5']) {
    assert.equal(tokenRequest('admin', 'Test', 'administrator', days, ''), null);
  }
});
