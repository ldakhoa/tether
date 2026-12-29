// The account page's script, run against a stand-in page: what it tells a person who opens a link
// that no longer works, and a person who opens a settings tab their role does not include.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

type Node = Record<string, any>;

/** A node that accepts any property or call, with the plain values the script reads back. */
function node(own: Node = {}): Node {
  const store: Node = { textContent: '', hidden: false, value: '', ...own };
  return new Proxy(function () {}, {
    get(_, key) {
      if (key === Symbol.iterator) return function* () {};
      if (key === 'then') return undefined;
      if (typeof key === 'symbol') return undefined;
      if (!(key in store)) store[key] = node();
      return store[key];
    },
    set(_, key, value) {
      store[key as string] = value;
      return true;
    },
    apply: () => node(),
  }) as Node;
}

interface Answer { status: number; body?: unknown; retryAfter?: number }

function accountPage(options: {
  path?: string;
  hash?: string;
  search?: string;
  answer: (method: string, body?: any, url?: string) => Answer;
}) {
  const nodes = new Map<string, Node>();
  const tabs = Object.fromEntries(
    [['profile', 'Profile'], ['tokens', 'Tokens'], ['team', 'Team'], ['defaults', 'Defaults'], ['hooks', 'Webhooks']]
      .map(([name, label]) => [name, node({ hash: `#${name}`, textContent: label, hidden: false, hasAttribute: () => false })]),
  );
  nodes.set('tabs', node({
    querySelectorAll: () => Object.values(tabs),
    querySelector: (selector: string) => tabs[selector.slice(8, -2)] ?? node(),
  }));
  const byId = (id: string) => nodes.get(id) ?? nodes.set(id, node()).get(id)!;
  const posted: any[] = [];
  const paths: string[] = [];
  const replaced: string[] = [];
  const location = {
    pathname: options.path ?? '/account', hash: options.hash ?? '', search: options.search ?? '', origin: 'https://fleet.example.com',
    replace: (address: string) => { replaced.push(address); },
  };
  const context = vm.createContext({
    document: { getElementById: (id: string) => byId(id) },
    location,
    URL,
    URLSearchParams,
    history: { replaceState() {} },
    addEventListener() {},
    Option: class {},
    FormData: class { entries() { return [][Symbol.iterator](); } [Symbol.iterator]() { return [][Symbol.iterator](); } },
    fetch: async (_address: string, init?: { method?: string; body?: string }) => {
      const method = init?.method ?? 'GET';
      const body = typeof init?.body === 'string' ? JSON.parse(init.body) : init?.body;
      if (method === 'POST') { posted.push(body); paths.push(_address); }
      const { status, body: answer, retryAfter } = options.answer(method, body, _address);
      return { ok: status >= 200 && status < 300, status, headers: { get: () => retryAfter }, json: async () => answer };
    },
  });
  vm.runInContext(readFileSync(new URL('../../Core/crates/tether-hub/web/account.js', import.meta.url), 'utf8'), context);
  const settle = async () => { for (let turn = 0; turn < 10; turn++) await new Promise(resolve => setTimeout(resolve, 0)); };
  const settings = (features = {}) => {
    let model: Node = {};
    context.connectSettingsDashboard((next: Node) => { model = next; }, features);
    return model;
  };
  return { tabs, posted, paths, replaced, settle, byId, settings };
}

const member = (role: string) => ({
  profile: { id: 'a', name: 'Test Person', email: 'person@example.com', role, joined: 0 },
  workspace: 'Test Fleet', tokens: [], members: role === 'admin' ? [] : undefined,
});

