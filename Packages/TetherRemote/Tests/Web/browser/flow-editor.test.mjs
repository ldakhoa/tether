// Opt-in. Use the locked dependencies in Packages/TetherRemote/Web, playwright
// on NODE_PATH and optionally CHROME for an installed Chromium. From the root:
// Scripts/heavy.sh node --test Packages/TetherRemote/Tests/Web/browser/flow-editor.test.mjs
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { pathToFileURL } from 'node:url';

const origin = 'http://127.0.0.1';
let browser;
let entryPath;
const chunks = new Map();

before(async () => {
  const root = resolve('Packages/TetherRemote/Web');
  const web = createRequire(resolve(root, 'package.json'));
  const { build } = await import(pathToFileURL(web.resolve('vite')));
  const { default: react } = await import(pathToFileURL(web.resolve('@vitejs/plugin-react')));
  const entry = resolve(root, 'src/main.tsx');
  const { output } = await build({
    root, configFile: false, logLevel: 'warn',
    resolve: { dedupe: ['react', 'react-dom', 'lucide-react', '@base-ui/react'] },
    build: { write: false, rolldownOptions: { input: entry } },
    plugins: [react(), {
      name: 'flow-editor-fixture', enforce: 'pre',
      load(id) {
        if (id !== entry) return;
        return `
          import { useState } from 'react';
          import { createRoot } from 'react-dom/client';
          import { FlowCaptureLayer } from './components/FlowCapture.tsx';
          import { useManualCapture } from './components/useManualCapture.ts';
          import { flowInput } from './lib/flowCapture.ts';

          const { orientation, automatic } = window.fixture;
          const listeners = new Map();
          let sequence = 0;
          const connection = {
            on(event, fn) {
              listeners.set(event, fn);
              return () => listeners.delete(event);
            },
            request(make) { return window.requestTool(make(++sequence)); },
          };
          // Enter where Connection.send publishes accepted protocol messages.
          window.send = message => listeners.get('flowInput')?.(flowInput({ deviceId: 'phone', ...message }));
          const props = {
            connection, canMatch: true, canReplay: true, kept: false, build: null, frame: () => null,
            screen: { deviceId: 'phone', streamId: 1, orientation, pointWidth: 400, pointHeight: 800 },
          };
          const eligible = () => true;
          function Manual() {
            const [offline, setOffline] = useState(false);
            window.setOffline = setOffline;
            const active = useManualCapture('tester', 'phone', 'held', offline, eligible);
            return active && <FlowCaptureLayer key={active.draft.id} {...props} automatic={active} onClose={active.close} />;
          }
          createRoot(document.getElementById('root')).render(automatic
            ? <Manual /> : <FlowCaptureLayer {...props} onClose={() => {}} />);
        `;
      },
    }],
  });
  // Preserve relative imports, including Rolldown's shared runtime.
  for (const asset of output) {
    if (asset.type !== 'chunk') continue;
    chunks.set(origin + '/' + asset.fileName, asset.code);
    if (asset.isEntry) entryPath = '/' + asset.fileName;
  }
  assert.ok(entryPath);
  browser = await createRequire(import.meta.url)('playwright').chromium.launch({ executablePath: process.env.CHROME });
});
after(async () => browser?.close());

function tree([width, height], moved, duplicate) {
  const cell = (identifier, y) => ({
    identifier, role: 'Cell', frame: { x: width * 0.1, y, width: width * 0.8, height: height * 0.1 },
  });
  const children = [0.3, 0.5].map((y, i) => cell('row' + i, height * y - (moved ? 24 : 0)));
  if (moved) {
    children.push(cell('next', height * 0.7));
    if (duplicate) children.push(cell('next', height * 0.1));
  }
  const list = { role: 'List', frame: { x: 0, y: height * 0.1, width, height: height * 0.8 }, children };
  return { screen: { width, height }, root: { children: [list] }, omitted: 0 };
}

