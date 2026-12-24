import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fleetCounts, type MemberOverview } from '../Web/src/memberOverview.ts';

const empty: MemberOverview = {
  devices: { total: 0, free: 0, person: 0, agent: 0, reserved: 0, starting: 0, unavailable: 0, offline: 0, unknown: 0 },
  load: { cpu: null, memory: null, level: 'unknown', macs: 0 },
  sessions: { live: 0, mine: 0 }, waiting: { total: 0, mine: [] },
};

test('availability distinguishes busy, offline and unknown devices without disclosing waiting requests', () => {
  const report = fleetCounts({
    devices: { total: 10, free: 2, person: 1, agent: 1, reserved: 1, starting: 1, unavailable: 1, offline: 2, unknown: 1 },
    load: { cpu: 0, memory: 64.3, level: 'busy', macs: 2 },
    sessions: { live: 3, mine: 1 }, waiting: { total: 2, mine: [{ label: 'Private booking' }] },
  });
  assert.equal(report.summary, '2 of 10 devices free');
  assert.equal(report.work, '3 live · 2 waiting');
  assert.deepEqual(report.states.map(row => row.count), [2, 1, 1, 1, 1, 1, 2, 1]);
  assert.equal(report.readings, 'Average CPU 0% · Average memory 64.3% · Busiest Mac busy · 2 Macs reporting');
  assert.doesNotMatch(JSON.stringify(report), /Private booking/);
});

test('absent readings and an empty fleet do not suggest idle Macs or free capacity', () => {
  assert.equal(fleetCounts(empty).summary, 'No devices reported');
  assert.equal(fleetCounts(empty).readings, 'No recent load readings.');
  const report = fleetCounts({ ...empty, load: { ...empty.load, macs: 1, cpu: 23 } });
  assert.match(report.readings, /Average memory Unknown/);
  assert.match(report.readings, /1 Mac reporting/);
});
