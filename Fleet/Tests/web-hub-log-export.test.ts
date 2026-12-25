import assert from 'node:assert/strict';
import { test } from 'node:test';
import { matchingLines, parseLogExport } from '../Web/src/hubLogExport.ts';

const line = { at: 1798034000, level: 'info', text: 'Worker connected' };
const answer = { earlier: 4, keptHere: 2, lines: [line] };

test('log exports preserve the two omission counts and keep only fields displayed by the page', () => {
  const raw = { ...answer, extra: true, lines: [{ ...line, extra: 'ignored' }] };
  assert.deepEqual(parseLogExport(JSON.stringify(raw)), answer);
  const empty = { earlier: 0, keptHere: 3, lines: [] };
  assert.deepEqual(parseLogExport(JSON.stringify(empty)), empty);
});

test('refuse a malformed export as a whole, including impossible timestamps and line counts', () => {
  for (const text of ['', 'null', '[]', 'not JSON', '{}', '{"lines":[]}', '{"lines":null}']) {
    assert.equal(parseLogExport(text), null);
  }
  for (const bad of [null, {}, { at: -1 }, { at: 8640000000001 }, { level: 'trace' }, { text: 1 },
    { text: 'a\nb' }, { text: 'x'.repeat(401) }]) {
    const invalid = bad && Object.keys(bad).length ? { ...line, ...bad } : bad;
    assert.equal(parseLogExport(JSON.stringify({ ...answer, lines: [line, invalid] })), null);
  }
  for (const bad of [{ earlier: 998 }, { earlier: -1 }, { keptHere: 0.5 }, { lines: Array(1001).fill(line) }]) {
    assert.equal(parseLogExport(JSON.stringify({ ...answer, ...bad })), null);
  }
});

test('search and exact level filters combine without reordering or editing log lines', () => {
  const rows = [line, { ...line, level: 'error', text: 'Worker stopped' }, { ...line, text: 'No devices' }];
  assert.deepEqual(matchingLines(rows, '', '  WoRKeR '), rows.slice(0, 2));
  assert.deepEqual(matchingLines(rows, 'info', 'worker'), [line]);
  assert.deepEqual(matchingLines(rows, 'error', 'devices'), []);
  assert.deepEqual(matchingLines(rows, '', ''), rows);
});
