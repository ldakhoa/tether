import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { runInNewContext } from 'node:vm';
import { gzipSync } from 'node:zlib';
import { displaySearch } from '../../../Packages/TetherRemote/Web/src/preview/preview.ts';
import { placeNow, viewAround } from './hot/hot.js';
import { chord, edit, framesFromPage, isScreen } from './screen.js';
import { choose, fitScale, readLayout, safeArea, screenSize, toggleFold, writeLayout } from './viewer.js';

test('a layout survives the reload that Tether performs', () => {
  for (const layout of [
    { device: 'phone', landscape: false, folded: false },
    { device: 'tablet', landscape: true, folded: false },
    { device: 'foldable', landscape: true, folded: true },
  ]) assert.deepEqual(readLayout(displaySearch(writeLayout(layout))), layout);
  assert.equal(readLayout('?device=toaster').device, 'phone');
});

test('rotation and folding change the size of the screen', () => {
  assert.deepEqual(screenSize(readLayout('?orientation=landscapeLeft')), { width: 874, height: 402 });
  assert.deepEqual(screenSize(readLayout('?device=foldable&orientation=landscapeLeft&fold=open')),
    { width: 951, height: 669 });
  assert.deepEqual(screenSize(readLayout('?device=foldable&orientation=portrait&fold=folded')),
    { width: 466, height: 678 });
});

test('every drawn display keeps its edges clear, and a page of its own does not', () => {
  for (const device of ['phone', 'tablet', 'foldable']) {
    for (const landscape of [false, true]) {
      for (const folded of [false, device === 'foldable']) {
        const { width, height } = screenSize({ device, landscape, folded });
        const [top, left, bottom, right] = safeArea(width, height);
        assert.ok(bottom > 0 && top + bottom < height && left + right < width, `${width}x${height}`);
      }
    }
  }
  assert.deepEqual(safeArea(402, 874), [62, 0, 34, 0]);
  assert.deepEqual(safeArea(390, 664), [0, 0, 0, 0]);
});

test('the foldable uses the layouts that Tether starts and names', () => {
  const open = choose('foldable');
  assert.equal(writeLayout(open), '?device=foldable&orientation=landscapeLeft&fold=open');
  assert.equal(writeLayout(toggleFold(open)), '?device=foldable&orientation=portrait&fold=folded');
  assert.deepEqual(toggleFold(toggleFold(open)), open);
  assert.equal(writeLayout(choose('tablet')), '?device=tablet&orientation=portrait');
});

test('a phone gets the whole page unless a device was chosen', () => {
  assert.equal(writeLayout(readLayout('', 390)), '?device=window');
  assert.equal(readLayout('', 1200).device, 'phone');
  assert.equal(readLayout('?device=foldable', 390).device, 'foldable');
  assert.equal(readLayout(displaySearch('?device=window'), 1200).device, 'window');
});

test('only the page that Tether opens for a simulator hides its own controls', () => {
  assert.equal(isScreen('?screen'), true);
  assert.equal(isScreen(displaySearch('?device=phone&screen=1')), false);
});

test('keys reach the app as the keyboard events they stand for', () => {
  assert.deepEqual(chord('cmd+shift+a'),
    { key: 'A', code: 'KeyA', bubbles: true, cancelable: true, metaKey: true, shiftKey: true });
  assert.equal(chord('Space').key, ' ');
  assert.equal(chord('delete').key, 'Backspace');
  assert.throws(() => chord('hyper+a'));
  assert.throws(() => chord('f13'));
});

test('typing replaces the selection and deletes whole characters', () => {
  assert.deepEqual(edit('Hello', 1, 4, 'u'), { value: 'Huo', caret: 2 });
  assert.deepEqual(edit('a👍', 3, 3, null), { value: 'a', caret: 1 });
  assert.deepEqual(edit('abc', 0, 2, null), { value: 'c', caret: 0 });
  assert.deepEqual(edit('abc', 0, 0, null), { value: 'abc', caret: 0 });
});

test('a device fits its space without growing past its real size', () => {
  assert.equal(fitScale({ width: 400, height: 800 }, { width: 2000, height: 2000 }), 1);
  assert.equal(fitScale({ width: 400, height: 800 }, { width: 400, height: 400 }), 0.5);
});

