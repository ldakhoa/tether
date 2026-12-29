import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { TestContext } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { canClearApp, flowFile, flowInput, flowSteps } from '../../Web/src/lib/flowCapture.ts';
import { freshDeviceCommand, replayFlow } from '../../Web/src/lib/flowReplay.ts';
import { ManualCapture } from '../../Web/src/lib/manualCapture.ts';
import type { ActiveCapture } from '../../Web/src/lib/manualCapture.ts';

const target = { path: '/h/demo/', member: 'tester', device: 'phone', session: 'hold' };
const recovering = { path: target.path, member: target.member };
const screen = { deviceId: 'phone', streamId: 1, orientation: 'portrait', pointWidth: 100, pointHeight: 200 } as const;
const enabled = (context = 'first') => Response.json({ enabled: true, context });

/** Each call to watch replaces the previous stream, like the layout effect on the page. */
function tab(t: TestContext) {
  const recorder = new ManualCapture();
  let active: ActiveCapture | null = null;
  let stop: (() => void) | undefined;
  const page = { pathname: target.path };
  Object.defineProperty(globalThis, 'location', { configurable: true, value: page });
  t.after(() => { stop?.(); Reflect.deleteProperty(globalThis, 'location'); });
  t.mock.timers.enable({ apis: ['setTimeout', 'setInterval', 'Date'], now: 1_800_000_000_000 });
  const requests: { url: string; body: object }[] = [];
  const hub = { held: true, answer: async () => enabled() };
  t.mock.method(globalThis, 'fetch', async (url: string, init: RequestInit) => {
    requests.push({ url, body: JSON.parse(String(init.body)) });
    return hub.answer();
  });
  return {
    requests, hub, active: () => active,
    async tick(ms: number) { t.mock.timers.tick(ms); await setImmediate(); },
    async watch(next: Parameters<ManualCapture['watch']>[0] = target, offline = false) {
      stop?.();
      page.pathname = next.path;
      stop = recorder.watch(next, offline, () => hub.held, recording => { active = recording; });
      await setImmediate();
      return active;
    },
  };
}

test('an opted-in, paused range survives the same grant and two verified starts produce the same steps', async t => {
  const page = tab(t);
  page.hub.answer = async () => Response.json({ enabled: false });
  assert.equal(await page.watch(), null);
  page.hub.answer = async () => enabled();
  await page.tick(3000);
  const before = page.active()!;
  const capture = before.draft.capture;
  assert.equal(capture.getSnapshot().paused, false);
  const privateText = 'synthetic-private-value';
  capture.receive({ deviceId: 'phone', action: 'back' }, screen, 1);
  capture.receive(flowInput({ type: 'callTool', tool: 'open_url', deviceId: 'phone' })!, screen, 2);
  capture.receive(flowInput({ type: 'text', deviceId: 'phone', text: privateText })!, screen, 3);
  capture.receive({ deviceId: 'phone', action: 'back' }, screen, 4);
  capture.setPaused(true);
  capture.receive({ deviceId: 'phone', action: 'back' }, screen, 5);
  assert.equal(capture.getSnapshot().steps.length, 3);
  assert.equal(capture.getSnapshot().omitted, 1);
  assert.equal(capture.pictureCount, 0);
  assert.equal(capture.canObserve, false);

  assert.equal(await page.watch(recovering, true), null);
  const sent = page.requests.length;
  await page.tick(29_999);
  assert.equal(page.requests.length, sent);
  assert.equal(before.valid(), false);
  assert.equal(await before.check(), false);
  const after = (await page.watch())!;
  assert.equal(after.draft.capture, capture);
  assert.equal(capture.getSnapshot().paused, true);
  assert.equal(await after.check(), true);
  capture.splice(0, 1);
  capture.renameInput(0, 'ACCOUNT_PIN');
  const { steps, rotation } = capture.selection();
  const build = { id: 42, bundleId: 'com.example.Test' };
  assert.equal(canClearApp('com.example.Other', build), false);
  assert.equal(canClearApp(build.bundleId, build), true);
  const file = flowFile('Login', '', steps, build.bundleId, true, rotation);
  const expected = flowSteps(steps, build.bundleId, true, rotation);
  assert.deepEqual(file.yaml.split('\n').filter(line => line.startsWith('  - ')).map(line => JSON.parse(line.slice(4))), expected);
  assert.deepEqual(expected, [{ clear_state: build.bundleId }, { launch: build.bundleId },
    { type: { secret: 'ACCOUNT_PIN', clear: true } }, 'back']);
  assert.equal(freshDeviceCommand(file, build.id, 'ios', true),
    'tether-fleet flow run login.yaml --hub "$TETHER_HUB_URL" --build 42 --parallel 1 --reset device --allow-clear-state --secret ACCOUNT_PIN');

  for (let pass = 0; pass < 2; pass++) {
    assert.equal(await after.check(), true);
    const trace: object[] = [], progress: object[] = [];
    const inputs = new Map([['ACCOUNT_PIN', privateText]]);
    const result = await replayFlow({
      mode: 'verify', steps: expected, capture, inputs, screen: () => screen,
      signal: new AbortController().signal, observe: false, progress: row => progress.push(row),
      connection: { request: async make => {
        const call = make(trace.length + 1) as { argumentsJson: string; deviceId: string; tool: string };
        assert.equal(call.deviceId, 'phone');
        assert.equal(call.tool, 'flow_step');
        const { mode, step, input } = JSON.parse(call.argumentsJson);
        assert.equal(input, mode === 'verify' && step.type ? privateText : undefined);
        trace.push({ mode, step });
        const response = mode === 'check' ? { status: 'ready' } : { status: 'passed', elapsed_ms: 1, evidence: {} };
        return { type: 'tool', text: JSON.stringify(response), isError: false, truncated: false };
      } },
    });
    assert.equal(result, 'passed');
    assert.equal(inputs.size, 0);
    assert.deepEqual(trace, ['check', 'verify'].flatMap(mode => expected.map(step => ({ mode, step }))));
    assert(!JSON.stringify([trace, progress, capture.getSnapshot(), file]).includes(privateText));
  }
  for (const request of page.requests) {
    assert.deepEqual(request, { url: '/api/hosts/demo/capture', body: { member: 'tester', device: 'phone', session: 'hold' } });
  }
});

