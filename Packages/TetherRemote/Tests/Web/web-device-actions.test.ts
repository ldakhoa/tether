import assert from 'node:assert/strict';
import test from 'node:test';
import {
  ORIENTATIONS,
  UNMUTED_VOLUME,
  assistantButton,
  buttonNote,
  canColdBoot,
  canDelete,
  canMute,
  canRequestUnlock,
  canRename,
  canWipeData,
  deletePrompt,
  deviceRowMenu,
  eraseCandidate,
  identifierLabel,
  muteArguments,
  muteMenuItem,
  muteProgress,
  renameArguments,
  renameProblem,
  shutDownPrompt,
  systemMenuItems,
  volumeFrom,
  wipeDataPrompt,
} from '../../Web/src/lib/deviceActions.ts';
import type { RowMenuContext, RowMenuEntry } from '../../Web/src/lib/deviceActions.ts';
import type { Device, RemoteResult } from '../../Web/src/types.ts';

const emulator = (overrides: Partial<Device> = {}): Device => ({
  id: 'Test_Pixel',
  name: 'Test Pixel',
  kind: 'emulator',
  platform: 'android',
  state: 'shutdown',
  canBoot: true,
  ...overrides,
});

const simulator = (overrides: Partial<Device> = {}): Device => ({
  id: '00000000-0000-0000-0000-00000000A001',
  name: 'Test iPhone',
  kind: 'simulator',
  platform: 'ios',
  state: 'booted',
  canBoot: true,
  ...overrides,
});

const phone = (overrides: Partial<Device> = {}): Device => ({
  id: '00000000-0000-0000-0000-00000000A002',
  name: 'Test Phone',
  kind: 'physical',
  platform: 'ios',
  state: 'booted',
  canBoot: false,
  ...overrides,
});

const ALL_TOOLS = new Set([
  'boot_device', 'shutdown_device', 'edit_emulator', 'duplicate_emulator', 'system_action', 'set_device_setting',
  'rename_simulator', 'delete_simulator', 'wipe_emulator_data',
]);

const context = (overrides: Partial<RowMenuContext> = {}): RowMenuContext => ({
  tools: ALL_TOOLS,
  mirroring: false,
  canCopy: true,
  busy: false,
  ...overrides,
});

/** Each item's label, greyed-out ones in brackets and destructive ones marked with !. */
const labels = (entries: RowMenuEntry[]) => entries.map((entry) => {
  if (entry === 'separator') return '—';
  const label = entry.destructive ? `${entry.label}!` : entry.label;
  return entry.disabled ? `(${label})` : label;
});

test('a stopped simulator shows the Mac menu, with what needs it running greyed out', () => {
  assert.deepEqual(labels(deviceRowMenu(simulator({ state: 'shutdown' }), context())), [
    '(Open in New Window)', '(Reconnect)', '(Stop Mirroring)', '—',
    'Copy UDID', '—',
    'Rename…', 'Delete…!', '—',
    'Start',
  ]);
});

test('a stopped emulator offers every change, both erasing ones, and both ways to start', () => {
  assert.deepEqual(labels(deviceRowMenu(emulator(), context())), [
    '(Open in New Window)', '(Reconnect)', '(Stop Mirroring)', '—',
    'Copy AVD Name', '—',
    'Rename…', 'Edit…', 'Duplicate…', 'Wipe Data…!', 'Delete…!', '—',
    'Start', 'Cold Boot',
  ]);
});

test('a running device being mirrored offers the mirror, Restart and Shut Down…', () => {
  assert.deepEqual(labels(deviceRowMenu(simulator(), context({ mirroring: true }))), [
    'Open in New Window', 'Reconnect', 'Stop Mirroring', '—',
    'Copy UDID', '—',
    'Rename…', 'Delete…!', '—',
    'Restart', 'Shut Down…!',
  ]);
  // A running emulator is renamed and deleted as on the Mac; the rest waits until it is stopped.
  assert.deepEqual(labels(deviceRowMenu(emulator({ state: 'booted' }), context())), [
    'Open in New Window', '(Reconnect)', '(Stop Mirroring)', '—',
    'Copy AVD Name', '—',
    'Rename…', '(Edit…)', '(Duplicate…)', '(Wipe Data…!)', 'Delete…!', '—',
    'Restart', 'Shut Down…!',
  ]);
});

