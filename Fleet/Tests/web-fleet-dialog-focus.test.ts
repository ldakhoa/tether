// When a dialog closes, focus goes back to the button that opened it, including a button that
// disabled itself while its request ran. It never steals focus from somewhere the person moved to.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { returnsFocus, type Opener } from '../Web/src/dialogFocus.ts';

const body = {};
const button = (overrides: Partial<{ isConnected: boolean; disabled: boolean; shown: boolean }> = {}): Opener => {
  const { isConnected = true, disabled = false, shown = true } = overrides;
  return { isConnected, matches: selector => selector === ':disabled' && disabled, getClientRects: () => (shown ? [{}] : []) };
};

test('focus returns to the opening button when closing left it on the page', () => {
  assert.equal(returnsFocus(button(), body, body, false), true);
  assert.equal(returnsFocus(button(), null, body, false), true);
});

test('focus stays where the person or the page already put it', () => {
  assert.equal(returnsFocus(button(), {}, body, false), false);
  assert.equal(returnsFocus(undefined, body, body, false), false);
});

test('a button that is gone, disabled or hidden is not focused, nor while another dialog is open', () => {
  assert.equal(returnsFocus(button({ isConnected: false }), body, body, false), false);
  assert.equal(returnsFocus(button({ disabled: true }), body, body, false), false);
  assert.equal(returnsFocus(button({ shown: false }), body, body, false), false);
  assert.equal(returnsFocus(button(), body, body, true), false);
});
