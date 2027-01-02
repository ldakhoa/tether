import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { reviewExpectation, reviewSelector } from '../Web/src/selectorReview.ts';
import { expectationEdit, selectorReviews, type FailedExpectation, type SelectorSuggestion } from '../Web/src/dashboard.ts';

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

function versioned(source: string, path: string, value: Patch[0]['value']): Patch {
  return [{ ...patch(path, value)[0], sourceSha256: createHash('sha256').update(source).digest('hex') }];
}

test('a reviewed copy keeps the exact touch spelling, position, wait and checked state', async () => {
  for (const [name, path, touch, old, value] of [
    ['tap', 'tapOn', 'tapOn: {text: Old, timeout: 3, at: [0, 1]}', '{text: Old, timeout: 3, at: [0, 1]}',
      { id: 'save', timeout: 3, at: [0, 1] }],
    ['double_tap', 'doubleTapOn/target', 'doubleTapOn: {target: {label: Old, at: [0.2, 1]}}', '{label: Old, at: [0.2, 1]}',
      { id: 'save', at: [0.2, 1] }],
    ['long_press', 'longPressOn/on', 'longPressOn: {on: {text: Old, within: 2}, at: [0, 1], durationMs: 900}',
      '{text: Old, within: 2}', { id: 'save', within: 2 }],
  ] as const) {
    const source = 'steps: [{pressButton: back}, {assertVisible: Save}, {' + touch +
      ', expect: {appear: [{id: saved, checked: true}]}}] # keep\r\n';
    const edit = versioned(source, '/steps/2/' + path, value);
    const args = bytes(source);
    const actions = ['back', 'visible', name];
    const rows = actions.map((name, index) => ({
      name, durationMs: 1, status: index === 2 ? 'failed' as const : 'passed' as const,
      suggestions: [{ yaml: JSON.stringify(value), patch: edit }],
    }));
    const snapshot = JSON.stringify([actions, edit]);
    assert.deepEqual(selectorReviews(rows, 2)[0]?.patch, edit);
    const result = await reviewSelector(args, edit, actions);
    assert.ok('copy' in result, path);
    assert.equal(result.copy, source.replace(old, JSON.stringify(value)));
    assert.deepEqual(args, bytes(source));
    assert.equal(JSON.stringify([actions, edit]), snapshot);
    assert.ok('error' in await reviewSelector(bytes(source.replace('true', 'false')), edit, actions));
  }
});

test('launchApp env names do not change how a selector index is checked', async () => {
  const source = `app_id: com.example.Notes
steps:
  - launchApp: {env: {index: test, duration_ms: '2.5'}}
  - tap: {id: old, index: 0}
    expect: {appear: [{id: saved}, {id: done}]}
`;
  const actions = ['launch', 'tap'];
  const selector = (file: string) =>
    reviewSelector(bytes(file), versioned(file, '/steps/1/tap', { id: 'save' }), actions);
  const check = { group: 'appear', entry: 1, before: false, numeric: false, expected: { id: 'saved' } } as const;
  const edit = (file: string) => reviewExpectation(bytes(file), check, 'remove', actions);
  const replaced = await selector(source);
  const removed = edit(source);
  assert.ok('copy' in replaced && 'copy' in removed);
  assert.equal(replaced.copy, source.replace('{id: old, index: 0}', '{"id":"save"}'));
  assert.equal(removed.copy, source.replace('{appear: [{id: saved}, {id: done}]}', '{"appear":[{"id":"done"}]}'));
  const invalid = source.replace('index: 0', 'index: 0.0');
  assert.ok('error' in await selector(invalid));
  assert.ok('error' in edit(invalid));
});

test('removing the last check keeps leading zeros in the original selector', () => {
  const check = { group: 'appear', entry: 1, before: true, numeric: false } as const;
  for (const [target, expected] of [
    ['007', '007'], ['{id: 007}', { id: '007' }], ['{target: +007}', { target: '+007' }],
    ['{on: {text: -007}}', { on: { text: '-007' } }], ['{id: "007"}', { id: '007' }],
  ] as const) {
    const file = 'steps: [{tap: ' + target + ', expect: {appear: [{text: Page1, ignoreNumbers: true}]}}]';
    const result = reviewExpectation(bytes(file), check, 'remove', ['tap']);
    assert.ok('copy' in result, target);
    assert.equal(result.copy, 'steps: [' + JSON.stringify({ tap: expected }) + ']');
  }
});

