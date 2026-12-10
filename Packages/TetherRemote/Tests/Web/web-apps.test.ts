// The apps list's scopes, as the Mac's Apps tab has them.
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-apps.test.ts

import assert from 'node:assert/strict';
import test from 'node:test';

import { appScopeOptions, appsInList } from '../../Web/src/lib/apps.ts';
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
