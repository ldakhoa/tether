// Checks what the browser page's Network tab copies and saves (Web/src/lib/networkExport.ts) under
// Node, without a browser or a host: header text, body file names, the HAR file and reading
// requests a few at a time. Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-network-export.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import type { NetworkDetail, NetworkEntry } from '../../Web/src/lib/network.ts';
import * as exporting from '../../Web/src/lib/networkExport.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

// MARK: Network

const entry = (id: number, extra: Partial<NetworkEntry> = {}): NetworkEntry => ({
  id, kind: 'http', state: 'complete', error: null, method: 'GET',
  url: `https://api.example.com/items?page=${id}&q=a%20b`, host: 'api.example.com', path: '/items',
  status: 200, httpVersion: 'HTTP/1.1', mediaType: 'application/json', requestBodySize: 0,
  responseBodySize: 11, startedAt: '2026-12-10T10:00:00.000Z', timeToResponseMs: 40, durationMs: 55,
  conditions: null, ...extra,
});

const detail = (base: NetworkEntry, extra: Partial<NetworkDetail> = {}): NetworkDetail => ({
  ...base,
  requestHeaders: [{ name: 'Accept', value: '*/*' }],
  responseHeaders: [{ name: 'Content-Type', value: 'application/json; charset=utf-8' }, { name: 'Location', value: '/next' }],
  requestBody: null,
  responseBody: { size: 11, mediaType: 'application/json', captureTruncated: false, kind: 'text', shownBytes: 11, cut: false, text: '{"ok":true}' },
  requestImage: null,
  responseImage: null,
  curl: null,
  ...extra,
});

check('headers are copied as the Mac copies them', () => {
  const headers = [{ name: 'Accept', value: '*/*' }, { name: 'X-Token', value: 'a: b' }];
  assert.equal(exporting.headerLine(headers[1]), 'X-Token: a: b');
  assert.equal(exporting.headerLines(headers), 'Accept: */*\nX-Token: a: b');
  assert.equal(exporting.headerLines([]), '');
});

check('a saved body is named after its part and type', () => {
  assert.equal(exporting.bodyFileName('response', 'application/json; charset=utf-8'), 'response.json');
  assert.equal(exporting.bodyFileName('response', 'application/problem+json'), 'response.json');
  assert.equal(exporting.bodyFileName('request', 'text/plain'), 'request.txt');
  assert.equal(exporting.bodyFileName('response', 'image/jpeg'), 'response.jpg');
  assert.equal(exporting.bodyFileName('response', 'application/atom+xml'), 'response.xml');
  assert.equal(exporting.bodyFileName('response', 'application/x-unknown'), 'response.bin');
  assert.equal(exporting.bodyFileName('response', null), 'response.bin');
});

check('only bodies the page holds can be saved', () => {
  const text = { size: 11, mediaType: 'application/json', captureTruncated: false, kind: 'text' as const, shownBytes: 11, cut: false, text: '{"ok":true}' };
  assert.deepEqual(exporting.savedBody(text, null), { bytes: '{"ok":true}', type: 'application/json', cut: false });
  assert.equal(exporting.savedBody({ ...text, cut: true }, null)?.cut, true);
  assert.equal(exporting.savedBody({ ...text, kind: 'binary', text: null }, null), null);
  assert.equal(exporting.savedBody({ ...text, kind: 'empty', text: null, size: 0 }, null), null);
  assert.equal(exporting.savedBody(null, null), null);
  const png = new Uint8Array([137, 80, 78, 71]);
  assert.deepEqual(exporting.savedBody({ ...text, kind: 'image', text: null, mediaType: 'image/png' }, { mimeType: 'image/png', data: png }),
    { bytes: png, type: 'image/png', cut: false });
});

