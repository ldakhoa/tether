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

interface Answer { status: number; body?: unknown }

function accountPage(options: {
  path?: string;
  hash?: string;
  search?: string;
  answer: (method: string, body?: any) => Answer;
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
      const body = init?.body ? JSON.parse(init.body) : undefined;
      if (method === 'POST') posted.push(body);
      const { status, body: answer } = options.answer(method, body);
      return { ok: status >= 200 && status < 300, status, json: async () => answer };
    },
  });
  vm.runInContext(readFileSync(new URL('../../Core/crates/tether-hub/web/account.js', import.meta.url), 'utf8'), context);
  const settle = async () => { for (let turn = 0; turn < 10; turn++) await new Promise(resolve => setTimeout(resolve, 0)); };
  return { tabs, posted, replaced, settle, byId };
}

const member = (role: string) => ({
  profile: { id: 'a', name: 'Test Person', email: 'person@example.com', role, joined: 0 },
  workspace: 'Test Fleet', tokens: [], members: role === 'admin' ? [] : undefined,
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
  // One request, with no password: the hub answers a dead link first, and a live one never signs anyone up.
  assert.equal(page.posted.length, 1);
  assert.equal(page.posted[0].password, '');
  assert.equal(page.posted[0].action, 'accept');
});

test('a link that still works shows the form with the usual explanation', async () => {
  const page = accountPage({
    path: '/accept', hash: '#secret',
    answer: method => method === 'GET' ? { status: 200, body: { initialized: true } } : { status: 400, body: { error: 'Choose a longer password.' } },
  });
  await page.settle();
  assert.equal(page.byId('entry').hidden, false);
  assert.equal(page.byId('explanation').textContent, 'Choose a password with at least 8 characters.');
});

test('a link is not declared dead when the hub cannot be asked', async () => {
  let asked = 0;
  const page = accountPage({
    path: '/accept', hash: '#secret',
    answer: method => {
      if (method === 'GET') return { status: 200, body: { initialized: true } };
      asked++;
      throw new TypeError('Failed to fetch');
    },
  });
  await page.settle();
  assert.equal(asked, 1);
  assert.equal(page.byId('entry').hidden, false);
  assert.equal(page.byId('explanation').textContent, 'Choose a password with at least 8 characters.');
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
