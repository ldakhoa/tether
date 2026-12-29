// Opt-in. Install the locked dependencies in Packages/TetherRemote/Web and
// put playwright on NODE_PATH. From the repository root run
// node --test Packages/TetherRemote/Tests/Web/browser/start-qa.test.mjs
// Set CHROME to run an installed Chromium instead of Playwright's browser.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { pathToFileURL } from 'node:url';

const origin = 'http://127.0.0.1';
const bundleId = 'com.example.notes';
const target = { member: 'tester', device: 'phone', build: 42 };
let browser;
let script;

// Mount the real confirmation, session tracking, download, upload and
// reset code. Only the Mac connection and hub replies are synthetic.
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
      name: 'start-qa-fixture', enforce: 'pre',
      load(id) {
        if (id !== entry) return;
        return `
          import { createRoot } from 'react-dom/client';
          import { StartQA } from './components/StartQA.tsx';
          import { pageSessions } from './components/Sessions.tsx';
          const { platform, resumed, bundleId, failure } = window.fixture;
          const root = createRoot(document.getElementById('root'));
          const build = { id: 42, name: 'Notes', platform, bundle_id: bundleId, status_label: 'Testing' };
          const kind = platform === 'ios' ? 'simulator' : 'emulator';
          const listeners = new Map();
          const emit = (event, data) => listeners.get(event)?.forEach(fn => fn(data));
          let session = resumed ? 'held' : null;
          let ready = resumed;
          const connection = {
            isConnected: true, config: { fleetHub: true, fleetMember: 'tester' }, protocolVersion: 15,
            on(event, fn) {
              if (!listeners.has(event)) listeners.set(event, new Set());
              const callbacks = listeners.get(event);
              callbacks.add(fn);
              return () => callbacks.delete(fn);
            },
            send(message) { window.mac(message); },
            async request(make) {
              const message = make(1);
              if (message.data) message.data = [...message.data];
              const reply = await window.mac(message);
              if (message.type === 'boot') { ready = true; render(); }
              if (message.type === 'appUploadChunk' && failure === 'replaced') window.transfer();
              return reply;
            },
          };
          const hold = holder => emit('deviceSessions', { sessions: [
            { deviceId: 'phone', holder, sinceMs: 1 },
          ] });
          function attach() {
            window.mac({ type: session ? 'resume' : 'hold', deviceId: 'phone' });
            if (!session) {
              session = 'held';
              hold({ kind: 'you' });
              render();
            }
          }
          function render() {
            const device = { id: 'phone', name: 'Test Phone', platform, kind, state: ready ? 'booted' : 'shutdown' };
            emit('devices', { devices: [device] });
            root.render(<StartQA connection={connection} member="tester" device={device} build={build}
              session={session} ready={ready} attach={attach} onHostName={() => {}} />);
          }
          pageSessions.attach(connection, () => {});
          if (resumed) hold({ kind: 'you' });
          window.transfer = () => { hold({ kind: 'person', name: 'Other' }); render(); };
          render();`;
      },
    }],
  });
  script = output.find(asset => asset.isEntry).code;
  browser = await createRequire(import.meta.url)('playwright').chromium.launch({ executablePath: process.env.CHROME });
});
after(async () => browser?.close());

async function open(t, { platform, resumed = false, failure }) {
  const page = await browser.newPage();
  const calls = [];
  const messages = [];
  const installs = [];
  const errors = [];
  const bytes = Buffer.from('Synthetic Notes 42 ' + platform);
  const sha256 = createHash('sha256').update(bytes).digest('hex');
  const fileName = 'build-42.' + (platform === 'ios' ? 'ipa' : 'apk');
  const boot = !resumed;
  let clean;
  page.setDefaultTimeout(6000);
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.exposeFunction('mac', message => {
    messages.push(message);
    if (message.type === 'appUploadChunk') {
      if (failure === 'refused') throw Error('Mac declined the installation');
      installs.push(message.fileName);
      if (failure === 'lost') throw Error('Connection lost after installation');
    }
    if (message.tool === 'flow_step' && failure === 'reset declined') return { type: 'tool', isError: true, text: 'Refused' };
    if (message.type === 'callTool') return { type: 'tool', text: '{"status":"passed"}' };
    return { type: 'done' };
  });
  await page.addInitScript(data => { window.fixture = data; }, { platform, resumed, bundleId, failure });
  // No requests leave the browser, including after a reload.
  await page.route('**/*', route => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === 'GET') {
      if (url.pathname === '/h/studio/') return route.fulfill({ contentType: 'text/html',
        body: '<div id="root"></div><script type="module" src="/fixture.js"></script>' });
      if (url.pathname === '/fixture.js') return route.fulfill({ contentType: 'text/javascript', body: script });
      if (url.pathname === '/api/v1/builds/42/file') {
        calls.push('download');
        return route.fulfill({ contentType: 'application/octet-stream', body: failure === 'changed' ? Buffer.from('other') : bytes });
      }
    }
    if (url.href === origin + '/api/hosts/studio/qa' && request.method() === 'POST') {
      const fields = request.postDataJSON();
      calls.push(fields);
      switch (fields.action) {
        case 'inspect': return route.fulfill({ json: { revision: 'current', deviceName: 'Test Phone',
          hostName: 'Studio', boot, installed: resumed, canClean: true } });
        case 'confirm':
          clean = fields.clean;
          return failure === 'stale' ? route.fulfill({ status: 409 }) : route.fulfill({ json: { confirmation: 'permit', boot } });
        case 'install': return route.fulfill({ json: { sha256, clean, bundleId } });
        case 'reset': return route.fulfill({ json: { bundleId } });
      }
    }
    errors.push('Unexpected request ' + url.pathname);
    return route.abort();
  });
  await page.goto(origin + '/h/studio/?device=phone&build=42' + (resumed ? '&session=held' : ''));
  const review = page.getByRole('button', { name: 'Start QA…', exact: true });
  await review.waitFor();
  await page.reload();
  await review.waitFor();
  assert.deepEqual([calls, messages], [[], []]);
  await review.click();
  const dialog = page.getByRole('dialog', { name: 'Start QA on Test Phone?' });
  assert.match(await dialog.innerText(), resumed ? /Reinstall Notes · Build 42 on Studio/ : /Install Notes · Build 42 on Studio/);
  const checkbox = dialog.getByRole('checkbox');
  assert.equal(await checkbox.isChecked(), false);
  const inspect = { ...target, session: resumed ? 'held' : null, action: 'inspect' };
  assert.deepEqual(calls, [inspect]);
  assert.deepEqual(messages, []);
  const confirm = clean => ({ ...inspect, action: 'confirm', revision: 'current', clean });
  const start = dialog.getByRole('button', { name: 'Start QA', exact: true });
  const upload = { type: 'appUploadChunk', requestId: 1, deviceId: 'phone', data: [...bytes], offset: 0, fileName, totalBytes: bytes.length };
  return { page, calls, messages, installs, inspect, confirm, upload, review, start, checkbox };
}

