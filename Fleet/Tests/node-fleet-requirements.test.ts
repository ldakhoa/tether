import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { bookingId, fleetClient, FleetError } from '../Client/fleet.ts';

test('a combined tag and location check preserves the evidence without claiming', async t => {
  const requested = 'tag=ci,device_location=eu,egress=all_traffic';
  const device = {
    sessionId: 's'.repeat(43), revision: 'r'.repeat(43), name: 'Pixel', host: 'Worker',
    platform: 'Android', busy: false, status: 'incompatible', reason: 'requirements',
    declared: { device_location: 'eu' }, missing: ['egress'], unknown: [],
    requirements: {
      tag: { actual: ['ci'], source: 'connector' },
      device_location: { actual: 'eu', source: 'operator' },
      egress: { actual: 'system_proxy', source: 'connector', supported: false },
    },
  };
  const requests: string[] = [];
  const server = createServer((req, res) => {
    requests.push(req.method + ' ' + req.url);
    res.end(JSON.stringify({ status: device.status, advice: 'Unsupported request.', items: [device] }));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, 'synthetic-device-token');
  const explain = () => client.explain({ require: requested });
  const report = await explain();
  assert.deepEqual(report.items[0].requirements, device.requirements);
  assert.equal(report.items[0].declared?.device_location, 'eu');
  assert.equal(report.items[0].requirements.egress.supported, false);
  Object.assign(device.requirements.device_location, { stale: true });
  assert.equal((await explain()).items[0].requirements.device_location.stale, true);
  Object.assign(device.requirements.device_location, { actual: ['eu'] });
  await assert.rejects(explain(), FleetError);
  assert.deepEqual(requests, Array(3).fill('GET /api/v1/devices/explain?require=' + encodeURIComponent(requested)));
});

test('a pin and a candidate list send the location requirement to the hub at grant', async t => {
  const pin = { sessionId: 's'.repeat(43), revision: 'r'.repeat(43) };
  const received: unknown[] = [];
  const server = createServer(async (req, res) => {
    let text = '';
    for await (const chunk of req) text += chunk.toString();
    received.push(JSON.parse(text));
    res.end(JSON.stringify({ status: 'reserved', ...pin }));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, 'synthetic-device-token');
  const require = 'device_location=us';
  await client.create(bookingId(), { ...pin, require });
  await client.create(bookingId(), { candidates: [pin], require });
  await client.create(bookingId(), { match: { require } });
  await assert.rejects(client.create(bookingId(), { ...pin, require: '' }), TypeError);
  assert.deepEqual(received, [{ ...pin, require }, { candidates: [pin], require }, { match: { require } }]);
});
