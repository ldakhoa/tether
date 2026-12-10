import assert from 'node:assert/strict';
import test from 'node:test';
import {
  batteryChoiceLabel,
  cellularStateLabel,
  customLatency,
  customSpeed,
  latencyLabel,
  SIGNAL_LEVELS,
  SIGNAL_RECHECK_MS,
  signalLevelLabel,
  speedLabel,
  speedPresetOrder,
} from '../../Web/src/lib/emulatorLink.ts';

test('battery choices read as the Mac inspector names them', () => {
  assert.equal(batteryChoiceLabel('charger', 'none'), 'Not Plugged In');
  assert.equal(batteryChoiceLabel('charger', 'ac'), 'AC Charger');
  assert.equal(batteryChoiceLabel('battery_status', 'not-charging'), 'Not Charging');
  assert.equal(batteryChoiceLabel('battery_health', 'overvoltage'), 'Over Voltage');
  assert.equal(batteryChoiceLabel('battery_health', 'something-new'), 'something-new');
});

test('the cellular states and signal levels read as the Mac inspector names them', () => {
  assert.deepEqual(
    ['home', 'roaming', 'searching', 'denied', 'off'].map(cellularStateLabel),
    ['Home', 'Roaming', 'Searching', 'Denied', 'Off'],
  );
  assert.equal(cellularStateLabel('something-new'), 'something-new');
  assert.deepEqual(SIGNAL_LEVELS, [0, 1, 2, 3, 4]);
  assert.equal(signalLevelLabel(0), '0 (None)');
  assert.equal(signalLevelLabel(4), '4 (Great)');
  assert.equal(signalLevelLabel(7), '7');
  // The page reads the settings again only after the device has had time to show the change.
  assert.ok(SIGNAL_RECHECK_MS > 15_000);
});

test('the network link reads as its preset or its custom values', () => {
  assert.equal(speedLabel({ preset: 'full', upload_kbps: 0, download_kbps: 0 }), 'No Limit');
  assert.equal(speedLabel({ preset: 'edge', upload_kbps: 473.6, download_kbps: 473.6 }), 'EDGE');
  assert.equal(speedLabel({ preset: null, upload_kbps: 1000, download_kbps: 0 }), '1000 ↑ ∞ ↓ kbps');
  assert.equal(speedLabel({ preset: null, upload_kbps: 12.5, download_kbps: 500 }), '12.5 ↑ 500 ↓ kbps');
  assert.equal(latencyLabel({ preset: 'none', minimum_ms: 0, maximum_ms: 0 }), 'None');
  assert.equal(latencyLabel({ preset: null, minimum_ms: 250, maximum_ms: 250 }), '250 ms');
  assert.equal(latencyLabel({ preset: null, minimum_ms: 100, maximum_ms: 300 }), '100–300 ms');
  assert.deepEqual(speedPresetOrder(['gsm', 'edge', 'lte', 'full']), ['full', 'lte', 'edge', 'gsm']);
});

test('custom speeds are checked against what the emulator accepts before they are sent', () => {
  assert.deepEqual(customSpeed('1000', '500'), { value: '1000:500' });
  assert.deepEqual(customSpeed(' 0 ', '14.4'), { value: '0:14.4' });
  assert.deepEqual(customSpeed('10000000', '1'), { value: '10000000:1' });
  for (const [up, down] of [['', '500'], ['0.5', '500'], ['-1', '500'], ['10000001', '1'], ['fast', '1']]) {
    assert.ok('error' in customSpeed(up, down), `${up}:${down} should be refused`);
  }
});

test('custom delays are whole milliseconds with the minimum first', () => {
  assert.deepEqual(customLatency('100', '300'), { value: '100:300' });
  assert.deepEqual(customLatency('0', '0'), { value: '0:0' });
  assert.deepEqual(customLatency('300', '100'), { error: 'The minimum delay must not be longer than the maximum.' });
  for (const [min, max] of [['1.5', '3'], ['', '3'], ['0', '10001'], ['-5', '0']]) {
    assert.ok('error' in customLatency(min, max), `${min}:${max} should be refused`);
  }
});
