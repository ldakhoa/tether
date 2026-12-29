import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FlowCapture, HISTORY_LIMIT, flowFile, flowSteps } from '../../Web/src/lib/flowCapture.ts';
import type { CaptureScreen, FlowInput } from '../../Web/src/lib/flowCapture.ts';
import type { Picture } from '../../Web/src/lib/flowPictures.ts';
import { movingList, scrollCandidate, scrollSample, watchScroll } from '../../Web/src/lib/flowTaps.ts';
import type { ElementTree, Rect } from '../../Web/src/types.ts';

const screen: CaptureScreen = { deviceId: 'phone', streamId: 1, orientation: 'portrait', pointWidth: 400, pointHeight: 800 };
const bounds = { x: 0, y: 0.1, width: 1, height: 0.8 };
const swipe = { from: [0.5, 0.7], to: [0.5, 0.25], duration_ms: 180 } as const;
const picture = (value = 0): Picture => ({ width: 40, height: 80, status: 10, pixels: new Uint8ClampedArray(40 * 80 * 4).fill(value) });
const touch = (phase: 'began' | 'ended' | 'cancelled', horizontal = 0.5, vertical = 0.5): FlowInput => ({ deviceId: 'phone',
  touches: [{ finger: 0, phase, x: horizontal, y: vertical }] });
function tap(capture: FlowCapture, start: number, options: { frame?: Picture | null; horizontal?: number; vertical?: number;
  id?: string; moving?: Rect; display?: CaptureScreen; duration?: number } = {}) {
  const { horizontal, vertical, frame = picture(), moving, display = screen, duration = 50 } = options;
  if (options.id) capture.matchNext([{ frame: bounds, id: options.id }]);
  capture.receive(touch('began', horizontal, vertical), display, start, frame ?? undefined, moving);
  capture.receive(touch('ended', horizontal, vertical), display, start + duration);
}
function scroll(capture: FlowCapture, duration = 180) {
  capture.receive(touch('began', 0.5, 0.7), screen, 0, picture());
  capture.receive(touch('ended', 0.5, 0.25), screen, duration);
}
function repeats() {
  const capture = new FlowCapture(true);
  tap(capture, 0);
  tap(capture, 900);
  capture.setPaused(true);
  return capture;
}

test('rolling past the history limit keeps new and existing tap pairs attached to the right pictures', () => {
  const capture = new FlowCapture(true);
  capture.edit(Array(HISTORY_LIMIT - 1).fill('back'));
  tap(capture, 0);
  tap(capture, 900);
  tap(capture, 3000, { horizontal: 0.25, frame: picture(255) });
  assert.equal(capture.getSnapshot().dropped, 2);
  capture.chooseTaps(new Map([[HISTORY_LIMIT - 3, false]]));
  assert.deepEqual(capture.selection().excluded, [HISTORY_LIMIT - 3]);
  capture.splice(0, HISTORY_LIMIT - 3);
  assert.deepEqual(capture.selection().positions, [1, 2]);
  assert.equal(capture.picture(0)?.picture.pixels[0], 0);
  assert.equal(capture.picture(2)?.picture.pixels[0], 255);
  capture.splice(1, 1);
  assert.deepEqual(capture.selection().positions, [0, 1]);
});

test('repeated taps enter replay and YAML in order until the user explicitly skips one', () => {
  const capture = repeats();
  const raw = capture.getSnapshot().steps;
  assert.equal(raw.length, 2);
  assert.deepEqual(capture.tapDecision(0), { reason: 'repeat', kept: true });
  assert.deepEqual(capture.selection().positions, [0, 1]);
  assert.equal(flowFile('Repeat', '', capture.selection().steps, '').count, 2);
  capture.chooseTaps(new Map([[0, false]]));
  assert.deepEqual(capture.selection().positions, [1]);
  assert.equal(capture.selection().steps[0], raw[1]);
  const projected = capture.selection().steps;
  const file = flowFile('Retry', '', projected, 'com.example.App', true);
  assert.equal(file.count, 3);
  assert.deepEqual(file.yaml.split('\n').filter(line => line.startsWith('  - ')).map(line => JSON.parse(line.slice(4))),
    flowSteps(projected, 'com.example.App', true));
  assert.doesNotMatch(file.yaml, /repeat|skip|picture|moving/);
  capture.chooseTaps(new Map([[0, true]]));
  assert.notEqual(capture.getSnapshot().steps, raw);
  assert.deepEqual(capture.selection().positions, [0, 1]);
  assert.ok(capture.picture(0));
  const kept = capture.getSnapshot().steps;
  capture.chooseTaps(new Map([[0, true], [1, false], [99, false]]));
  assert.equal(capture.getSnapshot().steps, kept);
  capture.chooseTaps(new Map([[0, false]]));
  assert.deepEqual(capture.selection().excluded, [0]);
});

