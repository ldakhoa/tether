import assert from 'node:assert/strict';
import { test } from 'node:test';
import { relayDraft } from '../Web/src/mailRelay.ts';

const host = 'smtp.example.com';
const from = 'fleet+status@example.com';

test('a relay preview follows the hub TLS defaults and only includes public fields', () => {
  for (const [method, port, secure] of [['tls', 465, true], ['starttls', 587, false]] as const) {
    const preview = (value: string) => JSON.parse(relayDraft(host, from, method, value).json!);
    assert.deepEqual(preview(''), { host, from, secure, port });
    assert.deepEqual(preview('2525'), { host, from, secure, port: 2525 });
    assert.equal(preview('65535').port, 65535);
  }
});

test('a missing relay or sender leaves the draft empty', () => {
  assert.deepEqual(relayDraft(host, '', 'tls', ''), {});
  assert.deepEqual(relayDraft('', from, 'tls', ''), {});
});

test('an invalid relay, sender, port or transport never produces a mail file', () => {
  for (const bad of ['https://smtp.example.com', 'name@host', 'smtp:465', 'a..b', '-mail', 'x'.repeat(64), 'a\nb', 'mail.12']) {
    const result = relayDraft(bad, from, 'tls', '');
    assert.equal(result.field, 'host');
    assert.equal(result.json, undefined);
  }
  for (const bad of ['Fleet <a@example.com>', 'me@x,y@z', 'a@@b', 'x@', '.x@y', 'a..b@c', 'a@b\r\nCc: a@b', 'é@a']) {
    assert.equal(relayDraft(host, bad, 'tls', '').field, 'from');
  }
  for (const bad of ['0', '-1', '1.5', ' 80', '1e3', '65536']) {
    assert.equal(relayDraft(host, from, 'tls', bad).field, 'port');
  }
  assert.equal(relayDraft(host, from, 'plaintext', '25').field, 'transport');
});
