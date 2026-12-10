// Checks the logic of the browser page's Network tab (Web/src/lib/network.ts) under Node, without
// a browser or a host: reading the `network_*` tools' JSON, keeping the list in step with a
// capture, filtering it as the Mac does, and the text for sizes, durations, statuses and bodies.
// Run from the repository root:
//
//   node Packages/TetherRemote/Tests/Web/web-network.test.ts
//
// Prints one line per check and exits non-zero on a failure.

import assert from 'node:assert/strict';
import * as network from '../../Web/src/lib/network.ts';

const checks: Array<{ name: string; body: () => void | Promise<void> }> = [];
const check = (name: string, body: () => void | Promise<void>) => checks.push({ name, body });

/** A tool reply as the page's protocol module hands it over. */
const reply = (value: unknown, extra = {}) => ({
  type: 'tool' as const,
  text: typeof value === 'string' ? value : JSON.stringify(value),
  images: [],
  isError: false,
  truncated: false,
  ...extra,
});

/** One request in the shape `network_requests` writes with `format: "json"`. */
const entry = (id: number, fields: Record<string, unknown> = {}) => ({
  id,
  kind: 'http',
  state: 'completed',
  error: null,
  method: 'GET',
  url: `https://api.example.com/v1/items/${id}?page=2`,
  host: 'api.example.com',
  path: `/v1/items/${id}?page=2`,
  status: 200,
  httpVersion: 'HTTP/1.1',
  mediaType: 'application/json',
  requestBodySize: 0,
  responseBodySize: 512,
  startedAt: '2026-01-31T09:30:00.000Z',
  timeToResponseMs: 40,
  durationMs: 85,
  conditions: null,
  ...fields,
});

const page = (requests: unknown[], fields: Record<string, unknown> = {}) => reply({
  now: '2026-01-31T09:30:05.000Z',
  recorded: requests.length,
  oldestId: requests.length ? (requests[0] as { id: number }).id : null,
  newestId: requests.length ? (requests.at(-1) as { id: number }).id : null,
  matching: requests.length,
  capturing: true,
  requests,
  ...fields,
});

const read = (requests: unknown[], fields: Record<string, unknown> = {}) => network.parseNetworkPage(page(requests, fields));

// MARK: Reading

check('reads the capture status', () => {
  const status = network.parseNetworkStatus(reply({
    capturing: true, routing: 'automatic', android: false, proxyHost: null, proxyPort: 9090,
    certificateUrl: null, certificateTrust: 'trusted', seenTraffic: false, downloadedCertificate: false,
    certificateStep: null,
    conditions: { label: '3G', latencyMs: 300, downloadKbps: 780, uploadKbps: 330, failurePercent: 0, offline: false, hosts: [], summary: '300 ms · ↓ 780 kbit/s · ↑ 330 kbit/s' },
    presets: [{ id: 'wifi', title: 'Wi-Fi' }, { id: '3g', title: '3G' }, { bad: true }],
    recorded: 4,
    text: 'Capturing on Test iPhone.',
  }));
  assert.equal(status.capturing, true);
  assert.equal(status.certificateTrust, 'trusted');
  assert.equal(status.conditions?.label, '3G');
  assert.equal(status.conditions?.downloadKbps, 780);
  assert.deepEqual(status.presets.map((p) => p.id), ['wifi', '3g']);
  assert.equal(status.recorded, 4);
  assert.throws(() => network.parseNetworkStatus(reply({ recorded: 1 })), /cannot read/);
  assert.throws(() => network.parseNetworkStatus(reply('Capturing on Test iPhone.')), /cannot read/);
});

check('reads a page of requests and skips entries it cannot read', () => {
  const list = read([entry(1), { id: 'two' }, entry(3, { kind: 'tunnel', path: '', status: null, method: 'CONNECT' })]);
  assert.equal(list.requests.length, 2);
  assert.equal(list.requests[1].kind, 'tunnel');
  assert.equal(list.capturing, true);
  assert.equal(list.now, '2026-01-31T09:30:05.000Z');
  assert.throws(() => network.parseNetworkPage(reply({ requests: [] })), /cannot read/);
});