test('a stopped mirror can be reconnected but not stopped again', () => {
  const entries = deviceRowMenu(simulator(), context({ mirrorStopped: true }));
  assert.deepEqual(labels(entries).slice(0, 3), ['Open in New Window', 'Reconnect', '(Stop Mirroring)']);
});

test('the menu leaves out what the host does not offer, rather than greying it for good', () => {
  const none = new Set<string>();
  assert.deepEqual(labels(deviceRowMenu(emulator(), context({ tools: none, canCopy: false }))), [
    '(Open in New Window)', '(Reconnect)', '(Stop Mirroring)', '—', 'Start',
  ]);
  // Without boot_device there is no cold boot; Start uses the protocol's own Boot.
  assert.deepEqual(
    labels(deviceRowMenu(emulator(), context({ tools: new Set(['edit_emulator']), canCopy: false, canOpenWindow: false }))),
    ['(Reconnect)', '(Stop Mirroring)', '—', 'Edit…', '—', 'Start'],
  );
  // A device the host cannot start or stop offers no lifecycle at all.
  assert.deepEqual(
    labels(deviceRowMenu(simulator({ canBoot: false }), context({ canCopy: false, tools: none }))),
    ['Open in New Window', '(Reconnect)', '(Stop Mirroring)'],
  );
});

test('canvas and control actions stay in the mirror group and respect the host offer', () => {
  const tools = new Set(['get_device_control', 'set_up_device_control', 'remove_device_control']);
  const control = { enabled: true, hasTeam: false, live: true };
  assert.deepEqual(labels(deviceRowMenu(phone(), context({ tools, mirroring: true, canvas: 'member', control }))), [
    'Open in New Window', 'Remove from Canvas', 'Reconnect', 'Stop Mirroring', 'Control Settings…', '—', 'Copy UDID',
  ]);
  assert.deepEqual(labels(deviceRowMenu(phone(), context({ tools, canOpenWindow: false, canvas: 'full' }))), [
    '(Add to Canvas)', '(Reconnect)', '(Stop Mirroring)', 'Set Up Control…', '—', 'Copy UDID',
  ]);
  assert.ok(labels(deviceRowMenu(simulator(), context({ tools, canvas: 'available' }))).includes('Add to Canvas'));
  assert.ok(!deviceRowMenu(simulator(), context({ tools })).some(entry => entry !== 'separator' && entry.action === 'control'));
  tools.delete('remove_device_control');
  assert.ok(!deviceRowMenu(phone(), context({ tools, control })).some(entry => entry !== 'separator' && entry.action === 'control'));
});

test('a real device offers its mirror and copying, and nothing that changes or erases it', () => {
  assert.deepEqual(labels(deviceRowMenu(phone(), context({ mirroring: true }))), [
    'Open in New Window', 'Reconnect', 'Stop Mirroring', '—', 'Copy UDID',
  ]);
  assert.deepEqual(labels(deviceRowMenu(phone({ platform: 'android' }), context())), [
    'Open in New Window', '(Reconnect)', '(Stop Mirroring)', '—', 'Copy ADB Serial',
  ]);
  for (const device of [phone(), phone({ platform: 'android', state: 'shutdown' })]) {
    for (const entry of deviceRowMenu(device, context({ mirroring: true }))) {
      if (entry === 'separator') continue;
      assert.doesNotMatch(entry.label, /Rename|Edit|Duplicate|Delete|Wipe|Remove|Unpair|Erase|Start|Shut/);
      assert.equal(entry.destructive, undefined);
    }
  }
});

