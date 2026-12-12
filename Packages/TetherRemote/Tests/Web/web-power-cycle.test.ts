// Restart from the page: who it is offered for, what is asked, and what the page says while the
// device is off.

import assert from 'node:assert/strict';
import test from 'node:test';
import { deviceRowMenu } from '../../Web/src/lib/deviceActions.ts';
import type { RowMenuContext } from '../../Web/src/lib/deviceActions.ts';
import {
  canRestart,
  cycleFailed,
  cycleLate,
  cycleObserved,
  cyclePrompt,
  cycleStage,
  cycleSucceeded,
  startCycle,
} from '../../Web/src/lib/powerCycle.ts';
import type { PowerCycle } from '../../Web/src/lib/powerCycle.ts';
import type { Device } from '../../Web/src/types.ts';

const tools = new Set(['restart_device']);

const device = (overrides: Partial<Device> = {}): Device => ({
  id: '00000000-0000-0000-0000-00000000A001',
  name: 'Test iPhone',
  kind: 'simulator',
  platform: 'ios',
  state: 'booted',
  canBoot: true,
  ...overrides,
});
const emulator = device({ name: 'Test Pixel', kind: 'emulator', platform: 'android' });
const watch = device({ name: 'Test Watch', platform: 'watchOs' });
const phone = device({ name: 'Test Phone', kind: 'physical' });
const off = device({ state: 'shutdown' });

test('restart is offered for a running simulator, watch or emulator, and never for a real device', () => {
  assert.equal(canRestart(device(), tools), true);
  assert.equal(canRestart(watch, tools), true);
  assert.equal(canRestart(emulator, tools), true);
  assert.equal(canRestart(off, tools), false);
  assert.equal(canRestart(device({ state: 'booting' }), tools), false);
  assert.equal(canRestart(phone, tools), false);
  assert.equal(canRestart(device(), new Set()), false);
});

test('the question says what is lost and what stays', () => {
  const restart = cyclePrompt(device());
  assert.equal(restart.title, 'Restart “Test iPhone”?');
  assert.equal(restart.message, 'Everything running on it closes. Installed apps and their data stay.');
  assert.match(cyclePrompt(emulator).message, /without its saved state/);
});

const rowMenu = (entry: Device, offered = tools) => {
  const context: RowMenuContext = { tools: offered, mirroring: false, canCopy: false, busy: false };
  return deviceRowMenu(entry, context).flatMap((item) => (item === 'separator' ? [] : [item.label]));
};

test('a row offers Restart… for a simulator or an emulator', () => {
  assert.ok(rowMenu(device()).includes('Restart…'));
  assert.ok(rowMenu(emulator).includes('Restart…'));
  assert.ok(!rowMenu(phone).some((label) => label.startsWith('Restart')));
  // A host without the tool restarts from the row as before.
  assert.ok(rowMenu(device(), new Set()).includes('Restart'));
});

const after = (cycle: PowerCycle | null): PowerCycle => {
  assert.ok(cycle);
  return cycle;
};

test('a restart stands in place of the picture until the answer says it worked', () => {
  let cycle = startCycle('restart', device());
  assert.deepEqual(cycleStage(cycle), { title: '', text: 'Restarting…', style: 'busy' });
  cycle = after(cycleObserved(cycle, off).cycle);
  cycle = after(cycleObserved(cycle, device({ state: 'booting' })).cycle);
  // The device list can say booted before the device is ready: the answer decides.
  cycle = after(cycleObserved(cycle, device()).cycle);
  assert.deepEqual(cycleSucceeded(cycle), { cycle: null, toast: undefined });
});

test('without an answer in time it says so, and follows the device when it comes back late', () => {
  let cycle = cycleLate(startCycle('restart', device()));
  assert.match(cycleStage(cycle).text, /has not heard yet that Test iPhone is back/);
  // Not yet off: still running is not "back".
  cycle = after(cycleObserved(cycle, device()).cycle);
  cycle = after(cycleObserved(cycle, off).cycle);
  assert.equal(cycleObserved(cycle, device()).cycle, null);
});

test('a host that is still at it has not failed', () => {
  const step = cycleFailed(
    startCycle('restart', device()),
    'restart_device took longer than 6 minutes. Tether is still at it.',
    off,
    false,
  );
  assert.equal(after(step.cycle).late, true);
  assert.equal(after(step.cycle).failure, null);
});

test('a device that does not come back says it was not restarted, and why', () => {
  const step = cycleFailed(
    startCycle('restart', device()),
    'Test iPhone was not restarted: it shut down and did not start again. No space left.',
    off,
    false,
  );
  const cycle = after(step.cycle);
  assert.deepEqual(cycleStage(cycle), {
    title: 'Test iPhone was not restarted',
    text: 'It shut down and did not start again. No space left.',
    style: 'warning',
  });
  // Started some other way, the message goes.
  assert.equal(cycleObserved(cycle, device()).cycle, null);
});

test('a refusal leaves a running device its picture and says why once', () => {
  const step = cycleFailed(startCycle('restart', device()), 'The call was cancelled.', device(), false);
  assert.equal(step.cycle, null);
  assert.equal(step.toast, 'Test iPhone was not restarted. The call was cancelled.');
});

test('a dropped connection is not a failure: the device is still followed', () => {
  const lost = after(cycleFailed(startCycle('restart', device()), 'The connection to Tether was lost.', device(), true).cycle);
  assert.match(cycleStage(lost).text, /connection to Tether dropped/);
  // Back while this page was away, without having been seen off: ask the person to look.
  const unseen = cycleObserved(lost, device());
  assert.equal(unseen.cycle, null);
  assert.match(unseen.toast ?? '', /Check that Test iPhone was restarted/);
  const seen = after(cycleObserved(lost, off).cycle);
  assert.deepEqual(cycleObserved(seen, device()), { cycle: null });
});

test('a device that leaves the list takes its cycle with it', () => {
  assert.equal(cycleObserved(startCycle('restart', device()), undefined).cycle, null);
});
