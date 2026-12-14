import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FlowCapture, flowFile } from '../../Web/src/lib/flowCapture.ts';
import type { Action, CaptureScreen, FlowInput } from '../../Web/src/lib/flowCapture.ts';
import { PICTURE_BUDGET, PICTURE_WINDOW, PictureChecks, canTakePicture, comparePictures, samePicture, skipPicture, takePicture } from '../../Web/src/lib/flowPictures.ts';
import type { Mismatch, Picture } from '../../Web/src/lib/flowPictures.ts';
import type { ElementTree, TreeElement } from '../../Web/src/types.ts';

const screen: CaptureScreen = { deviceId: 'phone', streamId: 1, orientation: 'portrait', pointWidth: 100, pointHeight: 200 };
const button: TreeElement = { path: '0.0', role: 'Button', children: [] };
const tree = (element: TreeElement): ElementTree => ({ screen: { width: 100, height: 200 }, omitted: 0, root: { path: '0', children: [element] } });
const point = (phase: 'began' | 'ended' | 'cancelled', horizontal = 0.2): FlowInput => ({ deviceId: 'phone',
  touches: [{ finger: 0, phase, x: horizontal, y: 0.4 }] });
const back: FlowInput = { deviceId: 'phone', action: 'back' };
const picture = (value = 0, width = 40, height = 80, status = 10): Picture => ({ width, height, status,
  pixels: new Uint8ClampedArray(width * height * 4).fill(value) });
const paint = (frame: Picture, left: number, top: number, width: number, height: number) => {
  for (let row = top; row < top + height; row++) {
    const start = (row * frame.width + left) * 4;
    frame.pixels.fill(255, start, start + width * 4);
  }
  return frame;
};
const active = () => true;
const wait = async () => {};

test('only complete, current trees without keys, editable fields or secret identifiers allow a picture', () => {
  assert.ok(canTakePicture(tree(button), [100, 200]));
  assert.equal(canTakePicture(tree(button), [200, 100]), false);
  assert.equal(canTakePicture({ ...tree(button), omitted: 1 }, [100, 200]), false);
  assert.equal(canTakePicture({ ...tree(button), root: button }, [100, 200]), false);
  for (const unsafe of [{ role: 'XCUIElementTypeKeyboard' }, { role: 'AXKey' }, { role: 'EditText' }, { traits: ['secure'] },
    { role: 'Text Field' }, { identifier: 'secret-code' }, { role: 'Password' }, { identifier: 'userToken' }]) {
    assert.equal(canTakePicture(tree({ ...button, children: [{ ...button, ...unsafe }] }), [100, 200]), false);
  }
});

test('a missing or stretched stream is rejected without allocating a canvas', () => {
  assert.equal(takePicture(() => null, screen, [100, 200]), null);
  assert.equal(takePicture(() => ({ width: 200, height: 100 }) as HTMLCanvasElement, screen, [100, 200]), null);
});

