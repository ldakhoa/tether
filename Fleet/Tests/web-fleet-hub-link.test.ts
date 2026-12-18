// What the dashboard says on every page when the hub does not answer: plain sentences instead of
// the browser's "Failed to fetch", an honest account of whether a change may have been saved, the
// state the pages share, and its recovery without anyone repeating a request.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { HUB_DOWN_HINT, hubControlHints } from '../Web/src/hubHooks.ts';
import {
  CHECK_TIMEOUT_MS, HubUnreachable, RECOVERY_CHECK_MS, SILENCE_MS, hubReachable, installHubLink, isNoAnswerMessage, noAnswerMessage, onHubRecovered,
  type HubScope,
} from '../Web/src/hubLink.ts';

interface Timer { at: number; run: () => void }

/** A page whose hub answers while `up` is true; time moves only when the test says so. */
function page(up = { value: true }) {
  hubReachable.set(true);
  const requests: string[] = [];
  const timers = new Set<Timer>();
  let now = 0;
  const scope = {
    location: { origin: 'https://fleet.example.com' },
    fetch: (async (input: RequestInfo | URL, init?: RequestInit) => {
      requests.push(`${init?.method ?? 'GET'} ${String(input)}`);
      if (!up.value) throw new TypeError('Failed to fetch');
      return new Response('{}');
    }) as typeof fetch,
    setTimeout: (run: () => void, delay: number) => {
      const timer = { at: now + delay, run };
      timers.add(timer);
      return timer;
    },
    clearTimeout: (timer: Timer) => { timers.delete(timer); },
  };
  const advance = async (ms: number) => {
    now += ms;
    for (const timer of [...timers].filter(entry => entry.at <= now)) {
      timers.delete(timer);
      timer.run();
    }
    await new Promise(resolve => setImmediate(resolve));
  };
  return { scope: scope as unknown as HubScope & typeof scope, requests, timers, advance, up };
}

test('a request the hub does not answer says so in a sentence, and says when a change may have been saved', async t => {
  const { scope, up } = page();
  t.after(installHubLink(scope));
  up.value = false;
  await assert.rejects(scope.fetch('/api/fleet'), (error: unknown) => {
    assert.ok(error instanceof HubUnreachable);
    assert.equal(error.message, 'The hub did not answer.');
    return true;
  });
  for (const method of ['POST', 'PATCH', 'DELETE']) {
    await assert.rejects(scope.fetch('/api/account', { method }), (error: unknown) => {
      assert.ok(error instanceof HubUnreachable);
      assert.match(error.message, /did not answer\. The change may not have been saved\. Check before trying again\.$/);
      assert.doesNotMatch(error.message, /failed to fetch/i);
      return true;
    });
  }
  assert.equal(noAnswerMessage('get'), 'The hub did not answer.');
});

test('the pages share one state: down at the first silence, back at the first answer, without repeating anything', async t => {
  const { scope, requests, timers, advance, up } = page();
  t.after(installHubLink(scope));
  let recovered = 0;
  t.after(onHubRecovered(() => { recovered += 1; }));
  assert.equal(hubReachable.getSnapshot(), true);

  up.value = false;
  await assert.rejects(scope.fetch('/api/account', { method: 'POST', body: '{}' }));
  assert.equal(hubReachable.getSnapshot(), false);
  assert.deepEqual(requests, ['POST /api/account'], 'the failed action is never sent again by itself');

  await advance(RECOVERY_CHECK_MS);
  assert.equal(hubReachable.getSnapshot(), false, 'a check that fails keeps it down');
  assert.deepEqual(requests, ['POST /api/account', 'GET /healthz'], 'only the health check asks again');
  assert.equal(timers.size, 1, 'and it keeps checking');

  up.value = true;
  await advance(RECOVERY_CHECK_MS);
  assert.equal(hubReachable.getSnapshot(), true);
  assert.equal(recovered, 1);
  assert.equal(timers.size, 0, 'the checks stop once the hub answers');
  assert.deepEqual(requests.filter(request => request !== 'GET /healthz'), ['POST /api/account']);

  // An answer of any kind from a page's own request is enough, without waiting for the check.
  up.value = false;
  await assert.rejects(scope.fetch('/api/fleet'));
  up.value = true;
  await scope.fetch('/api/fleet');
  assert.equal(hubReachable.getSnapshot(), true);
  assert.equal(recovered, 2);
  assert.equal(timers.size, 0);
});

