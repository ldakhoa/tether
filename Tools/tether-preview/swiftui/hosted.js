// Lets Tether's preview page run from a folder of files, where nothing answers at the addresses its
// own server has. Each simulator's app runs in a frame of this page, out of sight, and answers the
// screen commands that render.py answers on a server. Runs before the page's script.
// The types of what passes through here are in Tether's preview/appScreen.ts, for both sides.
/** @import { AppAnswer, AppCommand, AppMessage, AppRequest, AppScreen, ChosenPreview, CloseCommand, PageMessage, Picture, PictureRequest } from '../../../Packages/TetherRemote/Web/src/preview/appScreen.ts' */
/** @import { EditsAnswer } from '../../../Packages/TetherRemote/Web/src/preview/followEdits.ts' */
/** @typedef {{ frame: HTMLIFrameElement, state: 'loading' | 'running' | 'failed', message: string, settings: (AppCommand & { action: 'settings' }) | null, preview: ChosenPreview, opened: Set<() => void>, waiting: Set<() => void> }} Shown */
{
  const source = JSON.parse(/** @type {HTMLElement} */ (document.getElementById('source')).textContent);
  /** @type {Map<string, Shown>} */
  const screens = new Map();

  /** @param {string} id */
  function open(id) {
    const frame = document.createElement('iframe');
    /** @type {Shown} */
    const screen = { frame, state: 'loading', message: 'Loading ' + source.name + '…', settings: null, preview: { id: '' }, opened: new Set(), waiting: new Set() };
    frame.sandbox = 'allow-scripts';
    frame.title = source.name;
    frame.inert = true;
    frame.tabIndex = -1;
    frame.setAttribute('aria-hidden', 'true');
    // In view, or the browser stops its animation frames.
    frame.style.cssText = 'position:fixed;left:0;top:0;border:0;opacity:0;pointer-events:none;z-index:-1';
    frame.src = 'app.html?screen';
    frame.addEventListener('reopen', () => loading(screen));
    screens.set(id, screen);
    document.body.append(frame);
    return screen;
  }

  /**
   * The app's page is about to load again, or has. Nothing answers what the one before was asked.
   * @param {Shown} screen
   */
  function loading(screen) {
    screen.state = 'loading';
    screen.message = 'Loading ' + source.name + '…';
    for (const quit of screen.waiting) quit();
  }

  addEventListener('message', (/** @type {MessageEvent<AppMessage>} */ { source: sender, data }) => {
    const screen = [...screens.values()].find(item => item.frame.contentWindow === sender);
    if (!screen) return;
    if (data?.type === 'tether:frame') {
      requestAnimationFrame(time => /** @type {Window} */ (sender).postMessage(
        /** @satisfies {PageMessage} */ ({ type: 'tether:frame', time: performance.timeOrigin + time }), '*'));
      return;
    }
    if (data?.type === 'tether:waiting') {
      // The app comes in parts (followEdits.ts), which are sent after this.
      loading(screen);
      const { textSize = '', language = '' } = screen.settings ?? {};
      /** @type {Window} */ (sender).postMessage(/** @satisfies {PageMessage} */ ({ type: 'tether:open', preview: screen.preview, look: { textSize, language } }), '*');
      return;
    }
    if (data?.type !== 'tether:app') return;
    screen.state = data.failed ? 'failed' : 'running';
    if (data.failed) screen.message = 'The app stopped.\n' + String(data.failed).slice(0, 200);
    else if (screen.settings) send(screen, screen.settings);
    for (const done of screen.opened) done();
    screen.opened.clear();
  });

  /**
   * Shows one of the app's previews, or another language. An app that has stopped, or that only runs as
   * its page opens, is opened again for it.
   * @param {Shown} screen
   * @param {AppCommand} command
   */
  async function change(screen, command) {
    if (screen.state === 'running') {
      try { return await ask(screen, command); } catch { /* Opened again below. */ }
    }
    if (screen.state !== 'loading') {
      loading(screen);
      screen.frame.src = screen.frame.src;
    }
    // It may have been opening with another one.
    return ask(screen, command);
  }

  /**
   * Asks the app once it has opened, and again if it opens again before it has answered.
   * @param {Shown} screen
   * @param {AppCommand} command
   */
  async function ask(screen, command) {
    for (;;) {
      if (screen.state === 'loading') {
        await new Promise((done, failed) => {
          const timer = setTimeout(failed, 60000, new Error('The app did not open.'));
          screen.opened.add(() => { clearTimeout(timer); done(null); });
        });
      }
      if (screen.state === 'failed') throw new Error(screen.message);
      const result = await send(screen, command);
      if (result || /** @type {Shown['state']} */ (screen.state) !== 'loading') return result;
    }
  }

  /**
   * @param {Shown} screen
   * @param {AppCommand} command
   * @returns {Promise<Blob | Picture | null>}
   */
  function send(screen, command) {
    return new Promise((resolve, reject) => {
      const { port1, port2 } = new MessageChannel();
      const done = () => { clearTimeout(timer); port1.close(); screen.waiting.delete(quit); };
      const timer = setTimeout(() => { done(); reject(new Error('The app did not answer.')); }, 20000);
      const quit = () => { done(); resolve(null); };
      screen.waiting.add(quit);
      port1.onmessage = (/** @type {MessageEvent<AppAnswer>} */ { data }) => {
        done();
        if ('error' in data) reject(new Error(data.error));
        else resolve(data.result);
      };
      /** @type {Window} */ (screen.frame.contentWindow).postMessage(
        /** @satisfies {PageMessage} */ ({ type: 'tether:screen', command }), '*', [port2]);
    });
  }

  /**
   * @param {string} text
   * @param {AppScreen} size
   */
  function notice(text, { width, height }) {
    const canvas = document.createElement('canvas');
    Object.assign(canvas, { width, height });
    const context = /** @type {CanvasRenderingContext2D} */ (canvas.getContext('2d'));
    context.fillStyle = '#19191b';
    context.fillRect(0, 0, width, height);
    context.fillStyle = 'white';
    context.textAlign = 'center';
    context.font = '16px system-ui';
    /** @type {string[]} */
    const lines = [];
    for (const part of text.split('\n')) {
      let line = '';
      for (const word of part.split(' ')) {
        const longer = line ? line + ' ' + word : word;
        if (line && context.measureText(longer).width > width - 48) lines.push(line), line = word;
        else line = longer;
      }
      lines.push(line);
    }
    lines.forEach((line, index) => context.fillText(line, width / 2, height / 2 + (index - (lines.length - 1) / 2) * 22, width - 48));
    return canvas;
  }

  // Tether takes the app's pictures from here (preview/screen.ts). They never leave the page, so
  // they are not encoded: the app sends an ImageBitmap once it has drawn, or null if it does not.
  window.tetherPicture = async command => {
    if (command.build !== source.build) throw new Error('This is another build.');
    const screen = place(command);
    if (screen.state === 'running') return /** @type {Promise<Picture | null>} */ (send(screen, command));
    const shown = `${screen.state} ${command.width}x${command.height}`;
    if (command.shown === shown) return new Promise(done => setTimeout(done, 100, null));
    return { bitmap: await createImageBitmap(notice(screen.message, command)), shown };
  };

  /** @param {AppScreen} command */
  function place({ screen: id, width, height }) {
    const screen = screens.get(id) ?? open(id);
    Object.assign(screen.frame.style, { width: width + 'px', height: height + 'px' });
    return screen;
  }

  /** @param {(AppScreen & AppRequest) | CloseCommand} command */
  async function answer(command) {
    // A request without a screen, such as a tab's watch, is for a server.
    if (command.build !== source.build || !command.screen) return null;
    if (command.action === 'close') {
      const closed = screens.get(command.screen);
      closed?.frame.remove();
      for (const quit of closed?.waiting ?? []) quit();
      screens.delete(command.screen);
      return new Blob([]);
    }
    const screen = place(command);
    if (command.action === 'settings') {
      screen.settings = command;
      if (screen.state === 'running') return change(screen, command);
    }
    if (command.action === 'preview') {
      screen.preview = { id: command.id, line: command.line };
      return change(screen, command);
    }
    // What these say about the app has to be about the last edit, which may be opening it again.
    if (command.action === 'previews' || command.action === 'code') return ask(screen, command);
    if (screen.state === 'running') return send(screen, command);
    if (command.action === 'screenshot') return new Promise(done => notice(screen.message, command).toBlob(done));
    if (command.action === 'elements') throw new Error(screen.message);
    return new Blob([]);
  }

  const request = window.fetch.bind(window);

  /**
   * The export keeps the 3D iPhone Duo's file as text, because a host may not give visitors others.
   * @param {string} address
   * @param {RequestInit} [options]
   */
  async function binary(address, options) {
    const response = await request(address + '.b64.txt', options);
    if (!response.ok) return response;
    return new Response(Uint8Array.from(atob((await response.text()).trim()), character => character.charCodeAt(0)));
  }

  const pause = (/** @type {number} */ time) => new Promise(done => setTimeout(done, time));

  /**
   * The parts of an app that takes edits, as share.py wrote them. The folder has the app as it was
   * published. A Claude Artifact's database has the edits since, and nobody but the owner may write
   * there. On another host, the folder itself changes.
   */
  function sharedApp() {
    /** @typedef {Omit<EditsAnswer, 'parts'> & { share: string, parts: (EditsAnswer['parts'][0] & { pieces: number })[] }} Edits */
    /** @type {Edits | null} */
    let newest = null;
    let heard = () => {};
    let change = new Promise(done => { heard = () => done(null); });

    const take = (/** @type {Edits} */ edits) => {
      if (edits.share !== source.share || edits.version <= (newest?.version ?? 0)) return;
      newest = edits;
      heard();
      change = new Promise(done => { heard = () => done(null); });
    };

    const database = Promise.resolve(window.claude?.use('db')).catch(() => null);
    /** The folder can be newer than the database, if it was published again instead. */
    const readFolder = async () => {
      const response = await request('edits.json', { cache: 'no-store' });
      if (response.ok) take(await response.json());
    };
    /** The page does not wait for a database that is slow to answer, or not there. */
    const readDatabase = database.then(db => db && new Promise(done => {
      db.collection('edits').onSnapshot(found => {
        for (const item of found.docs) take(/** @type {Edits} */ (item.data()));
        done(null);
      }, done);
    }));
    const read = Promise.all([readFolder().catch(() => {}), Promise.race([pause(5000), readDatabase])]);

    return {
      /** What the app is made of, once that is not `version` any more. */
      async edits(/** @type {number} */ version) {
        await read;
        while (!newest || newest.version === version) {
          if (!newest || !window.claude) await readFolder();
          if (newest?.version === version) await Promise.race([change, pause(2000)]);
          else if (!newest) await pause(2000);
        }
        return newest;
      },
      /** A part in base64, which is how app.html takes it. */
      async part(/** @type {string} */ path) {
        const part = newest?.parts.find(item => item.path === path);
        if (!part) throw new Error('A newer edit has replaced this one.');
        const db = await database;
        const pieces = !db ? [] : await Promise.all(Array.from({ length: part.pieces }, (_, index) =>
          db.doc(`parts/${source.share}-${path.slice('/parts/'.length)}-${index}`).get()));
        let text;
        if (pieces.length && pieces.every(piece => piece.exists)) {
          text = pieces.map(piece => /** @type {{ data: string }} */ (piece.data()).data).join('');
        } else {
          const response = await request(path.slice(1) + '.txt');
          if (!response.ok) throw new Error('HTTP ' + response.status);
          text = await response.text();
        }
        const packed = new Blob([Uint8Array.from(atob(text), character => character.charCodeAt(0))]);
        const code = new Uint8Array(await new Response(packed.stream().pipeThrough(new DecompressionStream('gzip'))).arrayBuffer());
        let binary = '';
        for (let at = 0; at < code.length; at += 8192) binary += String.fromCharCode(...code.subarray(at, at + 8192));
        return btoa(binary);
      },
    };
  }

  const shared = source.follows ? sharedApp() : null;

  window.fetch = async (input, options) => {
    if (input === '/preview.json') return Response.json(source);
    const address = String(/** @type {Request} */ (input)?.url ?? input);
    const after = address.match(/^\/edits\?after=(\d+)/);
    if (shared && after) return Response.json(await shared.edits(Number(after[1])));
    if (shared && address.startsWith('/parts/')) return new Response(await shared.part(address));
    if (address.endsWith('.bin')) return binary(address, options);
    if (input !== '/screen') return request(input, options);
    try {
      const result = await answer(JSON.parse(/** @type {{ body: string }} */ (options).body));
      return result ? new Response(result, { headers: { 'Content-Type': result.type || 'text/plain' } })
        : new Response(null, { status: 400 });
    } catch {
      return new Response(null, { status: 503 });
    }
  };

  const setAttribute = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (/** @type {string} */ name, /** @type {string} */ value) {
    setAttribute.call(this, name, this.tagName === 'A' && name === 'href' && value === '/licenses.txt' ? 'licenses.txt' : value);
  };
}
