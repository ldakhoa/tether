import assert from 'node:assert/strict';
import test from 'node:test';
import {
  MAX_SIMULATOR_NAME,
  avdId,
  canCreate,
  compareVersions,
  createArguments,
  createdSimulatorId,
  groupModels,
  initialForm,
  nameProblem,
  parseSimulatorCatalog,
  platformLabels,
  platformsIn,
  runtimesFor,
  selectModel,
  selectPlatform,
  setName,
  unavailableReason,
} from '../../Web/src/lib/newSimulator.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const reply = (value: unknown): RemoteResult => ({
  type: 'tool', text: JSON.stringify(value), isError: false, truncated: false,
});

const IOS_27 = { id: 'runtime.ios-27-0', name: 'iOS 27.0', platform: 'iOS', version: '27.0' };
const IOS_27_1 = { id: 'runtime.ios-27-1', name: 'iOS 27.1', platform: 'iOS', version: '27.1' };
const IOS_26 = { id: 'runtime.ios-26-3', name: 'iOS 26.3', platform: 'iOS', version: '26.3' };
const WATCH = { id: 'runtime.watchos-27-0', name: 'watchOS 27.0', platform: 'watchOS', version: '27.0' };

const catalog = parseSimulatorCatalog(reply({
  models: [
    { id: 'type.watch', name: 'Apple Watch Series 11 (46mm)', platform: 'watchOS', runtimes: [WATCH.id] },
    { id: 'type.iphone-17', name: 'iPhone 17', platform: 'iOS', runtimes: [IOS_26.id, IOS_27.id] },
    { id: 'type.iphone-duo', name: 'iPhone Duo', platform: 'iOS', runtimes: [IOS_27_1.id] },
    { id: 'type.ipad', name: 'iPad Pro 13-inch (M5)', platform: 'iPadOS', runtimes: [IOS_27.id] },
    { id: 'type.unrunnable', name: 'iPhone 9', platform: 'iOS', runtimes: ['runtime.gone'] },
    { id: 7, name: 'broken' },
  ],
  runtimes: [IOS_27, IOS_27_1, IOS_26, WATCH, { id: 'broken' }],
}));

test('the catalog keeps well-formed types that some installed OS runs', () => {
  assert.deepEqual(catalog.models.map((model) => model.id), ['type.watch', 'type.iphone-17', 'type.iphone-duo', 'type.ipad']);
  assert.equal(catalog.runtimes.length, 4);
  assert.throws(() => parseSimulatorCatalog(reply({ models: [] })), /invalid list of simulator models/);
  assert.throws(() => parseSimulatorCatalog({ type: 'tool', text: 'No', isError: true, truncated: false }));
});

test('types are grouped by family in the Mac order', () => {
  assert.deepEqual(groupModels(catalog).map((group) => [group.label, group.models.map((model) => model.name)]), [
    ['iPhone', ['iPhone 17', 'iPhone Duo']],
    ['iPad', ['iPad Pro 13-inch (M5)']],
    ['Apple Watch', ['Apple Watch Series 11 (46mm)']],
  ]);
});

test('each type is offered only the OS versions that run it, newest first', () => {
  assert.deepEqual(runtimesFor(catalog, 'type.iphone-17').map((runtime) => runtime.version), ['27.0', '26.3']);
  // An OS that runs only one type (27.1 runs only the foldable here) is offered for no other.
  assert.equal(runtimesFor(catalog, 'type.iphone-17').some((runtime) => runtime.id === IOS_27_1.id), false);
  assert.deepEqual(runtimesFor(catalog, 'type.iphone-duo').map((runtime) => runtime.version), ['27.1']);
  assert.deepEqual(runtimesFor(catalog, 'nothing'), []);
  assert.ok(compareVersions('26.10', '26.9') > 0);
  assert.equal(compareVersions('27', '27.0'), 0);
});

test('the form starts on the first iPhone with its newest OS and its name', () => {
  assert.deepEqual(initialForm(catalog), {
    platform: 'apple', modelId: 'type.iphone-17', runtimeId: IOS_27.id, name: 'iPhone 17', nameEdited: false,
  });
  assert.deepEqual(initialForm({ models: [], runtimes: [] }), {
    platform: 'apple', modelId: null, runtimeId: null, name: '', nameEdited: false,
  });
});

