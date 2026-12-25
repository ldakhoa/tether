import assert from 'node:assert/strict';
import { test } from 'node:test';
import { displayNameError, passwordError, pictureError, picturePath } from '../Web/src/profileSettings.ts';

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

test('pictures must come from a versioned member path and uploads must fit the hub limit', () => {
  const valid = '/api/v1/people/Member_1/picture/test-version';
  assert.equal(picturePath(valid), valid);
  for (const other of [null, undefined, valid + '?x', 'https://example.com' + valid, valid + '/../other', '//other']) {
    assert.equal(picturePath(other), null);
  }
  for (const type of ['image/png', 'image/jpeg']) {
    assert.equal(pictureError({ type, size: 2 ** 21 }), '');
    assert.ok(pictureError({ type, size: 2 ** 21 + 1 }));
    assert.ok(pictureError({ type, size: 0 }));
  }
  assert.ok(pictureError({ type: 'image/svg+xml', size: 100 }));
});
