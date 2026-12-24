import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { applySettings, canChange, checkSettings, hubTabScroll, hubThumbTap, previewLimit, settingMatches, startupLimit, webAdministration } from '../Web/src/hubSettings.ts';
import { HubRefusal } from '../Web/src/hubRequest.ts';
import { settingGroups, settingName, settingValue } from '../Web/src/settingDisplay.ts';

const lease = { key: 'lease-max', value: '1h', source: 'file', applies: 'live', restart_needed: false, editable: true, about: 'Longest booking' } as const;
const access = { ...lease, key: 'web-administration', value: 'on' };
const data = { settings: [lease, access], version: 'v1', file_refused: false, at_the_hub: [] };

test('Hub tabs stay in view when selected from either edge or after the screen narrows', () => {
  const strip = { left: 16, right: 304 };
  const tab = { left: 224, right: 336 };
  assert.equal(hubTabScroll({ left: 16, right: 688 }, tab), 0);
  assert.equal(hubTabScroll(strip, tab), 48);
  assert.equal(hubTabScroll(strip, { left: -21, right: 50 }), -53);
  assert.equal(hubTabScroll(strip, { left: 32, right: 288 }), 0);
  assert.equal(hubTabScroll(strip, { left: 100, right: 388 }), 84);
});

test('a track tap redirected to the thumb scrolls without moving a drag inside the thumb', () => {
  const thumb = { left: 40, right: 140 };
  for (const x of [40, 42, 90, 139, 140]) assert.equal(hubThumbTap(x, thumb, 200), 0);
  assert.equal(hubThumbTap(38, thumb, 200), -104);
  assert.equal(hubThumbTap(142, thumb, 200), 104);
  assert.equal(hubThumbTap(5, { left: 0, right: 0 }, 200), 0);
});