async function open(t, { landscape = false, automatic = false, holdMs } = {}) {
  const page = await browser.newPage({ serviceWorkers: 'block' });
  const viewport = landscape ? [800, 400] : [400, 800];
  const errors = [];
  const host = { context: 'first', calls: [], reads: 0, moved: false, fault: null };
  page.setDefaultTimeout(10000);
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
    assert.deepEqual(host.calls, [], 'unexpected replay requests');
  });
  const reply = data => ({ type: 'tool', text: JSON.stringify(data), isError: false, truncated: false });
  await page.exposeFunction('requestTool', message => {
    if (message.deviceId !== 'phone' || !['describe_ui', 'flow_step'].includes(message.tool)) errors.push(message);
    if (message.tool === 'describe_ui') {
      host.reads++;
      return reply(tree(viewport, host.moved, host.fault === 'duplicate'));
    }
    const args = JSON.parse(message.argumentsJson);
    host.calls.push(args);
    const { mode, step } = args;
    if (mode === 'check') return host.fault === 'refused' && step.tap
      ? { type: 'tool', text: 'Refused', isError: true } : reply({ status: 'ready' });
    if (step.swipe || step.scroll) host.moved = true;
    const evidence = step.tap?.id || step.long_press?.target.id ? { reach: 'verified' }
      : (step.tap || step.long_press || step.swipe || step.scroll) && host.fault !== 'lost receipt' ? { reach: 'delivered' } : {};
    return reply({ status: 'passed', elapsed_ms: 1, evidence });
  });
  await page.addInitScript(data => { window.fixture = data; },
    { orientation: landscape ? 'landscapeLeft' : 'portrait', automatic });
  await page.route('**/*', route => {
    const request = route.request();
    if (request.url() === origin + '/h/studio/') return route.fulfill({ contentType: 'text/html',
      body: `<div id="root"></div><script type="module" src="${entryPath}"></script>` });
    if (chunks.has(request.url())) return route.fulfill({ contentType: 'text/javascript', body: chunks.get(request.url()) });
    if (automatic && request.url() === origin + '/api/hosts/studio/capture' && request.method() === 'POST') {
      const { member, device, session } = request.postDataJSON();
      if (member !== 'tester' || device !== 'phone' || session !== 'held') errors.push(request.postDataJSON());
      return route.fulfill({ json: { enabled: true, context: host.context } });
    }
    errors.push(request.url());
    return route.abort();
  });
  await page.goto(origin + '/h/studio/');
  assert.deepEqual(errors, []);
  const click = name => page.getByRole('button', { name, exact: true }).click();
  const checkbox = name => page.getByRole('checkbox', { name });
  if (!automatic) {
    await checkbox(/Include positions/).check();
    await checkbox(/Suggest expected changes/).check();
    await click('Start Capture');
  }
  await page.getByText(/Capturing flow · 0 steps/).waitFor();

  // Native coordinates differ for a left turn. Keep only the contact clock
  // deterministic. Replay, the dialog and the grant checks use normal timers.
  await page.evaluate(({ landscape, automatic, holdMs }) => {
    if (automatic) {
      window.send({ type: 'text', text: 'synthetic private input' });
      window.send({ type: 'callTool', tool: 'open_url' });
    }
    const touch = (phase, [x, y]) => window.send({ type: 'touches', touches: [{ finger: 0, phase, x, y }] });
    let now = performance.now();
    performance.now = () => now;
    try {
      touch('began', landscape ? [0.28, 0.44] : [0.44, 0.72]);
      now += 875;
      touch('ended', landscape ? [0.72, 0.55] : [0.55, 0.28]);
      const target = landscape ? [0.25, 0.7] : [0.7, 0.75];
      now += 400;
      touch('began', target);
      now += holdMs ?? 40;
      touch('ended', target);
    } finally {
      delete performance.now;
    }
  }, { landscape, automatic, holdMs });
  const prefix = landscape ? [{ rotate: 'landscape_left' }] : [];
  const swipe = { swipe: { from: [0.44, 0.72], to: [0.55, 0.28], duration_ms: 875 }, viewport };
  const press = holdMs ? { long_press: { target: [0.7, 0.75], duration_ms: holdMs }, viewport }
    : { tap: [0.7, 0.75], viewport };
  const raw = [...prefix, swipe, press];

  async function run(title, steps, failure) {
    host.moved = false;
    await click(title + '…');
    assert.ok(await page.getByRole('button', { name: 'Start ' + title }).isDisabled());
    await checkbox(/safe to replay/).check();
    await click('Start ' + title);
    await page.getByText(title + ' ' + (failure || 'passed') + '.', { exact: true }).waitFor();
    if (!failure) {
      const expected = ['check', title.toLowerCase()].flatMap(mode => steps.map(step => ({ mode, step })));
      assert.deepEqual(host.calls.splice(0), expected);
    }
  }
  return { page, host, click, checkbox, run, raw, prefix };
}

async function save({ page, click }, steps) {
  await click('Preview YAML');
  await page.getByText('Verify passed on this device.', { exact: true }).waitFor();
  const [download] = await Promise.all([page.waitForEvent('download'), click('Save Flow')]);
  assert.equal(download.suggestedFilename(), 'captured-flow.yaml');
  const file = await readFile(await download.path(), 'utf8');
  assert.equal(file, await page.getByLabel('Flow YAML').inputValue());
  assert.deepEqual(file.split('steps:\n')[1].trimEnd().split('\n').map(line => JSON.parse(line.slice(4))), steps);
  assert.doesNotMatch(file, /synthetic private input/);
}

