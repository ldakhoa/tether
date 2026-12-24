// The Node client's types say what docs/fleet-api.md says the hub sends and takes, and the reads of
// the library, the runs and the history ask for the documented routes. No hub and no build is needed.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { adminClient } from '../../Fleet/Client/admin.ts';
import { fleetClient } from '../../Fleet/Client/fleet.ts';

const root = new URL('../../', import.meta.url);
const read = path => readFileSync(fileURLToPath(new URL(path, root)), 'utf8');
const code = path => read(path).replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, '');
const fleetSource = code('Fleet/Client/fleet.ts');
const adminSource = code('Fleet/Client/admin.ts');
const docs = read('docs/fleet-api.md');

/** The property names of an interface; those of an object written inline are `outer.inner`. */
function members(name, source = fleetSource) {
  const start = source.match(new RegExp(`interface ${name}(?: extends \\w+)? \\{`));
  assert.ok(start, `the client has no interface ${name}`);
  const names = new Set();
  const outer = [];
  let depth = 1;
  let last = '';
  const token = /(\w+)\??:|[{}]/g;
  token.lastIndex = start.index + start[0].length;
  for (let found = token.exec(source); found && depth > 0; found = token.exec(source)) {
    if (found[0] === '{') {
      outer.push(last);
      depth++;
    } else if (found[0] === '}') {
      outer.pop();
      depth--;
    } else {
      last = found[1];
      // `[more: string]` in a step stands for the fields the client does not name.
      if (source[found.index - 1] !== '[') names.add([...outer, last].join('.'));
    }
  }
  return names;
}

/** The first column of the table that follows `title` within the section `heading`. */
function rows(heading, title = '**Fields**') {
  const start = docs.indexOf(`\n### ${heading}\n`);
  assert.notEqual(start, -1, `docs/fleet-api.md has no section ${heading}`);
  const end = docs.indexOf('\n### ', start + 5);
  const section = docs.slice(start, end === -1 ? undefined : end);
  const at = section.indexOf(title);
  assert.notEqual(at, -1, `${heading} has no ${title}`);
  const table = section.slice(at + title.length).split('\n\n')[1];
  return new Map(table.split('\n').slice(2).filter(line => line.startsWith('|')).map(line => {
    const cells = line.split(/(?<!\\)\|/).map(cell => cell.trim());
    return [cells[1], cells[3] ?? ''];
  }));
}

/** The words in code spans between the heading of a section and its first table. */
function text(heading) {
  const start = docs.indexOf(`\n### ${heading}\n`);
  assert.notEqual(start, -1, `docs/fleet-api.md has no section ${heading}`);
  const end = docs.indexOf('\n**', start);
  return new Set([...docs.slice(start + heading.length + 5, end).matchAll(/`(\w+)`/g)].map(found => found[1]));
}

/** Rows of one level, with `[]` taken out of `items[].name`. */
const level = (table, depth) => [...table.keys()].map(key => key.replaceAll('[]', ''))
  .filter(key => key.split('.').length <= depth);

/** Compares both ways; `extra` are names the client adds itself. */
function same(actual, documented, what, extra = []) {
  const known = [...actual].filter(name => !extra.includes(name));
  assert.deepEqual(known.sort(), [...new Set(documented)].sort(), what);
}

