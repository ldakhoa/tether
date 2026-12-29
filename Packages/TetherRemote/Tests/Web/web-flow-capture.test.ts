import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FlowCapture, HISTORY_LIMIT, STEP_LIMIT, flowFile, flowInput, flowSteps, isPress, matchTargets } from '../../Web/src/lib/flowCapture.ts';
import { changeError, changeKey, changes, effectSample, expectation, observeChanges, suggestChanges, toggleNumbers } from '../../Web/src/lib/flowEffects.ts';
import type { Change } from '../../Web/src/lib/flowEffects.ts';
import type { CaptureScreen, FlowInput } from '../../Web/src/lib/flowCapture.ts';
import type { ElementTree, TreeElement } from '../../Web/src/types.ts';

const screen: CaptureScreen = { deviceId: 'phone', streamId: 7, displayRevision: 3,
  orientation: 'portrait', pointWidth: 402, pointHeight: 874 };
const frame = { x: 10, y: 10, width: 30, height: 30 };
const button: TreeElement = { path: '0.0', role: 'button', identifier: 'save', label: 'Private label', frame, children: [] };
const tree = (...children: TreeElement[]): ElementTree => ({
  screen: { width: 100, height: 200 }, omitted: 0, root: { path: '0', children },
});
const action = (message: object) => flowInput({ deviceId: 'phone', ...message })!;
const point = (phase: string, horizontal = 0.2, vertical = 0.1, second?: number) => {
  const touches = [{ finger: 0, phase, x: horizontal, y: vertical }];
  if (second !== undefined) touches.push({ finger: 1, phase, x: second, y: vertical });
  return action({ type: 'touches', touches });
};
function tap(capture: FlowCapture, display = screen) {
  capture.receive(point('began'), display, 10);
  capture.receive(point('ended'), display, 50);
}

const label = (text: string): TreeElement => ({ role: 'StaticText', label: text, frame, path: '0.1', children: [] });
const sample = (...elements: TreeElement[]) => effectSample(tree(...elements))!;

test('tab and keyboard buttons never supply automatic evidence', () => {
  for (const role of ['TabBar', 'Keyboard']) {
    const controls = sample({ ...button, role, children: [{ ...button, path: '0.1', identifier: 'quick-action' }] });
    assert.deepEqual(suggestChanges(sample(), controls, controls), []);
  }
});

test('one observed transition yields separate suggestions for changed text and known switch or selection state', () => {
  const setting = { ...button, identifier: 'sound', role: 'Switch', checked: true, traits: ['selected'] };
  const before = sample({ ...setting, checked: false, traits: [] }, { ...button, label: 'Save' });
  const after = sample(setting, { ...button, label: 'Saved' });
  const rows = suggestChanges(before, after, after);
  assert.deepEqual(rows, [
    { list: 'appear', item: { id: 'sound', checked: true, selected: true } },
    { list: 'appear', item: { text: 'Saved', role: 'button' } },
    { list: 'gone', item: { text: 'Save', role: 'button' } },
  ]);
  assert.deepEqual(suggestChanges(after, before, before)[0], { list: 'appear', item: { id: 'sound', checked: false, selected: false } });
  assert.deepEqual(suggestChanges(before, after, before), []);
  assert.deepEqual(suggestChanges(sample({ ...setting, checked: undefined, traits: undefined }), sample(setting), sample(setting)), []);
  assert.deepEqual(suggestChanges(sample(setting), sample(setting, setting), sample(setting, setting)), []);
  assert.deepEqual(suggestChanges(sample(), after, { ...after, width: 200 }), []);
});

test('suggestions prefer high unique identifiers, clip scrolling children, and cap each list independently', () => {
  const rows = (prefix: string) => [5, 4, 1, 3, 2].map(index => ({ ...button, identifier: prefix + index, frame: { ...frame, y: index * 20 } }));
  const scroll = { path: '0.2', role: 'List', frame, children: [{ ...button, frame: { ...frame, y: 55 } }] };
  const old = sample(label('Old'), ...rows('first'));
  const next = sample(scroll, label('New'), ...rows('next'));
  assert.deepEqual(suggestChanges(old, next, next).map(({ list, item }) => `${list} ${item.id}`), [
    'appear next1', 'appear next2', 'appear next3', 'appear next4', 'gone first1', 'gone first2', 'gone first3', 'gone first4',
  ]);
  assert.deepEqual(suggestChanges(sample(), sample(scroll), sample(scroll)), []);
  assert.equal(effectSample({ ...tree(button), omitted: 1 }), null);
  assert.equal(effectSample({ ...tree(button), screen: { width: 0, height: 20 } }), null);
});

