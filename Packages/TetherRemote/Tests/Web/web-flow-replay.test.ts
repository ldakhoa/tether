import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import { FlowCapture, STEP_LIMIT, canClearApp, flowFile, flowInput, flowSteps, inputNameError, isPress, matchTargets } from '../../Web/src/lib/flowCapture.ts';
import type { CaptureScreen, Press } from '../../Web/src/lib/flowCapture.ts';
import { finishPass, freshDeviceCommand, inputNames, matchPress, replayFlow } from '../../Web/src/lib/flowReplay.ts';
import { effectSample, observeChanges, transition } from '../../Web/src/lib/flowEffects.ts';
import { repairIds } from '../../Web/src/lib/flowRepairs.ts';
import { OfflineMonitor } from '../../Web/src/lib/offline.ts';
import { holdStream, isStreamHeld, noteRestart } from '../../Web/src/lib/streamHold.ts';
import type { Progress, ReplayStep } from '../../Web/src/lib/flowReplay.ts';
import type { ElementTree, RemoteResult, TreeElement } from '../../Web/src/types.ts';

test('Fresh-device verification uses only the selected build or platform and named inputs', () => {
  const file = { name: 'test-01.yaml', secrets: ['ACCOUNT_PIN'] };
  assert.equal(freshDeviceCommand(file, 42, 'ios', false),
    'tether-fleet flow run test-01.yaml --hub "$TETHER_HUB_URL" --build 42 --parallel 1 --reset device --secret ACCOUNT_PIN');
  assert.equal(freshDeviceCommand(file, undefined, 'android', true),
    'tether-fleet flow run test-01.yaml --hub "$TETHER_HUB_URL" --platform android --parallel 1 --reset device --allow-clear-state --secret ACCOUNT_PIN');
  assert.equal(freshDeviceCommand(file, null, 'ios', false), null);
  assert.equal(freshDeviceCommand(file, undefined, undefined, false), null);
  assert.equal(freshDeviceCommand({ ...file, name: 'a b.yaml' }, 42, 'ios', false), null);
  assert.equal(freshDeviceCommand({ ...file, secrets: ['Field Name'] }, 42, 'ios', false), null);
});

const screen: CaptureScreen = { deviceId: 'phone', streamId: 1, pointWidth: 100, pointHeight: 200, orientation: 'portrait' };
const button: TreeElement = { role: 'button', identifier: 'save', path: '0.1', frame: { x: 10, y: 10, width: 30, height: 30 }, children: [] };
const tree = (...children: TreeElement[]): ElementTree => ({ screen: { width: 100, height: 200 }, root: { path: '0', children }, omitted: 0 });
const press: Press = { tap: [0.25, 0.1], viewport: [100, 200] };
const typed = { type: { secret: 'INPUT_1', clear: true } } as const;
const ready = { status: 'ready' };
const passed = { status: 'passed', elapsed_ms: 87, evidence: { reach: 'verified' } };
const failed = { status: 'failed', elapsed_ms: 125, evidence: { reach: 'delivered', effect: 'failed' }, message: 'Change missing' };
function reply(value: unknown): RemoteResult {
  return { type: 'tool', text: JSON.stringify(value), isError: false, truncated: false };
}

interface Call { deviceId: string; tool: string; requestId: number; argumentsJson: string }
function run(steps: ReplayStep[], respond?: (call: Call) => RemoteResult | Promise<RemoteResult>, input?: string) {
  const calls: Call[] = [];
  const events: Progress[] = [];
  const controller = new AbortController();
  const inputs = new Map<string, string>(input === undefined ? [] : [['INPUT_1', input]]);
  const connection = { request: async (build: (requestId: number) => object) => {
    const call = build(calls.length + 1) as Call;
    calls.push(call);
    if (respond) return respond(call);
    return reply(JSON.parse(call.argumentsJson).mode === 'check' ? ready : passed);
  } };
  const options: Parameters<typeof replayFlow>[0] = { steps, mode: 'verify', connection, observe: false, inputs,
    screen: () => screen, signal: controller.signal, progress: update => events.push(update), wait: async () => {} };
  return { calls, events, controller, inputs, options, messages: () => calls.map(call => JSON.parse(call.argumentsJson)) };
}

for (const [code, message] of [
  ['typing-replacement-refused', 'The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.'],
  ['paste-unchanged', 'The focused field did not change after Paste. Check the field before trying again.'],
  ['typing-unchanged', 'The focused field did not change after typing. Check the field before trying again.'],
  ['typing-unfocused', 'No field in the page took the typed text. Tap the field before typing into it.'],
  ['typing-focus', 'Focus a field in an app enabled for direct typing on this Mac.'],
  ['typing-unsupported', 'Direct typing requires a native text field or text view.'],
  ['typing-unavailable', 'Launch the app through Tether and focus an editable field for direct typing.'],
  ['typing-helper-unavailable', "Tether could not connect to the app's typing helper. Launch the app through Tether. Check the field before trying again."],
  ['typing-sandbox', 'Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input. Check the field before trying again.'],
  ['typing-unknown', 'Direct typing was not confirmed. Check the field before trying again.'],
]) {
  test(`private replay only describes ${code} for a failed type step with the exact reason`, async () => {
    for (const mode of ['match', 'verify'] as const) {
      for (const variant of ['unchanged', 'other step', 'unknown', 'legacy']) {
        const steps = variant === 'other step' ? ['back' as const, typed] : [typed, 'back' as const];
        const reason = variant === 'legacy' ? undefined : variant === 'unknown' ? `${code} sensitive` : code;
        const trial = run(steps, call => JSON.parse(call.argumentsJson).mode === 'check'
          ? reply(ready) : reply({ ...failed, evidence: {}, message: 'sensitive', reason }), 'sensitive');
        assert.equal(await replayFlow({ ...trial.options, mode }), 'failed');
        assert.equal(trial.calls.length, 3);
        assert.equal(trial.inputs.size, 0);
        assert.doesNotMatch(JSON.stringify(trial.events), /sensitive/);
        assert.equal(trial.events.at(-1)?.result?.message, variant === 'unchanged'
          ? message
          : 'The step failed. Check the device and the private input.');
      }
    }
  });
}

test('typing without clear keeps the original recovery advice for helper and sandbox failures', async () => {
  for (const [reason, message] of [
    ['typing-helper-unavailable', "Tether could not connect to the app's typing helper. Launch the app through Tether."],
    ['typing-sandbox', 'Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input.'],
  ]) {
    const trial = run([{ type: { secret: 'INPUT_1' } }], call => call.requestId === 1
      ? reply(ready) : reply({ ...failed, evidence: {}, message: 'sensitive', reason }), 'sensitive');
    assert.equal(await replayFlow(trial.options), 'failed');
    assert.equal(trial.events.at(-1)?.result?.message, message);
    assert.doesNotMatch(JSON.stringify(trial.events), /sensitive/);
    assert.equal(trial.inputs.size, 0);
  }
});

test('the exact export including launch is checked in full before any action and replayed in order', async () => {
  const steps = [press, { visible: { id: 'done' } }];
  const actions = flowSteps(steps, ' com.example.App ');
  const replay = run([...actions]);
  assert.equal(await replayFlow(replay.options), 'passed');
  assert.deepEqual(replay.messages(), ['check', 'verify'].flatMap(mode => actions.map(step => ({ mode, step }))));
  assert.deepEqual(flowFile('test', '', steps, ' com.example.App ').yaml.split('\n').filter(line => line.startsWith('  - '))
    .map(line => JSON.parse(line.slice(4))), actions);
  assert.ok(replay.calls.every(call => call.deviceId === 'phone' && call.tool === 'flow_step'));
  assert.deepEqual(replay.events.filter(event => event.result).map(event => event.result!.elapsed_ms), [87, 87, 87]);
});

test('a replay holds the stream of its device until it is over, however it ends', async () => {
  for (const answer of [passed, failed, null]) {
    const held: boolean[] = [];
    const trial = run([press], call => {
      held.push(isStreamHeld('phone'), isStreamHeld('other phone'));
      if (answer === null) throw new Error('The connection was lost');
      return reply(call.requestId === 1 ? ready : answer);
    });
    assert.equal(await replayFlow(trial.options), answer === passed ? 'passed' : 'failed');
    assert.deepEqual(new Set(held.filter((_, index) => index % 2 === 0)), new Set([true]));
    assert.deepEqual(new Set(held.filter((_, index) => index % 2 === 1)), new Set([false]));
    assert.equal(isStreamHeld('phone'), false);
  }
  // Two that hold the stream of one device: it is free once both have let go, each only once.
  const [first, second] = [holdStream('phone'), holdStream('phone')];
  first();
  first();
  assert.equal(isStreamHeld('phone'), true);
  second();
  assert.equal(isStreamHeld('phone'), false);
});

test('a replay starts once a stream that is being asked for again has been answered, and can be stopped before', async () => {
  let answer!: () => void;
  noteRestart('phone', new Promise<void>(resolve => { answer = resolve; }));
  const settle = async () => { for (let turn = 0; turn < 20; turn++) await Promise.resolve(); };

  const stopped = run([press]);
  const stopping = replayFlow(stopped.options);
  await settle();
  assert.equal(stopped.calls.length, 0);
  stopped.controller.abort();
  assert.equal(await stopping, 'stopped');
  assert.equal(stopped.calls.length, 0);
  assert.equal(isStreamHeld('phone'), false);

  const trial = run([press]);
  const outcome = replayFlow(trial.options);
  await settle();
  assert.equal(trial.calls.length, 0);
  assert.equal(isStreamHeld('phone'), true);
  answer();
  assert.equal(await outcome, 'passed');
  assert.equal(trial.calls.length, 2);

  noteRestart('phone', Promise.reject(new Error('The host refused the stream')));
  assert.equal(await replayFlow(run([press]).options), 'passed');
});

test('Verify identifies unmet checks across both lists without parsing a truncated host message', async () => {
  const expect = { appear: [{ id: 'first' }, { text: 'Second' }], gone: [{ id: 'third' }, { text: 'Fourth' }] };
  for (const action of [press, { long_press: { target: { id: 'save' }, duration_ms: 500 } }]) {
    const trial = run([{ ...action, expect }], call => reply(call.requestId === 1 ? ready
      : { ...failed, message: 'x'.repeat(600), unmet_indices: [0, 2, 3] }));
    assert.equal(await replayFlow(trial.options), 'failed');
    assert.deepEqual(trial.events.at(-1)?.result?.unmetIndices, [0, 2, 3]);
    assert.equal(trial.calls.length, 2);
  }
});

