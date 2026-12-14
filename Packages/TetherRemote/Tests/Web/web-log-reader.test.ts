import assert from 'node:assert/strict';
import { test } from 'node:test';
import { buildProcess, isFrameworkLog, processOptions, validProcess } from '../../Web/src/lib/logProcess.ts';
import { buildLogWindow, LogReader, logWatchMode } from '../../Web/src/lib/logReader.ts';
import { filterLogs, LOG_LIMIT, LOG_POLL_MS, parseLogLine } from '../../Web/src/lib/tools.ts';
import { RemoteRequestError, type RemoteResult } from '../../Web/src/types.ts';

const note = '… Showing the newest 500 lines, the limit; older ones may exist.';
const first = '2026-12-06T10:42:07.123Z notice Notes Demo[4120] (org.example.notes/app) Started';
const other = '2026-12-06T10:42:07.124Z notice OtherApp[401] (org.example.notes/app) Notes Demo';
const reply = (text: string): RemoteResult => ({ type: 'tool', text, isError: false, truncated: false });
const page = () => Object.assign(new EventTarget(), { visibilityState: 'visible' as DocumentVisibilityState });

function batch(messages: string[], ended = false, time = new Date().toISOString()) {
  const entries = messages.map(message => ({ time, level: 'info', process: message === 'private' ? 'Other' : 'Notes',
    pid: 5, category: null, subsystem: null, message }));
  return reply(JSON.stringify({ entries, omitted: 0, at_limit: false, ended }));
}

test('silent build transitions survive history, framework filters and a different host clock', async () => {
  const history = Promise.withResolvers<RemoteResult>();
  const host = Date.parse('2026-12-06T10:15:03.000Z');
  const event = (event: string, pid: number, process = 'Notes') => ({ event, pid, process, time: new Date(host).toISOString(),
    level: 'notice', message: 'ignored', category: null, subsystem: null });
  const requests: unknown[] = [];
  const pulls = [[event('running', 42)], [event('exited', 42), event('started', 51), event('running', 33, 'Other')], []];
  const reader = new LogReader(async (tool, args) => {
    if (tool === 'read_logs') {
      assert.equal(args?.bundleID, undefined);
      return history.promise;
    }
    requests.push(args?.bundleID);
    if (args?.stop) return reply('{}');
    const entries = pulls.shift();
    if (!entries) return new Promise<RemoteResult>(() => {});
    return reply(JSON.stringify({ host_ms: host, entries, omitted: 0, at_limit: false, ended: false }));
  }, 'error', 60, 'Notes', 'live', 'org.notes');
  const stop = reader.watch(page(), true);
  await new Promise<void>(resolve => setImmediate(resolve));
  history.resolve(batch(['App exited'], false, new Date(host - 1000).toISOString()));
  await new Promise<void>(resolve => setImmediate(resolve));
  const { lines } = reader.getSnapshot();
  assert.deepEqual(lines.map(line => line.note ? null : line.event), [undefined, 'running', 'exited', 'started']);
  assert.deepEqual(filterLogs(lines, 'pid 42').map(line => line.message), ['App running', 'App exited']);
  assert.equal(lines.some(line => isFrameworkLog(line, true) || isFrameworkLog(line, false)), false);
  stop();
  assert.deepEqual(requests, Array(5).fill('org.notes'));
});

test('bad build IDs do not prevent live logs or request a process watch', async () => {
  for (const identifier of [null, '', '../Notes', 'org.notes\n', 'a'.repeat(256)]) {
    const argsSeen: unknown[] = [];
    const reader = new LogReader(async (tool, args) => {
      if (tool === 'read_logs') return batch([]);
      argsSeen.push(args?.bundleID);
      return new Promise<RemoteResult>(() => {});
    }, 'info', 60, 'Notes', 'live', identifier);
    const stop = reader.watch(page(), true);
    stop();
    assert.deepEqual(argsSeen, [undefined, undefined]);
  }
});

