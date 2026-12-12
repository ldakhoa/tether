import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  KEYBOARD_TIMEOUT_MS, canToggleKeyboard, keyboardTimeoutMessage, toggleKeyboard,
} from '../../Web/src/lib/keyboardToggle.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const phone = { id: 'A', name: 'Test iPhone' };
const answer = (text: string): RemoteResult => ({ type: 'tool', text, isError: false, truncated: false });

test('only an iPhone or iPad simulator on a host with the tool has the toggle', () => {
  const tools = new Set(['toggle_keyboard']);
  assert.equal(canToggleKeyboard({ kind: 'simulator', platform: 'ios' }, tools), true);
  assert.equal(canToggleKeyboard({ kind: 'simulator', platform: 'ipadOs' }, tools), true);
  assert.equal(canToggleKeyboard({ kind: 'simulator', platform: 'watchOs' }, tools), false);
  assert.equal(canToggleKeyboard({ kind: 'physical', platform: 'ios' }, tools), false);
  assert.equal(canToggleKeyboard({ kind: 'emulator', platform: 'android' }, tools), false);
  assert.equal(canToggleKeyboard({ kind: 'simulator', platform: 'ios' }, new Set()), false);
  assert.equal(canToggleKeyboard(null, tools), false);
});

test('the page says what the host answered', async () => {
  const said: string[] = [];
  const calls: string[] = [];
  await toggleKeyboard(async (id, tool) => {
    calls.push(`${tool} ${id}`);
    return answer('Showed the on-screen keyboard of Test iPhone.');
  }, phone, (message) => said.push(message));
  await toggleKeyboard(async () => { throw new Error('The device is shut down.'); }, phone,
    (message) => said.push(message));
  assert.deepEqual(calls, ['toggle_keyboard A']);
  assert.deepEqual(said, ['Showed the on-screen keyboard of Test iPhone.', 'The device is shut down.']);
});

test('a device silent for eight seconds is reported, and its late answer still is', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const said: string[] = [];
  let reply = (_: RemoteResult) => {};
  const done = toggleKeyboard(() => new Promise((resolve) => { reply = resolve; }), phone,
    (message) => said.push(message));
  t.mock.timers.tick(KEYBOARD_TIMEOUT_MS - 1);
  assert.deepEqual(said, []);
  t.mock.timers.tick(1);
  assert.equal(KEYBOARD_TIMEOUT_MS, 8000);
  assert.deepEqual(said, [keyboardTimeoutMessage('Test iPhone')]);
  reply(answer('Hid the on-screen keyboard of Test iPhone.'));
  await done;
  assert.equal(said[1], 'Hid the on-screen keyboard of Test iPhone.');
});

test('an answer in time leaves no notice behind', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const said: string[] = [];
  await toggleKeyboard(async () => answer('Done.'), phone, (message) => said.push(message));
  t.mock.timers.tick(KEYBOARD_TIMEOUT_MS * 2);
  assert.deepEqual(said, ['Done.']);
});