test('every setting the hub lists has a dashboard name and a group', () => {
  const source = new URL('../../Core/crates/tether-hub/src/', import.meta.url);
  const settings = readFileSync(new URL('settings.rs', source), 'utf8');
  const view = readFileSync(new URL('settings/view.rs', source), 'utf8');
  const table = [...settings.matchAll(/setting!\(\s*"([^"]+)"/g)];
  const others = [...view.matchAll(/\("([^"]+)",\s*Kind::/g)];
  assert.ok(table.length && others.length);
  const rows = [...table, ...others].map(([, key]) => ({ ...lease, key }));
  const groups = settingGroups(rows);
  assert.equal(groups.flatMap(group => group.items).length, rows.length);
  for (const row of rows) assert.notEqual(settingName(row), row.key, row.key);
  assert.ok(groups.every(group => group.name !== 'Other settings'));
});

test('settings follow task order, preserve unfamiliar keys and match both names and original values', () => {
  const booking = { ...lease, kind: 'span' };
  const other = { ...lease, key: 'future-setting', value: 'future-value' };
  const rows = [other, access, booking];
  assert.deepEqual(settingGroups(rows), [
    { name: 'Bookings and queues', items: [booking] },
    { name: 'Access and permissions', items: [access] },
    { name: 'Other settings', items: [other] },
  ]);
  assert.deepEqual(settingGroups([]), []);
  assert.equal(settingName(other), other.key);
  assert.equal(settingValue(other), other.value);
  assert.equal(settingName(booking), 'Maximum booking length');
  assert.equal(settingValue(booking), '1 hour');
  assert.equal(settingValue(booking, '45m'), '45 minutes');
  assert.equal(settingMatches(booking, 'maximum hour'), true);
  assert.equal(settingMatches(booking, 'lease-max 1h'), true);
  assert.equal(settingValue(access), 'On');
  assert.equal(booking.value, '1h');
});

test('settings show the correct units without rounding byte limits or changing editable inputs', () => {
  const format = (key: string, value: string) => settingValue({ ...lease, key, value });
  assert.equal(format('TETHER_MAX_BUILD_BYTES', '524288000'), '500 MiB');
  assert.equal(format('TETHER_MAX_RECORDING_BYTES', '2147483648'), '2 GiB');
  assert.equal(format('TETHER_MAX_COMMENT_BYTES', '18446744073709551615'), '18446744073709551615 bytes');
  assert.equal(format('recording-limit', '512'), '512 MiB');
  assert.equal(format('TETHER_BUILD_TTL_DAYS', '1'), '1 day');
  assert.equal(format('event-days', '30'), '30 days');
  assert.equal(format('load-limit', '80'), '80%');
  assert.equal(format('queue-per-mac', '32'), '32');
  assert.equal(format('listen', '127.0.0.1:48640'), '127.0.0.1:48640');
  const proxies = { ...lease, key: 'trusted-proxies', value: '192.0.2.1, 192.0.2.2' };
  assert.equal(settingValue(proxies), '2 addresses');
  assert.equal(settingMatches(proxies, '192.0.2.2'), true);
  assert.equal(settingValue(proxies, '192.0.2.1'), '192.0.2.1');
  assert.equal(settingMatches({ ...lease, key: 'TETHER_MAX_BUILD_BYTES', value: '524288000' }, '500 MiB'), true);
});

test('startup limit previews convert whole sizes without rounding and never prepare a web edit', async () => {
  const local = { ...lease, applies: 'restart', editable: 'local_only', value: '524288000' } as const;
  for (const key of ['TETHER_MAX_BUILD_BYTES', 'TETHER_MAX_RECORDING_BYTES', 'TETHER_MAX_COMMENT_BYTES']) {
    const row = { ...local, key };
    assert.equal(canChange(data, row), false);
    assert.equal(previewLimit(row, ' 600 MiB ')?.assignment, key + '=629145600');
    assert.equal(previewLimit(row, '2GiB')?.assignment, key + '=2147483648');
    assert.equal(previewLimit(row, '18446744073709551615')?.assignment, key + '=18446744073709551615');
    assert.equal(previewLimit(row, '  '), undefined);
    for (const raw of ['0', '-2', '0.5 MiB', '3MB', '2\nX=12', '18446744073709551616', '17179869184 GiB']) {
      assert.ok(previewLimit(row, raw)?.error);
    }
    await assert.rejects(checkSettings({ ...data, settings: [...data.settings, row] }, { [key]: '7' }), /can no longer/);
  }
  assert.equal(previewLimit({ ...local, key: 'TETHER_HUB_ADMIN_PASSWORD' }, '10'), undefined);
  assert.equal(startupLimit({ ...local, editable: true, key: 'TETHER_MAX_BUILD_BYTES' }), undefined);
});

test('the scheduled deletion delay is searchable and limited to whole days', () => {
  const row = { ...lease, key: 'TETHER_BUILD_TTL_DAYS', applies: 'restart', editable: 'local_only' } as const;
  assert.equal(settingMatches(row, 'scheduled deletion'), true);
  for (const value of ['1', '36500']) assert.equal(previewLimit(row, value)?.assignment, row.key + '=' + value);
  for (const value of ['0', '3d', '1 MiB', '36501']) assert.match(previewLimit(row, value)?.error!, /36500/);
});

test('settings show effective values and only allow explicit web edits', () => {
  assert.equal(settingMatches(lease, 'BOOKING file 1H'), true);
  assert.equal(settingMatches(lease, 'restart'), false);
  assert.equal(canChange(data, lease), true);
  for (const editable of ['pinned', 'restart', 'local_only', false] as const) {
    assert.equal(canChange(data, { ...lease, editable }), false);
  }
  assert.equal(canChange({ ...data, file_refused: true }, lease), false);
  assert.equal(webAdministration({ ...data, settings: [lease] }), false);
  assert.equal(canChange({ ...data, settings: [lease, { ...access, value: 'off' }] }, lease), false);
});

test('review checks the whole draft together and save uses exactly the reviewed version and values', async t => {
  const requests: unknown[] = [];
  t.mock.method(globalThis, 'fetch', async (url: string, init: RequestInit) => {
    const body = JSON.parse(String(init.body));
    requests.push([url, init.method, body]);
    return Response.json(body.dry_run ? {
      dry_run: true, version: 'v1', changes: [
        { key: 'lease-max', from: '1h', to: null }, { key: 'web-administration', from: null, to: 'off' },
      ],
    } : data);
  });
  const draft = { 'lease-max': null, 'web-administration': ' off ' };
  const plan = await checkSettings(data, draft);
  assert.equal(requests.length, 1);
  draft['web-administration'] = 'on';
  await applySettings(plan);
  const set = { 'lease-max': null, 'web-administration': 'off' };
  assert.deepEqual(requests, [
    ['/api/v1/admin/settings', 'PATCH', { version: 'v1', set, dry_run: true }],
    ['/api/v1/admin/settings', 'PATCH', { version: 'v1', set, yes: true }],
  ]);
});

test('a stale preview or another editor never overwrites settings or discards the draft', async t => {
  const draft = { 'lease-max': '45m' };
  let requests = 0;
  t.mock.method(globalThis, 'fetch', async () => {
    requests++;
    if (requests === 1) return Response.json({ version: 'v2', dry_run: true, changes: [] });
    return Response.json({ code: 'changed_meanwhile', error: 'Recheck the file.' }, { status: 409 });
  });
  await assert.rejects(checkSettings(data, { unknown: null }), /can no longer/);
  await assert.rejects(checkSettings(data, draft), /preview changed/);
  await assert.rejects(checkSettings(data, draft), (error: unknown) =>
    error instanceof HubRefusal && error.reply.code === 'changed_meanwhile');
  assert.equal(requests, 2);
  assert.deepEqual(draft, { 'lease-max': '45m' });
});

test('retention review distinguishes offline, paused and never connected Macs and stops if the list is refused', async t => {
  const settings = { ...data, settings: [...data.settings, { ...lease, key: 'host-retention', value: 'off' }] };
  const draft = { 'host-retention': '2d' };
  let refused = false;
  t.mock.method(globalThis, 'fetch', async (path: string, init: RequestInit) => {
    if (path === '/api/v1/admin/hosts') {
      assert.equal(init.method, 'GET');
      if (refused) return Response.json({ error: 'Only administrators can do this.' }, { status: 403 });
      return Response.json({ hosts: [
        { name: 'Online', connected: true }, { name: 'Old', last_seen: 1 },
        { name: 'Paused', last_seen: 1, agent_draining: true }, { name: 'New', last_seen: null },
        { name: 'Busy', kept_because: 'in_use' }, { name: 'Unknown', kept_because: 'unconfirmed_hold' },
        { name: 'Recent', last_seen: Date.now() / 1000 },
      ] });
    }
    assert.equal(JSON.parse(String(init.body)).dry_run, true);
    return Response.json({ dry_run: true, version: 'v1', changes: [{ key: 'host-retention', from: null, to: '2d' }] });
  });
  const { retention } = await checkSettings(settings, draft);
  assert.deepEqual(retention?.map(row => row.name), ['Old', 'Paused', 'New', 'Busy', 'Unknown', 'Recent']);
  for (const [index, word] of ['minute', 'paused', 'join date', 'booking', 'hold', 'after'].entries()) {
    assert.ok(retention?.[index].impact.includes(word));
  }
  refused = true;
  await assert.rejects(checkSettings(settings, draft), /Only administrators/);
});