test('live batches overlap the initial snapshot once, preserve duplicate events and stop on hide', async () => {
  for (const first of ['history', 'live']) {
    const snapshot = Promise.withResolvers<RemoteResult>();
    const pulls: Array<ReturnType<typeof Promise.withResolvers<RemoteResult>>> = [];
    const tokens: unknown[] = [];
    const stops: unknown[] = [];
    const reader = new LogReader((tool, args) => {
      if (tool === 'read_logs') return snapshot.promise;
      assert.equal(tool, 'watch_app_logs');
      assert.equal(args?.process, 'Notes');
      if (args?.stop) { stops.push(args.watch); return Promise.resolve(reply('{}')); }
      tokens.push(args?.watch);
      const pull = Promise.withResolvers<RemoteResult>();
      pulls.push(pull);
      return pull.promise;
    }, 'info', 60, 'Notes', 'live');
    const document = page();
    const stop = reader.watch(document, true);
    const time = new Date().toISOString();
    const history = () => snapshot.resolve(batch(['same', 'private'], false, time));
    const live = () => pulls[0].resolve(batch(['same', 'same', 'private'], false, time));
    if (first === 'history') history(); else live();
    await Promise.resolve();
    if (first === 'history') live(); else history();
    await Promise.resolve();
    pulls[1].resolve(batch(['same'], false, time));
    await Promise.resolve();
    assert.deepEqual(reader.getSnapshot().lines.map(line => line.message), ['same', 'same', 'same']);
    assert.equal(new Set(tokens).size, 1);
    document.visibilityState = 'hidden';
    document.dispatchEvent(new Event('visibilitychange'));
    pulls[2].resolve(batch(['late']));
    await Promise.resolve();
    assert.equal(reader.getSnapshot().lines.length, 3);
    assert.equal(pulls.length, 3);
    stop();
    assert.deepEqual(stops, [tokens[0]]);
  }
});

test('busy history and live reads recover independently without losing runs or deduplicating later events', async context => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const settle = () => new Promise<void>(resolve => setImmediate(resolve));
  const time = new Date().toISOString();
  const watches: unknown[] = [];
  let reads = 0;
  const reader = new LogReader(async (tool, args) => {
    if (args?.stop) return reply('{}');
    if (tool === 'read_logs') {
      if (++reads === 1) throw new RemoteRequestError('busy', 'Wait');
      return batch(['same'], false, time);
    }
    watches.push(args?.watch);
    if (watches.length % 2 === 0) throw new RemoteRequestError('busy', 'Wait');
    return batch(['same'], false, time);
  }, 'info', 60, 'Notes', 'live');
  const stop = reader.watch(page(), true);
  await settle();
  context.mock.timers.tick(LOG_POLL_MS - 1);
  assert.equal(reads, 1);
  assert.equal(watches.length, 2);
  assert.equal(reader.getSnapshot().lines.length, 1);
  context.mock.timers.tick(1);
  await settle();
  assert.equal(reads, 2);
  assert.equal(watches.length, 4);
  assert.equal(new Set(watches).size, 1);
  assert.deepEqual(reader.getSnapshot().lines.map(line => line.message), ['same', 'same']);
  stop();
  context.mock.timers.tick(LOG_POLL_MS * 2);
  assert.equal(watches.length, 4);
});

test('a refusal cancels retries on either channel even if its message looks like a busy host', async context => {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  for (const refused of ['watch_app_logs', 'read_logs']) {
    const denial = Promise.withResolvers<RemoteResult>();
    let calls = 0;
    let stops = 0;
    const reader = new LogReader(async (tool, args) => {
      if (args?.stop) { stops++; return reply('{}'); }
      calls++;
      if (tool === refused) return denial.promise;
      throw new RemoteRequestError('busy', 'Wait');
    }, 'info', 60, 'Notes', 'live');
    const stop = reader.watch(page(), true);
    await new Promise<void>(resolve => setImmediate(resolve));
    denial.reject(new RemoteRequestError('failed', 'Wait'));
    await new Promise<void>(resolve => setImmediate(resolve));
    context.mock.timers.tick(LOG_POLL_MS * 2);
    assert.equal(calls, 2);
    assert.equal(stops, 1);
    assert.deepEqual(reader.getSnapshot(), { lines: [], status: 'Wait', busy: false });
    stop();
    assert.equal(stops, 1);
  }
});

test('manual refresh starts a new watch after a refusal and rejects late data from the old watch', async () => {
  const old = Promise.withResolvers<RemoteResult>();
  const watches: unknown[] = [];
  let reads = 0;
  const reader = new LogReader(async (tool, args) => {
    if (args?.stop) return reply('{}');
    if (tool === 'read_logs') {
      if (++reads === 1) throw new RemoteRequestError('failed', 'Denied');
      return batch(['fresh']);
    }
    watches.push(args?.watch);
    return watches.length === 1 ? old.promise : new Promise<RemoteResult>(() => {});
  }, 'info', 60, 'Notes', 'live');
  const stop = reader.watch(page(), true);
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(reader.getSnapshot().status, 'Denied');
  await reader.refresh();
  old.resolve(batch(['stale']));
  await new Promise<void>(resolve => setImmediate(resolve));
  assert.equal(new Set(watches).size, 2);
  assert.deepEqual(reader.getSnapshot().lines.map(line => line.message), ['fresh']);
  stop();
  await reader.refresh();
  assert.equal(reads, 2);
});

