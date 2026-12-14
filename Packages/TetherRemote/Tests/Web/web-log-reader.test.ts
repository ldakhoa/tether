import assert from 'node:assert/strict';
import { test } from 'node:test';
import { buildProcess, isFrameworkLog, processOptions, validProcess } from '../../Web/src/lib/logProcess.ts';
import { LogReader } from '../../Web/src/lib/logReader.ts';
import { LOG_LIMIT, LOG_POLL_MS, parseLogLine } from '../../Web/src/lib/tools.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const note = '… Showing the newest 500 lines, the limit; older ones may exist.';
const first = '2026-12-06T10:42:07.123Z notice Notes Demo[4120] (org.example.notes/app) Started';
const other = '2026-12-06T10:42:07.124Z notice OtherApp[401] (org.example.notes/app) Notes Demo';
const reply = (text: string): RemoteResult => ({ type: 'tool', text, isError: false, truncated: false });
const page = () => Object.assign(new EventTarget(), { visibilityState: 'visible' as DocumentVisibilityState });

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
