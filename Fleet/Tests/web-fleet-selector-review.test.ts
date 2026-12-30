import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { reviewExpectation, reviewSelector } from '../Web/src/selectorReview.ts';
import type { SelectorSuggestion } from '../Web/src/dashboard.ts';

type Patch = NonNullable<SelectorSuggestion['patch']>;
const bytes = (text: string) => new TextEncoder().encode(text).buffer;
const patch = (path = '/steps/0/tap', value: Patch[0]['value'] = { id: 'save' }): Patch => [{ op: 'replace', path, value }];

test('local selector review preserves all surrounding bytes, comments, App options and checks', async () => {
  const original = 'label: Confirm\r\n        within: 3';
  const source = '\ufeffversion: 1\r\nname: 店舗\r\nsteps:\r\n  - launchApp: dev.shop\r\n  - long_press:\r\n      target:\r\n        ' +
    original + '\r\n      duration_ms: 750\r\n    expect: {gone: Confirm}\r\n  - back # keep\r\n';
  const value = { id: '保存🙂', within: 3 };
  const review = await reviewSelector(bytes(source), patch('/steps/1/long_press/target', value), ['launch', 'long_press']);
  assert.deepEqual(review, { before: original, after: JSON.stringify(value), line: 7, copy: source.replace(original, JSON.stringify(value)) });
});

for (const [action, content, path] of [
  ['tap', 'Old', 'tap'],
  ['double_tap', '{label: Old, exact: false}', 'double_tap'],
  ['long_press', '{target: "Old", duration_ms: 900}', 'long_press/target'],
  ['pinch', '{target: {id: old}, scale: 2}', 'pinch/target'],
]) {
  test(`replaces one ${action} selector and preserves other matching strings`, async () => {
    const source = `steps: [clearState, {${action}: ${content}}, {tap: Old}] # Old`;
    const value = { label: 'Submit "order" #2', role: 'button', exact: true };
    const review = await reviewSelector(bytes(source), patch('/steps/1/' + path, value), ['clear_state', action]);
    assert.ok('copy' in review);
    assert.ok(review.before.includes('Old') || review.before.includes('old'));
    assert.equal(review.copy, source.replace(review.before, JSON.stringify(value)));
  });
}

test('refuses another flow, even if the action at the same position matches', async () => {
  const source = bytes('steps: [back, {tap: Old}]');
  for (const [path, steps] of [
    ['/steps/1/tap', ['launch', 'tap']],
    ['/steps/1/tap', ['back', 'pinch']],
    ['/steps/1/tap/target', ['back', 'tap']],
    ['/steps/01/tap', ['back', 'tap']],
    ['/steps/0/tap', ['back', 'tap']],
    ['/steps/1/tap', []],
  ] as const) {
    assert.ok('error' in await reviewSelector(source, patch(path), steps));
  }
});

test('a stale or ambiguous flow cannot produce a download or leak source into diagnostics', async () => {
  for (const source of [
    'steps: [{tap: [1, 2]}]', 'steps: [{tap: null}]', 'steps: [{tap: {target: Old}}]', 'steps: [{tap: {x: 2}}]',
    'steps: [{tap: {id: save}}]', 'steps: [{tap: {id: save, within: 3}}]', 'steps: [{tap: {within: 2}}]',
    'steps: [{tap: &item Old}, {tap: *item}]', 'steps: [{tap: !!str Old}]', 'steps: [{tap: Old, tap: Old}]',
    'steps: [{tap: Old, back: true}]', 'steps: [{tap: Old}]\nsteps: [{tap: Another}]',
    'steps: [{tap: Old}]\n---\nsteps: [{tap: Other}]', 'version: 2\nsteps: [{tap: Old}]',
    'steps: [{tap: Old}]\nother: 1', 'steps: [{tap: Old}', 'steps: [{tap: Old}, ' + 'back,'.repeat(10000) + ']',
  ]) {
    const review = await reviewSelector(bytes('name: sensitive-fixture\n' + source), patch(), ['tap']);
    assert.deepEqual(Object.keys(review), ['error'], source.slice(0, 60));
    assert.doesNotMatch(JSON.stringify(review), /sensitive-fixture/);
  }
});

test('rejects unsupported edits, extra operations, interpolation and invalid deadlines', async () => {
  const original = bytes('steps: [{tap: Old}]');
  for (const edit of [
    undefined, [], [...patch(), ...patch()], [{ ...patch()[0], op: 'add' }],
    ...[{ id: 'x', index: 1 }, { label: 'Save' }, { role: 'button' }, { id: 'x', label: 'Save' }, { id: '   ' },
      { id: '${variable}' }, { id: 'a\u2028b' }, { id: '🙂'.repeat(33) }, { id: 'x', within: 0 },
      { id: 'x', within: 601 }, { id: 'x', within: 1 }, { id: 'x', within: NaN }].map(value => patch(undefined, value)),
  ]) assert.ok('error' in await reviewSelector(original, edit as Patch, ['tap']));
});

test('enforces UTF-8 and copy size limits independently', async () => {
  const source = 'steps: [{tap: Old}] #';
  const limit = 1048576;
  for (const input of [new Uint8Array([0xff]).buffer, bytes(source.padEnd(limit)), bytes(source.padEnd(limit + 1))]) {
    assert.ok('error' in await reviewSelector(input, patch(), ['tap']));
  }
});