test('sending an invitation requires a configured admin and a fresh opt-in for each link', async () => {
  for (const [role, enabled] of [['qa', true], ['admin', false], ['admin', true]] as const) {
    const allowed = enabled && role === 'admin';
    const page = accountPage({ hash: '#team', answer: method => ({ status: 200, body: method === 'GET'
      ? { ...member(role), email_delivery: enabled }
      : { delivery: 'accepted', expires: 1800000000 } }) });
    await page.settle();
    const toggle = page.byId('invite-email-link');
    const invite = () => page.byId('invite-form').onsubmit({ preventDefault() {} });
    assert.equal(page.byId('invite-delivery').hidden, !allowed);
    assert.equal(toggle.checked, false);
    toggle.checked = true;
    await invite();
    assert.deepEqual(page.posted, [{ action: 'invite', ...(allowed && { email_link: true }) }]);
    if (allowed) {
      assert.match(page.byId('message').textContent, /accepted/i);
      assert.equal(page.byId('secret-value').value, '');
      assert.equal(toggle.checked, false);
      await invite();
      assert.deepEqual(page.posted[1], { action: 'invite' });
    }
  }
});

test('only a reset can mail an existing member and uncertain delivery never retries', async () => {
  const teammate = { ...member('qa').profile, id: 'b' };
  const page = accountPage({ hash: '#team', answer: method => ({ status: 200, body: method === 'GET'
    ? { ...member('admin'), members: [teammate], email_delivery: true }
    : { delivery: 'unconfirmed', link: '/reset#example', expires: 1800000000 } }) });
  page.settings({ members: true });
  await page.settle();
  const [person] = page.settings({ members: true }).members;
  assert.equal(person.emailDelivery, true);
  await person.change(node(), 'reset', undefined, true);
  assert.match(page.byId('secret-hint').textContent, /may already/i);
  assert.equal(page.byId('secret-value').value, 'https://fleet.example.com/reset#example');
  await page.settle();
  assert.deepEqual(page.posted, [{ action: 'reset', id: 'b', email_link: true }]);
  await person.change(node(), 'role', 'developer', true);
  assert.deepEqual(page.posted[1], { action: 'role', id: 'b', role: 'developer' });
});

test('team changes show the server explanation by the member, even when refreshing the roster removes them', async () => {
  for (const action of ['role', 'remove']) {
    const teammate = { ...member('qa').profile, id: 'b' };
    const admin = member('admin');
    let reads = 0;
    const page = accountPage({ hash: '#team', answer: method => method === 'GET'
      ? { status: 200, body: { ...admin, members: ++reads === 1 ? [admin.profile, teammate] : [admin.profile] } }
      : { status: 409, body: { error: 'The team has already changed.' } } });
    page.settings({ members: true });
    await page.settle();
    const [, person] = page.settings({ members: true }).members;
    const failures: string[] = [];
    assert.equal(await person.change(node(), action, 'developer', false, (text: string) => failures.push(text)), false);
    assert.deepEqual(failures, ['The team has already changed.']);
    assert.equal(page.settings({ members: true }).members.length, 1);
    assert.equal(page.posted.length, 1);
    assert.equal(reads, 2);
  }
});

test('failed automatic capture leaves the switch off and reports the error next to it', async () => {
  const page = accountPage({ hash: '#profile', answer: method => method === 'GET'
    ? { status: 200, body: { ...member('qa'), member_id: 'a', manual_capture: false } }
    : { status: 403, body: { error: 'Capture is unavailable.' } } });
  const toggle = page.byId('capture-toggle');
  toggle.setAttribute = (name: string, value: string) => { toggle[name] = value; };
  await page.settle();
  assert.equal(await toggle.onclick(), false);
  assert.equal(toggle['aria-checked'], 'false');
  assert.equal(page.byId('capture-feedback').textContent, 'Capture is unavailable.');
  assert.deepEqual(page.posted, [{ action: 'manual_capture', member: 'a', enabled: true }]);
});

test('the account menu keeps the signed-in name separate from the saved workspace and page titles', async () => {
  const page = accountPage({ answer: () => ({ status: 200, body: member('admin') }) });
  await page.settle();
  page.byId('workspace-form').elements.name.value = 'Unsaved edit';
  const model = page.settings();
  assert.equal(model.title, 'Settings');
  assert.equal(model.member, 'Test Person');
  assert.equal(model.workspace, 'Test Fleet');
  assert.equal(model.role, 'Admin');
  assert.deepEqual(page.posted, []);
});

