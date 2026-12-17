import assert from 'node:assert/strict';
import test from 'node:test';
import {
  appExtension, appFileProblem, appHint, appInstallRefusal, installApps, MAX_APP_BYTES, uploadApp,
} from '../../Web/src/lib/appUpload.ts';
import type { AppDevice, InstallNotice, UploadStep } from '../../Web/src/lib/appUpload.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const emulator: AppDevice = { id: 'emulator', name: 'Test Pixel', kind: 'emulator', platform: 'android' };
const simulator: AppDevice = { id: 'simulator', name: 'Test iPhone', kind: 'simulator', platform: 'ios' };
const phone: AppDevice = { id: 'phone', name: 'Test iPad', kind: 'physical', platform: 'ipadOs' };

const file = (name: string, size = 3) => ({ name, size });

test('each kind of device takes one kind of app file', () => {
  assert.equal(appExtension(emulator), 'apk');
  assert.equal(appExtension({ platform: 'android' }), 'apk');
  for (const platform of ['ios', 'ipadOs', 'watchOs', 'tvOs'] as const) assert.equal(appExtension({ platform }), 'ipa');
  assert.equal(appHint(emulator), 'Add or drop an .apk, up to 512 MB.');
  assert.equal(appHint(simulator), 'Add or drop an .ipa built for the simulator, up to 512 MB.');
  assert.equal(appHint(phone), 'Add or drop an .ipa signed for this device, up to 512 MB.');
});

test('a file that cannot go on a device is explained before anything is sent', () => {
  assert.equal(appFileProblem([file('Sample.APK')], [], emulator), null);
  assert.equal(appFileProblem([file('Sample.ipa'), file('Other.ipa', MAX_APP_BYTES)], [], phone), null);
  assert.equal(appFileProblem([file('Sample.ipa')], [], emulator),
    'Sample.ipa is for Apple devices, and Test Pixel takes an .apk.');
  assert.equal(appFileProblem([file('Sample.apk')], [], simulator),
    'Sample.apk is for Android, and Test iPhone takes an .ipa.');
  assert.equal(appFileProblem([file('Sample.ipa'), file('photo.png')], [], simulator),
    'photo.png cannot be installed on Test iPhone. Choose an .ipa built for the simulator.');
  assert.equal(appFileProblem([], ['Sample.app'], simulator),
    'Sample.app is a folder, which a browser cannot send. Package it as an .ipa first.');
  assert.equal(appFileProblem([], ['Sample.app'], emulator),
    'Sample.app is for Apple devices, and Test Pixel takes an .apk.');
  assert.equal(appFileProblem([], ['Downloads'], emulator), 'A folder cannot be installed. Choose an .apk.');
  assert.equal(appFileProblem([], [], phone), 'Choose an .ipa signed for this device.');
  assert.equal(appFileProblem([file('Sample.apk', 0)], [], emulator), 'Sample.apk is empty.');
  assert.equal(appFileProblem([file('Sample.apk', MAX_APP_BYTES + 1)], [], emulator),
    'Sample.apk is 513 MB, and an app file can be at most 512 MB.');
});

test('a host that cannot take app files says so', () => {
  const tools = new Set(['install_uploaded_app']);
  assert.equal(appInstallRefusal(9, tools), null);
  assert.match(appInstallRefusal(8, tools) ?? '', /needs a newer Tether/);
  assert.match(appInstallRefusal(9, new Set(['list_apps'])) ?? '', /turned off/);
});

/** A connection that records what is sent and answers each chunk with `answer`. */
function host(answer: (message: Record<string, unknown>) => RemoteResult | Promise<RemoteResult> = () => ({ type: 'done' })) {
  const messages: Array<Record<string, unknown>> = [];
  return {
    messages,
    async request(build: (requestId: number) => object) {
      const message = build(messages.length + 1) as Record<string, unknown>;
      messages.push(message);
      return answer(message);
    },
    send(message: object) {
      messages.push(message as Record<string, unknown>);
      return true;
    },
  };
}

