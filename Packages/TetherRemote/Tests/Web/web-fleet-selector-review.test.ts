import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reviewSelector } from '../../Web/src/fleet/selectorReview.ts';
import type { SelectorSuggestion } from '../../Web/src/fleet/dashboard.ts';

type Patch = NonNullable<SelectorSuggestion['patch']>;
const bytes = (text: string) => new TextEncoder().encode(text).buffer;
const patch = (path = '/steps/0/tap', value: Patch[0]['value'] = { id: 'save' }): Patch => [{ op: 'replace', path, value }];

test('local selector review preserves all surrounding bytes, comments, App options and checks', () => {
  const original = 'label: Confirm\r\n        within: 3';
  const source = '\ufeffversion: 1\r\nname: 店舗\r\nsteps:\r\n  - launchApp: dev.shop\r\n  - long_press:\r\n      target:\r\n        ' +
    original + '\r\n      duration_ms: 750\r\n    expect: {gone: Confirm}\r\n  - back # keep\r\n';
  const value = { id: '保存🙂', within: 3 };
  const review = reviewSelector(bytes(source), patch('/steps/1/long_press/target', value), ['launch', 'long_press']);
  assert.deepEqual(review, { before: original, after: JSON.stringify(value), line: 7, copy: source.replace(original, JSON.stringify(value)) });
});

for (const [action, content, path] of [
  ['tap', 'Old', 'tap'],
  ['double_tap', '{label: Old, exact: false}', 'double_tap'],
  ['long_press', '{target: "Old", duration_ms: 900}', 'long_press/target'],
  ['pinch', '{target: {id: old}, scale: 2}', 'pinch/target'],
]) {
  test(`replaces one ${action} selector and preserves other matching strings`, () => {
    const source = `steps: [clearState, {${action}: ${content}}, {tap: Old}] # Old`;
    const value = { label: 'Submit "order" #2', role: 'button', exact: true };
    const review = reviewSelector(bytes(source), patch('/steps/1/' + path, value), ['clear_state', action]);
    assert.ok('copy' in review);
    assert.ok(review.before.includes('Old') || review.before.includes('old'));
    assert.equal(review.copy, source.replace(review.before, JSON.stringify(value)));
  });
}

test('refuses another flow, even if the action at the same position matches', () => {
  const source = bytes('steps: [back, {tap: Old}]');
  for (const [path, steps] of [
    ['/steps/1/tap', ['launch', 'tap']],
    ['/steps/1/tap', ['back', 'pinch']],
    ['/steps/1/tap/target', ['back', 'tap']],
    ['/steps/01/tap', ['back', 'tap']],
    ['/steps/0/tap', ['back', 'tap']],
    ['/steps/1/tap', []],
  ] as const) {
    assert.ok('error' in reviewSelector(source, patch(path), steps));
  }
});

test('a stale or ambiguous flow cannot produce a download or leak source into diagnostics', () => {
  for (const source of [
    'steps: [{tap: [1, 2]}]', 'steps: [{tap: null}]', 'steps: [{tap: {target: Old}}]', 'steps: [{tap: {x: 2}}]',
    'steps: [{tap: {id: save}}]', 'steps: [{tap: {id: save, within: 3}}]', 'steps: [{tap: {within: 2}}]',
    'steps: [{tap: &item Old}, {tap: *item}]', 'steps: [{tap: !!str Old}]', 'steps: [{tap: Old, tap: Old}]',
    'steps: [{tap: Old, back: true}]', 'steps: [{tap: Old}]\nsteps: [{tap: Another}]',
    'steps: [{tap: Old}]\n---\nsteps: [{tap: Other}]', 'version: 2\nsteps: [{tap: Old}]',
    'steps: [{tap: Old}]\nother: 1', 'steps: [{tap: Old}', 'steps: [{tap: Old}, ' + 'back,'.repeat(10000) + ']',
  ]) {
    const review = reviewSelector(bytes('name: sensitive-fixture\n' + source), patch(), ['tap']);
    assert.deepEqual(Object.keys(review), ['error'], source.slice(0, 60));
    assert.doesNotMatch(JSON.stringify(review), /sensitive-fixture/);
  }
});

test('rejects unsupported edits, extra operations, interpolation and invalid deadlines', () => {
  const original = bytes('steps: [{tap: Old}]');
  for (const edit of [
    undefined, [], [...patch(), ...patch()], [{ ...patch()[0], op: 'add' }],
    ...[{ id: 'x', index: 1 }, { label: 'Save' }, { role: 'button' }, { id: 'x', label: 'Save' }, { id: '   ' },
      { id: '${variable}' }, { id: 'a\u2028b' }, { id: '🙂'.repeat(33) }, { id: 'x', within: 0 },
      { id: 'x', within: 601 }, { id: 'x', within: 1 }, { id: 'x', within: NaN }].map(value => patch(undefined, value)),
  ]) assert.ok('error' in reviewSelector(original, edit as Patch, ['tap']));
});

test('enforces UTF-8 and copy size limits independently', () => {
  const source = 'steps: [{tap: Old}] #';
  const limit = 1048576;
  for (const input of [new Uint8Array([0xff]).buffer, bytes(source.padEnd(limit)), bytes(source.padEnd(limit + 1))]) {
    assert.ok('error' in reviewSelector(input, patch(), ['tap']));
  }
});
