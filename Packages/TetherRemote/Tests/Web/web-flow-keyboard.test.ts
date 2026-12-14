import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { FlowCapture, flowFile, type CaptureScreen, type FlowInput } from '../../Web/src/lib/flowCapture.ts';
import { FlowKeyboard, readKeyboard, type KeyboardStatus } from '../../Web/src/lib/flowKeyboard.ts';
import type { RemoteResult } from '../../Web/src/types.ts';

const screen: CaptureScreen = { deviceId: 'test', streamId: 2, displayRevision: 3, orientation: 'portrait', pointWidth: 200, pointHeight: 400 };
const report = { orientation: 'portrait', screen: [400, 800], keyboard: [0, 480, 400, 320], action: [320, 680, 80, 120] };
const shown = { keyboard: { x: 0, y: 0.6, width: 1, height: 0.4 }, action: { x: 0.8, y: 0.85, width: 0.2, height: 0.15 } };
const hidden = { keyboard: null, action: null };
type Layout = typeof hidden | typeof shown;

function check(data: unknown, changes: Partial<RemoteResult> = {}, display = screen) {
  return readKeyboard({ request: async build => {
    const message = build(12) as { tool: string; argumentsJson: string };
    assert.equal(message.tool, 'describe_ui');
    assert.deepEqual(JSON.parse(message.argumentsJson), { keyboard_only: true, format: 'json' });
    return { type: 'tool', isError: false, truncated: false, text: JSON.stringify(data), ...changes } as RemoteResult;
  } }, display);
}

test('only a complete, current, proportional keyboard report may classify a touch', async () => {
  assert.deepEqual(await check(report), shown);
  assert.deepEqual(await check({ ...report, ...hidden }), hidden);
  for (const update of [
    { screen: [400, 400] }, { orientation: 'portrait_upside_down' }, { screen: [0, 0] }, { screen: [200, '400'] },
    { keyboard: [0, 0, 400, 800] }, { keyboard: [0, 480, 400, 321] }, { keyboard: null }, { action: [0, 0, 40, 20] },
    { action: [300, 690, 101, 5] }, { action: [300, 700, 0, 10] }, { action: report.keyboard }, { action: undefined },
    { root: { value: 'never' } }, { action: [320, 680, 80] }, { keyboard: false },
  ]) await assert.rejects(check({ ...report, ...update }));
  await assert.rejects(check(report, { truncated: true }));
  await assert.rejects(check(report, { isError: true }));
  await assert.rejects(check({ root: {} }));
});

function fixture(context: TestContext, display = screen) {
  context.mock.timers.enable({ apis: ['setTimeout'] });
  const reads: PromiseWithResolvers<Layout>[] = [];
  const states: KeyboardStatus[] = [];
  const capture = new FlowCapture(true);
  const watcher = new FlowKeyboard(display, () => {
    const pending = Promise.withResolvers<Layout>();
    reads.push(pending);
    return pending.promise;
  }, state => states.push(state), confirmed => {
    capture.receive({ deviceId: 'test', action: confirmed ? 'ime_action' : 'unsupported' }, display, 1000);
  });
  context.after(() => watcher.stop());
  function send(input: FlowInput, now: number) {
    const step = watcher.filter(input, now);
    if (step) capture.receive(step, display, now);
  }
  function touch(phase: 'began' | 'ended' | 'moved' | 'cancelled', horizontal: number, vertical: number, now = 10) {
    send({ deviceId: 'test', touches: [{ phase, x: horizontal, y: vertical, finger: 0 }] }, now);
  }
  function tap(horizontal: number, vertical: number) {
    touch('began', horizontal, vertical);
    touch('ended', horizontal, vertical, 80);
  }
  const tick = (time: number) => context.mock.timers.tick(time);
  tick(0);
  return { reads, states, watcher, capture, tick, tap, touch, send, steps: () => capture.getSnapshot().steps };
}

test('key bursts and computer input produce one private value, no positions and no reads per key', async context => {
  const capture = fixture(context);
  capture.reads[0].resolve(shown);
  await Promise.resolve();
  for (let index = 0; index < 25; index++) {
    capture.tap(0.132, 0.764);
    capture.tick(90);
  }
  capture.send({ deviceId: 'test', action: 'private' }, 90);
  assert.equal(capture.reads.length, 1);
  assert.equal(capture.capture.canPhotograph, false);
  assert.deepEqual(capture.steps(), [{ type: { secret: 'INPUT_1', clear: true } }]);
  capture.tap(0.91, 0.96);
  capture.tick(450);
  assert.equal(capture.states.at(-1), 'confirming');
  assert.equal(capture.steps().length, 1);
  capture.reads[1].resolve(hidden);
  await Promise.resolve();
  assert.equal(capture.steps()[1], 'ime_action');
  const yaml = flowFile('Test', '', capture.steps(), '').yaml;
  assert.doesNotMatch(yaml, /tap:|0\.132|0\.764|0\.91/);
  assert.match(yaml, /ime_action/);
});

test('an unchanged keyboard or failed read never adds a submit step or guesses a location', async context => {
  const capture = fixture(context);
  capture.reads[0].resolve(shown);
  await Promise.resolve();
  capture.tap(0.9, 0.9);
  capture.tick(450);
  capture.reads[1].resolve(shown);
  await Promise.resolve();
  capture.tap(0.9, 0.9);
  capture.tick(450);
  capture.reads[2].reject(new Error('disconnected'));
  await Promise.resolve();
  assert.equal(capture.states.at(-1), 'unavailable');
  capture.tap(0.4, 0.8);
  assert.deepEqual(capture.steps(), []);
  assert.equal(capture.capture.getSnapshot().omitted, 3);
});

