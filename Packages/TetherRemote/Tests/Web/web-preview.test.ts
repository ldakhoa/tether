import assert from 'node:assert/strict';
import { test } from 'node:test';
import { uprightToNative } from '../../Web/src/demo/geometry.ts';
import { selectedDevice, target } from '../../Web/src/preview/agent.ts';
import type { CodeView } from '../../Web/src/preview/appScreen.ts';
import { forgetNotes, pieces, sendNotes } from '../../Web/src/preview/claudeNotes.ts';
import { markedView, pick, viewCode } from '../../Web/src/preview/code.ts';
import type { PreviewDevice } from '../../Web/src/preview/device.ts';
import { audit, describe, type Snapshot } from '../../Web/src/preview/elements.ts';
import { display, pictureDensity, pointer, Screen, written } from '../../Web/src/preview/screen.ts';
import { EditedApps, type EditsAnswer } from '../../Web/src/preview/followEdits.ts';
import { editEvent, editNews, firstProblem, onEditNews, readEditNews, setEditNews } from '../../Web/src/preview/edits.ts';
import { prepare } from '../../Web/src/preview/live.ts';
import { ScreenNetwork } from '../../Web/src/preview/network.ts';
import { usageForCode } from '../../Web/src/lib/hid.ts';
import { inspectorTabs } from '../../Web/src/lib/tools.ts';
import { DISPLAYS, displayOf, languageFor, lookNow, looks, otherLanguages, preferencesFor } from '../../Web/src/preview/looks.ts';
import { previewEvent, previewRequest, previewTabs, recentEvents } from '../../Web/src/preview/diagnostics.ts';
import { review } from '../../Web/src/preview/reviews.ts';
import {
  displaySearch, layoutFor, runnerControls, viewerChange, reviewDocument, type Sheet, type Source,
} from '../../Web/src/preview/preview.ts';
import {
  appPath, changeSimulator, initialSimulators, simulator, simulatorKey, startSimulator, swiftDisplay,
} from '../../Web/src/preview/simulators.ts';

const stage = { width: 900, height: 740 };

test('the keyboard writes punctuation and what is on a key with Shift', () => {
  const keys = ['KeyA', 'KeyZ', 'Digit2', 'Digit0', 'Minus', 'Backslash', 'Semicolon', 'Quote', 'Backquote', 'Comma', 'Period', 'Slash'];
  const typed = (modifiers: number) => keys.map(code => written(usageForCode(code)!, modifiers)).join('');
  assert.equal(typed(0), "az20-\\;'`,./");
  assert.equal(typed(1), 'AZ@)_|:"~<>?');
  // A shortcut writes nothing, and neither does a key that the app gets as a key.
  assert.equal(typed(8), '');
  assert.equal(['Enter', 'Space', 'F1', 'ShiftLeft'].map(code => written(usageForCode(code)!, 0)).join(''), '');
});

test('the inner screen is upright, the cover is portrait and taps round trip through the wire', () => {
  const inner = display('duo', true, 'portrait');
  const cover = display('duo', false, 'landscapeRight');
  assert.deepEqual(inner.size, { width: 951, height: 669 });
  assert.deepEqual(cover.size, { width: 466, height: 678 });
  for (const orientation of ['portrait', 'landscapeRight', 'portraitUpsideDown', 'landscapeLeft'] as const) {
    const upright = { x: 0.25, y: 0.875 };
    const native = uprightToNative(upright, orientation);
    assert.deepEqual(pointer('began', native, orientation), { action: 'pointer', phase: 'began', ...upright });
  }
});

test('a fold finishes old input before drawing the next display and refuses taps on the old layout', async (t) => {
  const screen = new Screen({ kind: 'swift', name: 'Rounds', build: 'a', reviewToken: null }, new ScreenNetwork());
  const inner = display('duo', true, 'portrait');
  const cover = display('duo', false, 'portrait');
  const events: string[] = [];
  t.mock.method(globalThis, 'fetch', async (_url: string, request: { body: string }) => {
    const { action, width } = JSON.parse(request.body);
    events.push(action + ' ' + width);
    return new Response(new Uint8Array([1, 2, 3]));
  });
  const input = screen.request(inner.size, { action: 'tap' });
  const ready = screen.prepare(cover);
  assert.equal(screen.preparing, true);
  await assert.rejects(screen.request(inner.size, { action: 'tap' }), /changing displays/);
  await Promise.all([input, ready]);
  assert.deepEqual(events, ['tap 951', 'frame 466']);
  assert.deepEqual(screen.takeFrame(cover.size), new Uint8Array([1, 2, 3]));
  assert.equal(screen.preparing, false);
  assert.equal(screen.takeFrame(cover.size), undefined);
  await screen.prepare(cover);
  assert.equal(screen.takeFrame(inner.size), undefined);
});

