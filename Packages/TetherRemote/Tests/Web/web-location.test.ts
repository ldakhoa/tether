import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  coordinatesMessage,
  CUSTOM_LOCATION,
  formatDecimal,
  LOCATION_PRESETS,
  locationChoice,
  locationGroups,
  locationSummary,
  NO_LOCATION,
  parseDecimal,
  ROUTE_LOCATION,
  routeSpeed,
  routeSpeedChoice,
  routeSpeedSegments,
  CUSTOM_ROUTE_SPEED,
  DEFAULT_ROUTE_SPEED,
  ROUTE_SPEED_PRESETS,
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

test('typed numbers read as the Mac reads them, whatever the browser’s language', () => {
  assert.equal(parseDecimal('10.8'), 10.8);
  assert.equal(parseDecimal(' 10,8 '), 10.8);
  assert.equal(parseDecimal('−33,8568'), -33.8568);
  assert.equal(parseDecimal('-122.4194'), -122.4194);
  assert.equal(parseDecimal('.5'), 0.5);
  // A comma beside a full stop, or two commas, is grouping and not a decimal point.
  assert.equal(parseDecimal('1,000.5'), null);
  assert.equal(parseDecimal('1,2,3'), null);
  assert.equal(parseDecimal(''), null);
  assert.equal(parseDecimal('fast'), null);
  assert.equal(parseDecimal('12km'), null);
});

test('numbers are written with a full stop and at most six decimals', () => {
  assert.equal(formatDecimal(10.8), '10.8');
  assert.equal(formatDecimal(-33.8568), '-33.8568');
  assert.equal(formatDecimal(1 / 3), '0.333333');
  assert.equal(formatDecimal(1000), '1000');
});

test('a route speed is above 0 and at most 1,000 km/h, as on the Mac', () => {
  assert.equal(routeSpeed('10,8'), 10.8);
  assert.equal(routeSpeed('1000'), 1000);
  assert.equal(routeSpeed('0'), null);
  assert.equal(routeSpeed('-5'), null);
  assert.equal(routeSpeed('1000.1'), null);
  assert.equal(routeSpeed(''), null);
});

test('coordinates are checked with the Mac’s messages', () => {
  assert.equal(coordinatesMessage('48,8584', '2,2945'), null);
  assert.equal(coordinatesMessage('', '2'), 'Enter a latitude.');
  assert.equal(coordinatesMessage('north', '2'), 'The latitude must be a number.');
  assert.equal(coordinatesMessage('91', '2'), 'The latitude must be between −90 and 90.');
  assert.equal(coordinatesMessage('45', '-181'), 'The longitude must be between −180 and 180.');
});

test('the route editor offers the Mac’s speeds, and Custom for any other', () => {
  const mac = readFileSync(
    new URL('../../../TetherInspector/Sources/TetherInspector/Settings/DeviceSettingsModel.swift', import.meta.url),
    'utf8',
  );
  const speeds = [...mac.matchAll(/RouteSpeed\(name: "([^"]+)", kilometresPerHour: ([\d.]+)\)/g)]
    .map(([, name, speed]) => ({ name, kilometresPerHour: Number(speed) }));
  assert.deepEqual(ROUTE_SPEED_PRESETS, speeds);
  assert.equal(DEFAULT_ROUTE_SPEED, mac.match(/public var speedText = "([^"]+)"/)?.[1]);
  assert.equal(routeSpeedChoice('5'), 'Walking');
  assert.equal(routeSpeedChoice('50'), 'Driving');
  assert.equal(routeSpeedChoice('12'), CUSTOM_ROUTE_SPEED);
  assert.equal(routeSpeedChoice('nonsense'), CUSTOM_ROUTE_SPEED);
  assert.deepEqual(routeSpeedSegments('18').map((segment) => segment.label), ['Walking', 'Cycling', 'Driving']);
  assert.deepEqual(routeSpeedSegments('12').map((segment) => segment.label), ['Walking', 'Cycling', 'Driving', 'Custom']);
});
