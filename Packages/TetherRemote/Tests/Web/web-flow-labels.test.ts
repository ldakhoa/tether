import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FlowCapture, STEP_LIMIT, flowFile, flowSteps, isPress, matchTargets } from '../../Web/src/lib/flowCapture.ts';
import type { CaptureScreen, FlowInput } from '../../Web/src/lib/flowCapture.ts';
import { labelAt, labelChecks, labelKey, labelOutlines, pickLabels, picturePoint, timeOrDate } from '../../Web/src/lib/flowLabels.ts';
import { effectSample, observeChanges, transition } from '../../Web/src/lib/flowEffects.ts';
import { replayFlow } from '../../Web/src/lib/flowReplay.ts';
import { PICTURE_WINDOW } from '../../Web/src/lib/flowPictures.ts';
import type { Progress } from '../../Web/src/lib/flowReplay.ts';
import type { ElementTree, TreeElement } from '../../Web/src/types.ts';

const display: CaptureScreen = { deviceId: 'test', streamId: 7, orientation: 'portrait', pointWidth: 200, pointHeight: 400 };
const size: [number, number] = [200, 400];
const picture = (fill = 0) => ({ width: 100, height: 200, status: 10, pixels: new Uint8ClampedArray(80000).fill(fill) });
const row = (label: string, top = 80): TreeElement => ({ role: 'StaticText', path: '0.1', label, value: 'Not a label', hint: 'Not a hint',
  frame: { x: 20, y: top, width: 160, height: 40 }, children: [] });
const tree = (...children: TreeElement[]): ElementTree => ({ root: { path: '0', children }, omitted: 0, screen: { width: 200, height: 400 } });
const touch = (phase: 'began' | 'ended'): FlowInput => ({ deviceId: 'test', touches: [{ phase, x: 0.5, y: 0.25, finger: 0 }] });
const tap = (capture: FlowCapture) => {
  const frame = picture();
  capture.preparePicture(tree(row('Café'), row('Continue', 200)), size, frame, 10);
  capture.receive(touch('began'), display, 100, frame);
  capture.receive(touch('ended'), display, 150);
};
function recorded() {
  const capture = new FlowCapture(true);
  tap(capture);
  capture.preparePicture(tree(row('CAFE'), row('Total: $123.45', 180), row('완료', 280)), size, picture(255), 650);
  capture.receive({ deviceId: 'test', action: 'back' }, display, 1500);
  capture.setPaused(true);
  return capture;
}

test('labels are whole accessible text, not values, hints, identifiers, paths or raw screen content', () => {
  const capture = recorded();
  const result = capture.afterTap(0)!;
  assert.deepEqual(result.labels.map(({ label, previous }) => [label, previous]), [['CAFE', true], ['Total: $123.45', false], ['완료', false]]);
  assert.equal(result.picture?.pixels[0], 255);
  assert.equal(capture.picture(0)?.picture.pixels[0], 0);
  assert.doesNotMatch(JSON.stringify(result.labels), /Not a label|Not a hint|path|identifier|StaticText/);
  assert.doesNotMatch(JSON.stringify(capture.getSnapshot()), /CAFE|Total|완료|pixel/);
  assert.doesNotMatch(flowFile('Example', '', capture.selection().steps, '').yaml, /CAFE|Total|완료|picture/);
  assert.equal(capture.afterTap(1), undefined);
});

test('expiring tap pictures removes unchosen labels but never drops an authored check', () => {
  for (const checked of [false, true]) {
    const capture = recorded();
    if (checked) assert.ok(capture.setLabelChecks(0, ['완료']));
    capture.setPaused(false);
    for (let index = 2; index <= PICTURE_WINDOW; index++) capture.receive({ deviceId: 'test', action: 'back' }, display, index);
    capture.setPaused(true);
    assert.equal(capture.picture(0), undefined);
    if (checked) {
      assert.deepEqual(capture.afterTap(0), { checks: [{ visible: { exact: true, label: '완료' } }], labels: [] });
      assert.equal(capture.setLabelChecks(0, ['CAFE']), false);
      assert.deepEqual(capture.selection().steps[1], { visible: { exact: true, label: '완료' } });
      assert.ok(capture.setLabelChecks(0, []));
    }
    assert.equal(capture.afterTap(0), undefined);
    assert.equal(capture.selection().steps[1], 'back');
  }
});