test('repeated unique controls are recognized but different IDs, different sizes, mixed targets and long presses stay in', () => {
  const capture = new FlowCapture(false);
  tap(capture, 0, { id: 'save' });
  tap(capture, 700, { id: 'save', horizontal: 0.7 });
  assert.deepEqual(capture.tapDecision(0), { reason: 'repeat', kept: true });
  assert.deepEqual(capture.selection().excluded, []);
  for (const second of [{ id: 'cancel' }, {}, { id: 'save', duration: 500 }, { id: 'save', display: { ...screen, pointHeight: 810 } }]) {
    const trial = new FlowCapture(true);
    tap(trial, 0, { id: 'save' });
    tap(trial, 800, second);
    assert.deepEqual(trial.selection().positions, [0, 1]);
  }
});

test('missing or different pictures, distant taps and slow retries do not provide enough evidence', () => {
  for (const [start, options] of [[800, { frame: null }], [800, { frame: picture(190) }], [800, { horizontal: 0.53 }],
    [800, { vertical: 0.515 }], [1851, {}], [30, {}]] as const) {
    const trial = new FlowCapture(true);
    tap(trial, 0);
    tap(trial, start, options);
    assert.deepEqual(trial.selection().positions, [0, 1]);
  }
  const trial = new FlowCapture(true);
  tap(trial, 0, { frame: null });
  tap(trial, 650);
  assert.deepEqual(trial.selection().positions, [0, 1]);
});

test('the second half of a double tap always replays, even if followed by another retry, and is fragile only on mismatch', async () => {
  const capture = new FlowCapture(true);
  tap(capture, 0);
  tap(capture, 400);
  tap(capture, 1100);
  assert.deepEqual(capture.selection().positions, [0, 1, 2]);
  assert.equal(capture.fragile(1), false);
  const partial = picture();
  partial.pixels.fill(255, 2100, 2200);
  assert.ok(await capture.checks.check(1, capture.picture(1)!, async () => partial, async () => true, () => true, async () => {}));
  assert.equal(capture.checks.fragile(1), false);
  assert.equal(capture.fragile(1), true);
  capture.forgetObservations();
  assert.equal(capture.fragile(1), false);
});

test('pause, cancellation, display changes, private input and refusals sever the relationship between adjacent taps', () => {
  for (const interrupt of ['pause', 'cancel', 'display', 'private', 'refuse', 'omission']) {
    const trial = new FlowCapture(true);
    tap(trial, 0);
    if (interrupt === 'pause') { trial.setPaused(true); trial.setPaused(false); }
    if (interrupt === 'cancel') {
      trial.receive(touch('began'), screen, 120);
      trial.receive(touch('cancelled'), screen, 130);
    }
    if (interrupt === 'display') trial.screenChanged();
    if (interrupt === 'private') trial.receive({ deviceId: 'phone', action: 'private' }, screen, 200);
    if (interrupt === 'refuse') trial.refused();
    if (interrupt === 'omission') trial.receive({ deviceId: 'phone', action: 'unsupported' }, screen, 200);
    tap(trial, 650);
    assert.deepEqual(trial.selection().excluded, []);
  }
});

test('only the first tap inside a moving list after a fast swipe is skipped; a tap just before typing is always retained', () => {
  const capture = new FlowCapture(true);
  scroll(capture);
  tap(capture, 500, { moving: bounds, frame: null });
  assert.deepEqual(capture.tapDecision(1), { reason: 'scroll', kept: false });
  assert.equal(capture.tapDecision(1, 1), undefined);
  capture.receive({ deviceId: 'phone', action: 'private' }, screen, 600);
  assert.deepEqual(capture.selection().positions, [0, 1, 2]);
  for (const [duration, start, options] of [[300, 500, { moving: bounds }], [180, 1200, { moving: bounds }],
    [180, 500, { moving: bounds, vertical: 0.95 }], [180, 500, {}], [180, 500, { moving: bounds, duration: 500 }]] as const) {
    const trial = new FlowCapture(true);
    scroll(trial, duration);
    tap(trial, start, options);
    assert.deepEqual(trial.selection().positions, [0, 1]);
  }
});

