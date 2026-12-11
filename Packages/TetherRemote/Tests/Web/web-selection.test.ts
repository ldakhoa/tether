// The sidebar's "No devices" row and Connect a Device, as the Mac app has them
// (`DeviceID.noDevicesRow`, `DeviceListModel.selection`, `DeviceDetailView`, `ConnectDeviceView`).
//
//   /opt/homebrew/bin/node --test Packages/TetherRemote/Tests/Web/web-selection.test.ts

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import {
  CONNECT_DEVICE,
  NO_DEVICES_ROW,
  remembersSelection,
  showsConnectDevice,
} from '../../Web/src/lib/selection.ts';

const APP = new URL('../../../../App/Sources/', import.meta.url);

test('the row has the Mac’s identifier', () => {
  const sidebar = readFileSync(new URL('Views/DeviceSidebar.swift', APP), 'utf8');
  assert.ok(sidebar.includes(`static let noDevicesRow = DeviceID("${NO_DEVICES_ROW}")`));
});

test('choosing the row is not kept for the next visit, choosing a device is', () => {
  assert.equal(remembersSelection(NO_DEVICES_ROW), false);
  assert.equal(remembersSelection('00000000-0000-0000-0000-00000000A001'), true);
  // The Mac saves every selection but the row's.
  const model = readFileSync(new URL('Models/DeviceListModel.swift', APP), 'utf8');
  assert.ok(model.includes('if selection != oldValue, let selection, selection != .noDevicesRow {'));
});

test('Connect a Device shows whenever devices are listed and none is chosen', () => {
  // The row, nothing, or a device that has gone.
  assert.equal(showsConnectDevice(3, false), true);
  assert.equal(showsConnectDevice(1, true), false);
  // With no devices at all the page keeps its own message.
  assert.equal(showsConnectDevice(0, false), false);
});

test('the title and text are the Mac’s', () => {
  const view = readFileSync(new URL('Views/ConnectDeviceView.swift', APP), 'utf8');
  assert.ok(view.includes(`Text("${CONNECT_DEVICE.title}")`));
  assert.ok(view.includes(`Text("${CONNECT_DEVICE.text.replace('\n', '\\n')}")`));
});
