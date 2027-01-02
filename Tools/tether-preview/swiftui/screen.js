// The app's side of a simulator screen when Tether's page runs without a server (hosted.js).
// Tether draws the device, so the app is never seen itself: it paints out of sight, and answers with
// pictures and visible elements to the same commands that render.py takes. The types of what passes
// through here are in Tether's preview/appScreen.ts, for both sides.
/** @import { AppAnswer, AppCommand, AppMessage, PageMessage, Picture, PictureRequest, Preferences } from '../../../Packages/TetherRemote/Web/src/preview/appScreen.ts' */
/** @import { Size } from '../../../Packages/TetherRemote/Web/src/types.ts' */
/** @typedef {Record<string, unknown> & { key: string, metaKey?: boolean, ctrlKey?: boolean, altKey?: boolean, shiftKey?: boolean }} KeyEvent */

/** @type {Record<string, (settings: Preferences) => boolean>} */
const MEDIA = {
  '(prefers-color-scheme: dark)': command => command.appearance === 'dark',
  '(prefers-reduced-motion: reduce)': command => command.reduceMotion,
  '(prefers-contrast: more)': command => command.contrast,
};
/** @type {Record<string, string>} */
const MODIFIERS = { shift: 'shiftKey', ctrl: 'ctrlKey', control: 'ctrlKey', cmd: 'metaKey', command: 'metaKey', alt: 'altKey', option: 'altKey' };
/** @type {Record<string, string>} */
const KEYS = { return: 'Enter', enter: 'Enter', esc: 'Escape', escape: 'Escape', tab: 'Tab', space: ' ', delete: 'Backspace', backspace: 'Backspace', up: 'ArrowUp', down: 'ArrowDown', left: 'ArrowLeft', right: 'ArrowRight', arrowup: 'ArrowUp', arrowdown: 'ArrowDown', arrowleft: 'ArrowLeft', arrowright: 'ArrowRight', home: 'Home', end: 'End', pageup: 'PageUp', pagedown: 'PageDown' };

/** @param {string} search */
export function isScreen(search) {
  return new URLSearchParams(search).has('screen');
}

/**
 * "cmd+shift+a" as the fields of a keyboard event.
 * @param {string} text
 */
export function chord(text) {
  const parts = text.toLowerCase().split('+');
  const name = /** @type {string} */ (parts.pop());
  const key = KEYS[name] ?? (/^[a-z0-9]$/.test(name) ? name : null);
  if (!key || !parts.every(part => part in MODIFIERS)) throw new Error('Unsupported key sequence.');
  /** @type {KeyEvent} */
  const event = { key, bubbles: true, cancelable: true };
  for (const part of parts) event[MODIFIERS[part]] = true;
  event.code = key === ' ' ? 'Space' : /^[a-z]$/.test(key) ? 'Key' + key.toUpperCase() : /^\d$/.test(key) ? 'Digit' + key : key;
  if (event.shiftKey && /^[a-z]$/.test(key)) event.key = key.toUpperCase();
  return event;
}

/**
 * What an edit leaves in a text field: its text and the caret.
 * @param {string} value
 * @param {number} start
 * @param {number} end
 * @param {string | null} inserted Null deletes backward.
 */
export function edit(value, start, end, inserted) {
  if (inserted === null && start === end) start = Math.max(0, start - ([...value.slice(0, start)].pop()?.length ?? 0));
  const text = inserted ?? '';
  return { value: value.slice(0, start) + text + value.slice(end), caret: start + text.length };
}

/**
 * Safari gives a frame that nobody has clicked in fewer than 30 animation frames a second, and nobody
 * ever clicks in this one. The page around it has all of them, and passes one on for each request.
 * @param {Window} window
 */
