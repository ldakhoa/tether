import assert from 'node:assert/strict';
import test from 'node:test';
import { openURL, openURLRefusal, openedMessage } from '../../Web/src/lib/openURL.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const reply = (text: string, isError = false): RemoteResult =>
  ({ type: 'tool', requestId: 1, text, isError, truncated: false }) as unknown as RemoteResult;

test('a link needs a booted device', () => {
  assert.equal(openURLRefusal({ state: 'booted' }), null);
  for (const device of [null, undefined, { state: 'shutdown' as const }, { state: 'booting' as const }]) {
    assert.equal(openURLRefusal(device), 'Start a device to open a URL on it.');
  }
});

test('the link is opened as typed, without the space a paste brings', async () => {
  const calls: unknown[] = [];
  const refusal = await openURL(async (deviceId, tool, args) => {
    calls.push([deviceId, tool, args]);
    return reply('Opened example://item?q=a%20b.');
  }, 'A', '  example://item?q=a%20b\n');
  assert.equal(refusal, null);
  assert.deepEqual(calls, [['A', 'open_url', { url: 'example://item?q=a%20b' }]]);
});

test('the page says only that the device took the link', () => {
  assert.equal(openedMessage('Test iPhone'), 'Test iPhone accepted the URL.');
});

test('a refusal is what the device or Tether said', async () => {
  const fromDevice = await openURL(
    async () => reply('Failed opening nope://: Error: Activity not started, unable to resolve Intent', true),
    'A', 'nope://',
  );
  assert.equal(fromDevice, 'Failed opening nope://: Error: Activity not started, unable to resolve Intent');
  const fromTether = await openURL(
    async () => { throw new Error('open_url: "nope" is not a valid URL with a scheme.'); },
    'A', 'nope',
  );
  assert.equal(fromTether, '"nope" is not a valid URL with a scheme.');
});