/** A `fetch` whose requests wait without an answer, apart from those `answered` picks, until they are cancelled. */
function waiting(requests: string[], answered: (path: string) => boolean): typeof fetch {
  return ((input: RequestInfo | URL, init?: RequestInit) => {
    requests.push(`${init?.method ?? 'GET'} ${String(input)}`);
    if (answered(String(input))) return Promise.resolve(new Response('ok'));
    return new Promise((_, reject) => {
      init?.signal?.addEventListener('abort', () => reject(init.signal!.reason));
    });
  }) as typeof fetch;
}

test('a hub that stays silent, as behind a lost VPN, is down too: reads are given up and a change is left alone', async t => {
  const { scope, requests, timers, advance } = page();
  let silent = true;
  scope.fetch = waiting(requests, () => !silent);
  t.after(installHubLink(scope));
  let recovered = 0;
  t.after(onHubRecovered(() => { recovered += 1; }));
  let read: unknown, change: unknown;
  scope.fetch('/api/fleet').catch(error => { read = error; });
  scope.fetch('/api/account', { method: 'POST' }).catch(error => { change = error; });

  await advance(SILENCE_MS - 1);
  assert.deepEqual(requests, ['GET /api/fleet', 'POST /api/account'], 'a request may take its time');
  await advance(1);
  assert.deepEqual(requests.slice(2), ['GET /healthz'], 'the page asks once for all that wait');
  assert.equal(hubReachable.getSnapshot(), true);
  await advance(CHECK_TIMEOUT_MS);
  assert.equal(hubReachable.getSnapshot(), false);
  assert.ok(read instanceof HubUnreachable);
  assert.equal(change, undefined, 'a change that may have arrived is not cut short');

  await advance(RECOVERY_CHECK_MS);
  await advance(CHECK_TIMEOUT_MS);
  assert.equal(hubReachable.getSnapshot(), false);
  assert.equal(timers.size, 1, 'a silent check is given up and the next one is due');
  silent = false;
  await advance(RECOVERY_CHECK_MS);
  assert.equal(hubReachable.getSnapshot(), true);
  assert.equal(recovered, 1);
  assert.equal(timers.size, 0);
});

test('a slow answer from a hub that is there is waited for, and the page’s own cancelling still works', async t => {
  const { scope, requests, advance } = page();
  scope.fetch = waiting(requests, path => path === '/healthz');
  t.after(installHubLink(scope));
  const stop = new AbortController();
  let ended: unknown;
  scope.fetch('/api/resources', { signal: stop.signal }).catch(error => { ended = error; });
  await advance(SILENCE_MS);
  assert.deepEqual(requests, ['GET /api/resources', 'GET /healthz']);
  assert.equal(hubReachable.getSnapshot(), true);
  assert.equal(ended, undefined);
  stop.abort();
  await advance(0);
  assert.equal((ended as DOMException).name, 'AbortError');
  assert.equal(hubReachable.getSnapshot(), true);
});

test('a cancelled request, an answer with an error and a request to another site are left as they are', async t => {
  const stopped = page();
  const abort = new DOMException('The operation was aborted.', 'AbortError');
  stopped.scope.fetch = (async () => { throw abort; }) as typeof fetch;
  t.after(installHubLink(stopped.scope));
  await assert.rejects(stopped.scope.fetch('/api/fleet'), error => error === abort);
  assert.equal(hubReachable.getSnapshot(), true);

  const refused = page();
  refused.scope.fetch = (async () => new Response('{"error":"No."}', { status: 403 })) as typeof fetch;
  t.after(installHubLink(refused.scope));
  assert.equal((await refused.scope.fetch('/api/account', { method: 'POST' })).status, 403);
  assert.equal(hubReachable.getSnapshot(), true);

  const elsewhere = page();
  elsewhere.scope.fetch = (async () => { throw new TypeError('Failed to fetch'); }) as typeof fetch;
  t.after(installHubLink(elsewhere.scope));
  await assert.rejects(elsewhere.scope.fetch('https://example.com/data.json'), error => !(error instanceof HubUnreachable));
  assert.equal(hubReachable.getSnapshot(), true, 'a failure of another site says nothing about the hub');
});

