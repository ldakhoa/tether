import assert from 'node:assert/strict';
import { test } from 'node:test';
import { componentRequest, removeBaseline } from '../Web/src/fleetSystems.ts';

const selection = { hosts: ['desk'], platform: 'ios' as const, version: '26', tag: 'default', seconds: 1200 };
const row = { name: 'notes', version: 2, digest: 'original', platform: 'ios', kind: 'recipe', workers: 0,
  hosts: [{ host: 'desk', host_name: 'Desk', removes: true }] };

test('only a settled preview for this exact system and all selected Macs permits removal', async t => {
  const sent: object[] = [];
  t.mock.method(globalThis, 'fetch', async (_url: string, options: RequestInit) => {
    sent.push(JSON.parse(String(options.body)));
    return Response.json({ id: 'one', action: 'remove', component: 'ios-26.0', settled: true,
      hosts: [{ id: 'desk', result: 'would_remove' }] });
  });
  const preview = await componentRequest(selection, 'remove');
  assert.throws(() => componentRequest({ ...selection, hosts: ['other'] }, 'remove', preview));
  assert.throws(() => componentRequest({ ...selection, version: '26.1' }, 'remove', preview));
  assert.throws(() => componentRequest(selection, 'remove', { ...preview, settled: false }));
  assert.throws(() => componentRequest(selection, 'remove', { ...preview, hosts: [{ ...preview.hosts[0], result: 'refused' }] }));
  await componentRequest(selection, 'remove', preview);
  const target = { hosts: ['desk'], platform: 'ios', version: '26', action: 'remove' };
  assert.deepEqual(sent, [{ ...target, dry_run: true }, target]);
});

test('list and install keep names explicit, with image tag and timeout only for installation', async t => {
  const sent: object[] = [];
  t.mock.method(globalThis, 'fetch', async (_url: string, options: RequestInit) => {
    sent.push(JSON.parse(String(options.body)));
    return Response.json({ id: 'one' });
  });
  const target = { ...selection, platform: 'android' as const, version: '35' };
  assert.throws(() => componentRequest({ ...target, seconds: 30 }, 'install'));
  assert.throws(() => componentRequest({ ...target, hosts: [] }, 'list'));
  await componentRequest(target, 'list');
  await componentRequest(target, 'install');
  assert.deepEqual(sent, [{ hosts: ['desk'], platform: 'android', action: 'list' }, { ...target, action: 'install' }]);
});

test('a changed saved version or a host that opted out stops removal before apply', async t => {
  const sent: unknown[] = [];
  t.mock.method(globalThis, 'fetch', async (url: string, options: RequestInit) => {
    sent.push([url, options.body && JSON.parse(String(options.body))]);
    return Response.json({ items: [{ ...row, digest: 'new' }] });
  });
  await assert.rejects(removeBaseline(row, 'other', true), /does not allow/);
  await removeBaseline(row, 'desk', false);
  await assert.rejects(removeBaseline(row, 'desk', true), /changed/);
  assert.deepEqual(sent, [
    ['/api/v1/admin/hosts/desk/baselines/remove', { baseline: 'notes@2' }],
    ['/api/v1/admin/baselines', undefined],
  ]);
});
