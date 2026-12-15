import assert from 'node:assert/strict';
import { test } from 'node:test';
import { deviceRange } from '../Web/src/deviceRange.ts';

test('shift selection includes both ends in current display order', () => {
  const rows = ['x', 'b', 'a', 'c', 'z'];
  assert.deepEqual(deviceRange(rows, 'b', 'c'), ['b', 'a', 'c']);
  assert.deepEqual(deviceRange(rows, 'c', 'b'), ['b', 'a', 'c']);
  assert.deepEqual(deviceRange(rows, 'a', 'a'), ['a']);
});

test('a hidden or disconnected anchor cannot select unrelated devices', () => {
  assert.deepEqual(deviceRange(['a', 'b', 'd'], 'c', 'd'), ['d']);
  assert.deepEqual(deviceRange(['b', 'd'], 'b', 'd'), ['b', 'd']);
  assert.deepEqual(deviceRange([], 'b', 'd'), ['d']);
});
