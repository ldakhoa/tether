import assert from 'node:assert/strict';
import { test } from 'node:test';
import { inspect } from 'node:util';
import { DemoHost } from '../../Web/src/demo/host.ts';
import { IPHONE_ID } from '../../Web/src/demo/screens.ts';
import { requestedUnlock } from '../../Web/src/demo/storage.ts';
import { flowInput } from '../../Web/src/lib/flowCapture.ts';
import {
  KEYS_PER_CALL, KeypadSession, LONGEST_PASSCODE, LOCK_KEPT_MS, LOCK_RETRY_MS, LOCK_WATCH_MS, LockWatch, PASSCODE_KEYPAD_TOOL,
  PasscodeDraft, UNLOCK_CHECK_MS, canUseKeypad, keypadControls, keypadKeyFor, readKeypadReply, screenButtonPlace,
} from '../../Web/src/lib/passcodeKeypad.ts';
import type { KeypadKey, KeypadRequest } from '../../Web/src/lib/passcodeKeypad.ts';
import { callToolMessage } from '../../Web/src/lib/tools.ts';
import { RemoteRequestError } from '../../Web/src/types.ts';
import type { Device, RemoteResult } from '../../Web/src/types.ts';

const tool = (text: string, isError = false) => ({ type: 'tool', text, images: [], isError, truncated: false }) as unknown as RemoteResult;
const reply = (result: string, fields: Record<string, unknown> = {}) => tool(JSON.stringify({
  result, locked: true, saved: 'none', touch_id_available: true, saved_allowed: false, ...fields,
}));
const settle = () => new Promise((resolve) => setImmediate(resolve));

let devices = 0;
/** A keypad whose calls the test answers, on a clock the test moves. */
function harness(deviceId = `device-${devices += 1}`) {
  const calls: { request: KeypadRequest; answer: (value: RemoteResult) => void; refuse: (error: Error) => void }[] = [];
  const said: string[] = [];
  const timers: { run: () => void; ms: number }[] = [];
  let closes = 0;
  const session = new KeypadSession({
    deviceId, deviceName: 'Test iPhone',
    call: (request) => new Promise((answer, refuse) => { calls.push({ request, answer, refuse }); }),
    close: () => { closes += 1; },
    say: (message) => said.push(message),
    setTimer: (run, ms) => {
      const timer = { run, ms };
      timers.push(timer);
      return timer;
    },
    clearTimer: (timer) => {
      const index = timers.indexOf(timer as (typeof timers)[number]);
      if (index >= 0) timers.splice(index, 1);
    },
  });
  const type = (keys: string) => { for (const key of keys) session.press(key as KeypadKey); };
  const answer = async (value: RemoteResult) => {
    calls.at(-1)?.answer(value);
    await settle();
  };
  const refuse = async (message: string, code?: string) => {
    calls.at(-1)?.refuse(code ? new RemoteRequestError(code, message) : new Error(message));
    await settle();
  };
  return {
    session, calls, said, timers, type, answer, refuse, deviceId,
    get state() { return session.getSnapshot(); },
    get closes() { return closes; },
    requests: () => calls.map((call) => call.request),
  };
}

async function opened(fields: Record<string, unknown> = {}) {
  const keypad = harness();
  await keypad.answer(reply('ready', fields));
  return keypad;
}

test('keys go out in the order of the clicks, one call at a time, none lost', async () => {
  const keypad = harness();
  assert.deepEqual(keypad.requests(), [{ action: 'open' }]);
  keypad.type('12');
  keypad.session.press('delete');
  assert.equal(keypad.calls.length, 1, 'keys wait for the keypad to open');
  await keypad.answer(reply('ready'));
  assert.deepEqual(keypad.requests()[1], { action: 'press', keys: ['1', '2', 'delete'] });
  keypad.type('34');
  keypad.session.press('return');
  await settle();
  assert.equal(keypad.calls.length, 2);
  await keypad.answer(reply('sent'));
  assert.deepEqual(keypad.requests()[2], { action: 'press', keys: ['3', '4', 'return'] });
  await keypad.answer(reply('sent'));
  assert.equal(keypad.calls.length, 3);
  keypad.session.close();
});