test('a versioned selector patch checks the original bytes before replacing one target', async () => {
  const source = '\ufeffsteps:\r\n  - back\r\n  - tap: Old\r\n    expect: {appear: [{id: done}], gone: [{id: old}]}\r\n';
  const sourceSha256 = createHash('sha256').update(source).digest('hex');
  const edit = { ...patch('/steps/1/tap')[0], sourceSha256 };
  const compare = (text: string) => reviewSelector(bytes(text), [edit], ['back', 'tap']);
  const checked = await compare(source);
  assert.ok('copy' in checked);
  assert.equal(checked.copy, source.replace('Old', '{"id":"save"}'));
  for (const changed of [
    source.slice(1), source.replaceAll('\r\n', '\n'), source.replace('Old', 'Other'),
    source.replace(', gone: [{id: old}]', ''), source + '  - back\n',
  ]) {
    const stale = await compare(changed);
    assert.deepEqual(Object.keys(stale), ['error']);
    assert.doesNotMatch(JSON.stringify(stale), /Old|Other|done/);
  }
});

test('malformed revisions and unavailable verification never offer a copy', async t => {
  const source = 'steps: [{tap: Old}]';
  const sourceSha256 = createHash('sha256').update(source).digest('hex');
  for (const value of [null, false, undefined, '', sourceSha256.toUpperCase(), 'x'.repeat(64)]) {
    const edit = { ...patch()[0], sourceSha256: value };
    assert.ok('error' in await reviewSelector(bytes(source), [edit] as Patch, ['tap']));
  }
  const forged = { ...patch()[0], expect: {} };
  assert.ok('error' in await reviewSelector(bytes(source), [forged], ['tap']));
  t.mock.method(crypto.subtle, 'digest', async () => { throw new Error('unavailable'); });
  const checked = await reviewSelector(bytes(source), [{ ...patch()[0], sourceSha256 }], ['tap']);
  assert.ok('error' in checked);
  assert.match(checked.error, /CLI/);
});

const numeric = { group: 'appear', entry: 2, before: false, numeric: true } as const;
const checks = 'appear: [{id: done}, {text: "Page １２", role: text, selected: true}], gone: [{id: old}]';

test('local check edits keep the surrounding flow, touch options and other conditions intact', () => {
  const source = '\ufeffsteps:\r\n  - back\r\n  - tap: Save # keep\r\n    expect: {' + checks + '}\r\n  - back\r\n';
  for (const operation of ['remove', 'ignore-numbers'] as const) {
    const review = reviewExpectation(bytes(source), numeric, operation, ['back', 'tap']);
    assert.ok('copy' in review);
    assert.equal(review.line, 4);
    assert.equal(review.before, '{' + checks + '}');
    assert.equal(review.copy, source.replace(review.before, review.after));
    assert.deepEqual(JSON.parse(review.after), {
      appear: [{ id: 'done' }, ...(operation === 'remove' ? [] : [{ text: 'Page １２', role: 'text', selected: true, ignore_numbers: true }])],
      gone: [{ id: 'old' }],
    });
  }
});

test('removing the last check removes expect and leaves the rest of the touch', () => {
  for (const action of ['double_tap', 'long_press', 'pinch']) {
    const source = 'steps: [{' + action + ': {target: Save}, expect: {gone: [{id: old}]}}]';
    const review = reviewExpectation(bytes(source), { group: 'gone', entry: 1, numeric: false, before: true }, 'remove', [action]);
    assert.ok('copy' in review);
    assert.equal(review.copy, 'steps: [{"' + action + '":{"target":"Save"}}]');
  }
});

test('local edits refuse stale metadata, unsupported YAML, contradictory and duplicate checks', () => {
  const edit = (expect: string, check = { ...numeric, entry: 1 }, actions = ['tap']) =>
    reviewExpectation(bytes('steps: [{tap: Save, expect: {' + expect + '}}]'), check, 'ignore-numbers', actions);
  for (const invalid of [
    'appear: [{text: Page1}, {text: Page2, ignore_numbers: true}]',
    'appear: [{text: Page1, ignore_numbers: true}]',
    'appear: [{text: Page1, checked: "true"}]',
    'appear: [{text: Page1, id: new}]',
    'appear: [{text: Page1, text: Page2}]',
    'appear: [{text: Page1, role: text}], gone: [{text: Page2, role: AXStaticText, ignore_numbers: true}]',
    'appear: [{text: Page1, selected: null}]',
    'appear: [{text: "${COUNT}1"}]',
    'appear: [&item {text: Page1}]',
    'visible: Page1', 'gone: []', 'appear: [{text: Ready}]',
  ]) assert.ok('error' in edit(invalid), invalid);
  assert.ok('error' in edit(checks, numeric, ['back', 'tap']));
  assert.ok('error' in edit(checks, numeric, ['swipe']));
  for (const entry of [0, -1, 2.5, 3, 65]) assert.ok('error' in edit(checks, { ...numeric, entry }));
  assert.ok('error' in reviewExpectation(bytes('steps: [{tap: Save, expect: {' + checks + '}}]'),
    { ...numeric, numeric: false }, 'remove', ['tap']));
});

test('a final check never rewrites unsafe numeric options or returns unrelated fields on rejection', () => {
  const check = { group: 'appear', entry: 1, before: true, numeric: false } as const;
  for (const value of ['.inf', '.nan', '9007199254740993']) {
    const flow = 'steps: [{pinch: {target: privateLabel, scale: ' + value + '}, expect: {appear: [{id: end}]}}]';
    const result = reviewExpectation(bytes(flow), check, 'remove', ['pinch']);
    assert.ok('error' in result);
    assert.doesNotMatch(result.error, /privateLabel/);
  }
});
