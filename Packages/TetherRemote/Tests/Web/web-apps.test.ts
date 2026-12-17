// The apps list's scopes, as the Mac's Apps tab has them.
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-apps.test.ts

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import {
  appScopeOptions,
  appsInList,
  canUninstall,
  defaultTarget,
  parseForegroundApp,
  parseForegroundAppName,
  payloadTarget,
  readPayloadFile,
  targetAppGroups,
  uninstalledMessage,
  uninstallWaitingMessage,
} from '../../Web/src/lib/apps.ts';
import type { InstalledAppEntry } from '../../Web/src/lib/tools.ts';

function app(name: string, bundleId: string, flags: Partial<InstalledAppEntry> = {}): InstalledAppEntry {
  return { name, bundleId, version: '1.0', system: false, developer: false, removable: false, running: false, ...flags };
}

const APPS = [
  app('Settings', 'com.apple.Preferences', { system: true }),
  app('notes 10', 'com.example.Notes10', { developer: true, removable: true }),
  app('Journal', 'com.apple.Journal', { system: true, removable: true }),
  app('Notes 9', 'com.example.Notes9', { developer: true, removable: true, version: '2.4' }),
];

const names = (apps: InstalledAppEntry[]) => apps.map((entry) => entry.name);

test('the scopes are the Mac’s, with Android’s names there', () => {
  assert.deepEqual(appScopeOptions(false).map((option) => option.label), ['All', 'Developer', 'Removable', 'Apple']);
  assert.deepEqual(appScopeOptions(true).map((option) => option.label), ['All', 'Installed', 'Removable', 'System']);
});

test('each scope keeps its apps, sorted by name', () => {
  assert.deepEqual(names(appsInList(APPS, 'all', '', false)), ['Journal', 'Notes 9', 'notes 10', 'Settings']);
  assert.deepEqual(names(appsInList(APPS, 'developer', '', false)), ['Notes 9', 'notes 10']);
  assert.deepEqual(names(appsInList(APPS, 'removable', '', false)), ['Journal', 'Notes 9', 'notes 10']);
  assert.deepEqual(names(appsInList(APPS, 'apple', '', false)), ['Journal', 'Settings']);
});

test('Apple means the identifier on Apple’s platforms and the system flag on Android', () => {
  const android = [
    app('Camera', 'com.android.camera', { system: true }),
    app('Mine', 'com.apple.lookalike', { developer: true }),
  ];
  assert.deepEqual(names(appsInList(android, 'apple', '', true)), ['Camera']);
});

test('the filter looks in the name, identifier and version for every word', () => {
  assert.deepEqual(names(appsInList(APPS, 'all', 'notes 2.4', false)), ['Notes 9']);
  assert.deepEqual(names(appsInList(APPS, 'all', 'COM.APPLE', false)), ['Journal', 'Settings']);
  assert.deepEqual(names(appsInList(APPS, 'developer', 'journal', false)), []);
});

test('an app without the flags counts as a developer’s when it is not a system app', () => {
  const plain: InstalledAppEntry[] = [
    { name: 'A', bundleId: 'com.example.a', running: false },
    { name: 'B', bundleId: 'com.apple.b', system: true, running: false },
  ];
  assert.deepEqual(names(appsInList(plain, 'developer', '', false)), ['A']);
  assert.deepEqual(names(appsInList(plain, 'removable', '', false)), ['A']);
});

const TOOLS = new URL('../../../../Core/crates/tether-core/src/tools/', import.meta.url);

test('the app in front is read from the tool’s sentence, which is still the tool’s', () => {
  assert.ok(readFileSync(new URL('exec.rs', TOOLS), 'utf8').includes('"Foreground app: {} ({}).",'));
  assert.equal(parseForegroundApp('Foreground app: Notes (com.example.Notes).'), 'com.example.Notes');
  assert.equal(parseForegroundApp('Foreground app: Notes (beta) (com.example.Notes).'), 'com.example.Notes');
  assert.equal(parseForegroundApp('No app is in the foreground (the Home Screen, or the device cannot tell).'), null);
  assert.deepEqual(parseForegroundAppName('Foreground app: Notes (beta) (com.example.Notes).'),
    { name: 'Notes (beta)', bundleId: 'com.example.Notes' });
  assert.equal(parseForegroundAppName('No app is in the foreground (the Home Screen, or the device cannot tell).'), null);
});