test('Team and the account menu keep the last accepted workspace logo through refusals and reloads', async () => {
  let logo: string | null = null;
  let uploads = 0;
  function open() {
    return accountPage({ hash: '#team', answer(method, body, url) {
      if (method === 'GET') return { status: 200, body: { ...member('admin'), logo } };
      if (url === '/api/account/logo') {
        uploads++;
        if (body.invalid) return { status: 400, body: { error: 'Choose a complete PNG or JPEG image.' } };
        logo = '/api/account/logo/' + uploads;
      } else {
        assert.equal(body.action, 'remove_logo');
        logo = null;
      }
      return { status: 200, body: { logo } };
    } });
  }
  let page = open();
  const check = (expected: string | null) => {
    assert.equal(page.byId('logo-preview').src, expected ?? '/fleet-icon.png');
    assert.equal(page.byId('remove-logo').hidden, !expected);
    assert.equal(page.settings().logo, expected);
    assert.equal(page.settings().workspace, 'Test Fleet');
  };
  const choose = async (type: string, size: number, invalid = false) => {
    const input = page.byId('logo-file');
    input.files = [{ type, size, invalid }];
    input.value = 'sample';
    await input.onchange();
    assert.equal(input.value, '');
  };
  await page.settle();
  check(null);
  const limit = 2 * 1024 * 1024;
  await choose('image/png', limit);
  check('/api/account/logo/1');
  for (const type of ['image/png', 'image/jpeg']) {
    await choose(type, limit + 1);
    assert.match(page.byId('message').textContent, /up to 2 MB/);
    check('/api/account/logo/1');
  }
  await choose('image/svg+xml', 1);
  await choose('image/jpeg', 0);
  assert.equal(uploads, 1);
  await choose('image/jpeg', 100, true);
  assert.match(page.byId('message').textContent, /complete PNG or JPEG/);
  check('/api/account/logo/1');
  page = open();
  await page.settle();
  check('/api/account/logo/1');
  await choose('image/jpeg', limit);
  check('/api/account/logo/3');
  page = open();
  await page.settle();
  check('/api/account/logo/3');
  await page.byId('remove-logo').onclick();
  check(null);
});

test('a link that is used up or expired says so before the form, and the check uses nothing up', async () => {
  const page = accountPage({
    path: '/accept', hash: '#secret',
    answer: (method, body) => method === 'GET' ? { status: 200, body: { initialized: true } }
      : { status: 403, body: { error: 'This link has expired. Ask your administrator for a new one.' } },
  });
  await page.settle();
  assert.equal(page.byId('entry').hidden, true);
  assert.equal(page.byId('explanation').textContent, 'This link has expired. Ask your administrator for a new one.');
  assert.deepEqual(page.paths, ['/api/account/check-link']);
  assert.deepEqual(page.posted, [{ secret: 'secret', reset: false }]);
});

test('a live account invitation names the workspace and role while a reset names neither', async () => {
  for (const reset of [false, true]) {
    const page = accountPage({
      path: reset ? '/reset' : '/accept', hash: '#secret',
      answer: method => method === 'GET' ? { status: 200, body: { initialized: true } }
        : { status: 200, body: { valid: true, workspace: 'Tundra', role: 'qa' } },
    });
    await page.settle();
    assert.equal(page.byId('entry').hidden, false);
    assert.equal(page.byId('explanation').textContent,
      (reset ? '' : 'Join Tundra as QA. ') + 'Choose a password with at least 8 characters.');
    assert.deepEqual(page.paths, ['/api/account/check-link']);
    assert.deepEqual(page.posted, [{ secret: 'secret', reset }]);
  }
});

