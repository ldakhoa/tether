// Checks the demo host's tools: that it offers every tool a Mac offers a browser, that each
// answer is read by the page's own parser with nothing left out, and that a change reads back.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { DemoHost } from '../../Web/src/demo/host.ts';
import { RESERVE_MS } from '../../Web/src/demo/lakeside.ts';
import { DEVICES, DUO_ID, IPHONE_ID, PIXEL_ID } from '../../Web/src/demo/screens.ts';
import { TOOLS } from '../../Web/src/demo/tools.ts';
import { parseAppFile, parseFolder, childPath, type AppFile } from '../../Web/src/lib/appFiles.ts';
import { parseForegroundAppName } from '../../Web/src/lib/apps.ts';
import { pasteboardTextFrom, sendClipboardArguments } from '../../Web/src/lib/clipboard.ts';
import { volumeFrom } from '../../Web/src/lib/deviceActions.ts';
import { parseEmulatorSettings } from '../../Web/src/lib/emulatorEdit.ts';
import { parseSnapshots } from '../../Web/src/lib/emulatorSnapshots.ts';
import { parseSimulatorCatalog } from '../../Web/src/lib/newSimulator.ts';
import { parseRecordingReply } from '../../Web/src/lib/saving.ts';
import { clearedNotifications, parseCameraFeed, parseNotifications, parsePermissions, parseWebViews } from '../../Web/src/lib/simulatorTools.ts';
import { parseHostSettings } from '../../Web/src/lib/tetherSettings.ts';
import { TABS, availableTabs, canReadReports, canRunAppActions, parseApps, parseAuditReport, parseJSON, parseReports } from '../../Web/src/lib/tools.ts';
import { parsePreferences } from '../../Web/src/lib/userDefaults.ts';
import { parseLookinStatus } from '../../Web/src/lib/viewInspector.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const here = dirname(fileURLToPath(import.meta.url));
const fakeRender = async () => new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);

function demo() {
  const host = new DemoHost({ render: fakeRender, screenshot: fakeRender, agent: false });
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const events: any[] = [];
  const session = host.connect((event) => events.push(event));
  let requestId = 0;
  const call = (deviceId: string, tool: string, args: Record<string, unknown> = {}) => {
    requestId += 1;
    session.handle({ type: 'callTool', requestId, deviceId, tool, argumentsJson: JSON.stringify(args) } as { type: string });
    const reply = events.find((event) => event.type === 'reply' && event.requestId === requestId);
    assert.ok(reply, `${tool} was not answered`);
    assert.equal(reply.result.type, 'tool', `${tool}: ${reply.result.message}`);
    return reply.result as RemoteResult & { type: 'tool'; text: string; isError: boolean };
  };
  const ok = (deviceId: string, tool: string, args: Record<string, unknown> = {}) => {
    const result = call(deviceId, tool, args);
    assert.equal(result.isError, false, `${tool}: ${result.text}`);
    return result;
  };
  const refused = (deviceId: string, tool: string, args: Record<string, unknown> = {}) => {
    const result = call(deviceId, tool, args);
    assert.equal(result.isError, true, `${tool}: ${result.text}`);
    return result.text;
  };
  return { host, events, session, call, ok, refused };
}

const bundleId = (deviceId: string) => DEVICES.find((spec) => spec.id === deviceId)!.bundleId;
const settingsOf = (client: ReturnType<typeof demo>, deviceId: string) =>
  parseJSON(client.ok(deviceId, 'get_device_settings', { format: 'json' }), 'device settings');

test('offers every tool a Mac offers a browser, and no other', () => {
  const rust = readFileSync(join(here, '../../../../Core/crates/tether-core/src/tools/remote.rs'), 'utf8');
  const lists = rust.match(/pub const REMOTE_(?:HOST_)?TOOLS: \[RemoteTool; \d+\] = \[[\s\S]*?\n\];/g) ?? [];
  assert.equal(lists.length, 2);
  const browser = [...lists.join('\n').matchAll(/tool: Tool::(\w+)/g)]
    .map(([, name]) => name.replace(/(?<=.)(?=[A-Z])/g, '_').toLowerCase());
  // Only a standalone host with a real device can offer the control sheet.
  const standalone = ['set_up_device_control', 'remove_device_control'];
  const demoNames = TOOLS.map(tool => tool.name);
  for (const name of [...standalone, 'get_device_control']) assert.ok(!demoNames.includes(name));
  assert.deepEqual([...demoNames, ...standalone].sort(), browser.sort());
});

test('a demo cannot open external links, erase its devices or copy an old pasteboard as a selection', () => {
  const client = demo();
  for (const tool of ['restart_device', 'erase_device', 'press_button', 'toggle_keyboard', 'open_url', 'uninstall_app']) {
    assert.ok(client.refused(IPHONE_ID, tool));
  }
  client.ok(IPHONE_ID, 'paste_text', { text: 'old text', insert: false });
  const result = client.ok(IPHONE_ID, 'copy_selection');
  assert.doesNotMatch(JSON.stringify(result), /old text/);
  assert.equal(pasteboardTextFrom(client.ok(IPHONE_ID, 'get_pasteboard')), 'old text');
  client.refused(IPHONE_ID, 'type_text', { text: 'no focus' });
});

