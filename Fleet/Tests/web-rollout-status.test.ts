import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { readRollout, reportLimit } from '../Web/src/rolloutStatus.ts';

const text = readFileSync(new URL('./fixtures/rollout-status.json', import.meta.url), 'utf8');
const report = JSON.parse(text);
const worker = report.machines[0];
const parse = (changes: object) => readRollout(JSON.stringify({ ...report, ...changes }));
const row = (changes: object) => parse({ machines: [{ ...worker, ...changes }] });

test('the CLI report keeps the pilot, target and elapsed health separate from verification', () => {
  assert.deepEqual(readRollout(text), report);
  assert.deepEqual(readRollout(JSON.stringify(report)), report);
  const combined = { ...worker, slot: 2, role: 'hub_and_workers', phase: 'pending',
    healthSeconds: 0, observed: null, migration: 'none', rollback: 'unavailable' };
  const paused = parse({ state: 'paused', machines: [worker, combined] });
  assert.deepEqual(paused?.machines[1], combined);
  assert.equal(paused?.pilot, 1);
  assert.equal(paused?.machines[0].healthSeconds, 300);
  assert.ok(parse({ state: 'disabled', pilot: null, machines: [{ ...combined, slot: 1 }] }));
  const verified = { ...worker, phase: 'verified', healthSeconds: 600 };
  const pair = [verified, { ...verified, slot: 2, healthSeconds: 0 }];
  assert.ok(parse({ state: 'complete', machines: pair }));
  assert.equal(parse({ state: 'complete', pilot: 2, machines: pair }), null);
  assert.equal(parse({ state: 'complete', pilot: null, machines: pair }), null);
  assert.equal(row({ phase: 'verified', healthSeconds: 599 }), null);
  assert.equal(row({ phase: 'verified', healthSeconds: 600, observed: null }), null);
  assert.ok(parse({ state: 'stopped', machines: [{ ...worker, phase: 'quarantined',
    incident: 'health', rollback: 'failed', observed: null }] }));
  const restored = { ...worker, phase: 'restored', incident: 'health', rollback: 'returned',
    migration: 'restored', observed: worker.prior };
  assert.ok(parse({ state: 'stopped', machines: [restored] }));
  for (const invalid of [{ observed: null }, { observed: report.target }, { rollback: 'eligible' }]) {
    assert.equal(parse({ state: 'stopped', machines: [{ ...restored, ...invalid }] }), null);
  }
});

test('verification requires compatible migration, return and downgrade facts', () => {
  const verified = { ...worker, phase: 'verified', healthSeconds: 600 };
  const complete = (changes: object) => parse({ state: 'complete', machines: [{ ...verified, ...changes }] });
  assert.ok(complete({ prior: '1.10.0', downgradeApproved: true }));
  for (const invalid of [
    { incident: 'health' }, { migration: 'failed' }, { rollback: 'failed' },
    { prior: '1.10.0', downgradeApproved: false },
  ]) assert.equal(complete(invalid), null);
});

test('a stopped rollout can have unfinished recovery and independent operator intent', () => {
  const stopped = { ...worker, operatorStopped: true, observed: null, incident: 'health', phase: 'quarantined' };
  const result = parse({ state: 'stopped', recoveryPending: true, machines: [stopped] });
  assert.equal(result?.recoveryPending, true);
  assert.deepEqual(result?.machines[0], stopped);
  assert.ok(parse({ state: 'stopped', machines: [{ ...stopped, incident: 'operator_stop' }] }));
  assert.ok(parse({ state: 'stopped', pilot: null, machines: [{ ...worker, prior: '1.3.0', observed: '1.3.0',
    phase: 'stopped', incident: 'downgrade', migration: 'none', rollback: 'unavailable', healthSeconds: 0 }] }));
  for (const state of ['running', 'paused', 'disabled', 'complete']) {
    assert.equal(parse({ state, recoveryPending: true }), null);
  }
  assert.equal(parse({ recoveryPending: 'false' }), null);
  assert.equal(row({ operatorStopped: 'false' }), null);
  assert.equal(row({ operatorStopped: true }), null);
});

test('files and pasted reports are bounded and errors return no input', () => {
  assert.deepEqual(readRollout(text.padEnd(reportLimit)), report);
  const reordered = Object.fromEntries(Object.entries(report).reverse());
  assert.deepEqual(readRollout(JSON.stringify(reordered, null, '\t')), report);
  assert.equal(readRollout(text.replace('"state":', '"state":"stopped","state":')), null);
  assert.equal(readRollout(text.replace('"slot":', '"slot":9,"slot":')), null);
  for (const bad of ['', 'private sample', text + 'private sample', text.padEnd(reportLimit + 1),
    'null', '[]', '42', '{}', JSON.stringify(report.machines)]) assert.equal(readRollout(bad), null);
  const machines = Array.from({ length: 64 }, (_, i) => ({ ...worker, slot: i + 1 }));
  assert.ok(parse({ machines, pilot: 64 }));
  assert.equal(parse({ machines: [...machines, { ...worker, slot: 65 }] }), null);
  for (const bad of [[], [null], [worker, worker], [{ ...worker, slot: 2 }, worker], [worker, { ...worker, slot: 3 }]]) {
    assert.equal(parse({ machines: bad }), null);
  }
});

test('all fields must be present and only simulation fields and labels are accepted', () => {
  for (const key of Object.keys(report)) assert.equal(parse({ [key]: undefined }), null, key);
  for (const key of Object.keys(worker)) assert.equal(row({ [key]: undefined }), null, key);
  for (const changes of [
    { format: 'tether-rollout-simulation-v2' }, { name: 'private sample' }, { pilot: 0 }, { pilot: 2 },
    { pilot: 0.5 }, { pilot: '1' }, { state: 'toString' }, { state: 'unknown' },
    { state: 'complete' }, { state: 'stopped' }, { machines: {} },
  ]) assert.equal(parse(changes), null);
  for (const changes of [
    { slot: '1' }, { path: 'private sample' }, { role: 'hub' }, { phase: 'complete' }, { healthSeconds: 601 },
    { healthSeconds: -1 }, { healthSeconds: 0.2 }, { healthSeconds: '0' }, { downgradeApproved: 'false' },
    { migration: 'success' }, { rollback: 'constructor' }, { incident: '__proto__' }, { incident: ['service'] },
    { phase: 'verified', observed: null }, { phase: 'verified', observed: worker.prior },
  ]) assert.equal(row(changes), null);
});

test('versions follow the same three decimal components as the update runner', () => {
  assert.ok(parse({ target: '0.999999.0' }));
  for (const bad of [null, 1, '1', '1.0', 'v1.2.3', '1.2.3 ', '01.2.3', '1.02.3', '1.2.03',
    '1.2.3\n', '1.2.3-rc', '1.2.1000000', '1.2.3.4', '1.2.３']) {
    assert.equal(parse({ target: bad }), null);
    assert.equal(row({ prior: bad }), null);
    if (bad !== null) assert.equal(row({ observed: bad }), null);
  }
});