test('only a clean end falls back to snapshots; a refusal also discards late history', async context => {
  context.mock.timers.enable({ apis: ['setInterval'] });
  for (const denied of [true, false]) {
    let reads = 0;
    const initial = Promise.withResolvers<RemoteResult>();
    const reader = new LogReader(async (tool, args) => {
      if (tool === 'read_logs') { reads++; return initial.promise; }
      if (args?.stop) return reply('{}');
      if (denied) throw new Error('Access denied');
      return batch(['last'], true);
    }, 'info', 60, 'Notes', 'live');
    const stop = reader.watch(page(), true);
    await Promise.resolve();
    await Promise.resolve();
    initial.resolve(batch(['history']));
    await new Promise<void>(resolve => setImmediate(resolve));
    context.mock.timers.tick(LOG_POLL_MS);
    assert.equal(reads, denied ? 1 : 2);
    if (denied) assert.deepEqual(reader.getSnapshot(), { lines: [], status: 'Access denied', busy: false });
    stop();
  }
});

test('only the holder following the exact build process reads outside Reports', () => {
  const held = { hold: 0, available: true, visible: false, follow: true, buildProcess: true };
  assert.equal(logWatchMode(held), 'session');
  for (const visible of [false, true]) {
    assert.equal(logWatchMode({ ...held, visible, hold: null }), 'off');
    assert.equal(logWatchMode({ ...held, visible, available: false }), 'off');
    for (const change of [{ follow: false }, { hold: 'direct' as const }, { buildProcess: false }]) {
      assert.equal(logWatchMode({ ...held, visible, ...change }), visible ? 'panel' : 'off');
    }
  }
});

test('a session retains observed runs across empty polls and relaunch without duplicating a repeated snapshot', async () => {
  const firstRun = { time: new Date(Date.now() - 5000).toISOString(), level: 'info', process: 'Notes Demo', pid: 4120,
    subsystem: null, category: null, message: 'Same message' };
  const secondRun = { ...firstRun, time: new Date(Date.now() - 1000).toISOString(), pid: 72 };
  const snapshots = [[firstRun, firstRun, { ...firstRun, process: 'Other' }], [], [secondRun], [secondRun],
    [firstRun, secondRun]];
  const reader = new LogReader(async (_, args) => {
    assert.equal(args?.process, 'Notes Demo');
    assert.equal(args?.format, 'json');
    const entries = snapshots.shift();
    if (!entries) throw new Error('Access denied');
    return reply(JSON.stringify({ entries, omitted: 0, at_limit: false }));
  }, 'info', 60, 'Notes Demo', 'session');
  const stop = reader.watch(page(), true);
  try {
    await Promise.resolve();
    const pids = () => reader.getSnapshot().lines.map(line => line.pid);
    assert.deepEqual(pids(), [4120, 4120]);
    await reader.refresh();
    assert.deepEqual(pids(), [4120, 4120]);
    for (const expected of [[4120, 4120, 72], [4120, 4120, 72], [4120, 72]]) {
      await reader.refresh();
      assert.deepEqual(pids(), expected);
    }
    await reader.refresh();
    assert.deepEqual(reader.getSnapshot(), { lines: [], status: 'Access denied', busy: false });
  } finally { stop(); }
});

test('session retention is bounded and ignores stale notes, clock skew, anonymous and legacy entries', () => {
  const now = Date.parse('2026-12-06T10:42:08.000Z');
  const entry = { time: new Date(now - 60000).toISOString(), level: 'info', process: 'Notes Demo', pid: 4120,
    subsystem: undefined, source: { subsystem: null, category: null }, message: 'Started', text: first };
  const previous = [entry, parseLogLine(first), parseLogLine(note), { ...entry, pid: undefined },
    ...[now - 60001, now + 1].map(time => ({ ...entry, time: new Date(time).toISOString() }))];
  assert.deepEqual(buildLogWindow(previous, [], 60, now), [entry]);
  const latest = { ...entry, pid: 81, time: new Date(now).toISOString() };
  for (const history of [Array(LOG_LIMIT).fill(entry), Array(20).fill({ ...entry, text: 'x'.repeat(65536) })]) {
    const result = buildLogWindow(history, [latest], 60, now);
    assert.ok(result[0].note);
    assert.equal(result.at(-1), latest);
    assert.ok(result.length <= LOG_LIMIT + 1);
    assert.ok(result.slice(1).reduce((total, line) => total + line.text.length, 0) <= 512 * 1024);
  }
});