test('private controls, their children, reflected input and variables cannot contribute suggested labels', () => {
  const confidential = 'Sample private input';
  for (const kind of [{ role: 'Key' }, { role: 'Keyboard' }, { role: 'TextField' }, { role: 'EditText' },
    { role: 'SecureTextField' }, { traits: ['secure'] }, { identifier: 'secret_field' }]) {
    const form = sample({ ...button, ...kind, identifier: kind.identifier ?? 'input', label: confidential,
      value: confidential, children: [{ ...button, identifier: 'child' }] }, label(confidential), label(confidential));
    assert.equal(form.candidates.size, 0);
    const result = sample(label(confidential), { ...button, identifier: 'next' });
    assert.deepEqual(suggestChanges(form, result, result), [{ list: 'appear', item: { id: 'next' } }]);
  }
  assert.deepEqual(matchTargets(tree({ ...button, identifier: 'https://example.com' }), screen), []);
  const keyboard = { ...tree(), root: { role: 'AXKeyboard', path: '0', children: [button] } };
  assert.equal(effectSample(keyboard)!.candidates.size, 0);
  assert.deepEqual(matchTargets(keyboard, screen).map(row => row.id), [null]);
  assert.deepEqual(matchTargets(tree({ ...button, role: 'AXKey' }), screen).map(row => row.id), [null]);
  const repeated = sample(button, button, { ...button, role: 'SecureTextField' });
  assert.deepEqual(suggestChanges(sample(button), repeated, repeated), []);
});

test('volatile numbers, elapsed time, clocks, dates, invisible glyphs and late changes are excluded', () => {
  const omitted = ['12:34', 'Clock 10:20 AM', '05/01/26', '12 Jan', 'May 2', 'Order 1234', '5 min ago', '250ms',
    '3 days', '٤٠ يوم ١٢٣٤', '42', '€32', '\ue123', '\u200b', 'x\u200b', '${TOKEN}', 'mail@example.com', 'https://example.com'];
  const first = sample(label('41 items'), label('Cancel'));
  const last = (progress: string) => sample(...omitted.map(label), label('42 items'), label(progress), label('Đã lưu'),
    { ...button, identifier: 'icon', label: '\ue123' });
  assert.deepEqual(suggestChanges(first, last('Step 1'), last('Step 2')), [
    { list: 'appear', item: { id: 'icon' } }, { list: 'appear', item: { text: 'Đã lưu', role: 'StaticText' } },
    { list: 'gone', item: { text: 'Cancel', role: 'StaticText' } },
  ]);
});

test('observation never continues past cancellation, a short tree or a lost connection', async () => {
  for (const cancelledAt of [0, 1, 2, 3, 4, 5]) {
    const events: (number | string)[] = [];
    const result = await observeChanges(sample(), async () => { events.push('read'); return tree(button); },
      () => events.length < cancelledAt, async ms => { events.push(ms); });
    assert.deepEqual(events, [450, 'read', 1500, 'read'].slice(0, Math.max(cancelledAt, 1)));
    assert.deepEqual(result, cancelledAt > 4 ? [{ list: 'appear', item: { id: 'save' } }] : []);
  }
  let reads = 0;
  assert.deepEqual(await observeChanges(sample(), async () => { reads++; return { ...tree(button), omitted: 1 }; },
    () => true, async () => {}), []);
  assert.equal(reads, 1);
  await assert.rejects(observeChanges(sample(), async () => { throw new Error('offline'); }, () => true, async () => {}), /offline/);
});

test('the editor rejects duplicate and contradictory states without confusing false with missing', () => {
  const rows: Change[] = [{ list: 'appear', item: { text: 'Ready', role: 'StaticText', selected: false } }];
  assert.match(changeError(rows, { list: 'appear', item: { text: 'Ready', role: 'AXText', selected: false } })!, /already/);
  assert.match(changeError(rows, { list: 'gone', item: { text: 'Ready' } })!, /exclude/);
  assert.equal(changeError(rows, { list: 'gone', item: { text: 'Ready', selected: true } }), null);
  assert.equal(changeError(rows, { list: 'appear', item: { text: 'ready', role: 'text' } }), null);
  assert.match(changeError([], { list: 'gone', item: { id: '   ' } })!, /nonempty/);
  assert.match(changeError([], { list: 'gone', item: { id: 'tab', role: 'AX' } })!, /nonempty/);
  assert.match(changeError([], { list: 'appear', item: { id: '${input}' } })!, /Variable/);
  assert.match(changeError(Array(64).fill(rows[0]), { list: 'gone', item: { id: 'next' } })!, /64/);
  assert.equal(expectation([]), undefined);
  assert.deepEqual(changes(expectation(rows)), rows);
});

