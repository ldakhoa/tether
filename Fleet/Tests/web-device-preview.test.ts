import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readPreview, previewAvailable } from '../Web/src/devicePreview.ts';

test('a still asks only for the named device, without opening a session or following redirects', async t => {
  const signal = new AbortController().signal;
  const fetch = t.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/hosts/studio/devices/Two%20%23A%2FB/preview');
    assert.deepEqual(options, { signal, mode: 'same-origin', redirect: 'error', cache: 'no-store' });
    return new Response(new Blob(['test'], { type: 'image/jpeg' }));
  });
  assert.equal((await readPreview('studio', 'Two #A/B', signal)).type, 'image/jpeg');
  await assert.rejects(readPreview('..', 'phone', signal));
  assert.equal(fetch.mock.callCount(), 1);
});

test('a refused, absent or oversized picture stays off the screen', async t => {
  const signal = new AbortController().signal;
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({ error: 'Agents only.' }, { status: 403 }));
  await assert.rejects(readPreview('mac', 'one', signal), { status: 403, message: 'Agents only.' });
  fetch.mock.mockImplementation(async () => new Response('', { status: 409 }));
  await assert.rejects(readPreview('mac', 'one', signal), /No preview/);
  fetch.mock.mockImplementation(async () => new Response(new Blob([new Uint8Array(65537)], { type: 'image/jpeg' })));
  await assert.rejects(readPreview('mac', 'one', signal), /invalid picture/);
});

test('a preview disappears when the selected device leaves or loses preview access', () => {
  const source = { host: 'studio', device: 'One' };
  const entries = [{ preview: source }, { preview: { host: 'desk', device: 'One' } }];
  assert.equal(previewAvailable([{ entries }], source), true);
  entries[0] = {};
  assert.equal(previewAvailable([{ entries }], source), false);
  assert.equal(previewAvailable([], source), false);
});