test('a lost check hides the draft immediately, even before the socket disconnects', async t => {
  const page = tab(t);
  const old = (await page.watch())!;
  old.draft.capture.receive({ deviceId: 'phone', action: 'back' }, screen, 1);
  page.hub.answer = async () => { throw new TypeError('connection lost'); };
  assert.equal(await old.check(), false);
  assert.equal(old.valid(), false);
  assert.equal(page.active(), null);
  await page.watch(recovering, true);
  await page.tick(10_000);
  page.hub.answer = async () => enabled();
  const current = (await page.watch())!;
  assert.equal(current.draft, old.draft);
  assert.deepEqual(current.draft.capture.getSnapshot().steps, ['back']);
  assert.equal(old.valid(), false);
  old.close();
  assert(current.valid());
});

test('additional outages and checks cannot extend the original 30 second window', async t => {
  const page = tab(t);
  const old = (await page.watch())!;
  await page.watch(recovering, true);
  await page.tick(20_000);
  page.hub.answer = async () => { throw new DOMException('timed out', 'TimeoutError'); };
  assert.equal(await page.watch(), null);
  await page.tick(5000);
  await page.watch(recovering, true);
  await page.tick(5000);
  page.hub.answer = async () => enabled();
  assert.notEqual((await page.watch())!.draft, old.draft);
});

test('opt-out, sign-out, refusal, takeover and a broken reply end the draft even on the same device', async t => {
  const page = tab(t);
  for (const response of [
    Response.json({ enabled: false }), Response.json({ enabled: true }), Response.json(null),
    new Response(null, { status: 401 }), new Response(null, { status: 403 }), new Response(null, { status: 409 }),
  ]) {
    const old = (await page.watch())!;
    page.hub.answer = async () => response;
    assert.equal(await old.check(), false);
    assert.equal(page.active(), null);
    page.hub.answer = async () => enabled();
    const current = (await page.watch())!;
    assert.notEqual(current.draft, old.draft);
    old.close();
    assert(current.valid());
  }
  const last = page.active()!;
  page.hub.held = false;
  assert.equal(last.valid(), false);
  await page.tick(3000);
  assert.equal(page.active(), null);
  page.hub.held = true;
  assert.notEqual((await page.watch())!.draft, last.draft);
});

test('a change of host, member, device or session clears a draft during recovery', async t => {
  const page = tab(t);
  for (const change of [{ member: 'other' }, { member: undefined }, { device: 'other' },
    { session: 'new' }, { path: '/h/other/' }]) {
    const old = (await page.watch())!;
    await page.watch({ ...recovering, ...change }, true);
    assert.equal(old.valid(), false);
    assert.notEqual((await page.watch())!.draft, old.draft);
  }
});

test('a restart changes the grant and no late reply or close can affect its replacement', async t => {
  const page = tab(t);
  const old = (await page.watch())!;
  old.draft.capture.receive({ deviceId: 'phone', action: 'back' }, screen, 1);
  const pending = Promise.withResolvers<Response>();
  page.hub.answer = () => pending.promise;
  const checking = old.check();
  await page.watch(recovering, true);
  page.hub.answer = async () => enabled('after restart');
  const fresh = (await page.watch())!;
  pending.resolve(enabled());
  assert.equal(await checking, false);
  old.close();
  assert.equal(fresh.valid(), true);
  assert.notEqual(fresh.draft.id, old.draft.id);
  assert.deepEqual(fresh.draft.capture.getSnapshot().steps, []);
  assert.equal(await fresh.check(), true);
  fresh.close();
  await page.tick(3000);
  assert.equal(page.active(), null);
});

test('a new control token without a disconnect ends the old recording even with recycled IDs', async t => {
  const page = tab(t);
  const old = (await page.watch())!;
  old.draft.capture.receive({ deviceId: 'phone', action: 'back' }, screen, 1);
  const next = (await page.watch())!;
  assert.equal(old.valid(), false);
  assert.notEqual(next.draft.id, old.draft.id);
  assert.deepEqual(next.draft.capture.getSnapshot().steps, []);
});

test('a dismissed draft stays closed across reconnects until the grant or opt-in changes', async t => {
  const page = tab(t);
  const old = (await page.watch())!;
  old.close();
  await page.watch(recovering, true);
  assert.equal(await page.watch(), null);
  await page.tick(3000);
  assert.equal(page.active(), null);
  page.hub.answer = async () => enabled('new opt-in');
  await page.tick(3000);
  assert.equal(page.active()?.valid(), true);
  assert.notEqual(page.active()?.draft.id, old.draft.id);
});
