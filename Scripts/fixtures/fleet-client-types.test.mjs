// The Node client's types say what docs/fleet-api.md says the hub sends and takes, and the reads of
// the library, the runs and the history ask for the documented routes. No hub and no build is needed.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { fleetClient } from '../../Fleet/Client/fleet.ts';

const root = new URL('../../', import.meta.url);
const read = path => readFileSync(fileURLToPath(new URL(path, root)), 'utf8');
const source = read('Fleet/Client/fleet.ts').replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, '');
const docs = read('docs/fleet-api.md');

/** The property names of an interface; those of an object written inline are `outer.inner`. */
function members(name) {
  const start = source.match(new RegExp(`interface ${name} \\{`));
  assert.ok(start, `fleet.ts has no interface ${name}`);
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
  const some = [...members('Receipt')].filter(name => /^(creation|retention|deviceDeleted)\b/.test(name));
  const words = text('Shape `Booking`');
  assert.deepEqual(some.filter(name => !words.has(name.split('.').at(-1))), [], 'Receipt, in the text');
  for (const name of ['retention', 'deviceDeleted', 'creation', 'creation.stage', 'creation.ms', 'creation.limitMs',
    'creation.reason', 'creation.device']) assert.ok(some.includes(name), `Receipt lacks ${name}`);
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