const grant = { ...target, session: 'held', confirmation: 'permit', action: 'install' };
const resume = { type: 'resume', deviceId: 'phone' };
const tool = (name, args) => ({ type: 'callTool', requestId: 1, deviceId: 'phone', tool: name, argumentsJson: JSON.stringify(args) });
const reset = tool('flow_step', { mode: 'verify', step: { clear_state: bundleId } });
for (const platform of ['ios', 'android']) for (const resumed of [false, true]) {
  test(platform + (resumed ? ' resumes the chosen hold' : ' starts one hold') + ', installs once and waits for Launch', async t => {
    const { page, calls, messages, installs, inspect, confirm, upload, review, start, checkbox } = await open(t, { platform, resumed });
    await checkbox.check();
    await page.keyboard.press('Escape');
    await review.waitFor();
    assert.deepEqual(calls, [inspect]);
    assert.deepEqual(messages, []);
    await review.click();
    assert.equal(await checkbox.isChecked(), false);
    const clean = !resumed;
    if (clean) await checkbox.check();
    await start.dblclick();
    const launch = page.getByRole('button', { name: 'Launch' });
    await launch.waitFor();
    const expected = [inspect, inspect, confirm(clean), grant, 'download'];
    const actions = resumed ? [resume] : [{ type: 'hold', deviceId: 'phone' }, { type: 'boot', requestId: 1, deviceId: 'phone' }];
    actions.push(upload);
    if (clean) {
      expected.push({ ...grant, action: 'reset' });
      actions.push(reset);
    }
    assert.deepEqual(calls, expected);
    assert.deepEqual(messages, actions);
    await launch.click();
    await page.getByText('Launched', { exact: true }).waitFor();
    assert.deepEqual(messages, [...actions, tool('launch_app', { bundle_id: bundleId })]);
    await page.reload();
    await review.waitFor();
    assert.deepEqual(calls, expected);
    assert.equal(messages.length, actions.length + 1);
    assert.deepEqual(installs, [upload.fileName]);
  });
}

for (const failure of ['stale', 'transferred', 'changed', 'refused', 'lost', 'replaced', 'reset declined']) {
  test('stops on ' + failure + ' without a retry or launch', async t => {
    const { page, calls, messages, installs, inspect, confirm, upload, review, start, checkbox } =
      await open(t, { platform: 'android', resumed: true, failure });
    await checkbox.check();
    if (failure === 'transferred') await page.evaluate(() => window.transfer());
    else await start.click();
    await page.getByText(/QA stopped/).waitFor();
    assert.equal(await page.getByRole('button', { name: 'Launch' }).count(), 0);
    await page.reload();
    await review.waitFor();
    const expected = [inspect];
    const actions = [];
    if (failure !== 'transferred') expected.push(confirm(true));
    if (!['transferred', 'stale'].includes(failure)) {
      expected.push(grant, 'download');
      actions.push(resume);
      if (failure !== 'changed') actions.push(upload);
    }
    if (failure === 'reset declined') {
      expected.push({ ...grant, action: 'reset' });
      actions.push(reset);
    }
    assert.deepEqual(calls, expected);
    assert.deepEqual(messages, actions);
    assert.deepEqual(installs, ['lost', 'replaced', 'reset declined'].includes(failure) ? [upload.fileName] : []);
  });
}
