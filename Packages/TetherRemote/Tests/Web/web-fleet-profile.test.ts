import assert from 'node:assert/strict';
import { test } from 'node:test';
import { displayNameError, passwordError } from '../../Web/src/fleet/profileSettings.ts';

test('display names count Unicode scalars after trimming and reject embedded controls', () => {
  assert.equal(displayNameError(`  ${'🎨'.repeat(60)}  `), '');
  for (const value of [' ', 'a\0b', 'a\u0085b', '🎨'.repeat(61)]) assert.ok(displayNameError(value));
});

test('password length uses scalar and UTF-8 limits rather than JavaScript code units', () => {
  for (const value of ['🎨'.repeat(8), '🎨'.repeat(256), '1234567 ']) assert.equal(passwordError(value, value), '');
  for (const value of ['🎨'.repeat(7), '🎨'.repeat(256) + 'a']) assert.ok(passwordError(value, value));
});

test('password confirmation compares the exact text and never echoes it', () => {
  for (const confirm of ['privateé ', 'privatee\u0301', 'privateÉ']) {
    const error = passwordError('privateé', confirm);
    assert.match(error, /match/);
    assert.doesNotMatch(error, /private/);
  }
});