test('a call carries no more keys than Tether takes', async () => {
  const keypad = await opened();
  keypad.type('1');
  keypad.type('2'.repeat(KEYS_PER_CALL + 3));
  await keypad.answer(reply('sent'));
  await keypad.answer(reply('sent'));
  await keypad.answer(reply('sent'));
  assert.deepEqual(keypad.requests().slice(1).map((request) => request.action === 'press' && request.keys.length), [1, KEYS_PER_CALL, 3]);
  keypad.session.close();
});

test('shortly after the last key it asks once whether the device unlocked', async () => {
  const keypad = await opened();
  keypad.type('123');
  await keypad.answer(reply('sent'));
  await keypad.answer(reply('sent'));
  assert.equal(keypad.timers.length, 0, 'no passcode is this short');
  keypad.type('4');
  await keypad.answer(reply('sent'));
  assert.deepEqual(keypad.timers.map((timer) => timer.ms), [UNLOCK_CHECK_MS]);
  keypad.type('5');
  assert.equal(keypad.timers.length, 0, 'another key puts it off');
  // Only `status` asks the device: what a press says of the lock is an older reading.
  await keypad.answer(reply('sent', { locked: false }));
  assert.equal(keypad.closes, 0);
  keypad.timers.pop()!.run();
  assert.deepEqual(keypad.requests().at(-1), { action: 'status' });
  await keypad.answer(reply('ready', { locked: true }));
  assert.equal(keypad.timers.length, 0, 'once');
  assert.equal(keypad.closes, 0);

  keypad.type('6');
  await keypad.answer(reply('sent'));
  keypad.timers.pop()!.run();
  // Typed while the question is on its way: it would go into an app of the unlocked device.
  keypad.type('7');
  await keypad.answer(reply('ready', { locked: false }));
  assert.deepEqual(keypad.requests().at(-1), { action: 'status' });
  assert.equal(keypad.closes, 1);
  assert.deepEqual(keypad.said, ['Unlocked Test iPhone.']);
});

test('with Remember the code is collected, sent once when complete and forgotten', async () => {
  const keypad = await opened();
  keypad.session.setRemember(true);
  keypad.type('12345');
  keypad.session.press('return');
  keypad.session.press('delete');
  assert.equal(keypad.calls.length, 1, 'nothing leaves the page before the code is complete');
  assert.equal(keypad.state.count, 4);
  keypad.type('67');
  assert.deepEqual(keypad.requests().at(-1), { action: 'enter', code: '123467', remember: 'touch_id' });
  assert.equal(keypad.state.count, 0);
  assert.equal(keypad.state.working, true);
  keypad.type('99');
  await keypad.answer(reply('still_locked'));
  assert.equal(keypad.calls.length, 2, 'never sent again');
  assert.equal(keypad.state.count, 0);
  assert.equal(keypad.state.working, false);
  assert.match(keypad.state.notice, /Still locked\. Check the passcode/);

  keypad.session.setLength(4);
  keypad.session.setRequireTouchId(false);
  keypad.type('4321');
  assert.deepEqual(keypad.requests().at(-1), { action: 'enter', code: '4321', remember: 'without_touch_id' });
  await keypad.answer(reply('unlocked', { locked: false, saved: 'without_touch_id' }));
  assert.equal(keypad.closes, 1);
  assert.deepEqual(keypad.said, ['Unlocked Test iPhone. Its passcode is saved on the Mac.']);
});

test('a remembered code of another length is complete with Return', async () => {
  const keypad = await opened();
  keypad.session.setRemember(true);
  assert.equal(keypadControls(keypad.state).returnDisabled, true, 'six digits go by themselves');
  keypad.session.setLength(null);
  assert.equal(keypadControls(keypad.state).returnDisabled, true, 'nothing to send');
  keypad.session.press('return');
  keypad.type('123456789');
  assert.equal(keypad.calls.length, 1);
  assert.equal(keypadControls(keypad.state).returnDisabled, false);
  keypad.session.press('return');
  assert.deepEqual(keypad.requests().at(-1), { action: 'enter', code: '123456789', remember: 'touch_id' });
  assert.equal(keypad.state.count, 0);
  await keypad.answer(reply('unlocked', { locked: false }));
});

