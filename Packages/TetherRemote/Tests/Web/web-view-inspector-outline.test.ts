// The View Inspector's outline as the page draws it: React renders the window against a small
// stand-in for the DOM, with the menus, fields and symbols around the outline stubbed. A hover or a
// camera frame must draw no row again, and the context menu and the keys must still act on the
// row they should.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, registerHooks } from 'node:module';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const web = createRequire(new URL('../../Web/package.json', import.meta.url));
const ts = web('typescript');

// MARK: A stand-in for the DOM, with what React DOM and the inspector use of it

const frames: ((now: number) => void)[] = [];

class Node {
  nodeType: number;
  nodeName: string;
  tagName: string;
  namespaceURI = 'http://www.w3.org/1999/xhtml';
  ownerDocument: any;
  parentNode: Node | null = null;
  childNodes: Node[] = [];
  attributes = new Map<string, string>();
  style = { setProperty() {} } as Record<string, any>;
  text = '';
  childElementCount = 0;
  scrollLeft = 0;
  scrollWidth = 0;

  constructor(nodeType: number, name: string, ownerDocument?: any) {
    this.nodeType = nodeType;
    this.nodeName = this.tagName = name.toUpperCase();
    this.ownerDocument = ownerDocument;
  }

  get firstChild() { return this.childNodes[0] ?? null; }
  get nextSibling() { return this.parentNode?.childNodes[this.parentNode.childNodes.indexOf(this) + 1] ?? null; }
  appendChild(child: Node) { return this.insertBefore(child, null); }
  insertBefore(child: Node, before: Node | null) {
    child.parentNode?.removeChild(child);
    const at = before ? this.childNodes.indexOf(before) : this.childNodes.length;
    this.childNodes.splice(at, 0, child);
    child.parentNode = this;
    return child;
  }
  removeChild(child: Node) {
    this.childNodes.splice(this.childNodes.indexOf(child), 1);
    child.parentNode = null;
    return child;
  }
  set textContent(value: string) {
    this.childNodes = [];
    this.text = String(value);
  }
  get textContent(): string { return this.text + this.childNodes.map((child) => child.textContent).join(''); }
  set nodeValue(value: string) { this.text = value; }
  setAttribute(name: string, value: unknown) { this.attributes.set(name, String(value)); }
  removeAttribute(name: string) { this.attributes.delete(name); }
  getAttribute(name: string) { return this.attributes.get(name) ?? null; }
  toggleAttribute() {}
  addEventListener() {}
  removeEventListener() {}
  replaceChildren() {}
  scrollIntoView() {}
  setPointerCapture() {}
  getBoundingClientRect() { return { x: 0, y: 0, left: 0, top: 0, width: 800, height: 600 }; }

  /** Every element under this one that `test` holds for, in document order. */
  all(test: (node: Node) => boolean): Node[] {
    return this.childNodes.flatMap((child) => [...(child.nodeType === 1 && test(child) ? [child] : []), ...child.all(test)]);
  }
  /** Only the `[data-id]` and `[data-id="…"]` selectors the outline uses. */
  querySelector(selector: string) {
    const id = /^\[data-id="(.*)"\]$/.exec(selector)?.[1];
    return this.all((node) => node.getAttribute('data-id') === id)[0] ?? null;
  }
  closest(_selector: string): Node | null {
    return this.attributes.has('data-id') ? this : this.parentNode?.closest(_selector) ?? null;
  }
  get dataset() { return { id: this.getAttribute('data-id') ?? undefined }; }
  /** The props React last gave the element, to call its handlers with. */
  get props(): any {
    return (this as any)[Object.keys(this).find((key) => key.startsWith('__reactProps')) as string];
  }
}

const document: any = new Node(9, '#document');
document.createElement = (name: string) => new Node(1, name, document);
document.createElementNS = (_: string, name: string) => new Node(1, name, document);
document.createTextNode = (text: string) => {
  const node = new Node(3, '#text', document);
  node.text = text;
  return node;
};
document.documentElement = document.createElement('html');

const globals = globalThis as Record<string, any>;
Object.assign(globals, {
  window: globalThis,
  document,
  HTMLIFrameElement: class {},
  addEventListener() {},
  removeEventListener() {},
  CSS: { escape: (value: string) => value },
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  ResizeObserver: class { observe() {} disconnect() {} },
  requestAnimationFrame: (callback: (now: number) => void) => frames.push(callback),
  cancelAnimationFrame() {},
  IS_REACT_ACT_ENVIRONMENT: true,
});
document.defaultView = globalThis;

