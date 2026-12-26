import { strict as assert } from 'node:assert';
import { createHash } from 'node:crypto';
import { createServer, type IncomingMessage } from 'node:http';
import type { Duplex } from 'node:stream';
import { test } from 'node:test';
import { attach, OutcomeUnknownError, withWorkerDevices } from '../Client/device.ts';
import { bookingId, FleetError } from '../Client/fleet.ts';

const token = 'synthetic-device-token';
const pins = ['a', 'b'].map(c => ({ sessionId: c.repeat(43), revision: 'r'.repeat(43) }));
// The fake hub reads what to do on attach from the revision.
const revision = (word: string) => word.padEnd(43, 'x');

// A WebSocket frame from the hub: binary, unmasked.
function wsFrame(payload: Uint8Array): Buffer {
  const head = payload.length < 126 ? Buffer.from([0x82, payload.length])
    : payload.length < 65536 ? Buffer.from([0x82, 126, payload.length >> 8, payload.length & 255])
      : (() => { const b = Buffer.alloc(10); b[0] = 0x82; b[1] = 127; b.writeBigUInt64BE(BigInt(payload.length), 2); return b; })();
  return Buffer.concat([head, payload]);
}

function message(value: unknown): Buffer {
  const body = Buffer.from(JSON.stringify(value));
  const length = Buffer.alloc(4);
  length.writeUInt32BE(body.length);
  return Buffer.concat([length, body]);
}

const ID = /\d{10}-[a-f0-9-]{36}/g;

interface HubOptions {
  /** Booking status the hub reports instead of reserved. */
  status?: string;
  /** Milliseconds each renewal takes. */
  renewMs?: number;
  /** The most seconds the hub allows, whatever the client asks for. */
  limit?: number;
  /** What the Mac answers to a save, or null to close without an answer. */
  save?: unknown;
  /** What the receipts say about the save, one after the other. The last one stays. */
  saves?: unknown[];
  /** What the hub says it can do. Without it, it is a hub that cannot say. */
  features?: string[];
}

