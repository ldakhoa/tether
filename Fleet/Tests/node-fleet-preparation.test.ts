import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { bookingId, fleetClient, FleetError } from '../Client/fleet.ts';

test('a pinned booking keeps its approved build and the granted route across retries', async t => {
  const pin = { sessionId: 's'.repeat(43), revision: 'r'.repeat(43) };
  const metro = {
    mechanism: 'reverse', devicePort: 8081, preparation: 'unprepared',
    prerequisites: ['--allow-ports', 'Local Metro'], next: 'Connect and prepare Metro.',
  };
  const device = {
    host: 'Worker', name: 'Pixel', kind: 'emulator', model: 'Test', osVersion: '15',
    platform: 'android', metro,
  };
  const receipt: Record<string, unknown> = { status: 'reserved', ...pin, preloadBuildId: 17, device };
  const sent: unknown[] = [];
  const server = createServer(async (req, res) => {
    if (req.method === 'POST') {
      let text = '';
      for await (const chunk of req) text += chunk.toString();
      sent.push(JSON.parse(text));
    }
    res.end(JSON.stringify(req.url === '/api/v1/devices' ? { items: [{ ...device, ...pin, busy: false }] } : receipt));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, 'synthetic-device-token');
  const id = bookingId();
  const plan = { ...pin, preloadBuildId: 17 };
  assert.deepEqual((await client.devices())[0].metro, metro);
  assert.equal((await client.create(id, plan)).preloadBuildId, 17);
  assert.deepEqual((await client.status(id)).device?.metro, metro);
  await client.create(id, plan);
  assert.deepEqual(sent, [plan, plan]);
  for (const preloadBuildId of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
    await assert.rejects(client.create(id, { ...pin, preloadBuildId }), TypeError);
  }
  await assert.rejects(client.create(id, { match: { platform: 'android' }, preloadBuildId: 17 }), TypeError);
  await assert.rejects(client.create(id, { candidates: [pin], preloadBuildId: 17 }), TypeError);
  assert.equal(sent.length, 2);
  receipt.preloadBuildId = 18;
  await assert.rejects(client.create(id, plan), FleetError);
  delete receipt.preloadBuildId;
  await assert.rejects(client.create(id, plan), FleetError);
  metro.preparation = 'prepared'; // Only a client that checked a local Metro can say this.
  await assert.rejects(client.status(id), FleetError);
  await assert.rejects(client.devices(), FleetError);
});
