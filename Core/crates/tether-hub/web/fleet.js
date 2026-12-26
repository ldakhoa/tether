// The fleet page: joins with an invite link; lists the member's sessions that wait for them, every
// Mac's devices (found by words and by system version, grouped by version) and the Macs with their
// load; shows each Mac's processor and memory use over time; and opens a device in the hub's copy
// of the browser page under /h/<id>/, asking that Mac for a pairing code first when this browser
// is not paired with it yet.
//
// The page is left open on a wall or in a tab: it refreshes the Macs every five seconds and the
// charts every minute, and rests while its tab is hidden, asking once more when it is shown again.
// It keeps every box the same size whatever the numbers say, and puts keyboard focus back where it
// was after each refresh. What it is asked to find is kept in its address.
'use strict';

const message = document.getElementById('message');
const hostsView = document.getElementById('hosts');
const macsView = document.getElementById('macs');
const sessionsView = document.getElementById('sessions');
const sessionList = document.getElementById('session-list');
const devicesView = document.getElementById('devices');
const foundView = document.getElementById('found');
const searchField = document.getElementById('search');
const versionField = document.getElementById('version');
const availabilityField = document.getElementById('availability');
const factorField = document.getElementById('device-factor');
const favoritesField = document.getElementById('favorites-only');
const groupingField = document.getElementById('group-by');
const showHidden = document.getElementById('show-hidden');
const waitingView = document.getElementById('waiting');
const waitingList = document.getElementById('waiting-list');
const resourcesView = document.getElementById('resources');
const chartsView = document.getElementById('charts');
const rangesView = document.getElementById('ranges');
const memberView = document.getElementById('member');
const viewsNav = document.getElementById('views');
let busy = false;
/** Whether this browser is a member of the fleet, as the last answer said. */
let joined = false;
/** The last fleet the hub listed, drawn again when what to find changes. */
let lastFleet = null;
/** How many times the fleet was asked for, and which of those requests gave the answer shown. */
let fleetRequest = 0;
let fleetShown = 0;
let initialSessionLink = location.hash.startsWith('#sessions/') ? location.hash : null;
let buildLibrary = null;
let runHistory = null;
let dashboard = null;
let dashboardFeatures = {};
let previousHash = location.hash;

