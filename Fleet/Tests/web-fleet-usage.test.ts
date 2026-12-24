import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chartRows, displayTime, usagePath, usageView } from '../Web/src/bookingUsage.ts';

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
});

test('a period with only refusals offers the token chart even when the current group has no rows', () => {
  const refused = { ...total, bookings: 0, device_ms: 0 };
  assert.equal(usageView(refused, 'bookings'), 'refusals');
  assert.equal(usageView(refused, 'queue_ms'), 'refusals');
  assert.equal(usageView(refused, 'refusals'), 'chart');
  assert.equal(usageView({ ...refused, refusals: 0 }, 'bookings'), 'empty');
  assert.equal(usageView(total, 'bookings'), 'chart');
});
