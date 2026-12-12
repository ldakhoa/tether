// The fleet page: joins with an invite link, lists the Macs and their devices, and opens a
// device in the hub's copy of the browser page under /h/<id>/, asking that Mac for a pairing
// code first when this browser is not paired with it yet.
'use strict';

const message = document.getElementById('message');
const hostsView = document.getElementById('hosts');
const memberView = document.getElementById('member');
let busy = false;

function say(text) {
  message.textContent = text;
}

async function errorText(response, fallback) {
  try {
    const body = await response.json();
    if (typeof body.error === 'string') return body.error;
  } catch {
    // Not JSON: use the fallback.
  }
  return fallback;
}

function post(path, body) {
  return fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    cache: 'no-store',
  });
}

/** Joins with the secret in a /join#<secret> link; the secret is never sent in an address. */
async function joinFromLink() {
  if (location.pathname !== '/join') return;
  const secret = location.hash.slice(1);
  history.replaceState(null, '', '/');
  if (!secret) return;
  say('Joining…');
  const response = await post('/api/join', { secret });
  say(response.ok ? '' : await errorText(response, 'This invite link did not work.'));
}

/**
 * Whether this browser holds a pairing with the Mac whose page is at `base` and reports `hostId`.
 * The browser page files a pairing under its folder on the hub, then the host id the Mac states
 * (`HostConfig.storageKey` in the page's `transport.ts`). The two must agree: looked up any other
 * way, no pairing is ever found and every opening asks the Mac for a new code.
 */
function pairedWith(base, hostId) {
  try {
    const stored = JSON.parse(localStorage.getItem('tether.remote.v1') || 'null');
    return Boolean(stored && stored.hosts && Object.hasOwn(stored.hosts, `${base}${hostId}`));
  } catch {
    return false;
  }
}

function browserName() {
  const agent = navigator.userAgent;
  const browser = /Edg\//.test(agent) ? 'Edge'
    : /Firefox\//.test(agent) ? 'Firefox'
    : /Chrome\//.test(agent) ? 'Chrome'
    : /Safari\//.test(agent) ? 'Safari' : 'Browser';
  const system = /Mac OS X/.test(agent) ? 'Mac'
    : /Windows/.test(agent) ? 'Windows'
    : /Android/.test(agent) ? 'Android'
    : /iPhone|iPad/.test(agent) ? 'iOS'
    : /Linux/.test(agent) ? 'Linux' : '';
  return system ? `${browser} on ${system}` : browser;
}

async function open(host, device) {
  busy = true;
  try {
    const base = `/h/${encodeURIComponent(host.id)}/`;
    const config = await fetch(`${base}config.json`, { cache: 'no-store' });
    if (!config.ok) {
      say(await errorText(config, `${host.name} did not answer.`));
      return;
    }
    const { hostId } = await config.json();
    let fragment = '';
    if (!pairedWith(base, hostId)) {
      say(`Asking ${host.name} for a pairing code…`);
      const response = await post(`/api/hosts/${encodeURIComponent(host.id)}/pairing`, {
        browser: browserName(),
      });
      if (!response.ok) {
        say(await errorText(response, `${host.name} did not give a pairing code.`));
        return;
      }
      const { code } = await response.json();
      fragment = `#pair=${encodeURIComponent(code)}`;
    }
    const query = device ? `?device=${encodeURIComponent(device.id)}` : '';
    location.assign(`${base}${query}${fragment}`);
  } catch {
    say('The hub did not answer.');
  } finally {
    busy = false;
  }
}

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function button(label, enabled, action) {
  const node = element('button', '', label);
  node.type = 'button';
  node.disabled = !enabled;
  node.addEventListener('click', action);
  return node;
}

const NO_PAGE = 'This hub was started without Tether’s browser page, so it cannot open a Mac. '
  + 'Whoever runs the hub can give it the page with --web-root (see the fleet guide).';

const STATES = {
  booted: 'On', booting: 'Starting', shutdown: 'Off', shuttingDown: 'Shutting down', unavailable: 'Unavailable',
};

function render(fleet) {
  memberView.hidden = false;
  const canOpen = fleet.page !== false;
  if (!canOpen) say(NO_PAGE);
  document.getElementById('member-name').textContent = `Joined as ${fleet.member}`;
  hostsView.replaceChildren();
  if (fleet.hosts.length === 0) {
    hostsView.append(element('p', 'detail', 'No Macs have been added to this fleet yet.'));
  }
  for (const host of fleet.hosts) {
    const section = element('section');
    const title = element('div', 'host-title');
    const heading = element('div');
    heading.append(element('h2', '', host.name));
    const state = host.connected
      ? `Connected${host.tether_version ? ` · Tether ${host.tether_version}` : ''}`
      : 'Not connected';
    heading.append(element('span', host.connected ? 'state connected' : 'state', state));
    title.append(heading, button('Open Mac', host.connected && canOpen, () => open(host, null)));
    section.append(title);
    if (host.connected) {
      const list = element('ul');
      for (const device of host.devices) {
        const row = element('li');
        const label = element('div');
        label.append(element('div', '', device.name));
        const detail = [device.platform, device.os_version, STATES[device.state] || device.state]
          .filter(Boolean)
          .join(' · ');
        label.append(element('div', 'detail', detail));
        row.append(label, button('Open', canOpen, () => open(host, device)));
        list.append(row);
      }
      if (host.devices.length === 0) list.append(element('li', 'detail', 'No devices.'));
      section.append(list);
    }
    hostsView.append(section);
  }
}

async function refresh() {
  if (busy) return;
  try {
    const response = await fetch('/api/fleet', { cache: 'no-store' });
    if (response.status === 401) {
      memberView.hidden = true;
      hostsView.replaceChildren();
      say(await errorText(response, 'Open the invite link you were given to join this fleet.'));
      return;
    }
    if (!response.ok) {
      say(await errorText(response, 'The hub did not answer.'));
      return;
    }
    if (message.textContent === 'The hub did not answer.') say('');
    render(await response.json());
  } catch {
    say('The hub did not answer.');
  }
}

document.getElementById('leave').addEventListener('click', async () => {
  await post('/api/leave', {});
  await refresh();
});

joinFromLink().finally(() => {
  refresh();
  setInterval(refresh, 5000);
});
