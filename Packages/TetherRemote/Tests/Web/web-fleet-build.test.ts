import assert from 'node:assert/strict';
import test from 'node:test';
import { MAX_APP_BYTES, appFileProblem, installApps } from '../../Web/src/lib/appUpload.ts';
import { deviceWindowURL, linkedBuild, reviewWindowURL, withoutDeviceLink } from '../../Web/src/lib/deviceLink.ts';
import { buildMatches, downloadBuild, readBuild, type FleetBuild } from '../../Web/src/lib/fleetBuild.ts';
import type { Device } from '../../Web/src/types.ts';

const simulator: Device = {
  id: 'phone', name: 'Test iPhone', state: 'booted', canBoot: true, kind: 'simulator', platform: 'ios',
};
const android: Device = { ...simulator, id: 'emulator', name: 'Test Pixel', platform: 'android', kind: 'emulator' };
const build: FleetBuild = { id: 17, name: 'Sample', platform: 'ios', version_name: '1.2', build_number: '42', status_label: null };
const page = 'https://example.com/h/test/?device=phone&build=17&codec=h264#pair=123456';
const app = new TextEncoder().encode('sample');

test('a build is bound to a single explicit device on a hub route, never propagated to another window', () => {
  assert.equal(linkedBuild(new URL(page)), 17);
  assert.equal(withoutDeviceLink(page), 'https://example.com/h/test/?codec=h264#pair=123456');
  assert.equal(deviceWindowURL(page, 'another'), 'https://example.com/h/test/?device=another&codec=h264');
  for (const path of ['/', '/h/', '/h/test/more/', '/host/test/']) {
    assert.equal(linkedBuild({ pathname: path, search: '?device=phone&build=17' }), null);
  }
  for (const search of ['?build=17', '?device=&build=17', '?device=one&device=two&build=17',
    ...['-1', '0', '2.1', '1e3', '1#pair', '1&build=2', '../2', '9007199254740992'].map((id) => `?device=phone&build=${id}`)]) {
    assert.equal(linkedBuild({ pathname: '/h/test/', search }), null);
  }
});

test('a verified review survives reload without disturbing pairing or following a device change', () => {
  const base = 'https://example.com/h/test/?codec=h264';
  const address = reviewWindowURL(base, 'Test & Phone', 17);
  assert.equal(address, `${base}&device=Test+%26+Phone&build=17`);
  assert.equal(linkedBuild(new URL(address!)), 17);
  assert.equal(reviewWindowURL(address!, 'Test & Phone', 17), null);
  const pinned = deviceWindowURL(base, 'Test & Phone');
  assert.equal(reviewWindowURL(address!, 'Test & Phone', null), pinned);
  assert.equal(reviewWindowURL(pinned, 'Test & Phone', null), null);
  const session = '&session=D49108EF-FEA6-4373-B131-ACC54B45E469';
  assert.equal(reviewWindowURL(address! + session, 'Test & Phone', null), pinned + session);
  assert.equal(deviceWindowURL(address!, 'Other'), `${base}&device=Other`);
  assert.equal(reviewWindowURL(page, 'Test', 17), null);
  assert.equal(reviewWindowURL('https://example.com/', 'Test', 17), null);
  assert.equal(reviewWindowURL(base, 'Test', Number.MAX_SAFE_INTEGER + 1), null);
  assert.equal(reviewWindowURL(base, ' ', 17), null);
});

test('reading a build uses only the cookie and requests no app data', async (context) => {
  const request = context.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/v1/builds/17');
    assert.equal(options.credentials, 'same-origin');
    assert.equal(options.redirect, 'error');
    assert.equal(options.method, 'GET');
    assert.equal(options.headers, undefined);
    return Response.json(build);
  });
  const signal = new AbortController().signal;
  assert.deepEqual(await readBuild(17, signal), build);
  assert.equal(request.mock.callCount(), 1);
  request.mock.mockImplementation(async () => Response.json({ ...build, process_name: 'Example App' }));
  assert.equal((await readBuild(17, signal)).process_name, 'Example App');
  request.mock.mockImplementation(async () => Response.json({ ...build, process_name: ['Example App'] }));
  await assert.rejects(readBuild(17, signal), /requested build/);
  request.mock.mockImplementation(async () => Response.json({ ...build, id: 18 }));
  await assert.rejects(readBuild(17, signal), /requested build/);
  request.mock.mockImplementation(async () => Response.json({ error: 'Sign in again.' }, { status: 401 }));
  await assert.rejects(readBuild(17, signal), /Sign in again/);
});

test('Done, stopped, mismatched and physical Apple devices never request the file', async (context) => {
  const request = context.mock.method(globalThis, 'fetch');
  const signal = new AbortController().signal;
  assert.ok(buildMatches(build, { ...simulator, platform: 'ipadOs' }));
  for (const device of [android, { ...simulator, state: 'shutdown' }, { ...simulator, kind: 'physical' },
    { ...simulator, platform: 'watchOs' }] as Device[]) {
    await assert.rejects(downloadBuild(build, device, signal, () => {}), /simulator|Start/);
  }
  await assert.rejects(downloadBuild({ ...build, status_label: 'Done' }, simulator, signal, () => {}), /Reopen/);
  await assert.rejects(downloadBuild({ ...build, platform: 'android' }, simulator, signal, () => {}), /Android/);
  assert.equal(request.mock.callCount(), 0);
});

test('the requested app goes through the normal validated upload to the chosen device', async (context) => {
  context.mock.method(globalThis, 'fetch', async (url, options) => {
    assert.equal(url, '/api/v1/builds/17/file');
    assert.equal(options.credentials, 'same-origin');
    return new Response(app, { headers: { 'Content-Length': '6', 'Content-Type': 'application/octet-stream' } });
  });
  for (const device of [simulator, android]) {
    const signal = new AbortController().signal;
    const progress = [];
    const platform = device === simulator ? 'ios' : 'android';
    const file = await downloadBuild({ ...build, platform }, device, signal, (percent) => progress.push(percent));
    assert.deepEqual(progress, [100]);
    assert.equal(file.name, device === simulator ? 'build-17.ipa' : 'build-17.apk');
    assert.equal(appFileProblem([file], [], device), null);
    const connection = {
      send: () => true,
      request: async (message) => {
        const chunk = message(1);
        assert.equal(chunk.type, 'appUploadChunk');
        assert.equal(chunk.deviceId, device.id);
        assert.equal(chunk.fileName, file.name);
        assert.equal(new TextDecoder().decode(chunk.data), 'sample');
        return { type: 'done' as const };
      },
    };
    assert.equal(await installApps(connection, device, [file], () => {}, signal), 1);
  }
});

test('a changed review, oversized app, wrong extension or cancelled fetch stops before upload', async (context) => {
  const request = context.mock.method(globalThis, 'fetch', async () => Response.json({ error: 'Done' }, { status: 409 }));
  const controller = new AbortController();
  const download = () => downloadBuild(build, simulator, controller.signal, () => {});
  await assert.rejects(download(), /Done/);
  request.mock.mockImplementation(async () => new Response(app, { headers: { 'Content-Length': String(MAX_APP_BYTES + 1) } }));
  await assert.rejects(download(), /512 MB/);
  request.mock.mockImplementation(async () => new Response(app, { headers: { 'Content-Disposition': 'attachment; filename="sample.apk"' } }));
  await assert.rejects(download(), /\.ipa/);
  request.mock.mockImplementation(async () => new Response(app));
  const pending = download();
  controller.abort();
  await assert.rejects(pending, { name: 'AbortError' });
});
