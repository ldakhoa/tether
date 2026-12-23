import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ScreenCanvases, screenCanvas } from '../../Web/src/lib/screenCanvases.ts';

/** A canvas with what `ScreenCanvases` uses: attributes, a style, siblings and a 2D context. */
class FakeCanvas {
  hidden = false;
  style = { cssText: '' };
  attributes: Array<{ name: string; value: string }> = [];
  contexts: Array<Record<string, unknown> | undefined> = [];
  removed = false;
  /** The canvas put on the page right after this one. */
  placed?: FakeCanvas;
  document: FakeDocument;
  supportsP3: boolean;
  constructor(document: FakeDocument, supportsP3: boolean) {
    this.document = document;
    this.supportsP3 = supportsP3;
  }
  get ownerDocument() { return this.document; }
  setAttribute(name: string, value: string) {
    this.attributes = this.attributes.filter((attribute) => attribute.name !== name).concat({ name, value });
  }
  getContext(_kind: string, options?: Record<string, unknown>) {
    this.contexts.push(options);
    const colorSpace = this.supportsP3 ? options?.colorSpace ?? 'srgb' : 'srgb';
    return this.document.saysAttributes ? { getContextAttributes: () => ({ colorSpace }) } : {};
  }
  remove() { this.removed = true; }
}

class FakeDocument {
  made: FakeCanvas[] = [];
  supportsP3: boolean;
  /** Whether a context says what it was made with: not every browser has `getContextAttributes`. */
  saysAttributes = true;
  constructor(supportsP3: boolean) { this.supportsP3 = supportsP3; }
  createElement() {
    const canvas = new FakeCanvas(this, this.supportsP3);
    this.made.push(canvas);
    return canvas;
  }
}

function page(supportsP3: boolean) {
  const document = new FakeDocument(supportsP3);
  const base = new FakeCanvas(document, supportsP3);
  base.attributes = [{ name: 'id', value: 'screen' }, { name: 'class', value: 'screen' }];
  Object.assign(base, { after(canvas: FakeCanvas) { base.placed = canvas; } });
  base.style.cssText = 'left: 10px; top: 20px; border-radius: 4px;';
  return { document, base, canvases: new ScreenCanvases(base as unknown as HTMLCanvasElement) };
}

function withScreen(gamut: 'p3' | 'srgb', run: () => void) {
  const saved = Object.getOwnPropertyDescriptor(globalThis, 'matchMedia');
  Object.defineProperty(globalThis, 'matchMedia', {
    configurable: true,
    value: (query: string) => ({ matches: query === '(color-gamut: p3)' && gamut === 'p3' }),
  });
  try {
    run();
  } finally {
    if (saved) Object.defineProperty(globalThis, 'matchMedia', saved);
    else Reflect.deleteProperty(globalThis, 'matchMedia');
  }
}

test('sRGB pictures stay on the page canvas, which is never made Display P3', () => withScreen('p3', () => {
  const { document, base, canvases } = page(true);
  assert.equal(canvases.show(false).canvas, base as never);
  assert.equal(document.made.length, 0);
  // The page's canvas keeps the context it has always had: sRGB.
  assert.deepEqual(base.contexts, [{ alpha: false, desynchronized: true }]);
  assert.equal(screenCanvas(base as never), base as never);
}));

test('Display P3 pictures move to a Display P3 canvas in the same place, and back', () => withScreen('p3', () => {
  const { document, base, canvases } = page(true);
  base.hidden = false;
  const wide = canvases.show(true);
  const made = document.made[0];
  assert.equal(wide.canvas, made as never);
  assert.equal(base.placed, made);
  assert.deepEqual(made.contexts, [{ alpha: false, desynchronized: true, colorSpace: 'display-p3' }]);
  // It takes the page canvas's class but not its id, its place, and its visibility.
  assert.deepEqual(made.attributes, [{ name: 'class', value: 'screen' }]);
  assert.equal(made.style.cssText, base.style.cssText);
  assert.equal(made.hidden, false);
  assert.equal(base.hidden, true);
  assert.equal(canvases.isWide, true);
  assert.equal(screenCanvas(base as never), made as never);
  // The same canvas again for the next picture; none is made twice.
  assert.equal(canvases.show(true).canvas, made as never);
  assert.equal(document.made.length, 1);

  made.style.cssText = 'left: 30px;';
  made.hidden = true;
  assert.equal(canvases.show(false).canvas, base as never);
  assert.equal(base.style.cssText, 'left: 30px;');
  assert.equal(base.hidden, true);
  assert.equal(screenCanvas(base as never), base as never);

  canvases.show(true);
  canvases.remove();
  assert.equal(made.removed, true);
  assert.equal(canvases.shown.canvas, base as never);
  assert.equal(screenCanvas(base as never), base as never);
}));

test('an sRGB screen, or a browser without Display P3 canvases, keeps the page canvas', () => {
  withScreen('srgb', () => {
    const { document, base, canvases } = page(true);
    assert.equal(canvases.show(true).canvas, base as never);
    assert.equal(document.made.length, 0);
  });
  withScreen('p3', () => {
    const { document, base, canvases } = page(false);
    assert.equal(canvases.show(true).canvas, base as never);
    assert.equal(canvases.show(true).canvas, base as never);
    // Tried once, and the canvas that could not be Display P3 was never put on the page.
    assert.equal(document.made.length, 1);
    assert.equal(base.placed, undefined);
    assert.equal(canvases.isWide, false);
  });
});

test('a browser that does not say what its contexts are keeps the page canvas', () => withScreen('p3', () => {
  const { document, base, canvases } = page(true);
  document.saysAttributes = false;
  for (let picture = 0; picture < 3; picture += 1) assert.equal(canvases.show(true).canvas, base as never);
  assert.equal(document.made.length, 1);
  assert.equal(base.placed, undefined);
  assert.equal(canvases.isWide, false);
}));