test('text sent to a pasteboard reads back, on that device only', () => {
  const client = demo();
  assert.equal(pasteboardTextFrom(client.ok(IPHONE_ID, 'get_pasteboard')), null);
  client.ok(IPHONE_ID, 'paste_text', sendClipboardArguments('Lakeside Cabin'));
  assert.equal(pasteboardTextFrom(client.ok(IPHONE_ID, 'get_pasteboard')), 'Lakeside Cabin');
  assert.equal(pasteboardTextFrom(client.ok(PIXEL_ID, 'get_pasteboard')), null);
});

test('its tools fill every inspector tab', () => {
  const names = new Set(TOOLS.map((tool) => tool.name));
  // Previews are in the source of an app, which only Tether Preview has.
  assert.deepEqual(availableTabs(TOOLS), TABS.map((tab) => tab.id).filter((id) => id !== 'previews'));
  assert.ok(canReadReports(names));
  assert.ok(canRunAppActions(names));
});

test('every tool answers on every device, and says why when it declines', () => {
  const client = demo();
  for (const spec of DEVICES) {
    for (const { name } of TOOLS) {
      const result = client.call(spec.id, name);
      if (!result.isError) continue;
      assert.doesNotMatch(result.text, /not one of the tools/, name);
      assert.match(result.text, /[.?]$/, `${name}: ${result.text}`);
    }
  }
});

test('each device lists the settings a real one of its kind has', () => {
  const client = demo();
  const supported = (deviceId: string) => Object.entries(settingsOf(client, deviceId).settings)
    .filter(([, setting]) => (setting as { supported: boolean }).supported).map(([name]) => name).sort();
  const apple = ['appearance', 'increase_contrast', 'liquid_glass', 'location', 'reduce_motion', 'reduce_transparency',
    'show_borders', 'slow_animations', 'text_size', 'volume'];
  assert.deepEqual(supported(IPHONE_ID), apple);
  assert.deepEqual(supported(DUO_ID), apple);
  assert.deepEqual(supported(PIXEL_ID), ['appearance', 'battery_health', 'battery_level', 'battery_status', 'cellular_data',
    'cellular_voice', 'charger', 'color_filter', 'increase_contrast', 'location', 'network_latency', 'network_speed',
    'reduce_motion', 'signal_strength', 'slow_animations', 'text_size', 'volume']);
  // Liquid Glass is clear or tinted before iOS 27, and a strength from then on.
  assert.equal(settingsOf(client, IPHONE_ID).liquidGlassTintOnly, true);
  assert.equal(settingsOf(client, DUO_ID).liquidGlassTintOnly, false);
});

test('a changed setting reads back changed', () => {
  const client = demo();
  const changes: Array<[string, string, unknown, unknown]> = [
    [IPHONE_ID, 'text_size', 'extra-large', 'extra-large'],
    [IPHONE_ID, 'increase_contrast', true, true],
    [IPHONE_ID, 'reduce_motion', 'on', true],
    [IPHONE_ID, 'liquid_glass', 0.9, 1],
    [DUO_ID, 'liquid_glass', 0.25, 0.25],
    [IPHONE_ID, 'volume', 0, 0],
    [IPHONE_ID, 'appearance', 'dark', 'dark'],
    [PIXEL_ID, 'color_filter', 'grayscale', 'grayscale'],
    [PIXEL_ID, 'battery_level', 17, 17],
    [PIXEL_ID, 'charger', 'none', 'none'],
    [PIXEL_ID, 'network_speed', 'edge', { preset: 'edge', upload_kbps: 473.6, download_kbps: 473.6 }],
    [PIXEL_ID, 'network_latency', '10:20', { preset: null, minimum_ms: 10, maximum_ms: 20 }],
    [PIXEL_ID, 'signal_strength', 2, 2],
  ];
  for (const [deviceId, setting, value, read] of changes) {
    client.ok(deviceId, 'set_device_setting', { setting, value });
    assert.deepEqual(settingsOf(client, deviceId).settings[setting].value, read, setting);
  }
  assert.equal(volumeFrom(client.ok(IPHONE_ID, 'get_device_settings', { format: 'json' })), 0);
  // One device's change is its own.
  assert.equal(settingsOf(client, DUO_ID).settings.text_size.value, 'large');

  client.ok(IPHONE_ID, 'set_location', { latitude: 46.5, longitude: 12.1 });
  assert.deepEqual(settingsOf(client, IPHONE_ID).settings.location.value, { latitude: 46.5, longitude: 12.1 });
  client.ok(IPHONE_ID, 'play_route', { points: [[46.6, 12.2], [46.7, 12.3]], speed: 3 });
  assert.deepEqual(settingsOf(client, IPHONE_ID).settings.location.value, { latitude: 46.6, longitude: 12.2 });
  client.ok(IPHONE_ID, 'clear_location');
  assert.equal(settingsOf(client, IPHONE_ID).settings.location.value, null);

  client.ok(PIXEL_ID, 'set_device_language', { language: 'fr', region: 'FR' });
  assert.deepEqual(settingsOf(client, PIXEL_ID).locale, { language: 'fr', region: 'FR', supported: true, reason: null });
  assert.match(client.refused(IPHONE_ID, 'set_device_setting', { setting: 'voice_over', value: true }), /cannot run the VoiceOver/);
});