test('a cancelled or failed display change leaves the running screen usable', async (t) => {
  const screen = new Screen({ kind: 'swift', name: 'Rounds', build: 'a', reviewToken: null }, new ScreenNetwork());
  const cover = display('duo', false, 'portrait');
  let ok = true;
  t.mock.method(globalThis, 'fetch', async () => new Response('picture', { status: ok ? 200 : 503 }));
  const pending = screen.prepare(cover);
  screen.takeFrame();
  await pending;
  assert.equal(screen.takeFrame(cover.size), undefined);
  ok = false;
  await assert.rejects(screen.prepare(cover), /installed build/);
  assert.equal(screen.preparing, false);
  ok = true;
  const jpeg = await screen.request(cover.size, { action: 'frame' });
  assert.equal(await jpeg.text(), 'picture');
});

test('an app in this page hands over its picture and says when nothing has changed', async (t) => {
  const screen = new Screen({ kind: 'swift', name: 'Rounds', build: 'a', reviewToken: null }, new ScreenNetwork());
  const cover = display('duo', false, 'portrait');
  const bitmap = { width: 466, height: 678 } as ImageBitmap;
  const asked: unknown[] = [];
  const before = globalThis.window;
  t.after(() => { globalThis.window = before; });
  globalThis.window = { devicePixelRatio: 2, tetherPicture: async (command: Record<string, unknown>) => {
    asked.push([command.action, command.width, command.shown, command.density]);
    return command.shown === '7' ? null : { bitmap, shown: '7' };
  } } as never;
  t.mock.method(globalThis, 'fetch', () => assert.fail('A picture in the page needs no request.'));
  assert.deepEqual(await screen.frame(cover, '', 0.5), { frame: bitmap, shown: '7' });
  assert.equal(await screen.frame(cover, '7', 0.5), null);
  const ready = screen.prepare(cover);
  await assert.rejects(screen.frame(cover, ''), /changing displays/);
  await ready;
  assert.equal(screen.takeFrame(cover.size), bitmap);
  assert.deepEqual(asked, [
    ['picture', 466, '', 0.5], ['picture', 466, '7', 0.5], ['picture', 466, undefined, 2],
  ]);
});

test('a turned picture keeps every pixel the app drew', async (t) => {
  const screen = new Screen({ kind: 'swift', name: 'Rounds', build: 'a', reviewToken: null }, new ScreenNetwork());
  const inner = display('duo', true, 'portrait');
  const bitmap = { width: inner.size.width * 2, height: inner.size.height * 2, close() {} } as ImageBitmap;
  const { window: page, OffscreenCanvas: canvas } = globalThis;
  t.after(() => { Object.assign(globalThis, { window: page, OffscreenCanvas: canvas }); });
  Object.assign(globalThis, {
    window: { tetherPicture: async () => ({ bitmap, shown: '7' }) },
    OffscreenCanvas: class {
      size: object;
      constructor(width: number, height: number) { this.size = { width, height }; }
      getContext() { return { translate() {}, rotate() {}, drawImage() {} }; }
      transferToImageBitmap() { return this.size; }
    },
  });
  assert.deepEqual((await screen.frame(inner, ''))?.frame, { width: inner.native.width * 2, height: inner.native.height * 2 });
});

test('an app in this page sends no more pixels than are shown or drawn', () => {
  const { native } = display('tablet', true, 'portrait');
  const longSide = Math.max(native.width, native.height);
  assert.equal(pictureDensity(native, longSide / 4, 2), 0.25, 'small on the canvas');
  assert.equal(pictureDensity(native, longSide * 1.5, 2), 1.5);
  assert.equal(pictureDensity(native, longSide * 4, 2), 2, 'the app draws no more than that');
  assert.equal(pictureDensity(native, 0, 2), 2, 'a recording asks for all of them');
});

test('agents can only act on one selected, running simulator, even with duplicate names', () => {
  const one = startSimulator(simulator('initial', 'duo', 'Duo', swift), 'a', '');
  const two = { ...one, id: 'sim-11111111-1111-1111-1111-111111111111' };
  const devices = new Map([[one.id, { sim: one }], [two.id, { sim: two }]]);
  for (const name of [undefined, 'Duo', 'missing', two.id]) {
    assert.throws(() => selectedDevice(devices, one.id, name), /visible running/);
  }
  assert.throws(() => selectedDevice(devices, null, one.id), /visible running/);
  assert.equal(selectedDevice(devices, one.id, one.id).sim, one);
  two.phase = 'shutdown';
  assert.equal(selectedDevice(devices, one.id).sim, one);
  assert.throws(() => selectedDevice(devices, two.id, two.id), /visible running/);
  const saved = JSON.stringify({ selected: two.id, items: [two] });
  const source: Source = { kind: 'swift', device: 'duo', name: 'Test', build: 'a', reviewToken: null };
  assert.equal(initialSimulators(source, '', saved, true).selected, two.id);
});