test('a link is not declared dead when the hub cannot be asked', async () => {
  let asked = 0;
  const page = accountPage({
    path: '/accept', hash: '#secret',
    answer: method => {
      if (method === 'GET') return { status: 200, body: { initialized: true } };
      if (++asked === 1) throw new TypeError('Failed to fetch');
      return { status: 200, body: { valid: true, workspace: '', role: 'viewer' } };
    },
  });
  await page.settle();
  assert.equal(asked, 1);
  assert.equal(page.byId('entry').hidden, false);
  assert.match(page.byId('explanation').textContent, /^Could not check this link/);
  const retry = page.byId('check-link-again');
  assert.equal(retry.hidden, false);
  await retry.onclick();
  assert.equal(retry.hidden, true);
  assert.match(page.byId('explanation').textContent, /^Join this fleet as Viewer/);
});

test('a link with nothing after the address is not checked', async () => {
  const page = accountPage({ path: '/accept', hash: '', answer: () => ({ status: 200, body: { initialized: true } }) });
  await page.settle();
  assert.equal(page.posted.length, 0);
  assert.equal(page.byId('entry').hidden, true);
  assert.equal(page.byId('explanation').textContent, 'Open the complete link your administrator sent you.');
});

test('a Viewer who opens an administrator tab is told why they see Profile instead', async () => {
  const page = accountPage({ hash: '#team', answer: () => ({ status: 200, body: member('viewer') }) });
  await page.settle();
  assert.equal(
    page.byId('message').textContent,
    'Team is only for administrators. Your role is Viewer. Showing Profile instead.',
  );
  assert.equal(page.tabs.team.hidden, true);
});

test('a Viewer is told webhooks are not theirs, and an administrator is told nothing on their own tabs', async () => {
  const viewer = accountPage({ hash: '#hooks', answer: () => ({ status: 200, body: member('viewer') }) });
  await viewer.settle();
  assert.match(viewer.byId('message').textContent, /^Webhooks are not available to Viewers\. Your role is Viewer\./);
  const admin = accountPage({ hash: '#team', answer: () => ({ status: 200, body: member('admin') }) });
  await admin.settle();
  assert.equal(admin.byId('message').textContent, '');
});

test('the page says it is loading until the account answers', async () => {
  const page = accountPage({ hash: '', answer: () => ({ status: 200, body: member('qa') }) });
  assert.equal(page.byId('loading').hidden, false);
  await page.settle();
  assert.equal(page.byId('loading').hidden, true);
});

/** Signs in on the account page opened at `search`, and returns where the page sent the person. */
async function signInAt(search: string, path = '/account') {
  const page = accountPage({
    path, search,
    answer: (method, body) => method === 'GET' ? { status: 200, body: { initialized: true } } : { status: 200, body: { ok: Boolean(body) } },
  });
  await page.settle();
  await page.byId('entry').onsubmit({ preventDefault() {} });
  await page.settle();
  assert.equal(page.posted.at(-1)?.action ?? 'sign_in', 'sign_in');
  assert.equal(page.replaced.length, 1, 'the page goes somewhere once');
  return page.replaced[0];
}

test('signing in returns to the page the person was sent from, and to Builds when there is none', async () => {
  assert.equal(await signInAt(''), '/#builds');
  assert.equal(await signInAt('?next=%2F'), '/', 'the Devices page, when that is what was asked for');
  assert.equal(await signInAt('?next=%2Fh%2Fstudio-mac%2F%3Fdevice%3DA'), '/h/studio-mac/?device=A');
  assert.equal(await signInAt('?next=%2F%23sessions%2Fid-1'), '/#sessions/id-1');
});

test('signing in never leaves the hub, whatever address it was asked to return to', async () => {
  for (const next of [
    '//example.com', '//example.com/path', 'https://example.com', 'https://example.com/', 'example.com', '/\\example.com', '\\\\example.com',
    '/\\/example.com', '/\t/example.com', '/.//example.com', 'javascript:alert(1)', 'data:text/html,x', '', '/\n/example.com',
  ]) {
    assert.equal(await signInAt(`?next=${encodeURIComponent(next)}`), '/#builds', JSON.stringify(next));
  }
  // The sign-in pages themselves are no place to come back to.
  for (const next of ['/account', '/accept#secret', '/reset', '/setup', '/join']) {
    assert.equal(await signInAt(`?next=${encodeURIComponent(next)}`), '/#builds', next);
  }
});