test('the apps, their preferences and their permissions are Lakeside’s', () => {
  const client = demo();
  for (const spec of DEVICES) {
    const raw = client.ok(spec.id, 'list_apps', { format: 'json', include_system: true });
    assert.equal(parseApps(raw).length, parseJSON(raw, 'apps').apps.length);
    assert.deepEqual(parseForegroundAppName(client.ok(spec.id, 'get_foreground_app').text),
      { name: 'Lakeside', bundleId: spec.bundleId });
  }

  const preferences = () => {
    const result = client.ok(IPHONE_ID, 'get_user_defaults', { bundle_id: bundleId(IPHONE_ID), format: 'json' });
    const parsed = parsePreferences(result);
    assert.equal(parsed.domains[0].entries.length, parseJSON(result, 'preferences').domains[0].entries.length);
    return new Map(parsed.domains[0].entries.map((entry) => [entry.key, entry.value]));
  };
  assert.equal(preferences().get('signedInEmail'), 'sam@example.com');
  assert.equal(preferences().get('favorite'), false);
  client.host.iphone.app.state = { ...client.host.iphone.app.state, favorite: true, reminder: true };
  assert.equal(preferences().get('favorite'), true);

  const permissions = () => {
    const result = client.ok(IPHONE_ID, 'list_app_permissions');
    const parsed = parsePermissions(result);
    assert.equal(parsed.length, parseJSON(result, 'permissions').entries.length);
    return Object.fromEntries(parsed.map((entry) => [entry.service, entry.authorization]));
  };
  assert.deepEqual(permissions(), { camera: 'granted', notifications: 'granted' });
  client.ok(IPHONE_ID, 'set_app_permission', { action: 'revoke', service: 'camera', bundle_id: bundleId(IPHONE_ID) });
  client.ok(IPHONE_ID, 'set_app_permission', { action: 'grant', service: 'face-id' });
  client.ok(IPHONE_ID, 'set_app_permission', { action: 'reset', service: 'notifications' });
  assert.deepEqual(permissions(), { camera: 'denied', 'face-id': 'granted' });

  client.ok(IPHONE_ID, 'send_push_notification', { payload: { aps: { alert: 'Your stay is near' } } });
  assert.match(client.refused(IPHONE_ID, 'send_push_notification', { payload: {} }), /"aps"/);
});

test('every file of each data container is listed and read, with the booking once made', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1_765_000_000_000 });
  const client = demo();
  const walk = (deviceId: string): Map<string, string> => {
    const files = new Map<string, string>();
    const visit = (path: string) => {
      const result = client.ok(deviceId, 'list_app_files', { bundle_id: bundleId(deviceId), path, format: 'json' });
      const folder = parseFolder(result);
      assert.equal(folder.entries.length, folder.total);
      folder.entries.forEach((entry: AppFile) => {
        const child = childPath(path, entry.name);
        if (entry.kind === 'folder') return visit(child);
        const read = parseAppFile(client.ok(deviceId, 'read_app_file', { bundle_id: bundleId(deviceId), path: child }));
        assert.equal(read.data.length, entry.size, child);
        assert.equal(read.size, entry.size, child);
        files.set(child, new TextDecoder().decode(read.data));
      });
    };
    visit('');
    return files;
  };
  assert.match(walk(IPHONE_ID).get('Library/Preferences/com.example.LakesideDemo.plist')!, /sam@example\.com/);
  assert.match(walk(PIXEL_ID).get('shared_prefs/lakeside.xml')!, /sam@example\.com/);
  assert.equal(walk(IPHONE_ID).has('Documents/trips.json'), false);

  const iphone = client.host.iphone;
  iphone.app.perform({ place: 'reserve', label: 'Reserve', role: 'Button', action: { do: 'reserve' } });
  t.mock.timers.tick(RESERVE_MS + 150);
  assert.equal(iphone.app.state.screen, 'booked');
  const trips = JSON.parse(walk(IPHONE_ID).get('Documents/trips.json')!);
  assert.deepEqual(trips.map((trip: { id: string; total: number }) => [trip.id, trip.total]), [['LK-2048', 384]]);
});

