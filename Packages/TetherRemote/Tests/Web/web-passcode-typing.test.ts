import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { TestContext } from 'node:test';
import { PASSCODE_PAUSE_MS, PasscodeTyping, watchPasscodeTyping } from '../../Web/src/lib/passcodeTyping.ts';

/** A page with a passcode field, on a clock the test moves. `reached` is what the rest of the page got. */
function page(t: TestContext) {
  class Element extends EventTarget {
    tagName = 'BODY';
    type = '';
    isConnected = true;
    disabled = false;
    isContentEditable = false;
    ownerDocument = { querySelector: () => null };
    closest(selectors: string) { return selectors.split(', ').includes(this.tagName.toLowerCase()) ? this : null; }
  }
  class Input extends Element {
    tagName = 'INPUT';
    type = 'password';
  }
  const globals = { window: new EventTarget(), document: new EventTarget(), HTMLElement: Element, HTMLInputElement: Input };
  for (const [name, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
    t.after(() => {
      if (original) Object.defineProperty(globalThis, name, original);
      else Reflect.deleteProperty(globalThis, name);
    });
  }
  let now = 0;
  const typing = watchPasscodeTyping(new PasscodeTyping(() => now));
  const reached: string[] = [];
  globals.window.addEventListener('keydown', (event) => reached.push((event as KeyboardEvent).key));
  globals.document.addEventListener('paste', () => reached.push('paste'));
  const body = new Element();
  const field = new Input();
  const send = (at: EventTarget, type: string, target: EventTarget, fields = {}) => {
    const event = Object.assign(new Event(type, { cancelable: true }), fields);
    Object.defineProperty(event, 'target', { value: target });
    at.dispatchEvent(event);
  };
  return {
    typing, body, field, reached,
    press: (keys: string[], target: EventTarget = body, modifiers = {}) => {
      for (const key of keys) send(globals.window, 'keydown', target, { key, metaKey: false, ctrlKey: false, altKey: false, ...modifiers });
      return reached.splice(0);
    },
    paste: (target: EventTarget = body) => {
      send(globals.document, 'paste', target);
      return reached.splice(0);
    },
    click: () => send(globals.window, 'pointerdown', body),
    wait: (ms: number) => { now += ms; },
  };
}

test('the rest of a passcode goes nowhere once its field has gone', (t) => {
  const f = page(t);
  assert.deepEqual(f.press(['1', '2'], f.field), ['1', '2']);
  f.field.isConnected = false;
  f.wait(PASSCODE_PAUSE_MS - 1);
  assert.deepEqual(f.press(['3', '4']), []);
  f.wait(PASSCODE_PAUSE_MS - 1);
  assert.deepEqual(f.press(['5', 'Backspace', 'Enter']), [], 'each key puts the end off');
  assert.deepEqual(f.paste(), []);
  assert.deepEqual(f.press(['r'], f.body, { metaKey: true }), ['r'], 'the browser’s shortcuts still work');
  assert.deepEqual(f.press(['Escape']), ['Escape']);
  f.wait(PASSCODE_PAUSE_MS + 1);
  assert.deepEqual(f.press(['6']), ['6'], 'after a pause the keyboard is the device’s again');
  assert.deepEqual(f.press(['7']), ['7']);
});

test('a click, another field and an open field take typing as before', (t) => {
  const f = page(t);
  f.press(['1'], f.field);
  assert.deepEqual(f.press(['a']), ['a'], 'the field is still there: the person moved the focus');
  f.field.disabled = true;
  const other = Object.assign(new (f.field.constructor as new () => typeof f.field)(), { type: 'text' });
  assert.deepEqual(f.press(['b'], other), ['b']);
  assert.deepEqual(f.press(['c']), []);
  f.click();
  assert.deepEqual(f.press(['d']), ['d']);
});

test('a keypad that closed by itself counts as a field that has gone', (t) => {
  const f = page(t);
  let open = true;
  f.typing.typed(() => open);
  open = false;
  assert.deepEqual(f.press(['1', '2']), []);
});