test('number matching is opt-in, reversible and preserves state constraints and the original label', () => {
  const exact: Change = { list: 'appear', item: { text: 'Page 1/23', role: 'text', selected: false } };
  const flexible = toggleNumbers(exact)!;
  assert.deepEqual(toggleNumbers(flexible), exact);
  assert.notEqual(changeKey(flexible), changeKey(exact));
  assert.equal(toggleNumbers({ list: 'appear', item: { id: 'page1' } }), undefined);
  assert.equal(toggleNumbers({ list: 'gone', item: { text: 'Empty' } }), undefined);
  const equivalent: Change = { list: 'appear', item: { text: 'Page １２/٣', ignore_numbers: true, role: 'StaticText', selected: false } };
  assert.equal(changeKey(equivalent), changeKey(flexible));
  assert.match(changeError([flexible], equivalent)!, /already/);
  assert.match(changeError([exact], { ...equivalent, list: 'gone' })!, /exclude/);
  assert.equal(changeError([flexible], { ...exact, list: 'gone' }), null);
  assert.equal(changeError([exact], { list: 'gone', item: { text: 'Page 1/2', ignore_numbers: true, selected: true } }), null);
  assert.equal(changeError([exact], { list: 'gone', item: { text: 'Page 1-2', ignore_numbers: true } }), null);
  const file = flowFile('Pages', '', [{ tap: { id: 'next' }, expect: expectation([flexible]) }], '');
  assert.match(file.yaml, /"ignore_numbers":true/);
  assert.match(file.yaml, /Page 1\/23/);
});

test('only reviewed effects export, survive replacing a position, and can be cleared without an empty expect', () => {
  for (const duration of [100, 800]) {
    const capture = new FlowCapture(true);
    capture.receive(point('began'), screen, 0);
    capture.receive(point('ended'), screen, duration);
    capture.setPaused(true);
    const initial = capture.getSnapshot().steps[0];
    assert.ok(isPress(initial));
    const proposed: Change[] = [{ list: 'gone', item: { text: 'Private label' } }, { list: 'appear', item: { id: 'option', checked: false } }];
    capture.suggest(initial, proposed);
    assert.ok(!flowFile('Test', '', [initial], '').yaml.includes('Private label'));
    capture.editPress(0, { changes: [proposed[1]] });
    capture.editPress(0, { id: 'settings' });
    const updated = capture.getSnapshot().steps[0];
    assert.ok(isPress(updated));
    assert.equal(updated.viewport, undefined);
    assert.deepEqual(updated.expect, { appear: [{ id: 'option', checked: false }] });
    assert.deepEqual(capture.suggestions(updated), proposed);
    const yaml = flowFile('Test', '', [updated], '').yaml;
    assert.ok(yaml.includes('"checked":false') && !yaml.includes('Private label'));
    capture.editPress(0, { changes: [] });
    assert.deepEqual(capture.getSnapshot().steps, duration === 100 ? [{ tap: { id: 'settings' } }]
      : [{ long_press: { target: { id: 'settings' }, duration_ms: 800 } }]);
  }
});

test('private input, even while paused, and refusals disable further observation for this capture', () => {
  for (const paused of [true, false]) {
    const capture = new FlowCapture(false);
    capture.setPaused(paused);
    capture.receive({ deviceId: 'other', action: 'private' }, screen, 0);
    assert.equal(capture.canObserve, true);
    capture.receive({ deviceId: screen.deviceId, action: 'private' }, screen, 0);
    capture.setPaused(false);
    capture.edit([]);
    assert.equal(capture.canObserve, false);
  }
  const capture = new FlowCapture(false);
  capture.matchNext(matchTargets(tree(button), screen));
  capture.refused();
  assert.equal(capture.canObserve, false);
  assert.equal(capture.getSnapshot().matching, false);
});

test('capture discards typed values and request arguments before publication, grouping adjacent private input', () => {
  const capture = new FlowCapture(false);
  const text = 'example-not-for-export';
  for (const message of [
    { type: 'text', text }, { type: 'key', usage: 42, modifiers: 1 },
    { type: 'callTool', tool: 'type_text', argumentsJson: JSON.stringify({ text }) },
  ]) {
    const input = action(message);
    assert.deepEqual(input, { deviceId: 'phone', action: 'private' });
    capture.receive(input, screen, 0);
  }
  assert.equal(action({ type: 'callTool', tool: 'describe_ui' }), null);
  const link = action({ type: 'callTool', tool: 'open_url', argumentsJson: text });
  assert.deepEqual(link, { deviceId: 'phone', action: 'unsupported' });
  capture.receive(link, screen, 10);
  capture.receive(action({ type: 'text', text }), screen, 11);
  const state = capture.getSnapshot();
  assert.equal(state.omitted, 1);
  assert.deepEqual(state.steps, [{ type: { secret: 'INPUT_1', clear: true } }, { type: { secret: 'INPUT_2', clear: true } }]);
  assert.ok(!JSON.stringify(state).includes(text));
  assert.ok(!flowFile('', '', state.steps, '').yaml.includes(text));
});

