// A small stand-in for the DOM, with what React DOM and the page's components use of it, so that a
// test can draw a component without a browser. Importing it puts `document` and `window` in place;
// import it before React DOM.

import assert from 'node:assert/strict';

/** The frames asked for with `requestAnimationFrame`, which run when a test calls them. */
export const frames: ((now: number) => void)[] = [];

export class Node {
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
  /** `[name]`, `[name="value"]` and `.class`, alone: the selectors the components use. */
  matches(selector: string) {
    const attribute = /^\[([\w-]+)(?:="(.*)")?\]$/.exec(selector);
    if (attribute) {
      const value = this.getAttribute(attribute[1]);
      return value !== null && (attribute[2] === undefined || value === attribute[2]);
    }
    assert.match(selector, /^\.[\w-]+$/, 'a selector the stand-in knows');
    return (this.getAttribute('class') ?? '').split(' ').includes(selector.slice(1));
  }
  querySelector(selector: string) { return this.all((node) => node.matches(selector))[0] ?? null; }
  closest(selector: string): Node | null {
    return this.nodeType === 1 && this.matches(selector) ? this : this.parentNode?.closest(selector) ?? null;
  }
  get dataset() {
    return Object.fromEntries([...this.attributes].filter(([name]) => name.startsWith('data-'))
      .map(([name, value]) => [name.slice(5).replace(/-(\w)/g, (_, letter: string) => letter.toUpperCase()), value]));
  }
  /** The props React last gave the element, to call its handlers with. */
  get props(): any {
    return (this as any)[Object.keys(this).find((key) => key.startsWith('__reactProps')) as string];
  }
}

export const document: any = new Node(9, '#document');
document.createElement = (name: string) => new Node(1, name, document);
document.createElementNS = (_: string, name: string) => new Node(1, name, document);
document.createTextNode = (text: string) => {
  const node = new Node(3, '#text', document);
  node.text = text;
  return node;
};
document.documentElement = document.createElement('html');

Object.assign(globalThis, {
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
