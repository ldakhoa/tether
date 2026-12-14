import assert from 'node:assert/strict';
import { test } from 'node:test';
import { normalizeText, sendTypedText, typingRefusal, untypeable, type TypeTextRoute } from '../../Web/src/lib/typing.ts';
import { PASTE_TOO_LARGE } from '../../Web/src/lib/clipboard.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

test('line breaks become the Return key', () => {
  assert.equal(normalizeText('one\r\ntwo\rthree\n'), 'one\ntwo\nthree\n');
});

test('every key of a US keyboard can be typed, and each other character is named once', () => {
  const printable = String.fromCharCode(...Array.from({ length: 95 }, (_, index) => 32 + index));
  assert.deepEqual(untypeable(`${printable}\n\t`), []);
  // A composed character is one character to a reader, however it is encoded.
  assert.deepEqual(untypeable('Wi-Fi café, é café 👍'), ['é', 'é', '👍']);
});

test('only a simulator on a host that says no reason is refused by the page', () => {
  const simulator = { kind: 'simulator' as const };
  assert.equal(typingRefusal(simulator, 'Wi-Fi\n', 7), null);
  assert.equal(typingRefusal({ kind: 'emulator' }, 'café', 7), null);
  assert.equal(typingRefusal({ kind: 'physical' }, 'café', 7), null);
  assert.equal(typingRefusal(null, 'café', 7), null);
  // A host from the version that sends InputRefused decides, and says why itself.
  assert.equal(typingRefusal(simulator, 'café', 8), null);
  assert.equal(typingRefusal(simulator, 'café', 9), null);
  const refusal = typingRefusal(simulator, 'café “ok”', 7);
  assert.match(refusal!, /^Nothing was typed/);
  assert.match(refusal!, /not these: é “ ”\./);
  assert.match(refusal!, /turn off Edit ▸ Automatically Sync Pasteboard/);
});

test('a character with nothing to see is named by its number, and a long list is cut', () => {
  const simulator = { kind: 'simulator' as const };
  assert.match(typingRefusal(simulator, 'a\u00a0b', 7)!, /not these: U\+00A0\./);
  assert.match(typingRefusal(simulator, 'àâäçéèê', 7)!, / é and 2 more\./);
});

function route(tools: string[], answer: () => Promise<unknown>, overrides: Partial<TypeTextRoute> = {}) {
  const called: string[] = [];
  const sent: string[] = [];
  const value: TypeTextRoute = {
    device: { kind: 'simulator' },
    protocolVersion: 11,
    tools: new Set(tools),
    callTool: async (text) => {
      called.push(text);
      return (await answer()) as RemoteResult;
    },
    sendInput: (text) => sent.push(text),
    ...overrides,
  };
  return { value, called, sent };
}

test('a host that offers type_text is waited for, and its refusal stays in the box with the text', async () => {
  const typed = route(['type_text'], async () => ({ type: 'tool', text: 'Typed 5 characters.', isError: false }));
  assert.deepEqual(await sendTypedText('a\r\nb', typed.value), { refusal: null, keep: false });
  assert.deepEqual(typed.called, ['a\nb']);
  assert.deepEqual(typed.sent, []);

  const refused = route(['type_text'], async () => {
    throw new Error('Simulator syncs its pasteboard with this Mac’s clipboard, so Tether does not write it.');
  });
  const answer = await sendTypedText('café', refused.value);
  assert.equal(answer.keep, true);
  assert.match(answer.refusal!, /syncs its pasteboard/);

  const failed = route(['type_text'], async () => ({ type: 'tool', text: 'No field has focus.', isError: true }));
  assert.deepEqual(await sendTypedText('hello', failed.value), { refusal: 'No field has focus.', keep: true });
});

test('an older host gets the text message, and the page answers for what it knows', async () => {
  const never = async () => { throw new Error('not offered'); };
  const old = route([], never, { protocolVersion: 7 });
  const answer = await sendTypedText('café', old.value);
  assert.match(answer.refusal!, /^Nothing was typed/);
  assert.deepEqual(old.sent, []);

  const eight = route([], never, { protocolVersion: 8 });
  assert.deepEqual(await sendTypedText('café', eight.value), { refusal: null, keep: true });
  assert.deepEqual(eight.sent, ['café']);

  const emulator = route([], never, { device: { kind: 'emulator' }, protocolVersion: 8 });
  assert.deepEqual(await sendTypedText('café', emulator.value), { refusal: null, keep: false });
  assert.deepEqual(emulator.called, []);
});

test('text larger than a paste carries is refused before anything is sent', async () => {
  const typed = route(['type_text'], async () => ({ type: 'tool', text: '', isError: false }));
  const answer = await sendTypedText('é'.repeat(600_000), typed.value);
  assert.equal(answer.refusal, PASTE_TOO_LARGE);
  assert.equal(answer.keep, true);
  assert.deepEqual(typed.called, []);
});