for (const landscape of [false, true]) {
  test('Match a diagonal, choose its destination and save the verified flow in ' + (landscape ? 'landscape' : 'portrait'), async t => {
    const editor = await open(t, { landscape });
    const { page, click, checkbox, run, raw, prefix } = editor;
    await click('Review…');
    await run('Match', raw);
    const replace = checkbox(/Replace swipe .* with a scroll down to ID: next/);
    assert.equal(await replace.isChecked(), false);
    await replace.check();
    assert.ok(await checkbox(/Use ID next at 75%, 50%/).isChecked());
    await click('Apply and Edit');
    await page.getByLabel('Control identifier or label').fill('details');
    await click('Add After');
    const edited = [...prefix, { scroll: { direction: 'down', until: { id: 'next', within: 10 } } },
      { tap: { id: 'next', at: [0.75, 0.5] } }, { visible: { id: 'details' } }];
    await run('Verify', edited);
    await save(editor, edited);
    await click('Back');
    await page.getByRole('option', { name: /Auto/ }).click();
    await click('Restore Swipe');
    await click('Preview YAML');
    await page.getByText('This version has not passed Verify.').waitFor();
    assert.match(await page.getByLabel('Flow YAML').inputValue(), /"duration_ms":875/);
  });
}

test('matching a hold keeps its duration and offset in Verify and the downloaded flow', async t => {
  const editor = await open(t, { holdMs: 750 });
  const { click, checkbox, run, raw } = editor;
  await click('Review…');
  await run('Match', raw);
  assert.equal(await checkbox(/Replace swipe/).count(), 0);
  await checkbox(/Use ID next at 75%, 50%/).check();
  await click('Apply and Edit');
  const edited = [raw[0], { long_press: { target: { id: 'next' }, duration_ms: 750, at: [0.75, 0.5] } }];
  await run('Verify', edited);
  await save(editor, edited);
});

test('duplicate IDs, a refused preflight and a lost swipe receipt never yield a verified replacement', async t => {
  const { page, host, click, checkbox, run, raw } = await open(t);
  await click('Review…');
  host.fault = 'duplicate';
  await run('Match', raw);
  assert.equal(await checkbox(/Replace swipe|Use ID/).count(), 0);
  await click('Back to Edit');
  host.fault = 'refused';
  await run('Verify', raw, 'failed at step 2');
  assert.deepEqual(host.calls.splice(0), raw.map(step => ({ mode: 'check', step })));
  await click('Back to Edit');
  host.fault = 'lost receipt';
  await run('Verify', raw, 'failed at step 1');
  assert.deepEqual(host.calls.splice(0), [...raw.map(step => ({ mode: 'check', step })), { mode: 'verify', step: raw[0] }]);
  await click('Export Anyway…');
  await page.getByText('This version has not passed Verify.').waitFor();
});

test('a paused manual range survives a brief reconnect only for the same grant', async t => {
  const editor = await open(t, { automatic: true, landscape: true });
  const { page, host, click, run, raw } = editor;
  await click('Pause');
  await page.getByText(/Flow paused · 3 steps · 1 omitted/).waitFor();
  async function reconnect(context) {
    await page.evaluate(() => window.setOffline(true));
    await page.locator('#root:empty').waitFor({ state: 'attached' });
    host.context = context;
    await page.evaluate(() => {
      window.send({ type: 'callTool', tool: 'go_back' });
      window.setOffline(false);
    });
  }
  await reconnect('first');
  await page.getByText(/Flow paused · 3 steps · 1 omitted/).waitFor();
  await click('Review…');
  assert.equal(await page.locator('canvas').count(), 0);
  assert.doesNotMatch(await page.getByRole('dialog').innerText(), /synthetic private input/);
  await page.getByRole('option', { name: /Swipe/ }).click();
  await click('Trim Before');
  await run('Verify', raw);
  await save(editor, raw);
  await click('Back');
  await run('Verify', raw);
  assert.equal(host.reads, 0);
  await reconnect('second');
  await page.getByText(/Capturing flow · 0 steps/).waitFor();
  await click('Review…');
  await page.getByText('No steps yet. Resume capture or add a check.').waitFor();
  assert.ok(await page.getByRole('button', { name: 'Preview YAML' }).isDisabled());
});