test('pictures follow the start of a gesture, not its end, and never enter the step, snapshot or YAML', () => {
  const capture = new FlowCapture(true);
  const start = picture();
  capture.receive(point('began'), screen, 1, start);
  capture.receive(point('ended', 0.8), screen, 501, picture(255));
  assert.deepEqual(capture.picture(0), { picture: start, from: [0.2, 0.4], to: [0.8, 0.4] });
  capture.receive(point('began'), screen, 900, start);
  capture.receive(point('cancelled'), screen, 901);
  capture.receive(back, screen, 902);
  assert.equal(capture.picture(1), undefined);
  capture.receive(point('began'), screen, 1000, start);
  capture.receive(point('ended'), screen, 1010);
  capture.editPress(2, { id: 'save' });
  assert.deepEqual(capture.picture(2)?.from, [0.2, 0.4]);
  assert.equal(capture.picture(2)?.picture, start);
  const state = capture.getSnapshot();
  assert.doesNotMatch(JSON.stringify(state), /picture|pixels/);
  assert.doesNotMatch(flowFile('Test', '', state.steps, '').yaml, /picture|pixels|"tap":\[/);
});

test('range edits keep repeated steps distinct and release removed pictures; arbitrary replacement drops metadata', () => {
  const capture = new FlowCapture(false);
  const frames = [picture(10), picture(20), picture(30), picture(40)];
  frames.forEach((frame, index) => capture.receive(back, screen, index, frame));
  capture.splice(1, 1);
  capture.splice(0, 1);
  capture.splice(1, 0, { visible: { id: 'ok' } });
  capture.splice(-1, 3);
  assert.deepEqual(capture.getSnapshot().steps, ['back', { visible: { id: 'ok' } }, 'back']);
  assert.equal(capture.picture(0)?.picture, frames[2]);
  assert.equal(capture.picture(1), undefined);
  assert.equal(capture.picture(2)?.picture, frames[3]);
  capture.splice(2, 1);
  assert.equal(capture.pictureCount, 1);
  capture.edit(['back']);
  assert.equal(capture.pictureCount, 0);
});

test('a full picture budget retains the newest frames without losing actions', () => {
  const capture = new FlowCapture(false);
  const large = picture(0, 216, 216);
  const count = Math.floor(PICTURE_BUDGET / large.pixels.byteLength);
  for (let index = 0; index <= count; index++) capture.receive(back, screen, index, large);
  assert.equal(capture.pictureCount, count);
  assert.equal(capture.getSnapshot().steps.length, count + 1);
  assert.equal(capture.picture(0), undefined);
  assert.equal(capture.picture(count)?.picture, large);
  capture.splice(0, 1);
  capture.receive(back, screen, 200, large);
  assert.equal(capture.picture(count)?.picture, large);
  assert.equal(capture.pictureCount, count);
  assert.equal(capture.picture(0), undefined);
  capture.splice(1, 1);
  capture.receive(back, screen, 201, large);
  assert.equal(capture.picture(1)?.picture, large);
  assert.equal(capture.pictureCount, count);
});

test('a picture expires by action age even when later steps have no picture', () => {
  const capture = new FlowCapture(false);
  const first = picture();
  capture.receive(back, screen, 0, first);
  for (let index = 1; index < PICTURE_WINDOW; index++) capture.receive(back, screen, index);
  assert.equal(capture.picture(0)?.picture, first);
  capture.receive(back, screen, 501);
  assert.equal(capture.pictureCount, 0);
  capture.splice(0, PICTURE_WINDOW);
  capture.receive(back, screen, 502, first);
  assert.equal(capture.picture(1)?.picture, first);
  capture.receive(back, screen, 503, { ...first, pixels: new Uint8ClampedArray(PICTURE_BUDGET + 1) });
  assert.equal(capture.pictureCount, 1);
  assert.equal(capture.picture(1)?.picture, first);
});

test('private input even while paused and refusals prevent future pictures; unrelated devices do not', () => {
  for (const reason of ['private', 'paused', 'refused']) {
    const capture = new FlowCapture(true);
    capture.receive({ deviceId: 'another', action: 'private' }, screen, 0);
    capture.receive(back, screen, 1, picture());
    assert.equal(capture.pictureCount, 1);
    if (reason === 'paused') capture.setPaused(true);
    if (reason === 'refused') capture.refused();
    else capture.receive({ deviceId: 'phone', action: 'private' }, screen, 2, picture());
    capture.setPaused(false);
    capture.receive(back, screen, 3, picture());
    capture.receive(point('began'), screen, 4, picture());
    capture.receive(point('ended'), screen, 5);
    assert.equal(capture.pictureCount, 1);
    assert.equal(capture.canPhotograph, false);
  }
});

test('quick swipes skip their picture and the immediate tap but not a later tap or a long press', () => {
  const swipe = (duration_ms: number): Action => ({ swipe: { from: [0.5, 0.1], to: [0.5, 0.9], duration_ms }, viewport: [100, 200] });
  const tap: Action = { tap: { id: 'ok' } };
  const steps: Action[] = [swipe(150), tap, tap, swipe(450), tap, swipe(200), { long_press: { target: [0.1, 0.5], duration_ms: 700 } }];
  assert.deepEqual(steps.map((_, index) => skipPicture(steps, index)), [true, true, false, false, false, true, false]);
});

test('comparison ignores status and compression noise, combines nearby cells and separates distant regions', () => {
  const recorded = picture();
  const current = paint(picture(18), 0, 0, 40, 10);
  assert.ok(samePicture(recorded, current));
  assert.equal(comparePictures(recorded, current), null);
  paint(current, 2, 12, 2, 4);
  paint(current, 6, 16, 2, 4);
  paint(current, 36, 75, 3, 4);
  const areas = [{ x: 0, y: 10, width: 10, height: 10 }, { x: 35, y: 75, width: 5, height: 5 }];
  assert.equal(samePicture(recorded, current), false);
  assert.deepEqual(comparePictures(recorded, current), { mostly: false, areas });
  assert.equal(comparePictures(recorded, current, areas), null);
  assert.deepEqual(comparePictures(recorded, current, [areas[0]])?.areas, [areas[1]]);
});

test('mostly different means strictly over half the compared pixels or a geometry change', () => {
  const half = paint(picture(), 0, 10, 20, 70);
  assert.equal(comparePictures(picture(), half)?.mostly, false);
  assert.equal(comparePictures(picture(), half, [{ x: 25, y: 10, width: 5, height: 5 }])?.mostly, true);
  assert.equal(comparePictures(picture(), paint(half, 20, 30, 1, 1))?.mostly, true);
  assert.equal(comparePictures(picture(), picture(0, 80, 40))?.mostly, true);
});

test('a transient mismatch recovers without asking, but persistent differences wait before consent', async () => {
  const checks = new PictureChecks();
  let reads = 0;
  const delays: number[] = [];
  assert.ok(await checks.check(0, { picture: picture() }, async () => ++reads < 3 ? picture(255) : picture(),
    async () => assert.fail('should recover'), active, async ms => { delays.push(ms); }));
  assert.deepEqual(delays, [500, 500]);
  reads = 0;
  assert.equal(await checks.check(0, { picture: picture() }, async () => { reads++; return picture(255); },
    async mismatch => { assert.ok(mismatch.mostly); return false; }, active, wait), false);
  assert.equal(reads, 7);
  assert.equal(checks.fragile(0), false);
});

test('exceptions follow only the same recorded screen going forward, not earlier steps or unrelated screens', async () => {
  const checks = new PictureChecks();
  const prompts: Mismatch[] = [];
  const run = (index: number, current: Picture, recorded = picture()) => checks.check(index, { picture: recorded }, async () => current,
    async mismatch => { prompts.push(mismatch); return true; }, active, wait);
  const first = paint(picture(), 1, 10, 4, 4);
  await run(2, first);
  await run(2, first);
  await run(4, first);
  assert.equal(prompts.length, 1);
  await run(4, paint(paint(picture(), 1, 10, 4, 4), 25, 40, 5, 5));
  assert.deepEqual(prompts[1].ignored, [{ index: 2, area: { x: 0, y: 10, width: 5, height: 5 } }]);
  assert.deepEqual(prompts[1].areas, [{ x: 25, y: 40, width: 5, height: 5 }]);
  await run(1, first);
  assert.equal(prompts[2].ignored.length, 0);
  await run(3, first, picture(100));
  assert.equal(prompts[3].ignored.length, 0);
  assert.ok(checks.fragile(3));
  await run(3, first, picture(100));
  assert.equal(prompts.length, 4);
  await run(5, first, picture(100));
  assert.equal(prompts.length, 5);
  checks.clear();
  assert.equal(checks.fragile(3), false);
  await run(2, first);
  assert.equal(prompts.length, 6);
});

test('a missing screen requires explicit consent every time; cancellation during reads or decisions never learns an exception', async () => {
  const checks = new PictureChecks();
  let prompts = 0;
  for (const read of [async () => null, async () => { throw new Error('private'); }]) {
    assert.ok(await checks.check(0, { picture: picture() }, read, async mismatch => {
      assert.equal(mismatch.current, null);
      prompts++;
      return true;
    }, active, wait));
  }
  assert.equal(prompts, 2);
  for (const stage of ['read', 'delay', 'decision']) {
    let stopped = false;
    const result = await checks.check(0, { picture: picture() }, async () => {
      if (stage === 'read') stopped = true;
      return picture(255);
    }, async () => { assert.equal(stage, 'decision'); stopped = true; return true; }, () => !stopped,
    async () => { if (stage === 'delay') stopped = true; });
    assert.equal(result, false);
    assert.equal(checks.fragile(0), false);
  }
});