test('unknown or invalid positions never flag unrelated checks or hide the original failure', async () => {
  const step = { ...press, expect: { gone: [{ id: 'one' }, { id: 'two' }] } };
  for (const indices of [undefined, null, {}, '1', [], [0, 2], [0, -1], [0.5], ['1'], [false], [1, 0], [1, 1], [0, 1, 2]]) {
    const trial = run([step], call => reply(call.requestId === 1 ? ready : { ...failed, unmet_indices: indices }));
    assert.equal(await replayFlow(trial.options), 'failed');
    assert.equal(trial.events.at(-1)?.result?.unmetIndices, undefined);
    assert.equal(trial.events.at(-1)?.result?.message, failed.message);
  }
});

test('no check markers for pre-touch failures, private drafts, Match or missing expectations', async () => {
  const step = { tap: { id: 'save' }, expect: { appear: [{ id: 'done' }] } };
  for (const variant of ['pre-touch', 'private', 'match', 'missing']) {
    const steps = variant === 'private' ? [step, typed] : [variant === 'missing' ? press : step];
    const response = { ...failed, evidence: variant === 'pre-touch' ? { effect: 'failed' } : failed.evidence, unmet_indices: [0] };
    const trial = run(steps, call => reply(JSON.parse(call.argumentsJson).mode === 'check' ? ready : response), 'sensitive');
    assert.equal(await replayFlow({ ...trial.options, mode: variant === 'match' ? 'match' : 'verify' }), 'failed');
    assert.equal(trial.events.at(-1)?.result?.unmetIndices, undefined);
    if (variant === 'private') assert.doesNotMatch(JSON.stringify(trial.events), /Change missing|sensitive/);
  }
});

function turnedDraft() {
  const capture = new FlowCapture(false);
  capture.receive({ deviceId: screen.deviceId, action: { tap: { id: 'save' } } }, { ...screen, orientation: 'landscapeLeft' }, 5);
  capture.setPaused(true);
  return capture;
}

test('Match keeps the recorded swipe and proposes a scroll only for a successful following tap', async () => {
  const swipe: ReplayStep = { swipe: { from: [0.5, 0.7], to: [0.5, 0.3], duration_ms: 400 }, viewport: [100, 200] };
  const row: Press = { tap: [0.5, 0.75], viewport: [100, 200] };
  const destination = { ...button, frame: { x: 10, y: 140, width: 80, height: 20 } };
  const list = (scrolled: boolean) => tree({ role: 'List', path: '0.0', frame: { x: 0, y: 20, width: 100, height: 160 },
    children: [0, 1].map(index => ({ ...destination, identifier: `row${index}`,
      frame: { ...destination.frame, y: 60 + 35 * index - (scrolled ? 25 : 0) } })).concat(scrolled ? [destination] : []) });
  for (const variant of ['position', 'id', 'failed', 'unavailable', 'private', 'verify', 'disabled']) {
    const steps = [swipe, variant === 'id' ? { tap: { id: 'save' } } : row, ...(variant === 'private' ? [typed] : [])];
    let moved = false;
    const trial = run(steps, call => {
      if (call.tool === 'describe_ui') {
        if (!moved && variant === 'unavailable') throw new Error('unavailable');
        return reply(list(moved));
      }
      const args = JSON.parse(call.argumentsJson);
      if (args.mode === 'check') return reply(ready);
      if (args.step.swipe) moved = true;
      return reply(variant === 'failed' && args.step.tap ? failed : passed);
    }, 'value');
    const outcome = await replayFlow({ ...trial.options, mode: variant === 'verify' ? 'verify' : 'match', observe: variant !== 'disabled' });
    assert.equal(outcome, variant === 'failed' ? 'failed' : 'passed');
    const result = trial.events.find(event => event.index === 1 && event.result)?.result;
    assert.deepEqual(result?.listScroll, ['position', 'id'].includes(variant)
      ? { scroll: { direction: 'down', until: { id: 'save', within: 10 } } } : undefined, variant);
    assert.ok(!trial.messages().some(message => message.step?.scroll));
    if (variant === 'private') assert.ok(trial.calls.every(call => call.tool !== 'describe_ui'));
  }
});

test('Match and Verify wait for the correct side before the first recorded action and keep its original result index', async () => {
  const capture = turnedDraft();
  const selection = capture.selection();
  const actions = flowSteps(selection.steps, 'com.example.Notes', true, selection.rotation);
  for (const mode of ['match', 'verify'] as const) {
    const trial = run([...actions]);
    let display: CaptureScreen = { ...screen, orientation: 'landscapeRight' };
    let polls = 0;
    assert.equal(await replayFlow({ ...trial.options, mode, capture, screen: () => display, wait: async delay => {
      assert.equal(delay, 100);
      assert.deepEqual(trial.messages().at(-1), { mode, step: { rotate: 'landscape_left' } });
      if (++polls === 3) {
        display = { ...screen, orientation: 'landscapeLeft' };
        capture.screenChanged();
      }
    } }), 'passed');
    assert.equal(polls, 3);
    assert.deepEqual(trial.messages(), ['check', mode].flatMap(pass => actions.map(step => ({ mode: pass, step }))));
    assert.equal(trial.events.find(event => event.phase === 'rotating')?.index, 2);
    const reports = new Map(trial.events.flatMap(event => event.result ? [[event.index, event.result] as const] : []));
    assert.equal(reports.get(3)?.status, 'passed');
    assert.equal(Boolean(finishPass(capture, mode, actions, reports)), mode === 'verify');
  }
});

test('a missing rotation, wrong direction, extra prefix or conflicting reset and launch fails before dispatch', async () => {
  const capture = turnedDraft();
  const { steps } = capture.selection();
  const turn = { rotate: 'landscape_left' };
  const launch = { launch: 'com.example.Notes' };
  for (const prefix of [[], [{ rotate: 'landscape_right' }], [turn, launch], [turn, turn],
    [{ clear_state: 'com.example.Other' }, launch, turn], [{ clear_state: launch.launch }, turn], [launch, launch, turn]]) {
    const trial = run([...prefix, ...steps]);
    assert.equal(await replayFlow({ ...trial.options, capture }), 'failed');
    assert.equal(trial.calls.length, 0);
  }
});

test('a stalled, cancelled or superseded turn never dispatches the next action or repeats rotation', async () => {
  for (const event of ['stalled', 'aborted', 'changed', 'other']) {
    const capture = turnedDraft();
    const { steps, rotation } = capture.selection();
    const trial = run([...flowSteps(steps, '', false, rotation)]);
    let polls = 0;
    let display = screen;
    const status = await replayFlow({ ...trial.options, screen: () => display, capture, wait: async () => {
      polls++;
      if (event === 'aborted') trial.controller.abort();
      if (event === 'changed') capture.editPress(0, { id: 'other' });
      if (event === 'other') display = { ...screen, deviceId: 'other', orientation: 'landscapeLeft' };
    } });
    assert.equal(status, event === 'stalled' ? 'failed' : 'stopped');
    assert.equal(polls, event === 'stalled' ? 100 : 1);
    assert.deepEqual(trial.messages().filter(message => message.mode === 'verify'), [{ mode: 'verify', step: { rotate: 'landscape_left' } }]);
    if (event === 'stalled') assert.match(trial.events.at(-1)?.result?.message ?? '', /orientation/);
  }
});

test('an explicit rotation already confirmed by the mirror proceeds without another wait', async () => {
  const trial = run([{ rotate: 'portrait' }, 'back']);
  assert.equal(await replayFlow({ ...trial.options, wait: async () => assert.fail('unexpected wait') }), 'passed');
  assert.equal(trial.events.some(event => event.phase === 'rotating'), false);
});

test('managed Match and Verify restore the network after checks and before reset or private input', async () => {
  const steps = flowSteps([typed], 'com.example.Test', true);
  for (const mode of ['match', 'verify'] as const) {
    for (const kind of ['simulator', 'emulator'] as const) {
      const trial = run([...steps], call => {
        const payload = JSON.parse(call.argumentsJson);
        if (payload.mode === 'prepare_network') return reply({ status: 'network-ready' });
        return reply(payload.mode === 'check' ? ready : passed);
      }, 'sensitive');
      const monitor = new OfflineMonitor('Test', async () => ({ airplane: true, wifiOn: false, reason: null }),
        () => {}, () => assert.fail('Unexpected network warning'));
      await monitor.refresh();
      assert.equal(await replayFlow({ ...trial.options, mode, network: { kind, monitor } }), 'passed');
      const messages = trial.messages();
      assert.deepEqual(messages.slice(0, steps.length), steps.map(step => ({ mode: 'check', step })));
      assert.deepEqual(messages[steps.length], { mode: 'prepare_network' });
      assert.deepEqual(messages.slice(steps.length + 1).map(message => message.step), steps);
      assert.equal(messages.at(-1).input, 'sensitive');
      assert.ok(!JSON.stringify(messages.slice(0, -1)).includes('sensitive'));
      assert.deepEqual(trial.events.filter(event => event.phase === 'network'), [{ phase: 'network', index: 0 }]);
    }
  }
});

test('managed simulator launches reset the keyboard only after validation, with or without a filter', async () => {
  for (const mode of ['match', 'verify'] as const) {
    for (const filter of [true, false]) {
      const steps = flowSteps([typed], 'com.example.Test', filter);
      const trial = run([...steps], call => {
        switch (JSON.parse(call.argumentsJson).mode) {
          case 'check': return reply(ready);
          case 'prepare_network': return reply({ status: 'network-ready' });
          case 'prepare_keyboard': return reply({ status: 'keyboard-ready' });
          default: return reply(passed);
        }
      }, 'sensitive');
      const network = filter ? { kind: 'simulator' as const } : undefined;
      assert.equal(await replayFlow({ ...trial.options, mode, network, simulatorKeyboard: true }), 'passed');
      const messages = trial.messages();
      assert.deepEqual(messages.slice(0, steps.length), steps.map(step => ({ mode: 'check', step })));
      assert.deepEqual(messages.slice(steps.length, -steps.length), [
        ...(filter ? [{ mode: 'prepare_network' }] : []), { mode: 'prepare_keyboard' },
      ]);
      assert.deepEqual(messages.slice(-steps.length).map(message => message.step), steps);
      assert.ok(!JSON.stringify(messages.slice(0, -1)).includes('sensitive'));
    }
  }
  const current = run(['back']);
  assert.equal(await replayFlow({ ...current.options, simulatorKeyboard: true }), 'passed');
  assert.deepEqual(current.messages().map(message => message.mode), ['check', 'verify']);
});