// MARK: What surrounds the outline, stubbed

const React = web('react');
/** Rows drawn, counted by their symbol, and times the outline was drawn, counted by its menu. */
const drawn = { rows: 0, outline: 0 };
globals.__stubs = { React, drawn };

const component = new URL('../../Web/src/components/ViewInspector.tsx', import.meta.url);
const symbols = /import \{([^}]*)\} from 'lucide-react'/.exec(readFileSync(component, 'utf8'))![1]
  .split(',').map((name) => name.trim().split(' as ')[0]).filter(Boolean);

const PRELUDE = 'const { React, drawn } = globalThis.__stubs; const h = React.createElement;\n';
const STUBS: Record<string, string> = {
  'lucide-react': symbols.map((name) => `export function ${name}({ className }) {
    if (className?.startsWith('vi-kind ')) drawn.rows += 1;
    return null;
  }`).join('\n'),
  '@base-ui/react/popover': `const Pass = ({ children }) => children ?? null;
    export const Popover = { Root: Pass, Trigger: () => null, Portal: Pass, Positioner: Pass, Popup: Pass };`,
  '../ui/MacControls.tsx': `export const MacFilterField = (props) => h('x-filter', props);
    export const MacSegmentedControl = () => null;`,
  '../ui/MacCollapsible.tsx': 'export const MacCollapsibleCard = () => null;',
  '../ui/MacMenu.tsx': `export function MacContextMenu({ trigger, children }) {
      if (trigger.props.role === 'tree') drawn.outline += 1;
      return h(React.Fragment, null, trigger, h('x-menu', null, children));
    }
    export const MacMenu = ({ trigger }) => trigger;
    export const MacMenuItem = ({ label, disabled, onClick }) => h('x-item', { 'data-label': label, disabled, onClick });
    export const MacMenuSeparator = () => null;`,
  '../ui/MacSelect.tsx': 'export const MacSelect = () => null;',
  '../ui/MacSlider.tsx': 'export const MacSlider = () => null;',
  '../ui/MacStepper.tsx': 'export const MacStepper = () => null;',
  '../ui/MacSwitch.tsx': 'export const MacSwitch = () => null;',
  '../ui/MacTooltip.tsx': 'export const MacTooltip = ({ children }) => children;',
};

const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL === component.href && specifier in STUBS) return { url: `stub:${specifier}`, shortCircuit: true };
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url.startsWith('stub:')) return { format: 'module', source: PRELUDE + STUBS[url.slice(5)], shortCircuit: true };
    if (url !== component.href) return next(url, context);
    const { outputText } = ts.transpileModule(readFileSync(fileURLToPath(url), 'utf8'), {
      compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 },
    });
    return { format: 'module', source: outputText, shortCircuit: true };
  },
});
const { ViewInspector } = await import(component.href);
hooks.deregister();
const { createRoot } = web('react-dom/client');

// MARK: An app's views

const view = (id: number, parent: number | null, chain: string[], text?: string) => {
  const screen = { x: 0, y: id * 20, width: 200, height: 20 };
  return {
    id, layer: id + 100, parent, class: chain[0], classChain: chain, text, frame: screen,
    bounds: { ...screen, y: 0 }, screen, depth: 0, hidden: false, alpha: 1, effectivelyHidden: false, canDraw: true,
  };
};

const hierarchy = (title: string) => ({
  app: { name: 'Notes Demo', bundleId: 'com.example.Notes' },
  device: 'Test iPhone',
  screen: { width: 400, height: 800 },
  views: [
    view(1, null, ['UIWindow', 'UIView']),
    view(2, 1, ['UIView']),
    view(3, 2, ['UILabel', 'UIView'], title),
    view(4, 2, ['UIStackView', 'UIView']),
    view(5, 4, ['UIButton', 'UIControl', 'UIView']),
    view(6, 5, ['UIImageView', 'UIView']),
  ],
  total: 6,
  omitted: 0,
  hiddenLeftOut: 0,
});

const act = (work: () => unknown) => React.act(async () => {
  await work();
});

