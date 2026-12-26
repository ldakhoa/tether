import assert from 'node:assert/strict';
import { test } from 'node:test';
import { agentStatus, guideLink, issueReason, issueTitle, parseTags, pauseAgents, saveTags } from '../Web/src/macOperations.ts';

test('a paused Mac reports ongoing jobs and only says drained when it has no occupied slots', () => {
  const host = { connected: true, agent_draining: true, agent_slots: 2 };
  assert.equal(agentStatus(host), 'Paused · 2 agent slots in use');
  assert.equal(agentStatus({ ...host, agent_slots: 0 }), 'Drained · 0 agent slots in use');
  assert.equal(agentStatus({ ...host, connected: false, agent_slots: null }), 'Paused · Mac offline');
  assert.equal(agentStatus({ ...host, agent_draining: false, agent_slots: 1 }), 'Accepting agents · 1 agent slot in use');
});

test('agent access changes address only the selected Mac and never retry a lost response', async t => {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    calls.push([path, options.method]);
    if (path.endsWith('drain')) return Response.json({ ok: true, draining: true });
    throw Error();
  });
  assert.equal((await pauseAgents('desk #2', true)).draining, true);
  await assert.rejects(pauseAgents('desk #2', false), /Check before trying again/);
  assert.throws(() => pauseAgents('..', true));
  assert.deepEqual(calls, [['/api/hosts/desk%20%232/drain', 'POST'], ['/api/hosts/desk%20%232/resume', 'POST']]);
});

test('attention shows units and links only to recognized guide paths', () => {
  assert.equal(issueTitle({ kind: 'disk.low', count: 4 }), 'Low disk space · 4 GiB free');
  assert.equal(issueTitle({ kind: 'certificate.due', count: 0 }), 'Certificate expired');
  assert.equal(issueTitle({ kind: 'future.code' }), 'future.code');
  assert.match(guideLink({ kind: 'guide', anchor: 'fleet-macs.md#adding-macs' }), /docs\/fleet-macs.md#adding-macs$/);
  for (const anchor of ['https://example.com', '../fleet-macs.md#test', 'fleet-macs.md#test?secret']) {
    assert.equal(guideLink({ kind: 'guide', anchor }), undefined);
  }
  assert.equal(guideLink({ kind: 'resume' }), undefined);
});

test('attention explains simulator sandbox failures and keeps unfamiliar reasons visible', () => {
  const kind = 'simulator.sandbox-failed';
  assert.equal(issueTitle({ kind }), 'Simulator unavailable after a failed sandbox check');
  assert.match(issueReason({ kind, reason: 'sandbox_library_missing' }), /Reinstall Tether/);
  assert.match(issueReason({ kind, reason: 'sandbox_too_many_ports' }), /1,024 ports/);
  assert.match(issueReason({ kind, reason: 'sandbox_process_outside' }), /outside the sandbox/);
  assert.match(issueReason({ kind, reason: 'sandbox_unusable_folder' }), /simulator has stopped/);
  for (const reason of ['sandbox_no_process', 'sandbox_test_not_run', 'sandbox_test_reached', 'sandbox_test_failed']) {
    assert.match(issueReason({ kind, reason }), /Check for a Tether update/);
  }
  assert.equal(issueReason({ kind, reason: 'sandbox_future' }), 'sandbox_future');
  assert.equal(issueReason({ kind, reason: null }), null);
  assert.equal(issueReason({ kind: 'host.refused', reason: 'sandbox_test_failed' }), 'sandbox_test_failed');
  const anchor = 'fleet-disposable-workers.md#simulators-in-a-sandbox';
  assert.ok(guideLink({ kind: 'guide', anchor })?.endsWith('/docs/' + anchor));
});

test('hub tags can be cleared or replaced with up to sixteen different names', () => {
  assert.deepEqual(parseTags('  ').tags, []);
  assert.deepEqual(parseTags('ci, xcode-27.1, 1_mac').tags, ['ci', 'xcode-27.1', '1_mac']);
  assert.equal(parseTags(Array.from({ length: 16 }, (_, i) => i).join(',')).tags.length, 16);
  for (const invalid of ['A', 'ci,ci', 'ci,', '-start', 'none', 'a'.repeat(33), Array.from({ length: 17 }, (_, i) => i).join(',')]) {
    assert.ok(parseTags(invalid).error, invalid);
  }
});

test('a tag change preserves Mac tags and stops if the device or the previous hub tags changed', async t => {
  const device = { session: 'mac/device', name: 'Phone', hub_tags: ['ci'], mac_tags: ['office'], applies: true };
  const changes = [];
  let current = device;
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(path, '/api/v1/admin/devices/mac%2Fdevice/tags');
    if (options.method === 'PUT') changes.push(JSON.parse(options.body));
    return Response.json(current);
  });
  await saveTags(device, 'nightly');
  await saveTags(device, '');
  for (const difference of [{ name: 'Tablet' }, { applies: false }, { hub_tags: ['new'] }, { session: 'other' }]) {
    current = { ...device, ...difference };
    await assert.rejects(saveTags(device, 'gpu'), /changed/);
  }
  assert.deepEqual(changes, [{ tags: ['nightly'] }, { tags: [] }]);
});