check('reads a request with headers, bodies, curl and its image', () => {
  const png = new Uint8Array([137, 80, 78, 71]);
  const detail = network.parseNetworkDetail(reply({
    ...entry(7, { mediaType: 'image/png' }),
    requestHeaders: [{ name: 'Accept', value: '*/*' }, { name: 1 }],
    responseHeaders: [{ name: 'Content-Type', value: 'image/png' }],
    requestBody: null,
    responseBody: { size: 4, mediaType: 'image/png', captureTruncated: false, kind: 'image', shownBytes: 0, cut: false, text: null },
    responseBodyImage: 0,
    curl: "curl 'https://api.example.com/v1/items/7?page=2'",
  }, { images: [{ mimeType: 'image/png', data: png }] }));
  assert.equal(detail.id, 7);
  assert.deepEqual(detail.requestHeaders, [{ name: 'Accept', value: '*/*' }]);
  assert.equal(detail.requestBody, null);
  assert.equal(detail.responseBody?.kind, 'image');
  assert.equal(detail.responseImage?.data, png);
  assert.equal(detail.requestImage, null);
  assert.match(detail.curl ?? '', /^curl /);
  const bare = network.parseNetworkDetail(reply(entry(8)));
  assert.equal(bare.responseBody, undefined, 'a body not asked for stays undefined');
});

check('a refusal says whether capture is off or not offered here', () => {
  assert.equal(network.networkUnavailable('Network capture in the browser is turned off on the Mac (Settings > Remote > Allow Network Capture in the Browser).'), 'off');
  assert.equal(network.networkUnavailable('Network capture in the browser is off on this host. Restart it with `tether serve --browser-network-capture` to turn it on.'), 'off-standalone');
  assert.equal(network.networkUnavailable('network_status is not one of the tools this host offers.'), 'unsupported');
  assert.equal(network.networkUnavailable('network_status is not available in this Tether.'), 'unsupported');
  assert.equal(network.networkUnavailable('No device is booted.'), null);
});

// MARK: Following the capture

check('a poll asks for what changed since a little before the last read', () => {
  assert.deepEqual(network.changesSince('2026-01-31T09:30:05.000Z'), {
    format: 'json', changed_after: '2026-01-31T09:30:03.000Z', limit: network.NETWORK_PAGE_LIMIT,
  });
});

check('merging keeps unchanged rows and returns the same list when nothing changed', () => {
  const first = read([entry(1), entry(2, { state: 'pending', status: null, durationMs: null })]).requests;
  const again = read([entry(1), entry(2, { state: 'pending', status: null, durationMs: null })]).requests;
  assert.equal(network.mergeRequests(first, again, 1), first, 'nothing changed');
  const update = read([entry(2), entry(3)]).requests;
  const merged = network.mergeRequests(first, update, 1);
  assert.deepEqual(merged.map((r) => r.id), [1, 2, 3]);
  assert.equal(merged[0], first[0], 'the row that did not change keeps its object');
  assert.notEqual(merged[1], first[1]);
  assert.equal(merged[1].status, 200);
});

check('merging drops what the host no longer keeps and keeps at most the newest 2000', () => {
  const list = read([entry(1), entry(2), entry(3)]).requests;
  assert.deepEqual(network.mergeRequests(list, [], 3).map((r) => r.id), [3]);
  const many = Array.from({ length: network.NETWORK_KEEP + 5 }, (_, i) => read([entry(i + 1)]).requests[0]);
  const kept = network.mergeRequests([], many, null);
  assert.equal(kept.length, network.NETWORK_KEEP);
  assert.equal(kept[0].id, 6);
});