test('Group Keys drops positions and pictures, including across a screen change, until explicitly stopped', () => {
  const capture = new FlowCapture(true);
  capture.groupKeys(true);
  assert.equal(capture.canPhotograph, false);
  const folded = (phase: string, displayRevision = 3) => action({ type: 'foldableTouches', streamId: 7, displayRevision,
    touches: [{ phase, x: 0.7654, y: 0.8765, finger: 1 }] });
  capture.receive(folded('began', 2), screen, 1);
  capture.receive(folded('ended'), screen, 2);
  assert.deepEqual(capture.selection().steps, []);
  capture.receive(folded('began'), screen, 3);
  capture.receive(folded('moved'), screen, 4);
  capture.receive(folded('ended'), screen, 5);
  capture.receive(action({ type: 'text', text: 'unrecorded' }), screen, 6);
  capture.screenChanged();
  tap(capture);
  capture.setPaused(true);
  capture.groupKeys(false);
  assert.equal(capture.getSnapshot().grouping, true);
  tap(capture);
  capture.setPaused(false);
  capture.groupKeys(false);
  assert.equal(capture.canObserve, false);
  assert.deepEqual(capture.selection().steps, [{ type: { secret: 'INPUT_1', clear: true } }]);
  assert.equal(capture.pictureCount, 0);
  tap(capture);
  capture.groupKeys(true);
  tap(capture);
  capture.groupKeys(false);
  const { steps } = capture.selection();
  assert.equal(steps.length, 3);
  assert.deepEqual(steps[1], { tap: [0.2, 0.1], viewport: [402, 874] });
  assert.deepEqual(steps[2], { type: { secret: 'INPUT_2', clear: true } });
  assert.doesNotMatch(flowFile('', '', steps, '').yaml, /unrecorded|0\.7654|0\.8765/);
});

test('switching Group Keys during contact cannot save a partial gesture or restore an old match', () => {
  const capture = new FlowCapture(true);
  capture.matchNext(matchTargets(tree(button), screen));
  capture.receive(point('began'), screen, 1);
  capture.groupKeys(true);
  capture.receive(point('ended'), screen, 2);
  capture.groupKeys(false);
  assert.deepEqual(capture.selection().steps, []);
  assert.equal(capture.canObserve, true);
  tap(capture);
  assert.deepEqual(capture.selection().steps, [{ tap: [0.2, 0.1], viewport: [402, 874] }]);
});

test('field replacement, renaming and a separate keyboard action round trip without any input content', () => {
  const capture = new FlowCapture(false);
  const text = '한글 · 👩‍💻';
  capture.receive(action({ type: 'text', text }), screen, 0);
  capture.receive(action({ type: 'key', usage: 40 }), screen, 1);
  capture.renameInput(0, 'SEARCH');
  assert.deepEqual(capture.selection().steps, [{ type: { secret: 'SEARCH', clear: true } }]);
  capture.splice(1, 0, 'ime_action');
  capture.replaceContents(0, false);
  capture.replaceContents(1, true);
  capture.renameInput(0, 'QUERY');
  assert.deepEqual(capture.selection().steps, [{ type: { secret: 'QUERY' } }, 'ime_action']);
  capture.replaceContents(0, true);
  const { yaml } = flowFile('', '', capture.selection().steps, '');
  assert.ok(!yaml.includes(text));
  assert.match(yaml, /"secret":"QUERY","clear":true}}\n  - "ime_action"/);
  assert.equal(capture.canObserve, false);
});