test('the name follows the type until the person types their own', () => {
  let form = initialForm(catalog);
  form = selectModel(catalog, form, 'type.ipad');
  assert.equal(form.name, 'iPad Pro 13-inch (M5)');
  assert.equal(form.runtimeId, IOS_27.id);

  form = setName(catalog, form, 'My iPad');
  form = selectModel(catalog, form, 'type.iphone-duo');
  assert.equal(form.name, 'My iPad');
  assert.equal(form.runtimeId, IOS_27_1.id);

  // Clearing the field lets the name follow the type again, as on the Mac.
  form = setName(catalog, form, '');
  form = selectModel(catalog, form, 'type.iphone-17');
  assert.equal(form.name, 'iPhone 17');
  // Typing the type's own name counts as not edited.
  form = setName(catalog, form, 'iPhone 17');
  assert.equal(form.nameEdited, false);
});

test('names are checked as Tether checks them', () => {
  for (const good of ['iPhone 17', 'TetherTest-Browser-1', 'Café’s iPad (2)', 'iPhone 17 Pro+', 'a'.repeat(MAX_SIMULATOR_NAME)]) {
    assert.equal(nameProblem(good), null, good);
  }
  assert.match(nameProblem('') ?? '', /needs a name/);
  assert.match(nameProblem('   ') ?? '', /needs a name/);
  assert.match(nameProblem('a'.repeat(MAX_SIMULATOR_NAME + 1)) ?? '', /at most 64/);
  assert.match(nameProblem(' iPhone') ?? '', /space/);
  assert.match(nameProblem('iPhone  17') ?? '', /two spaces/);
  assert.match(nameProblem('rm -rf /') ?? '', /not "\/"/);
  assert.match(nameProblem('a\nb') ?? '', /not U\+000A/);
  assert.match(nameProblem('😀') ?? '', /not U\+1F600/);
});

test('Create sends the type id and OS version only for a valid form', () => {
  const form = initialForm(catalog);
  assert.equal(canCreate(catalog, form), true);
  assert.deepEqual(createArguments(catalog, form), { name: 'iPhone 17', model: 'type.iphone-17', os_version: '27.0' });
  assert.equal(createArguments(catalog, setName(catalog, form, 'bad/name')), null);
  assert.equal(createArguments(catalog, { ...form, runtimeId: IOS_27_1.id }), null);
  assert.equal(createArguments(catalog, { ...form, modelId: null }), null);
});

test('the new simulator id is read from the answer', () => {
  assert.equal(createdSimulatorId('Created the simulator "iPhone, id 2" (iPhone 17 on iOS 27.0), id ABC-123. It is shut down; boot_device starts it.'), 'ABC-123');
  assert.equal(createdSimulatorId('Something else.'), null);
});

// MARK: Android emulators

const API_36 = { id: 'system-images/android-36/google_apis/arm64-v8a/', name: 'Android 16 (API 36) · Google APIs', platform: 'android', version: '16' };
const API_36_PLAY = { id: 'system-images/android-36/google_apis_playstore/arm64-v8a/', name: 'Android 16 (API 36) · Google Play', platform: 'android', version: '16' };
const API_35 = { id: 'system-images/android-35/google_apis/arm64-v8a/', name: 'Android 15 (API 35) · Google APIs', platform: 'android', version: '15' };

const withAndroid = parseSimulatorCatalog(reply({
  models: [
    { id: 'type.iphone-17', name: 'iPhone 17', platform: 'iOS', runtimes: [IOS_27.id] },
    { id: 'pixel-9', name: 'Pixel 9', platform: 'android', hardware: '1080 × 2424, 420 dpi', runtimes: [API_36.id, API_36_PLAY.id, API_35.id] },
    { id: 'tablet', name: 'Tablet', platform: 'android', hardware: 7, runtimes: [API_36.id] },
  ],
  runtimes: [IOS_27, API_36, API_36_PLAY, API_35],
  unavailable: [],
}));

test('Android profiles come with their hardware and are offered as a platform of their own', () => {
  assert.equal(withAndroid.models[1]?.hardware, '1080 × 2424, 420 dpi');
  assert.equal(withAndroid.models[2]?.hardware, undefined, 'hardware that is not text is dropped');
  assert.deepEqual(platformsIn(withAndroid), ['apple', 'android']);
  assert.deepEqual(platformsIn(catalog), ['apple'], 'a Mac without an Android SDK offers Apple only');
  assert.deepEqual(groupModels(withAndroid, 'android').map((group) => [group.label, group.models.map((model) => model.id)]), [
    ['Android', ['pixel-9', 'tablet']],
  ]);
  assert.deepEqual(groupModels(withAndroid, 'apple').map((group) => group.label), ['iPhone']);
});