test('trimming, inserting a check and deleting a supporting gesture cannot attach omissions to unrelated actions', () => {
  const capture = repeats();
  capture.chooseTaps(new Map([[0, false]]));
  assert.equal(capture.tapDecision(0, 0, 1), undefined);
  capture.splice(0, 0, 'back');
  assert.deepEqual(capture.selection().excluded, [1]);
  capture.splice(2, 0, { visible: { id: 'saved' } });
  assert.deepEqual(capture.selection().excluded, []);
  capture.splice(2, 1);
  assert.deepEqual(capture.selection().excluded, []);
  const cut = repeats();
  cut.splice(1, 1);
  assert.deepEqual(cut.selection().positions, [0]);
  const list = new FlowCapture(true);
  scroll(list);
  tap(list, 500, { moving: bounds });
  list.splice(0, 1);
  assert.deepEqual(list.selection().positions, [0]);
  const edited = repeats();
  edited.editPress(0, { changes: [{ list: 'appear', item: { id: 'saved' } }] });
  assert.deepEqual(edited.selection().positions, [0, 1]);
  edited.edit(['back', 'back']);
  assert.deepEqual(edited.selection().excluded, []);
});

test('putting back a tap that produces a change during Match protects it from later automatic omission', () => {
  const capture = repeats();
  capture.chooseTaps(new Map([[0, true]]));
  const first = capture.getSnapshot().steps[0];
  assert.ok(typeof first === 'object' && 'tap' in first);
  capture.observeMatch(first, []);
  assert.equal(capture.tapDecision(0)?.kept, true);
  capture.observeMatch(first, [{ list: 'appear', item: { id: 'saved' } }]);
  assert.equal(capture.tapDecision(0), undefined);
  capture.chooseTaps(new Map([[0, false]]));
  assert.deepEqual(capture.selection().positions, [0, 1]);
});

function listTree(offset: number): ElementTree {
  return { screen: { width: 400, height: 800 }, omitted: 0, root: { path: '0', role: 'Application', children: [{
    path: '0.1', role: 'XCUIElementTypeTable', frame: { x: 0, y: 80, width: 400, height: 640 },
    children: [0, 1, 2].map(index => ({ path: `0.1.${index}`, role: 'Cell', identifier: `row${index}`, label: 'Private content',
      frame: { x: 20, y: 240 + index * 60 + offset, width: 350, height: 50 }, children: [] })),
  }] } };
}
const scrollGesture = { ...swipe, from: [...swipe.from] as [number, number], to: [...swipe.to] as [number, number] };
const sample = (tree: ElementTree) => scrollSample(tree, [400, 800], scrollGesture.from);

test('only a newly visible row in the same moving list can replace a vertical swipe', () => {
  const size: [number, number] = [400, 800];
  const source = listTree(0);
  const after = listTree(-35);
  const list = after.root.children[0];
  const target = { path: '0.1.4', role: 'Cell', identifier: 'next', children: [],
    frame: { x: 20, y: 540, width: 350, height: 50 } };
  list.children.push(target);
  const candidate = scrollCandidate(scrollGesture, size, source)!;
  assert.deepEqual(candidate(after, 'next'), { scroll: { direction: 'down', until: { id: 'next', within: 10 } } });
  assert.equal(candidate(after, 'row1'), undefined);
  assert.equal(candidate(after, 'other'), undefined);
  assert.equal(candidate({ ...after, omitted: 1 }, 'next'), undefined);
  assert.equal(scrollCandidate({ ...scrollGesture, to: [0.95, 0.6] }, size, source), undefined);
  assert.equal(scrollCandidate({ ...scrollGesture, to: [0.5, 0.67] }, size, source), undefined);
  assert.equal(scrollCandidate(scrollGesture, [200, 400], source), undefined);
  const unnamed = listTree(0);
  for (const cell of unnamed.root.children[0].children) delete cell.identifier;
  assert.equal(scrollCandidate(scrollGesture, size, unnamed), undefined);
  const repeated = listTree(0);
  repeated.root.children[0].children.push(target, { ...target, path: '0.1.5' });
  assert.equal(scrollCandidate(scrollGesture, size, repeated)!(after, 'next'), undefined);
  assert.equal(scrollCandidate(scrollGesture, size, listTree(-35))!(after, 'next'), undefined);
  const reverse = { ...scrollGesture, from: scrollGesture.to, to: scrollGesture.from };
  assert.equal(scrollCandidate(reverse, size, source)!(after, 'next'), undefined);
  assert.equal(scrollCandidate(reverse, size, listTree(-85))!(after, 'next')?.scroll.direction, 'up');
  target.frame.y = 699;
  assert.equal(candidate(after, 'next'), undefined);
  target.frame.y = 540;
  list.children.push({ ...target, path: '0.1.5' });
  assert.equal(candidate(after, 'next'), undefined);
  source.root.children[0].frame!.height = 400;
  assert.equal(scrollCandidate(scrollGesture, size, source), undefined);
});