test('a passcode with letters goes out whole, and is saved only when asked', async () => {
  const keypad = await opened();
  keypad.type('12');
  await keypad.answer(reply('sent'));
  await keypad.answer(reply('sent'));
  keypad.session.setEntry('keyboard');
  const before = keypad.calls.length;
  for (const wrong of ['', 'pässword', 'a\tb', '4'.repeat(LONGEST_PASSCODE + 1)]) keypad.session.enter(wrong);
  assert.equal(keypad.calls.length, before);
  assert.match(keypad.state.notice, /US keyboard/);
  keypad.session.enter('Lake side-7!');
  assert.deepEqual(keypad.requests().at(-1), { action: 'enter', code: 'Lake side-7!' });
  await keypad.answer(reply('still_locked'));
  assert.match(keypad.state.notice, /Still locked/);
  keypad.session.enter('Lake side-8!');
  await keypad.answer(reply('unlocked', { locked: false }));
  assert.deepEqual(keypad.said, ['Unlocked Test iPhone.']);

  const saving = await opened();
  saving.session.setEntry('keyboard');
  saving.session.setRemember(true);
  saving.session.enter('Lake side-7!');
  assert.deepEqual(saving.requests().at(-1), { action: 'enter', code: 'Lake side-7!', remember: 'touch_id' });
  assert.doesNotMatch(JSON.stringify(saving.state), /Lake/);
  await saving.answer(reply('unlocked', { locked: false, saved: 'touch_id' }));
  assert.deepEqual(saving.said, ['Unlocked Test iPhone. Its passcode is saved on the Mac.']);
});

test('without Touch ID on the Mac a passcode is saved without it', async () => {
  const keypad = await opened({ touch_id_available: false });
  keypad.session.setRemember(true);
  assert.equal(keypadControls(keypad.state).touchId, false);
  assert.match(keypadControls(keypad.state).warning, /Anyone using the Mac/);
  keypad.type('123456');
  assert.deepEqual(keypad.requests().at(-1), { action: 'enter', code: '123456', remember: 'without_touch_id' });
  await keypad.answer(reply('unlocked_not_saved', { locked: false }));
  assert.deepEqual(keypad.said, ['Unlocked Test iPhone, but its passcode wasn’t saved.']);
});

test('a key that did not go out disables the keypad, and nothing more is sent', async () => {
  const keypad = await opened();
  keypad.type('12');
  await keypad.answer(tool('The device was disconnected.', true));
  assert.equal(keypad.state.failed, true);
  assert.equal(keypad.state.notice, 'The device was disconnected.');
  assert.equal(keypadControls(keypad.state).keysDisabled, true);
  assert.match(keypadControls(keypad.state).hint, /Unlock the device itself/);
  keypad.type('34');
  assert.equal(keypad.calls.length, 2);
  keypad.session.close();
});

test('while somebody else types, nothing is sent, and the next key begins again', async () => {
  const keypad = await opened();
  keypad.type('1');
  await keypad.answer(reply('sent'));
  keypad.type('2');
  keypad.type('3');
  await keypad.refuse('Someone else is entering this passcode.', 'busy');
  assert.deepEqual([keypad.state.failed, keypad.state.count, keypad.state.notice], [false, 0, 'Someone else is entering this passcode.']);
  assert.equal(keypad.calls.length, 3, 'the keypad does not open itself, which would empty the other one’s field');
  keypad.type('45');
  assert.deepEqual(keypad.requests().at(-1), { action: 'open' });
  await keypad.refuse('Someone else is entering this passcode.', 'busy');
  assert.equal(keypad.calls.length, 4);
  keypad.type('6');
  await keypad.answer(reply('ready'));
  assert.deepEqual(keypad.requests().at(-1), { action: 'press', keys: ['6'] });
  await keypad.answer(reply('sent'));
  assert.deepEqual([keypad.state.count, keypad.state.notice], [1, '']);
  keypad.session.close();

  // Also when it was so from the start.
  const second = harness();
  await second.refuse('Someone else is entering this passcode.', 'busy');
  assert.deepEqual([second.state.failed, second.state.working], [false, false]);
  second.type('7');
  assert.deepEqual(second.requests(), [{ action: 'open' }, { action: 'open' }]);
  second.session.close();
});