test('a stale response cannot classify subsequent touches or restore a closed capture', async context => {
  const capture = fixture(context);
  capture.tap(0.33, 0.77);
  capture.tick(300);
  assert.equal(capture.reads.length, 1);
  capture.reads[0].resolve(hidden);
  await Promise.resolve();
  assert.equal(capture.reads.length, 2);
  assert.equal(capture.states.at(-1), 'checking');
  capture.reads[1].resolve(shown);
  await Promise.resolve();
  capture.tap(0.9, 0.9);
  capture.tick(450);
  capture.watcher.stop();
  capture.reads[2].resolve(hidden);
  await Promise.resolve();
  capture.tap(0.2, 0.2);
  assert.deepEqual(capture.steps(), []);
});

test('only an uninterrupted short tap that ends inside the action can submit', async context => {
  const capture = fixture(context);
  capture.reads[0].resolve(shown);
  await Promise.resolve();
  for (const kind of ['long', 'drag', 'cancel', 'cross']) {
    capture.touch('began', 0.9, kind === 'cross' ? 0.1 : 0.9);
    if (kind === 'drag') capture.touch('moved', 0.2, 0.7, 50);
    capture.touch(kind === 'cancel' ? 'cancelled' : 'ended', 0.9, 0.9, kind === 'long' ? 510 : 100);
    capture.tick(500);
    capture.reads.at(-1)!.resolve(shown);
    await Promise.resolve();
  }
  assert.ok(!capture.states.includes('confirming'));
  assert.deepEqual(capture.steps(), []);
  capture.tap(0.5, 0.1);
  assert.equal(capture.steps().length, 1);
  assert.ok('tap' in Object(capture.steps()[0]));
});

test('cancelled keys, mixed fingers and partially overlapping touches never become taps or text', async context => {
  const capture = fixture(context);
  capture.reads[0].resolve(shown);
  await Promise.resolve();
  for (const kind of ['cancel', 'overlap', 'mixed', 'switched']) {
    capture.touch('began', 0.3, 0.8);
    if (kind === 'overlap') capture.touch('began', 0.9, 0.9);
    if (kind === 'mixed') capture.send({ deviceId: 'test', touches: [
      { phase: 'moved', x: 0.8, y: 0.81, finger: 0 }, { phase: 'began', x: 0.3, y: 0.2, finger: 1 },
    ] }, 30);
    capture.send({ deviceId: 'test', touches: [{ phase: kind === 'cancel' ? 'cancelled' : 'ended',
      x: 0.9, y: 0.9, finger: kind === 'switched' ? 1 : 0 }] }, 100);
    capture.tick(500);
    capture.reads.at(-1)!.resolve(shown);
    await Promise.resolve();
  }
  assert.equal(capture.capture.getSnapshot().omitted, 4);
  assert.equal(capture.capture.canPhotograph, false);
  assert.deepEqual(capture.steps(), []);
});

test('a new button press cancels a pending dismissal and ignores its late reply', async context => {
  const capture = fixture(context);
  capture.reads[0].resolve(shown);
  await Promise.resolve();
  capture.tap(0.9, 0.9);
  capture.tick(450);
  capture.send({ deviceId: 'test', action: 'back' }, 550);
  capture.reads[1].resolve(hidden);
  await Promise.resolve();
  assert.deepEqual(capture.steps(), ['back']);
  assert.equal(capture.capture.getSnapshot().omitted, 1);
  assert.equal(capture.states.at(-1), 'checking');
});

test('idle refresh discards old bounds, skips uncertain touches and allows retry after failure', async context => {
  const capture = fixture(context);
  capture.reads[0].resolve(hidden);
  await Promise.resolve();
  capture.tick(8000);
  capture.tick(0);
  assert.equal(capture.states.at(-1), 'checking');
  capture.tap(0.52, 0.81);
  assert.equal(capture.capture.canObserve, false);
  capture.reads[1].resolve(hidden);
  await Promise.resolve();
  capture.tick(300);
  capture.reads[2].reject(new Error('unavailable'));
  await Promise.resolve();
  assert.equal(capture.states.at(-1), 'unavailable');
  capture.watcher.retry();
  capture.tick(0);
  capture.reads[3].resolve(shown);
  await Promise.resolve();
  capture.tap(0.52, 0.81);
  assert.deepEqual(capture.steps(), [{ type: { secret: 'INPUT_1', clear: true } }]);
  capture.watcher.stop();
  capture.watcher.retry();
  capture.tick(10000);
  assert.equal(capture.reads.length, 4);
});

test('upright keyboard bounds follow rotation and ignore foreign streams and revisions', async context => {
  const capture = fixture(context, { ...screen, orientation: 'landscapeLeft' });
  capture.reads[0].resolve(shown);
  await Promise.resolve();
  const touches = [{ finger: 0, phase: 'began' as const, x: 0.1, y: 0.2 }];
  capture.send({ deviceId: 'another', touches }, 1);
  capture.send({ streamId: 3, displayRevision: 3, touches }, 2);
  capture.send({ streamId: 2, displayRevision: 4, touches }, 3);
  assert.deepEqual(capture.steps(), []);
  capture.tap(0.1, 0.2);
  assert.deepEqual(capture.steps(), [{ type: { secret: 'INPUT_1', clear: true } }]);
  capture.tap(0.85, 0.5);
  assert.ok('tap' in Object(capture.steps()[1]));
});