test('App Actions starts on the developer’s app in front, else their first by name', () => {
  assert.equal(defaultTarget(APPS, 'com.example.Notes10'), 'com.example.Notes10');
  // An app in front that ships with the system, and no app in front, both leave the first by name.
  assert.equal(defaultTarget(APPS, 'com.apple.Preferences'), 'com.example.Notes9');
  assert.equal(defaultTarget(APPS, null), 'com.example.Notes9');
  assert.equal(defaultTarget(APPS.filter((entry) => !entry.developer), null), null);
});

test('the target pop-up lists the developer’s apps, then the others, then the rest', () => {
  const custom = { value: 'custom', label: 'Custom Bundle ID…' };
  const groups = targetAppGroups(APPS, [custom]);
  assert.deepEqual(groups.map((group) => group.label), ['Developer Apps', 'Other Apps', '']);
  assert.deepEqual(groups[0].options.map((option) => option.label), ['Notes 9', 'notes 10']);
  assert.deepEqual(groups[1].options.map((option) => option.label), ['Journal', 'Settings']);
  assert.deepEqual(targetAppGroups([], [custom]), [{ label: '', options: [custom] }]);
});

function file(name: string, content: Uint8Array, size = content.length) {
  return { name, size, arrayBuffer: async () => content.slice().buffer as ArrayBuffer };
}

test('a .json or .apns file of UTF-8 text opens as a payload', async () => {
  const bytes = new TextEncoder().encode('{"aps":{"alert":"Xin chào"}}');
  assert.equal(await readPayloadFile(file('push.apns', bytes)), '{"aps":{"alert":"Xin chào"}}');
  assert.equal(await readPayloadFile(file('Push.JSON', bytes)), '{"aps":{"alert":"Xin chào"}}');
  await assert.rejects(readPayloadFile(file('push.txt', bytes)),
    { message: 'push.txt isn’t a payload file. Choose a .json or .apns file.' });
  await assert.rejects(readPayloadFile(file('push.json', Uint8Array.of(0xff, 0xfe, 0x00))),
    { message: 'push.json isn’t a text file.' });
  await assert.rejects(readPayloadFile(file('push.json', bytes, 1_000_000)),
    { message: 'push.json is too large for a push payload.' });
});

test('a payload that names an installed app picks it as the target', () => {
  assert.equal(payloadTarget('{"Simulator Target Bundle":" com.example.Notes9 "}', APPS), 'com.example.Notes9');
  assert.equal(payloadTarget('{"Simulator Target Bundle":"com.example.gone"}', APPS), null);
  assert.equal(payloadTarget('{"aps":{}}', APPS), null);
  assert.equal(payloadTarget('not JSON', APPS), null);
  assert.equal(payloadTarget('null', APPS), null);
});

test('only an app the person installed can be uninstalled, on a host that can', () => {
  const offered = new Set(['uninstall_app']);
  assert.deepEqual(APPS.filter((entry) => canUninstall(entry, offered)).map((entry) => entry.bundleId), [
    'com.example.Notes10', 'com.example.Notes9',
  ]);
  // An app the device says it cannot remove is not offered either.
  assert.equal(canUninstall(app('Kept', 'com.example.Kept'), offered), false);
  // A host from before the list had the tool.
  assert.equal(APPS.some((entry) => canUninstall(entry, new Set(['launch_app']))), false);
});

test('the wait for the person at the host is said, and then the result', () => {
  assert.equal(uninstallWaitingMessage('Notes'), 'Uninstalling Notes: allow it on the Mac.');
  assert.equal(uninstalledMessage('Notes'), 'Uninstalled Notes.');
});
