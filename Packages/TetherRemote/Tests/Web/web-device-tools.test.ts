import assert from 'node:assert/strict';
import test from 'node:test';

import { deviceToolPosition } from '../../Web/src/lib/deviceTools.ts';

const pane = { width: 1100, height: 800, stageHeight: 640 };

test('small panes and tall session banners keep device tools in the bottom row', () => {
  for (const width of [0, 390, 560, 739.5]) {
    assert.equal(deviceToolPosition({ ...pane, width }, 320, true), null);
  }
  assert.equal(deviceToolPosition({ ...pane, height: 479 }, 320, false), null);
  assert.equal(deviceToolPosition({ ...pane, stageHeight: 140 }, 320, false), null);
});

test('the tools sit beside the picture and follow its vertical center below any banners', () => {
  for (const width of [740, 960, 1440]) {
    assert.ok(deviceToolPosition({ ...pane, width }, 320, true));
  }
  assert.deepEqual(deviceToolPosition(pane, 320, true), { bottom: 'calc(100% + 320px)', left: '750px' });
  assert.deepEqual(deviceToolPosition({ ...pane, stageHeight: 530 }, 320, false),
    { bottom: 'calc(100% + 265px)', left: '728px' });
});

test('an oversized or connecting device keeps the group inside the reserved edge', () => {
  for (const screen of [undefined, 0, 1080, 2160]) {
    assert.equal(deviceToolPosition(pane, screen, true)?.left, '1048px');
  }
});

test('the gap follows the actual bezel on a large foldable', () => {
  const room = { ...pane, width: 1952 };
  assert.equal(deviceToolPosition(room, 1700, true, 1760)?.left, '1874px');
});
