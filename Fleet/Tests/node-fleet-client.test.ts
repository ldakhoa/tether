import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { bookingId, fleetClient, FleetError } from '../Client/fleet.ts';

const token = 'synthetic-device-token';
const pin = { sessionId: 's'.repeat(43), revision: 'r'.repeat(43) };

test('the client binds one token to one origin and accepts only safe device operations', async () => {
  for (const origin of ['http://hub.example.com', 'https://me:pass@example.org', 'https://example.org/more', 'https://example.org/?request']) {
    assert.throws(() => fleetClient(origin, token), { name: 'TypeError' });
  }
  const client = fleetClient('https://example.org', token);
  assert(!JSON.stringify(client).includes(token));
  await assert.rejects(client.status('../another'), TypeError);
  await assert.rejects(client.listBookings('../another'), TypeError);
  await assert.rejects(client.closeRun('../another'), TypeError);
  await assert.rejects(client.create(bookingId(), { ...pin, leaseSeconds: 0 }), TypeError);
  await assert.rejects(client.explain({ revision: pin.revision }), TypeError);
  await assert.rejects(client.explain({ url: 'https://example.org' }), TypeError);
});

test('losing a creation reply does not replay a booking or move a pin', async t => {
  const id = bookingId();
  const path = '/api/v1/bookings/' + id;
  const sample = { samples: 1, last: 0, p50: null, p90: null };
  const none = { ...sample, samples: 0, last: null };
  const summary = { minimumSamples: 5, windowSeconds: 3600, items: [{
    ...pin, attempts: 1, statuses: { attached: 1 }, grants: { ready: 1 }, grantPercent: null,
    firstFrameMs: none, grantedMs: none, totalGrantedMs: null,
    queueMs: sample, attachMs: sample, readyMs: sample, firstReplyMs: none, bootReplyMs: none,
  }] };
  const seen: string[] = [];
  const receipt = { firstFrameMs: null, grantedMs: null, status: 'reserved', grant: null, readyMs: null, firstReplyMs: null, bootReplyMs: null, ...pin, attachBy: 123, maxLeaseSeconds: 90 };
  const runId = bookingId();
  const active = { ...receipt, requestId: id, runId };
  const server = createServer(async (req, res) => {
    assert.equal(req.headers.authorization, 'Bearer ' + token);
    seen.push(req.method + ' ' + req.url);
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    if (req.url?.startsWith('/api/v1/bookings/active?runId=')) return res.end(JSON.stringify({ items: [active] }));
    if (req.url === '/api/v1/bookings/stats') return res.end(JSON.stringify(summary));
    if (req.url === path && req.method === 'POST') {
      assert.deepEqual(JSON.parse(data), { ...pin, leaseSeconds: 30, maxLeaseSeconds: 90 });
      req.socket.destroy();
      return;
    }
    if (req.url === path) return res.end(JSON.stringify(receipt));
    if (req.url === path + '/renew') {
      assert.deepEqual(JSON.parse(data), { leaseSeconds: 60 });
      return res.end(JSON.stringify({ ...receipt, status: 'attached', grant: 'ready', readyMs: 8, firstReplyMs: 29, bootReplyMs: 18, leaseSeconds: 60 }));
    }
    if (req.url === path + '/close-run') {
      assert.equal(req.method, 'POST');
      return res.end(JSON.stringify({ status: 'closed', matched: 2 }));
    }
    if (req.url === path + '/cancel') return res.end(JSON.stringify({ ...receipt, status: 'cancelling' }));
    if (req.url === '/api/v1/devices/explain?require=abi%3Darm64') {
      return res.end(JSON.stringify({ items: [], status: 'unknown', advice: 'Check access.' }));
    }
    if (req.url?.startsWith('/api/v1/devices?model=')) {
      const agentHeld = req.url.endsWith('bad') ? 'unknown' : false;
      const workerImage = req.url.endsWith('invalid') ? 42 : 'com.apple.CoreSimulator.SimRuntime.iOS-27-0';
      return res.end(JSON.stringify({ items: [{ ...pin, name: 'Phone', host: 'Worker', platform: 'iOS', busy: true, agentDraining: true, agentHeld, workerImage }] }));
    }
    if (req.url === '/api/v1/devices?platform=ios') return res.end(JSON.stringify({ items: [{...pin, name:'Phone', host:'Worker', platform:'iOS', busy:false}] }));
    if (req.url === '/api/v1/devices?platform=android') return res.end('{"items":[{}]}');
    res.writeHead(307, { location: '/must-not-follow' });
    res.end(token);
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, token);
  await assert.rejects(client.create(id, { ...pin, leaseSeconds: 30, maxLeaseSeconds: 90 }), FleetError);
  assert.deepEqual(await client.status(id), { ...receipt, requestId: id });
  const attached = await client.renew(id, 60);
  assert.deepEqual([attached.leaseSeconds, attached.grant, attached.readyMs, attached.firstReplyMs, attached.bootReplyMs], [60, 'ready', 8, 29, 18]);
  assert.equal((await client.cancel(id)).status, 'cancelling');
  assert.deepEqual(await client.closeRun(id), { runId: id, status: 'closed', matched: 2 });
  assert.equal((await client.explain({require:'abi=arm64'})).status, 'unknown');
  assert.equal((await client.devices({platform:'ios'}))[0].sessionId, pin.sessionId);
  const [paused] = await client.devices({ model: 'paused' });
  assert(paused.busy && paused.agentDraining && paused.agentHeld === false);
  assert.equal(paused.workerImage, 'com.apple.CoreSimulator.SimRuntime.iOS-27-0');
  await assert.rejects(client.devices({ model: 'invalid' }), FleetError);
  await assert.rejects(client.devices({ model: 'bad' }), FleetError);
  await assert.rejects(client.devices({platform:'android'}), FleetError);
  await assert.rejects(client.devices(), error => error instanceof FleetError && error.status === 307 && !error.message.includes(token));
  assert.deepEqual(await client.bookingStats(), summary);
  assert.deepEqual(await client.listBookings(runId), [active]);
  await assert.rejects(client.listBookings(id), FleetError);
  assert.deepEqual(seen, ['POST ' + path, 'GET ' + path, 'POST ' + path + '/renew', 'POST ' + path + '/cancel', 'POST ' + path + '/close-run',
    'GET /api/v1/devices/explain?require=abi%3Darm64', 'GET /api/v1/devices?platform=ios',
    'GET /api/v1/devices?model=paused', 'GET /api/v1/devices?model=invalid', 'GET /api/v1/devices?model=bad', 'GET /api/v1/devices?platform=android', 'GET /api/v1/devices', 'GET /api/v1/bookings/stats',
    'GET /api/v1/bookings/active?runId=' + runId, 'GET /api/v1/bookings/active?runId=' + id]);
});

test('the client names its version and passes on codes, blockers and counts', async t => {
  const refused = { error: 'The queue is full.', code: 'queue_full', retryable: true, retryAfterSeconds: 5 };
  const blockers = [{ code: 'device_busy', message: 'Someone holds the device.', retryable: true }];
  const item = { ...pin, name: 'Phone', host: 'Worker', platform: 'iOS', busy: true, status: 'busy', reason: 'device_busy',
    missing: [], unknown: [], requirements: {}, blockers };
  const slots = { token: { held: 0, waiting: 0, left: null }, account: { held: 0, waiting: 0, limit: null, left: null, waitingPerMac: 5 } };
  const counts = { hosts: { online: 1, paused: 0, offline: 0 }, devices: { total: 1, free: 0, busy: 1, unknown: 0 }, slots };
  const own = { kind: 'device', scope: 'devices', label: 'CI', expiresAt: null, pools: null, limits: {}, hub: { version: '1.2.0', features: ['codes'] } };
  const answers: Record<string, [number, object | string]> = {
    '/api/v1/token': [200, own],
    '/api/v1/status': [200, counts],
    '/api/v1/devices/explain': [200, { status: 'busy', advice: 'Wait.', items: [item], slots, hosts: [], available: [], missingRuntime: null }],
    '/api/v1/devices?model=full': [409, refused],
    '/api/v1/devices?model=away': [503, { error: 'The Mac is away.', code: 'host_offline', retryable: true }],
    '/api/v1/devices?model=old': [426, { error: 'Update the client.', code: 'client_too_old', retryable: false, requiredVersion: '9.0.0' }],
    '/api/v1/devices?model=proxy': [503, { error: 'A sentence of a proxy.' }],
    '/api/v1/devices?model=before': [409, { error: 'An older hub.' }],
  };
  const versions = new Set<unknown>();
  const server = createServer((req, res) => {
    versions.add(req.headers['x-tether-client']);
    const [status, body] = answers[req.url ?? ''];
    res.writeHead(status);
    res.end(JSON.stringify(body));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, token);
  assert.deepEqual(await client.tokenStatus(), own);
  assert.deepEqual(await client.fleetStatus(), counts);
  const report = await client.explain();
  assert.deepEqual([report.items[0].blockers, report.slots, report.missingRuntime], [blockers, slots, null]);
  const failure = (model: string) => client.devices({ model }).then(() => assert.fail(), (error: FleetError) =>
    [error.status, error.code, error.retryable, error.retryAfterSeconds, error.requiredVersion, error.sentence]);
  assert.deepEqual(await failure('full'), [409, 'queue_full', true, 5, undefined, 'The queue is full.']);
  assert.deepEqual(await failure('away'), [503, 'host_offline', true, undefined, undefined, 'The Mac is away.']);
  assert.deepEqual(await failure('old'), [426, 'client_too_old', false, undefined, '9.0.0', 'Update the client.']);
  assert.deepEqual(await failure('proxy'), [503, undefined, false, undefined, undefined, undefined]);
  assert.deepEqual(await failure('before'), [409, undefined, false, undefined, undefined, 'An older hub.']);
  // The version the client sends is the version of this source tree.
  const manifest = readFileSync(new URL('../../Core/Cargo.toml', import.meta.url), 'utf8');
  const version = /\[workspace\.package\]\s+version = "([^"]+)"/.exec(manifest)?.[1];
  assert.deepEqual([...versions], ['fleet-node/' + version]);
});