test('accepted list scrolls keep their picture and revert if the destination changes or leaves the range', () => {
  for (const change of ['restore', 'delete', 'retarget', 'insert']) {
    const draft = new FlowCapture(true);
    scroll(draft);
    tap(draft, 750, { id: 'next' });
    draft.setPaused(true);
    const before = draft.selection();
    const proposed = { scroll: { direction: 'down', until: { id: 'next', within: 10 } } } as const;
    draft.setListScroll(0, proposed);
    assert.deepEqual(draft.selection().steps, [proposed, before.steps[1]]);
    assert.ok(draft.picture(0));
    const { yaml } = flowFile('List', '', draft.selection().steps, '');
    assert.match(yaml, /"scroll":/);
    assert.doesNotMatch(yaml, /viewport|swipe|duration_ms/);
    if (change === 'restore') draft.setListScroll(0);
    if (change === 'delete') draft.splice(1, 1);
    if (change === 'retarget') draft.editPress(1, { id: 'other' });
    if (change === 'insert') draft.splice(1, 0, 'settle');
    assert.equal(draft.selection().steps[0], before.steps[0]);
  }
});

test('scroll evidence needs matching list geometry and at least two separated rows moving together in the swipe direction', () => {
  const first = sample(listTree(0))!;
  assert.deepEqual(movingList(first, sample(listTree(-35))!, scrollGesture), bounds);
  assert.equal(movingList(first, sample(listTree(0))!, scrollGesture), undefined);
  assert.equal(movingList(first, sample(listTree(-3))!, scrollGesture), undefined);
  assert.equal(movingList(first, sample(listTree(30))!, scrollGesture), undefined);
  const uneven = listTree(-25);
  uneven.root.children[0].children[0].frame!.y += 5;
  uneven.root.children[0].children[1].frame!.y += 10;
  assert.equal(movingList(first, sample(uneven)!, scrollGesture), undefined);
  const shifted = listTree(-20);
  shifted.root.children[0].frame!.x += 3;
  assert.equal(movingList(first, sample(shifted)!, scrollGesture), undefined);
  const ambiguous = listTree(-20);
  for (const child of ambiguous.root.children[0].children) child.identifier = 'duplicate';
  assert.equal(sample(ambiguous), null);
  const field = listTree(-20);
  field.root.children[0].children[1].role = 'TextField';
  assert.equal(sample(field), null);
  assert.equal(sample({ ...listTree(-20), omitted: 1 }), null);
  assert.equal(scrollSample(listTree(-20), [400, 800], [0.5, 0.95]), null);
  assert.doesNotMatch(JSON.stringify([...first.rows]), /Private content/);
});

test('scroll observations expire on stabilization, stop on an input field and ignore reads completed after cancellation', async () => {
  let reads = 0;
  const seen: (Rect | undefined)[] = [];
  await watchScroll(scrollGesture, [400, 800], async () => {
    const tree = listTree(++reads === 1 ? 0 : -20);
    if (reads === 4) tree.root.children[0].children[0].role = 'Keyboard';
    return tree;
  }, () => true, area => seen.push(area), async () => {});
  assert.deepEqual(seen, [undefined, bounds, undefined, undefined]);
  assert.equal(reads, 4);
  let live = true;
  await watchScroll(scrollGesture, [400, 800], async () => { live = false; return listTree(0); },
    () => live, () => assert.fail('stale sample'), async () => {});
});

for (const [width, height] of [[400, 800], [800, 400]]) {
  test('a slanted swipe at ' + width + '×' + height + ' becomes a scroll only for a newly visible row in the moving list', () => {
    function sampleAt(offset: number) {
      const tree = listTree(0);
      tree.screen = { width, height };
      const list = tree.root.children[0];
      list.frame = { x: 0, y: height * 0.1, width, height: height * 0.8 };
      list.children.forEach((row, index) => {
        row.frame = { x: 12, y: height * 0.3 + 40 * index + offset, width: width - 24, height: 32 };
      });
      return tree;
    }
    const size: [number, number] = [width, height];
    const before = sampleAt(0);
    const after = sampleAt(-24);
    after.root.children[0].children.push({ path: '0.1.4', role: 'Cell', identifier: 'next', children: [],
      frame: { x: 12, y: height * 0.72, width: width - 24, height: 32 } });
    const candidate = scrollCandidate({ ...scrollGesture, from: [0.44, 0.72], to: [0.55, 0.28] }, size, before);
    assert.ok(candidate);
    assert.deepEqual(candidate(after, 'next'), { scroll: { direction: 'down', until: { id: 'next', within: 10 } } });
    assert.equal(candidate(after, 'row1'), undefined);
    assert.equal(scrollCandidate({ ...scrollGesture, from: [0.1, 0.72], to: [0.9, 0.28] }, size, before), undefined);
  });
}