function snapshot(): Snapshot {
  const button = {
    label: 'Add point', role: 'Button', enabled: true, frame: { x: 20, y: 30, width: 60, height: 40 },
    traits: [], fg: [0, 0, 0], bg: [255, 255, 255], text: true, large: false,
  };
  return { screen: { width: 200, height: 100 }, omitted: 0,
    elements: [{ ...button, role: 'Heading', label: 'Rounds' }, button] };
}

test('agent taps refuse stale references, ambiguous or disabled controls and out-of-bounds points', () => {
  const current = snapshot();
  const args = { label: 'Add point' };
  const point = { x: 0.25, y: 0.5 };
  assert.deepEqual(target(current, undefined, args), point);
  assert.deepEqual(target(current, undefined, { x: 50, y: 50 }), point);
  assert.deepEqual(target(current, snapshot(), { ref: '@e2' }), point);
  for (const invalid of [{ ref: '@e2' }, { x: -1, y: 3 }, { x: 200, y: 0 }, { x: 1 }, { ...args, x: 1, y: 2 }]) {
    assert.throws(() => target(current, undefined, invalid));
  }
  current.elements[1].enabled = false;
  assert.throws(() => target(current, snapshot(), { ref: '@e2' }), /expired/);
  assert.throws(() => target(current, undefined, args), /enabled/);
  current.elements.push(snapshot().elements[1]);
  assert.throws(() => target(current, undefined, args), /enabled/);
});

test('inspection keeps original refs, uses reading order and reports only measurable contrast', () => {
  const view = snapshot();
  const result = describe(view, 'Rounds', { refs: true, interactive_only: true });
  assert.deepEqual(result.elements?.map(element => element.ref), ['@e2']);
  const reading = describe(view, 'Rounds', { reading_order: true });
  assert.deepEqual(reading.stops?.map(stop => stop.label), ['Rounds', 'Add point']);
  view.elements[0].bg = null;
  view.elements[1].fg = [238, 238, 238];
  assert.equal(audit(view, false).issues.length, 1);
  const report = audit(view, true);
  assert.equal(report.contrastChecked, 1);
  assert.equal(report.issues.length, 2);
  view.elements[1].label = '';
  assert.equal(audit(view, true).issues.length, 3);
});

test('the shared inspector preserves the paired tab order and offers only browser-backed preview tools', () => {
  assert.deepEqual(previewTabs.map(tab => tab.title), ['Device Settings', 'Info', 'Apps', 'Logs', 'Network', 'Review']);
  const full = inspectorTabs(['apps', 'previews', 'code', 'actions', 'review', 'settings', 'logs', 'webviews', 'accessibility', 'network'],
    { hasSelection: true, hasReports: true, agentsAvailable: true, buildReview: true });
  assert.deepEqual(full.map(tab => tab.id),
    ['build-review', 'settings', 'info', 'apps', 'previews', 'code', 'logs', 'actions', 'accessibility', 'webviews', 'network', 'agent', 'review']);
  assert.equal(full.find(tab => tab.id === 'logs')?.title, 'Reports');
  assert.deepEqual(inspectorTabs([], { hasSelection: false }), []);
});

test('session events respect log severity and time window', () => {
  const earlier = previewEvent('Started.', 'notice', new Date(10_000));
  const recent = previewEvent('Loaded.', 'info', new Date(85_000));
  const failed = previewEvent('Reload failed.', 'error', new Date(90_000));
  const lines = [earlier, recent, failed];
  assert.deepEqual(recentEvents(lines, 'info', 60, 100_000), [recent, failed]);
  assert.deepEqual(recentEvents(lines, 'notice', 60, 100_000), [failed]);
  assert.deepEqual(recentEvents(lines, 'fault', 60, 100_000), []);
});

test('network rows show shell timings without queries, headers, bodies or other origins', () => {
  const origin = 'https://preview.example';
  const resource = {
    name: origin + '/simulator?device=phone&other=private#fragment', startTime: 1, responseStart: 15,
    duration: 23, encodedBodySize: 450, nextHopProtocol: 'h2', responseStatus: 200,
  };
  const row = previewRequest(resource, 7, origin, 5000)!;
  assert.equal(row.url, origin + '/simulator');
  assert.equal(row.timeToResponseMs, 14);
  assert.equal(row.responseBodySize, 450);
  assert.equal(row.status, 200);
  assert.equal(row.method, 'GET');
  const installed = { ...resource, name: origin + '/builds/' + 'a'.repeat(64) + '/simulator?device=foldable' };
  const head = previewRequest({ ...installed, initiatorType: 'fetch' }, 10, origin, 5000)!;
  assert.equal(head.method, 'HEAD');
  assert.equal(head.url, origin + '/simulator');
  assert.equal(previewRequest({ ...installed, initiatorType: 'iframe' }, 11, origin, 5000)?.method, 'GET');
  assert.ok(!JSON.stringify(row).includes('private'));
  const write = previewRequest({ ...resource, name: origin + '/reviews', responseStatus: 0 }, 8, origin, 5000)!;
  assert.equal(write.method, 'POST');
  assert.equal(write.status, null);
  for (const name of ['bad url', 'https://elsewhere.example/simulator', origin + '/reviews/file.json',
    origin + '/unrelated', origin + '/assets/subdir/private.txt']) {
    assert.equal(previewRequest({ ...resource, name }, 8, origin, 5000), null);
  }
});