test('unconfirmed or cancelled keyboard resets never send an action or private input', async () => {
  const steps = flowSteps([typed], 'com.example.Test', true);
  for (const status of ['ready', 'network-ready', 'passed', 'failed', 'keyboard-ready']) {
    const trial = run([...steps], call => {
      if (JSON.parse(call.argumentsJson).mode === 'check') return reply(ready);
      if (status === 'keyboard-ready') trial.controller.abort();
      return reply({ status, message: 'sensitive' });
    }, 'sensitive');
    const outcome = await replayFlow({ ...trial.options, simulatorKeyboard: true });
    assert.equal(outcome, status === 'keyboard-ready' ? 'stopped' : 'failed');
    assert.deepEqual(trial.events.at(-1), { index: 0, phase: 'keyboard' });
    assert.equal(trial.inputs.size, 0);
    assert.ok(!JSON.stringify([trial.events, trial.calls]).includes('sensitive'));
    assert.ok(!trial.calls.some(call => call.tool === 'flow_step' && JSON.parse(call.argumentsJson).mode === 'verify'));
  }
});

test('missing inputs, unsupported hosts and bad network confirmations do not send steps or private text', async () => {
  const network = { kind: 'emulator' } as const;
  const missing = run(['back', typed]);
  assert.equal(await replayFlow({ ...missing.options, network }), 'failed');
  assert.deepEqual(missing.messages(), [{ mode: 'check', step: 'back' }]);
  const confirmed = reply({ status: 'network-ready' });
  for (const value of [reply(ready), reply(passed), reply(null), reply({ status: 'failed', message: 'private' }),
    { ...confirmed, isError: true }, { ...confirmed, truncated: true }]) {
    const trial = run([typed], call => call.requestId === 1 ? reply(ready) : value, 'private');
    assert.equal(await replayFlow({ ...trial.options, network }), 'failed');
    assert.deepEqual(trial.messages(), [{ mode: 'check', step: typed }, { mode: 'prepare_network' }]);
    assert.deepEqual(trial.events.at(-1), { index: 0, phase: 'network' });
    assert.equal(trial.inputs.size, 0);
  }
});

test('aborting or replacing the device while restoring its network never advances even on late success', async () => {
  for (const abort of [true, false]) {
    let current = screen;
    const trial = run([typed], call => {
      if (call.requestId === 1) return reply(ready);
      if (abort) trial.controller.abort();
      else current = { ...screen, deviceId: 'another' };
      return reply({ status: 'network-ready' });
    }, 'private');
    assert.equal(await replayFlow({ ...trial.options, screen: () => current, network: { kind: 'emulator' } }), 'stopped');
    assert.deepEqual(trial.calls.map(call => call.tool), ['flow_step', 'flow_step', ...(abort ? ['flow_cancel'] : [])]);
    if (abort) assert.deepEqual(trial.messages().at(-1), { requestId: 2 });
    assert.equal(trial.inputs.size, 0);
  }
});

test('a linked build must confirm the exact app even during loading or missing metadata', () => {
  const app = 'com.example.Test';
  assert.equal(canClearApp(app, null), true);
  assert.equal(canClearApp(` ${app} `, { bundleId: app }), true);
  for (const bundleId of [undefined, null, '', app.toLowerCase(), `${app}.debug`, ` ${app} `]) {
    assert.equal(canClearApp(app, { bundleId }), false);
  }
  for (const bundleId of ['', 'Test', 'com..test', 'a.' + 'b'.repeat(254)]) {
    assert.equal(canClearApp(bundleId, { bundleId }), false);
  }
  assert.equal(canClearApp('a.' + 'b'.repeat(253), null), true);
});

test('reset is opt-in, scoped, and identical in both passes and the downloaded flow', async () => {
  const app = 'com.example.Test';
  assert.deepEqual(flowSteps(['back'], app), [{ launch: app }, 'back']);
  const steps = flowSteps(['back'], ` ${app} `, true);
  assert.deepEqual(steps, [{ clear_state: app }, { launch: app }, 'back']);
  const file = flowFile('Reset', '', ['back'], app, true);
  assert.equal(file.count, 3);
  assert.ok(file.yaml.includes(`app_id: "${app}"\n`));
  assert.deepEqual(file.yaml.split('\n').filter(line => line.startsWith('  - ')).map(line => JSON.parse(line.slice(4))), steps);
  for (const mode of ['match', 'verify'] as const) {
    const trial = run([...steps]);
    assert.equal(await replayFlow({ ...trial.options, mode }), 'passed');
    assert.deepEqual(trial.messages(), ['check', mode].flatMap(phase => steps.map(step => ({ mode: phase, step }))));
  }
  for (const invalid of ['', 'Notes', 'a..b', '.bad.id', 'a.b.', 'app/-bad', 'app.name;test', 'a.b'.repeat(86)]) {
    assert.throws(() => flowSteps(['back'], invalid, true));
  }
});

test('refused, unsupported and unconfirmed clears stop without a launch or retry', async () => {
  const steps = flowSteps(['settle'], 'com.example.Test', true);
  for (const result of [reply(failed), { ...reply(passed), isError: true }, { ...reply(passed), truncated: true }]) {
    const trial = run([...steps], call => JSON.parse(call.argumentsJson).mode === 'check' ? reply(ready) : result);
    assert.equal(await replayFlow(trial.options), 'failed');
    assert.deepEqual(trial.messages().filter(message => message.mode !== 'check'), [{ mode: 'verify', step: steps[0] }]);
  }
  const unsupported = run([...steps], () => reply({ status: 'unsupported' }));
  assert.equal(await replayFlow(unsupported.options), 'failed');
  assert.deepEqual(unsupported.messages(), [{ mode: 'check', step: steps[0] }]);
  const full = run([...flowSteps(Array(STEP_LIMIT - 1).fill('back'), 'com.example.Test', true)]);
  assert.equal(await replayFlow(full.options), 'failed');
  assert.equal(full.calls.length, 0);
});

test('a rejected final step, bad count or oversized UTF-8 input stops before dispatch', async () => {
  for (const steps of [[], Array(STEP_LIMIT + 1).fill('back')]) {
    const replay = run(steps);
    assert.equal(await replayFlow(replay.options), 'failed');
    assert.equal(replay.calls.length, 0);
  }
  for (const input of [undefined, '', 'ab\0cd', '🍎'.repeat(16500)]) {
    const replay = run(['back', typed], undefined, input);
    assert.equal(await replayFlow(replay.options), 'failed');
    assert.deepEqual(replay.messages(), [{ mode: 'check', step: 'back' }]);
    assert.equal(replay.inputs.size, 0);
  }
  const replay = run(['back', 'settle'], call => reply(call.requestId === 2 ? failed : ready));
  assert.equal(await replayFlow(replay.options), 'failed');
  assert.deepEqual(replay.messages().map(message => message.mode), ['check', 'check']);
  assert.equal(replay.events.at(-1)?.index, 1);
});

test('a failed postcondition stops the pass, keeps touch evidence and never retries', async () => {
  const replay = run([press, 'back'], call => reply(call.requestId <= 2 ? ready : failed));
  assert.equal(await replayFlow(replay.options), 'failed');
  assert.equal(replay.calls.length, 3);
  assert.deepEqual(replay.events.at(-1)?.result, failed);
});

test('refusals, missing receipts, truncation and contradictory results cannot mark an unchecked press verified', async () => {
  for (const response of [reply(null), reply(ready), reply({ ...passed, elapsed_ms: -1 }), reply({ ...passed, evidence: {} }),
    reply({ ...passed, evidence: { reach: 'verified', effect: 'failed' } }), reply(passed),
    { ...reply(passed), truncated: true }, { ...reply(passed), isError: true }, { type: 'done' } as const]) {
    const replay = run([{ ...press, expect: { appear: [{ id: 'done' }] } }, 'back'], call => call.requestId < 3 ? reply(ready) : response);
    assert.equal(await replayFlow(replay.options), 'failed');
    assert.equal(replay.calls.length, 3);
  }
});

test('secrets are only sent to their own step, never observed, echoed, retained or exported', async () => {
  const input = 'short fake test value';
  const replay = run([press, typed, typed], call => reply(call.requestId <= 3 ? ready : call.requestId === 6 ? { ...failed, message: input } : passed), input);
  assert.deepEqual(inputNames(replay.options.steps), ['INPUT_1']);
  assert.equal(await replayFlow({ ...replay.options, mode: 'match', observe: true }), 'failed');
  assert.deepEqual(replay.messages().map(message => message.input), [undefined, undefined, undefined, undefined, input, input]);
  assert.ok(replay.calls.every(call => call.tool === 'flow_step' && flowInput(call) === null));
  assert.ok(!JSON.stringify(replay.events).includes(input));
  assert.ok(!flowFile('demo', '', [typed], '').yaml.includes(input));
  assert.equal(replay.inputs.size, 0);
});

test('a keyboard action has no secret payload and is never sent after failed replacement', async () => {
  const input = '최종 텍스트';
  for (const replacement of [passed, failed]) {
    const trial = run([typed, 'ime_action'], call => reply(call.requestId <= 2 ? ready : call.requestId === 3 ? replacement : passed), input);
    assert.equal(await replayFlow(trial.options), replacement.status);
    const messages = trial.messages();
    assert.deepEqual(messages.slice(0, 3), [
      { mode: 'check', step: typed }, { mode: 'check', step: 'ime_action' }, { mode: 'verify', step: typed, input },
    ]);
    assert.deepEqual(messages.slice(3), replacement === passed ? [{ mode: 'verify', step: 'ime_action' }] : []);
    assert.ok(!JSON.stringify(trial.events).includes(input));
    assert.equal(trial.inputs.size, 0);
  }
});

