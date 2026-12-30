// The Network tab's list as the page draws it, against a small stand-in for the DOM: the one menu
// all rows share must act on the row under the press, close when that row leaves the list, and
// open nowhere else.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, registerHooks } from 'node:module';
import test from 'node:test';
import type { TestContext } from 'node:test';
import { fileURLToPath } from 'node:url';
import { document } from './standInDom.ts';
import type { Node } from './standInDom.ts';

const web = createRequire(new URL('../../Web/package.json', import.meta.url));
const ts = web('typescript');
const React = web('react');

// MARK: What surrounds the list, stubbed

const globals = globalThis as Record<string, any>;
/** What the page copied. */
const copied: string[] = [];
globals.__stubs = { React, copied };

const source = (path: string) => new URL(`../../Web/src/${path}`, import.meta.url);
const component = source('components/NetworkTab.tsx');
const menu = source('ui/MacMenu.tsx');
const modules = [component.href, menu.href, source('components/NetworkRows.tsx').href];
const symbols = /import \{([^}]*)\} from 'lucide-react'/.exec(readFileSync(component, 'utf8'))![1].split(',').map((name) => name.trim());

const PRELUDE = 'const { React, copied } = globalThis.__stubs; const h = React.createElement; const Pass = ({ children }) => children ?? null;\n';
const STUBS: Record<string, string> = {
  'lucide-react': [...symbols, 'Check'].filter((name, at, all) => all.indexOf(name) === at)
    .map((name) => `export const ${name} = () => null;`).join('\n'),
  // The menu's own wiring is under test, so only the library below it is replaced.
  '@base-ui/react/context-menu': `export const ContextMenu = {
    Root: ({ open, onOpenChange, children }) => h('x-menu', { 'data-open': String(open), onOpenChange }, children),
    Trigger: ({ render, onContextMenu, onTouchStart, onTouchEnd }) => h('x-trigger', { onContextMenu, onTouchStart, onTouchEnd }, render),
    Portal: Pass, Positioner: Pass, Popup: Pass,
    Item: ({ disabled, onClick, children }) => h('x-item', { 'data-disabled': disabled ? 'true' : 'false', onClick }, children),
  };`,
  '@base-ui/react/menu': `export const Menu = {
    Root: Pass, Trigger: () => null, Portal: Pass, Positioner: Pass, Popup: Pass, Separator: () => null,
    Item: ({ disabled, onClick, children }) => h('x-item', { 'data-disabled': disabled ? 'true' : 'false', onClick }, children),
  };`,
  '../lib/saving.ts': 'export const copyText = async (text) => { copied.push(text); }; export const saveBlob = () => {};',
  '../ui/MacCollapsible.tsx': 'export const MacCollapsibleCard = () => null;',
  '../ui/MacControls.tsx': `export const DestructiveButton = (props) => h('button', props);
    export const MacFilterField = (props) => h('x-filter', props);
    export const MacSegmentedControl = () => null;`,
  '../ui/MacSelect.tsx': 'export const MacSelect = () => null;',
  '../ui/MacSwitch.tsx': 'export const MacSwitch = () => null;',
  '../ui/MacTooltip.tsx': 'export const MacTooltip = Pass;',
  './MacTooltip.tsx': 'export const MacTooltip = Pass;',
};

const hooks = registerHooks({
  resolve(specifier, context, next) {
    const ours = modules.includes(context.parentURL ?? '');
    if (ours && specifier in STUBS) return { url: `stub:${specifier}`, shortCircuit: true };
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.startsWith('stub:')) return { format: 'module', source: PRELUDE + STUBS[url.slice(5)], shortCircuit: true };
    if (!modules.includes(url)) return next(url, context);
    const { outputText } = ts.transpileModule(readFileSync(fileURLToPath(url), 'utf8'), {
      compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
    });
    return { format: 'module', source: outputText, shortCircuit: true };
  },
});
const { NetworkTab } = await import(component.href);
hooks.deregister();
const { createRoot } = web('react-dom/client');

// MARK: A device's requests