test('the simulator controls keep what is chosen, and go back and the keyboard work', () => {
  const client = demo();
  const camera = () => parseCameraFeed(client.ok(IPHONE_ID, 'get_camera_feed'));
  assert.deepEqual(camera(), { source: 'placeholder', mirror: 'auto' });
  client.ok(IPHONE_ID, 'set_camera_feed', { source: 'off' });
  client.ok(IPHONE_ID, 'set_camera_feed', { mirror: 'on' });
  assert.deepEqual(camera(), { source: 'off', mirror: 'on' });

  client.ok(IPHONE_ID, 'start_recording');
  const stopped = parseRecordingReply(client.ok(IPHONE_ID, 'stop_recording').text, 'iPhone 17');
  assert.equal(stopped.download, null);
  assert.match(stopped.message, /no movie to download/);

  const app = client.host.iphone.app;
  assert.equal(app.state.screen, 'listing');
  client.ok(IPHONE_ID, 'go_back');
  assert.equal(app.state.screen, 'stays');
  assert.match(client.refused(IPHONE_ID, 'go_back'), /nowhere to go back/);
  app.state = { ...app.state, screen: 'signin', focus: 'email' };
  assert.equal(client.ok(IPHONE_ID, 'hide_keyboard').text, 'Hid the keyboard.');
  assert.equal(app.state.focus, null);
});

test('views, web views and reports answer as a device without them does', () => {
  const client = demo();
  const status = parseLookinStatus(client.ok(IPHONE_ID, 'lookin_status', { format: 'json' }));
  assert.deepEqual(status.apps, []);
  assert.match(status.setup, /LookinServer/);
  const webViews = client.ok(IPHONE_ID, 'list_webviews').text;
  assert.deepEqual(parseWebViews(webViews), []);
  assert.match(webViews, /^No inspectable web views on iPhone 17\./);
  assert.deepEqual(parseReports(client.ok(IPHONE_ID, 'list_crash_reports', { format: 'json' })), []);
});

test('an emulator’s snapshots and settings are read, and a saved one is listed', () => {
  const client = demo();
  const names = () => parseSnapshots(client.ok(PIXEL_ID, 'list_emulator_snapshots', { format: 'json' })).map((entry) => entry.name);
  assert.deepEqual(names(), ['Signed_in']);
  client.ok(PIXEL_ID, 'save_emulator_snapshot', { name: 'Snapshot 1' });
  assert.deepEqual(names().sort(), ['Signed_in', 'Snapshot 1']);
  client.refused(PIXEL_ID, 'save_emulator_snapshot', { name: 'snapshot 1' });
  assert.deepEqual(parseEmulatorSettings(client.ok(PIXEL_ID, 'edit_emulator', { format: 'json' })),
    { name: 'Pixel 9', memoryMB: 2048, cores: 4, storageMB: 6144, boot: 'quick', hostCores: 8 });
});

test('a renamed device is listed under its new name', () => {
  const client = demo();
  client.session.handle({ type: 'subscribeDevices' } as { type: string });
  client.ok(IPHONE_ID, 'rename_simulator', { name: 'Sam’s iPhone' });
  const listed = client.events.filter((event) => event.type === 'devices').at(-1);
  assert.equal(listed.devices.find((device: { id: string }) => device.id === IPHONE_ID).name, 'Sam’s iPhone');
  assert.equal(parseJSON(client.ok(PIXEL_ID, 'list_apps'), 'apps').apps.length, 1);
});

test('the tools of the host itself need no device', () => {
  const client = demo();
  const catalog = client.ok('', 'list_simulator_models', { format: 'json' });
  assert.equal(parseSimulatorCatalog(catalog).models.length, parseJSON(catalog, 'models').models.length);
  client.refused('', 'create_simulator', { name: 'Test iPhone', model: 'iphone-17', os_version: '26.3' });

  const settings = () => Object.fromEntries(parseHostSettings(client.ok('', 'get_tether_settings')).map((entry) => [entry.key, entry.value]));
  assert.deepEqual(settings(), { slim_simulators: true, recording_format: 'mp4', recordings_include_frame: false });
  client.ok('', 'set_tether_setting', { key: 'recording_format', value: 'mov' });
  client.ok('', 'set_tether_setting', { key: 'slim_simulators', value: false });
  assert.deepEqual(settings(), { slim_simulators: false, recording_format: 'mov', recordings_include_frame: false });
  client.refused('', 'set_tether_setting', { key: 'appearance', value: 'dark' });
});

test('the accessibility audit counts the screen’s elements and says it is pretend', () => {
  const client = demo();
  for (const { id } of DEVICES) {
    const audit = parseAuditReport(client.ok(id, 'accessibility_audit'));
    assert.ok(audit.elementsChecked > 0);
    assert.equal(audit.issues.length, 0);
    assert.match(audit.notes.join(' '), /pretend/);
  }
});

