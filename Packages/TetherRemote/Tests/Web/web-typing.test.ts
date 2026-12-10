import assert from 'node:assert/strict';
import { test } from 'node:test';
import { normalizeText, typingRefusal, untypeable } from '../../Web/src/lib/typing.ts';

test('line breaks become the Return key', () => {
  assert.equal(normalizeText('one\r\ntwo\rthree\n'), 'one\ntwo\nthree\n');
});

test('every key of a US keyboard can be typed, and each other character is named once', () => {
  const printable = String.fromCharCode(...Array.from({ length: 95 }, (_, index) => 32 + index));
  assert.deepEqual(untypeable(`${printable}\n\t`), []);
  // A composed character is one character to a reader, however it is encoded.
  assert.deepEqual(untypeable('Wi-Fi café, é café 👍'), ['é', 'é', '👍']);
});

test('only a simulator is refused, and the reason names what it cannot type', () => {
  const simulator = { kind: 'simulator' as const };
  assert.equal(typingRefusal(simulator, 'Wi-Fi\n'), null);
  assert.equal(typingRefusal({ kind: 'emulator' }, 'café'), null);
  assert.equal(typingRefusal({ kind: 'physical' }, 'café'), null);
  assert.equal(typingRefusal(null, 'café'), null);
  const refusal = typingRefusal(simulator, 'café “ok”');
  assert.match(refusal!, /^Nothing was typed/);
  assert.match(refusal!, /not these: é “ ”\./);
  assert.match(refusal!, /Mac’s clipboard/);
});

test('a character with nothing to see is named by its number, and a long list is cut', () => {
  const simulator = { kind: 'simulator' as const };
  assert.match(typingRefusal(simulator, 'a b')!, /not these: U\+00A0\./);
  assert.match(typingRefusal(simulator, 'àâäçéèê')!, / é and 2 more\./);
});
