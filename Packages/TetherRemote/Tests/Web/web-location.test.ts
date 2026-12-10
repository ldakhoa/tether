import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  CUSTOM_LOCATION,
  LOCATION_PRESETS,
  locationChoice,
  locationGroups,
  locationSummary,
  NO_LOCATION,
  ROUTE_LOCATION,
} from '../../Web/src/lib/location.ts';

test('the places are the Mac’s, in its order', () => {
  const mac = readFileSync(
    new URL('../../../TetherInspector/Sources/TetherInspector/Settings/DeviceSettingsModel.swift', import.meta.url),
    'utf8',
  );
  const places = [...mac.matchAll(/LocationPreset\(name: "([^"]+)", location: GeoLocation\(latitude: ([-\d.]+), longitude: ([-\d.]+)\)\)/g)]
    .map(([, name, latitude, longitude]) => ({ name, latitude: Number(latitude), longitude: Number(longitude) }));
  assert.deepEqual(LOCATION_PRESETS, places);
});

test('the pop-up shows what the device is given', () => {
  const london = { latitude: 51.5072, longitude: -0.1276 };
  assert.equal(locationChoice(null, null), NO_LOCATION);
  assert.equal(locationChoice(london, null), 'London');
  assert.equal(locationChoice({ latitude: 1, longitude: 2 }, null), CUSTOM_LOCATION);
  assert.equal(locationChoice(london, 'walk.gpx'), ROUTE_LOCATION);
  assert.equal(locationSummary(null, null), 'None');
  assert.equal(locationSummary(london, null), 'London');
  assert.equal(locationSummary({ latitude: 1, longitude: 2 }, null), 'Custom');
  assert.equal(locationSummary(london, 'walk.gpx'), 'walk.gpx');
});

test('the pop-up’s sections hold only what the device can do', () => {
  const all = locationGroups(NO_LOCATION, null, { set: true, clear: true, play: true });
  assert.deepEqual(all.map((group) => group.options.map((option) => option.label)), [
    ['None'],
    LOCATION_PRESETS.map((preset) => preset.name),
    ['Custom Location…', 'GPX Route…'],
  ]);
  const custom = locationGroups(CUSTOM_LOCATION, null, { set: true, clear: false, play: false });
  assert.equal(custom.length, 2);
  assert.equal(custom[1].options[0].label, 'Custom');
  assert.deepEqual(locationGroups(NO_LOCATION, null, { set: false, clear: false, play: false }), []);
});