test('after a whole code the keypad opens again for the next key', async () => {
  const keypad = await opened({ saved: 'touch_id' });
  keypad.type('1');
  await keypad.answer(reply('sent', { saved: 'touch_id' }));
  keypad.session.useSaved();
  await keypad.answer(reply('still_locked', { saved: 'touch_id' }));
  assert.equal(keypad.calls.length, 3);
  keypad.type('2');
  assert.deepEqual(keypad.requests().at(-1), { action: 'open' });
  await keypad.answer(reply('ready', { saved: 'touch_id' }));
  assert.deepEqual(keypad.requests().at(-1), { action: 'press', keys: ['2'] });
  keypad.session.close();
});

test('closing cancels nothing that was asked for, and says how it ended', async () => {
  const keypad = await opened({ saved: 'touch_id' });
  keypad.session.useSaved();
  assert.deepEqual(keypad.requests().at(-1), { action: 'saved' });
  keypad.session.close();
  await keypad.answer(reply('still_locked', { saved: 'touch_id' }));
  assert.match(keypad.said[0], /^Couldn’t unlock Test iPhone\. Still locked\./);
  assert.equal(keypad.closes, 0);

  const typed = await opened();
  typed.type('1');
  typed.type('23');
  typed.session.close();
  await typed.answer(reply('sent'));
  assert.deepEqual(typed.requests().at(-1), { action: 'press', keys: ['2', '3'] });
  await typed.refuse('No.');
  assert.deepEqual(typed.said, ['Couldn’t unlock Test iPhone. No.']);
});

test('closing drops what was collected and asks nothing more', async () => {
  const keypad = await opened();
  keypad.session.setRemember(true);
  keypad.type('12345');
  keypad.session.close();
  assert.equal(keypad.state.count, 0);
  keypad.type('6');
  assert.equal(keypad.calls.length, 1);

  const typed = await opened();
  typed.type('1234');
  await typed.answer(reply('sent'));
  typed.session.close();
  assert.equal(typed.timers.length, 0);
});

test('a keypad opened again waits for what the last one asked for, then starts fresh', async () => {
  const first = await opened({ saved: 'touch_id' });
  first.session.useSaved();
  first.session.close();
  const second = harness(first.deviceId);
  assert.equal(second.state.working, true);
  assert.equal(second.calls.length, 0, 'one call at a time on a device');
  await first.refuse('The fingerprint was not recognized.');
  await settle();
  assert.deepEqual(second.requests(), [{ action: 'open' }]);
  await second.answer(reply('ready'));
  assert.equal(second.state.working, false);
  assert.equal(second.state.failed, false);
  second.session.close();
});

test('a Touch ID prompt that is dismissed leaves the keypad usable; a lost code does not', async () => {
  const keypad = await opened({ saved: 'touch_id' });
  keypad.session.useSaved();
  await keypad.answer(tool('Touch ID was cancelled at the Mac.', true));
  assert.equal(keypad.state.failed, false);
  assert.equal(keypad.state.working, false);
  assert.equal(keypad.state.notice, 'Touch ID was cancelled at the Mac.');
  keypad.session.forget();
  await keypad.answer(reply('ready'));
  assert.equal(keypadControls(keypad.state).remember, true);

  keypad.session.setRemember(true);
  keypad.type('123456');
  await keypad.refuse('The connection to Tether was lost.');
  assert.equal(keypad.state.failed, true);
  assert.match(keypad.state.notice, /couldn’t tell whether the passcode arrived/);
  keypad.session.close();
});

