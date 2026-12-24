import assert from 'node:assert/strict';
import { test } from 'node:test';
import { addHost, removeHost, planUpdate, startUpdate, removeInvite, updateReason } from '../Web/src/hostManagement.ts';

test('enrollment and removal need an exact typed name and refer to one Mac', async t => {
  const calls: unknown[] = [];
  t.mock.method(globalThis, 'fetch', async (url: string, options: RequestInit) => {
    calls.push([url, options.method, options.body && JSON.parse(String(options.body))]);
    return Response.json({ ok: true });
  });
  const mac = { id: 'm#1', name: 'CI Mac' };
  assert.throws(() => addHost('CI Mac', 'ci mac'), /exactly/);
  assert.throws(() => removeHost(mac, 'CI Mac '), /exactly/);
  assert.throws(() => removeInvite('..'));
  await addHost(' CI Mac ', 'CI Mac');
  await removeHost(mac, 'CI Mac');
  await removeInvite('QA team');
  assert.deepEqual(calls, [
    ['/api/v1/admin/hosts', 'POST', { name: 'CI Mac', confirm: 'CI Mac' }],
    ['/api/hosts/m%231/remove', 'POST', { confirm: 'CI Mac' }],
    ['/api/v1/admin/invites/QA%20team', 'DELETE', undefined],
  ]);
});

test('the update uses only reviewed Mac ids and the release in the preview', async t => {
  const selected = ['studio', 'desk'];
  const calls: object[] = [];
  t.mock.method(globalThis, 'fetch', async (_url: string, options: RequestInit) => {
    calls.push(JSON.parse(String(options.body)));
    return Response.json({ version: '1.2.3', dry_run: true, hosts: [
      { id: 'studio', result: 'update' }, { id: 'desk', result: 'current' },
    ] });
  });
  const plan = await planUpdate(selected, '', false);
  selected.push('new');
  assert.equal(calls.length, 1);
  await startUpdate(plan);
  assert.deepEqual(calls, [
    { hosts: ['studio', 'desk'], now: false, dry_run: true },
    { hosts: ['studio', 'desk'], version: '1.2.3', now: false },
  ]);
});

test('offline Macs and refused previews cannot start an update', async t => {
  let calls = 0;
  t.mock.method(globalThis, 'fetch', async () => {
    calls++;
    if (calls === 1) return Response.json({ version: '1.2.3', dry_run: true, hosts: [{ id: 'desk', result: 'skipped' }] });
    return Response.json({ error: 'An update is running.', id: 'running' }, { status: 409 });
  });
  const plan = await planUpdate(['desk'], '1.2.3', true);
  assert.throws(() => startUpdate(plan), /ready/);
  await assert.rejects(planUpdate(['desk'], '1.2.3', true), /An update is running/);
  assert.equal(calls, 2);
});

test('update results keep the hub’s sentence or explain why a machine cannot update', () => {
  const row = { name: 'Desk', id: 'desk', result: 'skipped' };
  assert.equal(updateReason({ ...row, reason: 'busy', message: 'Try tomorrow.' }), 'Try tomorrow.');
  assert.equal(updateReason({ ...row, reason: 'new_reason' }), 'new_reason');
  for (const reason of ['busy', 'no_supervisor', 'no_service', 'too_old', 'hub_here', 'updated_by_its_machine']) {
    assert.match(updateReason({ ...row, reason })!, /\.$/);
  }
});