test('the client types name the fields of the documented shapes', () => {
  same(members('Build'), level(rows('Shape `Build`'), 2), 'Build');
  const run = rows('Shape `Run`');
  // Deeper rows of a run's reset and watch lists stay untyped maps.
  const top = level(run, 2).filter(name => !/^(deviceReset|flows|watchDevices|selectorPatchTarget)\./.test(name));
  // `failureGroups` is a map in the document.
  const inline = name => !/^(deviceReset|watchDevices|selectorPatchTarget|failureGroups)\./.test(name);
  same([...members('Run')].filter(inline), top, 'Run');
  const flows = level(run, 2).filter(name => name.startsWith('flows.')).map(name => name.slice(6));
  same([...members('RunFlow')].filter(name => !name.includes('.')), flows, 'RunFlow');
  // `requestId` is the id the client chose; the hub knows it from the request's path.
  const booking = level(rows('Shape `Booking`'), 2).filter(name => !name.startsWith('serviceTier.asked.'));
  // Only some bookings have these, so the document says them in the text above the table.
  const some = [...members('Receipt')].filter(name => /^(creation|download|retention|deviceDeleted|baseline)\b/.test(name));
  const words = text('Shape `Booking`');
  assert.deepEqual(some.filter(name => !words.has(name.split('.').at(-1))), [], 'Receipt, in the text');
  for (const name of ['retention', 'deviceDeleted', 'creation', 'creation.stage', 'creation.ms', 'creation.limitMs',
    'creation.reason', 'creation.device', 'download', 'download.state', 'baseline', 'baseline.state']) assert.ok(some.includes(name), `Receipt lacks ${name}`);
  same(members('Receipt'), booking, 'Receipt', ['requestId', ...some]);
  same([...members('TokenStatus')].filter(name => !name.startsWith('limits.')),
    level(rows('`GET /api/v1/token`', '**Reply `200`**'), 2).filter(name => !name.startsWith('limits.')), 'TokenStatus');
  same([...members('FleetStatus')].filter(name => !name.includes('.')),
    level(rows('`GET /api/v1/status`', '**Reply `200`**'), 1), 'FleetStatus');
});

test('the client filters are the documented query parameters', () => {
  same(members('BuildQuery'), level(rows('`GET /api/v1/builds`', '**Query**'), 1), 'BuildQuery');
  same(members('RunQuery'), level(rows('`GET /api/v1/runs`', '**Query**'), 1), 'RunQuery');
  const history = rows('`GET /api/operations/events`', '**Query**');
  // `format` chooses CSV or text, which the client does not read.
  same(members('HistoryQuery'), level(history, 1).filter(name => name !== 'format'), 'HistoryQuery');
  const entry = rows('`GET /api/operations/events`', '**Reply `200`**').get('entries');
  same(members('HistoryEvent'), [...entry.matchAll(/`(\w+)`/g)].map(found => found[1]), 'HistoryEvent');
});

