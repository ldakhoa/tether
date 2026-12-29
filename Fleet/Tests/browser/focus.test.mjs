// Opt-in Chromium checks. Build with make fleet-web and install the locked
// dependencies in Packages/TetherRemote/Web. With playwright on NODE_PATH,
// run node --test Fleet/Tests/browser/focus.test.mjs from the repository root.
// Set CHROME to use an installed Chromium instead of Playwright's browser.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { resolve } from 'node:path';
import { after, before, test } from 'node:test';
import { pathToFileURL } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const origin = 'http://127.0.0.1';
let browser;
before(async () => { browser = await chromium.launch({ executablePath: process.env.CHROME }); });
after(async () => browser?.close());

async function openPage(t, respond) {
  const page = await browser.newPage();
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  // Intercept every request. No hub, pairing, or device access.
  await page.route('**/*', async route => {
    const { origin: target, pathname } = new URL(route.request().url());
    const response = target === origin && await respond(pathname, route.request());
    if (response) return route.fulfill(response);
    errors.push('Unexpected request ' + pathname);
    await route.abort();
  });
  return page;
}

async function focused(control) {
  await control.page().waitForFunction(element => document.activeElement === element, await control.elementHandle());
}

async function sessions(t, names, end) {
  const file = name => readFileSync('Core/crates/tether-hub/web/' + name, 'utf8');
  const html = file('fleet.html').replace('</head>', `
    <link rel="stylesheet" href="/dashboard/ui.css">
    <script type="module" src="/dashboard/ui.js"></script></head>`);
  const devices = names.map(name => ({
    id: name, name, platform: 'iOS', state: 'booted',
    session: { id: 'hold-' + name, holder: 'member', member: { id: 'qa' }, state: 'held' },
  }));
  const host = { id: 'mac', name: 'Studio', connected: true, sessions: true, ends_sessions: true, devices };
  const fleet = { member: 'QA', member_id: 'qa', accounts: true, role: 'qa', hosts: [host] };
  const page = await openPage(t, (path, request) => {
    if (path === '/api/hosts/mac/end-session' && end) return end(request.postDataJSON());
    if (request.method() !== 'GET') return;
    switch (path) {
      case '/': return { contentType: 'text/html', body: html };
      case '/api/fleet': return { json: fleet };
      case '/fleet-icon.png': case '/fleet.css': case '/fleet.js': return { path: 'Core/crates/tether-hub/web' + path };
      case '/library.js': return { contentType: 'text/javascript', body: file('app-archive.js') + '\n' + file('library.js') };
      case '/runs.js': return { contentType: 'text/javascript', body: file('flow-video.js') + '\n' + file('runs.js') };
      case '/dashboard/ui.js': return { path: 'Fleet/Web/dist/ui.js' };
      case '/dashboard/ui.css': return { path: 'Fleet/Web/dist/ui.css' };
    }
  });
  await page.goto(origin + '/#sessions');
  const search = page.getByRole('searchbox', { name: 'Find a session' });
  await search.waitFor();
  const disconnectFirst = async () => {
    devices[0].session.state = 'waiting';
    await page.evaluate(() => window.refresh());
    await page.getByRole('listitem').getByText('Disconnected', { exact: true }).waitFor();
  };
  const removeFirst = async () => {
    const session = devices.shift();
    await page.evaluate(() => window.refresh());
    await page.getByRole('link', { name: session.name, exact: true }).waitFor({ state: 'detached' });
  };
  return { page, search, fleet, disconnectFirst, removeFirst };
}

test('losing a session restores only its own focus, never focus in another row or a dialog', async t => {
  const { page, search, disconnectFirst, removeFirst } = await sessions(t, ['First', 'Second', 'Third']);
  const first = page.getByRole('link', { name: 'First', exact: true });
  await search.press('ArrowDown');
  await focused(first);
  await disconnectFirst();
  await focused(first);
  await removeFirst();
  await focused(search);
  const other = page.getByRole('button', { name: 'Resume Third' });
  await other.focus();
  await removeFirst();
  await focused(other);
  await page.keyboard.press('Control+k');
  const command = page.getByRole('combobox', { name: 'Search commands' });
  await focused(command);
  await removeFirst();
  await focused(command);
  await page.keyboard.press('Escape');
  await command.waitFor({ state: 'detached' });
});

test('ending a session by keyboard respects a move, a refusal and the last row disappearing', async t => {
  const requests = [];
  let reply = Promise.withResolvers();
  const { page, search } = await sessions(t, ['Tablet', 'Phone'], body => {
    requests.push(body);
    return reply.promise;
  });
  async function confirm(end) {
    await end.press('Enter');
    await page.getByRole('button', { name: 'End session', exact: true }).press('Enter');
    await focused(page.getByRole('listitem').filter({ has: end }));
  }
  const tablet = page.getByRole('button', { name: 'End your session on Tablet' });
  const end = page.getByRole('button', { name: 'End your session on Phone' });
  await tablet.press('Enter');
  await page.getByRole('dialog').waitFor();
  await page.keyboard.press('Escape');
  await focused(tablet);
  assert.deepEqual(requests, []);
  await confirm(tablet);
  await end.focus();
  reply.resolve({ json: {} });
  await tablet.waitFor({ state: 'detached' });
  await focused(end);
  reply = Promise.withResolvers();
  await confirm(end);
  reply.resolve({ status: 409, json: { error: 'Check the session before ending it.' } });
  await focused(end);
  reply = Promise.withResolvers();
  await confirm(end);
  reply.resolve({ json: {} });
  await page.getByText('No active sessions.').waitFor();
  await focused(search);
  assert.deepEqual(requests, ['Tablet', 'Phone', 'Phone'].map(device => ({ device, session: 'hold-' + device })));
});

