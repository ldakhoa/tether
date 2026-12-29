import assert from 'node:assert/strict';
import { test } from 'node:test';
import { attach, OutcomeUnknownError, type Reply } from '../Client/device.ts';
import { bookingId, fleetClient, FleetError } from '../Client/fleet.ts';
import { bundle, demo, pins, runId, token, variable } from '../../Scripts/fixtures/fleet-client-exercises.ts';

test('two named jobs use their own pinned devices and release each once', { timeout: 10000 }, async t => {
  const { origin, trace, jobs } = await demo(t);
  const client = fleetClient(origin, token);
  assert.equal((await client.builds()).items[0].bundle_id, bundle);
  assert.equal((await client.runs()).items[0].id, runId);
  assert.equal((await client.run(runId)).status, 'passed');
  const inventory = await client.devices();
  const labels = ['Notes iOS', 'Notes Android'];
  const ids = labels.map(() => bookingId());
  for (const [i, pin] of pins.entries()) {
    assert.equal(inventory[i].sessionId, pin.sessionId);
    const reservation = await client.create(ids[i], { ...pin, label: labels[i] });
    assert.equal(reservation.status, 'reserved');
    assert.equal(jobs.get(ids[i])?.label, labels[i]);
  }
  const [ios, android] = await Promise.all(pins.map((pin, i) => attach(origin, token, ids[i], pin)));
  const launch = { bundle_id: bundle, environment: { QA_MODE: variable }, terminate_running: true };
  const actions: [string, Record<string, unknown>][] = [
    ['boot_device', {}], ['install_app', { buildId: 7 }], ['launch_app', launch],
    ['query_ui_tree', {}], ['tap', { ref: '@e1' }],
    ['swipe', { from_x: 100, from_y: 240, to_x: 100, to_y: 40 }],
    ['type_text', { text: 'draft' }], ['screenshot', { format: 'png' }], ['terminate_app', { bundle_id: bundle }],
  ];
  for (const [name, args] of actions) {
    const result: Reply = await ios.call(name, args);
    assert.equal(result.status, name === 'screenshot' ? 'image' : 'done');
    if (name === 'query_ui_tree') assert(result.status === 'done' && result.text.includes('Save'));
    assert(!JSON.stringify(result).includes(variable));
  }
  const refused = await android.call('launch_app', launch);
  assert(refused.status === 'failed' && refused.message.includes('iOS') && !refused.message.includes(variable));
  await Promise.all([ios.close(), android.close()]);
  await ios.close();
  await android.close();
  const sent = pins.map(pin => trace.filter(r => r.sessionId === pin.sessionId).map(r => r.tool));
  assert.deepEqual(sent, [[...actions.map(([name]) => name), 'disconnect_device'], ['launch_app', 'disconnect_device']]);
  for (const id of ids) assert.equal((await client.cancel(id)).status, 'cancelled');
});

test('an invalid pin, oversized input and a cancelled stalled launch have distinct outcomes', { timeout: 10000 }, async t => {
  const { origin, trace, jobs, stallLaunch } = await demo(t);
  const client = fleetClient(origin, token);
  await assert.rejects(client.create(bookingId(), { ...pins[0], revision: 'x'.repeat(43) }),
    error => error instanceof FleetError && error.status === 409 && !error.message.includes(token));
  assert.equal(jobs.size, 0);
  const id = bookingId();
  await client.create(id, { ...pins[0], label: 'Stalled start' });
  const device = await attach(origin, token, id, pins[0]);
  await assert.rejects(device.call('type_text', { text: 'x'.repeat(65536) }), /64 KiB/);
  assert.equal(trace.length, 0);
  const sent = stallLaunch();
  const controller = new AbortController();
  const waiting = device.call('launch_app', { bundle_id: bundle }, controller.signal);
  await sent;
  controller.abort();
  await assert.rejects(waiting, error => error instanceof OutcomeUnknownError && error.tool === 'launch_app');
  await assert.rejects(device.call('query_ui_tree'), FleetError);
  await device.close();
  assert.equal((await client.cancel(id)).status, 'cancelled');
  assert.deepEqual(trace.map(r => r.tool), ['launch_app']);
});