test('the demo keeps biometrics, connectivity and time zones on the right devices', () => {
  const client = demo();
  const pixel = client.host.device(PIXEL_ID)!;
  for (const sensor of ['face_id', 'touch_id']) {
    client.ok(IPHONE_ID, 'simulate_biometric', { sensor, action: 'enroll' });
    assert.equal(client.host.iphone.memory.enrolled, true);
    for (const action of ['match', 'nonmatch']) client.ok(IPHONE_ID, 'simulate_biometric', { sensor, action });
    client.ok(IPHONE_ID, 'simulate_biometric', { sensor, action: 'unenroll' });
    assert.equal(client.host.iphone.memory.enrolled, false);
  }
  client.refused(IPHONE_ID, 'simulate_biometric', { sensor: 'unknown', action: 'match' });
  client.refused(PIXEL_ID, 'simulate_biometric', { sensor: 'face_id', action: 'match' });
  for (const radio of ['wifi', 'bluetooth', 'mobile_data', 'airplane']) {
    client.ok(PIXEL_ID, 'set_radio', { radio, enabled: false });
    assert.equal(pixel.memory.radios.get(radio), false);
    client.ok(PIXEL_ID, 'set_radio', { radio, enabled: true });
    assert.equal(pixel.memory.radios.get(radio), true);
  }
  client.refused(IPHONE_ID, 'set_radio', { radio: 'wifi', enabled: true });
  client.refused(PIXEL_ID, 'set_radio', { radio: 'wifi', enabled: 'false' });
  client.refused(PIXEL_ID, 'set_radio', { radio: 'other', enabled: true });
  for (const id of [IPHONE_ID, PIXEL_ID]) {
    const device = client.host.device(id)!;
    client.ok(id, 'set_time_zone', { zone: 'Asia/Singapore' });
    client.refused(id, 'set_time_zone', { zone: '../UTC' });
    assert.equal(device.memory.timeZone, 'Asia/Singapore');
    assert.equal(client.host.device(DUO_ID)!.memory.timeZone, null);
    client.ok(id, 'set_time_zone', { zone: 'reset' });
    assert.equal(device.memory.timeZone, null);
  }
});

test('delivered alerts are read and cleared for one app on one simulator', () => {
  const client = demo();
  const target = { bundle_id: bundleId(IPHONE_ID) };
  const read = (id: string) => parseNotifications(client.ok(id, 'list_notifications', target), target.bundle_id);
  const alert = { title: 'Your trip', subtitle: 'Lakeside', body: 'Check in at noon' };
  for (const value of [alert, 'New message']) {
    client.ok(IPHONE_ID, 'send_push_notification', { ...target, payload: { aps: { alert: value } } });
  }
  client.ok(IPHONE_ID, 'send_push_notification', { ...target, payload: { aps: { 'content-available': 1 } } });
  client.ok(DUO_ID, 'send_push_notification', { ...target, payload: { aps: { alert: 'Another device' } } });
  for (const name of ['list_notifications', 'clear_notifications']) {
    client.refused(PIXEL_ID, name, { bundle_id: bundleId(PIXEL_ID) });
    client.refused(IPHONE_ID, name, { bundle_id: 'another.app' });
  }
  const entries = read(IPHONE_ID);
  assert.equal(entries.length, 2);
  assert.equal(entries[0].body, 'New message');
  assert.deepEqual(entries[1], { ...alert, id: entries[1].id, date: entries[1].date });
  assert.equal(clearedNotifications(client.ok(IPHONE_ID, 'clear_notifications', target), target.bundle_id), 2);
  assert.deepEqual(read(IPHONE_ID), []);
  assert.equal(read(DUO_ID)[0].body, 'Another device');
});

test('clearing Lakeside signs out only that device and removes its saved data without uninstalling', () => {
  const client = demo();
  for (const id of [IPHONE_ID, PIXEL_ID]) {
    const device = client.host.device(id)!;
    device.app.state = { ...device.app.state, favorite: true };
    device.memory.bookings.push(new Date().toISOString());
    client.refused(id, 'clear_app_data', { bundle_id: 'another.app' });
    assert.equal(device.app.state.favorite, true);
    client.ok(id, 'clear_app_data', { bundle_id: device.spec.bundleId });
    assert.equal(device.app.state.favorite, false);
    assert.equal(device.app.state.screen, 'signin');
    assert.deepEqual(device.memory.bookings, []);
    assert.equal(parseApps(client.ok(id, 'list_apps'))[0].bundleId, device.spec.bundleId);
  }
  assert.equal(client.host.device(DUO_ID)!.app.state.screen, 'listing');
});

test('demo limitations are explicit for unsupported actions and single-app Split View', () => {
  const client = demo();
  for (const name of ['clone_simulator', 'erase_simulator']) {
    assert.match(client.refused(IPHONE_ID, name, name === 'clone_simulator' ? { name: 'Copy' } : {}), /Shut down/);
    client.refused(PIXEL_ID, name);
  }
  client.refused(IPHONE_ID, 'split_view', { action: 'status' });
  assert.match(client.ok(DUO_ID, 'split_view', { action: 'status' }).text, /Full screen/);
  assert.match(client.refused(DUO_ID, 'split_view', { action: 'left' }), /only runs Lakeside/);
  assert.match(client.refused(DUO_ID, 'gesture', { kind: 'rotate', degrees: 90 }), /single taps/);
});