test('a refused takeover returns to Take over only if focus stayed on the row', async t => {
  const { page, fleet, search } = await sessions(t, ['Phone']);
  fleet.role = 'admin';
  fleet.hosts[0].transfers_sessions = true;
  fleet.hosts[0].devices[0].session.member = { id: 'other', name: 'Alex' };
  await page.evaluate(() => window.refresh());
  const take = page.getByRole('button', { name: 'Take over Alex’s session on Phone' });
  await page.route(origin + '/h/mac/config.json', route => route.fulfill({ json: { hostId: 'mac', versions: { max: 13 } } }));
  await page.route(origin + '/api/hosts/mac/pairing', route => route.fulfill({ json: { code: 'example' } }));
  const requests = [];
  for (const move of [false, true]) {
    const reply = Promise.withResolvers();
    await page.route(origin + '/api/hosts/mac/take-over', async route => {
      requests.push(route.request().postDataJSON());
      await reply.promise;
      await route.fulfill({ status: 409, json: { error: 'Session changed.' } });
    }, { times: 1 });
    await take.press('Enter');
    await page.getByRole('button', { name: 'Take over', exact: true }).press('Enter');
    await focused(page.getByRole('listitem').filter({ has: take }));
    if (move) await search.focus();
    reply.resolve();
    await take.and(page.locator(':enabled')).waitFor();
    await focused(move ? search : take);
  }
  assert.deepEqual(requests, Array(2).fill({ device: 'Phone', session: 'hold-Phone' }));
});

// Mount the real inspector and popover with a software-decoded stream.
// Only the entry point changes, and the build stays in memory.
async function inspector(t) {
  const root = resolve('Packages/TetherRemote/Web');
  const web = createRequire(resolve(root, 'package.json'));
  const load = name => import(pathToFileURL(web.resolve(name)));
  const { build } = await load('vite');
  const { default: react } = await load('@vitejs/plugin-react');
  const { default: tailwind } = await load('@tailwindcss/vite');
  const { output } = await build({
    root, configFile: false, build: { write: false }, logLevel: 'warn',
    resolve: { dedupe: ['react', 'react-dom', 'lucide-react', '@base-ui/react'] },
    plugins: [react(), tailwind(), {
      name: 'device-info-fixture',
      enforce: 'pre',
      load(id) {
        if (id === resolve(root, 'src/main.tsx')) return `
          import { createRoot } from 'react-dom/client';
          import { DeviceInfo } from './components/DeviceInfo.tsx';
          import { decoding } from './lib/sessionStatus.ts';
          const device = { id: 'phone', name: 'Test Phone', platform: 'ios', state: 'booted', kind: 'physical' };
          const session = { decoding: decoding({ codec: 'h264', fleet: true, software: true }) };
          const statistics = { subscribe: () => () => {}, getSnapshot: () => null };
          const root = createRoot(document.getElementById('root'));
          window.showInfo = control => root.render(<div style={{ width: 340, marginLeft: 400 }}>
            <DeviceInfo device={device} mirrorView={{ deviceId: device.id, status: 'live' }}
              hasStream statistics={statistics} session={session} control={control ? { open() {} } : undefined}
              onReconnect={() => {}} />
          </div>);
          window.showInfo(true);`;
      },
    }],
  });
  const page = await openPage(t, path => {
    const asset = output.find(entry => entry.fileName === (path === '/' ? 'index.html' : path.slice(1)));
    if (!asset) return;
    const contentType = path === '/' ? 'text/html' : path.endsWith('.js') ? 'text/javascript'
      : path.endsWith('.css') ? 'text/css' : 'image/png';
    return { contentType, body: asset.code ?? asset.source };
  });
  await page.goto(origin);
  return page;
}

test('Escape leaves Standard at the earlier control or the info button, and outside clicks keep focus', async t => {
  const page = await inspector(t);
  const info = page.getByRole('button', { name: 'About video decoding' });
  const earlier = page.getByRole('button', { name: 'Set Up Control…' });
  const reconnect = page.getByRole('button', { name: 'Reconnect' });
  const notice = page.getByRole('dialog', { name: 'Standard' });
  async function dismiss(expected) {
    await notice.waitFor();
    await page.keyboard.press('Escape');
    await notice.waitFor({ state: 'detached' });
    await focused(expected);
  }
  await earlier.focus();
  await info.click();
  await dismiss(earlier);
  await info.press('Enter');
  await dismiss(info);
  await earlier.focus();
  await info.click();
  await notice.waitFor();
  await reconnect.click();
  await notice.waitFor({ state: 'detached' });
  await focused(reconnect);
  await earlier.focus();
  await info.click();
  await notice.waitFor();
  await page.evaluate(() => window.showInfo(false));
  await earlier.waitFor({ state: 'detached' });
  await dismiss(info);
});