test('a device that is not locked closes the keypad, once the device itself says so', async () => {
  const keypad = harness();
  keypad.type('1');
  await keypad.answer(reply('ready', { locked: false }));
  assert.deepEqual(keypad.requests().at(-1), { action: 'status' }, 'asked before any digit goes out');
  await keypad.answer(reply('ready', { locked: false }));
  assert.equal(keypad.calls.length, 2);
  assert.equal(keypad.closes, 1);
  assert.deepEqual(keypad.said, ['Test iPhone isn’t locked.']);

  const stale = harness();
  stale.type('1');
  await stale.answer(reply('ready', { locked: false }));
  await stale.answer(reply('ready', { locked: true }));
  assert.deepEqual(stale.requests().at(-1), { action: 'press', keys: ['1'] });
  assert.equal(stale.closes, 0);
  stale.session.close();
});

test('the controls follow what is saved on the Mac', async () => {
  const controls = async (fields: Record<string, unknown>) => {
    const keypad = await opened(fields);
    const shown = keypadControls(keypad.state);
    keypad.session.close();
    return shown;
  };
  assert.equal((await controls({ saved: 'none' })).saved, null);
  assert.equal((await controls({ saved: 'none' })).remember, true);
  const unavailable = await controls({ saved: 'unavailable' });
  assert.deepEqual([unavailable.saved, unavailable.remember], [null, false]);
  const touchId = (await controls({ saved: 'touch_id' })).saved!;
  assert.equal(touchId.label, 'Unlock with Touch ID');
  assert.match(touchId.note, /the Mac’s Touch ID sensor/);
  const elsewhere = await controls({ saved: 'without_touch_id' });
  assert.equal(elsewhere.saved!.disabled, true);
  assert.match(elsewhere.saved!.note, /Enter it here once with Remember on/);
  assert.equal(elsewhere.remember, true);
  const allowed = await controls({ saved: 'without_touch_id', saved_allowed: true });
  assert.deepEqual(allowed.saved, { label: 'Unlock with Saved Passcode', note: '', disabled: false });
  assert.equal(allowed.remember, false);

  const keypad = await opened({ saved: 'without_touch_id' });
  keypad.session.useSaved();
  assert.equal(keypad.calls.length, 1, 'a passcode browsers may not use is not asked for');
  keypad.session.close();
});

test('a passcode saved elsewhere on the Mac is entered here once, and is used from then on', async () => {
  const keypad = await opened({ saved: 'without_touch_id' });
  keypad.session.setRemember(true);
  assert.equal(keypad.state.requireTouchId, false, 'it stays saved the way it was');
  keypad.type('123456');
  assert.deepEqual(keypad.requests().at(-1), { action: 'enter', code: '123456', remember: 'without_touch_id' });
  await keypad.answer(reply('unlocked', { locked: false, saved: 'without_touch_id', saved_allowed: true }));
  assert.equal(keypad.closes, 1);

  const next = await opened({ saved: 'without_touch_id', saved_allowed: true });
  next.session.useSaved();
  assert.deepEqual(next.requests().at(-1), { action: 'saved' });
  await next.answer(reply('unlocked', { locked: false, saved: 'without_touch_id', saved_allowed: true }));
  assert.equal(next.closes, 1);
});

test('the digits are in no snapshot, message or printed form', async () => {
  const keypad = await opened();
  keypad.session.setRemember(true);
  keypad.type('97531');
  assert.doesNotMatch(JSON.stringify(keypad.session) + JSON.stringify(keypad.state) + inspect(keypad.session, { depth: 9 }), /97531/);
  keypad.type('8');
  await keypad.refuse('Could not type 975318.');
  assert.doesNotMatch(keypad.state.notice + keypad.said.join(), /975318/);
  keypad.session.close();

  const draft = new PasscodeDraft();
  draft.setEnabled(true);
  draft.append('7');
  assert.equal(JSON.stringify(draft), '{}');
  draft.setLength(4);
  assert.equal(draft.count, 0);
});

test('a flow keeps nothing of the keypad', () => {
  for (const request of [{ action: 'press', keys: ['1'] }, { action: 'enter', code: '123456' }]) {
    assert.equal(flowInput(callToolMessage(1, 'device', PASSCODE_KEYPAD_TOOL, request)), null);
  }
});

