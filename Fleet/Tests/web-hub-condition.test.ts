import assert from 'node:assert/strict';
import { test } from 'node:test';
import { admissionSample, alertSummary, certificateWarnings, deliveryStatus, logCommand, storageRows, uptime } from '../Web/src/hubCondition.ts';

test('a sample admission question uses only fictional identities and the chosen counters', () => {
  const example = (job: string, trial: boolean) => JSON.parse(admissionSample(job, trial, '2', '1', '3').text!);
  const nightly = example('nightly', true);
  assert.equal(nightly.version, 1);
  assert.equal(nightly.kind, 'booking');
  assert.equal(nightly.token.label, 'Trial');
  assert.equal(nightly.device, nightly.requirements.sessionId);
  assert.equal(nightly.device, nightly.candidates[0].session);
  assert.equal(nightly.waiting, 2);
  assert.deepEqual(nightly.holding, { token: 1, member: 3 });
  assert.deepEqual(nightly.metadata, { job: 'nightly' });
  assert.deepEqual(example('', false).metadata, {});
  assert.deepEqual(example('release', false).metadata, { job: 'release' });
  assert.equal(example('release', false).token.label, 'CI');
});

test('the admission command always names the file for these choices', () => {
  const sample = admissionSample('nightly', false, '2', '1', '3');
  assert.equal(sample.filename, 'admission-nightly-ci-2-1-3.json');
  for (const other of [
    admissionSample('', false, '2', '1', '3'),
    admissionSample('nightly', true, '2', '1', '3'),
    admissionSample('nightly', false, '0', '1', '3'),
    admissionSample('nightly', false, '2', '0', '3'),
    admissionSample('nightly', false, '2', '1', '4'),
  ]) {
    assert.notEqual(other.filename, sample.filename);
    assert.equal(other.command, 'tether-hub admission test --request ' + other.filename);
  }
});

test('an inconsistent or unrecognized sample produces no file', () => {
  assert.equal(admissionSample('other', false, '0', '0', '0').text, undefined);
  assert.match(admissionSample('', false, '0', '3', '2').error!, /include/);
  for (const bad of ['-1', '0.5', '1e3', '10000', '']) {
    const result = admissionSample('nightly', false, bad, '1', '3');
    assert.equal(result.text, undefined);
    assert.equal(result.filename, undefined);
    assert.equal(result.command, undefined);
  }
});

test('log queries only contain terminal options from the supported choices and line range', () => {
  assert.equal(logCommand('warn', '1h', '100'), 'tether-fleet admin logs --level warn --since 1h --lines 100');
  assert.match(logCommand('info', '10m', '1')!, /--lines 1$/);
  assert.match(logCommand('debug', '7d', '1000')!, /--lines 1000$/);
  for (const n of ['', '0', '-2', '1001', '0.2', '1e2', '100 --json']) assert.equal(logCommand('error', '1h', n), null);
  assert.equal(logCommand('all', '1h', '50'), null);
  assert.equal(logCommand('info', '1h --json', '50'), null);
});

test('hub uptime tolerates clock skew and keeps whole minutes and days distinct', () => {
  assert.equal(uptime(100, 99), 'Unknown');
  assert.equal(uptime(100, 159), 'Less than a minute');
  assert.equal(uptime(100, 100 + 25 * 3600 + 125), '1d 1h 2m');
});

test('an unreadable alert count does not look like an empty queue or an unconfigured hub', () => {
  assert.equal(alertSummary(undefined), 'No summary available. Check the Alerts tab.');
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
    served: { problem: null, expires: 7 } }, 6);
  assert.equal(issues.length, 2);
});

test('a configured certificate behind a proxy can expire while renewals are paused or manual', () => {
  const proxy = { origin: null, https: false, served: null, tunnel: null };
  const certificate = { expires: 100, problem: null, renewal: 'by_hand' };
  assert.deepEqual(certificateWarnings({ ...proxy, certificate }, 99), []);
  assert.deepEqual(certificateWarnings({ ...proxy, certificate }, 100), [
    'The configured certificate has expired.',
    'Renew the certificate manually, then run tether hub access replace on the hub computer.',
  ]);
  const paused = { ...certificate, renewal: 'paused', renew_soon: true };
  assert.match(certificateWarnings({ ...proxy, certificate: paused }, 99).join(' '), /Renewals are paused/);
  const manual = { ...certificate, renew_soon: true };
  assert.match(certificateWarnings({ ...proxy, certificate: manual }, 99).join(' '), /manually/);
});

test('status distinguishes an expired active certificate from a newer configured one', () => {
  const served = { expires: 20, problem: null };
  const access = { origin: null, https: true, served, tunnel: null };
  const certificate = { expires: 30, problem: null, renewal: 'automatic' };
  assert.deepEqual(certificateWarnings({ ...access, certificate }, 21), [
    'The active certificate has expired.',
    'The active certificate has a different expiry from the configured one.',
  ]);
  assert.deepEqual(certificateWarnings({ ...access, certificate: { ...certificate, expires: 20 } }, 21), [
    'The active certificate has expired.',
    'Check renewal on the hub computer now.',
  ]);
});

test('relay configuration and approved review destinations are independent of active registrations', () => {
  assert.deepEqual(deliveryStatus({ email_delivery: false, approved: [] }),
    { mail: 'Mail relay not configured', hooks: 'No approved review destinations' });
  assert.deepEqual(deliveryStatus({ email_delivery: true, approved: ['https://example.org/reviews'] }),
    { mail: 'Mail relay configured', hooks: '1 approved review destination' });
  assert.equal(deliveryStatus({ email_delivery: false, approved: ['a', 'b'] }).hooks, '2 approved review destinations');
});