test('an app file is sent in ordered chunks, and the last reply waits for the install', async () => {
  const connection = host();
  const steps: UploadStep[] = [];
  const app = new File([new Uint8Array(300_000).fill(7)], 'Sample.apk');
  await uploadApp(connection, 'emulator', app, (step) => steps.push(step), new AbortController().signal);
  assert.deepEqual(connection.messages.map(({ type, deviceId, fileName, offset, totalBytes, data }) => [
    type, deviceId, fileName, offset, totalBytes, (data as Uint8Array).length,
  ]), [
    ['appUploadChunk', 'emulator', 'Sample.apk', 0, 300_000, 262_144],
    ['appUploadChunk', 'emulator', 'Sample.apk', 262_144, 300_000, 37_856],
  ]);
  assert.deepEqual(steps, [{ kind: 'sending', percent: 87 }, { kind: 'installing' }]);
});

test('cancelling tells the host, and sends no more of the file', async () => {
  const controller = new AbortController();
  const connection = host(() => {
    controller.abort();
    return { type: 'done' };
  });
  const app = new File([new Uint8Array(600_000)], 'Sample.apk');
  await assert.rejects(uploadApp(connection, 'emulator', app, () => {}, controller.signal), { name: 'AbortError' });
  assert.deepEqual(connection.messages.map((message) => message.type), ['appUploadChunk', 'cancelAppUpload']);
  assert.deepEqual(connection.messages[1], { type: 'cancelAppUpload', deviceId: 'emulator' });
});

const apk = (name: string) => new File([new Uint8Array(3)], name);

async function install(connection: ReturnType<typeof host>, names: string[], controller = new AbortController()) {
  const notices: InstallNotice[] = [];
  const installed = await installApps(connection, emulator, names.map(apk), (notice) => notices.push(notice), controller.signal);
  return { installed, notices, last: notices[notices.length - 1] };
}

test('installs one file after another and says what was installed', async () => {
  const one = await install(host(), ['Sample.apk']);
  assert.equal(one.installed, 1);
  assert.deepEqual(one.notices.map((notice) => notice.text), [
    'Sending Sample.apk to Test Pixel · 0%',
    'Installing Sample.apk on Test Pixel. If the Mac asks, allow it there.',
    'Installed Sample.apk on Test Pixel.',
  ]);
  assert.deepEqual(one.notices.map((notice) => Boolean(notice.running)), [true, true, false]);
  const two = await install(host(), ['A.apk', 'B.apk']);
  assert.equal(two.last.text, 'Installed 2 apps on Test Pixel.');
  assert.equal(two.last.done, true);
});

test('a refused or failed install stops there with the host’s sentence', async () => {
  let asked = 0;
  const connection = host(async () => {
    asked += 1;
    if (asked === 2) throw new Error('The install was declined on the host Mac.');
    return { type: 'done' };
  });
  const result = await install(connection, ['A.apk', 'B.apk', 'C.apk']);
  assert.equal(result.installed, 1);
  assert.equal(asked, 2);
  assert.equal(result.last.error, true);
  assert.equal(result.last.text,
    'Installed 1 of 3 apps. Couldn’t install B.apk: The install was declined on the host Mac.');
});

test('a cancelled install says whether the app went on anyway', async () => {
  // The host withdraws the question, and the waiting request fails.
  const waiting = new AbortController();
  const withdrawn = await install(host(async () => {
    waiting.abort();
    throw new Error('The install was cancelled.');
  }), ['Sample.apk'], waiting);
  assert.equal(withdrawn.installed, 0);
  assert.equal(withdrawn.last.text, 'Cancelled. Sample.apk was not installed.');

  // The person at the Mac had already allowed it.
  const late = new AbortController();
  const finished = await install(host(() => {
    late.abort();
    return { type: 'done' };
  }), ['Sample.apk', 'Other.apk'], late);
  assert.equal(finished.installed, 1);
  assert.equal(finished.last.text, 'Installed 1 of 2 apps. Sample.apk was already being installed when you cancelled.');
});
