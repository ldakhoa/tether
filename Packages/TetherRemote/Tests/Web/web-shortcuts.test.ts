import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ACTING_SHORTCUTS, SHORTCUTS, keyboardPlace, shortcutAvailable, shortcutFor, shortcutVerdict,
} from '../../Web/src/lib/shortcuts.ts';
import type { ShortcutAction, ToolbarState } from '../../Web/src/lib/shortcuts.ts';

const key = (
  code: string,
  modifiers: Partial<Record<'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey', boolean>> = {},
  typed = code.replace(/^Key/, '').toLowerCase(),
) => ({ code, key: typed, metaKey: true, ctrlKey: false, altKey: false, shiftKey: false, ...modifiers });

/** An element that is, or is inside, what `selector` matches. */
const element = (tag: string) => ({
  closest: (selectors: string) => (selectors.split(',').some((selector) => selector.trim() === tag) ? {} : null),
}) as unknown as EventTarget;

const page = (dialog: boolean) => ({ querySelector: () => (dialog ? {} : null) }) as unknown as Document;

test('the shortcuts are the Mac app’s where its menus have the action', () => {
  const pressed: Record<ShortcutAction, ReturnType<typeof key>> = {
    home: key('KeyH', { shiftKey: true }, 'H'),
    screenshot: key('KeyS'),
    // Option changes what the key types.
    record: key('KeyR', { altKey: true }, '®'),
    rotateLeft: key('ArrowLeft', {}, 'ArrowLeft'),
    rotateRight: key('ArrowRight', {}, 'ArrowRight'),
    openURL: key('KeyU', { ctrlKey: true }),
    keyboard: key('KeyK', {}),
    sidebar: key('KeyS', { ctrlKey: true }),
  };
  for (const [action, event] of Object.entries(pressed)) assert.equal(shortcutFor(event), action, action);
  assert.equal(Object.keys(pressed).length, Object.keys(SHORTCUTS).length);
});

test('a shortcut needs exactly its modifiers', () => {
  assert.equal(shortcutFor(key('KeyU')), null);
  assert.equal(shortcutFor(key('KeyU', { ctrlKey: true, shiftKey: true })), null);
  assert.equal(shortcutFor(key('KeyU', { ctrlKey: true, metaKey: false })), null);
  // Copy and the page's other keys are not the toolbar's.
  assert.equal(shortcutFor(key('KeyC')), null);
  assert.equal(shortcutFor(key('ArrowUp', {}, 'ArrowUp')), null);
});

test('a letter is the one the layout types, as in the Mac app', () => {
  // Dvorak types “s” on the key a US keyboard marks ;.
  assert.equal(shortcutFor(key('Semicolon', {}, 's')), 'screenshot');
  assert.equal(shortcutFor(key('KeyS', {}, 'o')), null);
  // A layout that types no Latin letter goes by the key’s place.
  assert.equal(shortcutFor(key('KeyS', {}, 'ы')), 'screenshot');
});

test('a text field or a dialog keeps its keys', () => {
  for (const tag of ['textarea', 'input[type="text"]', 'input:not([type])', 'select']) {
    assert.equal(keyboardPlace(element(tag), page(false)).typing, true, tag);
  }
  // A slider or a checkbox has no caret.
  assert.equal(keyboardPlace(element('input[type="range"]'), page(false)).typing, false);
  assert.equal(keyboardPlace(null, page(false)).typing, false);
  for (const action of Object.keys(SHORTCUTS) as ShortcutAction[]) {
    if (action === 'sidebar') continue;
    assert.equal(shortcutVerdict(action, { repeat: false }, { typing: true, dialog: false }), 'pass', action);
    assert.equal(shortcutVerdict(action, { repeat: false }, keyboardPlace(null, page(true))), 'pass', action);
  }
});

test('the sidebar shows and hides from a text field or a dialog too', () => {
  assert.equal(shortcutVerdict('sidebar', { repeat: false }, { typing: true, dialog: true }), 'run');
});

test('a held combination acts once', () => {
  const nowhere = { typing: false, dialog: false };
  assert.equal(shortcutVerdict('screenshot', { repeat: false }, nowhere), 'run');
  assert.equal(shortcutVerdict('screenshot', { repeat: true }, nowhere), 'swallow');
  assert.equal(shortcutVerdict('sidebar', { repeat: true }, nowhere), 'swallow');
});

const state = (overrides: Partial<ToolbarState> = {}): ToolbarState => ({
  shown: true,
  connected: true,
  booted: true,
  capabilities: { buttons: true, rotation: true },
  canRecord: true,
  canOpenURL: true,
  canToggleKeyboard: true,
  capturingScreenshot: false,
  recordingBusy: false,
  ...overrides,
});

test('a shortcut does what its button can, and no more', () => {
  const actions = Object.keys(SHORTCUTS) as ShortcutAction[];
  const available = (overrides: Partial<ToolbarState>) =>
    actions.filter((action) => shortcutAvailable(action, state(overrides)));
  assert.deepEqual(available({}), actions);
  assert.deepEqual(available({ capabilities: { buttons: true, rotation: false } }),
    ['home', 'screenshot', 'record', 'openURL', 'keyboard', 'sidebar']);
  assert.deepEqual(available({ capabilities: undefined, canRecord: false, canOpenURL: false }),
    ['screenshot', 'keyboard', 'sidebar']);
  assert.deepEqual(available({ canToggleKeyboard: false }),
    ['home', 'screenshot', 'record', 'rotateLeft', 'rotateRight', 'openURL', 'sidebar']);
  // A device that is not running: Open URL still says to start one.
  assert.deepEqual(available({ booted: false, capabilities: undefined }), ['openURL', 'sidebar']);
  assert.deepEqual(available({ capturingScreenshot: true, recordingBusy: true }),
    ['home', 'rotateLeft', 'rotateRight', 'openURL', 'keyboard', 'sidebar']);
  assert.deepEqual(available({ shown: false }), ['sidebar']);
  assert.deepEqual(available({ connected: false }), ['sidebar']);
});

test('only the shortcuts that act on the device are switched off on one someone else holds', () => {
  assert.deepEqual([...ACTING_SHORTCUTS].sort(), ['home', 'keyboard', 'openURL', 'rotateLeft', 'rotateRight']);
  for (const looking of ['screenshot', 'record', 'sidebar'] as ShortcutAction[]) {
    assert.equal(ACTING_SHORTCUTS.has(looking), false, looking);
  }
});
