import assert from 'node:assert/strict';
import { test } from 'node:test';
import { listMove, recoverListFocus } from '../Web/src/listKeys.ts';
import { commands, destinations } from '../Web/src/dashboard.ts';
import { characterShortcut, navigationKeys, pageKey } from '../Web/src/shortcuts.ts';

const keyEvent = (key: string) => ({
  key, altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, defaultPrevented: false, isComposing: false, repeat: false,
});

test('go to sequences only resolve destinations available in the current view', () => {
  const limited = destinations({ view: 'macs', total: 0, accounts: false });
  const full = destinations({ view: 'macs', total: 0, accounts: true, sessions: { rows: [] } });
  const settings = destinations({ view: 'settings', tabs: [{ href: '#profile', label: 'Profile' }] });
  assert.deepEqual(navigationKeys(limited).map(page => page.key), ['d', 'u']);
  assert.deepEqual(navigationKeys(settings).map(page => page.key), ['f', 'p']);
  assert.equal(characterShortcut(keyEvent('t'), true, settings), null);
  for (const link of full) {
    const key = pageKey(link.href)!;
    assert.equal(characterShortcut(keyEvent(key), false, full), null);
    assert.equal(characterShortcut(keyEvent(key), true, full), link.href);
    assert.equal(characterShortcut(keyEvent(key), true, limited), limited.find(page => page.href === link.href)?.href ?? null);
  }
  assert.equal(pageKey('#other'), undefined);
});

test('help and navigation respect composition, modifier keys, repeats and handled events', () => {
  assert.equal(characterShortcut(keyEvent('g'), false, []), 'prefix');
  assert.equal(characterShortcut(keyEvent('g'), true, []), 'prefix');
  assert.equal(characterShortcut({ ...keyEvent('g'), shiftKey: true }, true, []), null);
  assert.equal(characterShortcut({ ...keyEvent('?'), shiftKey: true }, true, []), 'help');
  const links = destinations({ view: 'macs', total: 0, accounts: true });
  for (const guard of ['isComposing', 'defaultPrevented', 'altKey', 'ctrlKey', 'metaKey', 'repeat']) {
    for (const key of ['?', 'g', 'b']) assert.equal(characterShortcut({ ...keyEvent(key), [guard]: true }, true, links), null);
  }
});

test('keyboard help is discoverable from settings even without any tabs', () => {
  let opened = false;
  const matches = commands({ view: 'settings', tabs: [] }, 'help', () => { opened = true; });
  assert.deepEqual(matches.map(item => item.label), ['Keyboard shortcuts']);
  assert.equal(opened, false);
  matches[0].run();
  assert.equal(opened, true);
});

test('search can enter either end without intercepting text editing or clearing', () => {
  assert.equal(listMove(keyEvent('ArrowDown'), true), 'first');
  assert.equal(listMove(keyEvent('ArrowUp'), true), 'last');
  for (const key of ['ArrowLeft', 'ArrowRight', 'Home', 'End', 'Escape', '/', 'Tab', 'Enter', ' ']) {
    assert.equal(listMove(keyEvent(key), true), null);
  }
});

test('J and K work only with single-key shortcuts enabled on results, never in a filter', () => {
  for (const [key, move] of [['j', 'next'], ['k', 'previous']]) {
    assert.equal(listMove(keyEvent(key), false, true), move);
    assert.equal(listMove(keyEvent(key), false, false), null);
    assert.equal(listMove(keyEvent(key), true, true), null);
    for (const guard of ['isComposing', 'defaultPrevented', 'altKey', 'ctrlKey', 'metaKey', 'shiftKey']) {
      assert.equal(listMove({ ...keyEvent(key), [guard]: true }, false, true), null);
    }
  }
  assert.equal(listMove(keyEvent('ArrowDown'), false, false), 'next');
});

test('row navigation leaves activation and tab order to the browser', () => {
  for (const [key, move] of Object.entries({ ArrowDown: 'next', ArrowUp: 'previous', Home: 'first', End: 'last', Escape: 'search', '/': 'search' })) {
    assert.equal(listMove(keyEvent(key), false), move);
    for (const guard of ['isComposing', 'defaultPrevented', 'altKey', 'ctrlKey', 'metaKey', 'shiftKey']) {
      const event = { ...keyEvent(key), [guard]: true };
      assert.equal(listMove(event, false), null);
      assert.equal(listMove(event, true), null);
    }
  }
  for (const key of ['Enter', 'Tab', ' ', 'Backspace', 'ArrowLeft', 'ArrowRight']) {
    assert.equal(listMove(keyEvent(key), false), null);
  }
});

test('when a focused session ends the list regains focus unless another control or a dialog already has it', t => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'document');
  t.after(() => {
    if (original) Object.defineProperty(globalThis, 'document', original);
    else Reflect.deleteProperty(globalThis, 'document');
  });
  const body = {};
  const previous = { isConnected: true, dataset: { listKey: 'session-row:a' } };
  let active: object = body;
  let modal = false;
  const search = {
    dataset: { listSearch: 'main' }, closest: () => null, matches: () => false, getClientRects: () => [{}],
    focus: () => { active = search; }, scrollIntoView: () => {},
  };
  Object.defineProperty(globalThis, 'document', { configurable: true, value: {
    body, get activeElement() { return active; }, querySelector: () => modal ? {} : null,
    querySelectorAll: (selector: string) => selector === '[data-list-search]' ? [search] : [],
  } });
  const recover = () => recoverListFocus(previous as unknown as HTMLElement);
  active = previous;
  recover();
  assert.equal(active, previous);
  previous.isConnected = false;
  active = body;
  recover();
  assert.equal(active, search);
  const elsewhere = {};
  active = elsewhere;
  recover();
  assert.equal(active, elsewhere);
  modal = true;
  active = body;
  recover();
  assert.equal(active, body);
});
