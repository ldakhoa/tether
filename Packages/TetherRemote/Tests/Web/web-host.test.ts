// What the page shows and says when Tether runs on Linux instead of a Mac.
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { uninstallWaitingMessage } from '../../Web/src/lib/apps.ts';
import { arrangeDeviceSections } from '../../Web/src/lib/devices.ts';
import { LINUX_HOST, hostComputer, isLinuxHost, offeredByLinux, rememberHost } from '../../Web/src/lib/host.ts';
import { SPEAKER_WORDS } from '../../Web/src/lib/sound.ts';
import { availableTabs } from '../../Web/src/lib/tools.ts';
import type { Device } from '../../Web/src/types.ts';

const MAC = [{ name: 'describe_ui' }];
const LINUX = [...MAC, { name: LINUX_HOST }];

test('a host is a Mac unless it says otherwise', () => {
  assert.equal(offeredByLinux(undefined), false);
  assert.equal(offeredByLinux(MAC), false);
  assert.equal(hostComputer(), 'Mac');
  assert.match(SPEAKER_WORDS.hostOff, /--device-sound/);
  rememberHost(LINUX);
  try {
    assert.ok(isLinuxHost());
    assert.equal(hostComputer(), 'computer');
    assert.equal(uninstallWaitingMessage('Notes'), 'Uninstalling Notes: allow it on the computer.');
    assert.equal(SPEAKER_WORDS.hostOff, 'Tether on Linux sends no sound.');
  } finally {
    rememberHost(MAC);
  }
  assert.equal(isLinuxHost(), false);
});

test('a Linux host has no network capture to turn on and no cable to plug in', () => {
  assert.deepEqual(availableTabs(MAC), ['network']);
  assert.deepEqual(availableTabs(LINUX), []);

  const simulator = { id: 'A', name: 'iPhone', kind: 'simulator', platform: 'iOS', state: 'booted' } as Device;
  const sections = (plugsInDevices: boolean) => arrangeDeviceSections([simulator], { plugsInDevices }).map((section) => section.id);
  assert.deepEqual(sections(true), ['physical', 'simulator']);
  assert.deepEqual(sections(false), ['simulator']);
});
