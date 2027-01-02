// Loads the app, and then each edit to it, into this page, which starts with the runtime alone.
// engine.py makes the modules and gives each a place in memory and in the function table, after what
// the page already has.

// The same numbers as in engine.py.
const ROOM_PAGES = 2048, ROOM_TABLE = 200_000;

const shift = (moves, line) => moves.findLast(([first]) => first <= line)?.[1] ?? 0;

/** Where a line that was compiled is in the source now, and its mark, which it keeps through edits. `files`
    has the path of each file, how far its lines have moved and how far their marks are from them
    (engine.py), by the name that the compiler gave the file. */
export function placeNow(files, { file, line }) {
  const [path, moves, marks] = files[file] ?? [file.slice(file.indexOf('/') + 1), [], []];
  const now = line + shift(moves, line);
  return { file: path, line: now, mark: now + shift(marks, now) };
}

/** The innermost of `views` that is at least as large as `frame`. A button's text is a smaller view in the button. */
export function viewAround({ x, y, width, height }, views) {
  return views.find(({ frame }) => frame.x < x + 1 && frame.y < y + 1
    && frame.x + frame.width > x + width - 1 && frame.y + frame.height > y + height - 1);
}

/** `fail` shows that the app stopped. Call `start` once the runtime runs, `stop` if anything fails. */
export function hotReload(fail) {
  let running, stop;
  const started = new Promise(resolve => { running = resolve; });
  const stopped = new Promise((_, reject) => { stop = reject; });
  stopped.catch(() => {});
  const shown = new Promise(resolve => document.addEventListener('swiftuiwebready', resolve, { once: true }));
  const instantiate = WebAssembly.instantiate;
  let runtime, library = {}, app;
  // The preview that is shown in the app's place. Empty is the app itself.
  let preview = { id: '', line: 0 };
  let look = { textSize: '', language: '' };
  let files = {};
  const { language: ownLanguage, languages: ownLanguages } = navigator;
  WebAssembly.instantiate = async (source, imports) => {
    const result = await instantiate(source, imports);
    WebAssembly.instantiate = instantiate;
    runtime = (result.instance ?? result).exports;
    // Before the runtime allocates anything, so that these addresses are never its own.
    runtime.memory.grow(ROOM_PAGES);
    runtime.__indirect_function_table.grow(ROOM_TABLE);
    return result;
  };

  /** A package can declare a function of the runtime with other parameters than it has, as
      swift-collections does. JavaScript's functions fit any. The browser says which one it is about. */
  async function adapt(module, imports) {
    for (const adapted = new Set(); ;) {
      try {
        return await instantiate(module, imports);
      } catch (error) {
        const words = new Set(String(error?.message).split(/[^\w$]+/));
        const name = Object.keys(imports.env).find(name => words.has(name) && !adapted.has(name) && typeof imports.env[name] === 'function');
        if (!(error instanceof WebAssembly.LinkError) || !name) throw error;
        const found = imports.env[name];
        imports.env[name] = (...values) => found(...values);
        adapted.add(name);
      }
    }
  }

  /** `around` has what a patch uses of the app it is for. */
  async function link(bytes, around = {}) {
    const table = runtime.__indirect_function_table;
    const module = await WebAssembly.compile(bytes);
    const imports = {
      env: { memory: runtime.memory, __indirect_function_table: table, __stack_pointer: runtime.__stack_pointer },
      'GOT.mem': {}, 'GOT.func': {},
    };
    for (const { module: from, name } of WebAssembly.Module.imports(module)) {
      if (name in imports[from]) continue;
      const found = around[name] ?? library[name] ?? runtime[name];
      if (!found) throw new Error('Missing from the running app: ' + name);
      if (from === 'env') {
        // In place of a private method that it never calls, the runtime has one that takes nothing and
        // stops the app. A subclass in the app still names the method, as what it is in the source.
        // JavaScript's functions fit any type.
        imports.env[name] = name.startsWith('$s') && found.length === 0 ? () => found() : found;
        continue;
      }
      let address = found.value;
      if (from === 'GOT.func') {
        address = table.grow(1);
        table.set(address, found);
      }
      imports[from][name] = new WebAssembly.Global({ value: 'i32', mutable: true }, address);
    }
    const { exports } = await adapt(module, imports);
    exports.__wasm_apply_data_relocs?.();
    exports.__wasm_call_ctors();
    return exports;
  }

  /** Calls one of the runtime's functions with a text, and `more` after it. */
  function tell(name, text, ...more) {
    const bytes = new TextEncoder().encode(text + '\0');
    const at = runtime.malloc(bytes.length);
    new Uint8Array(runtime.memory.buffer, at, bytes.length).set(bytes);
    runtime[name](at, ...more);
    runtime.free(at);
  }

  /** `#Preview`s are found in the module that has them (HotPreviews.swift). */
  function findPreviews({ __start_swift5_protocol_conformances: start, __stop_swift5_protocol_conformances: stop }, isApp) {
    runtime.tether_previews_find(start?.value ?? 0, stop?.value ?? 0, isApp);
  }

  const frame = () => new Promise(done => requestAnimationFrame(done));

  const bytes = code => Uint8Array.from(atob(code), character => character.charCodeAt(0));

  const json = code => JSON.parse(new TextDecoder().decode(bytes(code)));

  function keepAssets(code) {
    window.__swiftuiwebAssets = json(code);
  }

  /** Takes a text that one of the runtime's functions has made. */
  function read(at) {
    const memory = new Uint8Array(runtime.memory.buffer);
    const text = new TextDecoder().decode(memory.slice(at, memory.indexOf(0, at)));
    runtime.free(at);
    return text;
  }

  /** The views at a point, from the innermost to the outermost, each with its place in the source as it is now. */
  function viewsAt(x, y) {
    return JSON.parse(read(runtime.tether_hot_views(x, y))).map(({ name, file, line, ...frame }) =>
      ({ name, ...placeNow(files, { file, line }), frame }));
  }

  /** Gives each element of accessibility.js the place of the view that it belongs to. */
  function addCode({ elements, ...rest }) {
    return { ...rest, elements: elements.map(element => {
      const { x, y, width, height } = element.frame;
      try {
        const view = viewAround(element.frame, viewsAt(x + width / 2, y + height / 2));
        return view ? { ...element, code: `${view.file}:${view.line}` } : element;
      } catch {
        // The app has stopped.
        return element;
      }
    }) };
  }

  /** Rows that a lazy container makes as it lays out look for their state too. */
  async function settle() {
    runtime.tether_hot_apply();
    await frame();
    await frame();
    runtime.tether_hot_end();
  }

  async function load({ kind, code, forget }) {
    if (kind === 'assets') {
      keepAssets(code);
      runtime.tether_hot_assets();
      return;
    }
    if (kind === 'lines') {
      files = json(code);
      return;
    }
    const made = await link(bytes(code), kind === 'edit' ? app : {});
    // `forget` names what starts over. The rest of the state is noted, for what comes next.
    tell('tether_hot_begin', forget.join('\n'));
    if (kind === 'app') {
      runtime.tether_hot_replace();
      findPreviews(made, true);
    }
    made.tether_hot_register();
    if (kind === 'app') {
      app = made;
      made.tether_hot_take_over();
    }
    await settle();
  }

  /** The first parts are the whole app. Everything is in place before it starts, so that a patch also
      mends an app that stops as it opens. */
  async function open(parts) {
    await started;
    const allocate = runtime.__indirect_function_table.grow(1);
    runtime.__indirect_function_table.set(allocate, runtime.swift_allocObject);
    runtime.tether_hot_prepare(allocate);
    for (const { kind, code } of parts) {
      if (kind === 'assets') {
        keepAssets(code);
        continue;
      }
      if (kind === 'lines') {
        files = json(code);
        continue;
      }
      const made = await link(bytes(code), app);
      if (kind === 'library') {
        // The app's packages. Nothing in them runs by itself.
        library = made;
        findPreviews(made, false);
        continue;
      }
      if (kind === 'app') findPreviews(made, true);
      made.tether_hot_register();
      if (kind === 'app') app = made;
    }
    tell('tether_previews_select', preview.id, preview.line);
    takeTextSize();
    if (preview.id) runtime.tether_previews_launch();
    else if (app.tether_hot_launch) app.tether_hot_launch();
    // A main.swift is its module's own start.
    else app.__main_argc_argv(0, 0);
    await shown;
    if (look.language) tell('tether_hot_language', look.language);
  }

  /** The runtime has the short names of content size categories: XS to XXXL, and AXM to AXXXXL. */
  function takeTextSize() {
    tell('tether_hot_text_size', look.textSize.replace('accessibility-', 'AX').replaceAll('extra-', 'X')
      .replace(/(small|medium|large)$/, size => size[0].toUpperCase()));
  }

  /** Changes how the app looks. Its texts are read again in another language, and its state stays. */
  async function change({ textSize, language }) {
    const before = look;
    look = { textSize, language };
    Object.defineProperties(navigator, {
      language: { configurable: true, value: language || ownLanguage },
      languages: { configurable: true, value: language ? [language] : ownLanguages },
    });
    if (!app) return;
    if (before.textSize !== textSize) takeTextSize();
    if (before.language === language) return;
    if (!preview.id && !app.tether_hot_take_over) throw new Error('Open the app again to change its language.');
    tell('tether_hot_language', navigator.language);
    tell('tether_hot_begin', '');
    if (preview.id) runtime.tether_previews_show();
    else app.tether_hot_take_over();
    await settle();
  }

  /** Shows a preview in the app's place, or the app again if it is empty. Nothing keeps its state.
      An app that only runs as its page opens cannot come back into a page that is open. */
  async function show({ id, line = 0 }) {
    if (!app || id === preview.id) {
      preview = { id, line };
      return;
    }
    if (!id && !app.tether_hot_take_over) throw new Error('Open the app again to show it.');
    tell('tether_previews_select', id, line);
    if (!id) app.tether_hot_take_over();
    else if (!runtime.tether_previews_show()) throw new Error('Open the app again to show a preview.');
    preview = { id, line };
    await frame();
    await frame();
  }

  function list() {
    if (!app) throw new Error('The app is not open.');
    return read(runtime.tether_previews_list());
  }

  async function take(parts) {
    if (!app) return open(parts);
    for (const part of parts) await load(part);
  }

  // One after the other. An app that stopped takes nothing more: whoever shows it opens it again.
  let last = Promise.resolve();
  const next = run => last = last.catch(() => {}).then(() => Promise.race([stopped, run()]));
  window.tetherHot = parts => next(() => take(parts).catch(error => { fail(error); throw error; }));
  window.tetherShow = chosen => next(() => show(chosen));
  window.tetherPreviews = () => next(async () => list());
  window.tetherCode = (x, y) => next(async () => JSON.stringify(app ? viewsAt(x, y) : []));
  window.tetherElements = found => app ? addCode(found) : found;
  window.tetherLook = look => next(() => change(look));

  function start() {
    running();
    if (parent === window) return;  // render.py calls `tetherHot` itself.
    // The messages are described in Tether's preview/appScreen.ts.
    addEventListener('message', ({ source, data }) => {
      if (source !== parent) return;
      if (data?.type === 'tether:load') window.tetherHot(data.parts).catch(() => {});
      if (data?.type === 'tether:open') {
        window.tetherShow(data.preview).catch(() => {});
        window.tetherLook(data.look).catch(() => {});
      }
    });
    parent.postMessage({ type: 'tether:waiting' }, '*');
  }
  return { start, stop };
}