test('the Duo validates every keyframe before folding and replies after reaching its last target', { timeout: 2000 }, async () => {
  const client = demo();
  const duo = client.host.device(DUO_ID)!;
  const first = { at_ms: 0, angle: 0 };
  for (const last of [null, { at_ms: 0, angle: 90 }, { at_ms: 1, angle: 181 }, { at_ms: 60_001, angle: 90 }]) {
    client.refused(DUO_ID, 'fold_timeline', { keyframes: [first, last] });
    assert.equal(duo.hingeAngle, 180);
  }
  const keyframes = [first, { at_ms: 10, angle: 90 }];
  client.refused(IPHONE_ID, 'fold_timeline', { keyframes });
  const { promise, resolve } = Promise.withResolvers<RemoteResult>();
  const session = client.host.connect((message) => {
    const event = message as { type: string; result: RemoteResult };
    if (event.type === 'reply') resolve(event.result);
  });
  session.handle({ type: 'callTool', requestId: 1, deviceId: DUO_ID, tool: 'fold_timeline',
    argumentsJson: JSON.stringify({ keyframes }) } as { type: string });
  const result = await promise;
  assert.equal(result.type, 'tool');
  assert.equal(result.isError, false);
  assert.match(result.text, /90°/);
  assert.equal(duo.hingeAngle, 90);
  assert.equal(duo.displayRevision, 2);
  session.close();
});

test('demo reviews issue opaque edit tokens and reject stale writes against a replacement r1', () => {
  const client = demo();
  const created = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    notes: [{ number: 1, kind: 'bug', text: 'First note', shapes: [], elements: [], linked_notes: [] }],
  }).text);
  assert.equal(created.id, 'r1');
  assert.equal(typeof created.editToken, 'string');
  assert.ok(created.editToken.trim().length > 0);

  const listed = JSON.parse(client.ok(IPHONE_ID, 'list_reviews', { format: 'json' }).text);
  assert.equal(listed.reviews[0].editToken, created.editToken);
  const fetched = JSON.parse(client.ok(IPHONE_ID, 'get_review', { id: 'r1', format: 'json' }).text);
  assert.equal(fetched.editToken, created.editToken);

  // Missing edit_token is refused for edit, note_status, and delete.
  client.refused(IPHONE_ID, 'save_review', { review_id: 'r1', remove: true });
  client.refused(IPHONE_ID, 'save_review', {
    review_id: 'r1',
    note_status: { note: 1, status: 'accepted' },
  });

  // Valid edit rotates the token; old token is then rejected.
  const edited = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    review_id: 'r1',
    edit_token: created.editToken,
    format: 'json',
    notes: [{ number: 1, kind: 'change', text: 'Updated note', shapes: [], elements: [], linked_notes: [] }],
  }).text);
  assert.notEqual(edited.editToken, created.editToken);
  client.refused(IPHONE_ID, 'save_review', {
    review_id: 'r1',
    edit_token: created.editToken,
    remove: true,
  });

  // Delete r1 with its current token and create a replacement r1 with a fresh token.
  client.ok(IPHONE_ID, 'save_review', { review_id: 'r1', edit_token: edited.editToken, remove: true });
  const replacement = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    notes: [{ number: 1, kind: 'question', text: 'Replacement r1', shapes: [], elements: [], linked_notes: [] }],
  }).text);
  assert.equal(replacement.id, 'r1');
  assert.notEqual(replacement.editToken, created.editToken);
  assert.notEqual(replacement.editToken, edited.editToken);

  // Stale tokens from the deleted r1 cannot edit, change status, or delete the replacement r1.
  for (const staleToken of [created.editToken, edited.editToken]) {
    client.refused(IPHONE_ID, 'save_review', {
      review_id: 'r1',
      edit_token: staleToken,
      remove: true,
    });
    client.refused(IPHONE_ID, 'save_review', {
      review_id: 'r1',
      edit_token: staleToken,
      note_status: { note: 1, status: 'accepted' },
    });
    client.refused(IPHONE_ID, 'save_review', {
      review_id: 'r1',
      edit_token: staleToken,
      notes: [{ number: 1, kind: 'bug', text: 'Stale overwrite', shapes: [], elements: [], linked_notes: [] }],
    });
  }
  const stillThere = JSON.parse(client.ok(IPHONE_ID, 'get_review', { id: 'r1', format: 'json' }).text);
  assert.equal(stillThere.notes[0].text, 'Replacement r1');
  assert.equal(stillThere.editToken, replacement.editToken);

  // Accept and reopen each need the current token and rotate it.
  const accepted = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    review_id: 'r1',
    edit_token: replacement.editToken,
    format: 'json',
    note_status: { note: 1, status: 'accepted' },
  }).text);
  assert.equal(accepted.notes[0].status, 'accepted');
  assert.notEqual(accepted.editToken, replacement.editToken);
  client.refused(IPHONE_ID, 'save_review', {
    review_id: 'r1',
    edit_token: replacement.editToken,
    note_status: { note: 1, status: 'open' },
  });
  const reopened = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    review_id: 'r1',
    edit_token: accepted.editToken,
    format: 'json',
    note_status: { note: 1, status: 'open', comment: 'Still clipped' },
  }).text);
  assert.equal(reopened.notes[0].status, 'open');
  assert.notEqual(reopened.editToken, accepted.editToken);
});