check('reading the list again keeps the rows that did not change', () => {
  const first = read([entry(1), entry(2, { state: 'pending', status: null })]).requests;
  assert.equal(network.replaceRequests(first, read([entry(1), entry(2, { state: 'pending', status: null })]).requests), first);
  const next = network.replaceRequests(first, read([entry(2), entry(3)]).requests);
  assert.deepEqual(next.map((r) => r.id), [2, 3]);
  assert.notEqual(next[0], first[1]);
});

check('a poll after Clear, or with more changes than one answer, reads the list again', () => {
  const list = read([entry(4), entry(5)]).requests;
  assert.equal(network.needsFullReload(list, read([], { recorded: 0 })), true, 'cleared');
  assert.equal(network.needsFullReload([], read([], { recorded: 0 })), false, 'already empty');
  assert.equal(network.needsFullReload(list, read([entry(5)], { matching: 250, recorded: 300 })), true, 'too many changed');
  assert.equal(network.needsFullReload(list, read([entry(1)], { recorded: 1, newestId: 1 })), true, 'ids started again');
  assert.equal(network.needsFullReload(list, read([entry(6)], { recorded: 3, newestId: 6, oldestId: 4 })), false);
});

// MARK: Filtering

check('the filter matches URL, host, method and status as the Mac does', () => {
  const [ok, missing, posted] = read([
    entry(1),
    entry(2, { status: 404, url: 'https://cdn.example.net/a.png', host: 'cdn.example.net' }),
    entry(3, { method: 'POST', status: 201 }),
  ]).requests;
  const all = [ok, missing, posted];
  assert.deepEqual(network.filterRequests(all, 'CDN', false).map((r) => r.id), [2]);
  assert.deepEqual(network.filterRequests(all, 'post', false).map((r) => r.id), [3]);
  assert.deepEqual(network.filterRequests(all, 'po', false).map((r) => r.id), [], 'the method must match whole');
  assert.deepEqual(network.filterRequests(all, '4', false).map((r) => r.id), [2]);
  assert.deepEqual(network.filterRequests(all, '/items/', false).map((r) => r.id), [1, 3]);
  assert.equal(network.filterRequests(all, '  ', false), all, 'no filter returns the list as is');
});

check('Errors Only shows failures and statuses of 400 and above', () => {
  const all = read([
    entry(1),
    entry(2, { status: 404 }),
    entry(3, { state: 'failed', status: null, error: 'Connection refused' }),
    entry(4, { status: 503 }),
    entry(5, { status: 302 }),
  ]).requests;
  assert.deepEqual(network.filterRequests(all, '', true).map((r) => r.id), [2, 3, 4]);
  assert.deepEqual(network.filterRequests(all, '50', true).map((r) => r.id), [4]);
});

// MARK: Text

check('sizes and durations read as on the Mac', () => {
  assert.equal(network.formatBytes(0), '0 B');
  assert.equal(network.formatBytes(999), '999 B');
  assert.equal(network.formatBytes(1000), '1 KB');
  assert.equal(network.formatBytes(4_200), '4.2 KB');
  assert.equal(network.formatBytes(181_234), '181 KB');
  assert.equal(network.formatBytes(1_300_000), '1.3 MB');
  assert.equal(network.formatDurationMs(85), '85 ms');
  assert.equal(network.formatDurationMs(1_240), '1.24 s');
  assert.equal(network.formatDurationMs(12_500), '12.5 s');
  assert.equal(network.formatDurationMs(125_000), '2 min 5 s');
});