test('the Swift viewer owns the whole stage and keeps its viewport at manual zoom', () => {
  const fit = layoutFor(stage, null, false, true, null, null);
  assert.deepEqual(fit.viewport, stage);
  assert.deepEqual(fit.layout!.screen, { x: 0, y: 0, ...stage });
  assert.equal(fit.layout!.cutout, null);
  const zoom = layoutFor(stage, null, false, true, 0.8, stage);
  assert.deepEqual(zoom.viewport, stage);
  assert.deepEqual(zoom.layout!.screen, { x: 90, y: 74, width: 720, height: 592 });
  const narrow = { width: 390, height: 680 };
  assert.deepEqual(layoutFor(narrow, null, false, false, null, null).viewport, narrow);
  assert.equal(layoutFor({ width: 0, height: 0 }, null, false, false, null, null).layout, null);
});

test('standalone apps get the same framed phone and tablet geometry in both orientations', () => {
  for (const device of ['phone', 'tablet'] as const) {
    for (const landscape of [false, true]) {
      const { viewport, layout } = layoutFor(stage, device, landscape, true, null, null);
      assert.equal(viewport.width > viewport.height, landscape);
      assert.ok(layout && layout.body.width <= stage.width && layout.body.height <= stage.height);
      assert.equal(layout.screen.width, viewport.width * layout.scale);
      assert.equal(layout.screen.height, viewport.height * layout.scale);
      assert.equal(!!layout.cutout, device === 'phone');
      const bare = layoutFor(stage, device, landscape, false, 1, null);
      assert.equal(bare.layout!.cutout, null);
      assert.equal(bare.layout!.screen.width, viewport.width);
      assert.deepEqual(bare.viewport, viewport);
    }
  }
});

test('only the active sandbox can request a reload with bounded display hints', () => {
  const viewer = {} as Window;
  const layout = '?zoom=fit&device=tablet&fold=flat&orientation=landscape&url=ignored';
  const data = { type: 'swift-preview:device', reload: true, layout };
  const event = { source: viewer, origin: 'null', data };
  const search = '?device=tablet&orientation=landscape&fold=flat&zoom=fit';
  assert.deepEqual(viewerChange(event, viewer, true), { reload: true, search });
  const display = { ...event, data: { ...data, reload: false } };
  assert.deepEqual(viewerChange(display, viewer, false), { reload: false, search });
  assert.equal(viewerChange(display, {} as Window, true), null);
  assert.equal(viewerChange(event, null, true), null);
  assert.equal(viewerChange(event, {} as Window, true), null);
  assert.equal(viewerChange(event, viewer, false), null);
  assert.equal(viewerChange({ ...event, origin: 'https://example.com' }, viewer, true), null);
  for (const invalid of [null, {}, { ...data, type: 'another' }, { ...data, reload: 1 },
    { ...data, layout: 'x'.repeat(257) }, { ...data, layout: {} }]) {
    assert.equal(viewerChange({ ...event, data: invalid }, viewer, true), null);
  }
  assert.equal(displaySearch('?device=a%2Fb&zoom=1.5&fold=not+valid&orientation=' + 'x'.repeat(49)), '?zoom=1.5');
  assert.equal(displaySearch('?build=wrong&port=1234'), '');
});

test('reviews carry the build and each region’s viewport without the write token', () => {
  const source: Source = { kind: 'swift', name: 'Tally', build: 'a'.repeat(64), reviewToken: 'private' };
  const sheet: Sheet = {
    layout: 'SwiftUI viewer', viewport: stage,
    notes: [{ id: 'one', kind: 'change', number: 1, linkedNotes: [], elements: [], text: 'Undo the last move',
      shapes: [{ kind: 'rect', frame: { x: 8, y: 24, width: 48, height: 44 }, color: '#ff3b30' }] }],
  };
  const tablet = { width: 1024, height: 768 };
  const report = reviewDocument(source, [sheet, { ...sheet, viewport: tablet }]);
  assert.equal(report.build, source.build);
  assert.deepEqual(report.notes.map(note => note.viewport), [stage, tablet]);
  assert.deepEqual(report.notes[0].shapes, sheet.notes[0].shapes);
  assert.equal(JSON.stringify(report).includes('private'), false);
});