test('accepting a verified switch proposal keeps selected labels independent and editable', () => {
  const sample = (checked: boolean) => tree(
    { ...row('Sound'), role: 'Switch', identifier: 'sound', enabled: true, checked },
    { ...row('Saved', 180), path: '0.2' });
  const before = sample(false);
  const after = sample(true);
  const capture = new FlowCapture(true);
  capture.matchNext(matchTargets(before, display), 0);
  const frame = picture();
  capture.preparePicture(before, size, frame, 10);
  capture.receive(touch('began'), display, 100, frame);
  capture.receive(touch('ended'), display, 150);
  capture.preparePicture(after, size, picture(255), 650);
  const press = capture.getSnapshot().steps[0];
  assert.ok(isPress(press));
  const change = transition('sound', effectSample(before)!, effectSample(after)!, effectSample(after)!, 2000);
  capture.observedSwitch(press, change, 150);
  capture.setPaused(true);
  assert.ok(capture.setLabelChecks(0, ['Saved']));
  assert.equal(capture.matchedSwitch(press, change, 'verified'), true);
  capture.applySwitch(0, press, true);
  assert.deepEqual(capture.selection().steps, [{ turn_on: { id: 'sound' } }, { visible: { label: 'Saved', exact: true } }]);
  assert.doesNotMatch(flowFile('Sound', '', capture.selection().steps, '').yaml, /Not a label|Not a hint|identity/);
  assert.ok(capture.setLabelChecks(0, []));
  assert.deepEqual(capture.selection().steps, [{ turn_on: { id: 'sound' } }]);
});

test('suggestions share their first screen with the picker, never a late or cancelled result', async () => {
  for (const cancel of [true, false]) {
    let active = true;
    let reads = 0;
    const pictures: ElementTree[] = [];
    const first = tree(row('First'));
    const later = tree(row('Later'));
    await observeChanges(effectSample(tree(row('Before')))!, async () => {
      if (cancel) active = false;
      return ++reads === 1 ? first : later;
    }, () => active, async () => {}, sample => pictures.push(sample));
    assert.equal(reads, cancel ? 1 : 2);
    assert.deepEqual(pictures, cancel ? [] : [first]);
  }
});

test('omit hidden, masked and credential-like labels; keep totals, dates and non-Latin text for explicit choice', () => {
  const filtered = ['', ' ', '\t', 'a\u0000b', 'safe\u202ehidden', '***', '••••••', '123456', '9123', '2211 3300 4400 5500',
    'user@example.com', 'https://example.com', 'Bearer demo', 'My password: sample', 'PIN 4321', 'API key = sample', '${SECRET}', 'abc'.repeat(10)];
  const accepted = ['3', 'Items: 20', '£12.95', 'Cà phê', '결제', '02:40 PM', 'Dec 14, 2026', '2026-12-14'];
  const source = tree(...filtered.map(text => row(text)), ...accepted.map(text => row(text)),
    row('Below', 401), row('Status', -15),
    { ...row('Zero'), frame: { x: 0, y: 0, width: 0, height: 0 } }, { ...row('Invalid'), frame: undefined });
  assert.deepEqual(pickLabels(source, size, picture())?.map(item => item.label), accepted);
  assert.equal(labelKey('Café'), labelKey('CAFE'));
  assert.equal(pickLabels(tree(...Array.from({ length: 200 }, (_, index) => row(`Item ${index}`))), size, picture())?.length, 128);
});

