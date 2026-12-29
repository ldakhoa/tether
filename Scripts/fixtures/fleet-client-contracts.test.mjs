// The CLI and MCP read these same examples in tether-fleet-client's fleet_mcp::devices tests.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { bookingId, CLIENT, fleetClient, FleetError } from '../../Fleet/Client/fleet.ts';
import { HubRefusal } from '../../Fleet/Web/src/hubRequest.ts';
import { nextRead, receiptMessage, reserve } from '../../Fleet/Web/src/newBooking.ts';

const read = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const cases = JSON.parse(read('./fleet-client-contracts.json'));
const pin = { sessionId: 's'.repeat(43), revision: 'r'.repeat(43) };

test('the agent guide gives recovery advice for each operation and refusal', () => {
  const lines = read('../../docs/fleet-agents.md').split('\n');
  assert.deepEqual(new Set(cases.map(row => row.operation)), new Set([
    'Discovery', 'Claim', 'Attach', 'Setup', 'Launch', 'Read', 'Action', 'File transfer', 'Watch', 'Update', 'End',
  ]));
  for (const { operation, code } of cases) {
    const row = lines.find(line => line.startsWith('| ' + operation + ' |'));
    assert(row?.includes('`' + code + '`'), operation + ' needs ' + code);
  }
});

async function hub(t) {
  const requests = [];
  let answer;
  const server = createServer(async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk;
    requests.push({
      method: req.method, path: req.url, body: data ? JSON.parse(data) : undefined,
      client: req.headers['x-tether-client'], auth: req.headers.authorization,
    });
    if (!answer) return res.destroy();
    res.writeHead(answer.status, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify(answer.body));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  t.after(() => server.close());
  return {
    origin: 'http://127.0.0.1:' + server.address().port,
    reply(body, status = 200) { answer = body && { body, status }; },
    sent(method, path, body) {
      const bearer = path.startsWith('/api/v1/');
      assert.deepEqual(requests.splice(0), [{
        method, path, body, client: bearer ? CLIENT : undefined, auth: bearer ? 'Bearer synthetic' : undefined,
      }]);
    },
  };
}

test('Node keeps the pin, refusal details and terminal booking states without a second dispatch', async t => {
  const { origin, reply, sent } = await hub(t);
  const client = fleetClient(origin, 'synthetic');
  const device = { ...pin, name: 'Phone', host: 'Worker', platform: 'iOS', busy: false };
  reply({ items: [device] });
  assert.deepEqual(await client.devices(), [device]);
  sent('GET', '/api/v1/devices');

  const id = bookingId();
  const path = '/api/v1/bookings/' + id;
  reply({ ...pin, status: 'reserved' });
  assert.equal((await client.create(id, pin)).status, 'reserved');
  sent('POST', path, pin);
  for (const { code, receipt, httpStatus, retryable, requiredVersion, retryAfterSeconds, operation } of cases) {
    if (receipt) {
      const result = { ...pin, code, status: receipt };
      reply(result);
      const row = await client.status(id);
      assert.equal(row.status, receipt);
      if (receipt !== 'interrupted') assert.equal(row.code, code);
      assert(receiptMessage(result).toLowerCase().startsWith(receipt));
      assert.equal(nextRead(result), 0);
      sent('GET', path);
    }
    // The signed-in dashboard request below explicitly allows a download.
    if (!httpStatus || code === 'installs_off') continue;
    reply({ code, error: 'Refused.', retryable, requiredVersion, retryAfterSeconds }, httpStatus);
    const list = operation === 'Discovery' || operation === 'Update';
    const body = operation === 'Setup' ? { match: { platform: 'ios', osVersion: '26.0' } } : pin;
    const next = bookingId();
    await assert.rejects(list ? client.devices() : client.create(next, body), {
      name: 'FleetError', status: httpStatus, code, retryable, requiredVersion, retryAfterSeconds,
    });
    if (list) sent('GET', '/api/v1/devices');
    else sent('POST', '/api/v1/bookings/' + next, body);
  }
  for (const answer of [{ ...pin, status: 'reserved', revision: 'x'.repeat(43) }, undefined]) {
    const next = bookingId();
    reply(answer);
    await assert.rejects(client.create(next, pin), error => error instanceof FleetError && !error.retryable);
    sent('POST', '/api/v1/bookings/' + next, pin);
  }
});

test('the dashboard keeps the account route and asks for a check after a lost reply', async t => {
  const { origin, reply, sent } = await hub(t);
  const fetch = globalThis.fetch;
  t.mock.method(globalThis, 'fetch', (path, init) => fetch(new URL(path, origin), init));
  const body = {
    tokenId: 'synthetic', platform: 'ios', device: 'Phone', os: '26.0',
    create: true, allowDownload: true, leaseSeconds: 60, waitSeconds: 0,
  };
  const { code, httpStatus, retryable } = cases.find(row => row.code === 'installs_off');
  const allowed = bookingId(), denied = bookingId(), lost = bookingId();
  reply({ status: 'pending' });
  assert.equal((await reserve(allowed, body)).status, 'pending');
  sent('POST', '/api/account/bookings/' + allowed, body);
  reply({ code, error: 'Downloads disabled.', retryable }, httpStatus);
  await assert.rejects(reserve(denied, body), error =>
    error instanceof HubRefusal && error.status === httpStatus && error.reply.code === code);
  sent('POST', '/api/account/bookings/' + denied, body);
  reply(undefined);
  await assert.rejects(reserve(lost, body), /Check before trying again/);
  sent('POST', '/api/account/bookings/' + lost, body);
});