const request = (id: number, more = {}) => ({
  id, kind: 'http', state: 'completed', method: 'GET', url: `https://example.com/item/${id}`, host: 'example.com',
  path: `/item/${id}`, status: 200, startedAt: '2026-12-01T10:00:00Z', ...more,
});

document.visibilityState = 'visible';

const act = (work: () => unknown) => React.act(async () => {
  await work();
});

/** The tab over requests 1 to 5, of which 3 is a tunnel; `host` changes what the device has recorded. */
async function networkTab(context: TestContext, oldestId = 1) {
  context.mock.timers.enable({ apis: ['setInterval'] });
  copied.length = 0;
  const host = { requests: [1, 2, 3, 4, 5].map((id) => request(id, id === 3 ? { kind: 'tunnel', url: 'https://example.com:443' } : {})), oldestId };
  const reply = (value: unknown) => ({ type: 'tool', text: JSON.stringify(value), images: [], isError: false, truncated: false });
  const callTool = async (name: string, args: Record<string, any> = {}) => {
    if (name === 'network_status') return reply({ capturing: true });
    if (name === 'network_clear') host.requests = [];
    if (name === 'network_request') return reply({ ...host.requests.find((item) => item.id === args.id), curl: `curl item ${args.id}` });
    return reply({
      now: 'now', recorded: host.requests.length, matching: host.requests.length, capturing: true, requests: host.requests,
      oldestId: host.requests.length > 0 ? host.oldestId : null, newestId: host.requests.at(-1)?.id ?? null,
    });
  };
  const element = document.createElement('div');
  const root = createRoot(element);
  context.after(() => act(() => root.unmount()));
  await act(() => root.render(React.createElement(NetworkTab, {
    callTool, device: { id: 'device-1', name: 'Test iPhone', platform: 'ios', state: 'booted' }, active: true, canRelaunch: false,
  })));

  const one = (test: (node: Node) => boolean): Node => {
    const found = element.all(test)[0];
    assert.ok(found, 'not on the page');
    return found;
  };
  const list = () => one((node) => node.getAttribute('id') === 'network-list');
  const rows = () => list().all((node) => node.getAttribute('data-request-id') !== null);
  const row = (id: number) => one((node) => node.getAttribute('data-request-id') === String(id));
  const shared = () => one((node) => node.tagName === 'X-MENU');
  const items = () => shared().all((node) => node.tagName === 'X-ITEM');
  const setOpen = (open: boolean) => act(() => shared().props.onOpenChange(open));
  return {
    host, list, row, setOpen,
    ids: () => rows().map((item) => Number(item.dataset.requestId)),
    text: () => element.textContent,
    menus: () => element.all((node) => node.tagName === 'X-MENU').length,
    button: (label: string) => one((node) => node.tagName === 'BUTTON' && [node.textContent, node.getAttribute('aria-label')].includes(label)),
    /** A press on `target`: what the library does with it unless the page keeps the event from it. */
    async press(target: Node, how: 'onContextMenu' | 'onTouchStart' = 'onContextMenu') {
      let kept = false;
      let stopped = false;
      const trigger = one((node) => node.tagName === 'X-TRIGGER');
      await act(() => trigger.props[how]({ target, preventBaseUIHandler: () => { kept = true; }, stopPropagation: () => { stopped = true; } }));
      if (!kept) await setOpen(true);
      return { kept, stopped };
    },
    /** A browser synthesizes a click after touchend unless the menu kept the press. */
    touchClicksRow() {
      const trigger = one((node) => node.tagName === 'X-TRIGGER');
      const currentTarget = { hasAttribute: (key: string) => key === 'data-popup-open' && shared().getAttribute('data-open') === 'true' };
      let clicks = true;
      trigger.props.onTouchEnd({ currentTarget, preventDefault: () => { clicks = false; } });
      return clicks;
    },
    open: () => shared().getAttribute('data-open') === 'true',
    items: () => items().map((item) => item.textContent + (item.dataset.disabled === 'true' ? ' (off)' : '')),
    choose: async (label: string) => {
      await act(() => items().find((item) => item.textContent === label)!.props.onClick());
      await setOpen(false);
    },
    filter: (value: string) => act(() => one((node) => node.tagName === 'X-FILTER').props.onChange(value)),
    /** One look at what the device has recorded since. */
    poll: () => act(() => context.mock.timers.tick(1000)),
    click: (target: Node) => act(() => target.props.onClick({})),
  };
}

