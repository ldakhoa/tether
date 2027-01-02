// Starts one compiled app inside a page that has everything it needs. The page runs in a sandboxed
// frame with an opaque origin: reading localStorage throws there and every request is refused.
import { init } from 'swiftui-app';
import { hotReload } from './hot/hot.js';
import { isScreen, report, startScreen } from './screen.js';
import { safeArea, startViewer } from './viewer.js';

const status = document.getElementById('status');
const text = id => document.getElementById(id).textContent;

function memoryStorage() {
  const items = new Map();
  return {
    get length() { return items.size; },
    key: index => [...items.keys()][index] ?? null,
    getItem: key => items.get(String(key)) ?? null,
    setItem: (key, value) => { items.set(String(key), String(value)); },
    removeItem: key => { items.delete(String(key)); },
    clear: () => items.clear(),
  };
}

for (const name of ['localStorage', 'sessionStorage']) {
  try {
    window[name].length;
  } catch {
    // UserDefaults and app files last until the app is reloaded.
    Object.defineProperty(window, name, { value: memoryStorage(), configurable: true });
  }
}

const { manifest, files } = JSON.parse(text('assets'));
window.__swiftuiwebAssets = manifest;
const request = window.fetch.bind(window);
window.fetch = (input, options) => {
  const body = typeof input === 'string' ? files[input] : undefined;
  return body === undefined ? request(input, options) : Promise.resolve(new Response(body));
};

// A file in the app's `Bundle`, which Foundation asks for at once. Each byte is one character.
class FileRequest extends XMLHttpRequest {
  #file;
  open(method, address, ...rest) {
    this.#file = window.__swiftuiwebAssets.contents?.[address.replace(/^assets\//, '')];
    if (this.#file === undefined) super.open(method, address, ...rest);
  }
  overrideMimeType(type) { if (this.#file === undefined) super.overrideMimeType(type); }
  send(body) { if (this.#file === undefined) super.send(body); }
  get status() { return this.#file === undefined ? super.status : 200; }
  get responseText() { return this.#file === undefined ? super.responseText : atob(this.#file); }
}
window.XMLHttpRequest = FileRequest;

// Set by build.py: whether the app and its edits are loaded into this page (hot/engine.py).
const hot = HOT && hotReload(fail);
let stopped = false;

// Swift writes why it stops, with the file and line, and then stops with an error that says nothing.
let reason = '';
const write = console.error;
console.error = (...values) => {
  if (!stopped) reason = /^.*\b(?:Fatal|Precondition|Assertion) (?:error|failed|failure)\b.*/m.exec(values[0])?.[0] ?? reason;
  write.apply(console, values);
};

function fail(error) {
  stopped = true;
  console.error(error);
  if (hot) hot.stop(error);
  const message = error instanceof WebAssembly.RuntimeError && reason || (error?.message ?? String(error));
  status.textContent = 'The app stopped.\n' + message;
  document.getElementById('stage').append(status);
  report({ failed: message });
}

document.addEventListener('swiftuiwebready', () => {
  // An app that stops as it starts can still draw its empty first picture.
  if (stopped) return;
  status.remove();
  report({});
}, { once: true });
window.addEventListener('error', event => {
  if (event.error instanceof WebAssembly.RuntimeError) fail(event.error);
});

// The app reads its container's size as it starts, and asks for this with every size (swiftui-web.patch).
window.__swiftuiwebSafeArea = safeArea;
if (isScreen(location.search)) startScreen();
else startViewer();
try {
  const packed = Uint8Array.from(atob(text('wasm')), c => c.charCodeAt(0));
  const stream = new Blob([packed]).stream().pipeThrough(new DecompressionStream('gzip'));
  const module = await WebAssembly.compile(await new Response(stream).arrayBuffer());
  await init({ module });
  if (hot) hot.start();
} catch (error) {
  fail(error);
}
