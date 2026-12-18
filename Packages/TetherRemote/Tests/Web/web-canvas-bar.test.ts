// The canvas's bar at a phone's width: the selected device's controls wrap into rows instead of
// running past the window's edges. The layout itself is measured in a browser, at 320, 390 and 430
// px wide; this holds the rules it rests on.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const css = readFileSync(new URL('../../Web/src/style.css', import.meta.url), 'utf8')
  .replaceAll(/\/\*[\s\S]*?\*\//g, '');
const panel = readFileSync(new URL('../../Web/src/components/CanvasPanel.tsx', import.meta.url), 'utf8');

/** The declarations of the first rule whose selector is exactly `selector`. */
function rule(selector: string): string {
  const escaped = selector.replaceAll(/[.*+?^${}()|[\]\\>:]/g, '\\$&');
  const body = css.match(new RegExp(`\\n\\s*${escaped}\\s*\\{([^}]*)\\}`))?.[1];
  assert.ok(body !== undefined, `style.css has a ${selector} rule`);
  return body;
}

test('the selected device’s controls sit in a box that may shrink to the bar, so they wrap', () => {
  assert.match(panel, /<div className="canvas-bar-controls">\{toolbar\}<\/div>/);
  const box = rule('.canvas-bar-controls');
  assert.match(box, /flex:\s*0 1 auto;/);
  assert.match(box, /min-width:\s*0;/);
  assert.match(box, /max-width:\s*100%;/);
  // The bar itself wraps its parts, and the controls' own bar wraps its capsules (Toolbar.tsx).
  assert.match(rule('.canvas-bar'), /flex-wrap:\s*wrap;/);
  assert.match(readFileSync(new URL('../../Web/src/components/Toolbar.tsx', import.meta.url), 'utf8'),
    /id="toolbar"[\s\S]{0,200}flex-wrap/);
  // Hidden while no device is selected, it leaves no gap behind.
  assert.match(rule('.canvas-bar-controls:has(> #toolbar[hidden])'), /display:\s*none;/);
});
