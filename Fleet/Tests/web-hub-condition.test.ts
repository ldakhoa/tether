import assert from 'node:assert/strict';
import { test } from 'node:test';
import { alertSummary, certificateWarnings, storageRows, uptime } from '../Web/src/hubCondition.ts';

test('hub uptime tolerates clock skew and keeps whole minutes and days distinct', () => {
  assert.equal(uptime(100, 99), 'Unknown');
  assert.equal(uptime(100, 159), 'Less than a minute');
  assert.equal(uptime(100, 100 + 25 * 3600 + 125), '1d 1h 2m');
});

test('an unreadable alert count does not look like an empty queue or an unconfigured hub', () => {
  assert.equal(alertSummary(undefined), 'No alert destinations');
  assert.equal(alertSummary({ destinations: 1, undelivered: null }), '1 destination · Delivery count unavailable');
  assert.equal(alertSummary({ destinations: 2, undelivered: 0 }), '2 destinations · 0 undelivered');
  assert.equal(alertSummary({ destinations: 2, undelivered: 3 }), '2 destinations · 3 undelivered');
});

test('unavailable storage measurements stay separate from empty storage', () => {
  const rows = storageRows({ free_bytes: null, database_bytes: 0, builds_bytes: 12000 });
  assert.equal(rows.find(row => row.label === 'Free disk space')?.amount, 'Unknown');
  assert.equal(rows.find(row => row.label === 'Database')?.amount, '0 B');
  assert.equal(rows.find(row => row.label === 'Builds')?.amount, '12 KB');
});

test('renewal warnings are independent of a proxy and an unreadable record has no assumed dates', () => {
  const base = { origin: null, https: false, certificate: null, served: null, tunnel: null };
  assert.deepEqual(certificateWarnings(base), []);
  assert.deepEqual(certificateWarnings({ ...base, certificate: { problem: 'Record unreadable.' } }), ['Record unreadable.']);
  const issues = certificateWarnings({ ...base, certificate: { problem: null, renew_soon: true, expires: 8 },
    served: { problem: null, expires: 7 } });
  assert.equal(issues.length, 2);
});