test('while a device starts or stops, everything that would start, change or erase it is greyed out', () => {
  assert.deepEqual(labels(deviceRowMenu(emulator(), context({ busy: true }))), [
    '(Open in New Window)', '(Reconnect)', '(Stop Mirroring)', '—',
    'Copy AVD Name', '—',
    '(Rename…)', '(Edit…)', '(Duplicate…)', '(Wipe Data…!)', '(Delete…!)', '—',
    '(Start)', '(Cold Boot)',
  ]);
  assert.deepEqual(labels(deviceRowMenu(simulator({ state: 'booting' }), context())), [
    '(Open in New Window)', '(Reconnect)', '(Stop Mirroring)', '—',
    'Copy UDID', '—',
    '(Rename…)', '(Delete…!)', '—',
    '(Start)',
  ]);
  // The mirror's items need a running device.
  const stopping = deviceRowMenu(simulator({ state: 'shuttingDown' }), context({ mirroring: true }));
  assert.deepEqual(labels(stopping).slice(0, 3), ['(Open in New Window)', '(Reconnect)', '(Stop Mirroring)']);
});

test('Rename, Delete, Wipe Data, Cold Boot and the identifier follow the device kind', () => {
  assert.equal(canRename(emulator(), ALL_TOOLS), true);
  assert.equal(canRename(emulator({ state: 'booted' }), ALL_TOOLS), true);
  assert.equal(canRename(simulator({ state: 'shutdown' }), ALL_TOOLS), true);
  assert.equal(canRename(simulator(), new Set(['edit_emulator'])), false);
  assert.equal(canRename(phone(), ALL_TOOLS), false);
  assert.equal(canDelete(simulator(), ALL_TOOLS), true);
  assert.equal(canDelete(emulator(), ALL_TOOLS), true);
  assert.equal(canDelete(simulator({ state: 'booting' }), ALL_TOOLS), false);
  assert.equal(canDelete(phone(), ALL_TOOLS), false);
  assert.equal(canDelete(simulator(), new Set()), false);
  assert.equal(canWipeData(emulator(), ALL_TOOLS), true);
  assert.equal(canWipeData(emulator({ state: 'booted' }), ALL_TOOLS), false);
  assert.equal(canWipeData(simulator({ state: 'shutdown' }), ALL_TOOLS), false);
  assert.equal(canWipeData(phone({ platform: 'android', state: 'shutdown' }), ALL_TOOLS), false);
  assert.equal(canColdBoot(emulator(), ALL_TOOLS), true);
  assert.equal(canColdBoot(emulator({ canBoot: false }), ALL_TOOLS), false);
  assert.equal(canColdBoot(simulator({ state: 'shutdown' }), ALL_TOOLS), false);
  assert.equal(identifierLabel(simulator()), 'UDID');
  assert.equal(identifierLabel(emulator()), 'AVD Name');
  assert.equal(identifierLabel(phone({ platform: 'android' })), 'ADB Serial');
});

test('Rename sends a trimmed new name that Tether would take, and nothing else', () => {
  const device = emulator();
  assert.deepEqual(renameArguments(device, '  Test Pixel 2 '), { name: 'Test Pixel 2' });
  assert.equal(renameArguments(device, 'Test Pixel'), null);
  assert.equal(renameArguments(device, '   '), null);
  assert.equal(renameProblem(device, 'Test Pixel'), null);
  assert.equal(renameProblem(device, ''), null);
  assert.match(renameProblem(device, 'bad/name') ?? '', /not "\/"/);
  assert.equal(renameArguments(device, 'bad/name'), null);
  assert.match(renameProblem(device, 'x'.repeat(65)) ?? '', /at most 64/);
  // A simulator's name follows the same rule, in its own words.
  assert.deepEqual(renameArguments(simulator(), 'Test iPhone 2'), { name: 'Test iPhone 2' });
  assert.match(renameProblem(simulator(), 'semi;colon') ?? '', /^A simulator name/);
  assert.match(renameProblem(emulator(), 'semi;colon') ?? '', /^An emulator name/);
});

