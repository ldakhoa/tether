import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chartRows, displayTime, groups, metrics, usagePath, usageView } from '../Web/src/bookingUsage.ts';

const few = { samples: 4, p50: null, p90: null };
const total = { name: null, key: null, bookings: 2, device_ms: 200, refusals: 1, queue_ms: few, connect_ms: few };

test('usage charts keep zero distinct from too few samples, without reordering the source', () => {
  const data = [total, { ...total, key: 'desk', bookings: 8, queue_ms: { samples: 5, p50: 0, p90: 2750 } }];
  assert.deepEqual(chartRows(data, 'bookings', 'p50').map(row => row.percent), [100, 25]);
  assert.deepEqual(chartRows(data, 'queue_ms', 'p50').map(row => row.text), ['0 ms', 'Too few samples']);
  assert.equal(chartRows(data, 'queue_ms', 'p90')[0].text, '2.8 s');
  assert.equal(data[0].key, null);
  assert.equal(displayTime(7200000), '2.0 h');
  assert.deepEqual(chartRows([], 'refusals', 'p50'), []);
});

test('usage exports and charts share the grouping and time period', () => {
  const chart = usagePath('30d', 'member');
  assert.equal(chart, '/api/operations/usage?since=30d&by=member');
  assert.equal(usagePath('30d', 'member', true), chart + '&format=csv');
  for (const by of ['pool', 'platform', 'outcome'] as const) {
    assert.ok(groups[by]);
    assert.equal(usagePath('7d', by, true), '/api/operations/usage?since=7d&by=' + by + '&format=csv');
  }
});

test('a missing reply or frame never becomes an instant one in the usage chart', () => {
  const absent = { samples: 0, p50: null, p90: null };
  const finished = {
    ...total, key: 'ended', bookings: 5, expired: 0, missing_frames: 0,
    attach_ms: { samples: 5, p50: 20, p90: 20 }, ready_ms: { samples: 5, p50: 30, p90: 30 },
    first_reply_ms: { samples: 5, p50: 100, p90: 200 }, boot_reply_ms: few,
    request_reply_ms: { samples: 5, p50: 1500, p90: 2500 },
    first_frame_ms: { samples: 5, p50: 300, p90: 500 },
  };
  const expired = { ...finished, key: 'expired', bookings: 1, expired: 1, missing_frames: 1,
    first_reply_ms: absent, first_frame_ms: absent, request_reply_ms: absent };
  const data = [expired, finished];
  for (const field of ['attach_ms', 'ready_ms', 'first_reply_ms', 'boot_reply_ms', 'request_reply_ms',
    'first_frame_ms', 'expired', 'missing_frames'] as const) assert.ok(metrics[field]);
  assert.deepEqual(chartRows(data, 'request_reply_ms', 'p90').map(r => [r.text, r.samples]),
    [['2.5 s', 5], ['Too few samples', 0]]);
  assert.deepEqual(chartRows(data, 'first_frame_ms', 'p50').map(r => r.value), [300, null]);
  assert.deepEqual(chartRows(data, 'missing_frames', 'p50').map(r => r.text), ['1', '0']);
  assert.equal(chartRows(data, 'expired', 'p50')[0].text, '1');
  // An earlier hub has no measurement for this stage at all.
  assert.equal(chartRows([total], 'request_reply_ms', 'p90')[0].text, 'Unavailable');
});

test('a period with only refusals offers the token chart even when the current group has no rows', () => {
  const refused = { ...total, bookings: 0, device_ms: 0 };
  assert.equal(usageView(refused, 'bookings'), 'refusals');
  assert.equal(usageView(refused, 'queue_ms'), 'refusals');
  assert.equal(usageView(refused, 'refusals'), 'chart');
  assert.equal(usageView({ ...refused, refusals: 0 }, 'bookings'), 'empty');
  assert.equal(usageView(total, 'bookings'), 'chart');
});

test('requests without a reservation still show their outcomes and no timing samples', () => {
  const decline = { ...total, key: 'declined', requests: 1, bookings: 0, device_ms: 0, refusals: 1, expired: 0 };
  const cancelled = { ...decline, key: 'cancelled-before-grant', refusals: 0 };
  const expired = { ...decline, key: 'queue-expired', expired: 1 };
  assert.equal(usageView(cancelled, 'queue_ms'), 'ungranted');
  assert.equal(usageView(expired, 'requests'), 'chart');
  assert.equal(usageView(decline, 'refusals'), 'chart');
  assert.equal(usageView(expired, 'expired'), 'chart');
  const rows = [decline, cancelled, expired];
  assert.deepEqual(chartRows(rows, 'requests', 'p50').map(row => row.value), [1, 1, 1]);
  assert.deepEqual(chartRows(rows, 'refusals', 'p50').map(row => row.value), [1, 1, 0]);
});