test('choosing Android picks its first profile, its newest image and the Mac sheet words', () => {
  const form = selectPlatform(withAndroid, initialForm(withAndroid), 'android');
  assert.deepEqual(form, { platform: 'android', modelId: 'pixel-9', runtimeId: API_36.id, name: 'Pixel 9', nameEdited: false });
  assert.deepEqual(runtimesFor(withAndroid, 'pixel-9').map((runtime) => runtime.id), [API_36.id, API_36_PLAY.id, API_35.id], 'images of one version keep the order the Mac sent');
  assert.deepEqual(platformLabels('android'), {
    title: 'New Android Emulator', device: 'Device', runtime: 'System Image', noRuntime: 'No compatible Android system image is installed.',
  });
  assert.equal(platformLabels('apple').runtime, 'OS Version');
  // Back to Apple, the name follows the iPhone again.
  assert.equal(selectPlatform(withAndroid, form, 'apple').name, 'iPhone 17');
});

test('an Android emulator is created from the system image id, not its version', () => {
  let form = selectPlatform(withAndroid, initialForm(withAndroid), 'android');
  form = { ...form, runtimeId: API_36.id };
  assert.deepEqual(createArguments(withAndroid, form), { name: 'Pixel 9', model: 'pixel-9', os_version: API_36.id });
});

test('the AVD ID is made from the name as Tether makes it', () => {
  assert.equal(avdId('Pixel 9 Pro Fold'), 'Pixel_9_Pro_Fold');
  assert.equal(avdId('Pixel_9_API_35'), 'Pixel_9_API_35');
  assert.equal(avdId('  .My Test-Phone 2. '), 'My_Test-Phone_2');
  assert.equal(avdId('Café’s phone'), 'Caf_s_phone');
  assert.equal(avdId('a_ b'), 'a__b');
  assert.equal(avdId('   '), null);
  assert.equal(avdId('!!!'), null);
  assert.equal(avdId('Ωμέγα'), null);
});

test('a name with no letter or digit an AVD ID can be made from is refused, in the sheet words on Android', () => {
  assert.match(nameProblem('Tether/Pixel', 'android') ?? '', /^An emulator name can hold/);
  assert.match(nameProblem('Ωμέγα', 'android') ?? '', /^An emulator name needs at least one letter from A to Z/);
  assert.match(nameProblem('Ωμέγα') ?? '', /at least one letter from A to Z/);
  assert.equal(nameProblem('Pixel 9', 'android'), null);
  const form = { ...selectPlatform(withAndroid, initialForm(withAndroid), 'android'), name: 'Ωμέγα', nameEdited: true };
  assert.equal(canCreate(withAndroid, form), false);
  assert.equal(createArguments(withAndroid, form), null);
});

test('an SDK without a system image shows Android with the reason and nothing to create', () => {
  const reason = 'No compatible Android system image is installed. Install an arm64-v8a image.';
  const noImage = parseSimulatorCatalog(reply({
    models: [{ id: 'type.iphone-17', name: 'iPhone 17', platform: 'iOS', runtimes: [IOS_27.id] }],
    runtimes: [IOS_27],
    unavailable: [{ platform: 'android', reason }, { platform: 7 }],
  }));
  assert.deepEqual(platformsIn(noImage), ['apple', 'android']);
  assert.equal(unavailableReason(noImage, 'android'), reason);
  assert.equal(unavailableReason(noImage, 'apple'), null);
  assert.equal(unavailableReason(withAndroid, 'android'), null);
  const form = selectPlatform(noImage, { ...initialForm(noImage), nameEdited: false }, 'android');
  assert.deepEqual(form, { platform: 'android', modelId: null, runtimeId: null, name: '', nameEdited: false });
  assert.equal(canCreate(noImage, form), false);
});

test('the new emulator id is read from the answer', () => {
  assert.equal(
    createdSimulatorId('Created the Android emulator "Test Pixel" (Pixel 9 on Android 16), id Test_Pixel. It is shut down; boot_device starts it.'),
    'Test_Pixel',
  );
});
