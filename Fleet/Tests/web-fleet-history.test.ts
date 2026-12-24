import assert from 'node:assert/strict';
import { test } from 'node:test';
import { eventPath, appendEvent, tokenMatches, revokeReviewed } from '../Web/src/operationsHistory.ts';
import { hubRequest, HubRefusal } from '../Web/src/hubRequest.ts';

test('history, CSV and live requests share filters and never combine a cursor with a start time', () => {
  const query = { event: 'mac.offline', host: 'Desk & Shelf', since: ' 2h ', lines: '100' };
  const path = '/api/operations/events?lines=100&since=2h&event=mac.offline&host=Desk+%26+Shelf';
  assert.equal(eventPath(query), path);
  assert.equal(eventPath(query, 'csv'), path + '&format=csv');
  assert.equal(eventPath({ ...query, after: 'abc:1' }, 'stream'),
    '/api/operations/events/stream?lines=100&after=abc%3A1&event=mac.offline&host=Desk+%26+Shelf');
});

test('an expired history cursor keeps the hub’s instruction to start over', async t => {
  t.mock.method(globalThis, 'fetch', async () => Response.json({ error: 'Read the events again.' }, { status: 410 }));
  await assert.rejects(hubRequest('/api/operations/events?after=old'),
    error => error instanceof HubRefusal && error.status === 410 && error.message === 'Read the events again.');
});

test('a stream that reconnects cannot duplicate entries or exceed its display limit', () => {
  const row = sequence => ({ sequence, at: 1234, event: 'booking.created' });
  const page = [row(1), row(3)];
  assert.equal(appendEvent(page, row(1), 2), page);
  assert.equal(appendEvent(page, row(3), 2), page);
  assert.deepEqual(appendEvent(page, row(7), 2), [row(3), row(7)]);
  assert.throws(() => appendEvent(page, { sequence: 9 }, 2), /unreadable/);
});

const first = { id: 'a', label: 'Build', kind: 'builds', person: '1', person_name: 'Alex', last_used: 100 };
const second = { ...first, id: 'b', label: 'Read', person: '2', last_used: null };
const mac = { ...first, id: 'desk', label: 'Desk', host: 'desk', kind: 'mac' };

test('the workspace list identifies owners by id and keeps unknown usage separate from old use', () => {
  const tokens = [first, second, mac];
  const now = 90 * 86400 + 100;
  assert.deepEqual(tokenMatches(tokens, 'alex', '2', '', now), [second]);
  assert.deepEqual(tokenMatches(tokens, '', '', 'unknown', now), [second]);
  assert.deepEqual(tokenMatches(tokens, 'bui', '', '90', now), [first]);
  assert.deepEqual(tokenMatches(tokens, '', '', '90', now - 1), []);
});

test('revocation pins reviewed ids, leaves Mac tokens out of groups and never replays an uncertain change', async t => {
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(path, '/api/v1/admin/tokens/revoke');
    sent.push(JSON.parse(options.body));
    if (sent.length === 1) return Response.json({ revoked: [first, second] });
    throw Error();
  });
  await assert.rejects(revokeReviewed([]));
  await assert.rejects(revokeReviewed([first, mac]), /individually/);
  assert.deepEqual(await revokeReviewed([first, second]), ['a', 'b']);
  await assert.rejects(revokeReviewed([mac]), /Check before trying again/);
  assert.deepEqual(sent, [{ tokens: ['a', 'b'], yes: true }, { tokens: ['desk'] }]);
});