test('partial trees, input fields, keyboards and protected descendants invalidate the entire sample', () => {
  const source = tree(row('Visible'));
  for (const invalid of [{ ...source, omitted: 1 }, { ...source, screen: { width: 400, height: 200 } }, tree(),
    tree(row('Visible'), { ...row('Hidden'), identifier: 'account.otp', children: [row('Child')] }),
    ...[{ role: 'EditText' }, { role: 'XCUIElementTypeKeyboard' }, { traits: ['secure'] }, { secure: true }, { identifier: 'accessToken' }]
      .map(kind => tree(row('Visible'), { ...row('Container'), children: [{ ...row('Secret'), ...kind }] }))]) {
    assert.equal(pickLabels(invalid, size, picture()), null);
    const capture = new FlowCapture(true);
    tap(capture);
    capture.preparePicture(invalid, size, picture(), 700);
    assert.equal(capture.afterTap(0), undefined);
  }
});

test('picture hit testing clips scrolling children, prefers a smaller element, and accounts for both letterbox directions', () => {
  const source = tree({ ...row('Cart'), role: 'ScrollView', frame: { x: 20, y: 40, width: 160, height: 180 },
    children: [row('Total', 100), row('Cut', 190), row('Outside', 210)] });
  const frame = picture();
  const labels = pickLabels(source, size, frame)!;
  assert.deepEqual(labels.map(item => item.label), ['Cart', 'Total', 'Cut']);
  assert.deepEqual(labels[2].frame, { x: 10, y: 95, width: 80, height: 15 });
  assert.equal(labelAt(labels, 50, 60), 1);
  assert.equal(labelAt(labels, 50, 80), 0);
  assert.equal(labelAt(labels, 50, 110), -1);
  assert.equal(labelAt(labels, 90, 105), -1);
  assert.deepEqual(picturePoint(frame, { x: 100, y: 200, width: 480, height: 300 }, 340, 290), [50, 60]);
  assert.deepEqual(picturePoint(frame, { x: 10, y: 10, width: 100, height: 400 }, 60, 170), [50, 60]);
  assert.equal(labelAt(labels, ...picturePoint(frame, { x: 0, y: 0, width: 600, height: 200 }, 30, 50)), -1);
});

test('date and clock warnings do not prohibit a deliberate check or misclassify currency', () => {
  for (const label of ['19:42', '7 PM', '2026/12/14', '14.12.26', '12월 14일', 'Tuesday, Dec 8', 'Today', '5 minutes ago']) {
    assert.ok(timeOrDate(label), label);
  }
  for (const label of ['Total: $32.40', '3 items', 'Delivery', 'Janet']) assert.equal(timeOrDate(label), false, label);
  const result = { picture: picture(), labels: [row('19:42'), row('Café'), row('CAFE')].map(item => ({ label: item.label!, frame: item.frame! })), checks: [] };
  assert.deepEqual(labelChecks(result, ['19:42'], true), [{ visible: { label: '19:42', exact: true } }]);
  assert.equal(labelChecks(result, ['CAFE', 'Café'], true), null);
  assert.equal(labelChecks(result, ['19:42'], false), null);
});

test('a result must belong to a completed tap and is discarded if late, interrupted, private, refused or already sampled', () => {
  for (const event of ['pause', 'private', 'refused', 'change', 'another', 'late', 'old', 'missing', 'long']) {
    const capture = new FlowCapture(true);
    if (event === 'long') {
      capture.receive(touch('began'), display, 0);
      capture.receive(touch('ended'), display, 600);
    } else tap(capture);
    if (event === 'pause') { capture.setPaused(true); capture.setPaused(false); }
    if (event === 'private') capture.receive({ deviceId: 'test', action: 'private' }, display, 260);
    if (event === 'refused') capture.refused();
    if (event === 'change') capture.screenChanged();
    if (event === 'another') capture.receive(touch('began'), display, 260);
    if (event === 'missing') capture.preparePicture(tree(row('First')), size, null, 260);
    capture.preparePicture(tree(row('Ignored')), size, picture(20), event === 'old' ? 10 : event === 'late' ? 2700 : 630);
    assert.equal(capture.afterTap(0), undefined, event);
  }
  const capture = new FlowCapture(true);
  capture.receive(touch('began'), display, 100);
  capture.receive(touch('ended'), display, 200);
  capture.preparePicture(tree(row('First')), size, picture(), 650);
  capture.preparePicture(tree(row('Newer')), size, picture(), 1300);
  assert.equal(capture.afterTap(0)?.labels[0].label, 'First');
  assert.equal(capture.afterTap(0)?.labels[0].previous, undefined);
});