test('Delete and Wipe Data ask in the Mac’s words and call the erasing tool with nothing else', () => {
  assert.deepEqual(deletePrompt(simulator()), {
    title: 'Delete “Test iPhone”?',
    message: 'The simulator and all of its apps and data will be deleted. This can’t be undone.',
    button: 'Delete',
    busyLabel: 'Deleting…',
    tool: 'delete_simulator',
  });
  assert.equal(
    deletePrompt(emulator()).message,
    'The Android emulator and all of its apps and data will be deleted. This can’t be undone.',
  );
  assert.deepEqual(wipeDataPrompt(emulator()), {
    title: 'Wipe the data of “Test Pixel”?',
    message: 'Every app and all the data on “Test Pixel” will be erased, and it will start as new on its next boot. '
      + 'The emulator and its settings stay. This can’t be undone.',
    button: 'Wipe Data',
    busyLabel: 'Wiping…',
    tool: 'wipe_emulator_data',
  });
});

test('an erase question goes away when its device leaves the list or no longer fits it', () => {
  const list = [simulator(), emulator(), phone()];
  assert.equal(eraseCandidate(list, null), null);
  assert.equal(eraseCandidate(list, { id: simulator().id, kind: 'delete' })?.name, 'Test iPhone');
  assert.equal(eraseCandidate(list, { id: 'Test_Pixel', kind: 'wipeData' })?.name, 'Test Pixel');
  assert.equal(eraseCandidate(list, { id: 'Gone', kind: 'delete' }), null);
  // A real device is never asked about, and a wipe needs the emulator shut down.
  assert.equal(eraseCandidate(list, { id: phone().id, kind: 'delete' }), null);
  assert.equal(eraseCandidate(list, { id: simulator().id, kind: 'wipeData' }), null);
  assert.equal(eraseCandidate([emulator({ state: 'booting' })], { id: 'Test_Pixel', kind: 'wipeData' }), null);
});

test('Shut Down asks as the Mac does', () => {
  assert.deepEqual(shutDownPrompt(simulator()), {
    title: 'Shut Down “Test iPhone”?',
    message: 'Apps running on it, and any agent using it, will stop.',
  });
});

test('the system items follow the Mac names for each platform and need system_action', () => {
  const names = (device: Device, tools = ALL_TOOLS) => systemMenuItems(device, tools).map((item) => `${item.label}=${item.action}`);
  assert.deepEqual(names(simulator()), [
    'Control Center=control_center', 'Notification Center=notification_center', 'Spotlight Search=spotlight',
  ]);
  assert.deepEqual(names(simulator({ platform: 'ipadOs' })).length, 3);
  assert.deepEqual(names(emulator({ state: 'booted' })), [
    'Quick Settings=control_center', 'Notification Shade=notification_center',
  ]);
  assert.deepEqual(names(simulator({ platform: 'watchOs' })), []);
  assert.deepEqual(names(phone()), []);
  assert.deepEqual(names(simulator(), new Set(['set_device_setting'])), []);
});

test('Mute is offered on iPhone and iPad simulators and turns the volume down, then back', () => {
  assert.equal(canMute(simulator(), ALL_TOOLS), true);
  assert.equal(canMute(simulator({ platform: 'watchOs' }), ALL_TOOLS), false);
  assert.equal(canMute(emulator({ state: 'booted' }), ALL_TOOLS), false);
  assert.equal(canMute(phone(), ALL_TOOLS), false);
  assert.equal(canMute(simulator(), new Set(['system_action'])), false);
  assert.deepEqual(muteArguments(true, 0.8), { setting: 'volume', value: 0 });
  assert.deepEqual(muteArguments(false, 0.8), { setting: 'volume', value: 0.8 });
  assert.deepEqual(muteArguments(false, null), { setting: 'volume', value: UNMUTED_VOLUME });
  assert.deepEqual(muteArguments(false, 0), { setting: 'volume', value: UNMUTED_VOLUME });
});

test('the volume is read from the settings JSON', () => {
  const reply = (value: unknown): RemoteResult => ({ type: 'tool', text: JSON.stringify(value), isError: false, truncated: false });
  assert.equal(volumeFrom(reply({ settings: { volume: { value: 0.25, supported: true } } })), 0.25);
  assert.equal(volumeFrom(reply({ settings: { volume: { value: null } } })), null);
  assert.equal(volumeFrom(reply({ settings: {} })), null);
  assert.equal(volumeFrom(reply({ settings: { volume: { value: 7 } } })), null);
});

