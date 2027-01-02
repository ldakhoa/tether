// node Scripts/fixtures/fleet-client-exercises.mjs /path/to/tether-fleet [/path/to/tether]
// Each process has a new home, a synthetic token and a loopback device. No local host or agent is needed.
import assert from 'node:assert/strict';
import { execFile, spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { bundle, demo, pins, runId, token, variable } from './fleet-client-exercises.ts';

const device = '--allow-devices';
const optIn = {
  '--allow-screenshots': 'screenshot',
  '--allow-installs': 'install_app',
  '--allow-clear-state': 'capture_flow',
  '--allow-logs': 'device_logs',
};
const profiles = { reports: [], control: [device], expanded: [device, ...Object.keys(optIn)] };
const sessionId = pins[0].sessionId;
const launch = { bundle_id: bundle, environment: { QA_MODE: variable } };
const clear = 'version: 1\nsteps:\n  - clear_state: ' + bundle + '\n  - launch: ' + bundle + '\n  - visible: Save\n';

const containsPrivateValue = text => text.includes(token) || text.includes(variable);
const privateMessage = 'A private value appeared in the output.';

function privateOutput(line) {
  assert(!containsPrivateValue(line), privateMessage);
}

// Register before the handshake. A child's close event follows both exit and the last
// bytes on its pipes. Keep only enough of each stream to catch a value split across writes.
export function watchMcpExit(child, deadline = 5000) {
  const closed = new Promise(resolve => child.once('close', resolve));
  let failed = false;
  let leaked = false;
  const overlap = Math.max(token.length, variable.length) - 1;
  for (const stream of [child.stdout, child.stderr]) {
    let tail = '';
    stream.on('data', bytes => {
      const text = tail + bytes.toString();
      leaked ||= containsPrivateValue(text);
      tail = text.slice(-overlap);
    });
  }
  for (const stream of [child, child.stdin, child.stdout, child.stderr]) {
    stream.on('error', () => { failed = true; });
  }
  return async () => {
    let timer;
    try {
      assert(child.exitCode === null && child.signalCode === null, 'MCP exited before EOF.');
      child.stdin.end();
      const code = await Promise.race([closed, new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('MCP exit deadline expired after EOF.')), deadline);
      })]);
      assert(!leaked, privateMessage);
      assert(!failed, 'MCP process or pipe failed.');
      assert.equal(code, 0, 'MCP did not exit successfully.');
    } finally {
      clearTimeout(timer);
      if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
      for (const stream of [child.stdin, child.stdout, child.stderr]) stream.destroy();
      // Give a killed child time to exit before its temporary home goes away.
      if (child.exitCode === null && child.signalCode === null) {
        await Promise.race([closed, new Promise(resolve => { timer = setTimeout(resolve, 1000); })]);
        clearTimeout(timer);
      }
    }
  };
}

async function start(t, binary, origin, flags) {
  const cwd = mkdtempSync(join(tmpdir(), 'fleet-client-'));
  let stop;
  t.after(async () => {
    try { await stop?.(); } finally { rmSync(cwd, { recursive: true, force: true }); }
  });
  const env = { HOME: cwd, TETHER_HUB_API_TOKEN: token, TETHER_MCP_NO_LAUNCH: '1' };
  const command = basename(binary) === 'tether' ? ['mcp', 'fleet', origin] : ['mcp', '--hub', origin];
  const child = spawn(binary, [...command, ...flags], { cwd, env });
  stop = watchMcpExit(child);
  const output = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let id = 0;
  function send(method, params, notify = false) {
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...(notify ? {} : { id: ++id }), method, params }) + '\n');
  }
  async function read() {
    const { value, done } = await output.next();
    assert(!done, 'The MCP process exited without answering.');
    privateOutput(value);
    return JSON.parse(value);
  }
  async function ask(method, params) {
    send(method, params);
    const reply = await read();
    assert.equal(reply.id, id);
    return reply;
  }
  const call = (name, args) => ask('tools/call', { name, arguments: args });
  async function ok(name, args = {}) {
    const { result, error } = await call(name, args);
    assert(!error && !result.isError, 'Expected ' + name + ' to succeed.');
    return result.content[0];
  }
  async function denied(name, args) {
    const reply = await call(name, args);
    assert.equal(reply.error?.code, -32602, name);
  }
  async function refused(name, args, reason) {
    const { result } = await call(name, args);
    assert.equal(result.isError, true, name);
    assert.match(result.content[0].text, reason);
  }
  async function cancelLaunch(sessionId) {
    send('tools/call', { name: 'launch_app', arguments: { sessionId, bundle_id: bundle, wait_seconds: 1 },
      _meta: { progressToken: 'launch' } });
    const { method, params } = await read();
    assert.equal(method, 'notifications/progress');
    assert.equal(params.progressToken, 'launch');
    assert(params.progress > 0);
    send('notifications/cancelled', { requestId: id, reason: 'Stop this launch.' }, true);
  }
  const init = await ask('initialize', {
    protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'fixture', version: '1' },
  });
  assert.equal(init.result.serverInfo.name, 'tether-fleet');
  send('notifications/initialized', {}, true);
  const tools = new Set((await ask('tools/list', {})).result.tools.map(tool => tool.name));
  for (const [flag, tool] of Object.entries(optIn)) assert.equal(tools.has(tool), flags.includes(flag), tool);
  assert.equal(tools.has('restart_with_build'), flags.includes('--allow-installs') && flags.includes('--allow-clear-state'));
  assert.equal(tools.has('connect_device'), flags.includes(device));
  assert(!tools.has('run_goal'));
  return { ok, denied, refused, cancelLaunch, cwd, env };
}

