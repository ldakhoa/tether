import assert from 'node:assert/strict';
import { test } from 'node:test';
import { buildSelection, hostAction, isQAReview, verifyDownload } from '../../Web/src/lib/fleetIntent.ts';
import type { Device } from '../../Web/src/types.ts';

const tablet: Device = {
  id: 'tablet', name: 'Test iPad', platform: 'ipadOs', kind: 'simulator', state: 'shutdown', canBoot: true,
};

test('a cold build link is readable before the tester opens the exact device', () => {
  for (const idle of [true, false]) {
    const preview = buildSelection(tablet, idle, tablet.id, true);
    assert.equal(preview.reviewDevice, tablet);
    assert.equal(preview.selectedDevice, null);
    assert.equal(preview.unopened, tablet);
  }
  const active = buildSelection(tablet, false, tablet.id, false);
  assert.equal(active.reviewDevice, tablet);
  assert.equal(active.selectedDevice, tablet);
  assert.equal(active.unopened, null);
});

test('a missing or different target cannot receive a linked build, even with a saved selection', () => {
  assert.equal(buildSelection(null, false, tablet.id, true).reviewDevice, null);
  assert.equal(buildSelection(tablet, false, 'another', true).reviewDevice, null);
  assert.equal(buildSelection(tablet, false, null, true).reviewDevice, null);
  assert.equal(buildSelection(tablet, true, tablet.id, false).reviewDevice, null);
  assert.equal(buildSelection(tablet, false, 'another', true).selectedDevice, tablet);
});

test('Start QA needs a named Mac and the same device in the hub review', () => {
  const review = {
    revision: 'test', deviceName: tablet.name, hostName: 'Demo', boot: true, canClean: false, installed: false,
  };
  assert.equal(isQAReview(review, tablet), true);
  for (const value of [null, {}, { hostName: ' ' }, { deviceName: 'Different' }, { revision: '' }, { boot: 0 },
    { canClean: null }, { installed: 'false' }]) {
    assert.equal(isQAReview(value && Object.keys(value).length ? { ...review, ...value } : value, tablet), false);
  }
});

test('Start QA checks the actual file before installation', async () => {
  const digest = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad';
  await verifyDownload(new Blob(['abc']), digest);
  await assert.rejects(verifyDownload(new Blob(['other']), digest));
});

test('only a lagging host report permits a repeat and lost replies stop the intent', async t => {
  Object.defineProperty(globalThis, 'location', { configurable: true, value: { pathname: '/h/demo/' } });
  t.after(() => Reflect.deleteProperty(globalThis, 'location'));
  const fields = { action: 'install', member: 'tester', session: 'held', device: 'phone', build: 1 };
  let calls = 0;
  const signal = new AbortController().signal;
  t.mock.method(globalThis, 'fetch', async (url: string, init: RequestInit) => {
    assert.equal(url, '/api/hosts/demo/qa');
    assert.equal(init.redirect, 'error');
    assert.deepEqual(JSON.parse(String(init.body)), fields);
    calls++;
    if (calls === 1) return new Response(null, { status: 425 });
    if (calls === 2) return Response.json({ clean: false });
    if (calls === 3) return new Response('private', { status: 403 });
    throw new Error('lost reply');
  });
  assert.deepEqual(await hostAction('qa', fields, signal), { clean: false });
  assert.equal(calls, 2);
  await assert.rejects(hostAction('qa', fields, signal), /refused/);
  assert.equal(calls, 3);
  await assert.rejects(hostAction('qa', fields, signal), /lost reply/);
  assert.equal(calls, 4);
  await assert.rejects(hostAction('qa', fields, AbortSignal.abort()));
  assert.equal(calls, 4);
});

test('a late capture reply cannot restore a discarded context', async t => {
  Object.defineProperty(globalThis, 'location', { configurable: true, value: { pathname: '/h/demo/' } });
  t.after(() => Reflect.deleteProperty(globalThis, 'location'));
  const run = new AbortController();
  t.mock.method(globalThis, 'fetch', async () => {
    run.abort();
    return Response.json({ enabled: true, context: 'old' });
  });
  await assert.rejects(hostAction('capture', {}, run.signal), { name: 'AbortError' });
});