// A fake hub: the booking API and the attach WebSocket with the agent framing.
async function hub(t: { after(fn: () => void): void }, options: HubOptions = {}) {
  const seen: string[] = [];
  const secrets = new Map<string, unknown>();
  const requests: { tool: string; arguments: Record<string, unknown> }[] = [];
  const renewals: { at: number; leaseSeconds: number }[] = [];
  const attaches: number[] = [];
  let renewing = 0;
  let overlap = 0;
  // The device each booking by a match got, in the order they were made.
  const given = new Map<string, (typeof pins)[number]>();
  let starts = 0;
  const server = createServer(async (req, res) => {
    assert.equal(req.headers.authorization, 'Bearer ' + token);
    assert.match(String(req.headers['x-tether-client']), /^fleet-node\//);
    let data = '';
    for await (const chunk of req) data += chunk.toString();
    const url = req.url ?? '';
    secrets.set('HTTP', req.headers['x-access-client-secret']);
    seen.push(req.method + ' ' + url.replace(ID, 'ID') + (data && data !== '{}' ? ' ' + data.replace(ID, 'ID') : ''));
    const id = url.split('/')[4]?.split('?')[0];
    if (url === '/api/v1/token') {
      if (!options.features) res.statusCode = 404;
      return res.end(JSON.stringify({ kind: 'device', scope: 'devices', hub: { version: '1.0.0', features: options.features } }));
    }
    if (data.includes('"match"')) {
      if (given.size === pins.length) {
        res.statusCode = 409;
        return res.end(JSON.stringify({ error: 'No device fits.', code: 'requirements', retryable: true }));
      }
      given.set(id, pins[given.size]);
      return res.end(JSON.stringify({ kind: 'booking', status: 'pending', sessionId: null, revision: null }));
    }
    const pin = given.get(id) ?? pins.find(p => data.includes(p.sessionId)) ?? pins[0];
    if (url.startsWith('/api/v1/devices')) {
      return res.end(JSON.stringify({ items: pins.map((p, i) => ({ ...p, host: 'Test Mac', name: 'Test ' + i, platform: 'iOS', busy: false })) }));
    }
    if (url.endsWith('/close-run')) return res.end(JSON.stringify({ status: 'closed', matched: 0 }));
    if (url.endsWith('/renew')) {
      renewals.push({ at: Date.now(), leaseSeconds: JSON.parse(data).leaseSeconds });
      overlap = Math.max(overlap, ++renewing);
      await new Promise(resolve => setTimeout(resolve, options.renewMs ?? 0));
      renewing--;
      if (options.limit && JSON.parse(data).leaseSeconds > options.limit) {
        res.statusCode = 409;
        return res.end('{}');
      }
    }
    const status = url.endsWith('/cancel') ? 'cancelling' : url.endsWith('/renew') ? 'attached' : options.status ?? 'reserved';
    const saves = requests.some(r => r.tool === 'save_baseline') ? options.saves ?? [] : [];
    const baseline = saves.length > 1 ? saves.shift() : saves[0];
    res.end(JSON.stringify({ requestId: id, status, ...pin, baseline, queueMs: 12, leaseSeconds: 2, ...(options.limit ? { maxLeaseSeconds: options.limit } : {}) }));
  });
  // Upgraded sockets leave the server's books, so the cleanup closes them itself.
  const upgraded = new Set<Duplex>();
  server.on('upgrade', (req: IncomingMessage, socket: Duplex) => {
    upgraded.add(socket);
    socket.on('close', () => upgraded.delete(socket));
    const url = req.url ?? '';
    secrets.set('WebSocket', req.headers['x-access-client-secret']);
    seen.push('ATTACH ' + url.replace(ID, 'ID'));
    attaches.push(Date.now());
    if (req.headers.authorization !== 'Bearer ' + token || url.includes('refuse')) {
      socket.end('HTTP/1.1 409 Conflict\r\ncontent-length: 0\r\n\r\n');
      return;
    }
    const accept = createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
    socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + accept + '\r\n\r\n');
    socket.on('error', () => undefined);
    if (url.includes('revision=fail')) return void socket.write(wsFrame(message({ status: 'failed', message: 'The Mac declined the session.' })));
    if (url.includes('revision=wait')) return void socket.write(wsFrame(message({ status: 'waiting', reason: 'load' })));
    // The ready frame arrives in two WebSocket messages: the client must join them.
    const ready = message({ status: 'ready' });
    setTimeout(() => {
      socket.write(wsFrame(ready.subarray(0, 3)));
      socket.write(wsFrame(ready.subarray(3)));
    }, url.includes('revision=late') ? 1500 : 0);
    let input = Buffer.alloc(0);
    let stream = Buffer.alloc(0);
    socket.on('data', (chunk: Buffer) => {
      input = Buffer.concat([input, chunk]);
      while (input.length >= 6) {
        const opcode = input[0] & 15;
        let length = input[1] & 127;
        let offset = 2;
        if (length === 126) { length = input.readUInt16BE(2); offset = 4; }
        else if (length === 127) { length = Number(input.readBigUInt64BE(2)); offset = 10; }
        if (input.length < offset + 4 + length) return;
        const mask = input.subarray(offset, offset + 4);
        const payload = Buffer.from(input.subarray(offset + 4, offset + 4 + length).map((b, i) => b ^ mask[i % 4]));
        input = input.subarray(offset + 4 + length);
        if (opcode === 8) return socket.end();
        if (opcode !== 2) continue;
        stream = Buffer.concat([stream, payload]);
        while (stream.length >= 4 && stream.length >= 4 + stream.readUInt32BE(0)) {
          const size = stream.readUInt32BE(0);
          const request = JSON.parse(stream.subarray(4, 4 + size).toString());
          stream = stream.subarray(4 + size);
          requests.push(request);
          const answer = (value: unknown) => socket.write(wsFrame(message(value)));
          switch (request.tool) {
            case 'type_text': socket.destroy(); return;
            case 'save_baseline': if (!options.save) { socket.destroy(); return; } answer(options.save); break;
            case 'screenshot': answer({ status: 'image', mime: 'image/png', data: 'iVBORw0KGgo=' }); break;
            case 'query_ui_tree': {
              // A large reply in many small WebSocket messages.
              const whole = message({ status: 'done', text: 'e'.repeat(8 * 1024 * 1024) });
              for (let at = 0; at < whole.length; at += 4096) socket.write(wsFrame(whole.subarray(at, at + 4096)));
              break;
            }
            case 'press_key':
              if (request.arguments.key === 'pagedown') setTimeout(() => answer({ status: 'done', text: 'Done.' }), 200);
              // Any other key never answers, like an action that hangs.
              break;
            // The first start on this Mac has to wait for another one.
            case 'boot_device': answer(starts++ ? { status: 'done', text: 'Started.' } : { status: 'waiting', reason: 'another_starting' }); break;
            case 'disconnect_device': answer({ status: 'released' }); socket.end(); return;
            default: answer({ status: 'done', text: 'Done.' });
          }
        }
      }
    });
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => {
    for (const socket of upgraded) socket.destroy();
    server.closeAllConnections();
    server.close();
  });
  const address = server.address();
  assert(address && typeof address === 'object');
  return { origin: 'http://127.0.0.1:' + address.port, seen, secrets, requests, renewals, attaches, overlap: () => overlap };
}

// Waits until `done` holds, or long enough that the assertions after it report what is missing.
async function until(done: () => boolean): Promise<void> {
  const deadline = performance.now() + 10_000;
  while (!done() && performance.now() < deadline) await new Promise(resolve => setTimeout(resolve, 10));
}

const timers = () => process.getActiveResourcesInfo().filter(kind => kind === 'Timeout').length;

test('attach sends the token in a header, runs one call at a time and never repeats an unknown one', async t => {
  const { origin, seen, requests } = await hub(t);
  const id = bookingId();
  const device = await attach(origin, token, id, pins[0]);
  assert.equal(seen[0], 'ATTACH /api/v1/bookings/ID/attach?sessionId=' + pins[0].sessionId + '&revision=' + pins[0].revision);
  assert.deepEqual(await device.call('tap', { x: 10, y: 20 }), { status: 'done', text: 'Done.' });
  assert.deepEqual(await device.call('screenshot', { format: 'png' }), { status: 'image', mime: 'image/png', data: 'iVBORw0KGgo=' });
  const slow = device.call('press_key', { key: 'pagedown' });
  await assert.rejects(device.call('tap', { x: 1, y: 1 }), /Another call is still running/);
  assert.equal((await slow).status, 'done');
  await assert.rejects(device.call('type_text', { text: 'hello' }), OutcomeUnknownError);
  assert(device.closed);
  await assert.rejects(device.call('tap', { x: 1, y: 1 }), FleetError);
  assert.deepEqual(requests.map(r => r.tool), ['tap', 'screenshot', 'press_key', 'type_text']);
  await assert.rejects(attach(origin, token, bookingId(), { ...pins[0], revision: revision('refuse') }), FleetError);
  assert.throws(() => attach('http://hub.example.com', token, bookingId(), pins[0]), TypeError);
  assert.throws(() => attach(origin, token, '../other', pins[0]), TypeError);
});

test('a device is saved with the end its receipt tells', async t => {
  const began = { status: 'done', text: 'The save began, and the hold has ended.' };
  const saving = { asked: 'shop@1', state: 'saving' };
  const saved = { asked: 'shop@1', state: 'saved', digest: 'sha256:0a1b' };
  const run = async (options: HubOptions, waitSeconds?: number) => {
    const { origin, requests } = await hub(t, options);
    const device = await attach(origin, token, bookingId(), pins[0]);
    return { device, requests, save: () => device.saveBaseline('shop@1', { waitSeconds }) };
  };
  const whole = await run({ save: began, saves: [saving, saved] });
  await assert.rejects(whole.device.saveBaseline('Shop'), TypeError);
  await assert.rejects(whole.device.saveBaseline('shop@01'), TypeError);
  assert.deepEqual(whole.requests, []);
  assert.deepEqual(await whole.save(), { baseline: 'shop@1', digest: 'sha256:0a1b' });
  assert.deepEqual(whole.requests, [{ tool: 'save_baseline', arguments: { name: 'shop@1' } }]);
  assert(whole.device.closed);
  // The answer was lost, and the receipt says the rest.
  const lost = await run({ saves: [saved] });
  assert.equal((await lost.save()).digest, 'sha256:0a1b');
  // A refusal keeps the hold.
  const refused = await run({ save: { status: 'failed', message: 'baseline_save_refused: Not this name.' } });
  await assert.rejects(refused.save(), { name: 'FleetError', code: 'baseline_save_refused', message: 'Not this name.' });
  assert(!refused.device.closed);
  await refused.device.close();
  const failed = await run({ save: began, saves: [{ asked: 'shop@1', state: 'failed', reason: 'not_quiet' }] });
  await assert.rejects(failed.save(), { code: 'baseline_save_failed', message: /not_quiet/ });
  // The wait ends first, or the hub knows of no save.
  await assert.rejects((await run({ save: began, saves: [saving] }, 1)).save(), OutcomeUnknownError);
  await assert.rejects((await run({})).save(), OutcomeUnknownError);
});

test('a refused request leaves no timer or waiter behind and the next call works', async t => {
  const { origin, requests } = await hub(t);
  const device = await attach(origin, token, bookingId(), pins[0]);
  const before = timers();
  await assert.rejects(device.call('type_text', { text: 'x'.repeat(70 * 1024) }), /larger than 64 KiB/);
  await assert.rejects(device.call('tap', { x: 1n }), TypeError);
  assert.equal(timers(), before);
  assert.deepEqual(await device.call('tap', { x: 1, y: 2 }), { status: 'done', text: 'Done.' });
  assert.equal(timers(), before);
  // A signal that is already aborted refuses before anything is sent.
  await assert.rejects(device.call('tap', { x: 1, y: 2 }, AbortSignal.abort()), { name: 'AbortError' });
  assert(!device.closed);
  await device.close();
  await device.close();
  assert(device.closed);
  assert.deepEqual(requests.map(r => r.tool), ['tap', 'disconnect_device']);
});

test('a large reply in many small messages is read in linear time', async t => {
  const { origin } = await hub(t);
  const device = await attach(origin, token, bookingId(), pins[0]);
  const started = performance.now();
  const reply = await device.call('query_ui_tree');
  assert.equal(reply.status === 'done' && reply.text.length, 8 * 1024 * 1024);
  assert(performance.now() - started < 3000, String(performance.now() - started));
  await device.close();
});

test('the Mac and the hub keep their reason, status and booking ID', async t => {
  const { origin } = await hub(t);
  await assert.rejects(attach(origin, token, bookingId(), { ...pins[0], revision: revision('fail') }),
    { name: 'FleetError', message: 'The Mac declined the session.' });
  await assert.rejects(attach(origin, token, bookingId(), { ...pins[0], revision: revision('wait') }),
    { name: 'FleetError', message: 'The Mac is over its CPU or memory limit.' });
  const busy = await hub(t, { status: 'busy' });
  const [result] = await withWorkerDevices(busy.origin, token, { workers: 1, leaseSeconds: 2 }, async () => 0);
  assert.equal(result.status, 'busy');
  assert.match(result.bookingId, /^\d{10}-/);
  assert.match(String(result.error), /ended busy/);
  const [lost] = await withWorkerDevices('http://127.0.0.1:1', token, { workers: 1, leaseSeconds: 2 }, async () => 0)
    .catch(error => [{ error, bookingId: 'none' }]);
  assert(lost.error instanceof FleetError);
});

test('each worker holds its own device, is renewed, and is always released', async t => {
  const { origin, seen, requests } = await hub(t);
  const setups: number[] = [];
  const results = await withWorkerDevices(origin, token, { workers: 2, leaseSeconds: 2, maxLeaseSeconds: 4, platform: 'ios',
    setup: async (_device, index) => { setups.push(index); } },
  async (device, index) => {
    if (index === 1) throw new Error('worker failed');
    await until(() => seen.some(s => s.includes('/renew')));
    return (await device.call('tap', { x: 1, y: 2 })).status;
  });
  assert.deepEqual(setups.sort(), [0, 1]);
  assert.deepEqual(results.map(r => [r.index, r.sessionId, r.status, r.queueMs, r.value ?? null]),
    [[0, pins[0].sessionId, 'attached', 12, 'done'], [1, pins[1].sessionId, 'attached', 12, null]]);
  assert.match(String(results[1].error), /worker failed/);
  assert.equal(new Set(results.map(r => r.bookingId)).size, 2);
  assert.equal(seen.filter(s => s.startsWith('ATTACH')).length, 2);
  assert.equal(seen.filter(s => s.includes('/cancel')).length, 2);
  assert.equal(seen.filter(s => s.includes('/renew') && s.includes('"leaseSeconds":4')).length, 1);
  assert(seen.at(-1)!.includes('/close-run'));
  assert.equal(requests.filter(r => r.tool === 'disconnect_device').length, 2);
  const runIds = seen.filter(s => s.startsWith('POST /api/v1/bookings/ID {')).map(s => JSON.parse(s.split(' ').slice(2).join(' ')).runId);
  assert.deepEqual(runIds, ['ID', 'ID']);
  await assert.rejects(withWorkerDevices(origin, token, { workers: 3, leaseSeconds: 2 }, async () => 0), /Only 2 matching devices/);
});

test('renewals go one at a time and count from before the attach request', async t => {
  const { origin, renewals, attaches, overlap } = await hub(t, { renewMs: 2500 });
  pins[0].revision = revision('late');
  t.after(() => { pins[0].revision = 'r'.repeat(43); });
  await withWorkerDevices(origin, token, { workers: 1, leaseSeconds: 4, maxLeaseSeconds: 12 },
    () => new Promise(resolve => setTimeout(resolve, 2500)));
  assert.equal(overlap(), 1);
  assert(renewals.length >= 1 && renewals.length <= 2, JSON.stringify(renewals));
  // The Mac answered 1.5 s after the attach request. Counted from then, the first renewal would
  // come at 3.5 s; counted from the request, by 2.5 s.
  assert(renewals[0].at - attaches[0] < 3000, String(renewals[0].at - attaches[0]));
});

test('renewals stop at the limit the hub allows, not the one asked for', async t => {
  const { origin, renewals } = await hub(t, { limit: 3 });
  const [result] = await withWorkerDevices(origin, token, { workers: 1, leaseSeconds: 2, maxLeaseSeconds: 8 },
    () => new Promise(resolve => setTimeout(resolve, 2500)));
  assert.equal(result.error, undefined);
  assert.deepEqual(renewals.map(r => r.leaseSeconds), [3]);
});

test('an abort closes every device at once and the work returns', async t => {
  const { origin, seen, requests } = await hub(t);
  const stop = new AbortController();
  const started = performance.now();
  const pending = withWorkerDevices(origin, token, { workers: 2, leaseSeconds: 60, signal: stop.signal },
    device => device.call('press_key', { key: 'hang' }));
  await until(() => requests.filter(r => r.tool === 'press_key').length === 2);
  stop.abort();
  const results = await pending;
  assert(performance.now() - started < 5000);
  for (const result of results) assert(result.error instanceof OutcomeUnknownError, String(result.error));
  assert.equal(seen.filter(s => s.includes('/cancel')).length, 2);
  assert(seen.at(-1)!.includes('/close-run'));
});

test('service headers reach the hub on requests and on the WebSocket, and never show in an error', async t => {
  const { origin, secrets, seen } = await hub(t);
  const secret = 'synthetic-proxy-secret';
  const headers = { 'X-Access-Client-Secret': secret };
  const [result] = await withWorkerDevices(origin, token, { workers: 1, leaseSeconds: 60, headers }, async () => 'ok');
  assert.equal(result.value, 'ok');
  assert.deepEqual(Object.fromEntries(secrets), { HTTP: secret, WebSocket: secret });
  // The names the hub or the connection uses are refused before anything is sent.
  const before = seen.length;
  const quiet = (error: Error) => error instanceof TypeError && !error.message.includes(secret);
  assert.throws(() => attach(origin, token, bookingId(), pins[0], undefined, { headers: { Authorization: secret } }), quiet);
  await assert.rejects(withWorkerDevices(origin, token, { workers: 1, headers: { Cookie: secret } }, async () => 0), quiet);
  assert.equal(seen.length, before);
  // Nor does a refused attachment repeat them.
  await assert.rejects(attach(origin, token, bookingId(), { ...pins[0], revision: revision('refuse') }, undefined, { headers }),
    (error: Error) => error instanceof FleetError && !error.message.includes(secret));
});

test('a length may be left to the hub, and may be up to twelve hours', async t => {
  const { origin, seen, renewals } = await hub(t);
  const created = () => seen.filter(s => s.startsWith('POST /api/v1/bookings/ID {')).map(s => JSON.parse(s.split(' ').slice(2).join(' ')));
  // The fake hub's own length is 2 seconds: renewals follow it.
  const [result] = await withWorkerDevices(origin, token, { workers: 1, maxLeaseSeconds: 4 },
    () => until(() => renewals.length === 1));
  assert.equal(result.error, undefined);
  assert.equal('leaseSeconds' in created()[0], false);
  assert.deepEqual(renewals.map(r => r.leaseSeconds), [4]);
  await withWorkerDevices(origin, token, { workers: 1, leaseSeconds: 43200 }, async () => 0);
  assert.equal(created()[1].leaseSeconds, 43200);
  const [refused] = await withWorkerDevices(origin, token, { workers: 1, leaseSeconds: 43201 }, async () => 0);
  assert(refused.error instanceof TypeError);
  assert.equal(created().length, 2);
});

test('the hub chooses the workers\' devices, and each starts in its tier once it is held', async t => {
  const { origin, seen, requests } = await hub(t, { features: ['booking-match'] });
  const results = await withWorkerDevices(origin, token, {
    workers: 3, platform: 'ios', osVersion: '26.0', require: 'tag=ci', pool: 'mobile', baseline: 'signed-in',
    serviceTier: { name: 'lean', except: ['push'] }, label: 'Nightly', leaseSeconds: 60, waitSeconds: 5,
    setup: async device => { await device.call('launch_app', { bundle_id: 'com.example.lakeside' }); },
  }, async () => 'ok');
  assert.deepEqual(results.map(r => [r.sessionId, r.value ?? null]),
    [[pins[0].sessionId, 'ok'], [pins[1].sessionId, 'ok'], ['', null]]);
  const { error } = results[2];
  assert(error instanceof FleetError && error.code === 'requirements');
  const created = seen.filter(s => s.startsWith('POST /api/v1/bookings/ID {')).map(s => JSON.parse(s.split(' ').slice(2).join(' ')));
  assert.equal(created.length, 3);
  assert.deepEqual(created[0], {
    match: { platform: 'ios', osVersion: '26.0', require: 'tag=ci', pool: 'mobile', baseline: 'signed-in' },
    leaseSeconds: 60, waitSeconds: 5, runId: 'ID', serviceTier: { name: 'lean', except: ['push'] }, label: 'Nightly',
  });
  assert(!seen.some(s => s.includes('/devices')), 'the client chose a device itself');
  // The Mac that started nothing is asked again, and every start comes before the setup.
  const boots = requests.filter(r => r.tool === 'boot_device');
  assert.equal(boots.length, 3);
  assert.deepEqual(boots[0].arguments, { admission: 'immediate', serviceTier: { name: 'lean', keep: [], except: ['push'] } });
  assert.equal(requests.filter(r => r.tool === 'launch_app').length, 2);
});

test('a hub that has no devices made is not asked for one', async t => {
  for (const features of [undefined, ['booking-match']]) {
    const { origin, seen } = await hub(t, { features });
    await assert.rejects(withWorkerDevices(origin, token, { workers: 1, platform: 'ios', create: true }, async () => 0),
      (error: unknown) => error instanceof FleetError && error.code === 'hub_too_old' && error.message.includes('create'));
    assert(!seen.some(s => s.startsWith('POST /api/v1/bookings/ID {')), 'nothing was booked');
  }
});

test('a hub that cannot book by a match gets none of the options it would misread', async t => {
  for (const features of [undefined, ['codes']]) {
    const { origin, seen } = await hub(t, { features });
    for (const more of [{ osVersion: '26.0' }, { pool: 'mobile' }, { kind: 'device' as const }, { label: 'Nightly' }, { serviceTier: { name: 'lean' as const } }]) {
      await assert.rejects(withWorkerDevices(origin, token, { workers: 1, ...more }, async () => 0),
        (error: unknown) => error instanceof FleetError && error.code === 'hub_too_old' && error.message.includes('Update the hub'));
    }
    assert(!seen.some(s => s.startsWith('POST /api/v1/bookings/ID {')), 'nothing was booked');
    const [result] = await withWorkerDevices(origin, token, { workers: 1, platform: 'ios', leaseSeconds: 2 }, async () => 'ok');
    assert.equal(result.value, 'ok');
    assert(seen.some(s => s === 'GET /api/v1/devices?platform=ios'));
  }
});
