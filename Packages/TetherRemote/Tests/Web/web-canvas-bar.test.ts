// The canvas's bar at a phone's width: the selected device's controls wrap into rows instead of
// running past the window's edges, the small buttons have a hit area of 40 px, the selected device's
// name reads at 4.5:1 on its accent, and a device's screen shows the page's focus ring. The layout
// itself is measured in a browser, at 320, 390 and 430 px wide; these hold the rules it rests on.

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

test('Add Device and Remove from Canvas reach 40 px for a finger', () => {
  // A coarse pointer's button is 30 px (Add) or 18 px (Remove); the transparent ring brings each to 40.
  assert.match(css, /\.canvas-bar > \.capsule > \.capsule-button:only-child::after\s*\{\s*inset:\s*-5px;/);
  assert.match(css, /\.canvas-remove::after\s*\{[^}]*inset:\s*-11px;/);
  assert.match(css, /@media \(pointer: coarse\)\s*\{[\s\S]*\.canvas-remove::after/);
});

/** The sRGB value of a `#rrggbb` token. */
function rgb(hex: string): [number, number, number] {
  const n = Number.parseInt(hex.slice(1), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function luminance([r, g, b]: [number, number, number]): number {
  const linear = (v: number) => { const c = v / 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}

test('the selected device’s name is at least 4.5:1 on its background in light and dark appearance', () => {
  const label = rule('.canvas-device[data-selected="true"] .canvas-label');
  const mix = label.match(/background:\s*color-mix\(in srgb, var\(--accent\) (\d+)%, black\);/);
  assert.ok(mix, 'the name’s background is the accent mixed with black');
  const share = Number(mix[1]) / 100;
  assert.match(label, /color:\s*var\(--on-accent\);/);
  // The accents of both appearances, and white (--on-accent) on them.
  const accents = [...css.matchAll(/--accent:\s*(#[0-9a-f]{6});/gi)].map((match) => match[1]);
  assert.ok(accents.includes('#007aff') && accents.includes('#0a84ff'), `accents found: ${accents}`);
  for (const accent of new Set(accents)) {
    const mixed = rgb(accent).map((v) => v * share) as [number, number, number];
    const ratio = 1.05 / (luminance(mixed) + 0.05);
    assert.ok(ratio >= 4.5, `white on ${accent} mixed with black is ${ratio.toFixed(2)}:1`);
  }
});

test('a device’s screen shows the page’s focus ring when it has the keyboard', () => {
  const ring = rule('.stage.canvas-stage:focus-visible::after');
  assert.match(ring, /outline:[^;]*solid var\(--focus-ring\);/);
  assert.match(ring, /content:\s*"";/);
  assert.match(ring, /pointer-events:\s*none;/);
  // It hugs the body as the selection does, and sits outside it.
  assert.match(ring, /inset:\s*calc\(var\(--margin\) \+ var\(--outline-y, 0px\)\) calc\(var\(--margin\) \+ var\(--outline-x, 0px\)\);/);
  assert.match(ring, /outline-offset:\s*calc\(6px \/ var\(--canvas-zoom\)\);/);
});