test('connection failure text never reaches progress; the pending input map is cleared', async () => {
  const replay = run([typed], () => { throw new Error('sensitive denial'); }, 'sensitive');
  assert.equal(await replayFlow(replay.options), 'failed');
  assert.ok(!JSON.stringify(replay.events).includes('sensitive'));
  assert.equal(replay.inputs.size, 0);
});

const inputField: TreeElement = {
  ...button, role: 'TextField', identifier: 'org.example:id/search', enabled: true, traits: ['focused', 'nonSecure'], value: '한글 Tether 👩‍💻',
};

function addField(capture: FlowCapture, field = inputField) {
  capture.setPaused(false);
  capture.receive({ deviceId: 'phone', action: { tap: { id: field.identifier! } } }, screen, 1);
  capture.receive({ deviceId: 'phone', action: 'private' }, screen, 2);
  capture.setPaused(true);
  return capture.getSnapshot().steps;
}

function savedFile(capture: FlowCapture) {
  return flowFile('Query', '', capture.selection().steps, '', false, undefined, capture.fields);
}

function typingInField() {
  const capture = new FlowCapture(false);
  capture.receive({ deviceId: 'phone', action: { tap: { id: inputField.identifier! } } }, screen, 1);
  const type = () => capture.receive({ deviceId: 'phone', action: 'private' }, screen, 2);
  type();
  return { capture, type, inputs: () => capture.fields.forReplay(capture.selection().steps) };
}

test('only the last settled field value survives a keyboard action and it stays private by default', async () => {
  const { capture, type, inputs } = typingInField();
  const delays: number[] = [];
  const sample = (value: string) => capture.readTyping(async () => tree({ ...inputField, value }), () => true,
    async delay => { delays.push(delay); });
  assert.ok(await sample('unfinished'));
  assert.deepEqual(delays, [550, 220]);
  type();
  assert.equal(inputs().size, 0);
  assert.ok(await sample(inputField.value!));
  capture.receive({ deviceId: 'phone', action: 'ime_action' }, screen, 3);
  capture.setPaused(true);
  assert.equal(inputs().get('INPUT_1'), inputField.value);
  assert.deepEqual(capture.selection().steps, [{ tap: { id: inputField.identifier } }, typed, 'ime_action']);
  assert.doesNotMatch(JSON.stringify(capture.getSnapshot()), /unfinished|한글/);
  assert.doesNotMatch(savedFile(capture).yaml, /unfinished|한글/);
  assert.ok(capture.changeField(1, 'text'));
  assert.match(savedFile(capture).yaml, /한글 Tether/);
  assert.ok(capture.changeField(1, 'forget'));
  assert.equal(inputs().size, 0);
});

test('typing bursts, refusals and unmatched input do not start a screen read', async () => {
  const { capture, type, inputs } = typingInField();
  let reads = 0;
  const read = async () => { reads++; return tree(inputField); };
  const sample = () => capture.readTyping(read, () => true, async () => {});
  const burst = Array.from({ length: 30 }, () => { type(); return sample(); });
  assert.equal((await Promise.all(burst)).filter(Boolean).length, 1);
  assert.equal(reads, 2);
  capture.refused();
  assert.equal(inputs().size, 0);
  assert.equal(await sample(), false);
  for (const id of [undefined, 'password', 'otp', 'api_key']) {
    const draft = new FlowCapture(false);
    if (id) draft.receive({ deviceId: 'phone', action: { tap: { id } } }, screen, 0);
    draft.receive({ deviceId: 'phone', action: 'private' }, screen, 1);
    assert.equal(await draft.readTyping(read, () => true, async () => {}), false);
  }
  assert.equal(reads, 2);
});

test('unclassified touches discard the previous reading, including while a correction is pending', async () => {
  const { capture, type, inputs } = typingInField();
  const sample = (read: () => Promise<ElementTree>) => capture.readTyping(read, () => true, async () => {});
  const field = async () => tree(inputField);
  assert.ok(await sample(field));
  capture.receive({ deviceId: 'phone', action: 'unclassified' }, screen, 3);
  assert.equal(inputs().size, 0);
  capture.receive({ deviceId: 'phone', action: { tap: { id: inputField.identifier! } } }, screen, 4);
  type();
  const delayed = Promise.withResolvers<ElementTree>();
  const pending = sample(() => delayed.promise);
  await Promise.resolve();
  type();
  let overlapping = false;
  assert.equal(await sample(async () => { overlapping = true; return field(); }), false);
  assert.equal(overlapping, false);
  capture.receive({ deviceId: 'phone', action: 'unclassified' }, screen, 5);
  delayed.resolve(tree(inputField));
  assert.equal(await pending, false);
  assert.equal(inputs().size, 0);
});

test('a pending field read cannot cross a focus change, edit, pause, dismissal or screen change', async () => {
  for (const change of ['edit', 'refused', 'pause', 'screen', 'done', 'hidden', 'secure', 'focus', 'corrected', 'error']) {
    for (const at of [1, 2]) {
      const { capture, type, inputs } = typingInField();
      let active = true, reads = 0;
      const result = await capture.readTyping(async () => {
        if (++reads === at) {
          if (change === 'edit') type();
          if (change === 'refused') capture.refused();
          if (change === 'pause') { capture.setPaused(true); capture.setPaused(false); }
          if (change === 'screen') capture.screenChanged();
          if (change === 'done') capture.receive({ deviceId: 'phone', action: 'ime_action' }, screen, 3);
          if (change === 'hidden') active = false;
          if (change === 'secure') return tree({ ...inputField, secure: true });
          if (change === 'focus') return tree({ ...inputField, identifier: 'other' });
          if (change === 'corrected') return tree({ ...inputField, value: 'intermediate' });
          if (change === 'error') throw new Error('disconnected');
        }
        return tree(inputField);
      }, () => active, async () => {});
      assert.equal(result, false, change);
      assert.equal(inputs().size, 0, change);
      assert.equal(reads, change === 'corrected' ? 2 : at, change);
    }
  }
});

test('final field values stay outside the draft and preflight, and only enter YAML on an explicit choice', async () => {
  const capture = new FlowCapture(true);
  const original = addField(capture);
  assert.equal(capture.readField(original, 1, tree(inputField)), true);
  const retained = capture.getSnapshot().steps;
  assert.notEqual(original, capture.getSnapshot().steps);
  assert.equal(JSON.stringify(capture.getSnapshot()).includes(inputField.value!), false);
  assert.equal(savedFile(capture).yaml.includes(inputField.value!), false);
  assert.deepEqual(savedFile(capture).secrets, ['INPUT_1']);
  capture.renameInput(1, 'QUERY');
  assert.equal(capture.fields.forReplay(retained).size, 0);
  capture.replaceContents(1, false);
  assert.deepEqual(capture.selection().steps[1], { type: { secret: 'QUERY', clear: true } });
  for (const mode of ['match', 'verify'] as const) {
    const { steps } = capture.selection();
    const inputs = capture.fields.forReplay(steps);
    const trial = run(steps);
    assert.equal(await replayFlow({ ...trial.options, mode, capture, inputs }), 'passed');
    assert.equal(inputs.size, 0);
    assert.deepEqual(trial.messages(), [
      { mode: 'check', step: steps[0] }, { mode: 'check', step: steps[1] },
      { mode, step: steps[0] }, { mode, step: steps[1], input: inputField.value },
    ]);
    assert.ok(!JSON.stringify(trial.events).includes(inputField.value!));
  }
  assert.equal(capture.changeField(1, 'text'), true);
  assert.ok(savedFile(capture).yaml.includes(JSON.stringify({ type: { text: inputField.value, clear: true } })));
  assert.deepEqual(savedFile(capture).secrets, []);
  assert.equal(capture.changeField(1, 'secret'), true);
  assert.deepEqual(savedFile(capture).secrets, ['QUERY']);
  assert.equal(savedFile(capture).yaml.includes(inputField.value!), false);
  assert.equal(capture.changeField(1, 'forget'), true);
  assert.equal(capture.fields.forReplay(capture.selection().steps).size, 0);
});

test('reading a field rejects secure, ambiguous, clipped, masked, sensitive and incomplete results', () => {
  const capture = new FlowCapture(true);
  const draft = addField(capture);
  for (const sample of [tree(inputField, inputField), tree(inputField, { ...inputField, identifier: 'other' }),
    tree(inputField, { ...button, identifier: inputField.identifier }), { ...tree(inputField), omitted: 1 },
    tree({ ...inputField, role: 'SecureTextField' }), tree({ ...inputField, role: 'WebArea' }), tree({ ...inputField, secure: true }),
    tree({ ...inputField, traits: ['focused', 'nonSecure', 'secure'] }), tree({ ...inputField, traits: ['focused'] }),
    tree({ ...inputField, traits: ['nonSecure'] }), tree({ ...inputField, enabled: false }), tree({ ...inputField, identifier: 'wrong' }),
    tree({ ...inputField, frame: { ...button.frame!, x: -1 } }), tree({ ...inputField, frame: { ...button.frame!, height: 200 } }),
    tree({ ...inputField, value: '•●•' }), tree({ ...inputField, value: 'secret\0' }), tree({ ...inputField, value: '한'.repeat(500) }),
    tree({ ...inputField, value: '••••a' }), tree({ ...inputField, value: '***1234' }),
    tree({ ...inputField, traits: ['secureTextField', 'focused', 'secure'] }),
    tree({ ...inputField, traits: ['focused', 'nonSecure', 'secureTextField'] }),
    tree({ ...inputField, traits: 'focused nonSecure' as unknown as string[] }),
    tree({ ...inputField, value: undefined }), tree({ ...inputField, value: '' }),
    tree({ ...inputField, secure: 'false' as unknown as boolean }), tree({ ...inputField, identifier: {} as string }),
    tree(inputField, { ...button, traits: 'focused' as unknown as string[] }),
    tree({ ...inputField, frame: { ...button.frame!, width: '1' as unknown as number } }),
    tree({ ...inputField, value: 'SEARCH' }), tree({ ...inputField, label: 'Credit card' }), tree({ ...inputField, hint: inputField.value }),
    tree({ ...button, role: 'SecureTextField', children: [inputField] }), tree({ ...button, role: 'WebView', children: [inputField] }),
    tree({ ...button, identifier: 'otp', children: [inputField] }),
    ...['Sheet', 'Dialog', 'Alert', 'WebArea', 'FlutterView'].map(role => tree({ ...button, role, children: [inputField] }))]) {
    assert.equal(capture.readField(draft, 1, sample), false);
    assert.equal(capture.fields.forReplay(draft).size, 0);
  }
  const protectedInput = { ...inputField, identifier: 'password' };
  assert.equal(capture.readField(addField(capture, protectedInput), 3, tree(protectedInput)), false);
});

