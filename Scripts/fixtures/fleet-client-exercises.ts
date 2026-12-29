// One loopback inventory and command trace for the Node client and both real MCP entry points.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createServer } from 'node:http';
import type { Duplex } from 'node:stream';
import type { TestContext } from 'node:test';
import { acceptAgent, message, readRequests, wsFrame, type Request } from '../../Fleet/Tests/node-fleet-hub.ts';

export const token = 'exercise-device-token';
export const variable = 'synthetic-launch-value';
export const bundle = 'com.example.Notes';
export const runId = '00000000-0000-4000-8000-00000000a001';
export const pins = ['A', 'B'].map(letter => ({ sessionId: letter.repeat(43), revision: 'R'.repeat(43) }));
const devices = pins.map((pin, i) => ({
  ...pin, host: 'Lab', name: 'Phone ' + i, displayName: 'Phone ' + i, busy: false, hidden: false,
  kind: i ? 'emulator' : 'simulator', platform: i ? 'Android' : 'iOS', osVersion: i ? '16' : '18.5', state: 'booted',
}));
const build = { id: 7, platform: 'ios', bundle_id: bundle, bytes: 512 };
const run = { id: runId, status: 'passed', flows: [] };
const actions = new Set([
  'boot_device', 'install_app', 'restart_with_build', 'read_logs', 'clear_app_data', 'launch_app', 'tap', 'swipe',
  'type_text', 'terminate_app',
]);
const replies = new Map([
  ['prepare_flow_network', 'network-ready'], ['prepare_flow_capture', 'capture-ready'], ['resolve_flow_build', bundle],
]);
const tree = (saved: boolean) => JSON.stringify({ screen: { width: 320, height: 480 }, elements: [
  { ref: '@e1', identifier: 'save', label: 'Save', role: 'Button', enabled: true, center: { x: 100, y: 210 } },
  ...(saved ? [{ ref: '@e2', identifier: 'done', label: 'Saved', role: 'StaticText', enabled: true, center: { x: 90, y: 50 } }] : []),
] });

export async function demo(t: TestContext) {
  const trace: (Request & { sessionId: string })[] = [];
  const reads: string[] = [];
  const jobs = new Map<string, { sessionId: string; revision: string; label: string; status: string }>();
  const holds = new Map<string, Duplex>();
  let stall: (() => void) | undefined;
  const stallLaunch = () => new Promise<void>(resolve => { stall = resolve; });
  const server = createServer(async (req, res) => {
    assert(req.headers.authorization === 'Bearer ' + token);
    const path = req.url!.split('?')[0];
    const send = (value: unknown) => res.end(JSON.stringify(value));
    if (req.method === 'GET') reads.push(path);
    switch (path) {
      case '/api/v1/devices': return send({ items: devices });
      case '/api/v1/builds': return send({ items: [build], total: 1 });
      case '/api/v1/builds/7': return send(build);
      case '/api/v1/runs': return send({ items: [run], nextCursor: null, prevCursor: null });
      case '/api/v1/runs/' + runId: return send(run);
    }
    const booking = /^\/api\/v1\/bookings\/([^/]+)(\/cancel)?$/.exec(path);
    if (booking) {
      const [, id, cancel] = booking;
      if (req.method === 'POST') {
        let body = '';
        for await (const chunk of req) body += chunk;
        const job = jobs.get(id);
        if (cancel && job) job.status = 'cancelled';
        else if (!job) {
          const { sessionId, revision, label } = JSON.parse(body);
          if (!pins.some(p => p.sessionId === sessionId && p.revision === revision)) {
            res.statusCode = 409;
            return send({ error: 'Device revision changed.', code: 'changed', retryable: false });
          }
          jobs.set(id, { sessionId, revision, label, status: 'reserved' });
        }
      }
      if (jobs.has(id)) return send(jobs.get(id));
    }
    res.statusCode = 404;
    send({ error: 'Unexpected request.' });
  });
  server.on('upgrade', (req, socket) => {
    assert(req.headers.authorization === 'Bearer ' + token);
    const url = new URL(req.url!, 'http://127.0.0.1');
    const booking = /^\/api\/v1\/bookings\/([^/]+)\/attach$/.exec(url.pathname);
    const sessionId = booking ? url.searchParams.get('sessionId')! : url.pathname.slice('/api/v1/devices/'.length);
    if (!booking) assert.equal(url.pathname, '/api/v1/devices/' + sessionId);
    const revision = url.searchParams.get('revision');
    assert(pins.some(p => p.sessionId === sessionId && p.revision === revision));
    if (booking) {
      const job = jobs.get(booking[1]);
      assert(job && job.status === 'reserved' && job.sessionId === sessionId && job.revision === revision);
      job.status = 'attached';
    }
    assert(!holds.has(sessionId));
    holds.set(sessionId, socket);
    socket.on('close', () => holds.delete(sessionId));
    socket.on('end', () => socket.end());
    let saved = false;
    let installed = false;
    acceptAgent(req, socket);
    const send = (value: unknown) => socket.write(wsFrame(message(value)));
    send({ status: 'ready' });
    readRequests(socket, request => {
      const { tool, arguments: args } = request;
      trace.push({ sessionId, ...request });
      if (tool === 'disconnect_device') {
        send({ status: 'released' });
        return void socket.end();
      }
      if (tool === 'install_app' && args.buildId === 7) installed = true;
      if (tool === 'check_flow' && args.requireInstalled && (!installed || args.buildId !== 7)) {
        return void send({ status: 'failed', message: 'Install the build on this hold first.' });
      }
      if (tool === 'launch_app' && stall) { stall(); stall = undefined; return; }
      if (tool === 'launch_app' && args.environment && sessionId === pins[1].sessionId) {
        return void send({ status: 'failed', message: 'App variables require an iOS simulator.' });
      }
      if (tool === 'screenshot') return void send({ status: 'image', mime: 'image/png', data: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=' });
      if (tool === 'launch_app' || tool === 'clear_app_data') saved = false;
      if (tool === 'tap') saved = true;
      if (tool === 'query_ui_tree') return void send({ status: 'done', text: tree(saved) });
      if (tool === 'check_flow') return void send({ status: 'done', text: args.requireInstalled ? 'build-ready' : 'flow-ready' });
      assert(replies.has(tool) || actions.has(tool), 'Unexpected device operation');
      send({ status: 'done', text: replies.get(tool) ?? 'Completed ' + tool });
    });
  });
  t.after(() => {
    for (const socket of holds.values()) socket.destroy();
    server.closeAllConnections();
    server.close();
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  const address = server.address();
  assert(address && typeof address === 'object');
  const released = (id: string) => once(holds.get(id)!, 'close');
  return { origin: 'http://127.0.0.1:' + address.port, trace, reads, jobs, holds, stallLaunch, released };
}