const noteArg = (text: string, extra: Record<string, unknown> = {}) =>
  ({ number: 1, kind: 'change', text, shapes: [], elements: [], linked_notes: [], ...extra });
const NOTHING_SHARED = { includeScreenshot: false, includeCrops: false, includeElements: false, includeNetwork: false, includeLogs: false };
const readReview = (client: ReturnType<typeof demo>, id: string) =>
  JSON.parse(client.ok(IPHONE_ID, 'get_review', { id, format: 'json' }).text);
const listReviews = (client: ReturnType<typeof demo>, args: Record<string, unknown> = {}) =>
  JSON.parse(client.ok(IPHONE_ID, 'list_reviews', { format: 'json', ...args }).text);

test('demo reviews keep their sharing choices as ceilings that an edit can narrow but never widen', () => {
  const client = demo();
  const element = { ref: '@e2', role: 'Button', label: 'Reserve', frame: { x: 10, y: 10, width: 100, height: 40 } };
  const created = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    context: NOTHING_SHARED,
    notes: [noteArg('Hidden element', { elements: [element] })],
  }).text);
  assert.deepEqual(created.context, NOTHING_SHARED);
  assert.deepEqual(created.notes[0].elements, []);
  assert.equal(created.screens.length, 1);
  assert.equal(created.screens[0].imageFile, null);
  assert.deepEqual(created.screens[0].elements, []);

  // Reopened, the record still says nothing was shared.
  const fetched = readReview(client, created.id);
  assert.deepEqual(fetched.context, NOTHING_SHARED);
  assert.deepEqual(fetched.notes[0].elements, []);
  assert.equal(listReviews(client).reviews[0].firstScreenFile ?? null, null);

  // An edit that asks to share everything again is held to the original choices, and an edit that
  // sends no context keeps them.
  const widened = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    review_id: created.id,
    edit_token: created.editToken,
    context: { includeScreenshot: true, includeCrops: true, includeElements: true, includeNetwork: true, includeLogs: true },
    notes: [noteArg('Second save', { elements: [element] })],
  }).text);
  assert.deepEqual(widened.context, NOTHING_SHARED);
  assert.deepEqual(widened.notes[0].elements, []);
  const kept = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    review_id: created.id,
    edit_token: widened.editToken,
    notes: [noteArg('Third save', { elements: [element] })],
  }).text);
  assert.deepEqual(kept.context, NOTHING_SHARED);
  assert.deepEqual(kept.notes[0].elements, []);

  // A review that shared elements keeps them, and narrowing drops them at once.
  const shared = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    notes: [noteArg('Shared element', { elements: [element] })],
  }).text);
  assert.equal(shared.context.includeElements, true);
  assert.equal(shared.notes[0].elements.length, 1);
  assert.equal(shared.notes[0].elements[0].role, 'Button');
  const narrowed = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    review_id: shared.id,
    edit_token: shared.editToken,
    context: { includeElements: false },
    notes: [noteArg('Shared element', { elements: [element] })],
  }).text);
  assert.equal(narrowed.context.includeElements, false);
  assert.deepEqual(narrowed.notes[0].elements, []);
  assert.deepEqual(readReview(client, shared.id).notes[0].elements, []);
});