test('a field read belongs to one paused draft and cannot attach to a replaced, refused or stale step', () => {
  for (const change of ['resume', 'edit', 'rename', 'refuse', 'remove', 'screen', 'append', 'other action', 'paused input']) {
    const capture = new FlowCapture(false);
    const draft = addField(capture);
    if (change === 'resume') capture.setPaused(false);
    if (change === 'edit') capture.edit([...draft]);
    if (change === 'rename') capture.renameInput(1, 'ANOTHER');
    if (change === 'refuse') capture.refused();
    if (change === 'remove') capture.splice(0, 1);
    if (change === 'screen') capture.screenChanged();
    if (change === 'append') capture.replaceContents(1, false);
    if (change === 'other action') capture.splice(2, 0, 'back');
    if (change === 'paused input') capture.receive({ deviceId: 'phone', action: 'private' }, screen, 4);
    assert.equal(capture.readField(draft, 1, tree(inputField)), false, change);
    assert.equal(capture.fields.forReplay(capture.selection().steps).size, 0);
  }
});

test('only two confirmed identical field values may share a secret; renaming and trimming retain the correct values', () => {
  for (const same of [true, false]) {
    const capture = new FlowCapture(false);
    assert.ok(capture.readField(addField(capture), 1, tree(inputField)));
    const second = { ...inputField, identifier: 'confirm', value: same ? inputField.value : 'Another value' };
    const draft = addField(capture, second);
    capture.renameInput(3, 'INPUT_1');
    assert.deepEqual(capture.getSnapshot().steps, draft);
    assert.ok(capture.readField(draft, 3, tree(second)));
    capture.renameInput(3, 'INPUT_1');
    assert.deepEqual(savedFile(capture).secrets, same ? ['INPUT_1'] : ['INPUT_1', 'INPUT_2']);
    assert.equal(capture.changeField(3, 'text'), !same);
    if (same) {
      assert.equal(capture.changeField(1, 'forget'), false);
      capture.renameInput(3, 'SEPARATE');
      assert.equal(capture.changeField(3, 'text'), false);
    }
    capture.splice(0, 2);
    assert.deepEqual([...capture.fields.forReplay(capture.selection().steps)], [[same ? 'SEPARATE' : 'INPUT_2', second.value]]);
    assert.equal(capture.changeField(1, 'text'), true);
    assert.deepEqual(savedFile(capture).secrets, []);
  }
});

test('variable references cannot become literal text and reading a secret protects matching earlier text', () => {
  const capture = new FlowCapture(false);
  const variable = { ...inputField, value: '${TOKEN}' };
  assert.ok(capture.readField(addField(capture), 1, tree(variable)));
  assert.equal(capture.changeField(1, 'text'), false);
  assert.ok(capture.readField(addField(capture), 3, tree(inputField)));
  assert.ok(capture.changeField(3, 'text'));
  const second = { ...inputField, identifier: 'confirm', value: 'Tether' };
  assert.ok(capture.readField(addField(capture, second), 5, tree(second)));
  assert.deepEqual(savedFile(capture).secrets, ['INPUT_1', 'INPUT_2', 'INPUT_3']);
  assert.doesNotMatch(savedFile(capture).yaml, /TOKEN|Tether/);
});

test('renaming never merges unknown private inputs, including ones captured later', () => {
  const capture = new FlowCapture(false);
  const type = () => capture.receive({ deviceId: 'phone', action: 'private' }, screen, 10);
  type();
  capture.setPaused(true);
  for (const invalid of ['TETHER_HUB_API_TOKEN', '', '9TEST', 'MY-NAME', 'two words', 'bad\nname', '${VAR}']) {
    assert.ok(inputNameError(capture.getSnapshot().steps, 0, invalid));
    capture.renameInput(0, invalid);
    assert.deepEqual(capture.getSnapshot().steps, [typed]);
  }
  capture.renameInput(0, 'INPUT_2');
  capture.setPaused(false);
  type();
  capture.renameInput(1, 'INPUT_2');
  assert.deepEqual(inputNames(capture.getSnapshot().steps), ['INPUT_2', 'INPUT_3']);
  capture.renameInput(0, '_TEST_1');
  assert.deepEqual(inputNames(capture.getSnapshot().steps), ['_TEST_1', 'INPUT_3']);
  assert.ok(!flowFile('', '', capture.getSnapshot().steps, '').yaml.includes('INPUT_2'));
});

test('export applies the CLI file limit in bytes, including multibyte labels and YAML escapes', () => {
  const base = new TextEncoder().encode(flowFile('Demo', '', ['back'], '').yaml).length;
  const title = 'Demo' + 'a'.repeat(1048576 - base - 4);
  assert.equal(flowFile(title + '🍎', '', ['back'], '').tooLarge, false);
  assert.equal(flowFile(title + '🍎x', '', ['back'], '').tooLarge, true);
  assert.equal(flowFile(title + '\u2028', '', ['back'], '').tooLarge, false);
  assert.equal(flowFile(title + '\u2028x', '', ['back'], '').tooLarge, true);
});

test('YAML shows invisible controls and icon glyphs as code points without splitting words or joined emoji', () => {
  const text = 'می\u200cروم · 👩🏽‍💻 · 🏳️‍🌈 · Đã lưu';
  const label = `${text} \u200b\u202e\ue123\u{f01f0}\u200d`;
  const { yaml } = flowFile('Example\u2066', 'demo\u200b', [{ visible: { label, exact: true } }, { tap: { id: '\\u200b' } }], '');
  assert.ok(yaml.includes(text));
  assert.ok(yaml.includes('\\u200B\\u202E\\uE123\\U000F01F0\\u200D'));
  assert.ok(yaml.includes('"Example\\u2066"'));
  assert.ok(yaml.includes('"demo\\u200B"'));
  assert.ok(yaml.includes('"id":"\\\\u200b"'));
  assert.doesNotMatch(yaml, /[\u200b\u2066\u202e\p{Co}]/u);
});

test('cancellation targets the pending request once and ignores a late successful result', async () => {
  for (const pending of [1, 3]) {
    const replay = run(['back', typed], async call => {
      if (call.requestId === pending) {
        replay.controller.abort();
        replay.controller.abort();
      }
      return reply(call.requestId <= 2 ? ready : passed);
    }, 'sensitive');
    assert.equal(await replayFlow(replay.options), 'stopped');
    assert.equal(replay.calls.length, pending + 1);
    assert.equal(replay.calls.at(-1)?.tool, 'flow_cancel');
    assert.deepEqual(replay.messages().at(-1), { requestId: pending });
    assert.equal(replay.inputs.size, 0);
    assert.ok(!replay.events.some(event => event.result));
  }
});

test('starting cancelled and replacing a device during preflight both refuse subsequent actions', async () => {
  const replay = run(['back']);
  replay.controller.abort();
  assert.equal(await replayFlow(replay.options), 'stopped');
  assert.equal(replay.calls.length, 0);
  let current = screen;
  const changed = run(['back'], () => { current = { ...screen, deviceId: 'other' }; return reply(ready); });
  assert.equal(await replayFlow({ ...changed.options, screen: () => current }), 'stopped');
  assert.equal(changed.calls.length, 1);
});

test('only a unique, enabled, non-private control on the recorded viewport can be proposed', () => {
  assert.equal(matchPress(press, tree(button), screen), 'save');
  for (const controls of [tree(), tree(button, button), tree(button, { ...button, identifier: 'other' }),
    tree({ ...button, enabled: false }), tree({ ...button, role: 'keyboard' }),
    tree({ ...button, role: 'secureTextField', children: [button] }), tree({ ...button, identifier: 'not safe' }),
    tree({ ...button, frame: { x: 0, y: 0, width: 100, height: 200 } }), { ...tree(button), omitted: 1 },
    { ...tree(button), screen: { width: 200, height: 100 } }]) {
    assert.equal(matchPress(press, controls, screen), undefined);
  }
  assert.equal(matchPress(press, tree(button), { ...screen, pointHeight: 201 }), undefined);
  assert.equal(matchPress({ tap: { id: 'other' } }, tree(button), screen), undefined);
});

test('an overlapping sibling action without a unique ID cannot redirect capture or Match', async () => {
  const overlay: TreeElement = { role: 'Switch', path: '0.2', frame: { x: 20, y: 15, width: 10, height: 10 }, children: [] };
  const other = { ...overlay, path: '0.3', identifier: 'repeat', frame: { x: 20, y: 100, width: 10, height: 10 } };
  function tap(source: ElementTree, positions: boolean) {
    const capture = new FlowCapture(positions);
    capture.matchNext(matchTargets(source, screen, true), 0);
    for (const phase of ['began', 'ended'] as const) {
      const touch = { phase, finger: 0, x: 0.25, y: 0.1 };
      capture.receive({ deviceId: screen.deviceId, touches: [touch] }, screen, phase === 'began' ? 10 : 50);
    }
    return capture.getSnapshot();
  }

  // The original tap at y=20 misses this one, but rounding its offset to 0.3333 lands just inside.
  const edge = { ...overlay, role: 'Button', frame: { x: 20, y: 10, width: 10, height: 10 } };
  for (const source of [tree(button, overlay), tree({ ...overlay, identifier: 'repeat' }, button, other), tree(button, edge)]) {
    const allowed = tap(source, true);
    assert.deepEqual(allowed.steps, [press]);
    assert.equal(allowed.omitted, 0);
    const withheld = tap(source, false);
    assert.deepEqual(withheld.steps, []);
    assert.equal(withheld.omitted, 1);
    assert.equal(matchPress(press, source, screen), undefined);
    const replay = run([press], call => call.tool === 'describe_ui' ? reply(source) : reply(call.requestId === 1 ? ready : passed));
    assert.equal(await replayFlow({ ...replay.options, mode: 'match' }), 'passed');
    assert.deepEqual(replay.messages()[2], { mode: 'match', step: press });
    assert.equal(replay.events.at(-1)?.result?.id, undefined);
  }

  const beside = { ...overlay, frame: other.frame };
  const caption = { ...overlay, path: '0.1.0', role: 'StaticText', label: 'Save' };
  const clipped = { role: 'ScrollView', path: '0.4', frame: other.frame, children: [overlay] };
  for (const source of [tree(button, beside), tree(button, clipped), tree({ ...button, children: [caption] })]) {
    assert.equal(matchPress(press, source, screen), 'save');
    assert.deepEqual(tap(source, true).steps, [{ tap: { id: 'save', at: [0.5, 0.3333] } }]);
    assert.deepEqual(tap(source, false).steps, [{ tap: { id: 'save' } }]);
  }
});

