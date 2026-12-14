import assert from 'node:assert/strict';
import { test } from 'node:test';
import { listMove } from '../../Web/src/fleet/listKeys.ts';

const keyEvent = (key: string) => ({
  key, altKey: false, ctrlKey: false, metaKey: false, shiftKey: false, defaultPrevented: false, isComposing: false,
});

test('search can enter either end without intercepting text editing or clearing', () => {
  assert.equal(listMove(keyEvent('ArrowDown'), true), 'first');
  assert.equal(listMove(keyEvent('ArrowUp'), true), 'last');
  for (const key of ['ArrowLeft', 'ArrowRight', 'Home', 'End', 'Escape', '/', 'Tab', 'Enter', ' ']) {
    assert.equal(listMove(keyEvent(key), true), null);
  }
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
