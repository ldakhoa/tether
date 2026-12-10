import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import {
  CROWN_KEY_TURN_MS,
  CROWN_ROW_HEIGHT,
  CROWN_TURN_MS,
  CROWN_UNITS_PER_ROW,
  CrownTurner,
  crownTurnForKey,
  crownTurnForWheel,
  hasDigitalCrown,
  rotateCrownArguments,
} from '../../Web/src/lib/crown.ts';
import type { CrownTurn } from '../../Web/src/lib/crown.ts';

test('the crown turns as much as on the Mac', () => {
  const mac = readFileSync(new URL('../../../../App/Sources/Input/CrownScroll.swift', import.meta.url), 'utf8');
  const number = (name: string) => Number(mac.match(new RegExp(`static let ${name} = ([\\d.]+)`))?.[1]);
  const millis = (name: string) => Number(mac.match(new RegExp(`static let ${name} = Duration\\.milliseconds\\((\\d+)\\)`))?.[1]);
  assert.equal(CROWN_UNITS_PER_ROW, number('unitsPerRow'));
  assert.equal(CROWN_ROW_HEIGHT, number('rowHeight'));
  assert.equal(CROWN_TURN_MS, millis('turnDuration'));
  assert.equal(CROWN_KEY_TURN_MS, millis('keyTurnDuration'));
});

test('a wheel line turns one row; pixels turn in proportion to the screen', () => {
  assert.deepEqual(crownTurnForWheel(3, 1, 2), { amount: 99, durationMs: CROWN_TURN_MS });
  // Scrolling up, toward the start of a list, turns the other way.
  assert.equal(crownTurnForWheel(-1, 1, 2)?.amount, -33);
  // 127 page pixels at 2 pixels a point are one 63.5-point row.
  assert.equal(crownTurnForWheel(127, 0, 2)?.amount, 33);
  assert.equal(crownTurnForWheel(0, 0, 2), null);
  assert.equal(crownTurnForWheel(10, 0, 0), null);
  assert.equal(crownTurnForWheel(Number.NaN, 0, 1), null);
});

test('⌘↑ and ⌘↓ turn one row, a little slower', () => {
  assert.deepEqual(crownTurnForKey(true), { amount: 33, durationMs: 150 });
  assert.deepEqual(crownTurnForKey(false), { amount: -33, durationMs: 150 });
  assert.deepEqual(rotateCrownArguments({ amount: 33, durationMs: 150 }), { amount: 33, duration_ms: 150 });
});

test('only an Apple Watch with rotate_crown offered has a crown', () => {
  assert.equal(hasDigitalCrown({ platform: 'watchOs' }, ['rotate_crown']), true);
  assert.equal(hasDigitalCrown({ platform: 'watchOs' }, ['describe_ui']), false);
  assert.equal(hasDigitalCrown({ platform: 'ios' }, ['rotate_crown']), false);
  assert.equal(hasDigitalCrown(undefined, ['rotate_crown']), false);
});

test('turns made while one is under way go out together, one call at a time', async () => {
  const calls: Array<[string, CrownTurn]> = [];
  let finish: () => void = () => {};
  const turner = new CrownTurner((deviceId, turn) => {
    calls.push([deviceId, turn]);
    return new Promise<void>((resolve) => { finish = resolve; });
  });
  turner.turn('watch', { amount: 33, durationMs: 64 });
  turner.turn('watch', { amount: 10, durationMs: 64 });
  turner.turn('watch', { amount: 23, durationMs: 150 });
  assert.equal(calls.length, 1);
  finish();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(calls[1], ['watch', { amount: 33, durationMs: 150 }]);
  // Turns that cancel out send nothing.
  turner.turn('watch', { amount: 20, durationMs: 64 });
  turner.turn('watch', { amount: -20, durationMs: 64 });
  finish();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(calls.length, 2);
});

test('a failed turn is reported once and the next turn goes out', async () => {
  const errors: unknown[] = [];
  let calls = 0;
  const turner = new CrownTurner(async () => {
    calls += 1;
    if (calls === 1) throw new Error('No Digital Crown.');
  }, (error) => errors.push(error));
  turner.turn('watch', { amount: 33, durationMs: 64 });
  await new Promise((resolve) => setTimeout(resolve, 0));
  turner.turn('watch', { amount: 33, durationMs: 64 });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(errors.length, 1);
  assert.equal(calls, 2);
});