test('only low-priority framework metadata is quiet, never message text, notes or warnings', async () => {
  const base = { time: '2026-12-06T10:42:07.123Z', level: 'info', process: 'Notes Demo', pid: 123,
    subsystem: null, category: null, message: '(com.apple.UIKit) OpenGLRenderer\nsecond line' };
  const apple = { ...base, subsystem: 'com.apple.CFBundle', category: 'loading' };
  const android = { ...base, category: 'OpenGLRenderer' };
  const entries = [base, apple, android, { ...apple, level: 'debug' }, { ...apple, subsystem: 'com.apple.UIKit.demo' },
    { ...android, category: 'OpenGLRendererDemo' }, { ...apple, process: 'Other' },
    ...['notice', 'error', 'fault', 'unknown'].flatMap(level => [{ ...apple, level }, { ...android, level }])];
  const reader = new LogReader(async (_, args) => {
    assert.equal(args?.format, 'json');
    return reply(JSON.stringify({ entries, omitted: 4, at_limit: true }));
  }, 'debug', 60, 'Notes Demo', true);
  const stop = reader.watch(page(), false);
  await Promise.resolve();
  const { lines } = reader.getSnapshot();
  assert.equal(lines.length, entries.length);
  assert.match(lines[0].text, /4 older lines/);
  assert.equal(lines[1].message, base.message);
  assert.match(lines[3].text, /Notes Demo\[123\] \(OpenGLRenderer\)/);
  assert.deepEqual(lines.filter(line => isFrameworkLog(line, true)), [lines[3]]);
  assert.deepEqual(lines.filter(line => isFrameworkLog(line, false)), [lines[2], lines[4]]);
  assert.equal(isFrameworkLog(parseLogLine(first.replace('notice', 'info').replace('org.example.notes', 'com.apple.UIKit')), false), false);
  stop();
});

test('older hosts fall back once, without dropping the selected process', async () => {
  const refusal = 'read_logs: a browser cannot pass "format".';
  for (const rejected of [true, false]) {
    const requests: unknown[] = [];
    const reader = new LogReader(async (tool, args) => {
      requests.push(args?.format);
      assert.equal(tool, 'read_logs');
      assert.equal(args?.process, 'Notes Demo');
      if (!args?.format) return reply(first);
      if (rejected) throw new Error(refusal);
      return { type: 'tool', text: refusal, isError: true, truncated: false };
    }, 'debug', 60, 'Notes Demo', true);
    const stop = reader.watch(page(), false);
    await Promise.resolve();
    await Promise.resolve();
    await reader.refresh();
    assert.deepEqual(requests, ['json', undefined, undefined]);
    assert.equal(reader.getSnapshot().lines[0].text, first);
    stop();
  }
});

test('no fallback after losing access, receiving malformed data, or leaving the review', async () => {
  for (const result of ['Access denied', '{"entries":[null],"omitted":0,"at_limit":false}', '{', 'stale']) {
    let calls = 0;
    const reader = new LogReader(async () => {
      calls++;
      if (result === 'stale') throw new Error('read_logs: a browser cannot pass "format".');
      if (result === 'Access denied') throw new Error(result);
      return reply(result);
    }, 'info', 60, 'Notes Demo', true);
    const stop = reader.watch(page(), false);
    if (result === 'stale') stop();
    await Promise.resolve();
    assert.equal(calls, 1);
    assert.deepEqual(reader.getSnapshot().lines, []);
    assert.equal(Boolean(reader.getSnapshot().status), result !== 'stale');
    stop();
  }
});

