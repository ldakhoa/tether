// Render the browser's actual dialog components, with the same shared controls as the page.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire, registerHooks } from 'node:module';
import test from 'node:test';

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
