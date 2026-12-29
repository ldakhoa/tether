// Opt-in. Install Fleet/Web's locked dependencies and put Playwright on NODE_PATH.
// From the repository root, run Scripts/heavy.sh node --test Fleet/Tests/browser/rollout-status.test.mjs
// with CHROME set to the local Chromium executable if needed. No hub or installer is used.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { after, before, test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

const { chromium } = createRequire(import.meta.url)('playwright');
const web = new URL('../../Web/', import.meta.url);
const vite = createRequire(new URL('package.json', web)).resolve('vite');
const { createServer } = await import(pathToFileURL(vite));
const report = JSON.parse(readFileSync(new URL('../fixtures/rollout-status.json', import.meta.url), 'utf8'));
const worker = report.machines[0];
let browser, server;

before(async () => {
  server = await createServer({
    root: fileURLToPath(web), logLevel: 'error', server: { host: '127.0.0.1', port: 0 },
  });
  await server.listen();
  browser = await chromium.launch({ executablePath: process.env.CHROME });
});
after(async () => {
  await browser?.close();
  await server?.close();
});

async function preview(t, width) {
  const page = await browser.newPage({ viewport: { width, height: 900 }, hasTouch: width < 600, isMobile: width < 600 });
  page.setDefaultTimeout(8000);
  const origin = new URL(server.resolvedUrls.local[0]).origin;
  const errors = [];
  let loading = true;
  page.on('pageerror', error => errors.push(error.message));
  page.on('websocket', () => errors.push('Unexpected socket'));
  await page.route('**/*', route => {
    const request = route.request();
    const url = new URL(request.url());
    if (loading && request.method() === 'GET' && url.origin === origin && !url.pathname.startsWith('/api/')) {
      return route.continue();
    }
    errors.push('Unexpected request');
    return route.abort();
  });
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  await page.goto(origin + '/rollout.html');
  await page.getByText('Simulation', { exact: true }).waitFor();
  loading = false;
  assert.deepEqual(await page.getByRole('button').allTextContents(), ['Open JSON file', 'Read report']);
  return page;
}

async function paste(page, value) {
  await page.getByRole('textbox').fill(JSON.stringify(value));
  await page.getByRole('button', { name: 'Read report' }).click();
}

async function open(page, text, name = 'report.json') {
  const dialog = page.waitForEvent('filechooser');
  await page.getByRole('button', { name: 'Open JSON file' }).click();
  await (await dialog).setFiles({ name, mimeType: 'application/json', buffer: Buffer.from(text) });
}

async function fits(page) {
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  // Check actual text bounds. Fleet buttons draw a border outside their content box.
  assert.deepEqual(await page.evaluate(() => [...document.querySelectorAll('h1, h2, h3, dt, dd, p, button, a')]
    .filter(node => !node.classList.contains('sr-only')).filter(node => {
      const text = document.createRange();
      text.selectNodeContents(node);
      const bounds = text.getBoundingClientRect(), box = node.getBoundingClientRect();
      return bounds.right > box.right + 1 || bounds.left < box.left - 1
        || parseFloat(getComputedStyle(node).fontSize) < 13;
    }).map(node => node.tagName)), []);
}

test('desktop keyboard reads the CLI report and drops the old view as soon as input changes', async t => {
  const page = await preview(t, 1280);
  for (const control of ['Open JSON file', 'Paste a CLI report', 'Read report']) {
    await page.keyboard.press('Tab');
    const focused = page.getByLabel(control, { exact: true }).or(page.getByRole('button', { name: control }));
    assert.ok(await focused.evaluate(node => node === document.activeElement && node.matches(':focus-visible')));
    if (control === 'Paste a CLI report') await focused.fill(JSON.stringify(report));
  }
  await page.keyboard.press('Enter');
  await page.getByRole('heading', { name: 'Target 1.2.0' }).waitFor();
  assert.equal(await page.getByRole('progressbar').getAttribute('value'), '0');
  assert.ok(await page.getByText('300 of 600 healthy seconds').isVisible());
  assert.ok(await page.getByText('Machine 1 · Worker · Pilot').isVisible());
  await fits(page);
  await page.getByRole('textbox').fill('private sample');
  assert.equal(await page.getByRole('progressbar').count(), 0);
  await page.getByRole('button', { name: 'Read report' }).click();
  await page.getByRole('alert').waitFor();
  assert.equal(await page.getByRole('textbox').inputValue(), '');
  assert.doesNotMatch(await page.locator('body').innerText(), /private sample|Target 1\.2\.0/);
});