test('only chosen labels enter YAML and replay, in order, following the tap and before the next action', () => {
  const capture = recorded();
  const draft = capture.getSnapshot().steps;
  assert.equal(capture.setLabelChecks(0, ['unknown']), false);
  assert.equal(capture.setLabelChecks(1, ['완료']), false);
  assert.equal(capture.setLabelChecks(0, ['완료', '완료']), false);
  assert.equal(capture.getSnapshot().steps, draft);
  assert.ok(capture.setLabelChecks(0, ['완료', 'Total: $123.45']));
  assert.notEqual(capture.getSnapshot().steps, draft);
  const edited = capture.getSnapshot().steps;
  assert.ok(capture.setLabelChecks(0, ['완료', 'Total: $123.45']));
  assert.equal(capture.getSnapshot().steps, edited);
  const selection = capture.selection();
  assert.deepEqual(selection.steps, [draft[0], { visible: { label: '완료', exact: true } }, { visible: { label: 'Total: $123.45', exact: true } }, 'back']);
  assert.deepEqual(selection.positions, [0, 0, 0, 1]);
  const file = flowFile('Check', '', selection.steps, 'com.example.App', true);
  assert.deepEqual(file.yaml.split('\n').filter(line => line.startsWith('  - ')).map(line => JSON.parse(line.slice(4))),
    flowSteps(selection.steps, 'com.example.App', true));
  assert.doesNotMatch(file.yaml, /CAFE|picture|frame|previous|candidate/);
  assert.ok(capture.setLabelChecks(0, []));
  assert.deepEqual(capture.selection().steps, draft);
});

test('checks follow selector edits and range changes, disappear with the parent and respect startup capacity', () => {
  const capture = recorded();
  capture.setLabelChecks(0, ['완료']);
  capture.editPress(0, { id: 'continue' });
  capture.splice(0, 0, 'settle');
  assert.deepEqual(capture.selection().steps, ['settle', { tap: { id: 'continue' } }, { visible: { label: '완료', exact: true } }, 'back']);
  capture.splice(0, 1);
  capture.splice(2, 0, ...Array(STEP_LIMIT - 5).fill('back'));
  assert.equal(capture.setLabelChecks(0, ['완료', 'CAFE'], 2), false);
  assert.ok(capture.setLabelChecks(0, ['완료', 'CAFE'], 1));
  assert.equal(capture.selection().steps.length, STEP_LIMIT - 1);
  capture.splice(0, 1);
  assert.equal(capture.afterTap(0), undefined);
  assert.ok(capture.selection().steps.every(action => action === 'back'));
});

test('private input while paused permits removing, never adding or swapping, a previously chosen check', () => {
  const capture = recorded();
  capture.setLabelChecks(0, ['완료']);
  const steps = capture.getSnapshot().steps;
  const access: boolean[] = [];
  const unsubscribe = capture.subscribe(() => access.push(capture.canObserve));
  capture.receive({ deviceId: 'other', action: 'private' }, display, 2050);
  assert.deepEqual(access, []);
  capture.receive({ deviceId: 'test', action: 'private' }, display, 2100);
  capture.receive({ deviceId: 'test', action: 'private' }, display, 2200);
  unsubscribe();
  assert.deepEqual(access, [false]);
  assert.equal(capture.getSnapshot().steps, steps);
  assert.equal(capture.setLabelChecks(0, ['CAFE']), false);
  assert.equal(capture.setLabelChecks(0, ['완료', 'CAFE']), false);
  assert.ok(capture.setLabelChecks(0, []));
  assert.equal(capture.setLabelChecks(0, ['완료']), false);
});