test('typing first adds a focus tap only for a fresh unique nonsecure field, never its text', () => {
  const field = { ...button, identifier: 'app:id/query', role: 'TextField', enabled: true, traits: ['focused', 'nonSecure'], value: 'not-for-export' };
  const type = action({ type: 'text', text: 'sample' });
  const typed = { type: { secret: 'INPUT_1', clear: true } };
  const capture = new FlowCapture(false);
  capture.matchNext(matchTargets(tree(field), screen), 100);
  capture.receive(type, screen, 3000);
  capture.receive(type, screen, 3001);
  assert.deepEqual(capture.selection().steps, [{ tap: { id: field.identifier } }, typed]);
  assert.ok(!JSON.stringify(capture.getSnapshot()).includes(field.value));
  const empty = new FlowCapture(false);
  empty.matchNext(matchTargets(tree({ ...field, value: undefined }), screen), 0);
  empty.receive(type, screen, 1);
  assert.deepEqual(empty.selection().steps, [{ tap: { id: field.identifier } }, typed]);
  for (const sample of [tree(field, { ...field, identifier: 'another' }), tree(field, { ...button, identifier: field.identifier }),
    tree({ ...field, enabled: false }), tree({ ...field, secure: true }), tree({ ...field, traits: ['focused'] }),
    tree({ ...field, identifier: 'password' }), tree({ ...field, traits: ['focused', 'nonSecure', 'secure'] }),
    tree({ ...field, frame: { ...frame, x: -1 } }), tree({ ...field, identifier: field.value }),
    tree({ ...button, role: 'Keyboard', children: [field] }), tree({ ...button, role: 'Sheet', children: [field] }),
    tree({ ...button, role: 'WebArea', children: [field] }), tree({ ...field, label: 'Verification code' }),
    tree({ ...field, value: '•••a' }), tree({ ...field, traits: 3 as unknown as string[] }),
    tree({ ...field, identifier: {} as string }), tree({ ...field, secure: 'true' as unknown as boolean }),
    tree(field, { ...button, traits: ['focused', 1] as string[] }), tree({ ...field, frame: { ...frame, x: NaN } }),
    { ...tree(field), omitted: 1 }]) {
    const draft = new FlowCapture(true);
    draft.matchNext(matchTargets(sample, screen), 100);
    draft.receive(type, screen, 110);
    assert.deepEqual(draft.selection().steps, [typed]);
  }
  for (const interruption of ['timeout', 'pause', 'refusal', 'rotation', 'tap']) {
    const draft = new FlowCapture(false);
    draft.matchNext(matchTargets(tree(field), screen), 0);
    if (interruption === 'pause') { draft.setPaused(true); draft.setPaused(false); }
    if (interruption === 'refusal') draft.refused();
    if (interruption === 'rotation') draft.screenChanged();
    if (interruption === 'tap') tap(draft);
    draft.receive(type, screen, interruption === 'timeout' ? 3000 : 200);
    assert.deepEqual(draft.selection().steps, interruption === 'tap' ? [{ tap: { id: field.identifier } }, typed] : [typed]);
  }
});

test('Match Next is single-use and prefers the smallest unique enabled control, never a label or value', () => {
  const capture = new FlowCapture(false);
  const targets = matchTargets(tree({ ...button, identifier: 'container', frame: { ...frame, width: 60 }, children: [button] }), screen);
  assert.equal(JSON.stringify(targets).includes('Private label'), false);
  capture.matchNext(targets);
  tap(capture);
  tap(capture);
  assert.equal(capture.getSnapshot().matching, false);
  assert.deepEqual(capture.getSnapshot().steps, [{ tap: { id: 'save' } }]);
  assert.equal(capture.getSnapshot().omitted, 1);
  assert.deepEqual(matchTargets(tree(button, { ...button, enabled: false }), screen), []);
  assert.deepEqual(matchTargets(tree({ ...button, identifier: 'email@example.com' }), screen), []);
  assert.deepEqual(matchTargets({ ...tree(button), omitted: 1 }, screen), []);
  assert.deepEqual(matchTargets(tree({ ...button, enabled: false }), screen), []);
});

test('a sensitive hit blocks a saved point too, including a keyboard child and an endpoint of a swipe', () => {
  const capture = new FlowCapture(true);
  for (const blocking of [{ role: 'Keyboard' }, { role: 'SecureTextField' }, { traits: ['secure'] }]) {
    const targets = matchTargets(tree({ path: '0.0', ...blocking, children: [button] }), screen);
    assert.deepEqual(targets.map(item => item.id), [null]);
    capture.matchNext(targets);
    tap(capture);
    capture.matchNext(targets);
    capture.receive(point('began', 0.9), screen, 10);
    capture.receive(point('ended'), screen, 210);
  }
  assert.deepEqual(capture.getSnapshot().steps, []);
  assert.equal(capture.getSnapshot().omitted, 6);
});

test('cancelling, replacing or refusing a match mid-press cannot downgrade it to saved coordinates', () => {
  for (const reason of ['cancel', 'replace', 'refuse']) {
    const capture = new FlowCapture(true);
    capture.matchNext(matchTargets(tree({ ...button, role: 'AXKey' }), screen));
    capture.receive(point('began'), screen, 0);
    if (reason === 'refuse') capture.refused();
    else capture.matchNext(reason === 'cancel' ? [] : matchTargets(tree(button), screen));
    capture.receive(point('ended'), screen, 100);
    assert.deepEqual(capture.getSnapshot().steps, []);
    assert.equal(capture.getSnapshot().omitted, 1);
    assert.equal(capture.getSnapshot().matching, reason === 'replace');
  }
});

test('coordinates are opt-in, normalized upright and locked to each gesture’s screen size', () => {
  const capture = new FlowCapture(true);
  tap(capture);
  const left = { ...screen, orientation: 'landscapeLeft' as const };
  tap(capture, left);
  tap(capture, { ...screen, orientation: 'landscapeRight' });
  tap(capture, { ...screen, orientation: 'portraitUpsideDown' });
  capture.matchNext(matchTargets(tree(button), left));
  tap(capture, left);
  tap(capture, { ...screen, pointHeight: 0 });
  assert.deepEqual(capture.getSnapshot().steps, [
    { tap: [0.2, 0.1], viewport: [402, 874] }, { tap: [0.1, 0.8], viewport: [874, 402] },
    { tap: [0.9, 0.2], viewport: [874, 402] }, { tap: [0.8, 0.9], viewport: [402, 874] },
    { tap: { id: 'save', at: [0.3333, 0.6667] } },
  ]);
  assert.equal(capture.getSnapshot().omitted, 1);
});