check('the HAR file lists the requests shown, oldest first, in the layout Tether exports', () => {
  const first = entry(1);
  const failed = entry(2, { state: 'failed', status: null, error: 'The connection was lost.', durationMs: null, timeToResponseMs: null, responseBodySize: 0 });
  const posted = entry(3, { method: 'POST', requestBodySize: 7, conditions: '3G' });
  const image = entry(4, { mediaType: 'image/png', responseBodySize: 4 });
  const document = exporting.harDocument([
    { entry: posted, detail: detail(posted, {
      requestHeaders: [{ name: 'Content-Type', value: 'text/plain' }],
      requestBody: { size: 7, mediaType: 'text/plain', captureTruncated: false, kind: 'text', shownBytes: 7, cut: false, text: 'hello=1' },
    }) },
    { entry: first, detail: detail(first) },
    { entry: failed, detail: null },
    { entry: image, detail: detail(image, {
      responseBody: { size: 4, mediaType: 'image/png', captureTruncated: false, kind: 'image', shownBytes: 4, cut: false, text: null },
      responseImage: { mimeType: 'image/png', data: new Uint8Array([137, 80, 78, 71]) },
    }) },
  ], '1.0');
  // It survives a round trip through JSON, as the saved file does.
  const har = JSON.parse(JSON.stringify(document)) as { log: { version: string; creator: { name: string }; entries: Array<Record<string, any>> } };
  assert.equal(har.log.version, '1.2');
  assert.equal(har.log.creator.name, 'Tether');
  assert.deepEqual(har.log.entries.map((item) => item._id), [1, 2, 3, 4]);

  const [one, two, three, four] = har.log.entries;
  assert.equal(one.startedDateTime, '2026-12-10T10:00:00.000Z');
  assert.equal(one.time, 55);
  assert.deepEqual(one.timings, { send: 0, wait: 40, receive: 15 });
  assert.deepEqual(one.request.queryString, [{ name: 'page', value: '1' }, { name: 'q', value: 'a b' }]);
  assert.deepEqual(one.request.headers, [{ name: 'Accept', value: '*/*' }]);
  assert.equal(one.request.postData, undefined);
  assert.equal(one.response.status, 200);
  assert.equal(one.response.statusText, 'OK');
  assert.equal(one.response.redirectURL, '/next');
  assert.deepEqual(one.response.content, { size: 11, mimeType: 'application/json; charset=utf-8', text: '{"ok":true}' });
  assert.equal(one._truncated, undefined);

  assert.equal(two._error, 'The connection was lost.');
  assert.equal(two.response.status, 0);
  assert.equal(two.response.bodySize, -1);
  assert.equal(two._truncated, true, 'a request the page could not read again is marked');

  assert.deepEqual(three.request.postData, { mimeType: 'text/plain', text: 'hello=1' });
  assert.equal(three.comment, 'Network conditions applied: 3G');
  assert.equal(three._networkConditions, '3G');

  assert.deepEqual(four.response.content, { size: 4, mimeType: 'application/json; charset=utf-8', text: 'iVBORw==', encoding: 'base64' });
});

check('the HAR file is named after the device', () => {
  assert.equal(exporting.harFileName('Test iPhone'), 'Test iPhone.har');
  assert.equal(exporting.harFileName('A/B'), 'A B.har');
});

check('requests are read a few at a time, and their order is kept', async () => {
  let running = 0;
  let most = 0;
  const results = await exporting.mapLimit([5, 1, 4, 2, 3], 2, async (value) => {
    running += 1;
    most = Math.max(most, running);
    await new Promise((resolve) => setTimeout(resolve, value));
    running -= 1;
    return value * 10;
  });
  assert.deepEqual(results, [50, 10, 40, 20, 30]);
  assert.equal(most, 2);
  assert.deepEqual(await exporting.mapLimit([], 4, async () => 1), []);
});

let failures = 0;
for (const { name, body: run } of checks) {
  try {
    await run();
    console.log(`ok   ${name}`);
  } catch (error) {
    failures += 1;
    console.log(`FAIL ${name}\n     ${(error as Error).stack?.split('\n').join('\n     ')}`);
  }
}
console.log(`${checks.length - failures} of ${checks.length} checks passed`);
process.exit(failures ? 1 : 0);
