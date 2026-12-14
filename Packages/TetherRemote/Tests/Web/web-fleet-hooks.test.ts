import assert from 'node:assert/strict';
import { test } from 'node:test';
import { filterHooks, hookChanges, hookError } from '../../Web/src/fleet/hookSettings.ts';

const signed = { id: 1, url: 'https://hooks.example.com/Reviews', enabled: true, has_secret: true, created_at: 100 };
const paused = { ...signed, id: 2, url: 'https://qa.example.com/alerts', enabled: false, has_secret: false };

test('changing delivery or destination never resubmits a key or stale settings', () => {
  assert.deepEqual(hookChanges(signed, signed.url, true, 'keep', 'stale'), {});
  assert.deepEqual(hookChanges(signed, signed.url, false, 'keep', 'stale'), { enabled: false });
  assert.deepEqual(hookChanges(signed, ` ${paused.url} `, true, 'keep', ''), { url: paused.url });
  assert.deepEqual(hookChanges(null, paused.url, false, 'keep', ''), { url: paused.url, enabled: false });
});

test('only explicit removal clears an existing key; replacement preserves exact bytes', () => {
  assert.deepEqual(hookChanges(signed, signed.url, true, 'remove', 'ignored'), { secret: null });
  assert.deepEqual(hookChanges(paused, paused.url, false, 'remove', ''), {});
  assert.deepEqual(hookChanges(signed, signed.url, true, 'set', ' 字 '), { secret: ' 字 ' });
  assert.equal(hookError({ secret: null }), '');
  assert.equal(hookError({ secret: '🚀'.repeat(128) }), '');
  for (const secret of ['', '  ', 'abc\ndef', '\x00abc', 'abc\u0085', '🚀'.repeat(128) + 'a']) {
    assert.match(hookError({ secret }), /512/);
  }
});

test('destination checks reject credentials, non-HTTPS and ambiguous paths without echoing input', () => {
  assert.equal(hookError({ url: signed.url }), '');
  assert.equal(hookError({ url: 'https://hooks.example.com/' }), '');
  for (const url of ['http://hooks.example.com/', 'https://name:private@example.com/', 'https://127.0.0.1/',
    'https://example.com:443/', 'https://example.com', 'https://EXAMPLE.com/', ...['?private', '#private', '/../abc', '//abc', '/.', 'a'.repeat(2048)].map(suffix => signed.url + suffix)]) {
    const error = hookError({ url });
    assert.match(error, /HTTPS/);
    assert.doesNotMatch(error, /private/);
  }
});

test('destination search intersects delivery and signing filters without mutating the list', () => {
  const items = [signed, paused];
  assert.deepEqual(filterHooks(items, ' REVIEWS ', 'enabled'), [signed]);
  assert.deepEqual(filterHooks(items, 'alerts', 'signed'), []);
  assert.deepEqual(filterHooks(items, '', 'unsigned'), [paused]);
  assert.deepEqual(filterHooks(items, 'example', 'paused'), [paused]);
  assert.deepEqual(filterHooks(items, '', ''), [signed, paused]);
});