test('selector and check reviews keep leading zeros distinct from numbers', async () => {
  const source = 'steps: [{tapOn: {on: {id: 007, index: 0}}, expect: {appear: [{text: 0009}, {id: 005}]}}]';
  const check = { group: 'appear', entry: 1, before: false, numeric: true, expected: { text: '0009' } } as const;
  const select = (file: string) =>
    reviewSelector(bytes(file), versioned(file, '/steps/0/tapOn/on', { id: '008' }), ['tap']);
  const replaced = await select(source);
  assert.ok('copy' in replaced);
  assert.equal(replaced.copy, source.replace('{id: 007, index: 0}', '{"id":"008"}'));
  const relaxed = reviewExpectation(bytes(source), check, 'ignore-numbers', ['tap']);
  assert.ok('copy' in relaxed);
  assert.deepEqual(JSON.parse(relaxed.after), { appear: [{ text: '0009', ignore_numbers: true }, { id: '005' }] });
  assert.ok('error' in reviewExpectation(bytes(source.replace('0009', '009')), check, 'remove', ['tap']));
});

test('removing the last check keeps scalar types in the original gesture', () => {
  const check = { group: 'appear', entry: 1, before: true, numeric: false } as const;
  for (const [prefix, target, expected] of [
    ['%YAML 1.1\n---\n', 'Yes', 'Yes'],
    ['', '{id: "0b1", at: [0b1, +0x0], within: +0o2}', { id: '0b1', at: [1, 0], within: 2 }],
  ] as const) {
    const file = prefix + 'steps: [{tap: ' + target + ', expect: {appear: [{id: done}]}}]';
    const result = reviewExpectation(bytes(file), check, 'remove', ['tap']);
    assert.ok('copy' in result, target);
    assert.equal(result.copy, prefix + 'steps: [' + JSON.stringify({ tap: expected }) + ']');
  }
});

test('padded digits cannot supply integer options in either review', async () => {
  const file = 'version: 1\nsteps: [{long_press: {target: {id: "007", index: 0}, duration_ms: 50}, expect: {appear: [{id: next}]}}]';
  const check = { group: 'appear', entry: 1, before: true, numeric: false } as const;
  const select = (source: string) =>
    reviewSelector(bytes(source), versioned(source, '/steps/0/long_press/target', { id: 'save' }), ['long_press']);
  assert.ok('copy' in await select(file));
  for (const invalid of [file.replace('index: 0', 'index: 00'), file.replace('50', '050'), file.replace('version: 1', 'version: 01')]) {
    assert.ok('error' in await select(invalid));
    assert.ok('error' in reviewExpectation(bytes(invalid), check, 'remove', ['long_press']));
  }
});

test('local review checks integer YAML syntax before changing a selector or removing its last check', async () => {
  const check = { group: 'appear', entry: 1, before: true, numeric: false } as const;
  const launched = `steps:
  - launch: {bundle_id: com.example.Notes, arguments: {version: beta, durationMs: 2.5}, environment: {index: test}}
  - tap: Old
`;
  const afterLaunch = await reviewSelector(bytes(launched),
    versioned(launched, '/steps/1/tap', { id: 'save' }), ['launch', 'tap']);
  assert.ok('copy' in afterLaunch);
  assert.equal(afterLaunch.copy, launched.replace('tap: Old', 'tap: {"id":"save"}'));
  for (const [action, spelling, key, option] of [
    ['long_press', 'long_press', 'target', 'at: [0.25, 1]'],
    ['long_press', 'longPressOn', 'on', 'at: [0.25, 1]'],
    ['pinch', 'pinch', 'target', 'scale: 1.25'],
  ]) {
    const actions = ['turn_on', action];
    const old = '{id: old, index: 0, within: 1.5}';
    const value = { id: 'save', within: 1.5 };
    const review = (source: string) =>
      reviewSelector(bytes(source), versioned(source, '/steps/1/' + spelling + '/' + key, value), actions);
    for (const duration of ['duration_ms', 'durationMs']) {
      const flow = (ms: string) => `version: 1\nvariables: {index: label, durationMs: text}\nsteps:
  - turnOn: {id: sound}
  - ${spelling}: {${key}: ${old}, ${option}, ${duration}: ${ms}}
    expect: {appear: [{id: saved, checked: true}]}
`;
      for (const ms of ['1', '875', '60000']) {
        const source = flow(ms);
        const result = await review(source);
        assert.ok('copy' in result, source);
        assert.equal(result.copy, source.replace(old, JSON.stringify(value)));
      }
      for (const invalid of [flow('875.0'), flow('8.75e+2'), flow('875.00000000000000001'),
        flow('875').replace('index: 0', 'index: 0.0'), flow('875').replace('version: 1', 'version: 1.0')]) {
        assert.deepEqual(Object.keys(await review(invalid)), ['error'], invalid);
        assert.deepEqual(Object.keys(reviewExpectation(bytes(invalid), check, 'remove', actions)), ['error'], invalid);
      }
    }
  }
});

