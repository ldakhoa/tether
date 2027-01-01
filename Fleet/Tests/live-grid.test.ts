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

test('Live Grid keeps failures across flow attempts and coalesces repeated and direct updates', () => {
  const items = new Map();
  let received = 0;
  const show = (step: number, status: string, direct = false) => {
    const view = timeline(items, activity({ flow: 1, action: step === 1 ? 'turn_on' : 'visible', step, status, direct })!, received);
    received = view.received;
    return view;
  };
  show(1, 'running');
  show(1, 'passed');
  show(2, 'failed');
  show(2, 'failed');
  show(1, 'running');
  show(1, 'running');
  show(1, 'failed');
  show(1, 'running');
  show(1, 'passed');
  const { groups, targets } = show(2, 'passed');
  assert.equal(received, 5);
  assert.deepEqual(groups.map(group => group.title), ['Flow 1', 'Flow 1 · Attempt 2', 'Flow 1 · Attempt 3']);
  assert.deepEqual(groups.map(group => group.rows.map(row => row.status)), [['passed', 'failed'], ['failed'], ['passed', 'passed']]);
  assert.deepEqual(targets, [{ id: groups[0].id, step: 2 }, { id: groups[1].id, step: 1 }]);
  show(1, 'passed', true);
  show(1, 'running', true);
  assert.equal(show(1, 'passed', true).groups.length, 4);
  assert.equal(received, 6);
});

test('Live Grid keeps a failure seen after joining mid-flow when the retry passes', () => {
  const items = new Map();
  let received = 0;
  const send = (step: number, status: string) => {
    const view = timeline(items, activity({ flow: 1, action: 'tap', step, status })!, received);
    received = view.received;
    return view;
  };
  send(2, 'failed');
  send(1, 'running');
  send(1, 'running');
  send(1, 'passed');
  send(2, 'running');
  const { groups, targets } = send(2, 'passed');
  assert.equal(received, 3);
  assert.deepEqual(groups.map(group => group.rows.map(row => row.status)), [['failed'], ['passed', 'passed']]);
  assert.deepEqual(targets, [{ id: groups[0].id, step: 2 }]);
});

test('Live Grid bounds flow attempts even after their first steps leave the timeline', () => {
  const items = new Map();
  const send = (step: number, status: string) => timeline(items, activity({ flow: 2, action: 'tap', step, status })!);
  for (let step = 1; step <= 101; step++) send(step, step === 101 ? 'failed' : 'passed');
  const retry = send(1, 'running');
  assert.equal(retry.groups.length, 2);
  assert.equal(retry.targets?.[0].step, 101);
  for (let step = 1; step < 100; step++) send(step, 'passed');
  const last = send(100, 'passed');
  assert.equal(items.size, 100);
  assert.equal(last.groups.length, 1);
  assert.equal(last.groups[0].title, 'Flow 2 · Attempt 2');
  assert.equal(last.targets?.length, 0);
});