test('builds, runs and history ask the documented routes and refuse a reply that is not one', async t => {
  const build = { id: 7, app_id: 1, platform: 'ios', bundle_id: 'com.example.app' };
  const run = { id: '00000000-0000-4000-8000-00000000a001', status: 'passed' };
  const replies = new Map([
    ['/api/v1/builds?limit=1&platform=ios', { items: [build], total: 1 }],
    ['/api/v1/builds/7', build],
    ['/api/v1/runs?status=passed', { items: [run], nextCursor: 4, prevCursor: null }],
    [`/api/v1/runs/${run.id}`, { ...run, flows: [] }],
    ['/api/operations/events?lines=2&since=1h', { entries: [{ sequence: 1, at: 1, event: 'booking.released' }], cursor: 'c', truncated: false, more: false }],
    ['/api/v1/builds?q=broken', { items: 'no', total: 0 }],
  ]);
  const asked = [];
  const server = createServer((request, response) => {
    asked.push(request.url);
    const reply = replies.get(request.url);
    response.writeHead(reply ? 200 : 404, { 'content-type': 'application/json' });
    response.end(JSON.stringify(reply ?? { error: 'Not found.', code: 'not_found' }));
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  t.after(() => server.close());
  const client = fleetClient(`http://127.0.0.1:${server.address().port}`, 'token');

  assert.equal((await client.builds({ limit: 1, platform: 'ios' })).items[0].id, 7);
  assert.equal((await client.build(7)).bundle_id, 'com.example.app');
  assert.equal((await client.runs({ status: 'passed' })).nextCursor, 4);
  assert.deepEqual((await client.run(run.id)).flows, []);
  assert.equal((await client.history({ lines: 2, since: '1h' })).entries[0].event, 'booking.released');
  await assert.rejects(client.builds({ q: 'broken' }));
  await assert.rejects(client.build(8));
  const before = asked.length;
  // A filter the route does not have, or an id that is not one, is never sent.
  await assert.rejects(client.runs({ owner: 'somebody' }));
  await assert.rejects(client.run('../token'));
  await assert.rejects(client.create('00000000-0000-4000-8000-00000000b001', {
    sessionId: 'device', revision: '1', meta: { 'a key': 'spaces' },
  }));
  assert.equal(asked.length, before);
});

test("the administrator's types name the fields of the documented replies and bodies", () => {
  const ours = name => members(name, adminSource);
  // The hub adds `text` only when it is asked for.
  const items = (heading, list, title = '**Reply `200`**') => level(rows(heading, title), 2)
    .filter(name => name.startsWith(`${list}.`)).map(name => name.slice(list.length + 1));
  const top = (heading, title) => level(rows(heading, title), 1).filter(name => name !== 'text');
  const release = '`POST /api/v1/admin/holds/release`';
  const revoke = '`POST /api/v1/admin/tokens/revoke`';
  same(ours('AdminHost'), items('`GET /api/v1/admin/hosts`', 'hosts'), 'AdminHost');
  for (const [name, field] of [['HostUpdate', 'updating'], ['FailedHostUpdate', 'update_failed']]) {
    // The table names what is in them in the text of their row.
    const row = rows('`GET /api/v1/admin/hosts`', '**Reply `200`**').get(`hosts[].${field}`);
    same(ours(name), [...row.matchAll(/`(\w+)`/g)].map(found => found[1]), name);
  }
  same(ours('Hold'), items('`GET /api/v1/admin/holds`', 'holds'), 'Hold');
  for (const [heading, title] of [[release, '**Reply `202`**'], ['`GET /api/v1/admin/releases/:id`', '**Reply `200`**']]) {
    same(ours('Release'), top(heading, title), 'Release');
    same([...ours('Hold'), ...ours('ReleasedHold')], items(heading, 'items', title), 'ReleasedHold');
  }
  same(ours('AdminToken'), items('`GET /api/v1/admin/tokens`', 'tokens'), 'AdminToken');
  same([...ours('AdminToken')].filter(name => !['created', 'last_used', 'expires'].includes(name)),
    items(revoke, 'revoked'), 'Revoked');
  same(ours('ReleaseRequest'), level(rows(release, '**Body**'), 1), 'ReleaseRequest');
  same(ours('RevokeRequest'), level(rows(revoke, '**Body**'), 1), 'RevokeRequest');
  for (const heading of [release, revoke]) same(ours('Confirmation'), top(heading, '**Reply `409`**'), 'Confirmation', ['confirmationNeeded']);
  for (const word of ['drain', 'resume']) same(ours('Drained'), top(`\`POST /api/v1/admin/hosts/:host/${word}\``, '**Reply `200`**'), 'Drained');
  const query = level(rows('`GET /api/v1/admin/events/stream`', '**Query**'), 1).filter(name => name !== 'format');
  same(members('HistoryQuery'), query, 'the query of the stream');
});

/** A server of this computer that answers with `handle(request, body, response)`. */
async function served(t, handle) {
  const server = createServer(async (request, response) => {
    let body = '';
    for await (const part of request) body += part;
    handle(request, body, response);
  });
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  t.after(() => { server.closeAllConnections(); server.close(); });
  return adminClient(`http://127.0.0.1:${server.address().port}`, 'token');
}

test('an administrator asks the documented routes, and a confirmation is an answer', async t => {
  const held = {
    id: 'h1f3a5c7e9b2d4f6', kind: 'booking', state: 'held', host: 'mac-1', host_name: 'Studio', device: 'd', device_name: 'Test iPhone',
    holder: 'CI', token: 't1', person: 'p1', run: null, booking: 'b1', label: 'Nightly', agent_label: null, since: 1, until: null,
  };
  const release = { id: 'r1', settled: false, items: [{ ...held, result: 'cleaning', message: null }] };
  const token = { id: 't1', label: 'CI', kind: 'devices', person: 'p1', person_name: 'Someone', host: null };
  const question = { error: '2 holds match.', code: 'confirmation_needed', retryable: false, matches: ['Test iPhone\u001b[2J', 'x'.repeat(20_000)], more: 0 };
  const asked = [];
  const admin = await served(t, (request, body, response) => {
    asked.push([request.method, request.url, body]);
    const given = body && JSON.parse(body);
    const [status, reply] = {
      'GET /api/v1/admin/status': [200, { hub: { version: '1' }, hosts: [] }],
      'GET /api/v1/admin/hosts': [200, { hosts: [{ id: 'mac-1', name: 'Studio', connected: true, agent_draining: false }] }],
      'POST /api/v1/admin/hosts/Studio%20%2F%201/drain': [200, { host: 'mac-1', host_name: 'Studio / 1', draining: true }],
      'POST /api/v1/admin/hosts/mac-1/resume': [200, { host: 'mac-1', host_name: 'Studio / 1', draining: false }],
      'GET /api/v1/admin/holds': [200, { holds: [held] }],
      'POST /api/v1/admin/holds/release': given.yes ? [202, release] : [409, question],
      'GET /api/v1/admin/releases/r1': [200, { ...release, settled: true }],
      'GET /api/v1/admin/tokens': [200, { tokens: [{ ...token, created: 1, last_used: null, expires: null }] }],
      'POST /api/v1/admin/tokens/revoke': given.yes ? [200, { revoked: [token] }] : [409, question],
    }[`${request.method} ${request.url}`] ?? [404, { error: 'Not found.', code: 'not_found', retryable: false }];
    response.writeHead(status, { 'content-type': 'application/json' });
    response.end(JSON.stringify(reply));
  });

  assert.equal((await admin.status()).hub.version, '1');
  assert.equal((await admin.hosts())[0].name, 'Studio');
  assert.equal((await admin.drain('Studio / 1')).draining, true);
  assert.equal((await admin.resume('mac-1')).draining, false);
  assert.equal((await admin.holds())[0].label, 'Nightly');
  const unsure = await admin.release({ run: 'nightly' });
  assert.equal(unsure.confirmationNeeded, true);
  assert.equal(unsure.error, '2 holds match.');
  assert.deepEqual([unsure.matches[0], unsure.matches[1].length, unsure.more], ['Test iPhone[2J', 1000, 0]);
  const done = await admin.release({ run: 'nightly', yes: true, reason: 'Maintenance' });
  assert.equal('confirmationNeeded' in done, false);
  assert.equal(done.items[0].result, 'cleaning');
  assert.equal((await admin.releaseStatus(done.id)).settled, true);
  assert.equal((await admin.tokens())[0].kind, 'devices');
  assert.equal((await admin.revoke({ unused_for: '90d' })).confirmationNeeded, true);
  assert.equal((await admin.revoke({ unused_for: '90d', yes: true })).revoked[0].id, 't1');
  await assert.rejects(admin.drain('nobody'), error => error.status === 404 && error.code === 'not_found');

  const before = asked.length;
  // Nothing that could mean more than was meant is sent.
  for (const wrong of [{}, { host: undefined }, { run: undefined, all: true }, { all: false }, { holds: [] }, { holds: [''] },
    { host: '' }, { host: 'mac-1', run: 'nightly' }, { all: true, extra: 1 }]) {
    await assert.rejects(admin.release(wrong), TypeError, JSON.stringify(wrong));
  }
  await assert.rejects(admin.revoke({ person: undefined, yes: true }), TypeError);
  for (const name of ['', '.', '..']) await assert.rejects(admin.drain(name), TypeError);
  await assert.rejects(admin.releaseStatus('../holds'), TypeError);
  assert.equal(asked.length, before);
});

test("an administrator's events go on behind the last place after a lost connection", async t => {
  const asked = [];
  const entry = (sequence, event) => `id: s:${sequence}\ndata: ${JSON.stringify({ sequence, at: 1, event })}\n\n`;
  const admin = await served(t, (request, _, response) => {
    asked.push([request.url, request.headers['last-event-id']]);
    if (asked.length > 3) {
      response.writeHead(410, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ error: 'The events have expired.', code: 'cursor_expired', retryable: false }));
      return;
    }
    response.writeHead(200, { 'content-type': 'text/event-stream' });
    // The second connection only says how far the hub looked.
    response.end([entry(1, 'host.connected') + ':\n\n', ':\nid: s:7\n\n', entry(8, 'host.disconnected')][asked.length - 1]);
  });
  const seen = [];
  await assert.rejects(async () => {
    for await (const { cursor, entry } of admin.events({ since: '1h', host: 'Studio' })) seen.push([cursor, entry.event]);
  }, error => error.status === 410);
  assert.deepEqual(seen, [['s:1', 'host.connected'], ['s:8', 'host.disconnected']]);
  assert.deepEqual(asked.map(([, last]) => last), [undefined, 's:1', 's:7', 's:8']);
  assert.ok(asked.every(([url]) => url === '/api/v1/admin/events/stream?since=1h&host=Studio'));
  assert.throws(() => admin.events({ since: '1h', after: 's:1' }), TypeError);
});
