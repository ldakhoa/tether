import manifest from '../../codex-plugin/.codex-plugin/plugin.json' with { type: 'json' };
import profile from '../../codex-plugin/skills/preview/scripts/profiles.json' with { type: 'json' };
import lakeside from './lakeside.json' with { type: 'json' };
import assert from 'node:assert/strict';
import { Client, StreamableHTTPClientTransport } from '@modelcontextprotocol/client';

const remote = process.argv.includes('--live');
const url = new URL(remote ? 'https://tethercli.space/mcp' : 'http://127.0.0.1:8794/mcp');
const client = new Client({ name: 'tether-layout-check', version: '0.1.0' });
const transport = new StreamableHTTPClientTransport(url);
const timeout = setTimeout(() => {
  console.error('MCP check did not finish in 55 seconds');
  process.exit(1);
}, 55000);
async function http(body, extra = {}, options = {}) {
  return fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream', ...extra },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(5000),
    ...options,
  });
}
async function rpc(response, id) {
  assert.equal(response.status, 200);
  const mime = response.headers.get('content-type') ?? '';
  let record;
  if (mime.includes('application/json')) record = await response.json();
  else {
    assert.ok(mime.includes('text/event-stream'), mime);
    const messages = (await response.text())
      .replaceAll('\r', '')
      .split('\n\n')
      .map((block) =>
        block
          .split('\n')
          .filter((line) => line.startsWith('data:'))
          .map((line) => line.slice(5).trimStart())
          .join('\n'),
      )
      .filter(Boolean)
      .map((line) => JSON.parse(line));
    record = messages.find((item) => item.id === id);
  }
  assert.equal(record?.jsonrpc, '2.0');
  assert.equal(record?.id, id);
  assert.ok(!record.error, JSON.stringify(record.error));
  return record.result;
}
const call = async (name, args) => {
  const r = await client.callTool({ name, arguments: args });
  assert.ok(!r.isError, JSON.stringify(r.content).slice(0, 160));
  assert.deepEqual(JSON.parse(r.content[0].text), r.structuredContent);
  return r.structuredContent;
};
try {
  await client.connect(transport);
  assert.equal(client.getServerVersion().name, 'tether-preview-layout');
  const { tools } = await client.listTools();
  assert.deepEqual(tools.map((t) => t.name).sort(), ['check_tether_layout', 'get_tether_viewports']);
  for (const t of tools) {
    assert.equal(t.annotations?.readOnlyHint, true);
    assert.equal(t.annotations?.openWorldHint, false);
    assert.equal(t.annotations?.destructiveHint, false);
    assert.equal(t.inputSchema.additionalProperties, false);
    assert.ok(t.outputSchema);
  }
  console.log('Client connected, discovered two read-only tools with input and output schemas.');
  const cases = manifest.extensions['com.openai'].review.test_cases;
  assert.deepEqual(new Set(cases.positive.map((c) => c.tools_triggered)), new Set(tools.map((t) => t.name)));
  const [fold, fit] = await Promise.all([
    call('get_tether_viewports', { device: 'iphone-duo', angles: [180, 30, 20, 30, 40] }),
    call('check_tether_layout', { viewport: 'duo-both', rects: [{ x: 420, y: 14, width: 80, height: 44 }] }),
  ]);
  assert.equal(fold.revision, profile.revision);
  assert.equal(fit.revision, profile.revision);
  assert.deepEqual(
    fold.steps.map((s) => s.display),
    ['inner', 'inner', 'cover', 'cover', 'inner'],
  );
  assert.deepEqual(fit.newlyClipped, [1]);
  assert.equal(fit.reports[1].clipped[0].fitOffset.dx, -34);
  const corrected = await call('check_tether_layout', {
    viewport: 'duo-both',
    rects: [{ x: 420, y: 14, width: 80, height: 44 }],
    coverRects: [{ x: 386, y: 14, width: 80, height: 44 }],
  });
  assert.deepEqual(corrected.newlyClipped, []);
  assert.equal(fit.reports[1].clipped[0].visiblePercent, 57.5);
  assert.deepEqual(
    fold.viewports.map((v) => [v.width, v.height]),
    [
      [951, 669],
      [466, 678],
    ],
  );
  const overlap = await call('check_tether_layout', {
    viewport: 'duo-cover',
    minTarget: 44,
    rects: [
      { x: 10, y: 10, width: 44, height: 44 },
      { x: 44, y: 32, width: 36, height: 36 },
    ],
  });
  assert.deepEqual(overlap.reports[0].overlaps, [{ first: 1, second: 2, width: 10, height: 22 }]);
  assert.deepEqual(overlap.reports[0].undersized, [2]);
  assert.deepEqual(overlap.reports[0].clipped, []);
  const ipad = await call('get_tether_viewports', { device: 'ipad' });
  assert.deepEqual(
    ipad.viewports.map((v) => [v.width, v.height]),
    [
      [820, 1180],
      [1180, 820],
    ],
  );
  console.log('Numeric results for all five proposed positive review scenarios verified.');
  console.log('Duo transitions, 34-unit overflow and adapted cover correction verified.');
  const adaptive = await call('check_tether_layout', lakeside);
  const { coverRects, ...unmoved } = lakeside;
  const noReflow = await call('check_tether_layout', unmoved);
  assert.deepEqual(noReflow.newlyClipped, [2, 3, 4]);
  assert.deepEqual(adaptive.newlyClipped, []);
  assert.equal(adaptive.mode, 'adaptive');
  for (const report of adaptive.reports) {
    assert.deepEqual(report.undersized, [2, 3]);
    assert.deepEqual(report.clipped, []);
    assert.equal(report.overlapCount, 0);
  }
  console.log(
    'Lakeside sample: three would clip if fixed. Four measured visible controls fit both screens, two under 44.',
  );
  if (!remote) {
    for (const args of [
      { viewport: 'duo-both', rects: [] },
      { viewport: 'duo-cover', rects: [{ x: 1, y: 1, width: 5, height: 4 }], source: 'sample' },
      {
        viewport: 'duo-cover',
        rects: [{ x: 1, y: 1, width: 5, height: 4 }],
        coverRects: [{ x: 1, y: 1, width: 4, height: 5 }],
      },
    ]) {
      const invalid = await client.callTool({ name: 'check_tether_layout', arguments: args });
      assert.equal(invalid.isError, true);
    }
    console.log('Malformed bounds, extra data and inconsistent cover inputs rejected.');
    const ping = { jsonrpc: '2.0', method: 'ping', id: 9 };
    assert.equal((await http(ping, { Origin: 'https://unrelated.invalid' })).status, 403);
    assert.equal((await http(ping, { 'Content-Type': 'text/plain' })).status, 415);
    assert.equal((await http({ ...ping, id: 'x'.repeat(33000) })).status, 413);
    assert.equal((await fetch(url)).status, 405);
    assert.equal((await fetch(new URL('/other', url))).status, 404);
    console.log('Origin, type, request size, methods and endpoint checked.');
  }
  for (const protocolVersion of ['2025-03-26', '2025-06-18', '2025-11-25']) {
    const init = await http({
      jsonrpc: '2.0',
      method: 'initialize',
      id: 1,
      params: {
        protocolVersion,
        capabilities: {},
        clientInfo: { name: 'layout-compatibility', version: '1' },
      },
    });
    assert.equal(init.status, 200);
    const val = await rpc(init, 1);
    assert.equal(val.protocolVersion, protocolVersion, JSON.stringify(val).slice(0, 245));
    const protocol = { 'MCP-Protocol-Version': protocolVersion };
    const ready = await http({ jsonrpc: '2.0', method: 'notifications/initialized' }, protocol);
    assert.equal(ready.status, 202);
    const list = await http({ jsonrpc: '2.0', method: 'tools/list', id: 2 }, protocol);
    assert.equal((await rpc(list, 2)).tools.length, 2);
    const tool = await http(
      {
        jsonrpc: '2.0',
        method: 'tools/call',
        id: 3,
        params: {
          name: 'get_tether_viewports',
          arguments: { device: 'iphone-duo' },
        },
      },
      protocol,
    );
    const response = await rpc(tool, 3);
    assert.equal(JSON.parse(response.content[0].text).viewports[1].width, 466);
    assert.equal(tool.headers.get('cache-control'), 'no-store');
    console.log(protocolVersion, 'initialize → initialized → list → call passed.');
  }
} finally {
  clearTimeout(timeout);
  await client.close();
}