test('a viewport belongs on a point gesture or the flow, never on the selected element step', async () => {
  const start = 'viewport: [320, 640]\nsteps: [{tap: [0, 1], viewport: [320, 640]}, ';
  const source = start + '{tap: {target: Old, at: [0, 1]}}]';
  const review = (file: string, path: string) =>
    reviewSelector(bytes(file), versioned(file, '/steps/1/' + path, { id: 'save' }), ['tap', 'tap']);
  const result = await review(source, 'tap/target');
  assert.ok('copy' in result);
  assert.equal(result.copy, source.replace('Old', '{"id":"save"}'));
  for (const [touch, path] of [['Old', 'tap'], ['{target: Old, at: [0, 1]}', 'tap/target']]) {
    const invalid = start + '{tap: ' + touch + ', viewport: [320, 640]}]';
    assert.deepEqual(Object.keys(await review(invalid, path)), ['error']);
  }
});

test('selector review refuses missing, changed or ambiguous touch options and aliases', async () => {
  for (const [target, path, value] of [
    ['{id: old, at: [0, 1]}', 'tap', { id: 'save' }],
    ['{target: {id: old, at: [0, 1]}}', 'tap/target', { id: 'save' }],
    ['{id: old, at: [0, 1]}', 'tap', { id: 'save', at: [1, 0] }],
    ['{id: old, at: [0, 2]}', 'tap', { id: 'save', at: [0, 2] }],
    ['{id: old, at: [0, 1]}', 'tap', { id: 'old', at: [0, 1] }],
    ['{target: Old, on: Other}', 'tap/target', { id: 'save' }],
    ['{target: Old, at: [0, 2]}', 'tap/target', { id: 'save' }],
    ['{target: {label: Old, at: [0, 1]}, at: [0, 1]}', 'tap/target', { id: 'save', at: [0, 1] }],
    ['{target: Old, duration_ms: 300, durationMs: 300}', 'tap/target', { id: 'save' }],
    ['{id: old, timeout: 3}', 'tap', { id: 'save' }],
    ['{id: old, within: 2}', 'tap', { id: 'save', within: 2.0001 }],
    ['{id: old, timeout: 3, within: 3}', 'tap', { id: 'save', timeout: 3 }],
    ['Old', 'tap', { id: 'save', checked: false }],
    ['Old', 'tapOn', { id: 'save' }],
  ] as const) {
    const source = 'steps: [{tap: ' + target + '}]';
    const result = await reviewSelector(bytes(source), versioned(source, '/steps/0/' + path, value), ['tap']);
    assert.deepEqual(Object.keys(result), ['error'], target);
  }
});

test('revision review rejects a changed file, patch or step selection while hashing', async () => {
  for (const change of ['bytes', 'revision', 'selector', 'actions', 'path', 'extra']) {
    const source = 'steps: [{tap: Old}]';
    const input = bytes(source);
    const edit = versioned(source, '/steps/0/tap', { id: 'save' });
    const actions = ['tap'];
    const review = reviewSelector(input, edit, actions);
    if (change === 'bytes') new Uint8Array(input)[0] = 0;
    if (change === 'revision') edit[0].sourceSha256 = 'a'.repeat(64);
    if (change === 'selector') edit[0].value.id = 'other';
    if (change === 'actions') actions.length = 0;
    if (change === 'path') edit[0].path = '/steps/0/visible';
    if (change === 'extra') edit[0].value.checked = true;
    assert.deepEqual(Object.keys(await review), ['error'], change);
  }
});

test('older patches keep sibling offsets intact and cannot add new target options', async () => {
  const source = 'steps: [{tap: {target: Old, at: [0, 1]}}]';
  const result = await reviewSelector(bytes(source), patch('/steps/0/tap/target'), ['tap']);
  assert.ok('copy' in result);
  assert.equal(result.copy, source.replace('Old', '{"id":"save"}'));
  for (const [touch, path, value] of [
    ['tap: {label: Old, at: [0, 1]}', 'tap', { id: 'save', at: [0, 1] }],
    ['tap: {label: Old, timeout: 2}', 'tap', { id: 'save', timeout: 2 }],
    ['tapOn: Old', 'tapOn', { id: 'save' }],
    ['tap: {on: Old}', 'tap/on', { id: 'save' }],
  ] as const) {
    const file = bytes('steps: [{' + touch + '}]');
    assert.ok('error' in await reviewSelector(file, patch('/steps/0/' + path, value), ['tap']));
  }
});

