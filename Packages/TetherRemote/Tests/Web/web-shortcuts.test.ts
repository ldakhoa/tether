import assert from 'node:assert/strict';
import test from 'node:test';
import { keyboardPlace, shortcutFor, shortcutVerdict } from '../../Web/src/lib/shortcuts.ts';

const key = (code: string, modifiers: Partial<Record<'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey', boolean>> = {}) =>
  ({ code, metaKey: true, ctrlKey: false, altKey: false, shiftKey: false, ...modifiers });

/** An element that is, or is inside, what `selector` matches. */
const element = (tag: string) => ({
  closest: (selectors: string) => (selectors.split(',').some((selector) => selector.trim() === tag) ? {} : null),
}) as unknown as EventTarget;

const page = (dialog: boolean) => ({ querySelector: () => (dialog ? {} : null) }) as unknown as Document;

test('a shortcut needs exactly its modifiers', () => {
  assert.equal(shortcutFor(key('KeyU', { ctrlKey: true })), 'openURL');
  assert.equal(shortcutFor(key('KeyU')), null);
  assert.equal(shortcutFor(key('KeyU', { ctrlKey: true, shiftKey: true })), null);
  assert.equal(shortcutFor(key('KeyU', { ctrlKey: true, metaKey: false })), null);
});

test('a text field or a dialog keeps its keys', () => {
  for (const tag of ['textarea', 'input[type="text"]', 'input:not([type])', 'select']) {
    assert.equal(keyboardPlace(element(tag), page(false)).typing, true, tag);
  }
  // A slider or a checkbox has no caret.
  assert.equal(keyboardPlace(element('input[type="range"]'), page(false)).typing, false);
  assert.equal(keyboardPlace(null, page(false)).typing, false);
  assert.equal(shortcutVerdict({ repeat: false }, { typing: true, dialog: false }), 'pass');
  assert.equal(shortcutVerdict({ repeat: false }, keyboardPlace(null, page(true))), 'pass');
});

test('a held combination acts once', () => {
  const nowhere = { typing: false, dialog: false };
  assert.equal(shortcutVerdict({ repeat: false }, nowhere), 'run');
  assert.equal(shortcutVerdict({ repeat: true }, nowhere), 'swallow');
});