async function exercise(t, binary, flags) {
  const hub = await demo(t);
  const { ok, denied, refused, cancelLaunch, cwd, env } = await start(t, binary, hub.origin, flags);
  const calls = () => hub.trace.map(row => row.tool);
  const steps = async (name, args = {}) => (await ok(name, { sessionId, ...args })).text;
  const expanded = flags.includes('--allow-clear-state');

  const guide = (await ok('get_testing_guide')).text;
  assert.match(guide, /list_builds/);
  assert(guide.includes(basename(binary) + ' flow check'));
  if (basename(binary) === 'tether-fleet') {
    const printed = spawnSync(binary, ['instructions', 'testing', '--json'], { cwd, env, timeout: 5000, encoding: 'utf8' });
    privateOutput(printed.stdout + printed.stderr);
    assert.equal(printed.status, 0);
    assert(guide.includes(JSON.parse(printed.stdout).text.trim()));
  }
  assert.match((await ok('get_testing_guide', { topic: 'migration' })).text, /flow import/);
  assert.equal(JSON.parse((await ok('list_builds')).text).items[0].id, 7);
  assert.equal(JSON.parse((await ok('list_runs')).text).items[0].id, runId);
  assert.equal(JSON.parse((await ok('get_run', { id: runId })).text).status, 'passed');
  for (const path of ['/api/v1/builds', '/api/v1/runs', '/api/v1/runs/' + runId]) assert(hub.reads.includes(path));
  await denied('run_goal', { sessionId, goal: 'Find Save', max_steps: 2 });
  if (!flags.includes(device)) {
    await denied('list_devices', {});
    await denied('connect_device', pins[0]);
    assert(!hub.reads.includes('/api/v1/devices'));
    assert.equal(hub.holds.size, 0);
    writeFileSync(join(cwd, 'source.yaml'), '- assertVisible: Save\n');
    const preview = spawnSync(binary, ['flow', 'import', '--from', 'maestro', 'source.yaml', '--preview', '--json'],
      { cwd, env, timeout: 5000, encoding: 'utf8' });
    privateOutput(preview.stdout + preview.stderr);
    assert.equal(preview.status, 0);
    assert.deepEqual(JSON.parse(preview.stdout).flows[0].assertions, { converted: 1, source: 1 });
    assert(!existsSync(join(cwd, '.tether')));
    return;
  }
  const inventory = JSON.parse((await ok('list_devices')).text);
  assert.equal(inventory.items[0].revision, pins[0].revision);
  assert.equal(JSON.parse((await ok('connect_device', pins[0])).text).sessionId, sessionId);
  assert(hub.holds.has(sessionId));
  assert.match(await steps('boot_device'), /Completed/);
  if (expanded) {
    await steps('install_app', { buildId: 7 });
    await steps('device_logs', { action: 'read', last_seconds: 60 });
    const image = await ok('screenshot', { sessionId });
    assert.equal(image.mimeType, 'image/png');
    assert.equal(Buffer.from(image.data, 'base64').length, 68);
    assert.deepEqual(calls(), ['boot_device', 'install_app', 'read_logs', 'screenshot']);
    assert.equal(hub.trace[1].arguments.buildId, 7);
    await steps('restart_with_build', { buildId: 7 });
    assert.equal(hub.trace.at(-1).tool, 'restart_with_build');
  } else {
    await denied('install_app', { sessionId, buildId: 7 });
    await denied('device_logs', { sessionId, action: 'read' });
    await denied('screenshot', { sessionId });
    assert.deepEqual(calls(), ['boot_device']);
  }
  await steps('launch_app', launch);
  const sent = hub.trace.at(-1).arguments;
  assert(sent.environment.QA_MODE === variable && sent.terminate_running === true);
  await denied('launch_app', { sessionId, bundle_id: bundle, environment: { OTHER: variable } });
  await denied('type_text', { sessionId, text: 'x'.repeat(65536) });
  assert.match(await steps('query_ui_tree'), /Save/);
  await steps('tap', { text: 'Save' });
  assert.deepEqual(hub.trace.at(-1).arguments, { ref: '@e1' });
  await refused('tap', { sessionId, text: 'Missing' }, /No tap was sent/);
  await steps('swipe', { from_x: 100, from_y: 240, to_x: 100, to_y: 40 });
  await steps('type_text', { text: 'draft' });
  await steps('terminate_app', { bundle_id: bundle });
  assert.deepEqual(calls().slice(-8), ['launch_app', 'query_ui_tree', 'query_ui_tree', 'tap', 'query_ui_tree',
    'swipe', 'type_text', 'terminate_app']);
  const simple = 'version: 1\nsteps:\n  - visible: Save\n';
  assert.equal(JSON.parse(await steps('run_flow', { yaml: simple })).status, 'passed');
  if (expanded) {
    assert.equal(JSON.parse(await steps('run_flow', { yaml: clear })).status, 'passed');
    assert.deepEqual(calls().slice(-5), ['check_flow', 'prepare_flow_capture', 'clear_app_data', 'launch_app', 'query_ui_tree']);
  } else {
    await refused('run_flow', { sessionId, yaml: clear }, /allow-clear-state/);
    assert(!calls().includes('clear_app_data'));
  }
  assert(JSON.parse(await steps('connect_device', { capture: true })).capture);
  await refused('launch_app', { sessionId, ...launch }, /End capture/);
  if (!expanded) {
    await refused('launch_app', { sessionId, buildId: 7 }, /install/i);
  }
  await steps('launch_app', expanded ? { buildId: 7 } : { bundle_id: bundle });
  await steps('tap', { text: 'save' });
  const captured = JSON.parse(await steps('list_captured_steps'));
  assert.equal(captured.count, 2);
  const candidate = captured.steps[1].candidates.find(c => !c.before && c.selector.label === 'Saved');
  assert(candidate);
  const expect = [{ step: 2, candidate: candidate.number }];
  if (expanded) {
    const before = hub.trace.length;
    const result = JSON.parse(await steps('capture_flow', { expect }));
    assert.equal(result.verified, true);
    assert.match(result.yaml, /label: Saved/);
    assert.deepEqual(calls().slice(before).filter(c => ['clear_app_data', 'launch_app', 'tap'].includes(c)),
      ['clear_app_data', 'launch_app', 'tap', 'clear_app_data', 'launch_app', 'tap']);
  } else {
    await denied('capture_flow', { sessionId, expect });
    assert(!calls().includes('clear_app_data'));
  }
  await steps('connect_device', { capture: false });
  const closed = hub.released(sessionId);
  await steps('disconnect_device');
  await closed;
  await refused('disconnect_device', { sessionId }, /connect_device/);
  assert.equal(calls().filter(c => c === 'disconnect_device').length, 1);
  if (expanded) {
    const other = pins[1].sessionId;
    await ok('connect_device', pins[1]);
    await refused('launch_app', { sessionId: other, ...launch }, /iOS simulator/);
    const dispatched = hub.stallLaunch();
    const released = hub.released(other);
    await Promise.all([cancelLaunch(other), dispatched, released]);
    await refused('query_ui_tree', { sessionId: other }, /connect_device/);
    assert.deepEqual(hub.trace.filter(row => row.sessionId === other).map(row => row.tool), ['launch_app', 'launch_app']);
  }
  assert.equal(hub.holds.size, 0);
}