test('iPhone Duo uses the shared crease and cover geometry in both orientations', () => {
  for (const folded of [false, true]) {
    for (const landscape of [false, true]) {
      const { viewport, layout } = layoutFor(stage, 'duo', landscape, true, null, null, folded);
      const [width, height] = folded ? [466, 678] : [669, 951];
      assert.deepEqual(viewport, landscape ? { width: height, height: width } : { width, height });
      assert.equal(layout?.hingeKind, folded ? 'spine' : 'crease');
      assert.ok(layout?.hinge);
      assert.equal(layout.screen.width, viewport.width * layout.scale);
      const bare = layoutFor(stage, 'duo', landscape, false, null, null, folded);
      assert.deepEqual(bare.viewport, viewport);
      assert.equal(bare.layout?.hinge, null);
    }
  }
});

const build = 'd'.repeat(64);
const swift: Source = { kind: 'swift', build, name: 'Rounds', reviewToken: null };
const open = '?device=foldable&orientation=landscapeLeft&fold=open';
const cover = '?device=foldable&orientation=portrait&fold=folded';
const installedPath = '/builds/' + build + '/simulator';
const simId = 'sim-11111111-2222-4333-8444-555555555555';

test('the same SwiftUI window stays installed across Duo folds and ignores runner display hints', () => {
  const app: Source = { ...swift, device: 'duo', swiftWindow: true };
  const initial = initialSimulators(app, '?device=phone', null);
  const sim = initial.items[0];
  const path = '/builds/' + build + '/window?device=window';
  assert.equal(runnerControls(app), false);
  assert.equal(runnerControls(swift), true);
  assert.equal(sim.search, '');
  assert.equal(appPath(sim, app), path);
  const direct = initialSimulators({ ...swift, device: 'duo' }, '', null);
  assert.equal(appPath(direct.items[0], swift), installedPath + open);
  const closed = changeSimulator(initial, sim.id, { folded: true, landscape: false });
  assert.equal(appPath(closed.items[0], app), path);
  assert.equal(closed.items[0].generation, sim.generation);
  const restored = initialSimulators(app, '?device=phone', JSON.stringify(closed)).items[0];
  assert.equal(restored.folded, true);
  assert.equal(restored.search, '');
  assert.equal(appPath(restored, app), path);
  assert.equal(appPath({ ...sim, phase: 'shutdown' }, app), null);
  assert.equal(appPath({ ...sim, installed: null }, app), null);
  assert.notEqual(simulatorKey(app), simulatorKey({ ...app, swiftWindow: false }));
});

test('a created simulator starts empty and only a launch changes the URL of a live viewer', () => {
  const off = simulator(simId, 'duo', 'Desk', swift);
  assert.equal(off.installed, null);
  assert.equal(appPath(off), null);
  const live = startSimulator(off, build, off.search);
  assert.equal(appPath(live), installedPath + open);
  assert.equal(swiftDisplay(live.search), 'iPhone Duo · Inner');
  const folded = changeSimulator({ selected: simId, items: [live] }, simId, { search: cover }).items[0];
  assert.equal(swiftDisplay(folded.search), 'iPhone Duo · Cover');
  assert.equal(appPath(folded), appPath(live));
  assert.equal(folded.generation, live.generation);
  const reloaded = startSimulator(folded, build, folded.search);
  assert.equal(appPath(reloaded), installedPath + cover);
  assert.equal(reloaded.generation, live.generation + 1);
  assert.equal(appPath({ ...reloaded, phase: 'idle' }), null);
  assert.equal(appPath({ ...reloaded, phase: 'shutdown' }), null);
  assert.throws(() => simulator(simId, 'other', 'Desk', swift));
  assert.throws(() => simulator(simId, 'duo', '', swift));
});

test('launch presets match the Cloud viewer and leave standalone app URLs alone', () => {
  const quick = initialSimulators(swift, '?device=tablet&build=ignore', null);
  assert.equal(appPath(quick.items[0]), '/simulator?device=tablet');
  for (const device of ['phone', 'tablet', 'duo'] as const) {
    const profile = { ...swift, device };
    const initial = initialSimulators(profile, '?device=unused', null);
    assert.equal(initial.selected, 'initial');
    assert.equal(appPath(initial.items[0]), installedPath + (
      device === 'duo' ? open : device === 'tablet' ? '?device=tablet&orientation=portrait' : ''));
    const standalone = initialSimulators({ ...profile, kind: 'demo' }, '?device=tablet', null);
    assert.equal(appPath(standalone.items[0]), installedPath);
    assert.notEqual(simulatorKey(swift), simulatorKey(profile));
  }
});