test('phone file import shows the stop, prior version and distinct recovery for each machine', async t => {
  const page = await preview(t, 390);
  const stopped = { ...report, state: 'stopped', machines: [
    { ...worker, phase: 'verified', healthSeconds: 600 },
    { ...worker, slot: 2, role: 'hub_and_workers', prior: '999999.999999.999999', observed: null,
      phase: 'stopped', incident: 'operator_stop', operatorStopped: true, downgradeApproved: true },
    { ...worker, slot: 3, phase: 'quarantined', incident: 'health', rollback: 'failed', observed: null },
    { ...worker, slot: 4, phase: 'restored', incident: 'health', rollback: 'returned',
      migration: 'restored', observed: worker.prior },
  ] };
  await open(page, JSON.stringify(stopped));
  await page.getByText('1 of 4 verified').waitFor();
  const rows = page.getByRole('listitem');
  assert.match(await rows.nth(1).innerText(), /Machine 2 · Hub and workers.*999999\.999999\.999999.*Unknown.*Yes.*Leave the service stopped/s);
  assert.equal(await rows.nth(1).getByText(/Leave the service stopped/).count(), 1);
  assert.match(await rows.nth(2).innerText(), /Quarantined.*Health check failed.*Rollback failed.*isolated.*verified backup/s);
  assert.match(await rows.nth(3).innerText(), /Restored.*Health check failed.*prior version works/s);
  await fits(page);
  assert.deepEqual(await page.evaluate(() => [...document.querySelectorAll('button, a')]
    .filter(node => node.offsetHeight < 44).map(node => [node.tagName, node.offsetHeight])), []);
  await page.getByRole('link', { name: /Machine 3 · Health check failed · Rollback failed/ }).tap();
  assert.ok(await rows.nth(2).evaluate(node => node === document.activeElement));
  await open(page, ' '.repeat(65537));
  await page.getByText(/Report too large/).waitFor();
  assert.equal(await rows.count(), 0);
  await open(page, JSON.stringify({ ...report, path: 'private sample' }), 'private sample.json');
  await page.getByText(/Couldn’t read/).waitFor();
  assert.doesNotMatch(await page.locator('body').innerText(), /private sample/);
});

test('recovery status preserves the stop, the original incident and the failed return', async t => {
  const page = await preview(t, 390);
  const machine = { ...worker, phase: 'quarantined', healthSeconds: 0, observed: null,
    operatorStopped: true, incident: 'health', rollback: 'failed' };
  const pending = { ...report, state: 'stopped', recoveryPending: true, machines: [machine] };
  await paste(page, pending);
  await page.getByText('Recovery pending.', { exact: true }).waitFor();
  assert.match(await page.getByRole('status').innerText(), /Stopped.*Recovery pending/);
  assert.match(await page.getByRole('region', { name: 'Rollout progress' }).innerText(),
    /Further updates are blocked.*Resuming this simulation checkpoint can only check and finish recovery/s);
  const card = page.getByRole('listitem');
  assert.match(await card.innerText(), /Leave the service stopped.*Health check failed.*Rollback failed.*verified backup/s);
  await fits(page);
  await paste(page, { ...pending, recoveryPending: false, machines: [{ ...machine, incident: 'rollback' }] });
  assert.equal(await page.getByText('Recovery pending.', { exact: true }).count(), 0);
  assert.equal(await card.getByText(/verified backup/).count(), 1);
  assert.equal(await card.getByText(/Leave the service stopped/).count(), 1);
  await paste(page, { ...pending, state: 'running' });
  await page.getByText(/Couldn’t read/).waitFor();
  assert.equal(await card.count(), 0);
});

test('a blocked downgrade shows the current version and required approval for the target', async t => {
  const page = await preview(t, 1280);
  const denied = { ...worker, prior: '1.3.0', observed: '1.3.0', phase: 'stopped',
    healthSeconds: 0, migration: 'none', rollback: 'unavailable', incident: 'downgrade' };
  await paste(page, { ...report, state: 'stopped', pilot: null, machines: [denied] });
  await page.getByRole('heading', { name: 'Target 1.2.0' }).waitFor();
  const card = page.getByRole('listitem');
  assert.match(await card.innerText(), /1\.3\.0.*1\.3\.0.*Downgrade approved.*No.*explicitly approve.*target version/s);
  assert.ok(await page.getByText('No pilot selected').isVisible());
  assert.equal(await page.getByRole('button').count(), 2);
  await fits(page);
});

test('a delayed file cannot overwrite newer input or take keyboard focus', async t => {
  const page = await preview(t, 390);
  await page.evaluate(() => {
    File.prototype.text = () => new Promise(resolve => { window.finishRead = resolve; });
  });
  await open(page, '{}');
  await page.getByText('Reading file…').waitFor();
  await paste(page, { ...report, state: 'paused', pilot: null });
  await page.getByText('Paused', { exact: true }).waitFor();
  await page.getByRole('textbox').focus();
  await page.evaluate(text => window.finishRead(text), JSON.stringify(report));
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  assert.ok(await page.getByText('No pilot selected').isVisible());
  assert.ok(await page.getByRole('textbox').evaluate(node => node === document.activeElement));
  await fits(page);
});

test('a fresh disabled report replaces even a full, completed rollout', async t => {
  const page = await preview(t, 390);
  await page.emulateMedia({ colorScheme: 'dark' });
  const machines = Array.from({ length: 64 }, (_, i) => ({
    ...worker, slot: i + 1, phase: 'verified', healthSeconds: i === 0 ? 600 : 0,
  }));
  await paste(page, { ...report, state: 'complete', machines });
  await page.getByText('64 of 64 verified').waitFor();
  assert.equal(await page.getByRole('listitem').count(), 64);
  await paste(page, { ...report, state: 'disabled', pilot: null, machines: [
    { ...worker, phase: 'pending', migration: 'none', rollback: 'unavailable', observed: null, healthSeconds: 0 },
  ] });
  await page.getByText('Disabled', { exact: true }).waitFor();
  assert.equal(await page.getByRole('listitem').count(), 1);
  assert.equal(await page.getByRole('progressbar').getAttribute('value'), '0');
  assert.ok(await page.getByText('No pilot selected').isVisible());
  assert.ok(await page.getByText('Unknown', { exact: true }).isVisible());
  await fits(page);
});
