// Opt in from the repository root with the Web dependencies installed, Playwright
// on NODE_PATH and CHROME pointing to Chromium. The demo and its replies stay in memory.
// Scripts/heavy.sh node --test Packages/TetherRemote/Tests/Web/browser/media-ownership.test.mjs
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { extname, resolve } from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const web = resolve('Packages/TetherRemote/Web');
const origin = 'https://remote.test';

// Installed before App mounts. Delay the demo host's real PNG reply at the same
// boundary as the roster and end notice. Only counts leave the page.
function install(DemoClient, deviceId) {
  localStorage.setItem('tether.remote.selectedDevice', deviceId);
  localStorage.setItem('tether.remote.toolsOpen', 'false');
  let socket, listed, announced = false;
  const sinceMs = Date.now();
  const roster = kind => ({ type: 'deviceSessions', sessions: [{ deviceId, holder: { kind }, sinceMs }] });
  const counters = { requests: 0, delivered: 0, attempts: 0, copied: 0, wrongDevice: 0 };
  Object.defineProperty(navigator, 'clipboard', { value: {
    async write(items) {
      counters.attempts++;
      if (items.length === 1 && (await items[0].getType('image/png')).size > 0) counters.copied++;
    },
  } });
  const { attach, receive, send } = DemoClient.prototype;
  const pending = [], injected = [];
  DemoClient.prototype.attach = function (opened) {
    socket = opened;
    return attach.call(this, opened);
  };
  DemoClient.prototype.send = function (message) {
    if (message.type === 'screenshot') {
      counters.requests++;
      if (message.deviceId !== deviceId) counters.wrongDevice++;
    }
    return send.call(this, message);
  };
  DemoClient.prototype.receive = function (...args) {
    const events = receive.apply(this, args).filter(event => {
      if (event.type !== 'reply' || event.result?.type !== 'screenshot') return true;
      pending.push(event);
      return false;
    });
    for (const event of events) if (event.type === 'devices') listed = event;
    if (!announced && listed) {
      announced = true;
      events.push(roster('you'));
    }
    return events.concat(injected.splice(0));
  };
  function deliver(event) {
    injected.push(event);
    socket.deliver();
    if (injected.length) throw new Error('Demo socket did not deliver the event.');
  }
  window.mediaTest = {
    counters, ready: () => pending.length === 1,
    reply() { deliver(pending.shift()); counters.delivered++; },
    end() { deliver({ type: 'sessionEnded', deviceId, deviceName: 'Test Phone', atMs: sinceMs, reason: { kind: 'expired' } }); },
    watch() { deliver(roster('agent')); },
    replaceGuest() {
      // Report a different guest and restore the original listing before the
      // page renders. Neither the session roster nor the selection changes.
      const original = listed;
      deliver({ ...original, devices: original.devices.map(device => device.id === deviceId
        ? { ...device, registrationId: 'second-guest' } : device) });
      deliver(original);
    },
  };
}

async function demo() {
  const { build } = await import(pathToFileURL(resolve(web, 'node_modules/vite/dist/node/index.js')).href);
  const { output } = await build({
    root: web, mode: 'demo', logLevel: 'error',
    build: { write: false, emptyOutDir: false },
    plugins: [{
      name: 'media-ownership', enforce: 'pre',
      transform(source, id) {
        if (id.split('?')[0] !== resolve(web, 'src/main.tsx')) return null;
        return `import { DemoClient } from './demo/client.ts';
          import { IPHONE_ID } from './demo/identity.ts';
          (${install})(DemoClient, IPHONE_ID);
          ${source}`;
      },
    }],
  });
  return new Map(output.map(file => [new URL(file.fileName, origin).href, file]));
}

test('changing guests clears links and pictures while Copy Screen still works when watching an agent', async t => {
  const files = await demo();
  const browser = await chromium.launch({ executablePath: process.env.CHROME || process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
  t.after(() => browser.close());
  const context = await browser.newContext({ serviceWorkers: 'block', viewport: { width: 1280, height: 800 } });
  let blocked = 0, errors = 0;
  await context.routeWebSocket('**/*', socket => { blocked++; return socket.close(); });
  await context.route('**/*', route => {
    const file = files.get(route.request().url());
    if (!file) { blocked++; return route.abort(); }
    const types = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css',
      '.webp': 'image/webp', '.png': 'image/png', '.svg': 'image/svg+xml', '.woff2': 'font/woff2' };
    return route.fulfill({
      body: Buffer.from(file.type === 'chunk' ? file.code : file.source),
      contentType: types[extname(file.fileName)] ?? 'application/octet-stream',
    });
  });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  page.on('pageerror', () => { errors++; });
  await page.goto(origin + '/demo.html');
  const request = async () => {
    await page.getByRole('button', { name: 'More Actions', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Copy Screen', exact: true }).click();
    await page.waitForFunction(() => window.mediaTest.ready());
  };
  const finish = async (requests, copies) => {
    await page.evaluate(() => window.mediaTest.reply());
    // Drain the reply's promise continuations before checking for a forbidden write.
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => done())));
    await page.waitForFunction(n => window.mediaTest.counters.copied >= n, copies);
    assert.deepEqual(await page.evaluate(() => window.mediaTest.counters),
      { requests, delivered: requests, attempts: copies, copied: copies, wrongDevice: 0 });
  };
  const bar = page.locator('#session-bar');
  await bar.getByText(/is yours since/).waitFor();
  const openLink = async () => {
    await page.getByRole('button', { name: 'More Actions', exact: true }).click();
    await page.getByRole('menuitem', { name: /Open URL/ }).click();
  };
  const link = page.getByRole('textbox', { name: 'URL', exact: true });
  await openLink();
  await link.fill('myapp://example');
  await page.evaluate(() => window.mediaTest.replaceGuest());
  await link.waitFor({ state: 'hidden' });
  await openLink();
  assert.equal(await link.inputValue(), '');
  // The owner changes for both siblings. No previous native dialog may stay in the DOM.
  for (const id of ['open-url-dialog', 'clipboard-dialog']) {
    assert.equal(await page.locator(`dialog[id="${id}"]`).count(), 1, id);
  }
  await page.locator('#open-url-dialog').getByRole('button', { name: 'Cancel' }).click();

  await request();
  await finish(1, 1);

  await request();
  await page.evaluate(() => window.mediaTest.replaceGuest());
  await finish(2, 1);
  await request();
  await finish(3, 2);

  await page.getByRole('button', { name: 'Screenshot', exact: true }).click();
  await page.waitForFunction(() => window.mediaTest.ready());
  await finish(4, 2);
  const preview = page.getByRole('dialog', { name: 'Screenshot' });
  await preview.waitFor();
  await page.evaluate(() => window.mediaTest.replaceGuest());
  await preview.waitFor({ state: 'hidden' });
  assert.equal(await page.locator('#screenshot-image').getAttribute('src'), null);

  await request();
  await page.evaluate(() => window.mediaTest.end());
  await page.locator('#session-notices').getByText(/Your session on Test Phone ended/).waitFor();
  await bar.getByText(/is yours since/).waitFor(); // The new roster has not arrived.
  await finish(5, 2);

  await page.locator('#session-notices').getByRole('button', { name: 'OK' }).click();
  await page.evaluate(() => window.mediaTest.watch());
  await bar.getByText(/An agent is driving/).waitFor();
  await request();
  await finish(6, 3);
  assert.deepEqual({ blocked, errors }, { blocked: 0, errors: 0 });
});