test('the executable, not a renamed app, scopes a build; legacy Android uses its package', () => {
  const build = { id: 2, platform: 'ios' as const, name: 'Renamed', bundle_id: 'org.example.notes', status_label: null };
  assert.equal(buildProcess(null), null);
  assert.equal(buildProcess(build), null);
  assert.equal(buildProcess({ ...build, process_name: 'Notes Demo' }), 'Notes Demo');
  assert.equal(buildProcess({ ...build, platform: 'android' }), 'org.example.notes');
  assert.equal(buildProcess({ ...build, platform: 'android', process_name: 'org.example.notes:ui' }), 'org.example.notes:ui');
  for (const bad of ['', ' ', ' Notes', 'bad\nname', 'bad\u0000name', '../notes', 'bad\\name', 'a'.repeat(256)]) {
    assert.equal(validProcess(bad), false);
    assert.equal(buildProcess({ ...build, process_name: bad }), null);
  }
});

test('the process menu keeps the build and manual selection, including names matching menu actions', () => {
  const options = processOptions('Notes Demo', 'all', [note, first, other, other].map(parseLogLine));
  assert.deepEqual(options.map((option) => option.value), ['all', 'name:Notes Demo', 'name:OtherApp', 'name:all', 'other']);
  assert.deepEqual(processOptions(null, 'other', []).map((option) => option.value), ['all', 'name:other', 'other']);
});

test('an exact process is requested before the host cuts the result and checked again for older hosts', async () => {
  const requests: unknown[] = [];
  const reader = new LogReader(async (tool, args) => {
    requests.push({ tool, args });
    return reply([note, first, other, 'unknown format'].join('\n'));
  }, 'notice', 900, 'Notes Demo');
  const stop = reader.watch(page(), false);
  await Promise.resolve();
  assert.deepEqual(requests, [{ tool: 'read_logs', args: { level: 'notice', last_seconds: 900, limit: LOG_LIMIT, process: 'Notes Demo' } }]);
  const { lines, busy } = reader.getSnapshot();
  assert.equal(busy, false);
  assert.deepEqual(lines.map((line) => line.text), [note, first]);
  assert.equal(lines[1].process, 'Notes Demo');
  assert.equal(lines[1].pid, 4120);
  assert.equal(lines[1].message, 'Started');
  stop();
});

test('Follow waits until visible, avoids overlapping requests, and ignores late data and errors after switching', async (context) => {
  context.mock.timers.enable({ apis: ['setInterval'] });
  const pending: Array<ReturnType<typeof Promise.withResolvers<RemoteResult>>> = [];
  const reader = new LogReader((tool, args) => {
    assert.equal(tool, 'read_logs');
    assert.equal('process' in args!, false);
    const request = Promise.withResolvers<RemoteResult>();
    pending.push(request);
    return request.promise;
  }, 'info', 300, null);
  const document = page();
  function visibility(state: DocumentVisibilityState) {
    document.visibilityState = state;
    document.dispatchEvent(new Event('visibilitychange'));
  }
  visibility('hidden');
  const stop = reader.watch(document, true);
  context.mock.timers.tick(LOG_POLL_MS * 2);
  assert.equal(pending.length, 0);
  visibility('visible');
  context.mock.timers.tick(LOG_POLL_MS * 3);
  assert.equal(pending.length, 1);
  visibility('hidden');
  visibility('visible');
  pending[1].resolve(reply(first));
  await Promise.resolve();
  pending[0].resolve(reply(other));
  await Promise.resolve();
  assert.equal(reader.getSnapshot().lines[0].text, first);
  context.mock.timers.tick(LOG_POLL_MS);
  assert.equal(pending.length, 3);
  stop();
  pending[2].reject(new Error('stale'));
  await Promise.resolve();
  visibility('visible');
  context.mock.timers.tick(LOG_POLL_MS * 3);
  await reader.refresh();
  assert.equal(pending.length, 3);
  assert.equal(reader.getSnapshot().busy, false);
  assert.equal(reader.getSnapshot().status, '');
});

test('with Follow off only manual refresh runs; access failures remove old results', async (context) => {
  context.mock.timers.enable({ apis: ['setInterval'] });
  const replies = [reply(first), { ...reply('Not allowed'), isError: true }, reply('No log lines match in the last 60 seconds.')];
  const reader = new LogReader(async () => replies.shift()!, 'error', 60, null);
  const stop = reader.watch(page(), false);
  await Promise.resolve();
  context.mock.timers.tick(LOG_POLL_MS * 3);
  assert.equal(reader.getSnapshot().lines.length, 1);
  await reader.refresh();
  assert.deepEqual(reader.getSnapshot(), { lines: [], status: 'Not allowed', busy: false });
  await reader.refresh();
  assert.match(reader.getSnapshot().status, /last 1 min/);
  stop();
});