test('a sideways range restores the first retained orientation after launch, even after replacing a point with an ID', () => {
  const capture = new FlowCapture(true);
  tap(capture);
  tap(capture, { ...screen, orientation: 'landscapeLeft' });
  tap(capture, { ...screen, orientation: 'landscapeRight' });
  tap(capture, { ...screen, orientation: 'portraitUpsideDown' });
  assert.equal(capture.selection().rotation, undefined);
  assert.equal(capture.startRotation(1, 3), 'landscape_left');
  assert.equal(capture.startRotation(2, 4), 'landscape_right');
  capture.setPaused(true);
  capture.splice(0, 1);
  capture.editPress(0, { id: 'save' });
  capture.screenChanged();
  const first = capture.selection();
  const app = 'com.example.Notes';
  assert.equal(first.rotation, 'landscape_left');
  assert.deepEqual(first.positions, [0, 1, 2]);
  for (const [launch, clear] of [['', false], [app, false], [app, true]] as const) {
    const startup = [...(clear ? [{ clear_state: app }] : []), ...(launch ? [{ launch: app }] : []), { rotate: 'landscape_left' }];
    const expected = [...startup, { tap: { id: 'save' } }, ...first.steps.slice(1)];
    const file = flowFile('Landscape', '', first.steps, launch, clear, first.rotation);
    assert.equal(file.count, expected.length);
    assert.deepEqual(file.yaml.split('\n').filter(line => line.startsWith('  - ')).map(line => JSON.parse(line.slice(4))), expected);
    assert.deepEqual(flowSteps(first.steps, launch, clear, first.rotation), expected);
  }
  capture.splice(0, 1, { visible: { id: 'menu' } });
  assert.equal(capture.selection().rotation, 'landscape_right');
  capture.splice(0, 2);
  assert.equal(capture.selection().rotation, undefined);
});

test('a recorded turn is not prefixed by another turn; paused, cancelled and omitted events never choose the startup orientation', () => {
  const left = { ...screen, orientation: 'landscapeLeft' as const };
  const right = { ...screen, orientation: 'landscapeRight' as const };
  const capture = new FlowCapture(false);
  tap(capture, left);
  capture.receive(point('began'), left, 50);
  capture.receive(point('cancelled'), left, 60);
  capture.receive(action({ type: 'setOrientation', orientation: right.orientation }), left, 80);
  capture.setPaused(true);
  capture.receive(action({ type: 'button', button: 'home' }), screen, 100);
  capture.setPaused(false);
  capture.receive(action({ type: 'text', text: 'not recorded' }), right, 120);
  capture.renameInput(1, 'PRIVATE');
  assert.equal(capture.selection().rotation, undefined);
  assert.deepEqual(capture.selection().steps, [{ rotate: 'landscape_right' }, { type: { secret: 'PRIVATE', clear: true } }]);
  capture.splice(0, 1);
  assert.equal(capture.selection().rotation, 'landscape_right');
  capture.edit(['back']);
  assert.equal(capture.selection().rotation, undefined);
  capture.receive(action({ type: 'callTool', tool: 'go_back' }), left, 140);
  assert.equal(capture.startRotation(1, 2), 'landscape_left');
  capture.splice(0, 2);
  assert.equal(capture.selection().rotation, undefined);
});

test('long presses, swipes and pinches preserve timing, direction and scale, but not cancelled drags', () => {
  const capture = new FlowCapture(true);
  const send = (input: FlowInput, time: number) => capture.receive(input, screen, time);
  send(point('began'), 0);
  send(point('ended'), 570);
  send(point('began'), 600);
  send(point('moved', 0.4), 700);
  send(point('ended', 0.9), 850);
  send(point('began', 0.4, 0.5, 0.6), 900);
  send(point('ended', 0.3, 0.5, 0.7), 1100);
  send(point('began'), 1200);
  send(point('cancelled'), 1210);
  send(point('began'), 1400);
  send(point('moved', 0.6), 1500);
  send(point('ended'), 1600);
  send(point('began', 1.1), 1700);
  send(point('began'), 1800);
  send(point('ended'), 62000);
  assert.deepEqual(capture.getSnapshot().steps, [
    { long_press: { target: [0.2, 0.1], duration_ms: 570 }, viewport: [402, 874] },
    { swipe: { from: [0.2, 0.1], to: [0.9, 0.1], duration_ms: 250 }, viewport: [402, 874] },
    { pinch: { target: [0.5, 0.5], scale: 2 }, viewport: [402, 874] },
  ]);
  assert.equal(capture.getSnapshot().omitted, 4);
});