test('administrator token creation uses the dedicated route, keeps the secret in the dialog and never retries', async () => {
  for (const status of [200, 409]) {
    const page = accountPage({ hash: '#tokens', answer: method => method === 'GET'
      ? { status: 200, body: member('admin') }
      : { status, body: status === 200 ? { token: 'one-time-value' } : { error: 'Administrator tokens are off.' } } });
    page.settings({ tokens: true });
    await page.settle();
    const { tokens } = page.settings({ tokens: true });
    assert.equal(await tokens.create(node(), { administrator: true, name: 'Test', days: 7 }), status === 200);
    assert.deepEqual(page.paths, ['/api/v1/admin/tokens']);
    assert.deepEqual(page.posted, [{ name: 'Test', days: 7 }]);
    assert.equal(page.byId('secret-value').value, status === 200 ? 'one-time-value' : '');
    if (status === 200) assert.equal(page.byId('secret-value').type, 'password', 'covered until asked for');
    if (status === 409) assert.match(page.byId('message').textContent, /Administrator tokens are off/);
  }
});

const loginOptions = { enabled: true, kinds: ['view', 'device'], pools: ['Studio'], max_days: 365 };
const command = { client: 'Terminal', address: '192.0.2.10', asked: 1800000000, expires: 1800000600 };
const event = { preventDefault() {} };

test('a terminal request must be typed and checked, and a changed code invalidates the review', async () => {
  const page = accountPage({ path: '/cli-login', hash: '#BCDF-GHJK', search: '?user_code=BCDF-GHJK',
    answer: (method, body, url) => ({ status: 200, body: url?.split('?')[0] === '/api/account' ? member('admin')
      : !body ? loginOptions : { ...command, ungranted: true } }) });
  await page.settle();
  const { byId } = page;
  assert.equal(byId('title').textContent, 'Command-line sign-in');
  assert.equal(byId('terminal-heading').hidden, true);
  assert.equal(byId('terminal-input').value, '');
  assert.deepEqual(page.posted, []);
  byId('terminal-input').value = 'BCDF-GHJK';
  await byId('terminal-code').onsubmit(event);
  assert.equal(byId('terminal-review').hidden, false);
  assert.equal(byId('terminal-client').textContent, command.client);
  assert.equal(byId('terminal-address').textContent, command.address);
  assert.equal(byId('terminal-asked').textContent, new Date(command.asked * 1000).toLocaleString());
  assert.equal(byId('terminal-expires').textContent, new Date(command.expires * 1000).toLocaleString());
  byId('terminal-input').value = 'GHJK-BCDF';
  await byId('terminal-approve').onclick();
  assert.deepEqual(page.posted, [{ action: 'look', user_code: 'BCDF-GHJK' }]);
  byId('terminal-input').oninput();
  assert.equal(byId('terminal-review').hidden, true);
  for (const field of ['client', 'address', 'asked', 'expires']) assert.equal(byId('terminal-' + field).textContent, '');
  await byId('terminal-code').onsubmit(event);
  byId('terminal-kind').value = 'device';
  byId('terminal-kind').onchange();
  byId('terminal-pool').value = 'Studio';
  await byId('terminal-approve').onclick();
  await byId('terminal-approve').onclick();
  assert.equal(page.posted.length, 3);
  assert.deepEqual(page.posted.at(-1), { action: 'approve', user_code: 'GHJK-BCDF', kind: 'device',
    name: 'Terminal', days: 30, pool: 'Studio' });
  assert.match(byId('terminal-status').textContent, /must add the token/);
  assert.equal(byId('terminal-input').value, '');
});