test('a replacement cannot detach the approved selector during a revision check', async () => {
  const file = 'steps: [{tap: {id: old, at: [0, 1]}}]';
  const edit = versioned(file, '/steps/0/tap', { id: 'save', at: [0, 1] });
  const selected = edit[0];
  const result = reviewSelector(bytes(file), edit, ['tap']);
  edit[0] = structuredClone(selected);
  selected.value.id = 'other';
  assert.deepEqual(Object.keys(await result), ['error']);
});

test('a stored suggestion must describe exactly the patch on offer, including escaped keys', () => {
  const value = { id: 'Go: "next"', at: [0.25, 1] } as const;
  const edit = versioned('steps: [{tap: {id: old, at: [0.25, 1]}}]', '/steps/0/tap', value);
  const review = (yaml: string) => selectorReviews([{
    name: 'tap', status: 'failed', durationMs: 1, suggestions: [{ yaml, patch: edit }],
  }], 0);
  const id = JSON.stringify(value.id);
  const valid = '{"at": [0.25, 1.0], "\\u0069d": ' + id + '}';
  assert.deepEqual(review(valid), [{ yaml: valid, patch: edit }]);
  for (const yaml of [
    '{"id": "other", "at": [0.25, 1]}',
    '{"id": "other", "id": ' + id + ', "at": [0.25, 1]}',
    '{"id": "other", "\\u0069d": ' + id + ', "at": [0.25, 1]}',
    '{"id": ' + id + ', "at": [1, 0], "a\\u0074": [0.25, 1]}',
    '{"id": ' + id + ', "at": [1, 0.25]}',
    '{"id": ' + id + ', "at": [0.25, 1], "checked": false}',
    '{"id": ' + id + '}',
    valid + ' {}', 'null', '[]',
  ]) assert.deepEqual(review(yaml), [{ yaml }], yaml);
});

test('a selector containing an unpaired surrogate cannot produce a patch or a YAML copy', async () => {
  const source = 'steps: [{tap: Old}]';
  const value = { id: '\ud800' };
  const edit = versioned(source, '/steps/0/tap', value);
  const yaml = JSON.stringify(value);
  assert.deepEqual(selectorReviews([{
    name: 'tap', status: 'failed', durationMs: 1, suggestions: [{ yaml, patch: edit }],
  }], 0), [{ yaml }]);
  assert.ok('error' in await reviewSelector(bytes(source), edit, ['tap']));
});

test('a malformed public suggestion never offers a raw patch for download', () => {
  const yaml = '{"id":"save"}';
  const malformed = { 0: patch()[0], length: 1 } as unknown as Patch;
  const invalid = { name: 'tap', status: 'failed' as const, durationMs: 1, suggestions: [{ yaml, patch: malformed }] };
  assert.deepEqual(selectorReviews([invalid], 0), [{ yaml }]);
  const missing = [null, { yaml: null, patch: patch() }] as unknown as SelectorSuggestion[];
  assert.deepEqual(selectorReviews([{ ...invalid, suggestions: missing }], 0), []);
  for (const value of [
    { id: 'save', at: [0, 1.01] }, { id: 'save', at: [0, '1'] }, { id: 'save', at: [0, 1, 0] },
    { id: 'save', within: 2, timeout: 2 }, { id: 'save', timeout: 601 }, { id: 'save', checked: true },
    { id: 'save', expect: {} }, { text: 'save', exact: true }, { label: 'save' }, { id: 'a'.repeat(129) },
  ]) {
    const edit = versioned('steps: [{tap: Old}]', '/steps/0/tap', value as Patch[0]['value']);
    const row = { name: 'tap', status: 'failed' as const, durationMs: 1, suggestions: [{ yaml, patch: edit }] };
    assert.deepEqual(selectorReviews([row], 0), [{ yaml }]);
  }
});

const numeric = { group: 'appear', entry: 2, before: false, numeric: true } as const;
const checks = 'appear: [{id: done}, {text: "Page １２", role: text, selected: true}], gone: [{id: old}]';