test('other devices and old foldable frames do not count; a new screen or pause abandons an unfinished gesture', () => {
  const capture = new FlowCapture(true);
  const fold = (phase: string, streamId = 7, displayRevision = 3) => flowInput({
    type: 'foldableTouches', streamId, displayRevision, touches: [{ phase, x: 0.5, y: 0.25, finger: 1 }],
  })!;
  capture.receive(action({ type: 'text', deviceId: 'elsewhere', text: 'private' }), screen, 0);
  capture.receive(fold('began', 6), screen, 1);
  capture.receive(fold('began', 7, 2), screen, 2);
  capture.receive(fold('began'), screen, 3);
  capture.receive(fold('ended'), screen, 12);
  capture.receive(point('began'), screen, 13);
  capture.screenChanged();
  capture.receive(point('ended'), screen, 14);
  capture.matchNext(matchTargets(tree(button), screen));
  capture.receive(point('began'), screen, 15);
  capture.setPaused(true);
  tap(capture);
  capture.receive(action({ type: 'button', button: 'home' }), screen, 16);
  capture.setPaused(false);
  capture.receive(point('ended'), screen, 17);
  assert.deepEqual(capture.getSnapshot().steps, [{ tap: [0.5, 0.25], viewport: [402, 874] }]);
  assert.equal(capture.getSnapshot().matching, false);
  assert.equal(capture.getSnapshot().omitted, 1);
});

test('long captures keep recording beyond the replay limit without discarding warnings on trim', () => {
  const capture = new FlowCapture(false);
  capture.edit(Array(STEP_LIMIT - 1).fill('back'));
  capture.refused();
  capture.receive(action({ type: 'button', button: 'home' }), screen, 200);
  capture.setPaused(false);
  capture.receive(action({ type: 'button', button: 'lock' }), screen, 201);
  assert.equal(capture.getSnapshot().paused, false);
  assert.equal(capture.getSnapshot().steps.length, STEP_LIMIT + 1);
  capture.edit(capture.getSnapshot().steps.slice(-1));
  assert.equal(capture.getSnapshot().refused, true);
  capture.setPaused(false);
  assert.deepEqual(capture.getSnapshot().steps, [{ button: 'lock' }]);
});

test('rolling history drops only completed actions and keeps orientation, typing and snapshots aligned', () => {
  const capture = new FlowCapture(false);
  assert.equal(HISTORY_LIMIT, 20_000);
  capture.edit(Array(HISTORY_LIMIT - 1).fill('back'));
  const sideways = { ...screen, orientation: 'landscapeRight' as const };
  capture.receive({ deviceId: 'phone', action: { tap: { id: 'search' } } }, sideways, 1);
  const full = capture.getSnapshot();
  capture.receive({ deviceId: 'phone', action: 'unsupported' }, screen, 2);
  assert.equal(capture.getSnapshot().dropped, 0);
  capture.receive({ deviceId: 'phone', action: 'private' }, sideways, 3);
  capture.receive({ deviceId: 'phone', action: 'private' }, sideways, 4);
  assert.equal(capture.getSnapshot().steps.length, HISTORY_LIMIT);
  assert.equal(capture.getSnapshot().dropped, 1);
  assert.equal(capture.canReadTyping, true);
  assert.deepEqual(full.steps.at(-1), { tap: { id: 'search' } });
  capture.receive({ deviceId: 'phone', action: 'ime_action' }, sideways, 5);
  capture.setPaused(true);
  capture.receive({ deviceId: 'phone', action: 'back' }, screen, 6);
  assert.equal(capture.getSnapshot().dropped, 2);
  assert.equal(capture.getSnapshot().omitted, 1);
  capture.splice(0, HISTORY_LIMIT - 3);
  assert.equal(capture.selection().rotation, 'landscape_right');
  assert.deepEqual(capture.selection().steps, [{ tap: { id: 'search' } }, { type: { secret: 'INPUT_1', clear: true } }, 'ime_action']);
  capture.setPaused(false);
  capture.receive({ deviceId: 'phone', action: 'back' }, screen, 7);
  assert.equal(capture.getSnapshot().steps.length, 4);
  assert.equal(capture.getSnapshot().dropped, 2);
});

test('a full history can be trimmed in stages but never extended past the memory limit by editing', () => {
  const capture = new FlowCapture(false);
  capture.edit(Array(HISTORY_LIMIT).fill('back'));
  const original = capture.getSnapshot();
  capture.edit(Array(HISTORY_LIMIT + 1).fill('back'));
  capture.splice(0, 0, 'settle');
  assert.equal(capture.getSnapshot(), original);
  capture.splice(0, 2, 'settle');
  assert.equal(capture.getSnapshot().steps.length, HISTORY_LIMIT - 1);
  assert.equal(capture.getSnapshot().steps[0], 'settle');
  assert.equal(capture.getSnapshot().dropped, 0);
});