test('a tab restores only its selected running app and cannot substitute another build', () => {
  const initial = initialSimulators(swift, '', null);
  const off = simulator(simId, 'duo', 'Desk', swift);
  const live = startSimulator(off, build, open);
  const saved = { selected: simId, items: [...initial.items, { ...live, search: cover }] };
  const restored = initialSimulators(swift, '', JSON.stringify(saved));
  assert.equal(restored.items[0].phase, 'idle');
  assert.equal(appPath(restored.items[1]), installedPath + cover);
  const other = { ...swift, build: 'e'.repeat(64) };
  assert.notEqual(simulatorKey(swift), simulatorKey(other));
  const stale = initialSimulators(other, '', JSON.stringify(saved));
  assert.ok(stale.items.every(item => item.installed === null && !appPath(item)));
  for (const corrupt of ['{', null, JSON.stringify({ ...saved, selected: 'missing' }),
    JSON.stringify({ selected: simId, items: [...saved.items, live] }),
    JSON.stringify({ selected: simId, items: [...initial.items, { ...live, model: 'unknown' }] })]) {
    assert.deepEqual(initialSimulators(swift, '', corrupt), initial);
  }
});

test('a failed edit is said in one line, and an unexpected answer is no news', () => {
  const message = "Views/Home.swift:12:5: error: cannot find 'x' in scope\n 12 | x";
  assert.equal(firstProblem(message), "Views/Home.swift, line 12: cannot find 'x' in scope");
  assert.equal(firstProblem('swift failed.'), 'swift failed.');
  const news = readEditNews({ version: 2, status: 'failed', message });
  assert.deepEqual(news, { version: 2, status: 'failed', message });
  for (const value of [null, {}, { version: '2', status: 'ready', message: '' }, { version: 2, status: 'other', message: '' }]) {
    assert.equal(readEditNews(value), null);
  }
  let told = 0;
  const stop = onEditNews(() => { told += 1; });
  setEditNews(news!);
  stop();
  setEditNews({ version: 3, status: 'ready', message: '' });
  assert.equal(told, 1);
  assert.equal(editNews().version, 3);
  assert.equal(editEvent(news!)[1], 'error');
  assert.equal(editEvent(editNews())[1], 'info');
});

test('each running app gets the parts it does not have, and opens again only when it must', () => {
  const answer = (version: number, starts: number, ...parts: number[]): EditsAnswer => ({
    version, starts, status: 'ready' as const, message: '',
    parts: parts.map(number => ({ path: '/parts/' + number, kind: 'edit' as const, forget: [] })),
  });
  const apps = new EditedApps<ReturnType<typeof frame>>();
  const frame = () => {
    const got: string[] = [];
    return { got, open() { got.push('open'); }, send(parts: { code: string }[]) { got.push(...parts.map(part => part.code)); } };
  };
  const update = (next: EditsAnswer) => {
    const missing = apps.missing(next).map(({ path }) => path);
    apps.update(next, new Map(missing.map(path => [path, path.slice(7)])));
    return missing;
  };
  const first = frame(), second = frame();
  apps.waiting(first);
  assert.deepEqual(first.got, [], 'waits for the first answer');
  update(answer(1, 1, 1, 2));
  assert.deepEqual(first.got, ['1', '2']);
  assert.deepEqual(update(answer(2, 1, 1, 2, 3)), ['/parts/3'], 'reads only what is new');
  apps.waiting(second);
  assert.deepEqual([first.got, second.got], [['1', '2', '3'], ['1', '2', '3']]);

  apps.failed(first);
  update({ ...answer(3, 1, 1, 2, 3), status: 'ready' });
  assert.equal(first.got.at(-1), '3', 'an app that stopped does not start over for nothing');
  update(answer(4, 1, 1, 2, 4));
  assert.deepEqual([first.got.at(-1), second.got.at(-1)], ['open', '4']);
  apps.waiting(first);
  assert.deepEqual(first.got.slice(-3), ['1', '2', '4']);

  update(answer(5, 2, 5));
  assert.deepEqual([first.got.at(-1), second.got.at(-1)], ['open', 'open']);
  apps.forget(item => item === second);
  apps.waiting(first);
  assert.equal(first.got.at(-1), '5');

  // Its numbers start over, and mean other parts.
  assert.deepEqual(update({ ...answer(5, 2, 5), server: 'another' }), ['/parts/5']);
  assert.equal(first.got.at(-1), 'open');
});

const plain = { appearance: 'light', reduceMotion: false, contrast: false, textSize: '', language: '' } as const;