// Each switch must work on its own. A combined profile could hide two swapped permissions.
async function isolated(t, binary, flag) {
  const hub = await demo(t);
  const { ok, denied, refused } = await start(t, binary, hub.origin, [device, flag]);
  await ok('connect_device', pins[0]);
  for (const [name, fields] of [['screenshot', {}], ['install_app', { buildId: 7 }], ['device_logs', { action: 'read' }]]) {
    const call = optIn[flag] === name ? ok : denied;
    await call(name, { sessionId, ...fields });
  }
  await denied('restart_with_build', { sessionId, buildId: 7 });
  if (flag === '--allow-clear-state') {
    assert.equal(JSON.parse((await ok('run_flow', { sessionId, yaml: clear })).text).status, 'passed');
    assert(hub.trace.some(request => request.tool === 'clear_app_data'));
  } else {
    await denied('capture_flow', { sessionId });
    await refused('run_flow', { sessionId, yaml: clear }, /allow-clear-state/);
    assert.deepEqual(hub.trace.map(r => r.tool), [flag === '--allow-logs' ? 'read_logs' : optIn[flag]]);
  }
  await ok('disconnect_device', { sessionId });
}

// The standalone guide uses a named, cross-command hold. Keep its socket path short on macOS.
async function commands(t, binary) {
  const hub = await demo(t);
  const cwd = mkdtempSync(join('/tmp', 'fc-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { HOME: cwd, XDG_STATE_HOME: cwd, TETHER_HUB_URL: hub.origin, TETHER_HUB_API_TOKEN: token };
  async function command(args, code = 0, group = 'device') {
    const { status, text } = await new Promise(resolve => {
      execFile(binary, [group, ...args], { cwd, env, timeout: 5000 }, (err, stdout, stderr) => {
        resolve({ status: err ? err.code : 0, text: stdout + stderr });
      });
    });
    privateOutput(text);
    assert.equal(status, code, group + ' ' + args[0]);
    return text;
  }
  for (const [group, expected] of [['builds', bundle], ['runs', runId], ['devices', sessionId]]) {
    const listed = await command(['list', '--json'], 0, group);
    assert(listed.includes(expected));
  }
  writeFileSync(join(cwd, 'check.yaml'), clear);
  try {
    await command(['connect', 'notes', '--session', sessionId, '--revision', pins[0].revision,
      ...Object.keys(optIn), '--lease-seconds', '60']);
    await command(['boot']);
    await command(['install', '7']);
    await command(['launch', bundle, '--env', 'APP_MODE=' + variable]);
    assert(hub.trace.at(-1).arguments.environment.APP_MODE === variable);
    assert.match(await command(['elements']), /Save/);
    await command(['tap', 'Save']);
    assert.deepEqual(hub.trace.at(-1).arguments, { ref: '@e1' });
    assert.match(await command(['tap', 'Missing'], 1), /No tap was sent/);
    await command(['swipe', '--from', '100,240', '--to', '100,40']);
    await command(['type', 'draft']);
    await command(['screenshot', 'screen.png']);
    assert.equal(statSync(join(cwd, 'screen.png')).size, 68);
    await command(['logs', '--last', '60']);
    await command(['terminate', bundle]);
    assert.match(await command(['flow', 'check.yaml']), /passed/);
  } finally {
    await command(['disconnect', 'notes']);
  }
  assert.match(await command(['disconnect', 'notes']), /already ended/);
  assert.deepEqual(hub.trace.map(r => r.tool), [
    'boot_device', 'install_app', 'launch_app', 'query_ui_tree', 'query_ui_tree', 'tap', 'query_ui_tree', 'swipe',
    'type_text', 'screenshot', 'read_logs', 'terminate_app', 'check_flow', 'prepare_flow_capture', 'clear_app_data',
    'launch_app', 'query_ui_tree', 'disconnect_device',
  ]);
}

if (import.meta.main ?? (process.argv[1] && realpathSync(process.argv[1]) === import.meta.filename)) {
  assert(process.argv[2], 'Supply the path to a built tether or tether-fleet binary.');
  for (const executable of process.argv.slice(2)) {
    const binary = resolve(executable);
    if (basename(binary) === 'tether-fleet') {
      test('standalone device commands', { timeout: 30000 }, t => commands(t, binary));
    }
    for (const flag of Object.keys(optIn)) {
      test(basename(binary) + ' with only device control and ' + flag, { timeout: 10000 }, t => isolated(t, binary, flag));
    }
    for (const [name, flags] of Object.entries(profiles)) {
      test(basename(binary) + ' MCP ' + name, { timeout: 20000 }, t => exercise(t, binary, flags));
    }
  }
}