check('statuses have a reason and a tint', () => {
  const [ok, missing, failed, pending, tunnel, server, moved] = read([
    entry(1),
    entry(2, { status: 404 }),
    entry(3, { state: 'failed', status: null }),
    entry(4, { state: 'pending', status: null }),
    entry(5, { kind: 'tunnel', status: null }),
    entry(6, { status: 503 }),
    entry(7, { status: 304 }),
  ]).requests;
  assert.equal(network.statusDescription(ok), '200 OK');
  assert.equal(network.statusDescription(missing), '404 Not Found');
  assert.equal(network.statusDescription(failed), 'Failed');
  assert.equal(network.statusDescription(pending), 'Pending');
  assert.equal(network.statusDescription(tunnel), 'Encrypted, not read');
  assert.deepEqual([ok, failed, pending, tunnel].map(network.rowStatus), ['200', 'Failed', 'Pending', 'Not decrypted']);
  assert.deepEqual([ok, missing, failed, pending, tunnel, server, moved].map(network.statusTone),
    ['success', 'warning', 'error', 'pending', 'tunnel', 'error', 'redirect']);
});

check('media types get a short label and queries are decoded', () => {
  assert.equal(network.typeLabel('application/json'), 'json');
  assert.equal(network.typeLabel('application/problem+json'), 'json');
  assert.equal(network.typeLabel('image/png'), 'png');
  assert.equal(network.typeLabel('application/x-www-form-urlencoded'), 'www-form-urlencoded');
  assert.equal(network.typeLabel(null), '');
  assert.deepEqual(network.queryItems('https://example.com/search?q=caf%C3%A9+au+lait&flag&x=1#top'), [
    { name: 'q', value: 'café au lait' }, { name: 'flag', value: '' }, { name: 'x', value: '1' },
  ]);
  assert.deepEqual(network.queryItems('https://example.com/'), []);
  assert.deepEqual(network.queryItems('https://example.com/?bad=%E0%A4%A'), [{ name: 'bad', value: '%E0%A4%A' }]);
});

// MARK: Bodies

const body = (fields: Record<string, unknown>) => ({
  size: 0, mediaType: null, captureTruncated: false, kind: 'empty' as const, shownBytes: 0, cut: false, text: null, ...fields,
});

check('JSON bodies are indented with sorted keys; cut ones are shown as text with a note', () => {
  const whole = network.bodyView(body({ size: 15, mediaType: 'application/json', kind: 'text', shownBytes: 15, text: '{"b":1,"a":[2]}' }), null, 'response', 'completed');
  assert.equal(whole.kind, 'json');
  assert.equal((whole as { text: string }).text, '{\n  "a": [\n    2\n  ],\n  "b": 1\n}');
  const cut = network.bodyView(body({ size: 180_000, mediaType: 'application/json', kind: 'text', shownBytes: 65_536, cut: true, text: '{"items":[' }), null, 'response', 'completed');
  assert.equal(cut.kind, 'text');
  assert.deepEqual((cut as { notes: string[] }).notes, ['Showing the first 65.5 KB of 180 KB.']);
  assert.equal(network.canReadMore(body({ kind: 'text', cut: true }), network.BODY_FIRST_BYTES), true);
  assert.equal(network.canReadMore(body({ kind: 'text', cut: true }), network.BODY_MAX_BYTES), false);
  const notJSON = network.bodyView(body({ size: 5, mediaType: 'application/json', kind: 'text', shownBytes: 5, text: 'oops{' }), null, 'response', 'completed');
  assert.equal(notJSON.kind, 'text');
});

check('missing, binary, image and capture-truncated bodies say what they are', () => {
  assert.deepEqual(network.bodyView(undefined, null, 'response', 'pending'), { kind: 'none', text: 'Waiting for the response…' });
  assert.deepEqual(network.bodyView(null, null, 'response', 'failed'), { kind: 'none', text: 'No response' });
  assert.deepEqual(network.bodyView(null, null, 'request', 'completed'), { kind: 'none', text: 'No body' });
  assert.deepEqual(network.bodyView(body({}), null, 'response', 'completed'), { kind: 'none', text: 'No body' });
  const binary = network.bodyView(body({ size: 12_345, mediaType: 'font/woff2', kind: 'binary' }), null, 'response', 'completed');
  assert.deepEqual(binary, { kind: 'binary', text: '12,345 bytes of font/woff2', notes: [] });
  const image = network.bodyView(body({ size: 4, mediaType: 'image/png', kind: 'image' }), { mimeType: 'image/png', data: new Uint8Array(4) }, 'response', 'completed');
  assert.equal(image.kind, 'image');
  const truncated = network.bodyView(body({ size: 2_000_000, mediaType: 'text/plain', kind: 'text', captureTruncated: true, shownBytes: 100, cut: true, text: 'abc' }), null, 'response', 'completed');
  assert.deepEqual((truncated as { notes: string[] }).notes, ['Showing the first 100 B of 2 MB.', 'Only the first 2 MB were captured.']);
});