test('Match sends the original position, proposes an ID and only suggests effects repeated on Verify', async () => {
  const after = { ...button, identifier: 'saved' };
  const samples = [tree(button), tree(after), tree(after)];
  const replay = run([press], call => call.tool === 'describe_ui' ? reply(samples.shift()) : reply(call.requestId === 1 ? ready : passed));
  assert.equal(await replayFlow({ ...replay.options, mode: 'match', observe: true }), 'passed');
  assert.deepEqual(replay.messages()[2], { mode: 'match', step: press });
  const result = replay.events.at(-1)!.result!;
  assert.equal(result.id, 'save');
  assert.deepEqual(result.at, [0.5, 0.3333]);
  assert.equal(result.observed?.length, 2);
  const capture = new FlowCapture(true);
  capture.edit([press]);
  capture.editPress(0, { id: result.id!, matched: true, at: result.at });
  const matched = capture.getSnapshot().steps[0] as Press;
  assert.deepEqual(matched, { tap: { id: 'save', at: [0.5, 0.3333] } });
  capture.observeMatch(matched, result.observed!);
  assert.deepEqual(capture.suggestions(matched), []);
  capture.editPress(0, { changes: [{ list: 'gone', item: { id: 'save' } }] });
  const edited = capture.getSnapshot().steps[0] as Press;
  capture.confirmChanges(edited, [{ list: 'appear', item: { id: 'saved' } }, { list: 'gone', item: { id: 'different' } }]);
  assert.deepEqual(capture.suggestions(edited), [{ list: 'appear', item: { id: 'saved' } }]);
  assert.ok(!flowFile('test', '', [edited], '').yaml.includes('saved'));
  capture.forgetObservations();
  capture.confirmChanges(edited, result.observed!);
  assert.deepEqual(capture.suggestions(edited), []);
});

test('hiding while observing a touch prevents another screen read and the next action', async () => {
  const replay = run([press, 'back'], call => call.tool === 'describe_ui' ? reply(tree(button)) : reply(call.requestId <= 2 ? ready : passed));
  assert.equal(await replayFlow({ ...replay.options, observe: true, wait: async () => replay.controller.abort() }), 'stopped');
  assert.deepEqual(replay.calls.map(call => call.tool), ['flow_step', 'flow_step', 'describe_ui', 'flow_step']);
});

test('Verify separates unavailable observations from unchanged screens without turning either into a failed press', async () => {
  for (const failure of ['before', 'after', 'later', 'error', 'size', 'none']) {
    let reads = 0;
    const replay = run([{ tap: { id: 'save' } }], call => {
      if (call.tool === 'flow_step') return reply(call.requestId === 1 ? ready : passed);
      const phase = ['before', 'after', 'later'][reads++];
      if (phase === failure) return reply({ ...tree(button), omitted: 1 });
      if (phase === 'after' && failure === 'error') throw new Error('Private server message');
      if (phase === 'later' && failure === 'size') return reply({ ...tree(button), screen: { width: 200, height: 100 } });
      return reply(tree(button));
    });
    assert.equal(await replayFlow({ ...replay.options, observe: true }), 'passed');
    assert.deepEqual(replay.events.at(-1)?.result?.observed, failure === 'none' ? [] : null);
    assert.equal(reads, failure === 'before' ? 1 : ['after', 'error'].includes(failure) ? 2 : 3);
    assert.doesNotMatch(JSON.stringify(replay.events), /Private server/);
  }
});

test('ID repairs are deterministic and bounded to three unique, enabled, on-screen controls on a complete nonprivate screen', () => {
  const item = (identifier: string) => ({ ...button, identifier, label: 'save', hint: 'save', value: 'save' });
  const available = [item('saveAs'), item('saveNow'), item('SAVE'), item('saves'), item('save-old'), item('unrelated')];
  const rejected = [item('save1'), item('save1'), { ...item('save2'), enabled: false }, item('save3000'),
    { ...item('save4'), frame: { ...button.frame!, y: 220 } }, item('save${KEY}'), item('save' + 'a'.repeat(33)),
    { ...item('list'), role: 'ScrollView', children: [{ ...item('save5'), frame: { ...button.frame!, y: 80 } }] }];
  const result = repairIds('save', tree(...available, ...rejected), screen);
  assert.deepEqual(result, ['SAVE', 'saves', 'saveAs']);
  assert.deepEqual(repairIds('save', tree(...available.reverse(), ...rejected), screen), result);
  assert.deepEqual(repairIds('save', tree(...rejected), screen), []);
  for (const source of [tree(...available, item('save')), tree(...available, { ...item('field'), role: 'TextField' }),
    tree(...available, { ...item('field'), secure: true }), { ...tree(...available), omitted: 1 },
    { ...tree(...available), screen: { width: 200, height: 100 } }]) {
    assert.deepEqual(repairIds('save', source, screen), []);
  }
  for (const invalid of ['s', 'token', 'save password', 'save${TOKEN}']) assert.deepEqual(repairIds(invalid, tree(...available), screen), []);
});

test('a missing target gets fresh local suggestions only in opted-in Verify, never a retry or another step', async () => {
  const missing = { status: 'failed', elapsed_ms: 10000, evidence: {}, message: 'no visible element matched', repairs: ['untrusted'] };
  for (const mode of ['match', 'verify', 'long', 'private', 'disabled', 'delivered', 'covered', 'denied', 'stop']) {
    const action: Press = mode === 'long' ? { long_press: { target: { id: 'save' }, duration_ms: 500 } } : { tap: { id: 'save' } };
    const actions: ReplayStep[] = [action, mode === 'private' ? typed : 'back'];
    let reads = 0;
    const replay = run(actions, call => {
      if (call.tool === 'describe_ui') {
        if (++reads === 1) return reply(tree(button));
        if (mode === 'denied') throw new Error('sensitive');
        if (mode === 'stop') replay.controller.abort();
        return reply(tree({ ...button, identifier: 'saveNow', label: 'sensitive' }));
      }
      if (JSON.parse(call.argumentsJson).mode === 'check') return reply(ready);
      if (mode === 'delivered') return reply({ ...missing, evidence: { reach: 'delivered' } });
      if (mode === 'covered') return reply({ ...missing, message: 'Target covered' });
      return reply(missing);
    }, mode === 'private' ? 'secret' : undefined);
    assert.equal(await replayFlow({ ...replay.options, mode: mode === 'match' ? 'match' : 'verify', observe: mode !== 'disabled' }),
      mode === 'stop' ? 'stopped' : 'failed');
    const suggested = mode === 'verify' || mode === 'long';
    assert.deepEqual(replay.events.at(-1)?.result?.repairs, suggested ? ['saveNow'] : undefined);
    assert.equal(reads, suggested || mode === 'denied' || mode === 'stop' ? 2 : ['private', 'disabled'].includes(mode) ? 0 : 1);
    assert.equal(replay.calls.filter(call => call.tool === 'flow_step').length, 3);
    assert.doesNotMatch(JSON.stringify(replay.events), /sensitive|secret|untrusted/);
  }
});

function picturedCapture() {
  const capture = new FlowCapture(true);
  const picture = { width: 40, height: 80, status: 10, pixels: new Uint8ClampedArray(40 * 80 * 4) };
  for (const phase of ['began', 'ended'] as const) {
    capture.receive({ deviceId: screen.deviceId, touches: [{ finger: 0, x: 0.25, y: 0.1, phase }] }, screen, 1, picture);
  }
  capture.setPaused(true);
  return capture;
}

test('Match validates all steps and sends startup actions before comparing, and re-reads the selector only after consent', async () => {
  const capture = picturedCapture();
  const actions = flowSteps(capture.getSnapshot().steps, 'com.example.App', true);
  let accepted = false;
  let comparisons = 0;
  const replay = run([...actions], call => {
    if (call.tool === 'describe_ui') {
      if (accepted) return reply(tree(button));
      comparisons++;
      return reply(tree({ ...button, role: 'SecureTextField' }));
    }
    return reply(JSON.parse(call.argumentsJson).mode === 'check' ? ready : passed);
  });
  let frames = 0;
  const outcome = await replayFlow({ ...replay.options, mode: 'match', pictures: {
    capture, frame: () => { frames++; return null; }, decide: async mismatch => {
      assert.equal(mismatch.current, null);
      assert.equal(comparisons, 7);
      assert.equal(replay.events.at(-1)?.phase, 'comparing');
      assert.equal(replay.events.at(-1)?.index, 2);
      assert.deepEqual(replay.messages().filter(message => message.mode === 'match').map(message => message.step), actions.slice(0, 2));
      accepted = true;
      return true;
    },
  } });
  assert.equal(frames, 0);
  assert.equal(outcome, 'passed');
  assert.equal(replay.events.at(-1)?.result?.id, 'save');
  assert.equal(replay.calls.at(-2)?.tool, 'describe_ui');
  assert.deepEqual(replay.messages().at(-1), { mode: 'match', step: press });
  assert.doesNotMatch(JSON.stringify(replay.calls), /picture|pixels/);
});