test('replies are read strictly, and an unreadable one is not repeated', () => {
  assert.deepEqual(readKeypadReply(reply('ready', { locked: null, saved: 'later', message: ' Fine. ' })), {
    result: 'ready', locked: null, saved: 'unavailable', touchIdAvailable: true, savedAllowed: false, message: 'Fine.',
  });
  for (const text of ['123456', 'null', '{"result":"other"}', 'no JSON']) {
    assert.throws(() => readKeypadReply(tool(text)), { message: 'Tether sent a keypad reply the page cannot read.' });
  }
  assert.throws(() => readKeypadReply(tool('Tether is busy.', true)), /Tether is busy/);
});

test('the keyboard types the passcode and nothing else reaches the page', () => {
  const press = (key: string, onPushButton = false, modifiers = {}) =>
    keypadKeyFor({ key, metaKey: false, ctrlKey: false, altKey: false, isComposing: false, ...modifiers }, onPushButton);
  assert.equal(press('7'), '7');
  assert.equal(press('Backspace'), 'delete');
  assert.equal(press('Enter'), 'return');
  assert.equal(press('Enter', true), 'pass');
  assert.equal(press('Escape'), 'close');
  assert.equal(press('Tab'), 'pass');
  assert.equal(press('r'), 'swallow');
  assert.equal(press('1', false, { metaKey: true }), 'pass');
});

test('the keypad is for a connected real iPhone or iPad, where Tether offers it', () => {
  const tools = new Set([PASSCODE_KEYPAD_TOOL]);
  const phone = { id: 'a', name: 'Test iPhone', kind: 'physical', platform: 'ios', state: 'booted' } as Device;
  assert.equal(canUseKeypad(phone, tools), true);
  assert.equal(canUseKeypad({ ...phone, platform: 'ipadOs' }, tools), true);
  assert.equal(canUseKeypad(phone, new Set(['request_unlock'])), false);
  assert.equal(canUseKeypad({ ...phone, state: 'shutdown' }, tools), false);
  assert.equal(canUseKeypad({ ...phone, kind: 'simulator' }, tools), false);
  assert.equal(canUseKeypad(null, tools), false);
});

test('the demo shows the keypad only when its address asks', async () => {
  assert.equal(requestedUnlock('?unlock=touch_id'), 'touch_id');
  assert.equal(requestedUnlock('?unlock=1234'), null);
  const render = async () => new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);
  const plain = new DemoHost({ render, screenshot: render, agent: false });
  assert.ok(plain.devices.every((device) => device.spec.kind !== 'physical'));

  const host = new DemoHost({ render, screenshot: render, agent: false, unlock: 'none' });
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const events: any[] = [];
  const client = host.connect((event) => events.push(event));
  const ask = async (type: string, args: object = {}) => {
    const requestId = events.length + 1;
    client.handle({ type, requestId, deviceId: IPHONE_ID, tool: PASSCODE_KEYPAD_TOOL, argumentsJson: JSON.stringify(args) } as { type: string });
    return events.find((event) => event.requestId === requestId).result;
  };
  assert.ok((await ask('listTools')).tools.some((entry: { name: string }) => entry.name === PASSCODE_KEYPAD_TOOL));
  assert.equal(readKeypadReply(await ask('callTool', { action: 'open' })).locked, true);
  assert.equal(readKeypadReply(await ask('callTool', { action: 'press', keys: [...'123456'] })).result, 'sent');
  assert.equal(readKeypadReply(await ask('callTool', { action: 'status' })).locked, false);
  assert.throws(() => readKeypadReply({ type: 'tool', text: 'Send 1 to 32 keys.', isError: true } as RemoteResult), /1 to 32/);
});

