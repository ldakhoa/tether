// What the Devices page says when it lists no device, and what to do next.

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ADD_MAC_COMMAND, emptyDevicesState } from '../Web/src/emptyDevices.ts';

test('an administrator of a fleet with no Macs gets the command to add one and how to join from the Mac', () => {
  const state = emptyDevicesState([], true);
  assert.equal(state.kind, 'no-macs');
  assert.equal(state.command, 'tether hub host add "Studio Mac"');
  assert.equal(state.command, ADD_MAC_COMMAND);
  assert.match(state.note ?? '', /Join Fleet/);
});

test('anyone else is told to ask an administrator and is shown no command', () => {
  const state = emptyDevicesState([], false);
  assert.equal(state.kind, 'no-macs');
  assert.equal(state.command, undefined);
  assert.match(state.text, /Ask an administrator/);
});

test('Macs that are all offline are not described as an empty fleet', () => {
  for (const admin of [true, false]) {
    const one = emptyDevicesState([{ connected: false }], admin);
    const many = emptyDevicesState([{ connected: false }, { connected: false }], admin);
    assert.equal(one.kind, 'offline');
    assert.equal(many.kind, 'offline');
    assert.equal(one.command, undefined);
    assert.match(one.text, /^The Mac in this fleet is not connected/);
    assert.match(many.text, /^None of the 2 Macs in this fleet is connected/);
    assert.notEqual(one.title, many.title);
  }
  assert.match(emptyDevicesState([{ connected: false }], false).note ?? '', /ask an administrator/);
});

test('a connected Mac with no devices says what it reports and where to look', () => {
  const state = emptyDevicesState([{ connected: true }, { connected: false }], true);
  assert.equal(state.kind, 'no-devices');
  assert.match(state.text, /connected Mac reports no simulators/);
  assert.match(state.note ?? '', /Rescan/);
  assert.match(emptyDevicesState([{ connected: true }], false).note ?? '', /Ask an administrator/);
});

test('the three situations never share a sentence', () => {
  const titles = [
    emptyDevicesState([], true), emptyDevicesState([{ connected: false }], true), emptyDevicesState([{ connected: true }], true),
  ].map(state => state.title);
  assert.equal(new Set(titles).size, 3);
});