test('only the hub’s own sentences are cleared when it is back', () => {
  assert.equal(isNoAnswerMessage('The hub did not answer.'), true);
  assert.equal(isNoAnswerMessage(noAnswerMessage('POST')), true);
  assert.equal(isNoAnswerMessage('The hub did not answer. Check your changes before retrying.'), true);
  assert.equal(isNoAnswerMessage(' The hub did not answer. '), true);
  assert.equal(isNoAnswerMessage('Display name is too long.'), false);
  assert.equal(isNoAnswerMessage('Studio Mac did not answer.'), false);
  assert.equal(isNoAnswerMessage(''), false);
  assert.equal(isNoAnswerMessage(null), false);
});

/** A page whose tab can be hidden and shown, as the browser does with `visibilitychange`. */
function tab(scope: HubScope) {
  const listeners = new Set<() => void>();
  const document = {
    hidden: false,
    addEventListener: (_: 'visibilitychange', listener: () => void) => { listeners.add(listener); },
    removeEventListener: (_: 'visibilitychange', listener: () => void) => { listeners.delete(listener); },
  };
  scope.document = document;
  return {
    listeners,
    show: async () => { document.hidden = false; for (const listener of [...listeners]) listener(); await new Promise(resolve => setImmediate(resolve)); },
    hide: () => { document.hidden = true; for (const listener of [...listeners]) listener(); },
  };
}

test('a hidden tab stops asking whether the hub is back, and asks once at once when it is shown', async t => {
  const { scope, requests, timers, advance, up } = page();
  const view = tab(scope);
  const stop = installHubLink(scope);
  let recovered = 0;
  t.after(onHubRecovered(() => { recovered += 1; }));
  up.value = false;
  await assert.rejects(scope.fetch('/api/fleet'));
  assert.equal(hubReachable.getSnapshot(), false);

  view.hide();
  requests.length = 0;
  for (let round = 0; round < 3; round++) await advance(RECOVERY_CHECK_MS);
  assert.deepEqual(requests, [], 'nothing is asked while the tab is hidden');
  assert.equal(timers.size, 0, 'and nothing is waiting to ask');

  up.value = true;
  await view.show();
  assert.deepEqual(requests, ['GET /healthz'], 'shown again, it asks once, without waiting for a timer');
  assert.equal(hubReachable.getSnapshot(), true, 'so the notice is not older than the tab’s absence');
  assert.equal(recovered, 1);
  assert.equal(timers.size, 0);

  stop();
  assert.equal(view.listeners.size, 0, 'undoing the link leaves no listener behind');
});

test('a tab shown again after the hub went away says so at once, and goes on checking while it is visible', async t => {
  const { scope, requests, timers, advance, up } = page();
  const view = tab(scope);
  t.after(installHubLink(scope));
  view.hide();
  up.value = false;
  await view.show();
  assert.deepEqual(requests, ['GET /healthz']);
  assert.equal(hubReachable.getSnapshot(), false, 'a stale “connected” is corrected when the tab is shown');
  assert.equal(timers.size, 1, 'and it checks again on its own while it is visible');
  await advance(RECOVERY_CHECK_MS);
  assert.deepEqual(requests, ['GET /healthz', 'GET /healthz']);
});

test('a button that needs the hub shows one explanation while the hub is down: why it is off, not its own tooltip too', () => {
  const down = hubControlHints(true, false, 'Mark as favorite');
  assert.deepEqual(down, { off: true, title: HUB_DOWN_HINT, tooltip: false });
  assert.deepEqual(hubControlHints(true, true, 'Mark as favorite'), { off: false, title: 'Mark as favorite', tooltip: true });
  assert.deepEqual(hubControlHints(false, false, 'Mark as favorite'), { off: false, title: 'Mark as favorite', tooltip: true }, 'a button that does not need the hub is not off');
  assert.deepEqual(hubControlHints(undefined, false), { off: false, title: undefined, tooltip: true });
});