test('the assistant button is Siri on Apple devices and Assistant on Android', () => {
  assert.deepEqual(assistantButton(simulator()), { label: 'Siri', button: 'siri' });
  assert.deepEqual(assistantButton(emulator()), { label: 'Assistant', button: 'siri' });
});

test('the orientation picker lists the four orientations in the Mac order', () => {
  assert.deepEqual(ORIENTATIONS.map((entry) => entry.label), ['Portrait', 'Landscape Left', 'Upside Down', 'Landscape Right']);
  assert.deepEqual(ORIENTATIONS.map((entry) => entry.value), ['portrait', 'landscapeLeft', 'portraitUpsideDown', 'landscapeRight']);
});

test('Mute shows that it is still stepping the volume and cannot be chosen twice', () => {
  assert.deepEqual(muteMenuItem(false, false), { label: 'Mute', disabled: false });
  assert.deepEqual(muteMenuItem(true, false), { label: 'Unmute', disabled: false });
  assert.deepEqual(muteMenuItem(false, true), { label: 'Muting…', disabled: true });
  assert.deepEqual(muteMenuItem(true, true), { label: 'Unmuting…', disabled: true });
  assert.match(muteProgress('Test iPhone', true, false), /^Muting Test iPhone: .*one button press at a time…$/);
  assert.equal(muteProgress('Test iPhone', true, true), 'Muted Test iPhone.');
  assert.equal(muteProgress('Test iPhone', false, true), 'Unmuted Test iPhone.');
});

test('Siri on a simulator says that it takes a few seconds to appear', () => {
  const simulator = { kind: 'simulator', platform: 'ios', name: 'Test iPhone' } as const;
  assert.match(buttonNote(simulator, 'siri') ?? '', /^Asked Siri to start on Test iPhone\. It can take several seconds/);
  assert.equal(buttonNote(simulator, 'home'), null);
  assert.equal(buttonNote({ kind: 'emulator', platform: 'android', name: 'Test Pixel' }, 'siri'), null);
  assert.equal(buttonNote({ kind: 'physical', platform: 'ios', name: 'Test iPhone' }, 'siri'), null);
});

test('on a device someone else holds, the row greys out what acts and keeps what only looks', () => {
  const held = 'Ana is using Test Pixel.';
  const entries = deviceRowMenu(emulator({ state: 'booted' }), context({ mirroring: true, held }));
  const items = entries.filter((entry) => entry !== 'separator');
  const looking = new Set(['Open in New Window', 'Reconnect', 'Stop Mirroring', 'Copy AVD Name']);
  for (const item of items) {
    if (looking.has(item.label)) {
      assert.equal(item.disabled, false, item.label);
      assert.equal(item.reason, undefined, item.label);
    } else {
      assert.equal(item.disabled, true, item.label);
      assert.equal(item.reason, held, item.label);
    }
  }
  assert.ok(items.some((item) => item.label === 'Shut Down…' && item.reason === held));
  // Nobody else holds it: nothing changes.
  assert.deepEqual(
    deviceRowMenu(emulator({ state: 'booted' }), context({ held: null })),
    deviceRowMenu(emulator({ state: 'booted' }), context()),
  );
});

test('unlock requests require a connected physical iPhone or iPad and an attended host', () => {
  const tools = new Set(['request_unlock']);
  assert.equal(canRequestUnlock(phone({ state: 'booted' }), tools), true);
  assert.equal(canRequestUnlock(phone({ state: 'booted', platform: 'ipadOs' }), tools), true);
  assert.equal(canRequestUnlock(phone({ state: 'booted' }), new Set()), false);
  assert.equal(canRequestUnlock(phone({ state: 'shutdown' }), tools), false);
  assert.equal(canRequestUnlock(simulator(), tools), false);
  assert.equal(canRequestUnlock(phone({ state: 'booted', platform: 'android' }), tools), false);
  assert.equal(canRequestUnlock(null, tools), false);
});
