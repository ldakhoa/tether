// Render the browser's actual dialog components, with the same shared controls as the page.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, registerHooks } from 'node:module';
import test from 'node:test';
import { PageSessions } from '../../Web/src/lib/pageSessions.ts';

const web = createRequire(new URL('../../Web/package.json', import.meta.url));
const ts = web('typescript');
const { createElement: h } = web('react');
const { renderToStaticMarkup: html } = web('react-dom/server');
const { CircleMinus, Trash2, Smartphone } = web('lucide-react');
const source = (path: string) => new URL(`../../Web/src/${path}.tsx`, import.meta.url).href;
const shared = new URL('../../../TetherWebShared/MacControls.tsx', import.meta.url).href;
const dialog = source('ui/MacDialog');

// The shared package resolves React and the icons from the consuming page.
const hooks = registerHooks({
  resolve(specifier, context, next) {
    return next(specifier, context.parentURL === shared ? { ...context, parentURL: dialog } : context);
  },
  load(url, context, next) {
    if (!url.endsWith('.tsx')) return next(url, context);
    const { outputText } = ts.transpileModule(readFileSync(new URL(url), 'utf8'), {
      compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
    });
    return { format: 'module', source: outputText, shortCircuit: true };
  },
});
const { DialogHeader, DialogFooter } = await import(dialog);
const { DestructiveButton } = await import(shared);
const { ShutdownDialog } = await import(source('components/ShutdownDialog'));
const { TypeTextDialog } = await import(source('components/TypeTextDialog'));
const { MediaInput, useMediaImport } = await import(source('components/MediaImport'));
const { PowerCycleDialog } = await import(source('components/PowerCycleDialog'));
hooks.deregister();

const device = { id: 'SIM', name: 'Test Simulator', kind: 'simulator', state: 'booted' };

function destructiveButton(markup: string) {
  const button = markup.match(/<button\b[^>]*class="[^"]*\bdestructive\b[^"]*"[^>]*>.*?<\/button>/g);
  assert.equal(button?.length, 1, markup);
  assert.match(button![0], /\bpush-button\b/);
  assert.match(button![0], /\btext-error\b/);
  assert.match(button![0], /<svg [^>]*aria-hidden="true"/);
  assert.doesNotMatch(button![0], /\bprimary\b/);
  return button![0];
}

test('a single-line title centers beside its device, while a description starts under its title', () => {
  const props = { id: 'control-title', title: 'Control of Test iPhone', icon: h(Smartphone) };
  assert.match(html(h(DialogHeader, props)), /<header class="[^"]*items-center/);
  assert.match(html(h(DialogHeader, { ...props, subtitle: 'Unlock the device.' })), /<header class="[^"]*items-start/);
});

test('Remove Control and Shut Down have the same warning treatment and only confirmation submits', () => {
  const remove = destructiveButton(html(h(DestructiveButton, { icon: CircleMinus }, 'Remove Control')));
  assert.match(remove, /type="button"/);
  assert.match(remove, /Remove Control/);
  const shutdown = destructiveButton(html(h(ShutdownDialog, { device })));
  assert.match(shutdown, /type="submit"/);
  assert.match(shutdown, /Shut Down/);
});

test('a pending Type Text request leaves Cancel available without allowing a second submit', () => {
  const busy = html(h(DialogFooter, { action: 'Type', ready: true, busyLabel: 'Typing…', cancelWhileBusy: true }));
  assert.match(busy, /<button type="button" class="push-button">Cancel<\/button>/);
  assert.match(busy, /<button type="submit"[^>]*disabled[^>]*>Type<\/button>/);
});

test('a cancelled Type Text draft belongs only to the device and hold that opened it', async t => {
  const { document } = await import('./standInDom.ts');
  const { act } = web('react');
  const { createRoot } = web('react-dom/client');
  const create = document.createElement;
  t.mock.method(document, 'createElement', (tag: string) => {
    const element = create(tag);
    element.focus = () => {};
    element.showModal = () => { element.open = true; };
    element.close = () => { element.open = false; };
    return element;
  });
  const host = document.createElement('div');
  const root = createRoot(host);
  t.after(() => act(async () => root.unmount()));
  const field = () => host.querySelector('[aria-label="Text to type"]');
  const button = (label: string) => host.all((node: { textContent: string }) => node.textContent === label)[0];
  const submit = () => act(async () => field().props.onKeyDown({ key: 'Enter', ctrlKey: true, preventDefault() {} }));
  const sent: string[] = [];
  let open = false, current = true;
  const render = (owner: string) => root.render(h(TypeTextDialog, {
    owner, open, deviceName: 'Test phone', current: () => current,
    onSend: async (text: string) => {
      sent.push(text);
      return text === 'ready' ? { refusal: null, keep: false } : { refusal: 'No field has focus.', keep: true };
    },
    onClose: () => { open = false; render(owner); },
  }));
  for (const owner of ['first', 'second', 'replacement']) {
    await act(async () => { open = true; render(owner); });
    assert.equal(field().props.value, '');
    await act(async () => field().props.onChange({ target: { value: owner } }));
    await submit();
    assert.equal(field().props.value, owner);
    assert.match(host.textContent, /No field has focus/);
    await act(async () => button('Cancel').props.onClick());
    assert.equal(open, false);
  }
  await act(async () => { open = true; render('fresh'); });
  await act(async () => field().props.onChange({ target: { value: 'ready' } }));
  const saved = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
  const paste = Promise.withResolvers<string>();
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { readText: () => paste.promise } });
  t.after(() => {
    if (saved) Object.defineProperty(navigator, 'clipboard', saved);
    else Reflect.deleteProperty(navigator, 'clipboard');
  });
  await act(async () => {
    const waiting = button('Paste').props.onClick();
    current = false; // Permission changed before the roster redrew the dialog.
    paste.resolve('old clipboard');
    await waiting;
  });
  assert.equal(field().props.value, 'ready');
  await submit();
  assert.deepEqual(sent, ['first', 'second', 'replacement']);
  current = true;
  await submit();
  assert.equal(open, false);
  assert.equal(sent.at(-1), 'ready');
});

