import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  domainTitle,
  filterPreferences,
  parsePreferences,
  preferenceSummary,
  preferenceText,
  typeTitle,
} from '../../Web/src/lib/userDefaults.ts';
import type { Preference } from '../../Web/src/lib/userDefaults.ts';

const reply = (value: unknown) => ({ type: 'tool' as const, text: JSON.stringify(value), isError: false, truncated: false });

test('preferences are read with the app’s own domain first and its groups after', () => {
  const read = parsePreferences(reply({
    domains: [
      { domain: 'com.example.app', kind: 'app', entries: [{ key: 'theme', type: 'string', value: 'dark' }] },
      { domain: 'group.com.example', kind: 'app-group', entries: [{ key: 'blob', type: 'data', omitted: true, summary: '{"$data":"AAAA…' }] },
    ],
    left_out: 2,
  }));
  assert.deepEqual(read.domains.map(domainTitle), ['App', 'group.com.example']);
  assert.equal(read.leftOut, 2);
  const blob = read.domains[1].entries[0];
  assert.equal(preferenceSummary(blob), '{"$data":"AAAA…');
  assert.equal(preferenceText(blob), null);
  assert.throws(() => parsePreferences(reply({ domains: 'none' })), /cannot read/);
  assert.throws(
    () => parsePreferences({ type: 'tool', text: 'No such app.', isError: true, truncated: false }),
    /No such app/,
  );
});

test('a value is summarised and shown whole as the Mac’s sheet does', () => {
  const cases: [Preference, string, string][] = [
    [{ key: 's', type: 'string', value: 'two\nlines' }, 'two⏎lines', 'two\nlines'],
    [{ key: 'i', type: 'integer', value: 12 }, '12', '12'],
    [{ key: 'big', type: 'integer', value: '9007199254740993' }, '9007199254740993', '9007199254740993'],
    [{ key: 'r', type: 'real', value: 2 }, '2.0', '2.0'],
    [{ key: 'r2', type: 'real', value: 0.25 }, '0.25', '0.25'],
    [{ key: 'b', type: 'bool', value: false }, 'false', 'false'],
    [{ key: 'd', type: 'date', value: { $date: '2024-05-06T07:08:09Z' } }, '2024-05-06T07:08:09Z', '2024-05-06T07:08:09Z'],
    [{ key: 'x', type: 'data', value: { $data: 'SGk=' } }, '2 bytes', 'SGk='],
    [{ key: 'y', type: 'data', value: { $data: 'SA==' } }, '1 byte', 'SA=='],
    [{ key: 'a', type: 'array', value: [1] }, '1 item', '[\n  1\n]'],
    [{ key: 'o', type: 'dictionary', value: { a: 1, b: 2 } }, '2 keys', '{\n  "a": 1,\n  "b": 2\n}'],
  ];
  for (const [entry, summary, text] of cases) {
    assert.equal(preferenceSummary(entry), summary, entry.key);
    assert.equal(preferenceText(entry), text, entry.key);
  }
  assert.equal(preferenceSummary({ key: 'long', type: 'string', value: 'x'.repeat(200) }), `${'x'.repeat(120)}…`);
  assert.equal(typeTitle('dictionary'), 'Dictionary');
});

test('the filter matches a key, a type or a value, ignoring case and accents', () => {
  const entries: Preference[] = [
    { key: 'lastCity', type: 'string', value: 'Zürich' },
    { key: 'launches', type: 'integer', value: 4 },
  ];
  const keys = (query: string) => filterPreferences(entries, query).map((entry) => entry.key);
  assert.deepEqual(keys('  '), ['lastCity', 'launches']);
  assert.deepEqual(keys('zurich'), ['lastCity']);
  assert.deepEqual(keys('INTEGER'), ['launches']);
  assert.deepEqual(keys('city'), ['lastCity']);
  assert.deepEqual(keys('missing'), []);
});
