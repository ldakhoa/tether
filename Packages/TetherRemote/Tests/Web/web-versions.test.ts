// What the page says when it and Tether on the Mac share no protocol version, served by Tether
// itself or by a fleet hub, and how it learns which.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { versionsMessage } from '../../Web/src/lib/connection.ts';
import { loadConfig } from '../../Web/src/lib/transport.ts';

test('served by Tether, a reload or a newer Tether is the cure', () => {
  for (const host of [{ min: 9, max: 12 }, { min: 1, max: 1 }]) {
    const message = versionsMessage(7, host, false);
    assert.match(message, /Reload the page/);
    assert.match(message, /update Tether/);
  }
});

test('under a fleet hub, the side that is behind is named, and who can update it', () => {
  const pageBehind = versionsMessage(7, { min: 9, max: 12 }, true);
  assert.match(pageBehind, /newer than the fleet hub’s copy of this page/);
  assert.match(pageBehind, /whoever runs the hub/);
  assert.doesNotMatch(pageBehind, /Reload/);
  const macBehind = versionsMessage(7, { min: 1, max: 1 }, true);
  assert.match(macBehind, /Update Tether on this Mac/);
  assert.doesNotMatch(macBehind, /Reload/);
});

test('the page is the hub’s copy only when config.json says so', async (t) => {
  const answers = [
    { hostId: 'host-a', hostName: 'Studio Mac', versions: { min: 1, max: 7 }, fleetHub: true },
    { hostId: 'host-a', hostName: 'Studio Mac', versions: { min: 1, max: 7 } },
    { hostId: 'host-a', fleetHub: 'yes' },
  ];
  const asked: string[] = [];
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  globalThis.fetch = (async (address: URL | string) => {
    asked.push(String(address));
    return new Response(JSON.stringify(answers.shift()), { headers: { 'content-type': 'application/json' } });
  }) as typeof fetch;
  const hub = await loadConfig('https://fleet.example.com/h/studio-mac/?device=A');
  assert.equal(hub.fleetHub, true);
  assert.deepEqual(hub.versions, { min: 1, max: 7 });
  assert.equal((await loadConfig('http://localhost:52800/')).fleetHub, false);
  assert.equal((await loadConfig('http://localhost:52800/')).fleetHub, false);
  assert.deepEqual(asked, [
    'https://fleet.example.com/h/studio-mac/config.json',
    'http://localhost:52800/config.json',
    'http://localhost:52800/config.json',
  ]);
});