test('demo reviews get unique live ids and refuse invalid changes without touching history', () => {
  const client = demo();
  const save = (text: string) => JSON.parse(client.ok(IPHONE_ID, 'save_review', { format: 'json', notes: [noteArg(text)] }).text);
  const r1 = save('one');
  const r2 = save('two');
  assert.deepEqual([r1.id, r2.id], ['r1', 'r2']);

  // Deleting r1 and saving again must not make a second r2.
  client.ok(IPHONE_ID, 'save_review', { review_id: 'r1', edit_token: r1.editToken, remove: true });
  const r3 = save('three');
  assert.equal(r3.id, 'r3');
  const ids = listReviews(client).reviews.map((item: { id: string }) => item.id);
  assert.deepEqual(ids, ['r3', 'r2']);
  assert.equal(new Set(ids).size, ids.length);

  // Deleting the newest and saving again may reuse its id with a fresh token.
  client.ok(IPHONE_ID, 'save_review', { review_id: 'r3', edit_token: r3.editToken, remove: true });
  const again = save('again');
  assert.equal(again.id, 'r3');
  assert.notEqual(again.editToken, r3.editToken);

  const before = JSON.stringify(listReviews(client));
  const token = r2.editToken;
  const refusals: Array<Record<string, unknown>> = [
    { remove: true },
    { remove: true, edit_token: token },
    { note_status: { note: 1, status: 'accepted' } },
    { edit_token: token, notes: [noteArg('x')] },
    { review_id: 'r99', edit_token: token, remove: true },
    { review_id: 'r99', edit_token: token, note_status: { note: 1, status: 'accepted' } },
    { review_id: 'r2', edit_token: token, note_status: { note: 7, status: 'accepted' } },
    { review_id: 'r2', edit_token: token, note_status: { note: 1, status: 'resolved' } },
    { review_id: 'r2', edit_token: token, note_status: { note: 0, status: 'accepted' } },
    { review_id: 'r2', edit_token: token, note_status: 'accepted' },
    { review_id: 'r2', edit_token: '  ', remove: true },
    { review_id: 'r2', edit_token: token, outcome: 'maybe' },
    { review_id: 'r2', edit_token: token, notes: 'nope' },
    { review_id: 'r2', edit_token: token, context: 'all' },
    { request_id: 'req-1', outcome: 'declined' },
    { request_id: 'req-1', notes: [noteArg('x')] },
    { unknown_key: true },
  ];
  for (const args of refusals) {
    assert.ok(client.refused(IPHONE_ID, 'save_review', args), JSON.stringify(args));
    assert.equal(JSON.stringify(listReviews(client)), before, `history changed by ${JSON.stringify(args)}`);
  }
  // The token never rotated, so it still works once.
  assert.equal(readReview(client, 'r2').editToken, token);
});

test('demo review answers match the host: acknowledgement text, errors, shapes and list options', () => {
  const client = demo();
  const created = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json',
    prompt: 'Check Lakeside',
    notes: [noteArg('Open note'), noteArg('Second', { number: 2 })],
  }).text);
  const shaped = readReview(client, 'r1');
  for (const key of ['id', 'editToken', 'deviceId', 'deviceName', 'deviceKind', 'createdAt', 'updatedAt', 'outcome', 'context', 'screens', 'notes']) {
    assert.ok(key in shaped, `get_review has ${key}`);
  }
  assert.equal(shaped.deviceId, IPHONE_ID);
  assert.equal(shaped.screens[0].index, 1);
  assert.deepEqual(shaped.notes.map((note: { screenIndex: number }) => note.screenIndex), [1, 1]);
  assert.equal(readReview(client, 'LATEST').id, 'r1');

  // Delete answers with the host's sentence.
  const other = JSON.parse(client.ok(IPHONE_ID, 'save_review', { format: 'json', notes: [noteArg('Other')] }).text);
  assert.equal(client.ok(IPHONE_ID, 'save_review', { review_id: other.id, edit_token: other.editToken, remove: true }).text, `Deleted review ${other.id}.`);

  // Errors read like the host's.
  assert.equal(client.refused(IPHONE_ID, 'get_review', { id: 'r42' }), 'Review "r42" was not found.');
  assert.match(client.refused(IPHONE_ID, 'get_review', {}), /"id" is required/);
  assert.match(client.refused(IPHONE_ID, 'save_review', { review_id: 'r42', edit_token: 'x', remove: true }), /was not found/);
  assert.match(client.refused(IPHONE_ID, 'save_review', { review_id: 'r1', edit_token: 'wrong', remove: true }), /changed/);
  assert.match(client.refused(IPHONE_ID, 'save_review', {
    review_id: 'r1', edit_token: created.editToken, note_status: { note: 9, status: 'accepted' },
  }), /has no note #9/);
  assert.match(client.refused(IPHONE_ID, 'save_review', {
    review_id: 'r1', edit_token: created.editToken, note_status: { note: 1, status: 'resolved' },
  }), /"open" or "accepted"/);
  assert.match(client.refused(IPHONE_ID, 'save_review', { request_id: 'req-1', outcome: 'declined' }), /No matching pending review request/);

  // The first note of two is accepted: the record rotates and only that note changes.
  const accepted = JSON.parse(client.ok(IPHONE_ID, 'save_review', {
    format: 'json', review_id: 'r1', edit_token: created.editToken, note_status: { note: 1, status: 'accepted' },
  }).text);
  assert.deepEqual(accepted.notes.map((note: { status: string }) => note.status), ['accepted', 'open']);
  assert.notEqual(accepted.editToken, created.editToken);
  const listed = listReviews(client).reviews[0];
  assert.equal(listed.acceptedNotes, 1);
  assert.equal(listed.openNotes, 1);
  assert.equal(listed.screenCount, 1);

  // open_only and limit work as on the Mac.
  client.ok(IPHONE_ID, 'save_review', { format: 'json', notes: [] });
  assert.equal(listReviews(client).reviews.length, 2);
  assert.deepEqual(listReviews(client, { open_only: true }).reviews.map((item: { id: string }) => item.id), ['r1']);
  assert.equal(listReviews(client, { limit: 1 }).reviews.length, 1);
  client.refused(IPHONE_ID, 'list_reviews', { limit: 0 });
});
