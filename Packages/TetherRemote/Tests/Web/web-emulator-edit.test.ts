import assert from 'node:assert/strict';
import test from 'node:test';
import {
  canDuplicateEmulator,
  canEditEmulator,
  canSave,
  changesHardware,
  coreChoices,
  duplicateArguments,
  duplicateNameProblem,
  duplicatedId,
  editArguments,
  editForm,
  editNameProblem,
  memoryChoices,
  parseEmulatorSettings,
  sizeLabel,
  suggestedCopyName,
  takenAvdIds,
} from '../../Web/src/lib/emulatorEdit.ts';
import type { Device, RemoteResult } from '../../Web/src/types.ts';

const reply = (value: unknown): RemoteResult => ({
  type: 'tool', text: JSON.stringify(value), isError: false, truncated: false,
});

const SETTINGS = { name: 'Test Pixel', memory_mb: 2048, cores: 4, storage_mb: 6144, boot: 'quick', host_cores: 10 };

const device = (overrides: Partial<Device> = {}): Device => ({
  id: 'Test_Pixel',
  name: 'Test Pixel',
  kind: 'emulator',
  platform: 'android',
  state: 'shutdown',
  canBoot: true,
  ...overrides,
});

const BOTH = new Set(['edit_emulator', 'duplicate_emulator']);

test('the menu offers Edit and Duplicate only for a stopped Android emulator the host can change', () => {
  assert.equal(canEditEmulator(device(), BOTH), true);
  assert.equal(canDuplicateEmulator(device(), BOTH), true);
  for (const other of [
    device({ state: 'booted' }),
    device({ state: 'booting' }),
    device({ kind: 'physical' }),
    device({ kind: 'simulator', platform: 'ios' }),
  ]) {
    assert.equal(canEditEmulator(other, BOTH), false, JSON.stringify(other));
    assert.equal(canDuplicateEmulator(other, BOTH), false, JSON.stringify(other));
  }
  assert.equal(canEditEmulator(device(), new Set(['duplicate_emulator'])), false);
  assert.equal(canDuplicateEmulator(device(), new Set(['edit_emulator'])), false);
});

test('the settings are read from edit_emulator, and odd answers are refused', () => {
  assert.deepEqual(parseEmulatorSettings(reply(SETTINGS)), {
    name: 'Test Pixel', memoryMB: 2048, cores: 4, storageMB: 6144, boot: 'quick', hostCores: 10,
  });
  assert.equal(parseEmulatorSettings(reply({ ...SETTINGS, boot: 'cold' })).boot, 'cold');
  // A host that does not say how many cores it has offers up to the current number.
  const { host_cores: _, ...withoutHost } = SETTINGS;
  assert.equal(parseEmulatorSettings(reply(withoutHost)).hostCores, 4);
  for (const bad of [{ ...SETTINGS, memory_mb: '2048' }, { ...SETTINGS, cores: 0 }, { ...SETTINGS, name: 3 }, []]) {
    assert.throws(() => parseEmulatorSettings(reply(bad)), /cannot read/);
  }
  assert.throws(
    () => parseEmulatorSettings({ type: 'tool', text: 'edit_emulator: Test Pixel is not shut down', isError: true, truncated: false }),
    /not shut down/,
  );
});

test('memory and cores offer common sizes, this Mac\'s cores and always the current value', () => {
  const settings = parseEmulatorSettings(reply({ ...SETTINGS, memory_mb: 2500, cores: 12 }));
  assert.deepEqual(memoryChoices(settings), [1024, 1536, 2048, 2500, 3072, 4096, 6144, 8192, 12_288, 16_384]);
  assert.deepEqual(coreChoices(settings), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12]);
  assert.equal(sizeLabel(512), '512 MB');
  assert.equal(sizeLabel(1536), '1.5 GB');
  assert.equal(sizeLabel(2048), '2 GB');
});

test('Save sends only what changed, with the name trimmed, and nothing when nothing did', () => {
  const settings = parseEmulatorSettings(reply(SETTINGS));
  const form = editForm(settings);
  assert.equal(editArguments(settings, form), null);
  assert.equal(canSave(settings, form), false);

  const changed = { ...form, memoryMB: 4096, cores: 2 };
  assert.deepEqual(editArguments(settings, changed), { memory_mb: 4096, cores: 2 });
  assert.equal(canSave(settings, changed), true);
  assert.equal(changesHardware(settings, changed), true);

  const renamed = { ...form, name: '  Work Pixel ', boot: 'cold' as const };
  assert.deepEqual(editArguments(settings, renamed), { name: 'Work Pixel', boot: 'cold' });
  assert.equal(changesHardware(settings, renamed), false);
  // Spaces around the name alone are no change.
  assert.equal(editArguments(settings, { ...form, name: ' Test Pixel ' }), null);
});

test('a new name follows the rules Tether checks for a browser; the old name always passes', () => {
  const settings = parseEmulatorSettings(reply({ ...SETTINGS, name: 'Odd/Name' }));
  assert.equal(editNameProblem(settings, editForm(settings)), null);
  for (const [name, problem] of [
    ['', /needs a name/],
    ['Bad/Name', /not "\/"/],
    ['x'.repeat(65), /at most 64/],
    ['---', /at least one letter/],
  ] as const) {
    const form = { ...editForm(settings), name };
    assert.match(editNameProblem(settings, form) ?? '', problem, name);
    assert.equal(canSave(settings, form), false, name);
  }
});

test('Duplicate suggests a free name, checks the AVD ID against the list and sends the name', () => {
  const taken = takenAvdIds([
    device(),
    device({ id: 'test_pixel_copy', name: 'Test Pixel Copy' }),
    device({ id: 'Other_Emulator', name: 'Other', state: 'booted' }),
    // Only Android IDs are AVD IDs.
    device({ id: 'Test_Pixel_Copy_2', name: 'Phone', kind: 'simulator', platform: 'ios' }),
  ]);
  assert.deepEqual([...taken].sort(), ['other_emulator', 'test_pixel', 'test_pixel_copy']);
  assert.equal(suggestedCopyName('Test Pixel', taken), 'Test Pixel Copy 2');
  assert.equal(suggestedCopyName('Fresh', taken), 'Fresh Copy');

  assert.equal(duplicateNameProblem('', taken), null);
  assert.equal(duplicateArguments('', taken), null);
  assert.match(duplicateNameProblem('TEST PIXEL', taken) ?? '', /AVD ID TEST_PIXEL already exists/);
  assert.match(duplicateNameProblem('a/b', taken) ?? '', /not "\/"/);
  assert.deepEqual(duplicateArguments(' Test Pixel Copy 2 ', taken), { name: 'Test Pixel Copy 2' });
});

test('the copy is selected by the id the answer names', () => {
  assert.equal(
    duplicatedId('Duplicated the Android emulator "Test Pixel" as "Test Pixel Copy", id Test_Pixel_Copy. It is shut down; boot_device starts it, with a cold boot the first time.'),
    'Test_Pixel_Copy',
  );
  assert.equal(duplicatedId('Duplicated.'), null);
});
