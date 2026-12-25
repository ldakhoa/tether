import assert from 'node:assert/strict';
import { test } from 'node:test';
import { canHandOver, handOver, reviewedBooking, canRenew, changeBooking, closeBookingRun, closeRunRecovery, describeHold, releaseGroups, releaseReviewed, runBookings, sessionViews } from '../Web/src/bookingActions.ts';
import { HubRefusal, hubRequest } from '../Web/src/hubRequest.ts';

test('only administrators get all holds and bookings, and viewers have no token actions', () => {
  assert.deepEqual(sessionViews(false, true).map(x => x.value), ['list', 'grid', 'history']);
  assert.deepEqual(sessionViews(false, false).map(x => x.value), ['list', 'grid', 'mine', 'history']);
  assert.deepEqual(sessionViews(true, false).map(x => x.value), ['list', 'grid', 'mine', 'holds', 'bookings', 'history']);
});

const hold = { id: 'first', holder: 'Alex', state: 'held', host: 'desk', host_name: 'Desk',
  device_name: 'Phone', token: 'one', run: 'nightly' };
const waiting = { ...hold, id: 'second', state: 'waiting', host: null, host_name: null, device_name: null };
const other = { ...hold, id: 'third', token: 'two', run: 'morning' };

test('a waiting hold can match its run or token without matching any Mac', () => {
  assert.equal(describeHold(waiting), 'Alex · Any device · Any Mac');
  const groups = releaseGroups([hold, waiting, other, { ...hold, state: 'ending', id: 'old' }], hold);
  assert.deepEqual(groups.map(group => [group.value, group.rows.map(row => row.id)]), [
    ['one', ['first']], ['token', ['first', 'second']], ['run', ['first', 'second']],
    ['host', ['first', 'third']], ['all', ['first', 'second', 'third']],
  ]);
});

test('releasing a group sends only the reviewed IDs, even if another hold starts on the Mac', async t => {
  const rows = [hold, other];
  const group = releaseGroups(rows, hold).find(group => group.value === 'host')!;
  rows.push({ ...hold, id: 'replacement' });
  const fetch = t.mock.method(globalThis, 'fetch', async (path, options) => {
    assert.equal(path, '/api/v1/admin/holds/release');
    assert.equal(options.method, 'POST');
    assert.equal(options.mode, 'same-origin');
    assert.equal(options.redirect, 'error');
    assert.deepEqual(JSON.parse(options.body), { holds: ['first', 'third'], yes: true, reason: 'Maintenance' });
    return Response.json({ id: 'job', items: [], settled: false }, { status: 202 });
  });
  assert.equal((await releaseReviewed(group.rows, ' Maintenance ')).id, 'job');
  assert.throws(() => releaseReviewed([], ''));
  assert.throws(() => releaseReviewed([{ ...hold, state: 'ending' }], ''));
  assert.equal(fetch.mock.callCount(), 1);
});

test('a lost release reply or a stale selection never triggers another release', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async () => { throw Error(); });
  await assert.rejects(releaseReviewed([hold], ''), /Check before trying again/);
  assert.equal(fetch.mock.callCount(), 1);
  fetch.mock.mockImplementation(async () => Response.json({ error: 'Nothing was released.' }, { status: 404 }));
  await assert.rejects(releaseReviewed([hold], ''), /Nothing was released/);
  assert.equal(fetch.mock.callCount(), 2);
});

const mine = { kind: 'booking', requestId: 'night #2', token: { id: 'first' }, status: 'attached',
  leaseSeconds: 300, maxLeaseSeconds: 1200 };

test('renew sends the new total, and cancel names the token even for two identical request IDs', async t => {
  const sent = [];
  t.mock.method(globalThis, 'fetch', async (path, options) => {
    sent.push([path, JSON.parse(options.body)]);
    return Response.json({ status: 'attached' });
  });
  assert.equal(canRenew(mine), true);
  assert.equal(canRenew({ ...mine, status: 'pending' }), false);
  assert.equal(canRenew({ ...mine, leaseSeconds: 1200 }), false);
  for (const total of [0, 300, 300.5, 1201, NaN]) assert.throws(() => changeBooking(mine, 'renew', total));
  assert.throws(() => changeBooking({ ...mine, kind: 'direct' }, 'cancel'));
  await changeBooking(mine, 'renew', 900);
  await changeBooking({ ...mine, token: { id: 'other' } }, 'cancel');
  assert.deepEqual(sent, [
    ['/api/account/bookings/night%20%232/renew', { tokenId: 'first', leaseSeconds: 900 }],
    ['/api/account/bookings/night%20%232/cancel', { tokenId: 'other' }],
  ]);
});

test('a hub refusal, a missing route and an unreadable proxy reply are distinct from an empty list', async t => {
  const fetch = t.mock.method(globalThis, 'fetch', async () => Response.json({ holds: [] }));
  const read = () => hubRequest('/api/v1/admin/holds');
  assert.deepEqual(await read(), { holds: [] });
  fetch.mock.mockImplementation(async () => Response.json({ error: 'Only administrators can do this.' }, { status: 403 }));
  await assert.rejects(read(), error => error instanceof HubRefusal && error.status === 403 && error.message === 'Only administrators can do this.');
  fetch.mock.mockImplementation(async () => new Response('', { status: 404 }));
  await assert.rejects(read(), /does not have this page/);
  fetch.mock.mockImplementation(async () => new Response('<html>Sign in</html>'));
  await assert.rejects(read(), /unreadable/);
});