const SVG = 'http://www.w3.org/2000/svg';
/** What the page says when a request got no answer; the dashboard's banner says the rest. */
const NO_ANSWER = 'The hub did not answer.';
/** The same, for an action that may have reached the hub before the connection was lost. */
const NO_ANSWER_CHANGE = `${NO_ANSWER} The change may not have been saved. Check before trying again.`;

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
function pairedWith(base, hostId, fleetMember) {
  try {
    const key = fleetMember ? `tether.remote.v1:${fleetMember}` : 'tether.remote.v1';
    const stored = JSON.parse(localStorage.getItem(key) || 'null');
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

async function open(host, device, buildId, sessionId, automatic = false, action = null) {
  if (host.browser_disabled) {
    say('This Mac is reserved for automation.');
    return;
  }
  busy = true;
  try {
    const base = `/h/${encodeURIComponent(host.id)}/`;
    const config = await fetch(`${base}config.json`, { cache: 'no-store' });
    if (!config.ok) {
      say(await errorText(config, `${host.name} did not answer.`));
      return;
    }
    const { hostId, fleetMember, versions } = await config.json();
    if (sessionId && !(versions?.max >= 13)) {
      say('Update the Mac to resume this session safely.');
      return;
    }
    const stillHere = () => !automatic || location.hash === automatic;
    if (!stillHere()) return;
    let fragment = '';
    if (!pairedWith(fleetMember ? `${base}${fleetMember}/` : base, hostId, fleetMember)) {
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
    if (action === 'transfer') {
      const response = await post(`/api/hosts/${encodeURIComponent(host.id)}/take-over`, { device: device.id, session: sessionId });
      if (!response.ok) {
        say(await errorText(response, `${host.name} did not transfer the session.`));
        return;
      }
      const { session } = await response.json();
      if (typeof session !== 'string' || !session || session === sessionId) {
        say('Check Sessions to see who has control.');
        return;
      }
      sessionId = session;
    }
    const build = buildId ? `&build=${encodeURIComponent(buildId)}` : '';
    const resume = sessionId ? `&session=${encodeURIComponent(sessionId)}` : '';
    const query = action === 'create' ? '?manage=create' : action === 'delete' ? `?manage=delete&target=${encodeURIComponent(device.id)}`
      : device ? `?device=${encodeURIComponent(device.id)}${build}${resume}` : '';
    if (!stillHere()) return;
    if (automatic) location.replace(`${base}${query}${fragment}`);
    else location.assign(`${base}${query}${fragment}`);
  } catch {
    say(NO_ANSWER);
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

function svg(tag, attributes) {
  const node = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes || {})) node.setAttribute(name, String(value));
  return node;
}

// MARK: Keeping focus across refreshes

/** The node that had focus before a refresh, by the key it was given, is focused again after. */
let focusables = new Map();

function focusable(node, key) {
  node.setAttribute('data-key', key);
  focusables.set(key, node);
  return node;
}

/** Whether the page is replacing what it shows, which takes focus from what it removes. */
let redrawing = false;

function rerender(draw) {
  const active = document.activeElement;
  const key = active && typeof active.getAttribute === 'function' ? active.getAttribute('data-key') : null;
  focusables = new Map();
  redrawing = true;
  try {
    draw();
  } finally {
    redrawing = false;
  }
  if (key && focusables.has(key)) focusables.get(key).focus({ preventScroll: true });
}

function button(label, enabled, action, key) {
  const node = element('button', '', label);
  node.type = 'button';
  node.disabled = !enabled;
  node.addEventListener('click', action);
  if (key) focusable(node, key);
  return node;
}

// MARK: The Macs

const NO_PAGE = 'This hub was started without Tether’s browser page, so it cannot open a Mac. '
  + 'Whoever runs the hub can give it the page with --web-root (see the guide to running the hub).';

const STATES = {
  booted: 'On', booting: 'Starting', shutdown: 'Off', shuttingDown: 'Shutting down', unavailable: 'Unavailable',
};

/** The load mark's words, by the level the hub works out. */
const LEVELS = {
  calm: 'Calm', busy: 'Busy', overloaded: 'Overloaded', unknown: 'No recent report',
};

/** `seconds` ago, in words: “just now”, “5 min ago”, “3 h ago”, “2 days ago”. */
function ago(seconds) {
  if (seconds < 60) return 'just now';
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} h ago`;
  const days = Math.floor(seconds / 86400);
  return days === 1 ? '1 day ago' : `${days} days ago`;
}

/** A size in bytes as people read it: “32 GB”, “18.5 GB”. */
function size(bytes) {
  const gigabytes = Math.round((bytes / 2 ** 30) * 10) / 10;
  return gigabytes >= 1 ? `${gigabytes} GB` : `${Math.round(bytes / 2 ** 20)} MB`;
}

function percent(value) {
  return `${Math.round(value)}%`;
}

/** A span of seconds in words: “under a minute”, “12 min”, “1 h 5 min”. */
function span(seconds) {
  const minutes = Math.floor(Math.max(0, seconds) / 60);
  if (minutes < 1) return 'under a minute';
  if (minutes < 60) return `${minutes} min`;
  const rest = minutes % 60;
  return rest ? `${Math.floor(minutes / 60)} h ${rest} min` : `${Math.floor(minutes / 60)} h`;
}

/** The words for each platform the Mac names. */
const PLATFORMS = {
  iOS: 'iOS', iPadOS: 'iPadOS', watchOS: 'watchOS', tvOS: 'tvOS', visionOS: 'visionOS', android: 'Android',
};

/** Whether `session` is held by the member whose id is `me`. */
function isMine(session, me) {
  return Boolean(session && session.holder === 'member' && session.member && me && session.member.id === me);
}

/** Holders as the page names them, `me` being the member's own id. */
function holderName(session, me) {
  if (isMine(session, me)) return 'you';
  return session.holder === 'member' ? (session.member && session.member.name) || 'a member'
    : session.holder === 'local' ? 'someone at that Mac'
    : session.holder === 'agent' ? 'an agent' : 'someone';
}

/**
 * Who holds a device on a Mac that keeps one person per device, in words that tell the states
 * apart without colour: yours, waiting for you; in use by a named member, by someone at that Mac
 * or by an agent; or waiting for its holder, with the time left. `me` is the member's own id.
 * Empty for a free device: `deviceStatus` says what a free device is.
 */
function sessionText(session, me, now) {
  if (!session || typeof session !== 'object') return '';
  const holder = holderName(session, me);
  const mine = isMine(session, me);
  if (session.state === 'waiting' && typeof session.until === 'number') {
    const left = span(session.until - now);
    return mine ? `Your session is waiting for you, ${left} left` : `Waiting for ${holder}, ${left} left`;
  }
  const since = typeof session.since === 'number' ? ` for ${span(now - session.since)}` : '';
  if (mine) return `Yours${since}`;
  if (session.holder === 'agent') return `An agent is driving it${since}`;
  return `In use by ${holder}${since}`;
}

/** Why a Mac takes no free device now, from the readings the hub says are over its limit. */
function overloadText(host) {
  const over = host.overload;
  if (!over || (!over.cpu && !over.memory)) return '';
  const limit = typeof host.load_limit === 'number' ? `${host.load_limit}%` : 'its limit';
  if (over.cpu) {
    const what = over.memory ? 'processor and memory are' : 'processor is';
    return `Too busy: its ${what} over ${limit} in use, so it takes no free device until it calms down.`;
  }
  return `Short of memory: over ${limit} of it is in use, so it starts no device, and only people can take one that is already on.`;
}

/**
 * The one thing a device says about whether it can be had. On a Mac that keeps one person per
 * device: free and on; free and off (open it to start it); held, and by whom; waiting for its
 * holder; not to be started or taken now because the Mac is over its load limit; or unavailable,
 * with the Mac's reason. On a Mac that does not, just its state. Returns the words and a class
 * that colours them, which never says more than the words.
 */
function deviceStatus(device, host, me, now) {
  if (device.state === 'unavailable') {
    const reason = typeof device.unavailable_reason === 'string' ? device.unavailable_reason.trim() : '';
    return { text: reason ? `Unavailable: ${reason}` : 'Unavailable', tone: 'off' };
  }
  if (host.browser_disabled) {
    const usage = device.session ? sessionText(device.session, me, now) : '';
    // Someone set the Mac aside on purpose, so nothing is wrong: the words stay uncoloured.
    return { text: usage ? `Reserved for automation · ${usage}` : 'Reserved for automation', tone: 'reserved' };
  }
  if (host.sessions !== true) return { text: STATES[device.state] || device.state, tone: '' };
  if (device.session && typeof device.session === 'object') {
    const text = sessionText(device.session, me, now);
    const mine = isMine(device.session, me);
    return { text, tone: mine ? 'mine' : 'held' };
  }
  const over = host.overload || {};
  if (over.cpu) return { text: 'Free, but cannot be taken now: this Mac is too busy', tone: 'off' };
  const off = device.state === 'shutdown' || device.state === 'shuttingDown';
  if (over.memory && off) return { text: 'Cannot be started now: this Mac is short of memory', tone: 'off' };
  switch (device.state) {
    case 'booted': return { text: 'On and free', tone: 'free' };
    case 'shutdown': return { text: 'Off and free: open it to start it', tone: 'free' };
    case 'booting': return { text: 'Starting, and free', tone: 'free' };
    case 'shuttingDown': return { text: 'Shutting down, and free', tone: 'free' };
    default: return { text: `Free (${device.state})`, tone: 'free' };
  }
}

/** The `AVAILABILITY` filter a status falls under: a device kept for automation is unavailable too. */
function availabilityOf(status) {
  return status.tone === 'reserved' ? 'off' : status.tone;
}

/** What a device waiting for its turn to start says, by the reason its Mac gives. */
function startText(device, host, me) {
  const start = device.start;
  if (!start || typeof start !== 'object') return '';
  const mine = isMine(device.session, me);
  if (start.reason === 'another_starting') {
    return mine ? 'Another device is starting on this Mac; yours is next.'
      : 'Waits to start: another device is starting on this Mac.';
  }
  if (start.reason === 'low_memory') {
    return mine ? 'This Mac is short of memory; your device starts as soon as some is free, within a minute.'
      : 'Waits to start until this Mac has some memory free.';
  }
  return 'Waits for its turn to start.';
}

// MARK: Finding a device

/** A device's system and version in words, “iOS 26.0”, or the platform alone. */
function systemText(device) {
  const platform = PLATFORMS[device.platform] || device.platform || '';
  const version = typeof device.os_version === 'string' ? device.os_version.trim() : '';
  if (!version) return platform;
  return version.toLowerCase().startsWith(platform.toLowerCase()) ? version : `${platform} ${version}`.trim();
}

/** The group of the devices whose Mac reports no version, in the address and the version menu. */
const UNKNOWN_KEY = 'unknown';
const UNKNOWN_VERSION = 'Version not reported';

/** The version group a device goes in: its system and version, or `UNKNOWN_KEY`. */
function versionKey(device) {
  const version = typeof device.os_version === 'string' ? device.os_version.trim() : '';
  return version ? systemText(device) : UNKNOWN_KEY;
}

function versionLabel(key) {
  return key === UNKNOWN_KEY ? UNKNOWN_VERSION : key;
}

/** The order of the groups: by system, the newest version of each first, unknown versions last. */
function compareVersions(a, b) {
  if (a === b) return 0;
  if (a === UNKNOWN_KEY) return 1;
  if (b === UNKNOWN_KEY) return -1;
  const order = Object.values(PLATFORMS);
  const parse = (key) => {
    const at = key.search(/\d/);
    const name = (at < 0 ? key : key.slice(0, at)).trim();
    const numbers = at < 0 ? [] : key.slice(at).split(/\D+/).filter(Boolean).map(Number);
    const rank = order.indexOf(name);
    return { name, rank: rank < 0 ? order.length : rank, numbers };
  };
  const left = parse(a);
  const right = parse(b);
  if (left.rank !== right.rank) return left.rank - right.rank;
  if (left.name !== right.name) return left.name.localeCompare(right.name);
  for (let index = 0; index < Math.max(left.numbers.length, right.numbers.length); index += 1) {
    const difference = (right.numbers[index] || 0) - (left.numbers[index] || 0);
    if (difference) return difference;
  }
  return a.localeCompare(b);
}

const FORM_FACTORS = { phone: 'Phone', tablet: 'Tablet', foldable: 'Foldable', watch: 'Watch', tv: 'TV', headset: 'Headset', other: 'Other' };
const GROUPINGS = { '': 'System version', form: 'Form factor', mac: 'Mac' };
const FACTOR_OPTIONS = { '': 'All form factors', ...FORM_FACTORS };
const AVAILABILITY = { '': 'All statuses', free: 'Free', mine: 'Mine', held: 'In use by others', off: 'Unavailable' };

function inferredFactor(device) {
  const model = device.model || '';
  if (/\b(foldable|fold|flip|duo)\b/i.test(model)) return 'foldable';
  if (device.platform === 'iPadOS' || /\b(ipad|tablet)\b/i.test(model)) return 'tablet';
  if (device.platform === 'watchOS' || /\b(watch|wear os)\b/i.test(model)) return 'watch';
  if (device.platform === 'tvOS' || /\btv\b/i.test(model)) return 'tv';
  if (device.platform === 'visionOS') return 'headset';
  if (/\b(iphone|phone|pixel \d+\w*)\b/i.test(model)) return 'phone';
  return 'other';
}

function formFactor(device) {
  return Object.hasOwn(FORM_FACTORS, device.form_factor) ? device.form_factor : inferredFactor(device);
}

function choices(labels) {
  return Object.entries(labels).map(([value, label]) => ({ value, label }));
}

function setChoices(field, labels, value) {
  field.replaceChildren(...choices(labels).map(option => {
    const item = element('option', '', option.label);
    item.value = option.value;
    return item;
  }));
  field.value = value || '';
}

let finding = { words: '', version: '' };

function readFinding() {
  const query = new URLSearchParams(typeof location.search === 'string' ? location.search : '');
  finding = { words: query.get('find') || '', version: query.get('version') || '' };
  const group = query.get('group');
  const availability = query.get('availability');
  const factor = query.get('factor');
  if (factor && Object.hasOwn(FORM_FACTORS, factor)) finding.factor = factor;
  if (query.get('favorites') === '1') finding.favorites = true;
  if (group && Object.hasOwn(GROUPINGS, group)) finding.group = group;
  if (availability && Object.hasOwn(AVAILABILITY, availability)) finding.availability = availability;
  searchField.value = finding.words;
}

function findingSearch(filters) {
  const query = new URLSearchParams();
  if (filters.words.trim()) query.set('find', filters.words.trim());
  if (filters.version) query.set('version', filters.version);
  if (filters.availability) query.set('availability', filters.availability);
  if (filters.factor) query.set('factor', filters.factor);
  if (filters.favorites) query.set('favorites', '1');
  if (filters.group) query.set('group', filters.group);
  const search = query.toString();
  return search ? `?${search}` : '';
}

/** Keeps what is asked for in the address, so a reload or a shared link finds the same. */
function writeFinding() {
  if (typeof history === 'undefined' || typeof history.replaceState !== 'function') return;
  history.replaceState(null, '', `${location.pathname}${findingSearch(finding)}${location.hash}`);
}

function deviceViews(fleet) {
  if (!fleet.accounts || !Array.isArray(fleet.device_views)) return;
  const member = fleet.member_id;
  const current = () => member === lastFleet?.member_id && Array.isArray(lastFleet.device_views);
  const href = filters => `/${findingSearch(filters)}#macs`;
  return {
    items: fleet.device_views.map(({ id, name, filters }) => ({
      id, name, filters,
      active: findingSearch(filters) === findingSearch(finding),
      open() {
        if (!current() || !lastFleet.device_views.some(view => view.id === id)) return;
        if (macsView.hidden) return location.assign(href(filters));
        finding = { ...filters };
        showHidden.checked = false;
        refind();
      },
    })),
    link: `${location.origin}${href(finding)}`,
    setFavorites(keys, enabled) {
      return this.changeSelection(keys, { action: 'set_favorites', enabled });
    },
    setHidden: fleet.role === 'admin' ? function(keys, hidden) {
      return this.changeSelection(keys, { action: 'set_visibility', hidden });
    } : undefined,
    async changeSelection(keys, changes) {
      if (!current() || macsView.hidden || (changes.action === 'set_visibility' && lastFleet.role !== 'admin')) return 'Your account or page changed. Refresh the page.';
      const pending = new Set(keys);
      if (!pending.size) return 'Select devices first.';
      const devices = Object.create(null);
      for (const group of findDevices(lastFleet, finding).groups) {
        for (const { host, device } of group.entries) {
          if (changes.action === 'set_visibility' && changes.hidden === !!device.hidden) continue;
          if (pending.delete(`${host.id}\n${device.id}`)) (devices[host.id] ??= []).push(device.id);
        }
      }
      if (pending.size) return 'Some selected devices are no longer listed. Check the selection and try again.';
      const edit = { ...changes, devices };
      if (new TextEncoder().encode(JSON.stringify({ ...edit, member })).length > 4096) {
        return 'Selection too large. Choose fewer devices at a time.';
      }
      return this.change(edit);
    },
    async change(edit) {
      if (!current()) return 'Your account changed. Refresh the page.';
      if (busy) return 'Another change is in progress. Try again.';
      busy = true;
      try {
        const response = await post('/api/account', { ...edit, member });
        return response.ok ? null : await errorText(response, 'The hub could not save this change.');
      } catch {
        return NO_ANSWER_CHANGE;
      } finally {
        busy = false;
        await refresh();
      }
    },
  };
}

/** Whether a device matches every word asked for, in its name, model, system or Mac's name. */
function matches(device, host, terms) {
  if (!terms.length) return true;
  const text = [device.name, device.originalName, device.model, systemText(device), device.os_version, host.name]
    .filter((part) => typeof part === 'string')
    .join(' ')
    .toLowerCase();
  return terms.every((term) => text.includes(term));
}

/** Every device of the connected Macs, found and grouped as asked. */
function findDevices(fleet, wanted, accept) {
  const versions = new Set();
  const grouped = new Map();
  const favorites = [];
  const terms = wanted?.words.toLowerCase().split(/\s+/).filter(Boolean);
  let total = 0;
  let excludedHidden = false;
  let count = 0;
  for (const host of fleet.hosts) {
    if (!host.connected || !Array.isArray(host.devices)) continue;
    for (const device of host.devices) {
      if (device.hidden && !(fleet.role === 'admin' && showHidden.checked)) {
        if (fleet.role === 'admin') excludedHidden = true;
        continue;
      }
      if (accept && !accept(device)) continue;
      total++;
      if (!wanted) continue;
      const version = versionKey(device);
      versions.add(version);
      if ((wanted.version && version !== wanted.version) || !matches(device, host, terms)) continue;
      if (wanted.factor && formFactor(device) !== wanted.factor) continue;
      if (wanted.favorites && !device.favorite) continue;
      if (wanted.availability && availabilityOf(deviceStatus(device, host, fleet.member_id, fleet.now)) !== wanted.availability) continue;
      count++;
      const entry = { host, device, key: version };
      if (!accept && device.favorite && !wanted.favorites) {
        favorites.push(entry);
        continue;
      }
      const factor = wanted.group === 'form' ? formFactor(device) : null;
      const key = factor ? `form:${factor}` : wanted.group === 'mac' ? `mac:${host.id}` : version;
      if (!grouped.has(key)) {
        const label = factor ? FORM_FACTORS[factor] : wanted.group === 'mac' ? host.name : versionLabel(version);
        grouped.set(key, { key, label, entries: [] });
      }
      grouped.get(key).entries.push(entry);
    }
  }
  const groups = [...grouped.values()];
  if (wanted?.group === 'form') {
    const order = Object.keys(FORM_FACTORS).map(key => `form:${key}`);
    groups.sort((first, second) => order.indexOf(first.key) - order.indexOf(second.key));
  } else if (wanted?.group === 'mac') {
    groups.sort((first, second) => first.label.localeCompare(second.label, undefined, { numeric: true }));
  } else groups.sort((first, second) => compareVersions(first.key, second.key));
  if (favorites.length) groups.unshift({ key: 'favorites', label: 'Favorites', entries: favorites });
  return { total, count, allHidden: !total && excludedHidden, versions: [...versions].sort(compareVersions), groups };
}

/** The line that says how many devices are shown, read out when it changes. */
function foundText(result, wanted) {
  const asked = Boolean(wanted.words.trim() || wanted.version || wanted.availability || wanted.factor || wanted.favorites);
  const plural = (count) => (count === 1 ? '1 device' : `${count} devices`);
  if (result.allHidden) return 'All devices on connected Macs are hidden.';
  if (result.total === 0) return 'No connected Mac has a device to offer.';
  if (!asked) return plural(result.total);
  if (!result.count && wanted.favorites) return 'No favorites match. Turn off Favorites only to see other devices.';
  if (!result.count && wanted.factor) return 'No device matches. Try another form factor or clear filters.';
  if (!result.count && wanted.availability) return 'No device matches. Try another status.';
  if (result.count === 0) return 'No device matches. Try other words, or any version.';
  return `${plural(result.count)} of ${result.total}`;
}

async function updateDevice(host, device, changes) {
  if (busy) return;
  busy = true;
  try {
    const response = await post('/api/account', { host: host.id, device: device.id, ...changes });
    say(response.ok ? '' : await errorText(response, 'The hub could not save this change.'));
  } catch {
    say(NO_ANSWER_CHANGE);
  } finally {
    busy = false;
  }
  await refresh();
}

function editDevice(host, device) {
  const dialog = document.getElementById('edit-device');
  const form = document.getElementById('edit-device-form');
  const original = device.originalName || device.name;
  document.getElementById('edit-original').textContent = `${original} · ${host.name}`;
  form.elements.alias.placeholder = original;
  form.elements.alias.value = device.originalName ? device.name : '';
  setChoices(form.elements.factor, { auto: `Automatic (${FORM_FACTORS[inferredFactor(device)]})`, ...FORM_FACTORS }, device.form_factor || 'auto');
  form.elements.concealed.checked = !!device.hidden;
  form.onsubmit = event => {
    event.preventDefault();
    dialog.close();
    updateDevice(host, device, { action: 'device', name: form.elements.alias.value, hidden: form.elements.concealed.checked,
      form_factor: form.elements.factor.value });
  };
  document.getElementById('edit-cancel').onclick = () => dialog.close();
  dialog.showModal();
}

function deviceDetail(host, device) {
  const services = device.state === 'booted' && device.kind === 'simulator' &&
    (device.service_tier === 'slim' ? 'Slim services until restart' : device.service_tier === 'lean' ? 'Lean services until restart'
      : device.service_tier === 'reduced' ? 'Reduced services until restart' : '');
  return [device.hidden ? 'Hidden' : '', device.originalName,
    typeof device.model === 'string' && device.model !== device.name && device.model !== device.originalName ? device.model : '',
    systemText(device), host.name, services].filter(Boolean).join(' · ');
}

function deviceRow(host, device, canOpen, now, me) {
  const row = element('li');
  const label = element('div', 'device');
  label.append(element('div', 'name', device.name));
  label.append(element('div', 'detail', deviceDetail(host, device)));
  const status = deviceStatus(device, host, me, now);
  label.append(element('div', `status ${status.tone}`.trim(), status.text));
  const waits = startText(device, host, me);
  if (waits) label.append(element('div', 'status waits', waits));
  const openButton = button('Open', canOpen && !host.browser_disabled, () => open(host, device), `open:${host.id}:${device.id}`);
  if (!lastFleet?.accounts) {
    row.append(label, openButton);
    return row;
  }
  const actions = element('div', 'actions');
  const favorite = button(device.favorite ? '★' : '☆', true, () => updateDevice(host, device, {
    action: 'favorite', enabled: !device.favorite,
  }), `favorite:${host.id}:${device.id}`);
  favorite.className = 'favorite';
  favorite.setAttribute('aria-label', `Favorite ${device.name} on ${host.name}`);
  favorite.setAttribute('aria-pressed', String(!!device.favorite));
  actions.append(favorite);
  if (lastFleet.role === 'admin') {
    const edit = button('…', true, () => editDevice(host, device), `edit:${host.id}:${device.id}`);
    edit.setAttribute('aria-label', `Edit fleet name and visibility for ${device.name}`);
    actions.append(edit);
  }
  actions.append(openButton);
  row.append(label, actions);
  return row;
}

function renderDevices(fleet, canOpen, now) {
  document.getElementById('visibility').hidden = fleet.role !== 'admin';
  const result = findDevices(fleet, finding);
  // The version list: every version there is, and the one asked for even when none has it now.
  const options = [...result.versions];
  if (finding.version && !options.includes(finding.version)) options.push(finding.version);
  const option = (value, label) => {
    const node = element('option', '', label);
    node.value = value;
    if (value === finding.version) node.selected = true;
    return node;
  };
  versionField.replaceChildren(option('', 'Any version'),
    ...options.map((key) => option(key, versionLabel(key))));
  versionField.value = finding.version;
  setChoices(groupingField, GROUPINGS, finding.group);
  setChoices(availabilityField, AVAILABILITY, finding.availability);
  setChoices(factorField, FACTOR_OPTIONS, finding.factor);
  favoritesField.checked = !!finding.favorites;
  document.getElementById('favorite-filter').hidden = !fleet.accounts && !finding.favorites;
  devicesView.replaceChildren();
  for (const group of result.groups) {
    const section = element('section', 'group');
    const id = `group-${group.key.replace(/[^A-Za-z0-9]+/g, '-')}`;
    const heading = element('h3', '', group.label);
    heading.id = id;
    section.setAttribute('aria-labelledby', id);
    section.append(heading);
    const list = element('ul');
    for (const { host, device } of group.entries) list.append(deviceRow(host, device, canOpen, now, fleet.member_id));
    section.append(list);
    devicesView.append(section);
  }
  const text = foundText(result, finding);
  if (foundView.textContent !== text) foundView.textContent = text;
}

// MARK: Sessions that wait for the member

/**
 * Sessions this page ended, by Mac and device, with when: left out of the panel until the Mac's
 * next report, which can come a few seconds after the hub's answer, says the device is free.
 */
const endedSessions = new Map();

function reportedSessions(fleet) {
  const me = fleet.member_id;
  const rows = [];
  for (const host of fleet.hosts) {
    if (!host.connected || host.sessions !== true || !Array.isArray(host.devices)) continue;
    for (const device of host.devices) {
      const session = device.session;
      const key = JSON.stringify([host.id, device.id]);
      const ended = endedSessions.get(key);
      const mine = isMine(session, me);
      if (ended && (!session || ended.id !== session.id || (!ended.id && (!mine || ended.since !== session.since)) || Date.now() - ended.at > 30000)) endedSessions.delete(key);
      if (!session || endedSessions.has(key) || (device.hidden && !mine && fleet.role !== 'admin')) continue;
      if (session.state !== 'held' && session.state !== 'waiting') continue;
      const waiting = session.state === 'waiting';
      rows.push({ host, device, mine, waiting, until: waiting && Number.isFinite(session.until) ? session.until : Infinity });
    }
  }
  return rows.sort((first, second) => Number(second.mine) - Number(first.mine) ||
    Number(second.waiting) - Number(first.waiting) || first.until - second.until);
}

function waitingSessions(reported) {
  return reported.filter(row => row.mine && row.waiting);
}

let sessionReportTime = 0;

function sessionBuild(fleet, session) {
  const build = session.build;
  if (!fleet.accounts || !session.id || session.holder !== 'member' || !Number.isSafeInteger(build?.id) || build.id < 1
      || typeof build.name !== 'string' || !build.name.trim()) return null;
  const text = value => typeof value === 'string' ? value.trim() : '';
  const number = text(build.build_number);
  const label = [build.name, text(build.version_name), number && `(${number})`, text(build.version_label), `#${build.id}`].filter(Boolean).join(' ');
  return { id: build.id, href: `/?build=${build.id}#builds`, label, bundle: text(build.bundle_id) };
}

function sessionPanel(fleet) {
  const now = fleet.now ?? sessionReportTime / 1000;
  const selected = location.hash.startsWith('#sessions/') ? location.hash : null;
  const rows = reportedSessions(fleet).map(({ host, device, mine, waiting, until }) => {
    const session = device.session;
    const since = Number.isSafeInteger(session.since) ? session.since : null;
    const exact = typeof session.id === 'string' && session.id.length > 0;
    const identity = exact ? `id-${encodeURIComponent(session.id)}` : since;
    const href = identity === null ? null : `#sessions/${encodeURIComponent(host.id)}/${encodeURIComponent(device.id)}/${identity}`;
    const expires = Number.isFinite(until) ? sessionReportTime + Math.min(86400, until - now) * 1000 : null;
    const state = time => {
      if (!waiting) return 'Connected';
      if (expires === null) return 'Disconnected';
      const left = Math.ceil((expires - time) / 1000);
      return left <= 0 ? 'Expiry pending' : `Disconnected · ${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')} left`;
    };
    const live = () => expires === null || expires > Date.now();
    const build = sessionBuild(fleet, session);
    const visit = live() && fleet.page !== false ? async automatic => {
      if (lastFleet === fleet && !busy && live()) await open(host, device, mine ? build?.id : null, mine ? session.id : null, automatic === href ? href : false);
    } : null;
    const review = !mine && fleet.role === 'admin' && (session.holder === 'agent' || waiting && session.holder === 'member');
    return {
      key: JSON.stringify([host.id, device.id, identity, session.holder, session.member?.id, mine]), href,
      name: device.name, detail: deviceDetail(host, device), mine, waiting, state, expires, build,
      holder: mine ? 'You' : holderName(session, fleet.member_id),
      started: since === null ? '' : new Date(since * 1000).toLocaleString(),
      resume: mine ? visit : null, review: review ? visit : null,
      transfer: !mine && !waiting && exact && visit && host.transfers_sessions === true && fleet.role === 'admin' && session.holder === 'member' && session.member?.id ? async () => {
        if (lastFleet === fleet && !busy) await open(host, device, null, session.id, false, 'transfer');
      } : null,
      end: live() && host.ends_sessions === true && (mine || (exact && fleet.role === 'admin' && session.holder === 'member' && session.member?.id)) ? async control => {
        if (lastFleet === fleet && !busy && live()) await endSession(host, device, control);
      } : null,
    };
  });
  const grace = fleet.session_grace_seconds;
  const format = seconds => seconds % 60 ? `${seconds} s` : `${seconds / 60} min`;
  const prior = fleet.default_grace_seconds;
  const mixed = Number.isSafeInteger(prior) && prior !== grace && fleet.hosts.some(host => host.connected && host.sessions && !host.disconnect_grace);
  return { rows, selected, grace: Number.isSafeInteger(grace) ? format(grace) + (mixed ? ` · Older Macs: ${format(prior)}` : '') : '' };
}

function renderSessions(fleet) {
  sessionList.replaceChildren();
  if (sessionsView.hidden) return;
  const { rows, selected, grace } = sessionPanel(fleet);
  const recovery = selected === '#sessions/waiting';
  const visible = recovery ? waitingSessions(rows).filter(row => row.expires === null || row.expires > Date.now())
    : selected ? rows.filter(row => row.href === selected) : rows;
  const back = element('a', '', 'All sessions');
  back.href = '#sessions';
  if (selected) sessionList.append(back);
  sessionList.append(element('h2', 'heading', recovery ? 'Waiting for you' : 'Sessions'));
  if (grace) sessionList.append(element('p', 'detail', `Disconnect grace period: ${grace}`));
  if (!visible.length) sessionList.append(element('p', 'detail', recovery ? 'No sessions waiting for you.'
    : selected ? 'Session no longer available.' : 'No active sessions.'));
  const list = element('ul');
  for (const row of visible) {
    const item = element('li');
    const label = element('div', 'device');
    const title = element(row.href && !selected ? 'a' : 'div', 'name', row.name);
    if (row.href && !selected) title.href = row.href;
    label.append(title, element('div', 'detail', [row.detail, row.holder, row.state(Date.now()), row.started].filter(Boolean).join(' · ')));
    if (row.build) {
      const link = element('a', 'detail', `Installed: ${row.build.label}`);
      link.href = row.build.href;
      label.append(link);
    }
    const actions = element('div', 'actions');
    if (row.resume) actions.append(button('Resume', true, row.resume, `resume:${row.key}`));
    if (row.review) actions.append(button('Review takeover…', true, row.review, `review:${row.key}`));
    if (row.end) {
      const end = button('End…', true, () => {
        const owner = row.mine ? 'your' : `${row.holder}’s`;
        if (confirm(`End ${owner} session on ${row.name}? This disconnects all browsers using this session. A device started by this session shuts down.`)) row.end(end);
      }, `end:${row.key}`);
      actions.append(end);
    }
    item.append(label, actions);
    list.append(item);
  }
  sessionList.append(list);
}

/** Ends the member's session on `device` of `host` through the hub; the Mac checks it is theirs. */
async function endSession(host, device, control) {
  busy = true;
  control.disabled = true;
  try {
    const { id, since } = device.session;
    const response = await post(`/api/hosts/${encodeURIComponent(host.id)}/end-session`, { device: device.id, ...(id ? { session: id } : {}) });
    if (response.ok) endedSessions.set(JSON.stringify([host.id, device.id]), { at: Date.now(), since, id });
    const owner = isMine(device.session, lastFleet?.member_id) ? 'Your' : 'The';
    say(response.ok ? `${owner} session on ${device.name} has ended, and the device is free.`
      : await errorText(response, `${host.name} did not end the session.`));
  } catch {
    say(NO_ANSWER_CHANGE);
  } finally {
    busy = false;
  }
  await refresh();
}

function renderWaiting(fleet, canOpen) {
  const waiting = waitingSessions(sessionPanel(fleet).rows);
  waitingView.hidden = waiting.length === 0;
  waitingList.replaceChildren();
  for (const session of waiting) {
    const row = element('li');
    const label = element('div', 'device');
    label.append(element('div', 'name', session.name));
    label.append(element('div', 'detail', `${session.detail} · ${session.state(Date.now())}`));
    const actions = element('div', 'actions');
    if (session.resume) actions.append(button('Resume', canOpen, session.resume, `resume:${session.key}`));
    if (session.end) {
      const end = button('End…', true, () => {
        if (confirm(`End your session on ${session.name}? This disconnects all browsers using this session. A device started by this session shuts down.`)) session.end(end);
      }, `end:${session.key}`);
      end.setAttribute('aria-label', `End your session on ${session.name}`);
      actions.append(end);
    }
    row.append(label, actions);
    waitingList.append(row);
  }
}

const rescanRequests = new Set();

function rescanControl(fleet, host) {
  if (fleet.role !== 'admin' || !host.connected || !Number.isSafeInteger(host.rescan_after) || host.rescan_after < 0) return null;
  const key = JSON.stringify([fleet.member_id, host.id]);
  const pending = rescanRequests.has(key);
  const request = async () => {
    if (lastFleet !== fleet || busy || rescanRequests.has(key)) return;
    rescanRequests.add(key);
    publishDashboard();
    const current = () => lastFleet?.member_id === fleet.member_id && lastFleet?.role === 'admin';
    try {
      const response = await post(`/api/hosts/${encodeURIComponent(host.id)}/rescan`, {});
      if (!current()) return;
      if (response.status === 401) return await signedOut(response);
      if (!response.ok) {
        const reason = await errorText(response, 'The Mac could not rescan.');
        if (current()) say(reason);
      }
      if (current()) await refresh();
    } catch {
      if (current()) say(NO_ANSWER_CHANGE);
    } finally {
      rescanRequests.delete(key);
      if (current()) publishDashboard();
    }
  };
  return { pending, wait: host.rescan_after, request: pending || host.rescan_after ? null : request };
}

function runtimeInventory(host) {
  if (!host.connected || lastFleet?.role !== 'admin' || !host.runtimes) return null;
  const names = values => Array.isArray(values)
    ? [...new Set(values.filter(value => typeof value === 'string' && value.trim()))] : [];
  const available = names(host.runtimes.available);
  const missing = names(host.runtimes.missing).map(platform => platform === 'Android'
    ? 'Android: install a compatible system image in Android Studio.'
    : `${platform}: install a compatible runtime in Xcode.`);
  return { available, missing, label: `Runtimes and images · ${available.length}` };
}

/** What a Mac's card says, worked out apart from drawing it. */
function cardModel(host, now) {
  const load = host.load && !host.load.stale ? host.load : null;
  const parts = [];
  if (host.connected) {
    parts.push('Connected');
    if (host.browser_disabled) parts.push('Automation only');
    if (host.tether_version) parts.push(`Tether ${host.tether_version}`);
    if (load && load.starting_device) parts.push('Starting a device');
  } else {
    parts.push('Not connected');
    if (typeof host.last_seen === 'number') parts.push(`last seen ${ago(Math.max(0, now - host.last_seen))}`);
  }
  const level = host.connected && load ? host.level : 'unknown';
  let note = '';
  if (host.connected && host.load && host.load.stale) {
    note = `Last report ${ago(Math.max(0, now - host.load.reported_at))}`;
  } else if (host.connected && !host.load) {
    note = 'This Mac does not report its load';
  } else if (host.connected) {
    note = overloadText(host);
  }
  return {
    browserDisabled: !!host.browser_disabled,
    state: parts.join(' · '),
    inventory: runtimeInventory(host),
    level,
    levelText: LEVELS[level] || LEVELS.unknown,
    note,
    over: Boolean(host.connected && overloadText(host)),
    cpu: load ? percent(load.cpu) : '—',
    memory: load ? `${percent(load.memory)} of ${size(load.memory_total_bytes)}` : '—',
    free: host.connected && typeof host.total === 'number' ? `${host.free} of ${host.total}` : '—',
  };
}

function metric(label, value, className) {
  const cell = element('div', `metric${className ? ` ${className}` : ''}`);
  cell.append(element('dt', '', label), element('dd', '', value));
  return cell;
}

function card(host, canOpen, now) {
  const model = cardModel(host, now);
  const section = element('section', 'host');
  const title = element('div', 'host-title');
  const heading = element('div');
  heading.append(element('h2', '', host.name));
  heading.append(element('span', host.connected ? 'state connected' : 'state', model.state));
  title.append(heading, button('Open Mac', host.connected && canOpen && !host.browser_disabled, () => open(host, null), `open:${host.id}`));
  section.append(title);

  const metrics = element('dl', 'metrics');
  const mark = element('div', 'metric load');
  mark.append(element('dt', '', 'Load'));
  const markValue = element('dd', `mark ${model.level}`, model.levelText);
  mark.append(markValue);
  metrics.append(mark, metric('Processor', model.cpu), metric('Memory', model.memory), metric(model.browserDisabled ? 'Free for automation' : 'Free devices', model.free));
  section.append(metrics);
  section.append(element('p', model.over ? 'note over' : 'note', model.note));
  if (model.inventory) {
    const { available, missing } = model.inventory;
    section.append(element('p', 'note', available.length ? available.join(' · ') : 'No compatible runtimes or images.'));
    for (const message of missing) section.append(element('p', 'note', message));
  }
  return section;
}

function connectFleetDashboard(draw, features) {
  dashboard = draw;
  dashboardFeatures = features ?? {};
  if (dashboardFeatures.buildReview) buildLibrary?.connectReview();
  if (dashboardFeatures.search && location.hash === '#search') macsView.hidden = true;
  for (const view of [waitingList, sessionList, devicesView, hostsView, document.getElementById('run-content'), document.getElementById('run-pages')]) view.replaceChildren();
  publishDashboard();
}

function publishDashboard() {
  if (!dashboard) return;
  const fleet = lastFleet;
  if (!fleet) {
    dashboard({ view: 'welcome', title: 'Tether fleet' });
    return;
  }
  const now = fleet.now ?? Date.now() / 1000;
  const searching = location.hash === '#search' && dashboardFeatures.search;
  const overview = !macsView.hidden && !searching;
  const manage = (host, device) => {
    if (!overview || host.browser_disabled || fleet.role !== 'admin' || fleet.page === false || !host.connected || !host.sessions || !host.manages_devices) return null;
    if (device && (device.session || device.start || !['booted', 'shutdown'].includes(device.state)
      || !['simulator', 'emulator'].includes(device.kind))) return null;
    return async () => {
      if (lastFleet === fleet && !busy) await open(host, device, null, null, false, device ? 'delete' : 'create');
    };
  };
  const sessions = sessionPanel(fleet);
  const result = findDevices(fleet, overview ? finding : null);
  const versions = [...result.versions];
  if (finding.version && !versions.includes(finding.version)) versions.push(finding.version);
  const me = fleet.member_id;
  const view = searching ? 'search' : !macsView.hidden ? 'macs' : !sessionsView.hidden ? 'sessions' : !resourcesView.hidden ? 'resources'
    : !document.getElementById('builds').hidden ? 'builds' : 'runs';
  dashboard({
    view, title: fleet.workspace || 'Tether fleet', logo: fleet.logo, member: fleet.member, memberId: me,
    library: buildLibrary?.snapshot() ?? null,
    picker: view === 'builds' && dashboardFeatures.buildPicker ? buildLibrary?.picker() : null,
    runs: runHistory?.snapshot() ?? null,
    role: fleet.role, accounts: !!fleet.accounts, canOpen: fleet.page !== false,
    sessions,
    finding, found: foundText(result, finding), total: result.total, allHidden: result.allHidden, hidden: !!showHidden.checked,
    groupings: choices(GROUPINGS), availability: choices(AVAILABILITY), factors: choices(FACTOR_OPTIONS), deviceViews: deviceViews(fleet),
    versions: versions.map(value => ({ value, label: versionLabel(value) })),
    searchCatalog: searching && fleet.accounts ? buildLibrary?.api : undefined,
    searchDevices: words => {
      if (fleet !== lastFleet || fleet.page === false) return [];
      const { groups } = findDevices(fleet, { words });
      return groups.flatMap(group => group.entries.flatMap(({ host, device }) => {
        const status = deviceStatus(device, host, me, now);
        if (['held', 'off'].includes(availabilityOf(status)) ||
            (status.tone === 'mine' && device.session.state === 'waiting' && device.session.id)) return [];
        return [{
          key: JSON.stringify([host.id, device.id]), name: device.name, detail: deviceDetail(host, device),
          open: () => { if (fleet === lastFleet && !busy) return open(host, device); },
        }];
      }));
    },
    find: (next, hidden) => {
      finding = next;
      showHidden.checked = !!hidden && fleet.role === 'admin';
      refind();
    },
    groups: result.groups.map(group => ({
      key: group.key, label: group.label,
      entries: group.entries.map(({ host, device }) => ({
        key: `${host.id}\n${device.id}`, name: device.name, platform: device.platform, host: host.name,
        model: device.model, state: device.state, factor: formFactor(device),
        detail: deviceDetail(host, device), status: deviceStatus(device, host, me, now),
        waiting: startText(device, host, me), favorite: !!device.favorite, hidden: !!device.hidden,
        ...(device.preview === true && device.kind !== 'physical' && !host.browser_disabled
          && (!device.session || device.session.holder === 'agent') && { preview: { host: host.id, device: device.id } }),
        browserDisabled: !!host.browser_disabled,
        open: () => open(host, device),
        toggleFavorite: fleet.accounts ? () => updateDevice(host, device, { action: 'favorite', enabled: !device.favorite }) : null,
        edit: fleet.role === 'admin' ? () => editDevice(host, device) : null,
        remove: manage(host, device),
      })),
    })),
    waiting: overview || view === 'builds' ? waitingSessions(sessions.rows) : [],
    hosts: overview || view === 'resources' ? fleet.hosts.map(host => ({
      ...cardModel(host, now), id: host.id, name: host.name, connected: host.connected, computer: host.computer, open: () => open(host, null),
      create: manage(host, null), rescan: rescanControl(fleet, host),
    })) : [],
    range, ranges: RANGES.map(option => ({ value: option.id, label: option.label })),
    setRange, refresh, openList, leave: () => document.getElementById('leave').click(),
  });
}

function render(fleet) {
  const changed = fleet.member_id !== lastFleet?.member_id || fleet.role !== lastFleet?.role || fleet.accounts !== lastFleet?.accounts;
  if (changed) {
    endedSessions.clear();
    showHidden.checked = false;
    resources = null;
    readings.clear();
    chartsView.replaceChildren();
    const edit = document.getElementById('edit-device');
    if (edit.open) edit.close();
  }
  if (lastFleet !== fleet) sessionReportTime = Date.now();
  lastFleet = fleet;
  if (initialSessionLink) {
    const requested = initialSessionLink;
    initialSessionLink = null;
    if (location.hash === requested && requested.split('/')[3]?.startsWith('id-')) {
      const panel = sessionPanel(fleet);
      void panel.rows.find(row => row.href === requested)?.resume?.(requested);
    }
  }
  document.getElementById('account-link').hidden = true;
  document.getElementById('settings-link').hidden = !fleet.accounts;
  document.getElementById('tab-builds').hidden = !fleet.accounts;
  document.getElementById('tab-runs').hidden = !fleet.accounts;
  document.getElementById('workspace').textContent = fleet.workspace || 'Tether fleet';
  const icon = document.getElementById('workspace-logo');
  const logo = fleet.logo || '/fleet-icon.png';
  if (icon.getAttribute('src') !== logo) icon.src = logo;
  memberView.hidden = false;
  viewsNav.hidden = false;
  const canOpen = fleet.page !== false;
  if (!canOpen) say(NO_PAGE);
  document.getElementById('member-name').textContent = `Joined as ${fleet.member}`;
  if (!joined || changed) {
    joined = true;
    showView();
  } else publishDashboard();
  if (dashboard) return;
  const now = typeof fleet.now === 'number' ? fleet.now : Date.now() / 1000;
  rerender(() => {
    renderWaiting(fleet, canOpen);
    renderSessions(fleet);
    renderDevices(fleet, canOpen, now);
    hostsView.replaceChildren();
    if (fleet.hosts.length === 0) {
      hostsView.append(element('p', 'detail', 'No Macs have been added to this fleet yet.'));
    }
    for (const host of fleet.hosts) hostsView.append(card(host, canOpen, now));
  });
}

/** Draws the list again for what is now asked, from the fleet the hub last listed. */
function refind() {
  writeFinding();
  if (lastFleet) render(lastFleet);
}

// MARK: Resources

const RANGES = [
  { id: '1h', label: '1 hour' },
  { id: '6h', label: '6 hours' },
  { id: '24h', label: '24 hours' },
  { id: '7d', label: '7 days' },
];
let range = '24h';
let resources = null;
let resourceRequest = 0;
/** The reading shown in each Mac's chart, by Mac: the time of its point. */
const readings = new Map();

/**
 * The chart's size and margins, in CSS pixels: the chart is drawn at the width it is shown at,
 * so its text is never stretched, and drawn again when the window's width changes.
 */
const BOX = { height: 180, left: 40, right: 8, top: 10, bottom: 24 };

/** The width charts are drawn at now. */
function chartWidth() {
  const width = chartsView.clientWidth;
  // Each chart's card has 16 pixels of padding and a pixel of border on either side.
  return typeof width === 'number' && width > 200 ? width - 34 : 720;
}

/** Where each reading goes in a chart `boxWidth` wide, and the lines through them. */
function chartModel(samples, from, to, step, boxWidth = 720) {
  const width = boxWidth - BOX.left - BOX.right;
  const height = BOX.height - BOX.top - BOX.bottom;
  const x = (t) => BOX.left + ((t + step / 2 - from) / (to - from)) * width;
  const y = (value) => BOX.top + (1 - Math.min(100, Math.max(0, value)) / 100) * height;
  const points = samples.map((sample) => ({ sample, x: x(sample.t), cpu: y(sample.cpu), memory: y(sample.memory) }));
  // A line breaks where readings are missing (the Mac was off or not connected).
  const line = (key) => points.map((point, index) => {
    const joined = index > 0 && point.sample.t - points[index - 1].sample.t <= step;
    const move = `${joined ? 'L' : 'M'}${point.x.toFixed(1)} ${point[key].toFixed(1)}`;
    const alone = !joined && (index + 1 >= points.length || points[index + 1].sample.t - point.sample.t > step);
    // A reading alone is drawn as a dot: a line of no length with round ends.
    return alone ? `${move} l0.01 0` : move;
  }).join(' ');
  return { points, cpu: line('cpu'), memory: line('memory'), y, width: boxWidth };
}

const timeFormat = (options) => new Intl.DateTimeFormat(undefined, options);
const TIME = timeFormat({ hour: '2-digit', minute: '2-digit' });
const DAY = timeFormat({ weekday: 'short', day: 'numeric', month: 'short' });
const MOMENT = timeFormat({ weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });

/** What a reading says, in words, for the line above the chart and for screen readers. */
function readingText(sample, step) {
  const start = MOMENT.format(new Date(sample.t * 1000));
  const span = step > 60 ? `${start}–${TIME.format(new Date((sample.t + step) * 1000))}` : start;
  const peak = (average, highest) => (Math.round(highest) > Math.round(average) ? `${percent(average)}, at most ${percent(highest)}` : percent(average));
  const parts = [
    `Processor ${peak(sample.cpu, sample.cpu_max)}`,
    `memory ${peak(sample.memory, sample.memory_max)}`,
    `${sample.free} of ${sample.devices} devices free`,
  ];
  if (sample.starting) parts.push('a device was starting');
  return `${span}: ${parts.join(', ')}.`;
}

/** The reading a key moves to, from `index` (or none shown) among `count`; undefined to hide. */
function stepReading(index, key, count) {
  if (count === 0) return undefined;
  switch (key) {
    case 'ArrowDown':
    case 'ArrowLeft': return index === undefined ? count - 1 : Math.max(0, index - 1);
    case 'ArrowUp':
    case 'ArrowRight': return index === undefined ? count - 1 : Math.min(count - 1, index + 1);
    case 'Home': return 0;
    case 'End': return count - 1;
    case 'Escape': return undefined;
    default: return index;
  }
}

function chart(host, data, boxWidth) {
  const { from, to, step } = data;
  const model = chartModel(host.samples, from, to, step, boxWidth);
  const right = boxWidth - BOX.right;
  const figure = element('section', 'resource');
  const title = element('div', 'host-title');
  const heading = element('div');
  heading.append(element('h2', '', host.name));
  heading.append(element('span', host.connected ? 'state connected' : 'state', host.connected ? 'Connected' : 'Not connected'));
  title.append(heading);
  const legend = element('div', 'legend');
  legend.append(element('span', 'key cpu', 'Processor'), element('span', 'key memory', 'Memory'));
  title.append(legend);
  figure.append(title);

  const reading = element('p', 'reading');
  reading.setAttribute('aria-live', 'polite');
  figure.append(reading);

  const label = `${host.name}: processor and memory use over the last ${RANGES.find((r) => r.id === data.range)?.label || data.range}`;
  const drawing = svg('svg', {
    viewBox: `0 0 ${boxWidth} ${BOX.height}`,
    class: 'chart',
    role: 'group',
    tabindex: 0,
    'aria-label': host.samples.length
      ? `${label}. Left and Right or Down and Up move between readings, Home and End go to the oldest and latest, Escape hides the reading.`
      : `${label}: no readings in this range.`,
  });
  focusable(drawing, `chart:${host.id}`);
  for (const value of [0, 50, 100]) {
    const at = model.y(value);
    drawing.append(svg('line', { class: 'grid', x1: BOX.left, x2: right, y1: at, y2: at }));
    const text = svg('text', { class: 'axis', x: BOX.left - 6, y: at + 4, 'text-anchor': 'end' });
    text.textContent = `${value}%`;
    drawing.append(text);
  }
  // Busy from 70%, overloaded above 80%: the card's thresholds.
  for (const value of [70, 80]) {
    const at = model.y(value);
    drawing.append(svg('line', { class: `threshold t${value}`, x1: BOX.left, x2: right, y1: at, y2: at }));
  }
  for (const [index, t] of [from, from + (to - from) / 2, to].entries()) {
    const at = BOX.left + ((t - from) / (to - from)) * (right - BOX.left);
    const text = svg('text', { class: 'axis', x: at, y: BOX.height - 6, 'text-anchor': ['start', 'middle', 'end'][index] });
    text.textContent = (data.range === '7d' ? DAY : TIME).format(new Date(t * 1000));
    drawing.append(text);
  }
  drawing.append(svg('path', { class: 'series memory', d: model.memory }));
  drawing.append(svg('path', { class: 'series cpu', d: model.cpu }));
  const marker = svg('g', { class: 'marker', visibility: 'hidden' });
  const rule = svg('line', { class: 'rule', y1: BOX.top, y2: BOX.height - BOX.bottom });
  const cpuDot = svg('circle', { class: 'dot cpu', r: 3.5 });
  const memoryDot = svg('circle', { class: 'dot memory', r: 3.5 });
  marker.append(rule, memoryDot, cpuDot);
  drawing.append(marker);
  if (!host.samples.length) figure.append(element('p', 'empty', 'No readings in this range.'));

  const indexOf = () => {
    const t = readings.get(host.id);
    const found = model.points.findIndex((point) => point.sample.t === t);
    return found < 0 ? undefined : found;
  };
  const show = (index) => {
    if (index === undefined) {
      readings.delete(host.id);
      marker.setAttribute('visibility', 'hidden');
      reading.textContent = '';
      return;
    }
    const point = model.points[index];
    readings.set(host.id, point.sample.t);
    for (const node of [rule]) {
      node.setAttribute('x1', point.x.toFixed(1));
      node.setAttribute('x2', point.x.toFixed(1));
    }
    cpuDot.setAttribute('cx', point.x.toFixed(1));
    cpuDot.setAttribute('cy', point.cpu.toFixed(1));
    memoryDot.setAttribute('cx', point.x.toFixed(1));
    memoryDot.setAttribute('cy', point.memory.toFixed(1));
    marker.setAttribute('visibility', 'visible');
    reading.textContent = readingText(point.sample, step);
  };
  drawing.addEventListener('keydown', (event) => {
    if (event.defaultPrevented || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (!['ArrowLeft', 'ArrowRight', 'ArrowDown', 'ArrowUp', 'Home', 'End', 'Escape'].includes(event.key)) return;
    event.preventDefault();
    show(stepReading(indexOf(), event.key, model.points.length));
  });
  drawing.addEventListener('focus', () => {
    if (indexOf() === undefined && model.points.length) show(model.points.length - 1);
  });
  // A chart taken off the page by a refresh loses focus on its way out (Chrome says so while the
  // chart is still on the page): its reading stays, for the chart that replaces it.
  drawing.addEventListener('blur', () => {
    if (!redrawing) show(undefined);
  });
  drawing.addEventListener('pointermove', (event) => {
    if (!model.points.length || typeof drawing.getBoundingClientRect !== 'function') return;
    const bounds = drawing.getBoundingClientRect();
    const at = ((event.clientX - bounds.left) / bounds.width) * boxWidth;
    let nearest = 0;
    for (const [index, point] of model.points.entries()) {
      if (Math.abs(point.x - at) < Math.abs(model.points[nearest].x - at)) nearest = index;
    }
    show(nearest);
  });
  drawing.addEventListener('pointerleave', () => {
    if (document.activeElement !== drawing) show(undefined);
  });
  figure.append(drawing);
  // A reading shown before the refresh stays shown.
  if (indexOf() !== undefined) show(indexOf());
  else readings.delete(host.id);
  return figure;
}

/**
 * The hosts to chart, with the connections of one computer (`computer` in the fleet's list) as
 * one: they report the same processor and memory, so only their devices add up.
 */
function chartHosts(hosts) {
  const computers = new Map((lastFleet?.hosts ?? []).map((host) => [host.id, host.computer]));
  const groups = new Map();
  for (const host of hosts) {
    const key = computers.get(host.id) ?? host.id;
    groups.set(key, [...groups.get(key) ?? [], host]);
  }
  return [...groups.values()].map((group) => {
    if (group.length === 1) return group[0];
    const samples = new Map();
    for (const sample of group.flatMap((host) => host.samples)) {
      const same = samples.get(sample.t);
      samples.set(sample.t, !same ? sample : {
        ...same,
        cpu_max: Math.max(same.cpu_max, sample.cpu_max), memory_max: Math.max(same.memory_max, sample.memory_max),
        free: same.free + sample.free, devices: same.devices + sample.devices, starting: same.starting || sample.starting,
      });
    }
    return {
      ...group[0], name: group.map((host) => host.name).join(', '), connected: group.some((host) => host.connected),
      samples: [...samples.values()].sort((first, second) => first.t - second.t),
    };
  });
}

function setRange(next) {
  if (range === next || !RANGES.some(option => option.id === next)) return;
  range = next;
  readings.clear();
  renderRanges();
  publishDashboard();
  refreshResources();
}

function renderRanges() {
  rangesView.replaceChildren();
  for (const option of RANGES) {
    const node = button(option.label, true, () => setRange(option.id), `range:${option.id}`);
    node.setAttribute('aria-pressed', String(option.id === range));
    rangesView.append(node);
  }
}

function renderResources(data) {
  resources = data;
  rerender(() => {
    renderRanges();
    chartsView.replaceChildren();
    if (data.hosts.length === 0) {
      chartsView.append(element('p', 'detail', 'No Mac is connected or has reported its load in the last 30 days.'));
    }
    const width = chartWidth();
    for (const host of chartHosts(data.hosts)) chartsView.append(chart(host, data, width));
  });
}

// MARK: Refreshing

/** Shows the view the address names, once this browser is a member. */
function showSections() {
  resourceRequest++;
  const showResources = location.hash === '#resources';
  const showBuilds = joined && lastFleet?.accounts && (location.hash === '#builds' || /^#comment-\d+$/.test(location.hash));
  const showRuns = joined && lastFleet?.accounts && location.hash === '#runs';
  const showSessions = joined && /^#sessions(?:$|[/?])/.test(location.hash);
  sessionsView.hidden = !showSessions;
  macsView.hidden = !joined || (dashboardFeatures.search && location.hash === '#search') || showResources || !!showBuilds || !!showRuns || showSessions;
  document.getElementById('builds').hidden = !showBuilds;
  document.getElementById('runs').hidden = !showRuns;
  resourcesView.hidden = !joined || !showResources;
  buildLibrary?.show(showBuilds, lastFleet);
  runHistory?.show(showRuns, lastFleet);
  return showResources;
}

/** Reselecting a list should not restart its requests. From a report, clear the query in place. */
function openList(href) {
  if (!joined || !lastFleet?.accounts || location.pathname !== '/' ||
      (href !== '/#builds' && href !== '/#runs')) return false;
  if (!location.search) return href === '/' + location.hash;
  history.pushState(null, '', href);
  readFinding();
  showView();
  return true;
}

function showView() {
  previousHash = location.hash;
  const showResources = showSections();
  const builds = !document.getElementById('builds').hidden;
  const runs = !document.getElementById('runs').hidden;
  for (const [id, current] of [['tab-macs', !macsView.hidden], ['tab-sessions', !sessionsView.hidden], ['tab-builds', builds], ['tab-runs', runs], ['tab-resources', showResources]]) {
    const tab = document.getElementById(id);
    if (current) tab.setAttribute('aria-current', 'page');
    else tab.removeAttribute('aria-current');
  }
  if (joined && showResources) refreshResources();
  if (joined && !dashboard) renderSessions(lastFleet);
  publishDashboard();
}

async function signedOut(response) {
  joined = false;
  resources = null;
  readings.clear();
  const signIn = document.getElementById('account-link');
  // A person who asked for a page comes back to it; one who only opened the hub gets its first page.
  const here = location.pathname + location.search + location.hash;
  signIn.href = here === '/' ? '/account' : `/account?next=${encodeURIComponent(here)}`;
  signIn.hidden = false;
  document.getElementById('workspace').textContent = 'Tether fleet';
  document.getElementById('workspace-logo').src = '/fleet-icon.png';
  lastFleet = null;
  showSections();
  memberView.hidden = true;
  viewsNav.hidden = true;
  hostsView.replaceChildren();
  devicesView.replaceChildren();
  waitingList.replaceChildren();
  sessionList.replaceChildren();
  endedSessions.clear();
  chartsView.replaceChildren();
  const edit = document.getElementById('edit-device');
  if (edit.open) edit.close();
  publishDashboard();
  say(await errorText(response, 'Open the invite link you were given to join this fleet.'));
}

async function refresh() {
  if (busy) return;
  const request = ++fleetRequest;
  // Answers can arrive out of order: one is dropped only once a later request's answer is shown.
  const outdated = () => request < fleetShown;
  try {
    const response = await fetch('/api/fleet', { cache: 'no-store' });
    if (outdated()) return;
    if (response.status === 401) {
      fleetShown = request;
      await signedOut(response);
      return;
    }
    if (!response.ok) {
      const reason = await errorText(response, 'The hub did not answer.');
      if (!outdated()) say(reason);
      return;
    }
    const fleet = await response.json();
    if (outdated()) return;
    fleetShown = request;
    if (message.textContent.startsWith(NO_ANSWER)) say('');
    render(fleet);
  } catch {
    // The dashboard's banner says so, on every page; without it the page says it itself.
    if (!dashboard && !outdated()) say(NO_ANSWER);
  }
}

async function refreshResources() {
  if (busy || resourcesView.hidden) return;
  const request = ++resourceRequest;
  try {
    const response = await fetch(`/api/resources?range=${encodeURIComponent(range)}`, { cache: 'no-store' });
    if (request !== resourceRequest) return;
    if (response.status === 401) {
      await signedOut(response);
      return;
    }
    if (!response.ok) {
      say(await errorText(response, 'The hub did not answer.'));
      return;
    }
    const data = await response.json();
    if (request === resourceRequest) renderResources(data);
  } catch {
    if (request === resourceRequest && !dashboard) say(NO_ANSWER);
  }
}

searchField.addEventListener('input', () => {
  finding = { ...finding, words: searchField.value };
  refind();
});
versionField.addEventListener('change', () => {
  finding = { ...finding, version: versionField.value };
  refind();
});
showHidden.addEventListener('change', () => { if (lastFleet) render(lastFleet); });
favoritesField.addEventListener('change', () => {
  finding = { ...finding, favorites: favoritesField.checked || undefined };
  refind();
});
factorField.addEventListener('change', () => {
  finding = { ...finding, factor: factorField.value || undefined };
  refind();
});
for (const [field, key] of [[groupingField, 'group'], [availabilityField, 'availability']]) {
  field.addEventListener('change', () => {
    finding = { ...finding, [key]: field.value };
    refind();
  });
}

document.getElementById('leave').addEventListener('click', async () => {
  const leave = document.getElementById('leave');
  if (leave.disabled) return;
  leave.disabled = true;
  try {
    let target;
    if (lastFleet?.accounts) {
      try {
        const response = await fetch('/api/account', { mode: 'same-origin', redirect: 'error', cache: 'no-store' });
        const address = response.ok && (await response.json()).signOutUrl;
        if (address) {
          const url = new URL(address);
          const local = url.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
          if (!url.username && !url.password && (url.protocol === 'https:' || local)) target = url.href;
        }
      } catch { /* A missing proxy address must not prevent local sign-out. */ }
    }
    const result = await post('/api/leave', {});
    if (!result.ok) { say(await errorText(result, 'Could not sign out.')); return; }
    if (target) location.replace(target);
    else await refresh();
  } catch { say(NO_ANSWER_CHANGE); }
  finally { leave.disabled = false; }
});

if (typeof addEventListener === 'function') {
  addEventListener('hashchange', () => {
    if (previousHash === location.hash) return;
    showView();
  });
  addEventListener('popstate', () => {
    readFinding();
    showView();
    if (lastFleet && !dashboard && !macsView.hidden) render(lastFleet);
  });
  let resizing = 0;
  addEventListener('resize', () => {
    clearTimeout(resizing);
    resizing = setTimeout(() => {
      if (resources && !resourcesView.hidden) renderResources(resources);
    }, 150);
  });
}
renderRanges();
readFinding();

joinFromLink().finally(() => {
  refresh().finally(() => { document.getElementById('loading').hidden = true; });
  showView();
  // Only the timers rest in a hidden tab: a page opened in the background still loads.
  setInterval(() => { if (!document.hidden) refresh(); }, 5000);
  setInterval(() => { if (!document.hidden) refreshResources(); }, 60000);
  document.addEventListener?.('visibilitychange', () => {
    if (document.hidden) return;
    refresh();
    refreshResources();
  });
});
