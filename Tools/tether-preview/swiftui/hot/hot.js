// Loads new code into the app that runs on this page. engine.py makes the modules and gives each a
// place in memory and in the function table, after what the page already has.

// The same numbers as in engine.py.
const ROOM_PAGES = 4096, ROOM_TABLE = 200_000;

/** `fail` shows that the app stopped. Returns what to call when it stops by itself. */
export function startHotReload(fail) {
  let stop;
  const stopped = new Promise((_, reject) => { stop = reject; });
  stopped.catch(() => {});
  const instantiate = WebAssembly.instantiate;
  const ready = new Promise(resolve => {
    WebAssembly.instantiate = async (source, imports) => {
      const result = await instantiate(source, imports);
      const { exports } = result.instance ?? result;
      WebAssembly.instantiate = instantiate;
      // Before the app allocates anything, so that these addresses are never its own.
      exports.memory.grow(ROOM_PAGES);
      exports.__indirect_function_table.grow(ROOM_TABLE);
      document.addEventListener('swiftuiwebready', () => resolve(exports), { once: true });
      return result;
    };
  });
  let app, whole;

  async function link(bytes) {
    const table = app.__indirect_function_table;
    const module = await WebAssembly.compile(bytes);
    const imports = {
      env: { memory: app.memory, __indirect_function_table: table, __stack_pointer: app.__stack_pointer },
      'GOT.mem': {}, 'GOT.func': {},
    };
    for (const { module: from, name } of WebAssembly.Module.imports(module)) {
      if (name in imports[from]) continue;
      const found = whole?.[name] ?? app[name];
      if (!found) throw new Error('Missing from the running app: ' + name);
      if (from === 'env') { imports.env[name] = found; continue; }
      let address = found.value;
      if (from === 'GOT.func') {
        address = table.grow(1);
        table.set(address, found);
      }
      imports[from][name] = new WebAssembly.Global({ value: 'i32', mutable: true }, address);
    }
    const { exports } = await instantiate(module, imports);
    exports.__wasm_apply_data_relocs?.();
    exports.__wasm_call_ctors();
    return exports;
  }

  function begin(keep, forget) {
    const text = new TextEncoder().encode(forget.join('\n') + '\0');
    const at = app.malloc(text.length);
    new Uint8Array(app.memory.buffer, at, text.length).set(text);
    app.tether_hot_begin(keep ? 1 : 0, at);
    app.free(at);
  }

  const frame = () => new Promise(done => requestAnimationFrame(done));

  // One module after the other. `keep` carries the app's state over; a page that has only just
  // loaded the first build starts the latest version afresh instead.
  let last = Promise.resolve();
  async function load({ code, isWhole, forget, keep }) {
    if (!app) {
      app = await ready;
      const allocate = app.__indirect_function_table.grow(1);
      app.__indirect_function_table.set(allocate, app.swift_allocObject);
      app.tether_hot_prepare(allocate);
      app.tether_hot_register();
    }
    const made = await link(Uint8Array.from(atob(code), c => c.charCodeAt(0)));
    begin(keep, isWhole ? forget : []);
    if (isWhole) app.tether_hot_replace();
    made.tether_hot_register();
    if (isWhole) {
      whole = made;
      made.tether_hot_start();
    }
    app.tether_hot_apply();
    // Rows that a lazy container makes as it lays out look for their state too.
    await frame();
    await frame();
    app.tether_hot_end();
  }

  // An app that stopped, also before it was ready, takes no code. The caller opens it again then.
  window.tetherHot = change => last = last.catch(() => {}).then(() => Promise.race([stopped, load(change)]))
    .catch(error => { fail(error); throw error; });
  return stop;
}