test('closing a run names both the current booking and its run under one token', async t => {
  const row = { kind: 'booking', requestId: 'item 1', token: { id: 'mine' }, runId: 'same' };
  const second = { ...row, requestId: 'item 2' };
  const other = { ...row, token: { id: 'other' } };
  assert.deepEqual(runBookings([row, other, { ...second, runId: 'else' }, second], row), [row, second]);
  assert.deepEqual(runBookings([row], { ...row, runId: null }), []);
  const fetch = t.mock.method(globalThis, 'fetch', async (url, init) => {
    assert.equal(url, '/api/account/bookings/item%201/close-run');
    assert.deepEqual(JSON.parse(init.body), { tokenId: 'mine', confirmRunId: 'same' });
    return Response.json({ status: 'closed', matched: 2 });
  });
  assert.throws(() => closeBookingRun({ ...row, runId: null }));
  assert.throws(() => closeBookingRun({ ...row, kind: 'direct' }));
  assert.equal((await closeBookingRun(row)).matched, 2);
  fetch.mock.mockImplementation(async () => Response.json({ error: 'No such booking.' }, { status: 404 }));
  await assert.rejects(closeBookingRun(row), /No such booking/);
  assert.equal(fetch.mock.callCount(), 2);
});

test('a partial closure offers a manual retry only for a valid run ID', () => {
  const runId = '1900000000-01234567-0000-4000-8000-000000000123';
  const partial = new HubRefusal(503, { error: 'Cancellation requested.' });
  assert.deepEqual(closeRunRecovery({ ...mine, runId }, partial), {
    message: 'Cancellation requested.', command: 'tether-fleet bookings close-run ' + runId,
  });
  for (const invalid of [null, '..', runId + ' extra', ' ' + runId]) {
    assert.equal(closeRunRecovery({ ...mine, runId: invalid }, partial).command, undefined);
  }
  assert.equal(closeRunRecovery(mine, new HubRefusal(404, {})), undefined);
  assert.equal(closeRunRecovery(mine, Error('Unanswered')), undefined);
});

test('a member hands over and revokes only through My bookings with the selected token ID', async t => {
  const row = { requestId: 'job #1', token: { id: 'mine', name: 'Local' }, status: 'reserved' };
  const calls = [];
  const fetch = t.mock.method(globalThis, 'fetch', async (url, init) => {
    calls.push([url, JSON.parse(init.body)]);
    return Response.json({ status: 'reserved', secret: 'synthetic' });
  });
  assert.equal(canHandOver(row), true);
  await assert.rejects(handOver({ ...row, token: { id: '', name: 'Missing' } }, 'issue'));
  await assert.rejects(handOver(row, 'revoke'));
  assert.equal((await handOver(row, 'issue')).secret, 'synthetic');
  const connected = { ...row, status: 'attached', handover: 'attached' };
  await assert.rejects(handOver(connected, 'issue'));
  assert.equal((await handOver(connected, 'revoke')).secret, undefined);
  assert.deepEqual(calls, [
    ['/api/account/bookings/job%20%231/handover', { tokenId: 'mine' }],
    ['/api/account/bookings/job%20%231/handover/revoke', { tokenId: 'mine' }],
  ]);
  fetch.mock.mockImplementation(async () => Response.json({ error: 'No such booking.' }, { status: 404 }));
  await assert.rejects(handOver(row, 'issue'), /No such booking/);
  assert.equal(fetch.mock.callCount(), 3);
});

test('handovers use the owner token ID and never retry or replace an attached handover', async t => {
  const row = { token: 'owner', booking: 'build #1', status: 'pending' };
  assert.equal(canHandOver({ ...row, token: null }), false);
  assert.equal(canHandOver({ ...row, status: 'attaching' }), false);
  const calls = [];
  const fetch = t.mock.method(globalThis, 'fetch', async (url, init) => {
    calls.push([url, JSON.parse(init.body)]);
    return Response.json({ status: 'pending', secret: 'synthetic' });
  });
  assert.equal((await handOver(row, 'issue')).secret, 'synthetic');
  const connected = { ...row, status: 'attached', handover: 'attached' };
  await assert.rejects(handOver(connected, 'issue'));
  assert.equal((await handOver(connected, 'revoke')).secret, undefined);
  assert.deepEqual(calls, [
    ['/api/operations/bookings/build%20%231/handover', { tokenId: 'owner' }],
    ['/api/operations/bookings/build%20%231/handover/revoke', { tokenId: 'owner' }],
  ]);
  fetch.mock.mockImplementation(async () => Response.json({ error: 'Already attached.' }, { status: 409 }));
  await assert.rejects(handOver(row, 'issue'), /Already attached/);
  assert.equal(fetch.mock.callCount(), 3);
});

test('a handover follows the original booking across queue changes and ignores a reused name', () => {
  const row = { token: 'owner', booking: 'first', created: 71, status: 'pending' };
  const held = { ...row, status: 'attached' };
  const orders = { waiting: { items: [{ ...row, token: 'someone' }, { ...row, created: 74 }] }, held: { items: [held] } };
  assert.equal(reviewedBooking(row, orders), held);
  orders.held.items = [];
  assert.equal(reviewedBooking(row, orders), undefined);
  assert.equal(reviewedBooking(row), undefined);
});

test('a personal handover follows the same request under the same token', () => {
  const row = { kind: 'booking', requestId: 'first', token: { id: 'mine', name: 'Local' }, status: 'pending' };
  const reserved = { ...row, status: 'reserved' };
  const other = { ...row, token: { id: 'other', name: 'CI' } };
  assert.equal(reviewedBooking(row, { items: [other, reserved], direct: [] }), reserved);
  assert.equal(reviewedBooking(row, { items: [other, { ...row, requestId: 'second' }], direct: [] }), undefined);
  assert.equal(reviewedBooking(row, { waiting: { items: [row] }, held: { items: [] } }), undefined);
  assert.equal(reviewedBooking(row), undefined);
});