test('Import Media keeps the original selection through the file chooser and every chunk', async t => {
  const { document } = await import('./standInDom.ts');
  const { act } = web('react');
  const host = document.createElement('div');
  const root = web('react-dom/client').createRoot(host);
  t.after(() => act(async () => root.unmount()));
  const events = new Map();
  const sent: unknown[] = [];
  const sessions = new PageSessions();
  let pause: Promise<void> | undefined;
  const connection = {
    protocolVersion: 15, isConnected: true, send: () => true,
    on(key, callback) { events.set(key, callback); return () => events.delete(key); },
    async request(build) {
      const { deviceId, offset } = build(sent.length + 1);
      sent.push([deviceId, offset]);
      await pause;
      return { type: 'done' };
    },
  };
  t.after(sessions.attach(connection, assert.fail));
  const list = registrationId => events.get('devices')({ devices: [{ id: 'A', registrationId }, { id: 'B' }] });
  const grant = () => events.get('deviceSessions')({
    sessions: ['A', 'B'].map(deviceId => ({ deviceId, holder: { kind: 'you' }, sinceMs: 42 })),
  });
  list('first');
  grant();
  let media;
  function Stage({ id }) {
    media = useMediaImport(connection, id, assert.fail);
    return h(MediaInput, { media });
  }
  const render = id => act(async () => root.render(h(Stage, { id })));
  // Synchronous in-memory slices with a promise at the same boundary as a
  // browser file read. A turn drains the promises without waiting for I/O.
  const bytes = new Uint8Array(300_000);
  const file = {
    name: 'sample.png', size: bytes.length,
    slice: (start: number, end: number) => ({ async arrayBuffer() { return bytes.slice(start, end).buffer; } }),
  };
  const input = () => host.querySelector('[id="media-input"]').props;
  const choose = () => input().onClick({ preventDefault: assert.fail });
  const finish = () => act(async () => {
    input().onChange({ target: { files: [file] } });
    await new Promise(resolve => setImmediate(resolve));
  });
  await render('A');
  choose();
  await render('B');
  await finish();
  assert.deepEqual(sent, []);
  await render('A');
  choose();
  list('second');
  await render('A');
  await finish();
  assert.deepEqual(sent, []);
  choose();
  await finish();
  assert.deepEqual(sent, [['A', 0], ['A', 262144]]);
  await act(async () => {
    const reading = media.importMedia([file]);
    list('third');
    await reading;
  });
  assert.equal(sent.length, 2, 'a guest changed before the first file read finished');
  await render('A');
  const waiting = Promise.withResolvers<void>();
  pause = waiting.promise;
  await act(async () => {
    const upload = media.importMedia([file, file]);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(sent.at(-1), ['A', 0]);
    events.get('sessionEnded')({ deviceId: 'A', atMs: 42, reason: { kind: 'expired' } });
    grant();
    waiting.resolve();
    await upload;
  });
  assert.equal(sent.length, 3, 'no late second chunk or next file on a replacement hold');
  await render('A');
  choose();
  await finish();
  assert.deepEqual(sent.slice(3), [['A', 0], ['A', 262144]]);
});

test('erase and delete show a warning, restart and ordinary confirmation keep the primary action', () => {
  destructiveButton(html(h(PowerCycleDialog, { device, kind: 'erase' })));
  const props = { action: 'Delete', ready: true, destructiveIcon: Trash2 };
  const busy = html(h(DialogFooter, { ...props, busyLabel: 'Deleting…' }));
  assert.match(destructiveButton(busy), /disabled/);
  assert.match(busy, /role="status"/);
  for (const markup of [html(h(PowerCycleDialog, { device, kind: 'restart' })), html(h(DialogFooter, { action: 'Done', ready: true }))]) {
    assert.match(markup, /push-button primary/);
    assert.doesNotMatch(markup, /\bdestructive\b/);
  }
});