test('declining, aborting or replacing the draft during comparison never sends the held action', async () => {
  for (const mode of ['decline', 'abort', 'replace', 'disconnect']) {
    const capture = picturedCapture();
    const replay = run([...capture.getSnapshot().steps], call => {
      if (call.tool === 'flow_step') return reply(ready);
      if (mode === 'disconnect') {
        replay.controller.abort();
        return new Promise<RemoteResult>(() => {});
      }
      return reply(tree(button));
    });
    const outcome = await replayFlow({ ...replay.options, mode: 'match', pictures: {
      capture, frame: () => null, decide: async () => {
        if (mode === 'abort') replay.controller.abort();
        if (mode === 'replace') capture.edit(['back']);
        return mode !== 'decline';
      },
    } });
    assert.equal(outcome, 'stopped');
    assert.deepEqual(replay.messages().filter(message => message.mode), [{ mode: 'check', step: press }]);
    assert.equal(replay.events.some(event => event.result), false);
  }
});

test('Verify and Match containing private steps skip picture reads, even with previews in the draft', async () => {
  for (const mode of ['match', 'verify'] as const) {
    const capture = picturedCapture();
    if (mode === 'match') capture.splice(1, 0, typed);
    const replay = run([...capture.getSnapshot().steps], undefined, 'sample');
    let accesses = 0;
    const result = await replayFlow({ ...replay.options, mode, pictures: {
      capture, frame: () => { accesses++; return null; }, decide: async () => { accesses++; return true; },
    } });
    assert.equal(result, 'passed');
    assert.equal(accesses, 0);
    assert.ok(replay.calls.every(call => call.tool === 'flow_step'));
    assert.ok(!replay.events.some(event => event.phase === 'comparing'));
    assert.equal(replay.inputs.size, 0);
  }
});

function retryDraft() {
  const capture = new FlowCapture(true);
  for (const start of [0, 800]) {
    const picture = { width: 40, height: 80, status: 10, pixels: new Uint8ClampedArray(40 * 80 * 4) };
    for (const phase of ['began', 'ended'] as const) {
      capture.receive({ deviceId: 'phone', touches: [{ phase, finger: 0, x: start === 0 ? 0.22 : 0.25, y: 0.1 }] }, screen,
        start + (phase === 'began' ? 0 : 50), picture);
    }
  }
  capture.setPaused(true);
  capture.chooseTaps(new Map([[0, false]]));
  return capture;
}

test('Match compares and names the surviving retry after clear and launch; restoring the first tap does not move that ID', async () => {
  const capture = retryDraft();
  const selection = capture.selection();
  assert.deepEqual(selection.positions, [1]);
  const actions = flowSteps(selection.steps, 'com.example.App', true);
  const replay = run([...actions], call => call.tool === 'describe_ui' ? reply(tree(button))
    : reply(JSON.parse(call.argumentsJson).mode === 'check' ? ready : passed));
  let compared = -1;
  const outcome = await replayFlow({ ...replay.options, mode: 'match', pictures: {
    capture, frame: () => null, decide: async mismatch => {
      compared = mismatch.recorded === capture.picture(1) ? 1 : 0;
      return true;
    },
  } });
  assert.equal(outcome, 'passed');
  assert.equal(compared, 1);
  assert.deepEqual(replay.messages().filter(message => message.mode === 'match').map(message => message.step), actions);
  const final = replay.events.at(-1)!;
  assert.equal(final.result?.id, 'save');
  capture.chooseTaps(new Map([[0, true]]));
  capture.editPress(selection.positions[final.index - 2], { id: final.result!.id! });
  const edited = capture.selection();
  assert.deepEqual(edited.steps, [{ tap: [0.22, 0.1], viewport: [100, 200] }, { tap: { id: 'save' } }]);
  const verify = run([...edited.steps]);
  assert.equal(await replayFlow(verify.options), 'passed');
  assert.deepEqual(verify.messages().filter(message => message.mode === 'verify').map(message => message.step), edited.steps);
});

test('stale or unfiltered drafts cannot replay and restoring an excluded tap at a mismatch invalidates pending permission', async () => {
  const capture = retryDraft();
  const stale = run([...capture.getSnapshot().steps]);
  assert.equal(await replayFlow({ ...stale.options, mode: 'match', pictures: {
    capture, frame: () => null, decide: async () => true,
  } }), 'failed');
  assert.equal(stale.calls.length, 0);
  const replay = run(capture.selection().steps, call => call.tool === 'describe_ui' ? reply(tree(button)) : reply(ready));
  const outcome = await replayFlow({ ...replay.options, mode: 'match', pictures: {
    capture, frame: () => null, decide: async () => { capture.chooseTaps(new Map([[0, true]])); return true; },
  } });
  assert.equal(outcome, 'stopped');
  assert.equal(capture.selection().steps.length, 2);
  assert.deepEqual(replay.messages().filter(message => message.mode).map(message => message.mode), ['check']);
});

test('switch intent is sent once and an independent checked assertion still runs', async () => {
  const target = { id: 'sound' };
  for (const step of [{ turnOn: target }, { turnOff: target }, { turn_on: target }, { turn_off: target }]) {
    const check = { visible: { ...target, checked: 'turnOn' in step || 'turn_on' in step } };
    for (const evidence of [{ state_change: 'already_satisfied' },
      { state_change: 'changed', reach: 'verified', effect: 'confirmed' }]) {
      const trial = run([step, check], call => {
        const { mode, step: value } = JSON.parse(call.argumentsJson);
        if (mode === 'check') return reply(ready);
        return reply({ ...passed, evidence: 'visible' in value ? {} : evidence });
      });
      assert.equal(await replayFlow(trial.options), 'passed');
      assert.deepEqual(trial.messages(), ['check', 'verify'].flatMap(mode => [step, check].map(step => ({ mode, step }))));
      const results = trial.events.flatMap(row => row.result ? [row.result] : []);
      assert.equal(results[0].evidence.state_change, evidence.state_change);
      assert.equal(results[1].evidence.state_change, undefined);
    }
  }
});

test('a switch never falls back to a plain press on a missing or contradictory result', async () => {
  const steps = [{ turn_on: { id: 'sound' } }, { visible: { id: 'sound', checked: true } }];
  for (const evidence of [{}, { reach: 'verified' }, { state_change: 'changed', reach: 'unchecked', effect: 'confirmed' },
    { state_change: 'already_satisfied', reach: 'verified' }, { state_change: 'changed', reach: 'verified' },
    { state_change: 'uncertain' }, { state_change: 'refused' }]) {
    const trial = run(steps, call => reply(call.requestId < 3 ? ready : { ...passed, evidence }));
    assert.equal(await replayFlow(trial.options), 'failed');
    assert.equal(trial.calls.length, 3);
    assert.deepEqual(trial.messages().at(-1), { mode: 'verify', step: steps[0] });
  }
  for (const evidence of [{ state_change: 'refused' }, { state_change: 'uncertain' },
    { state_change: 'uncertain', reach: 'verified' }, { state_change: 'failed', reach: 'verified', effect: 'failed' }]) {
    const trial = run(steps, call => reply(call.requestId < 3 ? ready : { ...failed, evidence }));
    assert.equal(await replayFlow(trial.options), 'failed');
    assert.equal(trial.calls.length, 3);
    assert.equal(trial.events.at(-1)?.result?.evidence.state_change, evidence.state_change);
  }
});

type Row = Omit<TreeElement, 'children' | 'path'> & { parent?: number };
interface IntentCase {
  name: string;
  screen: ElementTree['screen'];
  point: [number, number];
  before: Row[];
  after: Row[];
  later?: Row[];
  holdMs?: number;
  expected: ReplayStep;
}

const examples: IntentCase[] = JSON.parse(readFileSync(new URL('../../../../Scripts/fixtures/flow-capture.json', import.meta.url), 'utf8'));

function fixtureTree(example: IntentCase, rows: Row[]) {
  const root: TreeElement = { path: '0', children: [] };
  const elements: TreeElement[] = [];
  for (const { parent, ...data } of rows) {
    const owner = parent === undefined ? root : elements[parent];
    const element: TreeElement = { ...data, children: [], path: owner.path + '.' + owner.children.length };
    elements.push(element);
    owner.children.push(element);
  }
  return { screen: example.screen, root, omitted: 0 };
}

async function recorded(example: IntentCase, options: { stale?: boolean; interrupt?: boolean; slow?: boolean; positions?: boolean } = {}) {
  const { width, height } = example.screen;
  const landscape = width > height;
  const display: CaptureScreen = { ...screen, orientation: landscape ? 'landscapeLeft' : 'portrait',
    pointWidth: landscape ? height : width, pointHeight: landscape ? width : height };
  const first = fixtureTree(example, example.before);
  const second = fixtureTree(example, example.after);
  const last = fixtureTree(example, example.later ?? example.after);
  const capture = new FlowCapture(options.positions ?? true);
  capture.matchNext(matchTargets(first, display, true), 0);
  const time = (options.stale ? 4000 : 10) + (example.holdMs ?? 40);
  const [x, y] = [example.point[0] / width, example.point[1] / height];
  for (const phase of ['began', 'ended'] as const) {
    const touch = { phase, finger: 0, x: landscape ? 1 - y : x, y: landscape ? x : y };
    capture.receive({ deviceId: display.deviceId, touches: [touch] }, display,
      phase === 'began' ? time - (example.holdMs ?? 40) : time);
  }
  const press = capture.getSnapshot().steps[0];
  assert.ok(isPress(press), example.name);
  const initial = effectSample(first)!;
  const trees = [second, last];
  await observeChanges(initial, async () => trees.shift()!, () => !options.interrupt || trees.length > 0,
    async () => {}, undefined, (after, later) => {
      if ('tap' in press && 'id' in press.tap) {
        capture.observedSwitch(press, transition(press.tap.id, initial, after, later, options.slow ? 3001 : 2000), time);
      }
    });
  capture.setPaused(true);
  return { display, capture, first, second, last, press };
}

async function matchRecorded(draft: Awaited<ReturnType<typeof recorded>>, reach = 'verified', refuse = false) {
  const { display, capture, first, second, last } = draft;
  const selection = capture.selection();
  const actions = [...flowSteps(selection.steps, '', false, selection.rotation)];
  const reads = [first, second, last];
  const replay = run(actions, call => {
    if (call.tool === 'describe_ui') return reply(reads.shift());
    const { mode } = JSON.parse(call.argumentsJson);
    if (mode === 'check') return reply(refuse ? { status: 'refused' } : ready);
    return reply({ ...passed, evidence: { reach } });
  });
  capture.startMatch();
  const status = await replayFlow({ ...replay.options, screen: () => display, mode: 'match', observe: true, capture });
  return { replay, status, result: replay.events.at(-1)?.result };
}

