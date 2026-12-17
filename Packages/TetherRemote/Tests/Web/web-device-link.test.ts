import assert from 'node:assert/strict';
import test from 'node:test';
import {
  DEVICE_PARAMETER,
  deviceWindowURL,
  linkedDevice,
  linkedManagement,
  linkedSession,
  sessionWindowURL,
  windowFeatures,
  withoutDeviceLink,
} from '../../Web/src/lib/deviceLink.ts';

test('device management accepts only a single explicit fleet action and no session or build', () => {
  const base = 'https://hub.test/h/studio/';
  assert.equal(linkedManagement(new URL('https://hub.test/?manage=create')), null);
  assert.equal(linkedManagement(new URL(base)), null);
  assert.deepEqual(linkedManagement(new URL(`${base}?manage=create`)), { kind: 'create' });
  assert.deepEqual(linkedManagement(new URL(`${base}?manage=delete&target=A%20%2F%3F%23`)), { kind: 'delete', id: 'A /?#' });
  for (const query of ['manage=delete', 'manage=create&target=A', 'manage=delete&target=', 'manage=delete&target=%20A',
    'manage=delete&target=A&target=B', 'manage=create&session=123', 'manage=create&build=3', 'manage=create&manage=delete',
    'manage=erase&target=A', 'manage=delete&device=A', `manage=delete&target=${'a'.repeat(257)}`]) {
    assert.deepEqual(linkedManagement(new URL(`${base}?${query}`)), { kind: 'invalid' }, query);
  }
});

test('fleet session addresses survive refresh and never follow another device or standalone window', () => {
  const target = { deviceId: 'A /?#', sessionId: 'D49108EF-FEA6-4373-B131-ACC54B45E469' };
  const base = 'https://hub.test/h/studio/?codec=h264';
  const address = sessionWindowURL(base, target)!;
  assert.deepEqual(linkedSession(new URL(address)), target);
  assert.equal(sessionWindowURL(address, target), null);
  assert.equal(sessionWindowURL(address, null), base);
  assert.equal(sessionWindowURL(`${base}#pair=secret`, target), null);
  assert.equal(sessionWindowURL('https://mac.test/', target), null);
  assert.equal(linkedSession(new URL(address.replace('/h/studio/', '/'))), null);
  assert.equal(deviceWindowURL(address, 'B'), `${base}&device=B`);
  assert.equal(sessionWindowURL(`${base}&device=B&build=1`, target), address);
  assert.equal(sessionWindowURL(`${address}&build=1`, target), null);
  for (const invalid of [`${address}&device=B`, `${address}&session=`, `${base}&session=${target.sessionId}`, `${base}&device=A&session=bad`]) {
    assert.equal(linkedSession(new URL(invalid)), 'invalid');
  }
});

test('ambiguous Fleet device links fail closed even without a session ID', () => {
  const base = 'https://hub.test/h/studio/';
  assert.equal(linkedSession(new URL(base)), null);
  assert.equal(linkedSession(new URL(base + '?device=A')), null);
  for (const query of ['device=', 'device=%20A', 'device=A&device=B', 'device=' + 'a'.repeat(257)]) {
    assert.equal(linkedSession(new URL(base + '?' + query)), 'invalid');
  }
});

test('a device link names the device in the query and never carries a pairing code', () => {
  const link = deviceWindowURL('https://example.com:8443/?codec=h264#pair=123456', '00000000-0000-0000-0000-00000000A001');
  const url = new URL(link);
  assert.equal(url.hash, '');
  assert.equal(url.searchParams.get(DEVICE_PARAMETER), '00000000-0000-0000-0000-00000000A001');
  assert.equal(url.searchParams.get('codec'), 'h264');
  assert.equal(url.origin + url.pathname, 'https://example.com:8443/');
});

test('an id with characters a query needs escaped comes back as it was', () => {
  const id = 'Test Pixel & co/#1';
  assert.equal(linkedDevice(new URL(deviceWindowURL('https://example.com/', id)).search), id);
});

test('a link that names no device, or one no host would send, selects nothing', () => {
  assert.equal(linkedDevice(''), null);
  assert.equal(linkedDevice('?codec=h264'), null);
  assert.equal(linkedDevice('?device='), null);
  assert.equal(linkedDevice('?device=%20%20'), null);
  assert.equal(linkedDevice(`?device=${'x'.repeat(257)}`), null);
  assert.equal(linkedDevice(`?device=${'x'.repeat(256)}`), 'x'.repeat(256));
});

test('the device is taken out of the address and the rest stays', () => {
  assert.equal(withoutDeviceLink('https://example.com/?device=A&codec=mjpeg'), 'https://example.com/?codec=mjpeg');
  assert.equal(withoutDeviceLink('https://example.com/?device=A'), 'https://example.com/');
  assert.equal(withoutDeviceLink('https://example.com/?codec=mjpeg'), null);
});

test('the new window takes this window’s size, within reason, and no opener', () => {
  assert.equal(windowFeatures(1440.4, 900), 'noopener,width=1440,height=900');
  assert.equal(windowFeatures(0, Number.NaN), 'noopener,width=1200,height=800');
});
