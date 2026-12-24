import assert from 'node:assert/strict';
import { test } from 'node:test';
import { editConditions, readConditions } from '../Web/src/poolConditions.ts';
import { draftRule } from '../Web/src/poolRules.ts';

const profile = { session_id: 'a'.repeat(43), model: 'Pixel 9', os_version: '15', traits: 'form=phone', disposable_qa: true };
const row = {
  mac: 'desk', mode: 'shared', tokens: ['qa'], tags: ['ci'], limits: { ports: [8081, '3000-3999'] },
  profiles: [profile], future: { keep: true },
};

test('opening a rule and keeping its conditions preserves profiles, limits and unrelated settings', () => {
  const initial = structuredClone(row);
  const edit = editConditions(initial);
  assert.deepEqual(draftRule(initial, readConditions(initial, edit, 'shared'), undefined, ''), row);
  const changed = { ...edit, tags: 'ci, nightly', profiles: [{ ...profile, disposable_qa: false }] };
  assert.deepEqual(draftRule(initial, readConditions(initial, changed, 'shared'), [], '60'), {
    ...row, tags: ['ci', 'nightly'], profiles: changed.profiles, allow: [], max_lease_seconds: 60,
  });
  assert.deepEqual(initial, row);
});

test('the Mac limit, blocking every port and allowing only selected ports are distinct', () => {
  const edit = editConditions(row);
  const save = (restricted: boolean, ports: string) =>
    draftRule(row, readConditions(row, { ...edit, restricted, ports }, 'shared'), undefined, '');
  assert.equal(Object.hasOwn(save(false, '8081'), 'limits'), false);
  assert.deepEqual(save(true, '').limits, { ports: [] });
  assert.equal(editConditions({ limits: { ports: [] } }).restricted, true);
  assert.equal(editConditions({}).restricted, false);
  assert.deepEqual(save(true, '1024, 1330-1410, 65535').limits, { ports: [1024, '1330-1410', 65535] });
  for (const ports of ['80', '1024,', '2000-1999', '5000-65536', '1e4', '5000-', '8080,'.repeat(32) + '8081']) {
    assert.throws(() => save(true, ports), /ports/);
  }
});

test('required tags and enrolled phone access stay separate when a Mac changes mode', () => {
  const draft = { ...editConditions({}), tags: 'qa.nightly, lab', phones: 'tag:pool, lab-ios-0123abcd' };
  assert.deepEqual(readConditions({}, draft, 'agents_only'), {
    tags: ['qa.nightly', 'lab'], lab_phones: ['tag:pool', 'lab-ios-0123abcd'],
  });
  for (const mode of ['shared', 'single_use']) assert.throws(() => readConditions({}, draft, mode), /Agents only/);
  for (const phones of ['qa', 'tag:qa.nightly', 'lab-ios-', 'tag:qa,'.repeat(256) + 'tag:qa']) {
    assert.throws(() => readConditions({}, { ...draft, phones }, 'agents_only'), /aliases/);
  }
  for (const tags of ['qa,', 'QA', 'a'.repeat(33), 't,'.repeat(16) + 't']) {
    assert.throws(() => readConditions({}, { ...draft, tags }, 'agents_only'), /device tags/);
  }
});

test('a missing device label or repeated session must be corrected before review', () => {
  const draft = editConditions(row);
  for (const profiles of [[profile, profile], ...Object.keys(profile).filter(k => k !== 'disposable_qa')
    .map(key => [{ ...profile, [key]: '' }])]) {
    assert.throws(() => readConditions(row, { ...draft, profiles }, 'shared'), /profile/i);
  }
  assert.deepEqual(readConditions(row, { ...draft, profiles: [] }, 'shared').profiles, []);
});