test('shared expectations must match the reported occurrence before removing a check', () => {
  const actions = ['turn_on', 'tap'];
  const check = { group: 'gone', entry: 2, before: true, numeric: false } as const;
  const first = { id: 'alerts', role: 'Switch', checked: false };
  const second = { id: 'sound', role: 'Switch', checked: true };
  const source = (gone: object[]) => bytes(JSON.stringify({ steps: [
    { turnOn: { id: 'music' } }, { tap: 'Save', expect: { gone } },
  ] }));
  const target = { id: 'sound', role: 'Switch' };
  for (const expected of [target, { id: 'sound' }, { role: 'Switch' }]) {
    const result = reviewExpectation(source([first, second]), { ...check, expected }, 'remove', actions);
    assert.ok('copy' in result);
    assert.deepEqual(JSON.parse(result.after), { gone: [first] });
  }
  for (const gone of [[second, first], [first, { ...second, id: 'Sound' }],
    [first, { ...second, role: 'AXSwitch' }], [first, { text: 'sound', role: 'Switch' }]]) {
    const result = reviewExpectation(source(gone), { ...check, expected: target }, 'remove', actions);
    assert.ok('error' in result);
    assert.deepEqual(Object.keys(result), ['error']);
    assert.doesNotMatch(result.error, /sound|alerts|Save/);
  }
  assert.ok('copy' in reviewExpectation(source([first, second]), check, 'remove', actions));
});

test('shared expectations compare the original numeric text and role before either edit', () => {
  const page = { text: 'Page 12', role: 'text', selected: true };
  const other = { ...page, text: 'Count 13' };
  const check = { ...numeric, expected: { text: page.text, role: page.role } };
  const source = (appear: object[]) => bytes(JSON.stringify({ steps: [{ tap: 'Save', expect: { appear } }] }));
  for (const operation of ['remove', 'ignore-numbers'] as const) {
    const result = reviewExpectation(source([other, page]), check, operation, ['tap']);
    assert.ok('copy' in result);
    assert.deepEqual(JSON.parse(result.after), {
      appear: operation === 'remove' ? [other] : [other, { ...page, ignore_numbers: true }],
    });
    for (const appear of [[page, other], [other, { ...page, text: 'Page 14' }], [other, { ...page, role: 'button' }]]) {
      assert.ok('error' in reviewExpectation(source(appear), check, operation, ['tap']));
    }
  }
});

test('shared expectations with malformed metadata cannot offer a copy or an edit command', () => {
  const input = bytes('steps: [{tap: Save, expect: {' + checks + '}}]');
  for (const expected of [null, false, 'Page １２', [], {}, { text: null }, { text: 12 }, { role: '' },
    { id: 'old', text: 'Page １２' }, { text: 'Page １２', checked: false }, { role: 'a'.repeat(129) }]) {
    const invalid = { ...numeric, expected } as unknown as FailedExpectation;
    for (const operation of ['remove', 'ignore-numbers'] as const) {
      assert.ok('error' in reviewExpectation(input, invalid, operation, ['tap']));
      assert.equal(expectationEdit(1, invalid, operation), null);
    }
  }
});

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

test('expectation edits preserve ignoreNumbers and compare it with ignore_numbers', () => {
  const count = { text: 'Count 1', ignoreNumbers: true };
  const page = { text: 'Page ２', ignoreNumbers: false, selected: true };
  const gone = [{ text: 'Cart 1', ignore_numbers: true }];
  const check = { ...numeric, expected: { text: page.text } };
  const edit = (target: object, operation: 'remove' | 'ignore-numbers') => {
    const expect = { appear: [count, target], gone };
    const file = JSON.stringify({ steps: [{ tap: 'Save', expect }] });
    return reviewExpectation(bytes(file), check, operation, ['tap']);
  };
  for (const operation of ['remove', 'ignore-numbers'] as const) {
    const review = edit(page, operation);
    assert.ok('copy' in review);
    const appear = operation === 'remove' ? [count] : [count, { ...page, ignoreNumbers: true }];
    assert.deepEqual(JSON.parse(review.copy), { steps: [{ tap: 'Save', expect: { appear, gone } }] });
    for (const invalid of [
      { ...page, ignore_numbers: false }, { ...page, ignoreNumbers: 'false' }, { ...page, ignoreNumbers: null },
      { ...page, ignoreNumbers: true }, { ...page, text: 'Page ３' },
    ]) assert.deepEqual(Object.keys(edit(invalid, operation)), ['error']);
  }
  const duplicate = bytes('steps: [{tap: Save, expect: {appear: [{text: Count1, ignoreNumbers: true}, {text: Count2}]}}]');
  assert.ok('error' in reviewExpectation(duplicate, numeric, 'ignore-numbers', ['tap']));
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
