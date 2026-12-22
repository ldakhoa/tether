import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { ActiveSession, FleetView } from '../Web/src/dashboard.ts';
import { catalogResults, liveResults, orderResults, scopes, type Result } from '../Web/src/workspaceSearch.ts';

test('search categories are limited to the current workspace', () => {
  assert.deepEqual(scopes(false), ['All', 'Devices', 'Sessions']);
  assert.deepEqual(scopes(true), ['All', 'Devices', 'Sessions', 'Builds', 'Runs']);
});

test('live results preserve device identity and exclude expired and unlinked sessions', () => {
  let opens = 0;
  const session = { key: 'session', name: 'Phone', holder: 'Demo', detail: 'Lab',
    expires: null, href: '#sessions/host/phone/id-visible' } as ActiveSession;
  const fleet = {
    canOpen: true, searchDevices: (words: string) => {
      assert.equal(words, 'phone');
      return [{ key: 'host/phone', name: 'Phone', detail: 'Lab', open: () => { opens++; } }];
    },
    sessions: { rows: [session, { ...session, expires: Date.now() - 1 }, { ...session, href: null },
      { ...session, href: '/somewhere-else' }] },
  } as FleetView;
  assert.deepEqual(liveResults(fleet, '  ', 'All'), []);
  const rows = liveResults(fleet, 'phone', 'All');
  assert.deepEqual(rows.map(row => row.key), ['device:host/phone', 'session']);
  assert.equal(opens, 0);
  rows[0].open();
  assert.equal(opens, 1);
  assert.deepEqual(liveResults({ ...fleet, canOpen: false }, 'phone', 'Devices'), []);
  assert.equal(liveResults(fleet, 'demo lab', 'Sessions')[0].key, 'session');
  assert.deepEqual(liveResults(fleet, 'phone', 'Builds'), []);
});

test('typing in local categories, a blank query or cancellation never starts a catalog request', async () => {
  const controller = new AbortController();
  let count = 0;
  const api = async () => { count++; };
  for (const scope of ['Devices', 'Sessions'] as const) {
    assert.deepEqual(await catalogResults(api, 'phone', scope, controller.signal), { rows: [], failed: [] });
  }
  await catalogResults(api, '   ', 'All', controller.signal);
  controller.abort();
  await assert.rejects(catalogResults(api, 'phone', 'All', controller.signal), { name: 'AbortError' });
  assert.equal(count, 0);
});

test('catalog queries are encoded as data, carry the same signal and only return valid result identifiers', async () => {
  const signal = new AbortController().signal;
  const id = 'abcdef00-1111-2222-3333-444444444444';
  const calls: string[] = [];
  const result = await catalogResults(async (path, method, body, received) => {
    assert.equal(method, 'GET');
    assert.equal(body, undefined);
    assert.equal(received, signal);
    calls.push(path);
    if (path === 'apps') return [{ id: 2, name: 'Tea & cake' }, { id: 3, name: 'Unrelated' }, { id: -1, name: 'Tea & cake' }];
    if (path.startsWith('builds?')) return { items: [{ id: 4, platform: 'ios', name: 'Snack', version_name: '2.1' },
      { id: '4#runs', name: 'Invalid' }] };
    return { items: [{ id, status: 'passed', build: { appName: 'Tea & cake' } }, { id: id + '#runs', status: 'failed' }] };
  }, 'tea & cake', 'All', signal);
  assert.deepEqual(calls, ['apps', 'builds?q=tea+%26+cake&limit=25', 'runs?context=tea+%26+cake&limit=25']);
  assert.deepEqual(result.failed, []);
  assert.deepEqual(result.rows.map(row => row.key), ['app:2', 'build:4', 'run:' + id]);
  assert.equal(result.rows[1].detail, 'iOS · 2.1');
});

test('an unavailable source leaves the other matches visible and a late reply cannot restore stale results', async () => {
  const controller = new AbortController();
  const { rows, failed } = await catalogResults(async path => {
    if (path !== 'apps') throw new Error('Unavailable');
    return [{ id: 9, name: 'Tide', bundle_ids: { android: 'sample.tide' } }];
  }, 'sample', 'Builds', controller.signal);
  assert.deepEqual(rows.map(row => row.name), ['Tide']);
  assert.deepEqual(failed, ['builds']);
  const late = catalogResults(async () => ({ items: [] }), 'main', 'Runs', controller.signal);
  controller.abort();
  await assert.rejects(late, { name: 'AbortError' });
});

test('name match and natural sorting keep distinct devices with the same label', () => {
  const rows = ['Demo', 'Phone 11', 'Phone', 'Phone 2', 'Phone'].map((name, index) =>
    ({ name, key: String(index), detail: 'Phone' } as Result));
  assert.deepEqual(orderResults(rows, 'phone', false, false).map(row => row.key), ['2', '4', '1', '3', '0']);
  assert.deepEqual(orderResults(rows, 'phone', true, true).map(row => row.key), ['2', '4', '3', '1']);
  assert.deepEqual(orderResults(rows, 'phone 2', true, false).map(row => row.name), ['Phone 2']);
});