// MARK: The menu

test('one menu serves all rows and acts on the row under the press', async (context) => {
  const page = await networkTab(context);
  assert.deepEqual(page.ids(), [1, 2, 3, 4, 5]);
  assert.equal(page.menus(), 1);

  // The press lands on something inside the row.
  assert.deepEqual(await page.press(page.row(2).all((node) => node.textContent === '/item/2')[0]), { kept: false, stopped: false });
  assert.ok(page.open());
  assert.deepEqual(page.items(), ['Copy URL', 'Copy as cURL']);
  await page.choose('Copy URL');
  await page.press(page.row(4));
  await page.choose('Copy as cURL');
  assert.deepEqual(copied, ['https://example.com/item/2', 'curl item 4']);
});

test('a second row pressed while the menu is open takes it over', async (context) => {
  const page = await networkTab(context);
  await page.press(page.row(1));
  await page.press(page.row(5));
  await page.choose('Copy URL');
  assert.deepEqual(copied, ['https://example.com/item/5']);
});

test('a connection that was not read has no cURL command', async (context) => {
  const page = await networkTab(context);
  await page.press(page.row(3));
  assert.deepEqual(page.items(), ['Copy URL', 'Copy as cURL (off)']);
});

test('where there is no row the browser does what it would without a menu', async (context) => {
  const page = await networkTab(context, 0);
  for (const target of [page.list(), page.list().childNodes[1], page.button('Show Earlier Requests')]) {
    // Stopped as well, for the menu's listener on the document would keep the browser's menu away.
    assert.deepEqual(await page.press(target), { kept: true, stopped: true });
    assert.equal((await page.press(target, 'onTouchStart')).kept, true);
    assert.equal(page.open(), false);
  }
  await page.filter('nothing like it');
  assert.match(page.text(), /No Results/);
  assert.equal((await page.press(page.list().childNodes[0])).kept, true);
});

test('a long press opens the menu of the row it began on', async (context) => {
  const page = await networkTab(context);
  assert.ok(page.touchClicksRow());
  await page.press(page.row(4), 'onTouchStart');
  assert.ok(page.open());
  assert.ok(!page.touchClicksRow());
  await page.choose('Copy URL');
  assert.ok(page.touchClicksRow());
  assert.deepEqual(copied, ['https://example.com/item/4']);
});

test('the menu closes when its row leaves the list, and stays closed when the row comes back', async (context) => {
  const page = await networkTab(context);
  await page.press(page.row(2));
  await page.filter('item/4');
  assert.deepEqual(page.ids(), [4]);
  assert.equal(page.open(), false);
  // It fades out with the entries it had.
  assert.deepEqual(page.items(), ['Copy URL', 'Copy as cURL']);
  await page.filter('');
  assert.deepEqual(page.ids(), [1, 2, 3, 4, 5]);
  assert.equal(page.open(), false);

  // Pushed out by newer requests.
  await page.press(page.row(1));
  page.host.requests = [4, 5, 6].map((id) => request(id));
  page.host.oldestId = 4;
  await page.poll();
  assert.deepEqual(page.ids(), [4, 5, 6]);
  assert.equal(page.open(), false);

  await page.press(page.row(5));
  await page.click(page.button('Clear'));
  assert.deepEqual(page.ids(), []);
  assert.equal(page.open(), false);
});

test('a row that leaves during a long press opens no menu', async (context) => {
  const page = await networkTab(context);
  const row = page.row(2);
  await page.filter('item/4');
  await page.press(row, 'onTouchStart');
  assert.equal(page.open(), false);
});

test('the menu stays open while other requests come and go', async (context) => {
  const page = await networkTab(context);
  await page.press(page.row(4));
  page.host.requests = [4, 5, 6].map((id) => request(id, id === 4 ? { kind: 'tunnel' } : {}));
  page.host.oldestId = 4;
  await page.poll();
  assert.ok(page.open());
  assert.deepEqual(page.items(), ['Copy URL', 'Copy as cURL (off)']);
});
