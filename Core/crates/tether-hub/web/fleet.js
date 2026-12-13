// The fleet page: joins with an invite link, lists the Macs with their load and devices, shows
// each Mac's processor and memory use over time, and opens a device in the hub's copy of the
// browser page under /h/<id>/, asking that Mac for a pairing code first when this browser is not
// paired with it yet.
//
// The page is left open on a wall or in a tab: it refreshes the Macs every five seconds and the
// charts every minute, keeps every box the same size whatever the numbers say, and puts keyboard
// focus back where it was after each refresh.
'use strict';

const message = document.getElementById('message');
const hostsView = document.getElementById('hosts');
const resourcesView = document.getElementById('resources');
const chartsView = document.getElementById('charts');
const rangesView = document.getElementById('ranges');
const memberView = document.getElementById('member');
const viewsNav = document.getElementById('views');
let busy = false;

const SVG = 'http://www.w3.org/2000/svg';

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
  + 'Whoever runs the hub can give it the page with --web-root (see the fleet guide).';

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

/**
 * Who holds a device on a Mac that keeps one person per device, in words that tell the states
 * apart without colour: free; yours; in use by a named member, by someone at that Mac or by an
 * agent; or waiting for its holder, with the time left. `me` is the member's own id.
 */
function sessionText(session, me, now) {
  if (!session || typeof session !== 'object') return 'Free';
  const mine = session.holder === 'member' && session.member && session.member.id === me;
  const holder = mine ? 'you'
    : session.holder === 'member' ? (session.member && session.member.name) || 'a member'
    : session.holder === 'local' ? 'someone at that Mac'
    : session.holder === 'agent' ? 'an agent' : 'someone';
  if (session.state === 'waiting' && typeof session.until === 'number') {
    const left = span(session.until - now);
    return mine ? `Yours, kept for you for ${left} more` : `Waiting for ${holder}, ${left} left`;
  }
  const since = typeof session.since === 'number' ? ` for ${span(now - session.since)}` : '';
  if (mine) return `Yours${since}`;
  if (session.holder === 'agent') return `An agent is driving it${since}`;
  return `In use by ${holder}${since}`;
}

/** What a Mac's card says, worked out apart from drawing it. */
function cardModel(host, now) {
  const load = host.load && !host.load.stale ? host.load : null;
  const parts = [];
  if (host.connected) {
    parts.push('Connected');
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
  }
  return {
    state: parts.join(' · '),
    level,
    levelText: LEVELS[level] || LEVELS.unknown,
    note,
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

function card(host, canOpen, now, me) {
  const model = cardModel(host, now);
  const section = element('section', 'host');
  const title = element('div', 'host-title');
  const heading = element('div');
  heading.append(element('h2', '', host.name));
  heading.append(element('span', host.connected ? 'state connected' : 'state', model.state));
  title.append(heading, button('Open Mac', host.connected && canOpen, () => open(host, null), `open:${host.id}`));
  section.append(title);

  const metrics = element('dl', 'metrics');
  const mark = element('div', 'metric load');
  mark.append(element('dt', '', 'Load'));
  const markValue = element('dd', `mark ${model.level}`, model.levelText);
  mark.append(markValue);
  metrics.append(mark, metric('Processor', model.cpu), metric('Memory', model.memory), metric('Free devices', model.free));
  section.append(metrics);
  section.append(element('p', 'note', model.note));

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
      if (host.sessions === true) {
        label.append(element('div', 'detail session', sessionText(device.session, me, now)));
      }
      row.append(label, button('Open', canOpen, () => open(host, device), `open:${host.id}:${device.id}`));
      list.append(row);
    }
    if (host.devices.length === 0) list.append(element('li', 'detail', 'No devices.'));
    section.append(list);
  }
  return section;
}

function render(fleet) {
  memberView.hidden = false;
  viewsNav.hidden = false;
  const canOpen = fleet.page !== false;
  if (!canOpen) say(NO_PAGE);
  document.getElementById('member-name').textContent = `Joined as ${fleet.member}`;
  const now = typeof fleet.now === 'number' ? fleet.now : Date.now() / 1000;
  rerender(() => {
    hostsView.replaceChildren();
    if (fleet.hosts.length === 0) {
      hostsView.append(element('p', 'detail', 'No Macs have been added to this fleet yet.'));
    }
    for (const host of fleet.hosts) hostsView.append(card(host, canOpen, now, fleet.member_id));
  });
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
    case 'ArrowLeft': return index === undefined ? count - 1 : Math.max(0, index - 1);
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
      ? `${label}. Left and Right move between readings, Home and End go to the oldest and latest, Escape hides the reading.`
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
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End', 'Escape'].includes(event.key)) return;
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

function renderRanges() {
  rangesView.replaceChildren();
  for (const option of RANGES) {
    const node = button(option.label, true, () => {
      if (range === option.id) return;
      range = option.id;
      readings.clear();
      renderRanges();
      refreshResources();
    }, `range:${option.id}`);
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
    for (const host of data.hosts) chartsView.append(chart(host, data, width));
  });
}

// MARK: Refreshing

function showView() {
  const showResources = location.hash === '#resources';
  hostsView.hidden = showResources;
  resourcesView.hidden = !showResources;
  for (const [id, current] of [['tab-macs', !showResources], ['tab-resources', showResources]]) {
    const tab = document.getElementById(id);
    if (current) tab.setAttribute('aria-current', 'page');
    else tab.removeAttribute('aria-current');
  }
  if (showResources) refreshResources();
}

async function signedOut(response) {
  memberView.hidden = true;
  viewsNav.hidden = true;
  hostsView.replaceChildren();
  chartsView.replaceChildren();
  say(await errorText(response, 'Open the invite link you were given to join this fleet.'));
}

async function refresh() {
  if (busy) return;
  try {
    const response = await fetch('/api/fleet', { cache: 'no-store' });
    if (response.status === 401) {
      await signedOut(response);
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

async function refreshResources() {
  if (busy || resourcesView.hidden) return;
  try {
    const response = await fetch(`/api/resources?range=${encodeURIComponent(range)}`, { cache: 'no-store' });
    if (response.status === 401) {
      await signedOut(response);
      return;
    }
    if (!response.ok) {
      say(await errorText(response, 'The hub did not answer.'));
      return;
    }
    renderResources(await response.json());
  } catch {
    say('The hub did not answer.');
  }
}

document.getElementById('leave').addEventListener('click', async () => {
  await post('/api/leave', {});
  await refresh();
});

if (typeof addEventListener === 'function') {
  addEventListener('hashchange', showView);
  let resizing = 0;
  addEventListener('resize', () => {
    clearTimeout(resizing);
    resizing = setTimeout(() => {
      if (resources && !resourcesView.hidden) renderResources(resources);
    }, 150);
  });
}
renderRanges();

joinFromLink().finally(() => {
  refresh();
  showView();
  setInterval(refresh, 5000);
  setInterval(refreshResources, 60000);
});