/** A watch of one device's lock whose questions the test answers, on a clock the test moves. */
function lockHarness() {
  const deviceId = `device-${devices += 1}`;
  const calls: { deviceId: string; request: KeypadRequest; answer: (value: RemoteResult) => void; refuse: (error: Error) => void }[] = [];
  const timers: { run: () => void; at: number }[] = [];
  let now = 1000;
  const watch = new LockWatch({
    call: (id, request) => new Promise((answer, refuse) => { calls.push({ deviceId: id, request, answer, refuse }); }),
    now: () => now,
    setTimer: (run, ms) => {
      const timer = { run, at: now + ms };
      timers.push(timer);
      return timer;
    },
    clearTimer: (timer) => { timers.splice(timers.indexOf(timer as (typeof timers)[number]), 1); },
  });
  const pass = async (ms: number) => {
    const end = now + ms;
    for (;;) {
      const next = timers.filter((timer) => timer.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!next) break;
      now = next.at;
      timers.splice(timers.indexOf(next), 1);
      next.run();
      await settle();
    }
    now = end;
  };
  const answer = async (locked: boolean | null, call = calls.at(-1)!) => {
    call.answer(reply('ready', { locked }));
    await settle();
  };
  return { watch, deviceId, calls, timers, pass, answer, get locked() { return watch.getSnapshot() === deviceId; } };
}

test('the page asks at once whether the device is locked, then 3 seconds after each answer', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  assert.deepEqual(lock.calls.map((call) => call.request), [{ action: 'status' }]);
  await lock.pass(60_000);
  assert.equal(lock.calls.length, 1, 'one question at a time, however long the answer takes');
  await lock.answer(true);
  assert.equal(lock.locked, true);
  await lock.pass(LOCK_WATCH_MS - 1);
  assert.equal(lock.calls.length, 1);
  await lock.pass(1);
  assert.equal(lock.calls.length, 2);
  await lock.answer(false);
  assert.equal(lock.locked, false);
  lock.watch.watch(null);
  assert.equal(lock.timers.length, 0);
});

test('a hidden page or an open keypad stops the questions, and a late answer is dropped', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  await lock.answer(true);
  await lock.pass(LOCK_WATCH_MS);
  lock.watch.watch(lock.deviceId, true);
  await lock.answer(false);
  assert.equal(lock.locked, true, 'the button and the keypad on it stay');
  await lock.pass(60_000);
  assert.equal(lock.calls.length, 2);
  lock.watch.watch(lock.deviceId, false);
  assert.equal(lock.calls.length, 3, 'asked again right away');
  lock.watch.unlocked();
  assert.equal(lock.locked, false);
  lock.watch.watch(null);
});

test('questions left by a page that comes and goes are not asked one after the other', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  for (let round = 0; round < 3; round += 1) {
    lock.watch.watch(lock.deviceId, true);
    lock.watch.watch(lock.deviceId, false);
  }
  assert.equal(lock.calls.length, 1);
  await lock.answer(true);
  await settle();
  assert.equal(lock.calls.length, 2);
  assert.equal(lock.locked, false, 'the first answer came too late');
  await lock.answer(true);
  assert.equal(lock.locked, true);
  assert.equal(lock.calls.length, 2);
  lock.watch.watch(null);
});

test('another device starts unknown, and the first one’s answer is dropped', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  await lock.answer(true);
  await lock.pass(LOCK_WATCH_MS);
  const other = `${lock.deviceId}-other`;
  lock.watch.watch(other);
  assert.equal(lock.watch.getSnapshot(), null);
  assert.equal(lock.calls.at(-1)!.deviceId, other);
  await lock.answer(true, lock.calls[1]);
  assert.equal(lock.watch.getSnapshot(), null);
  await lock.answer(true);
  assert.equal(lock.watch.getSnapshot(), other);
  lock.watch.watch(null);
  assert.equal(lock.watch.getSnapshot(), null);
});

test('after a refusal the page waits 30 seconds', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  await lock.answer(true);
  await lock.pass(LOCK_WATCH_MS);
  lock.calls.at(-1)!.answer(tool('Another request is on its way.', true));
  await settle();
  assert.equal(lock.locked, true, 'it was locked a moment ago');
  await lock.pass(LOCK_KEPT_MS);
  assert.equal(lock.locked, false);
  await lock.pass(LOCK_RETRY_MS - LOCK_KEPT_MS - 1);
  assert.equal(lock.calls.length, 2);
  await lock.pass(1);
  assert.equal(lock.calls.length, 3);
  lock.calls.at(-1)!.refuse(new Error('Lost.'));
  await settle();
  await lock.pass(LOCK_RETRY_MS - 1);
  assert.equal(lock.calls.length, 3);
  lock.watch.watch(null);
});