test('a member can deny without entering token details and an uncertain answer is never replayed', async () => {
  let signed = false;
  const page = accountPage({ path: '/cli-login', answer: (method, body, url) => {
    if (body?.action === 'sign_in') { signed = true; return { status: 200, body: {} }; }
    if (url?.split('?')[0] === '/api/account') return { status: 200, body: signed ? member('viewer') : { initialized: true } };
    if (body?.action === 'deny') throw Error('Connection lost.');
    return { status: 200, body: body ? command : { ...loginOptions, kinds: ['view'] } };
  } });
  await page.settle();
  const { byId } = page;
  assert.equal(byId('terminal-heading').hidden, false);
  byId('terminal-input').value = 'BCDF-GHJK';
  await byId('entry').onsubmit(event);
  assert.equal(byId('terminal-heading').hidden, true);
  assert.equal(byId('terminal-input').value, 'BCDF-GHJK');
  assert.deepEqual(page.replaced, []);
  await byId('terminal-code').onsubmit(event);
  assert.equal(byId('terminal-pool-label').hidden, true);
  await byId('terminal-deny').onclick();
  await byId('terminal-deny').onclick();
  assert.deepEqual(page.posted, [{ action: 'sign_in' }, { action: 'look', user_code: 'BCDF-GHJK' },
    { action: 'deny', user_code: 'BCDF-GHJK' }]);
  assert.match(byId('terminal-status').textContent, /Check your terminal/);
});

test('terminal sign-in explains off, wrong code, refusal and retry time', async () => {
  for (const status of [200, 403, 404, 429]) {
    const page = accountPage({ path: '/cli-login', answer: (method, body, url) => body
      ? { status, body: { error: 'Request refused.' }, retryAfter: 15 }
      : { status: 200, body: url?.split('?')[0] === '/api/account' ? member('qa') : { ...loginOptions, enabled: status !== 200 } } });
    await page.settle();
    if (status !== 200) {
      page.byId('terminal-input').value = 'BCDF-GHJK';
      await page.byId('terminal-code').onsubmit(event);
    }
    assert.match(page.byId('terminal-status').textContent, status === 200 ? /is off/ : status === 429 ? /15 seconds/ : /Request refused/);
    assert.equal(page.posted.length, status === 200 ? 0 : 1);
  }
});

const pending = { email: 'new@example.com', expires: 1800000000, confirm: 'email' };

test('confirming an email link takes a deliberate click while signed in and never uses the query string', async () => {
  for (const hash of ['', '#single-use']) {
    const page = accountPage({ path: '/confirm-email', hash, search: '?secret=ignored',
      answer: method => method === 'GET' ? { status: 200, body: { ...member('qa'), email_change: pending } }
        : { status: 200, body: { email: pending.email } } });
    await page.settle();
    const apply = page.byId('address-apply');
    assert.equal(apply.hidden, !hash);
    assert.deepEqual(page.posted, []);
    apply.disabled = false;
    await apply.onclick();
    await apply.onclick();
    assert.deepEqual(page.posted, hash ? [{ action: 'confirm_email', secret: 'single-use' }] : []);
    assert.equal(apply.hidden, true);
  }
});

test('email changes show the pending address and can be withdrawn without storing a password', async () => {
  let change;
  const page = accountPage({ hash: '#profile', answer: (method, body) => {
    if (method === 'GET') return { status: 200, body: { ...member('qa'), email_change: change } };
    change = body.action === 'change_email' ? pending : undefined;
    return { status: 200, body: change ?? {} };
  } });
  page.settings({ profile: true });
  await page.settle();
  const profile = () => page.settings({ profile: true }).profile;
  assert.match(await profile().save({ action: 'change_email', email: pending.email, current: 'example' }), /new mailbox/);
  assert.equal(profile().pendingAddress.email, pending.email);
  assert.equal(profile().current, undefined);
  assert.match(await profile().save({ action: 'cancel_email_change' }), /cancelled/);
  assert.equal(profile().pendingAddress, undefined);
});

