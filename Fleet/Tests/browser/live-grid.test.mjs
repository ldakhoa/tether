// Opt-in Chromium checks. Run make fleet-web, then with playwright on NODE_PATH
// run node --test Fleet/Tests/browser/live-grid.test.mjs from the repository root.
// Set CHROME to use an installed Chromium instead of Playwright's browser.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { after, before, test } from 'node:test';

const { chromium } = createRequire(import.meta.url)('playwright');
const origin = 'http://127.0.0.1';
const file = name => readFileSync('Core/crates/tether-hub/web/' + name, 'utf8');
const html = file('fleet.html').replace('</head>', `
  <link rel="stylesheet" href="/dashboard/ui.css">
  <script type="module" src="/dashboard/ui.js"></script></head>`);
const feed = n => ({
  id: '00000000-0000-4000-8000-00000000000' + n, host: 'Studio', device: 'Phone ' + n,
  platform: n === 5 ? 'Android' : 'iOS', elapsed: 5,
});
let browser;
before(async () => { browser = await chromium.launch({ executablePath: process.env.CHROME }); });
after(async () => browser?.close());

async function grid(t, directory, viewport = { width: 1600, height: 1000 }) {
  const page = await browser.newPage({ viewport });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  // No hub or devices. Refuse writes, private links and every other destination.
  await page.route('**/*', route => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin === origin && request.method() === 'GET') {
      switch (url.pathname) {
        case '/': return route.fulfill({ contentType: 'text/html', body: html });
        case '/healthz': return route.fulfill({ status: 200 });
        case '/api/fleet': return route.fulfill({ json: { member: 'Viewer', member_id: 'viewer', accounts: true, role: 'viewer', hosts: [] } });
        case '/api/account/live': return route.fulfill(directory());
        case '/fleet-icon.png': case '/fleet.css': case '/fleet.js': return route.fulfill({ path: 'Core/crates/tether-hub/web' + url.pathname });
        case '/library.js': return route.fulfill({ contentType: 'text/javascript', body: file('app-archive.js') + '\n' + file('library.js') });
        case '/runs.js': return route.fulfill({ contentType: 'text/javascript', body: file('flow-video.js') + '\n' + file('runs.js') });
        case '/dashboard/ui.js': return route.fulfill({ path: 'Fleet/Web/dist/ui.js' });
        case '/dashboard/ui.css': return route.fulfill({ path: 'Fleet/Web/dist/ui.css' });
      }
    }
    errors.push(request.method() + ' ' + url.pathname);
    return route.abort();
  });
  await page.addInitScript(() => {
    window.sockets = [];
    window.WebSocket = class {
      constructor(url) {
        if (!/^ws:\/\/127\.0\.0\.1\/api\/grid\/[0-9a-f-]{36}$/.test(url.href)) throw Error('Unexpected socket');
        this.id = url.pathname.slice(-1);
        window.sockets.push(this);
        if (window.sockets.filter(socket => !socket.closed).length > 4) throw Error('Too many previews');
      }
      send() { throw Error('A preview sent input'); }
      close() { this.closed = true; }
      emit(event) { this.onmessage({ data: JSON.stringify(event) }); }
      async picture() {
        const canvas = new OffscreenCanvas(120, 240);
        canvas.getContext('2d').fillRect(0, 0, 120, 240);
        this.onmessage({ data: await canvas.convertToBlob() });
      }
    };
  });
  await page.goto(origin + '/#sessions');
  await page.getByRole('button', { name: 'Live Grid' }).click();
  return page;
}

async function active(page, ids) {
  await page.waitForFunction(expected => window.sockets.filter(s => !s.closed).map(s => s.id).sort().join('') === expected, ids);
}

// Keep a real bitmap in flight. The browser must discard it even when the
// source or page resumes before the old decoder returns.
async function delayPicture(page) {
  await page.evaluate(async () => {
    const decode = window.createImageBitmap;
    window.createImageBitmap = async data => {
      window.createImageBitmap = decode;
      window.pending = await decode(data);
      return new Promise(resolve => { window.finish = () => resolve(window.pending); });
    };
    await window.sockets[0].picture();
  });
  await page.waitForFunction(() => window.finish);
}