test('the code at a point is asked for in points, and a selected view is what an agent means by this one', async () => {
  const asked: unknown[] = [];
  const row: CodeView = { name: 'Row', file: 'Row.swift', line: 12, mark: 12, frame: { x: 0, y: 80, width: 402, height: 40 } };
  const list = { ...row, name: 'List', file: 'Home.swift' };
  const device = {
    sim: { id: 'initial' }, display: display('phone', true, 'portrait'),
    screen: { request: async (_size: unknown, command: unknown) => { asked.push(command); return new Blob([JSON.stringify([row, list])]); } },
  } as unknown as PreviewDevice;
  const view = (args = {}) => viewCode(device, args);
  assert.deepEqual(await view({ x: 201, y: 218.5 }), { views: [row, list] });
  assert.deepEqual(asked, [{ action: 'code', x: 0.5, y: 0.25 }]);
  for (const point of [{ x: 402, y: 0 }, { x: 1 }, { x: '1', y: 1 }]) await assert.rejects(view(point), /point on the screen/);
  await assert.rejects(view(), /Select View/);
  const { version } = editNews(), point = { x: 1, y: 1 };
  pick({ deviceId: 'initial', point, version, views: [row, list], index: 1 });
  assert.deepEqual(await view(), { selected: true, views: [list] });
  assert.equal(asked.length, 1);
  // Its line is read again once there was an edit.
  pick({ deviceId: 'initial', point, version: version - 1, views: [{ ...list, line: 3 }], index: 0 });
  assert.deepEqual(await view(), { selected: true, views: [list] });
  assert.equal(asked.length, 2);
  // Another view that looks the same is there now, or the selected one is gone from its point.
  for (const gone of [{ ...list, mark: 3 }, { ...row, name: 'Button' }]) {
    pick({ deviceId: 'initial', point, version: version - 1, views: [gone], index: 0 });
    await assert.rejects(view(), /select it again/);
    await assert.rejects(view(), /Select View/);
  }
  pick({ deviceId: 'another', point, version, views: [row], index: 0 });
  await assert.rejects(view(), /Select View/);
});

test('a screen is pictured in light, in dark, with large text and in another language that the app has', () => {
  assert.deepEqual(looks('ar').map(item => item.title), ['Light', 'Dark', 'Large Text', 'Arabic']);
  assert.deepEqual(looks('').map(item => item.title), ['Light', 'Dark', 'Large Text']);
  const own = { ...plain, appearance: 'dark', contrast: true } as const;
  for (const { look } of looks('ar')) {
    const next = preferencesFor(own, look);
    assert.deepEqual([next.appearance, next.textSize, next.language], [look.appearance, look.text_size, look.language]);
    assert.equal(next.contrast, true, 'a look keeps what it does not name');
  }
  assert.deepEqual(otherLanguages(['en', 'de', 'zh-Hans'], 'en-GB'), ['de', 'zh-Hans']);
  assert.deepEqual(otherLanguages(['de', 'Base', 'ar'], 'fr'), ['ar'], 'the first one is what the app falls back to');
  assert.deepEqual(otherLanguages([], 'en'), []);
  assert.equal(languageFor('de', { region: 'FR' }), 'de-FR', 'a region alone keeps the language');
  assert.equal(languageFor('zh-Hant-TW', { region: 'HK' }), 'zh-Hant-HK');
  assert.equal(languageFor('de-DE', { language: 'fr', region: 'CA' }), 'fr-CA');
  assert.equal(languageFor('de-DE', { language: 'ar' }), 'ar');
});

test('the look of a device names its display, and the Duo has two', () => {
  const device = (model: string, inner: boolean) => ({ sim: { model }, hinge: { inner }, preferences: { ...plain, language: 'de' } }) as never;
  assert.deepEqual(lookNow(device('tablet', false)), { display: 'ipad', appearance: 'light', text_size: '', language: 'de' });
  for (const [model, inner] of [['phone', true], ['duo', false], ['duo', true]] as const) {
    const { display } = lookNow(device(model, inner));
    assert.equal(displayOf(display).model, model);
    if (model === 'duo') assert.equal(displayOf(display).inner, inner);
  }
  assert.equal(Object.keys(DISPLAYS).length, 4);
});

test('a look that does not exist is refused with what can be chosen', () => {
  assert.throws(() => displayOf('watch'), /iphone, ipad, duo_cover, duo_inner/);
  assert.throws(() => displayOf('toString'), /displays/);
  assert.throws(() => preferencesFor(plain, { appearance: 'sepia' }), /light or dark/);
  assert.throws(() => preferencesFor(plain, { text_size: 'huge' }), /accessibility-large/);
  assert.throws(() => preferencesFor(plain, { language: 'Arabic please' }), /code such as/);
  assert.deepEqual(preferencesFor(plain, {}), plain);
});

test('a mark is about the view that it covers best', () => {
  const view = (name: string, x: number, y: number, width: number, height: number): CodeView =>
    ({ name, file: 'Home.swift', line: 1, mark: 1, frame: { x, y, width, height } });
  const views = [view('Text', 40, 108, 60, 20), view('Button', 20, 100, 100, 36), view('VStack', 0, 0, 402, 800)];
  assert.equal(markedView(views, { x: 12, y: 92, width: 118, height: 52 })?.name, 'Button', 'a box drawn around it');
  assert.equal(markedView(views, { x: 42, y: 106, width: 50, height: 20 })?.name, 'Text');
  assert.equal(markedView(views, { x: 10, y: 20, width: 380, height: 700 })?.name, 'VStack');
  assert.equal(markedView([], { x: 0, y: 0, width: 1, height: 1 }), undefined);
});

