import assert from 'node:assert/strict';
import { test } from 'node:test';
import { directory, matching } from '../Web/src/grid.ts';
import { deviceWatchPath, historyPath, sessionEnd, watchState } from '../Web/src/sessionHistory.ts';

const id = '00000000-0000-4000-8000-000000000001';

test('grid shows only reported holder and duration values and supports finding a member', () => {
  const feed = { id, host: 'Studio', device: 'Phone', platform: 'iOS', elapsed: 10 };
  const [held] = directory({ items: [{ ...feed, owner: 'Alex', ends_in_seconds: 0 }] });
  assert.equal(held.remaining, 0);
  assert.ok(matching(held, 'alex phone', '', ''));
  const [unknown] = directory({ items: [{ ...feed, owner: {}, ends_in_seconds: -1 }] });
  assert.equal(unknown.owner, undefined);
  assert.equal(unknown.remaining, undefined);
});

test('a device watch clears its feed when sharing stops and accepts only grid ids', () => {
  assert.equal(deviceWatchPath('CI #1', 'model/1'), '/api/watch/device/CI%20%231/model%2F1');
  assert.throws(() => deviceWatchPath('..', 'one'));
  assert.equal(watchState(JSON.stringify({ state: 'live', grid: id })).id, id);
  for (const state of ['waiting', 'ended']) assert.equal(watchState(JSON.stringify({ state, grid: id })).id, '');
  assert.throws(() => watchState(JSON.stringify({ state: 'live', grid: 'other' })));
  assert.throws(() => watchState('{}'));
});

test('session history carries opaque cursors without changing the query and handles new reasons', () => {
  assert.equal(historyPath('ended', 'last&state=live'), '/api/account/sessions?state=ended&limit=50&cursor=last%26state%3Dlive');
  assert.equal(historyPath('live', ''), '/api/account/sessions?state=live&limit=50');
  assert.equal(sessionEnd('mac-lost'), 'Lost contact with the Mac');
  assert.equal(sessionEnd('future'), 'future');
});
