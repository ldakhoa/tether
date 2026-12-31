// Runs before the app: keeps room for patches after the app's own memory and table, then loads them.
const ROOM_PAGES = 4096, ROOM_TABLE = 200000;
let app;
const instantiate = WebAssembly.instantiate;
WebAssembly.instantiate = async (source, imports) => {
  const result = await instantiate(source, imports), instance = result.instance ?? result;
  if (!app) { app = instance; app.exports.memory.grow(ROOM_PAGES); app.exports.__indirect_function_table.grow(ROOM_TABLE); }
  return result;
};
async function patch(bytes) {
  const E = app.exports, table = E.__indirect_function_table, started = performance.now();
  const module = await WebAssembly.compile(bytes), missing = [];
  const imports = { env: { memory: E.memory, __indirect_function_table: table, __stack_pointer: E.__stack_pointer }, 'GOT.mem': {}, 'GOT.func': {} };
  for (const { module: from, name } of WebAssembly.Module.imports(module)) {
    if (name in imports[from]) continue;
    const found = E[name];
    if (from === 'env') { if (found) imports.env[name] = found; else missing.push(name); }
    else if (!found) missing.push(name);
    else if (from === 'GOT.mem') imports[from][name] = new WebAssembly.Global({ value: 'i32', mutable: true }, found.value);
    else { const at = table.grow(1); table.set(at, found); imports[from][name] = new WebAssembly.Global({ value: 'i32', mutable: true }, at); }
  }
  if (missing.length) throw new Error('Not in the running app: ' + missing.join(', '));
  const side = await instantiate(module, imports);
  side.exports.__wasm_apply_data_relocs?.();
  side.exports.__wasm_call_ctors();
  E.tether_hot_apply();
  return performance.now() - started;
}

// One at a time, each on top of the last: a module holds every change since the first build.
let queue = Promise.resolve();
const note = document.createElement('pre');
note.style.cssText = 'position:fixed;inset:auto 0 0;margin:0;padding:12px;max-height:40%;overflow:auto;background:#300;color:#fff;z-index:9;white-space:pre-wrap';
document.addEventListener('swiftuiwebready', () => {
  new EventSource('changes').onmessage = ({ data }) => {
    const { url, error, reload } = JSON.parse(data);
    if (reload) return location.reload();
    if (error) { note.textContent = error; return document.body.append(note); }
    queue = queue.then(async () => {
      await patch(await (await fetch(url)).arrayBuffer());
      note.remove();
      document.dispatchEvent(new CustomEvent('hot'));
    }).catch(problem => { note.textContent = problem.message; document.body.append(note); });
  };
}, { once: true });
