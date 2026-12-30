import assert from 'node:assert/strict';
import test from 'node:test';
import { activity, directory, matching, timeline, visibleFeeds } from '../Web/src/grid.ts';

const first = { id: '00000000-0000-4000-8000-000000000001', host: 'Build Mac', device: 'Phone', platform: 'iOS', elapsed: 12 };
const swipe = { action: 'swipe', step: 2, flow: 1, status: 'running', point: [0.1, 0.9], end: [0.1, 0.2] };

test('Live Grid only accepts opaque handles and fresh, bounded directory records', () => {
  const [one, two] = directory({items: [first, { ...first, id: first.id.replace(/1$/, '2'), device: 'Fold',
    host: 'CI', platform: 'Android', latest: { ...swipe, status: 'failed' }, age: 2 }]});
  assert.ok(matching(one, 'build phone', '', ''));
  assert.ok(matching(two, 'ci', 'Android', 'failed'));
  assert.ok(!matching(one, '', 'Android', ''));
  assert.ok(!matching(one, '', '', 'failed'));
  assert.ok(!matching(two, '', '', 'running'));
  for (const bad of [{ ...first, id: '../abc' }, { ...first, elapsed: -1 }, { ...first, host: null }]) {
    assert.throws(() => directory({items: [bad]}));
  }
  assert.throws(() => directory({ items: [first, first] }));
  assert.throws(() => directory({ items: Array(33).fill(first) }));
});

test('Grid admission is bounded to visible tiles with priority for the inspected tile', () => {
  const ids = ['a', 'b', 'c', 'd', 'e', 'f'];
  assert.deepEqual(visibleFeeds(ids, new Set(ids.slice(1)), null), ['b', 'c', 'd', 'e']);
  assert.deepEqual(visibleFeeds(ids, new Set(ids), 'f'), ['f']);
  assert.deepEqual(visibleFeeds(ids, new Set(), null), []);
  assert.deepEqual(visibleFeeds(ids, new Set(['a']), 'stale'), []);
});

test('Grid redacts extra fields and never mistakes a quiet screen for a failure', () => {
  assert.equal(activity({ ...swipe, point: [0, 1.1] }), null);
  assert.equal(activity({ ...swipe, action: 'private' }), null);
  assert.equal(activity({ verification: { name: 'private' } }), null);
  const step = activity({ ...swipe, text: 'private', verification: { name: 'private' } })!;
  assert.ok(!JSON.stringify(step).includes('private'));
  assert.deepEqual(step.end, swipe.end);
  const items = new Map();
  timeline(items, step);
  const updated = timeline(items, activity({ ...swipe, status: 'failed' })!);
  assert.equal(updated.groups[0].rows.length, 1);
  assert.equal(updated.targets?.length, 1);
  for (let i = 3; i < 108; i++) timeline(items, { ...step, step: i });
  assert.equal(items.size, 100);
  assert.equal(timeline(items, step).targets?.length, 0);
});

test('Live Grid names switch steps without exposing selectors', () => {
  for (const [action, label] of [['turn_on', 'Turn on'], ['turn_off', 'Turn off']]) {
    const event = { action, flow: 1, step: 1, status: 'passed', id: 'private' };
    const step = activity(event);
    assert.equal(step?.label, label);
    assert.ok(!JSON.stringify(step).includes('private'));
    assert.equal(activity({ ...event, characters: 1 }), null);
    assert.deepEqual(activity({ ...event, point: [0, 1] })?.point, [0, 1]);
    assert.equal(activity({ ...event, point: [0, -1] }), null);
    assert.equal(activity({ ...event, point: [0, 1], end: [1, 0] }), null);
  }
  assert.equal(activity({ action: 'turnOn', flow: 1, step: 1, status: 'passed' }), null);
});

test('Live Grid names device commands and network changes without their arguments', () => {
  for (const [action, label] of [['run_in_guest', 'Run device command'], ['network', 'Change network']]) {
    const step = activity({ action, flow: 1, step: 1, status: 'passed', arguments: ['private'] });
    assert.equal(step?.label, label);
    assert.ok(!JSON.stringify(step).includes('private'));
  }
});