test('saved YAML quotes user text, deduplicates tags, and maps platform controls to CLI names', () => {
  const capture = new FlowCapture(false);
  for (const message of [{ type: 'button', button: 'appSwitcher' }, { type: 'setOrientation', orientation: 'landscapeRight' },
    { type: 'setPosture', target: { type: 'posture', posture: 'halfOpen' } }, { type: 'callTool', tool: 'go_back' }]) {
    capture.receive(action(message), screen, 1);
  }
  const result = flowFile('Test: "notes"\nsteps:', ' smoke, ios, smoke ,', capture.getSnapshot().steps, 'com.example.Notes');
  assert.equal(result.name, 'test-notes-steps.yaml');
  assert.equal(result.count, 5);
  assert.deepEqual(result.yaml.split('\n'), [
    'version: 1', 'name: "Test: \\"notes\\"\\nsteps:"', 'tags: ["smoke","ios"]', 'app_id: "com.example.Notes"', 'steps:',
    '  - {"launch":"com.example.Notes"}', '  - {"button":"app_switcher"}', '  - {"rotate":"landscape_right"}',
    '  - {"fold":"half_open"}', '  - "back"', '',
  ]);
  assert.equal(flowFile('../', '', ['settle'], '').name, 'captured-flow.yaml');
});

test('opted-in Match Next prefers a unique ID, then an exact label, then an allowed position', () => {
  const book = { ...button, label: 'Book', identifier: undefined };
  const other = { ...book, path: '0.2', frame: { ...frame, y: 100 } };
  function press(nodes: TreeElement[], labels = true, positions = true) {
    const capture = new FlowCapture(positions);
    capture.matchNext(matchTargets(tree(...nodes), screen, labels));
    tap(capture);
    return capture.selection().steps;
  }
  const named = [{ tap: { label: 'Book', exact: true, at: [0.3333, 0.3333] } }];
  assert.deepEqual(press([{ ...book, identifier: 'book' }]), [{ tap: { id: 'book', at: [0.3333, 0.3333] } }]);
  assert.deepEqual(press([book], true, false), [{ tap: { label: 'Book', exact: true } }]);
  assert.deepEqual(press([book]), named);
  assert.deepEqual(press([{ ...book, identifier: 'row' }, { ...other, identifier: 'row', label: 'Share' }]), named);
  const point = [{ tap: [0.2, 0.1], viewport: [402, 874] }];
  assert.deepEqual(press([book, other]), point);
  assert.deepEqual(press([book, { ...other, label: 'Bóok' }]), point);
  assert.deepEqual(press([book], false), point);
  assert.deepEqual(press([book], false, false), []);
  assert.deepEqual(press([{ ...book, role: 'TextField' }], true, false), []);
  assert.deepEqual(press([{ ...book, label: 'Password' }], true, false), []);
  assert.deepEqual(press([{ ...book, secure: true }]), []);
  const capture = new FlowCapture(false);
  capture.refused();
  capture.matchNext(matchTargets(tree(book), screen, true));
  tap(capture);
  assert.deepEqual(capture.selection().steps, []);
});

test('a repeated row action never becomes a tap on its enclosing row', () => {
  const remove: TreeElement = { ...button, identifier: undefined, label: 'Delete' };
  const milk: TreeElement = { path: '0.1', role: 'Cell', label: 'Milk, 2 litres',
    frame: { x: 0, y: 0, width: 100, height: 60 }, children: [remove] };
  const other = { ...remove, path: '0.2', frame: { ...frame, y: 100 } };
  for (const identifier of [undefined, 'milk']) {
    for (const positions of [false, true]) {
      const capture = new FlowCapture(positions);
      capture.matchNext(matchTargets(tree({ ...milk, identifier }, other), screen, true));
      tap(capture);
      assert.deepEqual(capture.selection().steps, positions ? [{ tap: [0.2, 0.1], viewport: [402, 874] }] : []);
      assert.equal(capture.getSnapshot().omitted, positions ? 0 : 1);
    }
  }
});

test('text inside an identified row uses its ID while an independent child button keeps its own target', () => {
  const row: TreeElement = { path: '0.1', role: 'Cell', identifier: 'milk',
    frame: { x: 0, y: 0, width: 100, height: 60 }, children: [] };
  function press(child: TreeElement) {
    const capture = new FlowCapture(false);
    capture.matchNext(matchTargets(tree({ ...row, children: [child] }), screen, true));
    tap(capture);
    return capture.selection().steps;
  }
  assert.deepEqual(press(label('Milk, 2 litres')), [{ tap: { id: 'milk' } }]);
  assert.deepEqual(press({ ...button, identifier: undefined, label: 'Delete' }), [{ tap: { label: 'Delete', exact: true } }]);
  assert.deepEqual(press(button), [{ tap: { id: 'save' } }]);
});
