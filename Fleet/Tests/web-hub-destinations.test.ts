import assert from 'node:assert/strict';
import { test } from 'node:test';
import { alertChanges, alertsRoute, launchChanges, removeEntry, saveAlert, saveDefaults, testAlert } from '../Web/src/hubDestinations.ts';

const alert = { name: 'team', type: 'webhook' as const, events: ['mac.offline'], private: false, secret: 'set' as const,
  state: 'unused', last_error: null, last_delivered: null };
const draft = { name: 'team', type: 'webhook' as const, events: ['mac.offline'], url: '', secret: '' };
const app = { app: 'com.example.notes', from_hub: ['FROM_HUB'], variables: ['A'], arguments: ['level'] };

test('hidden values remain untouched unless explicitly replaced or cleared', () => {
  const kept = { type: 'webhook', events: ['mac.offline'] };
  assert.deepEqual(alertChanges(alert, draft), kept);
  assert.deepEqual(alertChanges(alert, { ...draft, secret: null }), { ...kept, secret: null });
  assert.throws(() => alertChanges(undefined, draft), /address/);
  assert.throws(() => alertChanges(alert, { ...draft, url: 'http://example.com/send' }), /HTTPS/);
  assert.throws(() => alertChanges(alert, { ...draft, events: [] }), /at least one/);
  assert.throws(() => alertChanges({ ...alert, private: true }, { ...draft, type: 'slack' }), /private/);
  assert.throws(() => alertChanges({ ...alert, secret: 'local_only' }, { ...draft, secret: null }), /hub computer/);
});

test('an alert edit and removal send the original version while a test takes no body', async t => {
  const calls: unknown[] = [];
  t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    calls.push([path, options.method, options.body && JSON.parse(String(options.body))]);
    return Response.json({ delivered: false, message: 'No answer.' });
  });
  await saveAlert('v1', alert, draft);
  assert.equal((await testAlert('team')).delivered, false);
  await removeEntry(alertsRoute, 'team', 'v2');
  assert.deepEqual(calls, [
    ['/api/v1/admin/alerts/team', 'PUT', { version: 'v1', type: 'webhook', events: ['mac.offline'] }],
    ['/api/v1/admin/alerts/team/test', 'POST', undefined],
    ['/api/v1/admin/alerts/team', 'DELETE', { version: 'v2' }],
  ]);
});

test('launch arguments retain their type and variables from the hub can only be removed', async t => {
  const entry = { group: 'variables' as const, key: 'FROM_HUB', type: 'text' as const, value: 'replacement' };
  assert.throws(() => launchChanges(app, [entry]), /only remove/);
  const other = { ...entry, key: 'B' };
  assert.throws(() => launchChanges(app, [other, other]), /only once/);
  assert.throws(() => launchChanges(app, [{ ...other, type: 'number' }]), /text values/);
  let sent;
  t.mock.method(globalThis, 'fetch', async (path: string, options: RequestInit) => {
    sent = [path, options.method, JSON.parse(String(options.body))];
    return Response.json({ apps: [] });
  });
  await saveDefaults('v3', app.app, app, [
    { ...entry, type: 'remove' }, { ...other, value: '' },
    { group: 'arguments', type: 'boolean', key: 'show', value: 'false' },
    { group: 'arguments', type: 'number', key: 'level', value: '0' },
  ]);
  assert.deepEqual(sent, ['/api/v1/admin/launch-defaults/com.example.notes', 'PUT',
    { version: 'v3', arguments: { show: false, level: 0 }, variables: { FROM_HUB: null, B: '' } }]);
});