// MARK: Status bar and conditions

check('the status bar reads as on the Mac', () => {
  const status = network.parseNetworkStatus(reply({ capturing: true, routing: 'automatic', conditions: null, seenTraffic: false }));
  assert.equal(network.captureLabel(status, false, 0), 'Capturing');
  assert.equal(network.captureLabel({ ...status, conditions: { label: '3G' } as network.NetworkConditions }, false, 0), 'Capturing · 3G');
  assert.equal(network.captureLabel(status, true, 0), 'Paused');
  assert.equal(network.captureLabel(status, true, 3), 'Paused · 3 new');
  assert.equal(network.captureLabel({ ...status, capturing: false }, false, 0), 'Not capturing');
  assert.equal(network.countLabel(1, 1, false), '1 request');
  assert.equal(network.countLabel(3, 1_200, true), '3 of 1,200');
  assert.equal(network.showsRelaunchHint(status), true);
  assert.equal(network.showsRelaunchHint({ ...status, seenTraffic: true }), false);
});

check('the conditions pop-up starts from the conditions in force', () => {
  const status = network.parseNetworkStatus(reply({ capturing: true, presets: [{ id: '3g', title: '3G' }] }));
  assert.equal(network.conditionsChoice(status).choice, 'off');
  const withPreset = { ...status, conditions: { label: '3G' } as network.NetworkConditions };
  assert.equal(network.conditionsChoice(withPreset).choice, '3g');
  const custom = network.conditionsChoice({ ...status, conditions: { label: '3G (adjusted)', latencyMs: 500, downloadKbps: null, uploadKbps: 100, failurePercent: 0 } as network.NetworkConditions });
  assert.deepEqual(custom, { choice: 'custom', custom: { latency: '500', download: '', upload: '100', failure: '' } });
});

check('the switch turns on 3G, never the Wi-Fi preset that changes nothing', () => {
  const presets = [{ id: 'wifi', title: 'Wi-Fi' }, { id: 'lte', title: 'Good 4G (LTE)' }, { id: '3g', title: '3G' }];
  assert.equal(network.switchOnChoice(presets), '3g');
  assert.equal(network.switchOnChoice(presets.slice(0, 2)), 'lte');
  assert.equal(network.switchOnChoice([{ id: 'wifi', title: 'Wi-Fi' }]), 'custom');
});

check('conditions take a preset or checked custom values and a hosts list', () => {
  const empty = { latency: '', download: '', upload: '', failure: '' };
  assert.deepEqual(network.conditionsArgs('3g', empty, ''), { preset: '3g' });
  assert.deepEqual(network.conditionsArgs('off', empty, 'api.example.com'), { preset: 'off' }, 'off takes nothing else');
  assert.deepEqual(network.conditionsArgs('custom', { ...empty, latency: '250', failure: '10' }, ' api.example.com, ,cdn.example.net '), {
    latency_ms: 250, failure_percent: 10, hosts: ['api.example.com', 'cdn.example.net'],
  });
  assert.throws(() => network.conditionsArgs('custom', empty, ''), /Enter a latency/);
  assert.throws(() => network.conditionsArgs('custom', { ...empty, latency: '60001' }, ''), /Latency must be a whole number from 0 to 60,000/);
  assert.throws(() => network.conditionsArgs('custom', { ...empty, failure: '2.5' }, ''), /Failure rate/);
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