test('the page around the app sets the pace of its animation', () => {
  const asked = [], ran = [];
  const parent = { postMessage: message => asked.push(message.type) };
  let deliver;
  const app = { parent, performance: { timeOrigin: 1000 }, reportError: error => ran.push(error.message),
    addEventListener: (_, listener) => { deliver = listener; } };
  framesFromPage(app);
  const frame = time => deliver({ source: parent, data: { type: 'tether:frame', time } });

  app.requestAnimationFrame(time => { ran.push(time); app.requestAnimationFrame(next => ran.push(next)); });
  const dropped = app.requestAnimationFrame(() => ran.push('dropped'));
  app.requestAnimationFrame(() => { throw new Error('broken'); });
  app.cancelAnimationFrame(dropped);
  assert.deepEqual(asked, ['tether:frame'], 'one request for all that wait');
  deliver({ source: {}, data: { type: 'tether:frame', time: 0 } });
  assert.deepEqual(ran, [], 'only the page around it counts');
  frame(1016);
  assert.deepEqual(ran, [16, 'broken'], 'what a frame asks for waits for the next one');
  assert.equal(asked.length, 2);
  frame(1032);
  assert.deepEqual(ran, [16, 'broken', 32]);
  assert.equal(asked.length, 2, 'a still app asks for nothing');
});

const packed = text => gzipSync(text).toString('base64');
const part = (number, pieces = 0) => ({ path: '/parts/' + number, kind: 'edit', forget: [], pieces });
const edits = (version, parts, share = 'mine') => ({ share, version, status: 'ready', message: '', starts: 1, parts });

/** Tether's page as share.py writes it, up to the addresses that followEdits.ts asks for. */
async function sharedPage(files, claude) {
  const window = {
    claude,
    fetch: async address => {
      const found = files[address];
      return found === undefined ? new Response(null, { status: 404 })
        : new Response(typeof found === 'string' ? found : JSON.stringify(found));
    },
  };
  runInNewContext(await readFile(new URL('hosted.js', import.meta.url), 'utf8'), {
    window, Response, Blob, DecompressionStream, Uint8Array, atob, btoa, addEventListener() {},
    setTimeout: (done, time) => setTimeout(done, time / 100),
    document: { getElementById: () => ({ textContent: JSON.stringify({ build: 'b', follows: true, share: 'mine' }) }) },
    Element: { prototype: {} },
  });
  return {
    edits: async version => (await window.fetch('/edits?after=' + version)).json(),
    part: async path => atob(await (await window.fetch(path)).text()),
  };
}

test('a shared page on any host reads the edits from its folder', async () => {
  const files = { 'edits.json': edits(1, [part(1)]), 'parts/1.txt': packed('first'), 'parts/2.txt': packed('second') };
  const page = await sharedPage(files);
  assert.equal((await page.edits(0)).version, 1);
  assert.equal(await page.part('/parts/1'), 'first');
  const next = page.edits(1);
  files['edits.json'] = edits(2, [part(1), part(2)]);
  assert.equal((await next).version, 2);
  assert.equal(await page.part('/parts/2'), 'second');
  await assert.rejects(page.part('/parts/3'), /newer edit/);
});

test('a shared Artifact reads the edits since from its database', async () => {
  const documents = { 'edits/other-9': edits(9, [], 'other'), 'edits/mine-2': edits(2, [part(1), part(2, 2)]) };
  const code = packed('second'.repeat(20));
  documents['parts/mine-2-0'] = { data: code.slice(0, 16) };
  documents['parts/mine-2-1'] = { data: code.slice(16) };
  const snapshot = path => ({ exists: path in documents, data: () => documents[path] });
  let changed;
  const all = () => ({ docs: Object.keys(documents).filter(path => path.startsWith('edits/')).map(snapshot) });
  const database = {
    doc: path => ({ get: async () => snapshot(path) }),
    collection: () => ({ onSnapshot(listener) { changed = () => listener(all()); setTimeout(changed); } }),
  };
  const files = { 'edits.json': edits(1, [part(1)]), 'parts/1.txt': packed('first'), 'parts/3.txt': packed('third') };
  const page = await sharedPage(files, { use: async () => database });
  assert.equal((await page.edits(0)).version, 2, 'opens with the latest edit, not with the app as it was published');
  assert.equal(await page.part('/parts/1'), 'first');
  assert.equal(await page.part('/parts/2'), 'second'.repeat(20));
  const next = page.edits(2);
  documents['edits/mine-3'] = edits(3, [part(1), part(3, 1)]);
  changed();
  assert.equal((await next).version, 3);
  assert.equal(await page.part('/parts/3'), 'third', 'a folder that was published again has what the database has not');
});

