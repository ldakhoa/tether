import assert from 'node:assert/strict';
import { test } from 'node:test';
import { applyRules, changeRule, describeFeatures, draftRule, previewRules, toggleToken } from '../Web/src/poolRules.ts';

const row = { mac: 'desk', mode: 'shared', tokens: [{ id: 'existing', max_held: 3 }], future: { limit: 10 } };
const rules = { pools: [row, { ...row, mac: 'studio' }], names: { group: ['desk', 'studio'], phones: ['desk'] } };

test('access edits preserve unrecognized fields, limits, groups and every untouched Mac', () => {
  const next = changeRule(rules, 'desk', toggleToken(row, 'second'));
  assert.deepEqual(next.pools[0], { ...row, tokens: [...row.tokens, 'second'] });
  assert.equal(next.pools[1], rules.pools[1]);
  assert.deepEqual(next.names, rules.names);
  assert.deepEqual(toggleToken(next.pools[0], 'second'), row);
  assert.throws(() => changeRule(rules, 'studio', row), /Mac/);
  assert.deepEqual(changeRule(next, 'desk'), { pools: [rules.pools[1]], names: { group: ['studio'] } });
});

test('the Mac default, no features and permission to save device versions are distinct', () => {
  const initial = { ...row, allow: ['screen'], downloads: false, max_lease_seconds: 300 };
  const inherited = draftRule(initial, {}, undefined, '');
  assert.deepEqual(inherited, { ...row, downloads: false });
  assert.match(describeFeatures(inherited.allow), /Saving device versions is off/);
  const closed = draftRule(initial, {}, [], '60');
  assert.deepEqual(closed, { ...initial, allow: [], max_lease_seconds: 60 });
  assert.match(describeFeatures(closed.allow), /No hold features/);
  const features = ['screen', 'baselines', 'future_feature'];
  const grant = draftRule({ ...initial, downloads: true }, { tags: ['test'] }, features, '1200');
  features.length = 0;
  assert.deepEqual(grant, { ...row, tags: ['test'], downloads: true, max_lease_seconds: 1200,
    allow: ['screen', 'baselines', 'future_feature'] });
  assert.equal(describeFeatures(grant.allow), 'Live screen and input, Save device versions, future_feature');
  assert.deepEqual(initial.allow, ['screen']);
});

test('a malformed duration never removes a cap and additional settings cannot override the controls', () => {
  for (const lease of ['0', '-1', '0.5', '1e3', '4294967296', ' ']) {
    assert.throws(() => draftRule(row, {}, [], lease), /seconds/);
  }
  for (const key of ['mac', 'tokens', 'mode', 'allow', 'downloads', 'max_lease_seconds']) {
    assert.throws(() => draftRule(row, { [key]: null }, [], '60'), /cannot change/);
  }
  for (const extra of [null, [], false, '{']) assert.throws(() => draftRule(row, extra as never, [], '60'));
});

test('review sends the whole policy, then saves only the snapshot whose losses were reviewed', async t => {
  const draft = structuredClone(rules);
  const sent: unknown[] = [];
  t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    sent.push([path, options.method, JSON.parse(String(options.body))]);
    return Response.json({ version: 'v1', changes: [], losses: ['One person loses access.'], dry_run: true, needs_yes: true });
  });
  const plan = await previewRules('v1', draft);
  assert.equal(sent.length, 1);
  draft.pools.length = 0;
  draft.names.group.length = 0;
  await applyRules(plan);
  assert.deepEqual(sent, [
    ['/api/v1/admin/device-pools', 'PUT', { version: 'v1', ...rules, dry_run: true }],
    ['/api/v1/admin/device-pools', 'PUT', { version: 'v1', ...rules, yes: true }],
  ]);
});

test('an unavailable preview cannot be mistaken for approval to close every Mac', async t => {
  t.mock.method(globalThis, 'fetch', async () => Response.json({ version: 'v2', changes: [], losses: [], dry_run: true }));
  await assert.rejects(previewRules('v1', { pools: [], names: {} }), /preview/);
});