test('while Tether cannot tell, a locked device counts as locked for 10 seconds', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  await lock.answer(null);
  assert.equal(lock.locked, false);
  await lock.pass(LOCK_WATCH_MS);
  await lock.answer(true);
  for (let waited = LOCK_WATCH_MS; waited < LOCK_KEPT_MS; waited += LOCK_WATCH_MS) {
    await lock.pass(LOCK_WATCH_MS);
    await lock.answer(null);
    assert.equal(lock.locked, true);
  }
  await lock.pass(LOCK_WATCH_MS);
  assert.equal(lock.locked, false);
  lock.watch.watch(null);
});

test('a keypad on the device being followed opens with the saved passcode’s button in place', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  lock.calls.at(-1)!.answer(reply('ready', { locked: true, saved: 'without_touch_id', saved_allowed: true }));
  await settle();
  const keypad = harness(lock.deviceId);
  lock.watch.watch(lock.deviceId, true);
  const saved = keypadControls(keypad.state).saved;
  assert.equal(saved?.label, 'Unlock with Saved Passcode');
  assert.equal(saved?.disabled, false);
  assert.deepEqual(keypad.requests(), [{ action: 'open' }], 'the device’s own keypad is not up yet');
  keypad.session.useSaved();
  assert.equal(keypad.state.working, true);
  await keypad.answer(reply('ready', { saved: 'without_touch_id', saved_allowed: true }));
  assert.deepEqual(keypad.requests(), [{ action: 'open' }, { action: 'saved' }]);
  await keypad.answer(reply('unlocked', { locked: false, saved: 'without_touch_id', saved_allowed: true }));
  assert.equal(keypad.closes, 1);
  lock.watch.watch(null);
});

test('the next keypad opens with what the last one learned, until another device is followed', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  await lock.answer(true);
  const first = harness(lock.deviceId);
  lock.watch.watch(lock.deviceId, true);
  assert.equal(first.state.status?.saved, 'none');
  await first.answer(reply('ready', { saved: 'touch_id' }));
  first.session.close();
  const second = harness(lock.deviceId);
  assert.equal(keypadControls(second.state).saved?.label, 'Unlock with Touch ID');
  await second.answer(reply('ready', { saved: 'touch_id' }));
  second.session.close();
  lock.watch.watch(null);
  assert.equal(harness(lock.deviceId).state.status, null);
});

test('a keypad and the questions about the lock share one line', async () => {
  const lock = lockHarness();
  lock.watch.watch(lock.deviceId);
  const keypad = harness(lock.deviceId);
  lock.watch.watch(lock.deviceId, true);
  assert.equal(keypad.state.working, false, 'its keys can be used meanwhile');
  keypad.type('1');
  assert.equal(keypad.calls.length, 0);
  await lock.answer(true);
  assert.deepEqual(keypad.requests(), [{ action: 'open' }]);
  keypad.session.close();
  lock.watch.watch(lock.deviceId, false);
  assert.equal(lock.calls.length, 1);
  await keypad.answer(reply('ready'));
  await keypad.answer(reply('sent'));
  await settle();
  assert.equal(lock.calls.length, 2);
  await lock.answer(true);
  lock.watch.watch(null);
});

test('the button on the screen sits below the Dynamic Island or the status bar', () => {
  const screen = { x: 100, y: 50, width: 201, height: 437 };
  const place = screenButtonPlace(screen, { width: 402, height: 874 });
  assert.deepEqual([place.left, place.top, place.width], [100, 81, 201]);
  assert.equal(screenButtonPlace(screen, { width: 402, height: 670 }).top < place.top, true);
  assert.equal(screenButtonPlace({ ...screen, width: 437, height: 201 }, { width: 874, height: 402 }).top, 56);
  assert.ok(screenButtonPlace({ ...screen, width: 60 }, null).fit < 1, 'smaller on a tiny screen');
});