for (const example of examples) {
  test('Browser and MCP capture the same YAML action · ' + example.name, async () => {
    const draft = await recorded(example);
    const { capture, display, press } = draft;
    const { status, result } = await matchRecorded(draft);
    assert.equal(status, 'passed');
    const expected = example.expected;
    const intent = typeof expected === 'object' && ('turn_on' in expected || 'turn_off' in expected);
    const wanted = intent ? 'turn_on' in expected : undefined;
    assert.equal(result?.checked, wanted);
    assert.equal(capture.getSnapshot().steps[0], press, 'a verified suggestion still needs consent');
    if (wanted !== undefined) {
      capture.applySwitch(0, press, wanted);
      capture.splice(1, 0, { visible: { id: 'sound', checked: wanted } });
    }
    const { steps } = capture.selection();
    const yaml = flowFile('Intent', '', steps, '').yaml;
    const rows = yaml.split('\n').filter(line => line.startsWith('  - ')).map(line => JSON.parse(line.slice(4)));
    assert.deepEqual(rows[0], expected);
    if (wanted === undefined) return;
    assert.deepEqual(rows[1], { visible: { id: 'sound', checked: wanted } });
    for (const changed of [false, true]) {
      const verification = run([...steps], call => {
        const { step, mode } = JSON.parse(call.argumentsJson);
        if (mode === 'check') return reply(ready);
        const evidence = step.visible ? {} : changed ? { state_change: 'changed', reach: 'verified', effect: 'confirmed' }
          : { state_change: 'already_satisfied' };
        return reply({ ...passed, evidence });
      });
      assert.equal(await replayFlow({ ...verification.options, capture, screen: () => display }), 'passed');
      assert.deepEqual(verification.messages().filter(action => action.mode === 'verify').map(action => action.step), rows);
    }
  });
}

test('unrepresentable contact times cannot leave a tap or an invalid swipe in the draft', () => {
  for (const endX of [0.2, 0.8]) {
    for (const [start, end] of [[NaN, 760], [10, NaN], [10, 9], [10, Infinity], [10, 60011]]) {
      const capture = new FlowCapture(true);
      const touch = (phase: 'began' | 'ended', x: number) => ({
        deviceId: screen.deviceId, touches: [{ finger: 0, phase, x, y: 0.125 }],
      });
      capture.receive(touch('began', 0.2), screen, start);
      capture.receive(touch('ended', endX), screen, end);
      assert.deepEqual(capture.getSnapshot().steps, [], [start, end, endX].join(', '));
      assert.equal(capture.getSnapshot().omitted, 1);
      capture.receive(touch('began', 0.2), screen, 70000);
      capture.receive(touch('ended', 0.2), screen, 70750);
      assert.deepEqual(capture.getSnapshot().steps, [
        { long_press: { target: [0.2, 0.125], duration_ms: 750 }, viewport: [100, 200] },
      ]);
    }
  }
});

test('a near-center point never becomes a checked action through rounding or Match', async () => {
  const exact = await recorded(examples[0]);
  assert.equal((await matchRecorded(exact)).result?.checked, true);
  const near = await recorded({ ...examples[0], point: [80.001, 100] });
  const original: Press = { tap: [80.001 / 400, 0.125], viewport: [400, 800] };
  assert.equal(matchPress(original, near.first, near.display), undefined);
  assert.deepEqual(near.press, original);
  assert.equal(near.capture.reviewPress(near.press), true);
  assert.equal((await matchRecorded(near)).result?.checked, undefined);
  near.capture.applySwitch(0, near.press, true);
  assert.deepEqual(near.capture.selection().steps[0], original);
});

test('a held point at a scroll clip keeps its original position and duration', async () => {
  const parent = { role: 'ScrollView', frame: { x: 0, y: 0, width: 100, height: 200 } };
  const rows = [parent, { ...examples[0].before[0], parent: 0 }];
  for (const [width, height] of [[400, 800], [393, 852], [852, 393], [874, 402]]) {
    const sample = { ...examples[0], screen: { width, height }, before: rows, after: rows, holdMs: 750 };
    const inside = await recorded({ ...sample, point: [90, 100] });
    assert.deepEqual(inside.press, { long_press: { target: { id: 'sound' }, duration_ms: 750, at: [0.625, 0.5] } });
    for (const x of [99.999, 100, 100.001]) {
      const edge = await recorded({ ...sample, point: [x, 100] });
      const y = width > height ? 1 - (1 - 100 / height) : 100 / height;
      const original: Press = { long_press: { target: [x / width, y], duration_ms: 750 }, viewport: [width, height] };
      assert.deepEqual(edge.press, original, 'clip at ' + x + ' on width ' + width);
      assert.equal(edge.capture.reviewPress(edge.press), true);
      assert.equal(matchPress(original, edge.first, edge.display), undefined);
    }
  }
});

test('a control with its center clipped cannot be matched to an unpublished reference', async () => {
  for (const width of [81, 80, 79]) {
    const parent = { role: 'ScrollView', frame: { x: 0, y: 0, width, height: 200 } };
    const rows = [parent, { ...examples[0].before[0], parent: 0 }];
    const draft = await recorded({ ...examples[0], before: rows, after: rows, point: [60, 100] });
    const point: Press = { tap: [0.15, 0.125], viewport: [400, 800] };
    assert.deepEqual(draft.press, width > 80 ? { tap: { id: 'sound', at: [0.25, 0.5] } } : point);
    assert.equal(matchPress(point, draft.first, draft.display), width > 80 ? 'sound' : undefined);
  }
});

test('an unsafe match counts as omitted when the person has not allowed positions', () => {
  const display = { ...screen, pointWidth: 400, pointHeight: 800 };
  const parent = { role: 'ScrollView', frame: { x: 0, y: 0, width: 100, height: 200 } };
  const rows = [parent, { ...examples[0].before[0], parent: 0 }];
  const capture = new FlowCapture(false);
  let omitted = 0;
  for (const x of [80.001, 99.999, 100]) {
    capture.matchNext(matchTargets(fixtureTree(examples[0], rows), display, true), 0);
    for (const phase of ['began', 'ended'] as const) {
      const touch = { phase, finger: 0, x: x / 400, y: 0.125 };
      capture.receive({ deviceId: display.deviceId, touches: [touch] }, display, phase === 'began' ? 10 : 50);
    }
    assert.deepEqual(capture.getSnapshot().steps, []);
    assert.equal(capture.getSnapshot().omitted, ++omitted);
  }
});

test('withholding positions does not turn an off-center touch into a switch command', async () => {
  const exact = await recorded(examples[0], { positions: false });
  assert.equal((await matchRecorded(exact)).result?.checked, true);
  const offset = await recorded({ ...examples[0], point: [100, 90] }, { positions: false });
  assert.deepEqual(offset.press, { tap: { id: 'sound' } });
  assert.equal((await matchRecorded(offset)).result?.checked, undefined);
  offset.capture.applySwitch(0, offset.press, true);
  assert.equal(offset.capture.getSnapshot().steps[0], offset.press);
});

test('stale, interrupted, refused or unverified evidence leaves the switch press for review', async () => {
  for (const mode of ['stale', 'interrupted', 'slow', 'lost approval', 'unverified', 'different row', 'no frame', 'missing approval']) {
    const draft = await recorded(examples[0], { stale: mode === 'stale', interrupt: mode === 'interrupted', slow: mode === 'slow' });
    const { capture, press } = draft;
    if (mode === 'lost approval') capture.refused();
    if (mode === 'different row') draft.last.root.children[0].label = 'Other';
    if (mode === 'no frame') delete draft.last.root.children[0].frame;
    const { status, result, replay } = await matchRecorded(draft, mode === 'unverified' ? 'delivered' : 'verified', mode === 'missing approval');
    if (mode === 'missing approval') {
      assert.equal(status, 'failed');
      assert.deepEqual(replay.messages().map(message => message.mode), ['check']);
    }
    assert.equal(result?.checked, undefined, mode);
    capture.applySwitch(0, press, true);
    assert.equal(capture.getSnapshot().steps[0], press, mode);
    assert.equal(capture.reviewPress(press), true);
  }
});

test('Match keeps nested positions through Edit, independent expectations and Verify for taps and holds', async () => {
  const example = examples.find(item => item.name === 'Nested button near the right edge')!;
  const controls = fixtureTree(example, example.before);
  for (const hold of [false, true]) {
    const original: Press = hold ? { long_press: { target: [0.275, 0.1125], duration_ms: 800 }, viewport: [400, 800] }
      : { tap: [0.275, 0.1125], viewport: [400, 800] };
    const draft = new FlowCapture(true);
    draft.edit([original]);
    draft.setPaused(true);
    const display = { ...screen, pointWidth: 400, pointHeight: 800 };
    const match = run([original], call => call.tool === 'describe_ui' ? reply(controls) : reply(call.requestId === 1 ? ready : passed));
    assert.equal(await replayFlow({ ...match.options, capture: draft, mode: 'match', screen: () => display }), 'passed');
    const result = match.events.at(-1)!.result!;
    assert.equal(result.id, 'bookmark');
    assert.deepEqual(result.at, [0.875, 0.25]);
    draft.editPress(0, { id: result.id!, matched: true, at: result.at });
    draft.editPress(0, { id: 'renamed' });
    draft.editPress(0, { id: 'invalid', at: [2, -1] });
    draft.editPress(0, { changes: [{ list: 'appear', item: { id: 'confirmed' } }] });
    const { steps } = draft.selection();
    const target = { id: 'renamed' };
    const at = [0.875, 0.25];
    const expect = { appear: [{ id: 'confirmed' }] };
    assert.deepEqual(steps, [hold ? { long_press: { target, at, duration_ms: 800 }, expect } : { tap: { ...target, at }, expect }]);
    const verify = run([...steps], call => reply(call.requestId === 1 ? ready : { ...passed, evidence: { reach: 'verified', effect: 'confirmed' } }));
    assert.equal(await replayFlow({ ...verify.options, capture: draft, screen: () => display }), 'passed');
    assert.deepEqual(verify.messages().at(-1).step, steps[0]);
    assert.deepEqual(JSON.parse(flowFile('Edited', '', steps, '').yaml.split('  - ')[1]), steps[0]);
  }
});