test('four visible previews, a fifth on demand, filters and leaving before a picture', async t => {
  const page = await grid(t, () => ({ json: { items: [1, 2, 3, 4, 5].map(feed) } }));
  await active(page, '1234');
  await page.getByText('Open Watch to preview').waitFor();
  await page.getByRole('button', { name: 'Watch Phone 5 on Studio' }).click();
  await active(page, '5');
  await page.keyboard.press('Escape');
  await active(page, '1234');
  await page.getByLabel('Filter shared platforms').selectOption('Android');
  await active(page, '5');
  await page.getByRole('searchbox', { name: 'Find a shared device or Mac' }).fill('missing');
  await page.getByText('No matching shared sessions.').waitFor();
  await active(page, '');
  await page.getByRole('searchbox', { name: 'Find a shared device or Mac' }).clear();
  await active(page, '5');
  await page.getByRole('button', { name: 'List', exact: true }).click();
  await active(page, '');
  assert.ok(await page.evaluate(() => window.sockets.every(s => s.onmessage === null)));
});

test('an offscreen tile stays paused and replacement grants start with a blank screen', async t => {
  let items = [1, 2, 3, 4, 5].map(feed);
  const page = await grid(t, () => ({ json: { items } }), { width: 1440, height: 450 });
  await active(page, '1234');
  await page.getByText('Preview paused').waitFor();
  assert.equal(await page.evaluate(() => window.sockets.length), 4);
  await page.evaluate(() => {
    const first = window.sockets[0];
    first.emit({ state: 'live' });
    window.late = first.onmessage;
  });
  items = [{ ...feed(1), id: feed(6).id }];
  await page.getByRole('button', { name: 'Refresh Sessions' }).click();
  await active(page, '6');
  await page.evaluate(async () => {
    const canvas = new OffscreenCanvas(120, 240);
    canvas.getContext('2d').fillRect(0, 0, 120, 240);
    window.late({ data: JSON.stringify({ state: 'live' }) });
    window.late({ data: await canvas.convertToBlob() });
    window.sockets.at(-1).emit({ state: 'full' });
  });
  await active(page, '');
  await page.getByText('Viewer limit reached', { exact: true }).first().waitFor();
  assert.equal(await page.locator('canvas').evaluate(canvas => canvas.width), 1);
});

test('a shared preview marks a stall and keeps activity separate from private exports', async t => {
  const page = await grid(t, () => ({ json: { items: [feed(1)] } }));
  await active(page, '1');
  await page.getByRole('button', { name: 'Watch Phone 1 on Studio' }).click();
  await page.evaluate(async () => {
    const socket = window.sockets[0];
    socket.emit({ state: 'live' });
    await socket.picture();
  });
  await page.waitForFunction(() => document.querySelector('canvas')?.width > 1);
  const marked = await page.evaluate(() => {
    const socket = window.sockets[0];
    const canvas = document.querySelector('canvas');
    const pixels = () => canvas.getContext('2d').getImageData(0, 0, canvas.width, canvas.height).data;
    const before = pixels();
    const step = { flow: 1, step: 1, action: 'tap', point: [0.5, 0.5] };
    socket.emit({ ...step, status: 'running' });
    socket.emit({ ...step, status: 'failed', verification: { name: 'Private' }, result: { yaml: 'Private' } });
    return pixels().some((value, i) => value !== before[i]);
  });
  assert.ok(marked);
  const timeline = page.getByRole('region', { name: 'Agent Activity' });
  await timeline.getByText('Failed', { exact: true }).first().waitFor();
  assert.doesNotMatch(await timeline.innerText(), /Private|YAML|Download/);
  await delayPicture(page);
  await page.evaluate(() => window.sockets[0].emit({ state: 'stalled' }));
  await page.getByText('Waiting for updates', { exact: true }).first().waitFor();
  await page.evaluate(() => window.sockets[0].emit({ state: 'live' }));
  await page.evaluate(() => window.finish());
  await page.waitForFunction(() => window.pending.width === 0);
  await page.getByText('Waiting for a frame', { exact: true }).first().waitFor();
  await page.evaluate(() => window.sockets[0].picture());
  await page.getByText('Waiting for a frame', { exact: true }).first().waitFor({ state: 'hidden' });
  await page.evaluate(() => window.sockets[0].emit({ state: 'ended' }));
  await active(page, '');
  await page.getByText('Share ended', { exact: true }).first().waitFor();
  assert.equal(await timeline.count(), 0);
  assert.equal(await page.locator('canvas').evaluate(canvas => canvas.width), 1);
});