test('Match compares the original tap once, Verify never compares, and a failed exact check stops before the following step', async () => {
  for (const mode of ['match', 'verify'] as const) {
    const capture = recorded();
    capture.setLabelChecks(0, ['완료']);
    const selection = capture.selection();
    const steps = flowSteps(selection.steps, 'com.example.App');
    const actions: unknown[] = [];
    const events: Progress[] = [];
    let comparisons = 0;
    const outcome = await replayFlow({ mode, steps, screen: () => display, inputs: new Map(), observe: false,
      signal: new AbortController().signal, wait: async () => {}, progress: event => events.push(event),
      pictures: { capture, frame: () => null, decide: async () => { comparisons++; return true; } },
      connection: { request: async build => {
        const call = build(1) as { tool: string; argumentsJson: string };
        const args = JSON.parse(call.argumentsJson);
        if (args.mode === mode) actions.push(args.step);
        const value = call.tool === 'describe_ui' ? tree(row('Continue')) : args.mode === 'check' ? { status: 'ready' }
          : { status: args.step.visible ? 'failed' : 'passed', elapsed_ms: 20, evidence: { reach: 'verified' } };
        return { type: 'tool', text: JSON.stringify(value), isError: false, truncated: false };
      } },
    });
    assert.equal(comparisons, mode === 'match' ? 1 : 0);
    assert.equal(outcome, 'failed');
    assert.deepEqual(actions, steps.slice(0, 3));
    assert.equal(selection.positions[events.at(-1)!.index - 1], 0);
  }
});

test('a disappeared label yields an absent check and retains a distinct outline when selected', () => {
  const capture = recorded();
  const result = capture.afterTap(0)!;
  assert.deepEqual(result.missing?.map(row => row.label), ['Continue']);
  const frame = result.missing![0].frame;
  const [check, border, selection] = labelOutlines([frame], frame);
  assert.deepEqual(check.frame, frame);
  assert.deepEqual(border.frame, selection.frame);
  assert.notEqual(check.color, selection.color);
  assert.ok(selection.frame.x < check.frame.x && selection.frame.width > check.frame.width);
  assert.ok(!capture.setLabelChecks(0, ['Café']));
  assert.ok(capture.setLabelChecks(0, ['Continue', '완료']));
  assert.deepEqual(capture.selection().steps.slice(1, 3), [
    { absent: { label: 'Continue', exact: true } }, { visible: { label: '완료', exact: true } },
  ]);
  assert.match(flowFile('Gone', '', capture.selection().steps, '').yaml, /"absent":\{"label":"Continue"/);
  capture.refused();
  assert.ok(capture.setLabelChecks(0, ['Continue']));
  assert.deepEqual(capture.selection().steps[1], { absent: { label: 'Continue', exact: true } });
  assert.ok(!capture.setLabelChecks(0, ['완료']));
});

test('a label still in the tree cannot be marked gone when it moves outside the picture picker', () => {
  for (const title of [row('CONTINUE', -10), { ...row('Continue'), frame: undefined },
    { ...row('Settings'), children: [row('Continue', 500)] }]) {
    const capture = new FlowCapture(true);
    tap(capture);
    capture.preparePicture(tree(title), size, picture(), 600);
    capture.setPaused(true);
    const result = capture.afterTap(0)!;
    assert.deepEqual(result.missing?.map(item => item.label), ['Café']);
    assert.ok(!capture.setLabelChecks(0, ['Continue']));
    assert.ok(capture.setLabelChecks(0, ['Café']));
  }
});

test('a full picture picker still distinguishes absent labels from those beyond the limit', () => {
  const capture = new FlowCapture(true);
  tap(capture);
  const rows = Array.from({ length: 128 }, (_, index) => row('Item ' + index));
  capture.preparePicture(tree(...rows, row('Continue')), size, picture(), 600);
  capture.setPaused(true);
  assert.equal(capture.afterTap(0)?.labels.length, 128);
  assert.deepEqual(capture.afterTap(0)?.missing?.map(item => item.label), ['Café']);
  assert.ok(!capture.setLabelChecks(0, ['Continue']));
});