/** The window open on the views above, with every row of the outline shown. */
async function inspector() {
  let title = 'Groceries';
  const reply = (value: unknown) => ({ type: 'tool', text: JSON.stringify(value), images: [], isError: false, truncated: false });
  const connection = {
    request: async (build: (id: number) => unknown) => {
      const asked = JSON.stringify(build(1));
      if (asked.includes('lookin_hierarchy')) return reply(hierarchy(title));
      return reply({
        device: 'Test iPhone', foreground: 'com.example.Notes', setup: '',
        apps: [{ name: 'Notes Demo', bundleId: 'com.example.Notes', displayName: 'Notes Demo', protocolVersion: 7, supported: true, inBackground: false, foreground: true, screen: null, serverVersion: '1.2.8' }],
      });
    },
  };
  const host = document.createElement('div');
  const root = createRoot(host);
  await act(() => root.render(React.createElement(ViewInspector, {
    device: { id: 'device-1', name: 'Test iPhone', platform: 'ios', state: 'booted' },
    connection,
    tools: new Set(['lookin_status', 'lookin_hierarchy']),
    onClose() {},
  })));

  const one = (test: (node: Node) => boolean): Node => {
    const found = host.all(test)[0];
    assert.ok(found, 'not on the page');
    return found;
  };
  const labelled = (label: string) => one((node) => node.getAttribute('aria-label') === label);
  const tree = () => one((node) => node.getAttribute('role') === 'tree');
  const rows = () => host.all((node) => node.getAttribute('role') === 'treeitem');
  const names = () => rows().map((row) => row.all((node) => node.getAttribute('class') === 'vi-row-class')[0].textContent);
  const row = (name: string) => {
    const at = names().indexOf(name);
    assert.ok(at >= 0, `no ${name} row in ${names().join(', ')}`);
    return rows()[at];
  };
  const event = { preventDefault() {}, stopPropagation() {}, altKey: false };
  // The outline's own menu: the canvas has one too.
  const menu = () => one((node) => node.getAttribute('class')?.startsWith('vi-outline') === true && node.tagName === 'ASIDE')
    .all((node) => node.tagName === 'X-ITEM');
  const page = {
    rows,
    names,
    row,
    tree,
    selected: () => rows().filter((item) => item.getAttribute('aria-selected') === 'true')
      .map((item) => item.all((node) => node.getAttribute('class') === 'vi-row-class')[0].textContent),
    text: () => host.textContent,
    click: (name: string) => act(() => row(name).props.onClick(event)),
    hover: (name: string) => act(() => row(name).props.onPointerEnter(event)),
    key: (key: string) => act(() => tree().props.onKeyDown({ ...event, key })),
    rightClick: (name: string) => act(() => tree().props.onContextMenu({ target: row(name) })),
    items: () => menu().map((item) => item.getAttribute('data-label')),
    choose: (label: string) => act(() => menu().find((item) => item.getAttribute('data-label') === label)!.props.onClick()),
    press: (label: string) => act(() => labelled(label).props.onClick(event)),
    filter: (value: string) => act(() => one((node) => node.tagName === 'X-FILTER').props.onChange(value)),
    /** Runs the frames asked for, as the screen's refresh would. */
    frame: () => act(() => {
      for (const callback of frames.splice(0)) callback(performance.now());
    }),
    async reload(next: string) {
      title = next;
      await page.press('Reload');
    },
    close: () => act(() => root.unmount()),
  };
  await page.click('UIWindow');
  await page.rightClick('UIWindow');
  await page.choose('Expand Everything Inside');
  await page.frame();
  return page;
}

const ALL = ['UIWindow', 'UIView', 'UILabel', 'UIStackView', 'UIButton', 'UIImageView'];

test('a camera frame or a hover draws neither the outline nor a row again', async () => {
  const page = await inspector();
  assert.deepEqual(page.names(), ALL);
  const zoom = () => /(\d+)%/.exec(page.text())![1];
  Object.assign(drawn, { rows: 0, outline: 0 });
  const before = zoom();
  await page.press('Zoom In');
  await page.frame();
  await page.press('Zoom In');
  await page.frame();
  assert.notEqual(zoom(), before, 'the camera moved');
  for (const name of ['UILabel', 'UIButton']) await page.hover(name);
  await act(() => page.tree().props.onPointerLeave());
  assert.deepEqual(drawn, { rows: 0, outline: 0 });
  await page.close();
});

