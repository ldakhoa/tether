// What the dashboard says on every page when the hub does not answer: plain sentences instead of
// the browser's "Failed to fetch", an honest account of whether a change may have been saved, the
// state the pages share, and its recovery without anyone repeating a request.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  HubUnreachable, RECOVERY_CHECK_MS, hubReachable, installHubLink, isNoAnswerMessage, noAnswerMessage, onHubRecovered,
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
