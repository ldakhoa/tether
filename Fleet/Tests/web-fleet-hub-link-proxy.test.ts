// The hub is usually run behind a reverse proxy (docs/fleet-operations.md). When the hub itself
// stops, the proxy still answers, with 502, 503 or 504 and a page of its own: that is the hub not
// answering, and must not count as it answering again.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { hubReachable, installHubLink, type HubScope } from '../Web/src/hubLink.ts';

function proxiedPage(hub: { up: boolean }) {
  hubReachable.set(true);
  const timers: { run: () => void }[] = [];
  const scope = {
    location: { origin: 'https://fleet.example.com' },
    fetch: (async () => hub.up
      ? new Response('{}', { headers: { 'content-type': 'application/json' } })
      : new Response('<html>502 Bad Gateway</html>', { status: 502, headers: { 'content-type': 'text/html' } })) as typeof fetch,
    setTimeout: (run: () => void) => { const timer = { run }; timers.push(timer); return timer; },
    clearTimeout: () => {},
  };
  return { scope: scope as unknown as HubScope, timers };
}

test('a proxy answering 502 for a stopped hub shows the outage banner', async t => {
  const hub = { up: false };
  const { scope } = proxiedPage(hub);
  t.after(installHubLink(scope));
  await scope.fetch('/api/fleet').catch(() => {});
  assert.equal(hubReachable.getSnapshot(), false, 'the hub did not answer; its proxy did');
});

test('a health check that the proxy answers with 502 does not clear the banner', async t => {
  hubReachable.set(true);
  let proxy = false;
  const timers: (() => void)[] = [];
  const scope = {
    location: { origin: 'https://fleet.example.com' },
    fetch: (async () => {
      if (!proxy) throw new TypeError('Failed to fetch');
      return new Response('<html>502 Bad Gateway</html>', { status: 502, headers: { 'content-type': 'text/html' } });
    }) as typeof fetch,
    setTimeout: (run: () => void) => { timers.push(run); return run; },
    clearTimeout: () => {},
  };
  t.after(installHubLink(scope as unknown as HubScope));
  // The proxy restarts: no answer at all, so the banner shows.
  await scope.fetch('/api/fleet').catch(() => {});
  assert.equal(hubReachable.getSnapshot(), false);
  // The proxy is back, the hub is not: the next check gets the proxy's 502.
  proxy = true;
  timers.shift()?.();
  await new Promise(resolve => setImmediate(resolve));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(hubReachable.getSnapshot(), false, '/healthz answered 502 by the proxy is not the hub');
});