test('selecting draws the rows whose selection changed and no other', async () => {
  const page = await inspector();
  await page.click('UILabel');
  drawn.rows = 0;
  await page.click('UIButton');
  assert.deepEqual(page.selected(), ['UIButton']);
  assert.equal(drawn.rows, 2);
  await page.close();
});

test('the context menu acts on the row it was opened on, with that row’s state', async () => {
  const page = await inspector();
  const offCanvas = () => page.rows().map((row) => row.getAttribute('class')!.includes('vi-row-off-canvas'));

  await page.rightClick('UILabel');
  assert.ok(page.items().includes('Hide From Canvas'));
  await page.choose('Hide From Canvas');
  assert.deepEqual(offCanvas(), ALL.map((name) => name === 'UILabel'));
  assert.ok(page.items().includes('Show on Canvas'));
  await page.rightClick('UIButton');
  assert.ok(page.items().includes('Hide From Canvas'));
  await page.choose('Show Everything Hidden From the Canvas');
  assert.deepEqual(offCanvas(), ALL.map(() => false));

  await page.rightClick('UIStackView');
  await page.choose('Collapse');
  assert.deepEqual(page.names(), ['UIWindow', 'UIView', 'UILabel', 'UIStackView']);
  assert.equal(page.row('UIStackView').getAttribute('aria-expanded'), 'false');
  await page.choose('Expand');
  assert.equal(page.row('UIStackView').getAttribute('aria-expanded'), 'true');
  await page.choose('Collapse Everything Inside');
  await page.choose('Expand');
  assert.deepEqual(page.names(), ['UIWindow', 'UIView', 'UILabel', 'UIStackView', 'UIButton']);
  await page.choose('Expand Everything Inside');
  assert.deepEqual(page.names(), ALL);

  await page.rightClick('UIButton');
  await page.choose('Focus on This View');
  assert.deepEqual(page.selected(), ['UIButton']);
  assert.ok(page.items().includes('Show All Views'));
  assert.ok(!page.items().includes('Focus on This View'));
  await page.choose('Show All Views');
  assert.ok(page.items().includes('Focus on This View'));
  await page.close();
});

test('the arrow keys, Home and End move the selection and open and close rows', async () => {
  const page = await inspector();
  const active = () => page.tree().getAttribute('aria-activedescendant');
  await page.key('Home');
  assert.deepEqual(page.selected(), ['UIWindow']);
  await page.key('ArrowDown');
  assert.deepEqual(page.selected(), ['UIView']);
  assert.equal(active(), page.row('UIView').getAttribute('id'));
  await page.key('End');
  assert.deepEqual(page.selected(), ['UIImageView']);
  await page.key('ArrowUp');
  assert.deepEqual(page.selected(), ['UIButton']);
  await page.key('ArrowLeft');
  assert.deepEqual(page.names(), ALL.slice(0, -1));
  await page.key('ArrowLeft');
  assert.deepEqual(page.selected(), ['UIStackView']);
  await page.key('ArrowDown');
  await page.key('ArrowRight');
  assert.deepEqual(page.names(), ALL);
  await page.key('ArrowRight');
  assert.deepEqual(page.selected(), ['UIImageView']);
  await page.close();
});

test('a filter and a new reading of the app reach the rows, with the menu open', async () => {
  const page = await inspector();
  await page.filter('UIButton');
  assert.deepEqual(page.names(), ['UIWindow', 'UIView', 'UIStackView', 'UIButton']);
  assert.ok(page.row('UIStackView').getAttribute('class')!.includes('vi-row-context'));
  await page.filter('');
  assert.deepEqual(page.names(), ALL);
  assert.ok(!page.row('UIStackView').getAttribute('class')!.includes('vi-row-context'));

  await page.rightClick('UILabel');
  assert.match(page.row('UILabel').textContent, /Groceries/);
  await page.reload('Errands');
  assert.match(page.row('UILabel').textContent, /Errands/);
  // The view the menu was for belongs to the old reading: the menu is the canvas's again.
  assert.deepEqual(page.items(), ['Zoom to Fit', 'Show All Views', 'Show Everything Hidden From the Canvas']);
  await page.close();
});