test('failure navigation follows the right attempt after a shorter retry and a recovery', async t => {
  const page = await grid(t, () => ({ json: { items: [feed(1)] } }));
  await active(page, '1');
  await page.getByRole('button', { name: 'Watch Phone 1 on Studio' }).click();
  await page.evaluate(() => {
    const socket = window.sockets[0];
    socket.emit({ state: 'live' });
    const send = (step, status) => socket.emit({ flow: 1, step, action: step === 1 ? 'turn_on' : 'tap', status });
    for (const attempt of [['passed', 'failed'], ['failed'], ['passed', 'passed']]) {
      attempt.forEach((result, index) => {
        send(index + 1, 'running');
        send(index + 1, result);
      });
    }
  });
  const activity = page.getByRole('region', { name: 'Agent Activity' });
  await activity.getByText('Flow 1 · Attempt 3', { exact: true }).waitFor();
  const failure = () => activity.locator('[data-status="failed"]:focus').evaluate(row => [
    row.closest('details').querySelector('summary').textContent, row.dataset.step,
  ]);
  await activity.getByRole('button', { name: 'Jump to last failure' }).click();
  assert.deepEqual(await failure(), ['Flow 1 · Attempt 2', '1']);
  await page.keyboard.press('ArrowUp');
  assert.deepEqual(await failure(), ['Flow 1', '2']);
  await page.keyboard.press('ArrowDown');
  assert.deepEqual(await failure(), ['Flow 1 · Attempt 2', '1']);
});

test('a viewer joining at step 2 can still jump to its failure after a successful retry', async t => {
  const page = await grid(t, () => ({ json: { items: [feed(1)] } }));
  await active(page, '1');
  await page.getByRole('button', { name: 'Watch Phone 1 on Studio' }).click();
  await page.evaluate(() => {
    const socket = window.sockets[0];
    socket.emit({ state: 'live' });
    socket.emit({ flow: 1, step: 2, action: 'tap', status: 'failed' });
    for (const step of [1, 2]) {
      socket.emit({ flow: 1, step, action: 'tap', status: 'running' });
      socket.emit({ flow: 1, step, action: 'tap', status: 'passed' });
    }
  });
  const activity = page.getByRole('region', { name: 'Agent Activity' });
  await activity.getByText('Flow 1 · Attempt 2', { exact: true }).waitFor();
  await activity.getByRole('button', { name: 'Jump to last failure' }).click();
  const failed = activity.locator('[data-status="failed"]:focus');
  assert.equal(await failed.getAttribute('data-step'), '2');
  assert.equal(await failed.evaluate(row => row.closest('details').querySelector('summary').textContent), 'Flow 1');
});

test('a hidden grid drops a pending decode and checks access before resuming', async t => {
  let allowed = true;
  const page = await grid(t, () => allowed ? { json: { items: [feed(1)] } } : { status: 403 });
  await active(page, '1');
  await page.evaluate(() => window.sockets[0].emit({ state: 'live' }));
  await delayPicture(page);
  const hide = hidden => page.evaluate(value => {
    Object.defineProperty(document, 'hidden', { value, configurable: true });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
  await hide(true);
  await active(page, '');
  await page.evaluate(() => window.finish());
  await page.waitForFunction(() => window.pending.width === 0);
  allowed = false;
  await hide(false);
  await page.getByText('Sign in with a team account to view shared sessions.').waitFor();
  assert.equal(await page.locator('canvas').count(), 0);
  assert.equal(await page.evaluate(() => window.sockets.length), 1);
});