export function framesFromPage(window) {
  const { parent, performance } = window;
  /** @type {Map<number, FrameRequestCallback>} */
  let waiting = new Map();
  let last = 0;
  window.requestAnimationFrame = callback => {
    if (waiting.size === 0) parent.postMessage(/** @satisfies {AppMessage} */ ({ type: 'tether:frame' }), '*');
    waiting.set(++last, callback);
    return last;
  };
  /** @type {typeof waiting} */
  let running = new Map();
  window.cancelAnimationFrame = id => { waiting.delete(id); running.delete(id); };
  window.addEventListener('message', (/** @type {MessageEvent<PageMessage>} */ { source, data }) => {
    if (source !== parent || data?.type !== 'tether:frame') return;
    [running, waiting] = [waiting, new Map()];
    for (const [id, callback] of running) {
      running.delete(id);
      try { callback(data.time - performance.timeOrigin); } catch (error) { window.reportError(error); }
    }
  });
}

// Runs before the app starts, which reads all of these once.
export function startScreen() {
  framesFromPage(window);
  document.body.dataset.bare = '';
  const app = /** @type {HTMLElement} */ (document.getElementById('app'));
  // Every frame ends up in the first canvas, where it can be read back.
  window.__swiftuiwebGLConfig = { mode: 'blit' };
  // The browser's focus stays in Tether, which sends the keys here. The app keeps its own.
  /** @type {HTMLElement | null} */
  let focused = null;
  document.hasFocus = () => true;
  Object.defineProperty(document, 'activeElement', { get: () => focused?.isConnected ? focused : document.body });
  HTMLElement.prototype.blur = function () {
    if (focused !== this) return;
    focused = null;
    this.dispatchEvent(new FocusEvent('blur'));
    this.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
  };
  HTMLElement.prototype.focus = function () {
    if (focused === this || !this.matches('input, textarea, select, button, a[href], [tabindex]')) return;
    focused?.blur();
    focused = this;
    this.dispatchEvent(new FocusEvent('focus'));
    this.dispatchEvent(new FocusEvent('focusin', { bubbles: true }));
  };
  // Made-up pointers cannot be captured.
  Element.prototype.setPointerCapture = Element.prototype.releasePointerCapture = () => {};

  const native = window.matchMedia.bind(window);
  const queries = Object.fromEntries(Object.keys(MEDIA).map(media => [media, Object.assign(new EventTarget(),
    { media, matches: native(media).matches })]));
  window.matchMedia = media => /** @type {MediaQueryList} */ (queries[media]) ?? native(media);

  /** @type {any} The element under the finger. */
  let target = null;
  /** @returns {any} The text field that has the focus, if one has. */
  const field = () => document.activeElement?.matches('input, textarea') ? document.activeElement : null;

  /** @param {{ phase: string, x: number, y: number }} touch */
  function pointer({ phase, x, y }) {
    const clientX = Math.min(innerWidth - 1, x * innerWidth), clientY = Math.min(innerHeight - 1, y * innerHeight);
    if (phase === 'began') {
      target = document.elementFromPoint(clientX, clientY) ?? app;
      if (field() && target !== field()) field().blur();
    }
    if (!target) return;
    const options = { clientX, clientY, bubbles: true, cancelable: true, view: window };
    const send = (/** @type {string} */ type, /** @type {PointerEventInit} */ more = {}) => target.dispatchEvent(
      new PointerEvent(type, { ...options, pointerId: 1, isPrimary: true, pointerType: 'touch', ...more }));
    if (phase === 'moved') return send('pointermove', { buttons: 1 });
    if (phase === 'began') return send('pointerdown', { buttons: 1 });
    send(phase === 'ended' ? 'pointerup' : 'pointercancel');
    if (phase === 'ended' && target.matches('input, textarea')) target.focus();
    if (phase === 'ended' && !target.matches('canvas') && document.elementFromPoint(clientX, clientY) === target) {
      target.dispatchEvent(new MouseEvent('click', options));
    }
    target = null;
  }

  /**
   * @param {HTMLInputElement} input
   * @param {string | null} inserted
   */
  function change(input, inserted) {
    const next = edit(input.value, input.selectionStart ?? input.value.length, input.selectionEnd ?? input.value.length, inserted);
    input.value = next.value;
    // An email field keeps its caret from scripts, which fail if they set it. What is typed goes last.
    if (input.selectionStart !== null) input.setSelectionRange?.(next.caret, next.caret);
    input.dispatchEvent(new InputEvent('input', { bubbles: true, data: inserted }));
  }

  /** @param {KeyEvent} event */
  function press(event) {
    const receiver = field() ?? document.body;
    const handled = !receiver.dispatchEvent(new KeyboardEvent('keydown', event));
    const plain = !event.metaKey && !event.ctrlKey && !event.altKey;
    if (!handled && field() && plain) {
      const input = field();
      const caret = input.selectionStart === null ? undefined
        : { ArrowLeft: input.selectionStart - 1, ArrowRight: input.selectionEnd + 1, Home: 0, End: input.value.length }[event.key];
      if (event.key === 'Backspace') change(input, null);
      else if (event.key.length === 1) change(input, event.key);
      else if (event.key === 'Enter' && input.matches('textarea')) change(input, '\n');
      else if (caret !== undefined) input.setSelectionRange(Math.max(0, caret), Math.max(0, caret));
    }
    receiver.dispatchEvent(new KeyboardEvent('keyup', event));
  }

  /** @param {string} text */
  function type(text) {
    if (field()) return change(field(), text);
    for (const key of text) {
      const event = { key, bubbles: true, cancelable: true };
      document.body.dispatchEvent(new KeyboardEvent('keydown', event));
      document.body.dispatchEvent(new KeyboardEvent('keyup', event));
    }
  }

  // A frame that is out of view can be given no animation frames at all.
  /** @type {() => Promise<void>} */
  const painted = () => new Promise(done => {
    const timer = setTimeout(done, 100);
    requestAnimationFrame(() => { clearTimeout(timer); setTimeout(done); });
  });

  /** @param {Size} size */
  function fits({ width, height }) {
    const canvas = app.querySelector('canvas');
    return innerWidth === width && innerHeight === height
      && (!canvas || Math.round(canvas.getBoundingClientRect().width) === width);
  }

  /** @param {Size} size */
  async function settle(size) {
    for (let i = 0; i < 10 && !fits(size); i++) await painted();
    await painted();
  }

  /**
   * A picture this much smaller than the canvas is made in steps of a half. Browsers skip pixels
   * in a larger step, which leaves small text blocky when a device is shown small.
   * @param {HTMLCanvasElement | OffscreenCanvas} canvas
   * @param {number} width
   */
  function halved(canvas, width) {
    while (canvas.width >= width * 2) {
      const half = new OffscreenCanvas(Math.ceil(canvas.width / 2), Math.ceil(canvas.height / 2));
      /** @type {OffscreenCanvasRenderingContext2D} */ (half.getContext('2d')).drawImage(canvas, 0, 0, half.width, half.height);
      canvas = half;
    }
    return canvas;
  }

  /**
   * The app on its background. A screenshot has one pixel for each point, as agents expect.
   * @param {Size} size
   */
  function draw({ width, height }, density = 1) {
    const canvas = app.querySelector('canvas');
    const copy = new OffscreenCanvas(Math.round(width * density), Math.round(height * density));
    const context = /** @type {OffscreenCanvasRenderingContext2D} */ (copy.getContext('2d', { alpha: false }));
    context.fillStyle = getComputedStyle(app).backgroundColor;
    context.fillRect(0, 0, copy.width, copy.height);
    if (canvas) context.drawImage(halved(canvas, copy.width), 0, 0, copy.width, copy.height);
    return copy;
  }

  // SwiftUIWeb's painter counts the frames it has drawn. Whoever waits hears of the next one at once:
  // an animation frame of our own could come before the app's, or a refresh later.
  /** @type {Set<() => void>} */
  const waiting = new Set();
  /** @type {{ frames: number } | null} */
  let painter = null;
  /** @returns {Promise<void>} */
  function drawn() {
    const info = window.__swiftuiwebGL;
    if (!info) return painted();
    if (painter !== info) {
      let { frames } = painter = info;
      Object.defineProperty(info, 'frames', {
        configurable: true, enumerable: true, get: () => frames,
        set(count) { frames = count; for (const heard of [...waiting]) heard(); },
      });
    }
    return new Promise(resolve => {
      const heard = () => { clearTimeout(timer); waiting.delete(heard); resolve(); };
      const timer = setTimeout(heard, 100);
      waiting.add(heard);
    });
  }

  /**
   * The app as an ImageBitmap once it shows something else than the picture that `shown` names, or
   * null if it does not draw. Tether then asks again, with the size that the display has by then.
   * @param {Size & PictureRequest} command
   * @returns {Promise<Picture | null>}
   */
  async function picture(command) {
    const name = () => `${window.__swiftuiwebGL?.frames ?? performance.now()} ${command.width}x${command.height}@${command.density}`;
    if (command.shown === undefined) await settle(command);
    // Without WebGL 2 nothing counts the frames, so every picture could be new: one a refresh is enough.
    else if (!window.__swiftuiwebGL || !fits(command) || name() === command.shown) {
      await drawn();
      if (!fits(command) || name() === command.shown) return null;
    }
    // As many pixels as Tether shows, or the app's text would be soft on a Retina display.
    return { shown: name(), bitmap: draw(command, command.density).transferToImageBitmap() };
  }

  /**
   * @param {AppCommand} command
   * @returns {Promise<Blob | Picture | null>}
   */
  async function run(command) {
    switch (command.action) {
      case 'picture': return picture(command);
      case 'screenshot':
        await settle(command);
        return draw(command).convertToBlob();
      case 'preview':
        if (!window.tetherShow) throw new Error('This build has no previews.');
        await window.tetherShow(command);
        break;
      case 'previews':
        if (!window.tetherPreviews) throw new Error('This build has no previews.');
        return new Blob([await window.tetherPreviews()], { type: 'application/json' });
      case 'code':
        if (!window.tetherCode) throw new Error('This build does not know its source.');
        return new Blob([await window.tetherCode(command.x * innerWidth, command.y * innerHeight)], { type: 'application/json' });
      case 'elements': {
        const found = window.readElements(document.body);
        return new Blob([JSON.stringify(window.tetherElements?.(found) ?? found)], { type: 'application/json' });
      }
      case 'pointer': pointer(command); break;
      case 'tap':
        pointer({ ...command, phase: 'began' });
        await painted();
        pointer({ ...command, phase: 'ended' });
        break;
      case 'type': type(command.text); break;
      case 'key': press(chord(command.key)); break;
      case 'keys': for (const key of command.sequence) press(chord(key)); break;
      case 'settings':
        document.documentElement.style.colorScheme = command.appearance;
        for (const [media, query] of Object.entries(queries)) {
          const matches = MEDIA[media](command);
          if (query.matches === matches) continue;
          query.matches = matches;
          query.dispatchEvent(Object.assign(new Event('change'), { media, matches }));
        }
        await window.tetherLook?.(command);
        break;
      default:
        // The type check stops here when an action has no case above.
        /** @satisfies {never} */ (command);
        throw new Error('Unknown screen command.');
    }
    return new Blob([]);
  }

  window.addEventListener('message', async (/** @type {MessageEvent<PageMessage>} */ event) => {
    const [port] = event.ports;
    if (event.source !== parent || !port || event.data?.type !== 'tether:screen') return;
    try {
      const result = await run(event.data.command);
      port.postMessage(/** @satisfies {AppAnswer} */ ({ result }), result && 'bitmap' in result ? [result.bitmap] : []);
    } catch (/** @type {any} */ error) {
      port.postMessage(/** @satisfies {AppAnswer} */ ({ error: String(error?.message ?? error) }));
    }
  });
}

/**
 * Tether shows its own loading picture until the app says that it has started, or why it has not.
 * @param {{ failed?: string }} message
 */
export function report(message) {
  if (parent !== window) parent.postMessage(/** @satisfies {AppMessage} */ ({ type: 'tether:app', ...message }), '*');
}