test('a shared Artifact that was published again opens its folder if that is newer', async () => {
  const database = { collection: () => ({
    onSnapshot: listener => setTimeout(listener, 0, { docs: [{ data: () => edits(2, [part(2, 1)]) }] }),
  }) };
  const files = { 'edits.json': edits(3, [part(1), part(3)]) };
  assert.equal((await (await sharedPage(files, { use: async () => database })).edits(0)).version, 3);
});

test('a shared Artifact shows the app when its database does not answer', async () => {
  const files = { 'edits.json': edits(1, [part(1)]) };
  for (const use of [async () => null, async () => { throw new Error('refused'); }, () => new Promise(() => {})]) {
    assert.equal((await (await sharedPage(files, { use })).edits(0)).version, 1);
  }
});

/** A shared page whose app answers commands with `answer`, and says with `opens` how each opening went. */
async function hostedApp(answer, opens = () => ({})) {
  const told = [], heard = {}, window = { fetch: async () => new Response(null, { status: 404 }) };
  let listener, openings = 0;
  const contentWindow = { postMessage(data, _, [port] = []) {
    const { action = 'open', id, line, language = data.look?.language } = data.command ?? data.preview;
    told.push(action + ' ' + (id ? id + ':' + line : language ?? ''));
    port?.postMessage(answer(data.command));
  } };
  const frame = { style: {}, contentWindow, setAttribute() {}, addEventListener(type, run) { heard[type] = run; }, get src() { return 'app.html'; }, set src(_) {
    const went = opens(++openings);
    setTimeout(() => {
      listener({ source: contentWindow, data: { type: 'tether:waiting' } });
      listener({ source: contentWindow, data: { type: 'tether:app', ...went } });
    });
  } };
  runInNewContext(await readFile(new URL('hosted.js', import.meta.url), 'utf8'), {
    window, Response, Blob, MessageChannel, setTimeout, clearTimeout, Object, Error,
    addEventListener: (_, run) => { listener = run; },
    document: { getElementById: () => ({ textContent: JSON.stringify({ build: 'b', name: 'App' }) }), createElement: () => frame, body: { append() {} } },
    Element: { prototype: {} },
  });
  const run = command => window.fetch('/screen', { body: JSON.stringify({ ...command, build: 'b', screen: '1', width: 402, height: 874 }) });
  return { told, show: (id, line) => run({ action: 'preview', id, line }), list: () => run({ action: 'previews' }),
    speak: language => run({ action: 'settings', textSize: '', language }), reopen() { heard.reopen(); frame.src = frame.src; } };
}

test('a compiled line is found in the source as it is now', () => {
  const files = { 'App/Row.swift': ['Views/Row.swift', [[10, 2], [30, -1]], [[10, 40], [12, -2]]] };
  for (const [line, now, mark] of [[9, 9, 9], [10, 12, 10], [29, 31, 29], [30, 29, 27]]) {
    assert.deepEqual(placeNow(files, { file: 'App/Row.swift', line }), { file: 'Views/Row.swift', line: now, mark });
  }
  assert.deepEqual(placeNow(files, { file: 'App/New.swift', line: 3 }), { file: 'New.swift', line: 3, mark: 3 });
});

test('an element gets the code of the view that is as large as it', () => {
  const view = (name, x, width) => ({ name, frame: { x, y: 0, width, height: 40 } });
  const views = [view('Text', 40, 20), view('Button', 20.5, 60), view('HStack', 0, 300)];
  assert.equal(viewAround({ x: 20, y: 0, width: 60, height: 40 }, views).name, 'Button');
  assert.equal(viewAround({ x: 0, y: 0, width: 400, height: 40 }, views), undefined);
});