test('notes on a shared page go to Claude, and later ones under the same comment', async t => {
  const told: unknown[] = [], stored: Blob[] = [], picture = Promise.resolve(new Blob(['picture']));
  let allowed = 'available', refusal: string | undefined, gone = '';
  const answer = (name: string) => async (...args: any[]) => {
    told.push([name, ...args]);
    if (refusal) throw { code: refusal };
    if (gone && [args[0], args[0].threadId].includes(gone)) throw { code: 'not_found' };
    return { threadId: 'thread' };
  };
  const comments = { canSendToClaude: async () => allowed, anchorFor: async () => 'stage',
    create: answer('create'), reply: answer('reply'), sendToClaude: answer('send') };
  const assets = { upload: async (file: Blob) => { stored.push(file); return { id: 'a1' }; } };
  const { window: page, document: tree } = globalThis;
  t.after(() => { Object.assign(globalThis, { window: page, document: tree }); });
  const claude = { use: async (name: string): Promise<unknown> => name === 'comments' ? comments : assets };
  Object.assign(globalThis, { window: { claude }, document: { getElementById: () => ({}) } });
  const none = Promise.resolve(null), sent = () => told.splice(0);

  assert.match(await sendNotes('r1', 'Larger', picture), /^Sent to Claude/);
  assert.deepEqual(sent(), [['send', { anchor: 'stage', text: 'Larger\n\nPicture with the marks: asset a1' }]]);
  assert.equal(stored.length, 1);
  await sendNotes('r1', 'Smaller', none);
  assert.deepEqual(sent(), [['send', { threadId: 'thread', text: 'Smaller' }]]);
  await sendNotes('r2', `${'a'.repeat(3000)}\n${'b'.repeat(3000)}`, none);
  assert.deepEqual(sent().map(([name, first]: any) => [name, first.text[0], first.threadId]), [['create', 'a', undefined], ['send', 'b', 'thread']]);

  // Someone deletes the comment, or the review, whose name the next one gets.
  gone = 'thread';
  assert.match(await sendNotes('r1', 'Green', none), /^Sent to Claude/);
  assert.deepEqual(sent(), [['send', { threadId: 'thread', text: 'Green' }], ['send', { anchor: 'stage', text: 'Green' }]]);
  gone = '';
  forgetNotes('r1');
  await sendNotes('r1', 'Another', none);
  assert.deepEqual(sent(), [['send', { anchor: 'stage', text: 'Another' }]]);

  allowed = 'writers_only';
  assert.match(await sendNotes('r3', 'Blue', none), /for the owner/);
  assert.deepEqual(sent(), [['create', { anchor: 'stage', text: 'Blue' }]]);
  refusal = 'consent_required';
  await assert.rejects(sendNotes('r4', 'Red', none), /Allow this page to comment/);
  refusal = 'forbidden';
  assert.match(await sendNotes('r5', 'Red', none), /on this page only/);
  claude.use = async () => null;
  assert.match(await sendNotes('r6', 'Red', none), /on this page only/);
});

test('a saved note keeps its line of code while its words change and it gets more marks', async t => {
  const { window: page, location: address } = globalThis;
  t.after(() => { Object.assign(globalThis, { window: page, location: address }); });
  Object.assign(globalThis, { window: {}, location: new URL('http://localhost/') });
  prepare({ kind: 'swift', name: 'App', build: 'b', reviewToken: null } as Source);
  let line = 7;
  const frame = { x: 0, y: 0, width: 402, height: 874 };
  const device = {
    sim: { id: 'sim', name: 'iPhone' }, display: display('phone', true, 'portrait'), logs: [],
    screen: { request: async () => new Blob([JSON.stringify([{ name: 'Text', file: 'Home.swift', line, mark: line, frame }])]) },
  } as unknown as PreviewDevice;
  const context = { includeScreenshot: false, includeCrops: false, includeElements: true };
  const save = async (shapes: object[], args = {}) =>
    JSON.parse((await review(device, 'save_review', { notes: [{ text: 'A note', shapes }], context, ...args })).text);
  const words = { kind: 'text', at: { x: 20, y: 40 }, text: 'Larger', color: '#ff3b30' };
  const saved = await save([words]);
  assert.equal(saved.notes[0].code, 'Text in Home.swift:7');
  // The app shows something else by now, and the note is still about what it was drawn on.
  line = 9;
  const edit = { review_id: saved.id, edit_token: saved.editToken };
  const edited = await save([{ ...words, text: 'Much larger' }, { kind: 'rect', frame: { x: 1, y: 1, width: 9, height: 9 }, color: '#ff3b30' }], edit);
  assert.equal(edited.notes[0].code, 'Text in Home.swift:7');
});

test('a long note is split without losing or breaking a character', () => {
  const line = '😀'.repeat(40);
  const parts = pieces(`One\nTwo\n${line}\nEnd`, 64);
  assert.ok(parts.every(part => new TextEncoder().encode(part).length <= 64));
  assert.equal(parts.join('').replaceAll('\n', ''), `OneTwo${line}End`);
});