test('a password change says how many tokens of the member still work', async () => {
  for (const [reply, said] of [
    [{ admin_tokens_ended: 0, tokens_kept: 0 }, /^Password changed\.$/],
    [{ admin_tokens_ended: 2, tokens_kept: 1 }, /^Password changed\. 2 administrator tokens ended\. 1 token of yours still works: revoke it under Tokens/],
    [{ admin_tokens_ended: 1, tokens_kept: 3 }, /^Password changed\. 1 administrator token ended\. 3 tokens of yours still work: under Tokens, revoke any/],
  ] as const) {
    const page = accountPage({ hash: '#profile', answer: method => ({ status: 200, body: method === 'GET' ? member('qa') : reply }) });
    page.settings({ profile: true });
    await page.settle();
    const change = { action: 'password', current: 'example', password: 'another example' };
    assert.match(await page.settings({ profile: true }).profile.save(change), said);
    assert.deepEqual(page.posted, [change]);
  }
});

test('only team administrators see email requests and a refused decision is never resubmitted', async () => {
  for (const role of ['viewer', 'admin']) {
    const page = accountPage({ hash: '#team', answer: method => method === 'GET'
      ? { status: 200, body: { ...member(role), email_changes: [{ id: 'request', person: 'b' }] } }
      : { status: 400, body: { error: 'This request has expired.' } } });
    page.settings({ members: true });
    await page.settle();
    const review = page.settings({ members: true }).addressReview;
    if (role === 'viewer') { assert.equal(review, null); continue; }
    assert.equal(review.items[0].id, 'request');
    await assert.rejects(review.save({ action: 'approve_email_change', id: 'request' }), /expired/);
    assert.deepEqual(page.posted, [{ action: 'approve_email_change', id: 'request' }]);
  }
});

test('company sign-in clears the sign-out mark before following a configured sign-in page', async () => {
  for (const signInUrl of ['https://login.example.com/start', 'data:text/plain,x', 'http://example.com/', 'https://user@example.com/']) {
    const page = accountPage({ answer: method => method === 'GET'
      ? { status: 200, body: { initialized: true, signInUrl } }
      : { status: 200, body: { signedIn: false } } });
    await page.settle();
    assert.equal(page.posted.length, 0);
    await page.byId('company-sign-in').onclick();
    assert.deepEqual(page.paths, ['/api/account/sign-in-proxy']);
    assert.deepEqual(page.posted, [{ action: 'sign_in' }]);
    assert.deepEqual(page.replaced, signInUrl === 'https://login.example.com/start' ? [signInUrl] : []);
  }
});

test('a company refusal explains how to link the account, and a successful sign-in returns locally', async () => {
  for (const signedIn of [false, true]) {
    const page = accountPage({ search: '?next=%2F%23sessions', answer: method => method === 'GET'
      ? { status: 200, body: { initialized: true, signInUrl: 'https://login.example.com/start' } }
      : { status: 200, body: { signedIn, reason: signedIn ? undefined : 'needs_link' } } });
    await page.settle();
    await page.byId('company-sign-in').onclick();
    assert.deepEqual(page.replaced, signedIn ? ['/#sessions'] : []);
    if (!signedIn) assert.match(page.byId('message').textContent, /link your company account/);
  }
});

test('a picture uses a separate upload and can be removed, and a refusal keeps the previous one', async () => {
  const picture = '/api/v1/people/a/picture/first';
  const calls = [];
  let path = null;
  const page = accountPage({ hash: '#profile', answer: (method, body, url) => {
    if (method === 'GET') return { status: 200, body: { ...member('qa'), profile: { ...member('qa').profile, picture: path } } };
    calls.push([url, method]);
    if (body?.size === 0) return { status: 400, body: { error: 'Invalid picture.' } };
    path = body ? picture : null;
    return { status: 200, body: { picture: path } };
  } });
  page.settings({ profile: true });
  await page.settle();
  const profile = () => page.settings({ profile: true }).profile;
  await profile().save({ action: 'picture', file: { type: 'image/png', size: 12 } });
  assert.equal(profile().picture, picture);
  await assert.rejects(profile().save({ action: 'picture', file: { type: 'image/png', size: 0 } }), /Invalid picture/);
  assert.equal(profile().picture, picture);
  await profile().save({ action: 'picture', file: null });
  assert.equal(profile().picture, null);
  assert.deepEqual(calls, ['PUT', 'PUT', 'DELETE'].map(method => ['/api/v1/profile/picture', method]));
});