test('a queue observer follows only the original booking and stops at the first nonpending receipt', async t => {
  const id = bookingId();
  const statuses = [
    { ...pin, status: 'pending', queuePosition: 2 },
    { ...pin, status: 'reserved', attachBy: 123 },
    { ...pin, status: 'reserved', revision: 'v'.repeat(43) },
    { ...pin, status: 'busy' },
    { status: 'interrupted' },
    { ...pin, status: 'pending', queuePosition: 1 },
  ];
  let read = 0;
  const server = createServer((req, res) => {
    assert.equal(req.method, 'GET');
    if (req.url === '/api/v1/bookings/' + id + '?wait=5') {
      res.end(JSON.stringify(statuses[0]));
      return;
    }
    assert.equal(req.url, '/api/v1/bookings/' + id);
    res.end(JSON.stringify(statuses[read++]));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, token);
  for (const invalid of [0, 1.2, 6, NaN]) await assert.rejects(client.waitForBooking(id, invalid));
  await assert.rejects(client.waitForBooking(id + '?wait=2', 5));
  assert.equal((await client.waitForBooking(id, 5)).queuePosition, 2);
  const mutable = { ...pin };
  const observed = [];
  for await (const receipt of client.reservationUpdates(id, mutable)) {
    observed.push(receipt);
    mutable.revision = 'v'.repeat(43);
  }
  assert.deepEqual(observed, statuses.slice(0, 2).map(row => ({ ...row, requestId: id })));
  await assert.rejects(client.reservationUpdates(id, pin).next(), FleetError);
  for (const status of ['busy', 'interrupted']) {
    const reader = client.reservationUpdates(id, pin);
    assert.equal((await reader.next()).value?.status, status);
    assert.equal((await reader.next()).done, true);
  }
  const controller = new AbortController();
  const updates = client.reservationUpdates(id, pin, controller.signal);
  assert.equal((await updates.next()).value?.queuePosition, 1);
  controller.abort();
  await assert.rejects(updates.next(), FleetError);
  assert.equal(read, statuses.length);
});

test('service headers go to the hub only, and a sign-in page is reported without being followed', async t => {
  const secret = 'synthetic-service-secret';
  for (const headers of [{ Authorization: 'x' }, { Cookie: 'x' }, { 'X-Forwarded-For': '192.0.2.4' }, { 'Sec-Fetch-Site': 'x' },
    { 'Tether-Queue-Idle': '1' }, { 'Content-Type': 'x' }, { 'X-Ok': 'line\r\nInjected: 1' }, { 'Bad Name': 'x' },
    Object.fromEntries(Array.from({ length: 9 }, (_, n) => ['X-Header-' + n, 'v']))]) {
    assert.throws(() => fleetClient('https://example.org', token, { headers }), { name: 'TypeError' });
  }
  const seen: (string | undefined)[] = [];
  const server = createServer((req, res) => {
    seen.push(req.headers['x-access-client-secret'] as string | undefined);
    if (req.url === '/api/v1/devices?platform=ios') {
      res.writeHead(302, { location: 'https://sso.example.com/login' });
      return res.end();
    }
    res.writeHead(200, { 'content-type': 'text/html' });
    res.end('<p>sign in</p>');
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const origin = 'http://127.0.0.1:' + address.port;
  const client = fleetClient(origin, token, { headers: { 'X-Access-Client-Secret': secret } });
  assert(!JSON.stringify(client).includes(secret));
  const signIn = (error: unknown) => error instanceof FleetError && error.message.includes('sign-in')
    && error.message.includes('headers option') && !error.message.includes(secret);
  await assert.rejects(client.devices({ platform: 'ios' }), signIn);
  await assert.rejects(client.devices(), signIn);
  await assert.rejects(fleetClient(origin, token).devices(), signIn);
  assert.deepEqual(seen, [secret, secret, undefined]);
});

test('a sign-in on the hub\'s own host is reported, and a proxy\'s error page keeps its status', async t => {
  const answers: [number, Record<string, string>, string][] = [
    [302, { location: '/oauth2/sign_in?rd=%2F' }, ''],
    [302, { location: 'http://127.0.0.1:PORT/oauth2/sign_in' }, ''],
    [502, { 'content-type': 'text/html' }, '<html><head><title>502 Bad Gateway</title></head><body><center><h1>502 Bad Gateway</h1></center></body></html>'],
    [413, { 'content-type': 'text/html' }, '<html><head><title>413 Request Entity Too Large</title></head><body><center><h1>413 Request Entity Too Large</h1></center></body></html>'],
    [404, { 'content-type': 'text/html' }, '<h1>Not Found</h1>'],
    [307, { location: 'http://127.0.0.1:1/elsewhere' }, ''],
  ];
  let next = 0;
  const server = createServer((_req, res) => {
    const [status, headers, body] = answers[next++];
    const port = String((server.address() as { port: number }).port);
    res.writeHead(status, Object.fromEntries(Object.entries(headers)
      .map(([name, value]) => [name, value.replace('PORT', port)])));
    res.end(body);
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, token);
  for (let sameOrigin = 0; sameOrigin < 2; sameOrigin++) {
    await assert.rejects(client.devices(), (error: unknown) => error instanceof FleetError
      && error.status === 302 && error.message.includes('sign-in'));
  }
  for (const status of [502, 413, 404, 307]) {
    await assert.rejects(client.devices(), (error: unknown) => error instanceof FleetError
      && error.status === status && error.message === 'Fleet returned HTTP ' + status);
  }
});

test('a port that is its scheme\'s default is the hub\'s own port, however the redirect writes it', async t => {
  const real = globalThis.fetch;
  t.after(() => { globalThis.fetch = real; });
  const client = fleetClient('https://fleet.example.com', token);
  const cases: [string, boolean][] = [
    ['https://fleet.example.com:443/oauth2/sign_in', true],
    ['//fleet.example.com:443/oauth2/sign_in', true],
    ['https://fleet.example.com:80/oauth2/sign_in', false],
    ['http://fleet.example.com/oauth2/sign_in', false],
    ['https://fleet.example.com:8443/oauth2/sign_in', false],
  ];
  for (const [location, signIn] of cases) {
    globalThis.fetch = async () => new Response(null, { status: 302, headers: { location } });
    await assert.rejects(client.devices(), (error: unknown) => error instanceof FleetError
      && error.status === 302 && error.message.includes('sign-in') === signIn, location);
  }
});

test('a booking may leave its length to the hub, ask for up to twelve hours, and shows the hub\'s sentence when refused', async t => {
  const id = bookingId();
  const bodies: Record<string, unknown>[] = [];
  const server = createServer(async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    const body = JSON.parse(data);
    bodies.push(body);
    if (body.leaseSeconds === 43000) {
      res.statusCode = 400;
      return res.end(JSON.stringify({ error: 'This hub books a device for 1h at most. Ask for a shorter lease.' }));
    }
    if (body.maxLeaseSeconds === 42000) {
      res.statusCode = 400;
      return res.end(JSON.stringify({ error: '/Users/someone/hub is not a path to show' }));
    }
    res.end(JSON.stringify({ status: 'reserved', ...pin, attachBy: 1, maxLeaseSeconds: 3600 }));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, token);
  // Without a length, none is sent: the hub's default applies.
  await client.create(id, { ...pin });
  assert.deepEqual(bodies[0], pin);
  await client.create(id, { ...pin, leaseSeconds: 43200, maxLeaseSeconds: 43200 });
  assert.equal(bodies[1].leaseSeconds, 43200);
  await assert.rejects(client.create(id, { ...pin, leaseSeconds: 43201 }), TypeError);
  await assert.rejects(client.create(id, { ...pin, maxLeaseSeconds: 43201 }), TypeError);
  // The real ceiling is the hub's, and the person gets its sentence, never the token.
  await assert.rejects(client.create(id, { ...pin, leaseSeconds: 43000 }), (error: unknown) =>
    error instanceof FleetError && error.status === 400
    && error.sentence === 'This hub books a device for 1h at most. Ask for a shorter lease.'
    && error.message.includes('Ask for a shorter lease.') && !error.message.includes(token));
  await assert.rejects(client.create(id, { ...pin, maxLeaseSeconds: 42000 }), (error: unknown) =>
    error instanceof FleetError && error.status === 400 && error.sentence === undefined
    && error.message === 'Fleet returned HTTP 400');
});

test('a booking carries metadata, and a decision of the hub keeps its code and its operator\'s sentence', async t => {
  const id = bookingId();
  const bodies: Record<string, unknown>[] = [];
  const answers: [number, object][] = [
    [200, { status: 'reserved', ...pin, attachBy: 1, metadata: 'ignored' }],
    [403, { error: 'Ask in #devices/ios <first>.', code: 'admission_refused', retryable: false }],
    [429, { error: 'This token may hold and wait for one device at once.', code: 'holder_limit', retryable: true, held: [] }],
    [503, { error: 'This hub could not decide on the request.', code: 'admission_unavailable', retryable: true }],
    [503, { error: 'An unknown page', code: 'other' }],
  ];
  const server = createServer(async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    const [status, body] = answers[bodies.length];
    bodies.push(JSON.parse(data));
    res.statusCode = status;
    res.end(JSON.stringify(body));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  const client = fleetClient('http://127.0.0.1:' + address.port, token);
  const metadata = { branch: 'release/1.2', 'ci.job': '🎈'.repeat(256) };
  assert.equal((await client.create(id, { ...pin, metadata })).metadata, 'ignored');
  assert.deepEqual(bodies[0], { ...pin, metadata });
  const refused = async () => client.create(id, { ...pin }).then(() => assert.fail('refused'), (error: unknown) => {
    assert(error instanceof FleetError);
    return [error.status, error.code, error.retryable, error.sentence];
  });
  assert.deepEqual(await refused(), [403, 'admission_refused', false, 'Ask in #devices/ios <first>.']);
  assert.deepEqual(await refused(), [429, 'holder_limit', true, 'This token may hold and wait for one device at once.']);
  assert.deepEqual(await refused(), [503, 'admission_unavailable', true, 'This hub could not decide on the request.']);
  assert.deepEqual(await refused(), [503, undefined, false, undefined]);
  const many = Object.fromEntries(Array.from({ length: 17 }, (_, i) => ['k' + i, 'v']));
  for (const bad of [many, { Upper: 'x' }, { a: 'x'.repeat(257) }, { a: 1 }] as Record<string, string>[]) {
    await assert.rejects(client.create(id, { ...pin, metadata: bad }), TypeError);
  }
  assert.equal(bodies.length, 5);
});

// A loopback hub that keeps what it was asked and answers with `reply`.
async function listen(t: { after(fn: () => void): void }, reply: Parameters<typeof createServer>[1]) {
  const server = createServer(reply!);
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const address = server.address();
  assert(address && typeof address === 'object');
  return fleetClient('http://127.0.0.1:' + address.port, token);
}

test('a booking says what the device must be or names a few, and only one of the ways', async t => {
  const id = bookingId();
  const other = { sessionId: 't'.repeat(43), revision: 'q'.repeat(43) };
  const bodies: Record<string, unknown>[] = [];
  const client = await listen(t, async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    if (data) bodies.push(JSON.parse(data));
    const kind = req.url?.includes('wait=') ? undefined : 'booking';
    res.end(JSON.stringify({ kind, status: 'pending', sessionId: null, revision: null, device: null, label: 'Nightly' }));
  });
  const receipt = await client.create(id, { match: { platform: 'ios', require: 'tag=ci', model: undefined }, waitSeconds: 60,
    serviceTier: { name: 'lean', keep: ['push'] }, label: 'Nightly' });
  // While the hub chooses there is no device to name.
  assert.deepEqual(receipt, { requestId: id, kind: 'booking', status: 'pending', device: null, label: 'Nightly' });
  await client.create(id, { candidates: [{ ...pin }, other] });
  assert.deepEqual(bodies, [
    { match: { platform: 'ios', require: 'tag=ci' }, waitSeconds: 60, serviceTier: { name: 'lean', keep: ['push'] }, label: 'Nightly' },
    { candidates: [pin, other] },
  ]);
  // A request for one device never accepts a receipt without it.
  await assert.rejects(client.create(id, { ...pin }), FleetError);
  await assert.rejects(client.waitForBooking(id, 1), FleetError);
  const sent = bodies.length;
  const wrong = [
    {}, { ...pin, match: {} }, { match: {}, candidates: [pin] }, { sessionId: pin.sessionId },
    { candidates: [] }, { candidates: [pin, pin] }, { candidates: Array.from({ length: 16 }, () => pin) },
    { match: { colour: 'red' } }, { match: { osVersion: '26.0', minOs: '25.0' } }, { match: { model: '' } },
    { ...pin, serviceTier: { name: 'fast' } }, { ...pin, serviceTier: { name: 'lean', keep: ['push'], except: ['photos'] } },
    { ...pin, serviceTier: { name: 'stock', keep: ['push'] } }, { ...pin, label: '' }, { ...pin, label: 'x'.repeat(81) }, { ...pin, label: 'a\nb' },
  ];
  for (const bad of wrong) await assert.rejects(client.create(id, bad as never), TypeError, JSON.stringify(bad));
  assert.equal(bodies.length, sent);
});

test('a device made for a booking is asked for by name and waited for', async t => {
  const id = bookingId();
  const device = { host: 'Test Mac', platform: 'iOS', kind: 'simulator', model: 'iPhone 17', osVersion: '26.0' };
  const creation = { stage: 'creating', ms: 5, reason: null, device };
  const none = { kind: 'booking', sessionId: null, revision: null };
  const replies: Record<string, unknown>[] = [
    { ...none, status: 'pending' },
    { ...none, status: 'preparing', creation },
    { ...none, status: 'unavailable', code: 'create_failed', creation: { ...creation, stage: 'failed', reason: 'boot' } },
    { items: [{ ...none, requestId: id, runId: null, status: 'preparing', creation }] },
  ];
  const bodies: unknown[] = [];
  const client = await listen(t, async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    if (data) bodies.push(JSON.parse(data));
    res.end(JSON.stringify(replies.shift()));
  });
  await client.create(id, { match: { platform: 'ios', create: true } });
  assert.deepEqual(bodies, [{ match: { platform: 'ios', create: true } }]);
  const seen = [];
  for await (const receipt of client.reservationUpdates(id)) seen.push([receipt.status, receipt.creation?.stage, receipt.code]);
  assert.deepEqual(seen, [['preparing', 'creating', undefined], ['unavailable', 'failed', 'create_failed']]);
  // A list with such a booking is no malformed answer.
  assert.equal((await client.listBookings())[0].status, 'preparing');
  for (const match of [{ create: 'yes' }, { create: true, baseline: 'shop' }, { create: true, kind: 'device' }]) {
    await assert.rejects(client.create(id, { match } as never), TypeError, JSON.stringify(match));
  }
});

test('a system download must be explicitly allowed for a new device with a named system', async t => {
  const bodies: unknown[] = [];
  const client = await listen(t, async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    const body = JSON.parse(data);
    bodies.push(body);
    if (body.match.os === '26.0' && body.match.allowDownload) {
      res.writeHead(409);
      res.end(JSON.stringify({ code: 'installs_off', error: 'The Mac does not allow installation.', retryable: false }));
    } else {
      res.end(JSON.stringify({ kind: 'booking', status: 'pending', ...(body.match.allowDownload && { code: 'component_installing' }) }));
    }
  });
  const exact = { platform: 'ios', create: true, os: '26.0' } as const;
  await client.create(bookingId(), { match: { ...exact, allowDownload: false } });
  assert.deepEqual(bodies, [{ match: exact }]);
  await assert.rejects(client.create(bookingId(), { match: { ...exact, allowDownload: true } }), (error: unknown) =>
    error instanceof FleetError && error.code === 'installs_off' && error.status === 409 && !error.retryable);
  assert.deepEqual(bodies[1], { match: { ...exact, allowDownload: true } });
  const runtime = 'com.apple.CoreSimulator.SimRuntime.iOS-26-1';
  for (const system of [
    { os: 'api35' }, { osVersion: '26.1' }, { image: 'android-35.google_apis.arm64-v8a' }, { image: runtime },
  ]) {
    const match = { ...system, create: true, allowDownload: true };
    assert.equal((await client.create(bookingId(), { match })).code, 'component_installing');
    assert.deepEqual(bodies.at(-1), { match });
  }
  const sent = bodies.length;
  for (const invalid of [
    { create: false }, { create: undefined }, { allowDownload: 'true' }, { allowDownload: 1 },
    { kind: 'device' }, { baseline: 'saved' }, { os: undefined }, { os: 'newest' }, { os: '26+' },
    { os: '26.01' }, { os: 'newest', image: runtime }, { kind: 'emulator' },
    { os: '25-26' }, { os: 'api35' }, { image: 'android-35.google_apis.arm64-v8a' }, { image: 'unknown' },
  ]) {
    const match = { ...exact, allowDownload: true, ...invalid };
    await assert.rejects(client.create(bookingId(), { match } as never), TypeError, JSON.stringify(match));
  }
  assert.equal(bodies.length, sent);
});

test('following a booking goes on after the last event and ends with the booking', async t => {
  const id = bookingId();
  const asked: (string | undefined)[] = [];
  const line = (n: number, event: string, data: object) => 'id: ' + n + '\nevent: ' + event + '\ndata: ' + JSON.stringify(data) + '\n\n';
  const client = await listen(t, (req, res) => {
    assert.equal(req.url, '/api/v1/bookings/' + id + '/events');
    assert.equal(req.headers.accept, 'text/event-stream');
    asked.push(req.headers['last-event-id'] as string | undefined);
    if (asked.length === 3) { res.statusCode = 503; return res.end('{"error":"Restarting.","code":"internal","retryable":true}'); }
    if (asked.length === 5) { res.statusCode = 204; return res.end(); }
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    if (asked.length === 1) {
      // One event in two pieces, a comment, and then the connection is lost.
      const text = line(1, 'position', { status: 'pending', queuePosition: 1 });
      res.write(text.slice(0, 20));
      setTimeout(() => { res.write(text.slice(20) + ':\n\n' + line(2, 'granted', { status: 'reserved', ...pin })); }, 50);
      setTimeout(() => res.destroy(), 150);
      return;
    }
    if (asked.length === 2) return res.end(':\n\n');
    res.end(line(3, 'released', { status: 'ended', release: 'done' }));
  });
  const heard = [];
  for await (const event of client.follow(id)) heard.push([event.id, event.event, event.data.status]);
  assert.deepEqual(heard, [[1, 'position', 'pending'], [2, 'granted', 'reserved'], [3, 'released', 'ended']]);
  assert.deepEqual(asked, [undefined, '2', '2', '2', '3']);
});

test('following ends at once on a refusal, a malformed event or an abort', async t => {
  const id = bookingId();
  const answers: [number, string, string][] = [
    [404, 'application/json', '{"error":"No such booking.","code":"no_such_booking","retryable":false}'],
    [200, 'text/event-stream', 'id: 1\nevent: status\ndata: not json\n\n'],
    [200, 'text/event-stream', 'data: ' + 'x'.repeat(80 * 1024)],
    [200, 'application/json', '{}'],
  ];
  let next = 0;
  const client = await listen(t, (_req, res) => {
    const answer = answers[next++];
    res.writeHead(answer?.[0] ?? 200, { 'content-type': answer?.[1] ?? 'text/event-stream' });
    if (answer) res.end(answer[2]);
    else res.write(':\n\n');
  });
  await assert.rejects(client.follow(id).next(), (error: unknown) => error instanceof FleetError && error.status === 404 && error.code === 'no_such_booking');
  for (let i = 1; i < answers.length; i++) await assert.rejects(client.follow(id).next(), FleetError);
  assert.equal(next, answers.length);
  const stop = new AbortController();
  const waiting = client.follow(id, 4, stop.signal).next();
  setTimeout(() => stop.abort(), 100);
  await assert.rejects(waiting, FleetError);
  assert.throws(() => client.follow('../other'), TypeError);
  assert.throws(() => client.follow(id, -1), TypeError);
});

test('a booking is handed over with a secret that works like a token, and direct holds are listed apart', async t => {
  const id = bookingId();
  const secret = 'thub_hold_' + 'e'.repeat(43);
  const hold = { kind: 'direct', status: 'attached', sessionId: pin.sessionId,
    device: { name: 'Test iPhone', host: 'Test Mac', platform: 'iOS', model: null }, startedAt: 1, expiresAt: null };
  const seen: string[] = [];
  let shown: unknown = secret;
  const reply: Parameters<typeof createServer>[1] = async (req, res) => {
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    seen.push(req.method + ' ' + req.url!.replace(id, 'ID') + ' ' + data + (req.headers.authorization === 'Bearer ' + secret ? ' guest' : ''));
    if (req.url!.endsWith('/handover')) return res.end(JSON.stringify({ secret: shown, allow: ['files'], status: 'reserved' }));
    if (req.url!.endsWith('/active')) return res.end(JSON.stringify({ items: [], ...(seen.length < 5 ? { direct: [hold] } : {}) }));
    res.end(JSON.stringify({ kind: 'booking', status: 'reserved', ...pin, handover: 'open' }));
  };
  const server = createServer(reply);
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const origin = 'http://127.0.0.1:' + (server.address() as { port: number }).port;
  const client = fleetClient(origin, token);
  assert.deepEqual(await client.handover(id, ['files']), { secret, allow: ['files'] });
  // The secret takes the token's place for this booking.
  assert.equal((await fleetClient(origin, secret).status(id)).sessionId, pin.sessionId);
  assert.equal((await client.revokeHandover(id)).handover, 'open');
  assert.deepEqual(await client.directHolds(), [hold]);
  // A hub from before says nothing of them.
  assert.deepEqual(await client.directHolds(), []);
  assert.deepEqual(seen, ['POST /api/v1/bookings/ID/handover {"allow":["files"]}', 'GET /api/v1/bookings/ID  guest',
    'POST /api/v1/bookings/ID/handover/revoke {}', 'GET /api/v1/bookings/active ', 'GET /api/v1/bookings/active ']);
  for (const bad of [['install'], ['files', 'files'], 'files']) await assert.rejects(client.handover(id, bad as never), TypeError);
  shown = 'not a secret';
  await assert.rejects(client.handover(id), FleetError);
});