test('a preview is shown in the app that runs, or opens it again if that cannot change', async () => {
  const { told, show } = await hostedApp(({ id }) => id === 'Later' && told.length < 5 ? { error: 'Open the app again.' } : { result: new Blob([]) });
  assert.equal((await show('First', 1)).status, 200);
  assert.deepEqual(told, ['open First:1', 'preview First:1']);
  assert.equal((await show('Second', 2)).status, 200);
  assert.equal((await show('Later', 3)).status, 200);
  assert.deepEqual(told.slice(2, 5), ['preview Second:2', 'preview Later:3', 'open Later:3']);
});

test('an app that cannot change its language while it runs is opened again in it', async () => {
  const { told, show, speak } = await hostedApp(({ action }) => action === 'settings' && told.length < 4 ? { error: 'Open the app again.' } : { result: new Blob([]) });
  await show('');
  assert.equal((await speak('ar')).status, 200);
  assert.deepEqual(told, ['open ', 'preview ', 'settings ar', 'open ar', 'settings ar', 'settings ar']);
});

test('an app that an edit opens again is asked for its previews once it has opened', async () => {
  let opened = 0, edit;
  const { told, show, list, reopen } = await hostedApp(({ action }) => {
    if (action === 'previews' && edit) edit = edit();
    return { result: new Blob([`${action} ${opened}`]) };
  }, count => { opened = count; return {}; });
  assert.equal(await (await list()).text(), 'previews 1', 'waits for the first time too');
  await show('First', 1);
  reopen();
  assert.equal(await (await list()).text(), 'previews 2');
  // The edit comes before the app has answered.
  edit = reopen;
  assert.equal(await (await list()).text(), 'previews 3');
  assert.equal(told.filter(text => text.startsWith('open')).at(-1), 'open First:1');
});

test('a preview that stops says so, and the next one opens', async () => {
  const { told, show } = await hostedApp(() => ({ result: new Blob([]) }), count => count === 1 ? { failed: 'Fatal error' } : {});
  assert.equal((await show('Broken', 1)).status, 503);
  assert.equal((await show('Fine', 2)).status, 200);
  assert.deepEqual(told, ['open Broken:1', 'open Fine:2', 'preview Fine:2']);
});

test('an app whose picture is taken has the same time and the same random numbers each time', async () => {
  const code = await readFile(new URL('./pictures/still.js', import.meta.url), 'utf8');
  async function run(busy) {
    const seen = [], listeners = {};
    const window = {
      Date, Image: class {}, performance: {}, crypto: {}, Math: Object.create(Math), setTimeout, Map, Set, Promise,
      requestAnimationFrame() {}, reportError: error => seen.push(error.message),
      document: { addEventListener: (type, heard) => { listeners[type] = heard; } },
    };
    window.window = window;
    runInNewContext(code, window);
    const began = window.Date.now();
    // How many frames an app needs to open is up to the computer. They take no time.
    await new Promise(opened => {
      const frame = left => window.requestAnimationFrame(now => {
        assert.equal(now, 0);
        if (left) return frame(left - 1);
        listeners.swiftuiwebready();
        opened();
      });
      frame(busy);
    });
    const animate = now => { seen.push(Math.round(now)); if (now < 60) window.requestAnimationFrame(animate); };
    window.requestAnimationFrame(animate);
    // The page's own clock, not the computer's.
    const { setTimeout: later } = window;
    later(name => seen.push(name), 40, 'later');
    later(name => seen.push(name), 20, 'sooner');
    later(() => { throw new Error('stopped'); }, 30);
    const never = later(() => seen.push('never'), 10);
    window.clearTimeout(never);
    const every = window.setInterval(() => { seen.push('again'); if (seen.length > 8) window.clearInterval(every); }, 25);
    await window.tetherPass(100);
    return [...seen, new window.Date().getTime() - began, new window.Date(5).getTime(), window.Math.random(),
      ...window.crypto.getRandomValues(new Uint8Array(4))];
  }
  const first = await run(1);
  assert.deepEqual(first.slice(0, 11), [17, 'sooner', 'again', 'stopped', 33, 'later', 'again', 50, 67, 'again', 100]);
  assert.deepEqual(await run(9), first);
});
