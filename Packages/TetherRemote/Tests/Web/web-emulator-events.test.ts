import assert from 'node:assert/strict';
import test from 'node:test';
import { callArgs, MAX_MESSAGE_LENGTH, messageArgs } from '../../Web/src/lib/emulatorEvents.ts';

test('a call is rung or ended from a plain number', () => {
  assert.deepEqual(callArgs('ring', ' 5550100 '), { args: { action: 'ring', number: '5550100' } });
  assert.deepEqual(callArgs('end', '+15550100'), { args: { action: 'end', number: '+15550100' } });
  for (const number of ['', '+', '555-0100', '555 0100', '*100#', '1234567890123456', '++1', '5550100\nkill']) {
    assert.ok('error' in callArgs('ring', number), `${JSON.stringify(number)} should be refused`);
  }
});

test('a message keeps its text and newlines', () => {
  assert.deepEqual(messageArgs('5550100', 'Code 123456\r\nBye \\ 日本 '), {
    args: { number: '5550100', text: 'Code 123456\nBye \\ 日本 ' },
  });
});

test('a message outside what the emulator takes is explained, not sent', () => {
  assert.ok('args' in messageArgs('5550100', 'a'.repeat(MAX_MESSAGE_LENGTH)));
  assert.deepEqual(messageArgs('5550100', 'a'.repeat(MAX_MESSAGE_LENGTH + 1)), {
    error: 'A message holds up to 500 characters.',
  });
  // An emoji counts as two, as it does in a text message.
  const emoji = String.fromCodePoint(0x1f600);
  assert.ok('args' in messageArgs('5550100', emoji.repeat(250)));
  assert.ok('error' in messageArgs('5550100', emoji.repeat(251)));
  assert.deepEqual(messageArgs('5550100', ''), { error: 'Enter a message.' });
  for (const code of [0, 7, 9, 27, 127, 133]) {
    assert.ok('error' in messageArgs('5550100', `a${String.fromCharCode(code)}b`), `control character ${code}`);
  }
  assert.ok('error' in messageArgs('555-0100', 'hello'));
});
