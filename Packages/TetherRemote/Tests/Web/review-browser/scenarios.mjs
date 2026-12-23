// Mounted App regression scenarios (39 total: 12 core, 8 extended, 7 same-device handover, 12 pending requests).
// Keeps the real App, inspector, mirror, devices, pageSessions, and reconnect lifecycle intact;
// only the four review tools return synthetic fixtures and navigator.clipboard is stubbed locally.

import { IPHONE_ID } from '@tether-review-web-src/demo/screens.ts';
import { DemoClient } from '@tether-review-web-src/demo/client.ts';
import { Connection } from '@tether-review-web-src/lib/connection.ts';
import { pageSessions } from '@tether-review-web-src/components/Sessions.tsx';
import { DEFAULT_READY_TIMEOUT_MS, SCENARIO_NAMES, validateScenarioRegistry } from './manifest.mjs';

const REVIEW_TOOLS = new Set(['list_reviews', 'get_review', 'save_review', 'describe_ui']);
const PNG_1X1 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=';
const CREATED_AT = '2026-01-01T12:00:00Z';
const NO_CONTEXT = Object.freeze({
  includeScreenshot: false, includeCrops: false, includeElements: false, includeNetwork: false, includeLogs: false,
});

const check = (cond, msg) => { if (!cond) throw new Error(msg); };
// A background browser can suspend drawing even when an iframe reports itself
// as visible. Keep checking the DOM against the original deadline in that case.
const nextFrame = () => new Promise((resolve) => {
  const frame = requestAnimationFrame(() => {
    clearTimeout(timer);
    resolve();
  });
  const timer = setTimeout(() => {
    cancelAnimationFrame(frame);
    resolve();
  }, 50);
});
const settle = async () => {
  await Promise.resolve();
  await nextFrame();
  await nextFrame();
  await new Promise((r) => setTimeout(r, 0));
};
const reply = (data) => ({
  type: 'tool', text: typeof data === 'string' ? data : JSON.stringify(data),
  isError: false, truncated: false, images: [],
});
const makeRecord = (id, deviceId) => ({
  id, deviceId, deviceName: 'Test Phone', deviceKind: 'simulator', editToken: `${id}-1`,
  prompt: `Subject ${id}`, createdAt: CREATED_AT, outcome: 'submitted', context: { ...NO_CONTEXT },
  screens: [{ index: 1, size: { width: 402, height: 874 }, scale: 1, imageFile: '', elements: [] }],
  notes: [{
    number: 1, screenIndex: 1, kind: 'bug', text: `Note on ${id}`, status: 'resolved',
    resolution: { summary: 'Fixed' }, shapes: [], elements: [], linkedNotes: [],
  }],
});
const toSummary = (rec) => ({
  ...rec,
  screenCount: rec.screens.length,
  noteCount: rec.notes.length,
  openNotes: rec.notes.filter((n) => n.status === 'open').length,
  resolvedNotes: rec.notes.filter((n) => n.status === 'resolved').length,
  acceptedNotes: rec.notes.filter((n) => n.status === 'accepted').length,
  needsUserNotes: rec.notes.filter((n) => n.status === 'needsUser').length,
  firstScreenFile: rec.context.includeScreenshot ? rec.screens[0]?.imageFile || null : null,
});
const storageHas = (storage, needle) => {
  for (let i = 0; i < storage.length; i += 1) {
    const k = storage.key(i);
    if (k !== null && storage.getItem(k)?.includes(needle)) return true;
  }
  return false;
};

export function createMountedReviewHarness({ readyTimeoutMs = DEFAULT_READY_TIMEOUT_MS } = {}) {
  const calls = [];
  const deferred = [];
  const records = new Map();
  const clipboard = [];
  const uncaughtErrors = [];
  const injectedEvents = [];
  const streamIdsByDevice = new Map();
  let latestDevices = [];
  let deviceDecorator = null;
  let pendingList = [];
  let agentSeq = 0;
  let socket = null;
  let connection = null;
  let firstDevice = null;

  const onError = (e) => uncaughtErrors.push(String(e?.error?.message || e?.message || 'Uncaught error'));
  const onReject = (e) => uncaughtErrors.push(e?.reason instanceof Error ? e.reason.message : String(e?.reason ?? 'Unhandled rejection'));
  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onReject);

  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText: async (text) => { clipboard.push(String(text)); } },
  });
  // Demo boot installs in-memory MemoryStorage for localStorage and sessionStorage.
  localStorage.setItem('tether.remote.selectedDevice', IPHONE_ID);
  localStorage.setItem('tether.remote.toolsOpen', 'true');
  localStorage.setItem('tether.remote.toolsTab', 'review');

  const origAttach = DemoClient.prototype.attach;
  DemoClient.prototype.attach = function patchedAttach(opened) {
    socket = opened;
    return origAttach.call(this, opened);
  };

  const origReceive = DemoClient.prototype.receive;
  DemoClient.prototype.receive = function patchedReceive(bytes, nowUs) {
    const raw = origReceive.call(this, bytes, nowUs);
    const events = raw.map((event) => {
      if (event?.type === 'devices' && Array.isArray(event.devices)) {
        latestDevices = event.devices.map((d) => ({ ...d }));
        return deviceDecorator
          ? { ...event, devices: deviceDecorator(latestDevices.map((d) => ({ ...d }))) }
          : event;
      }
      if (event?.type === 'reply' && event.result?.type === 'streamStarted' && event.result.info?.deviceId) {
        streamIdsByDevice.set(event.result.info.deviceId, event.result.info.streamId);
      }
      return event;
    });
    return injectedEvents.length ? [...events, ...injectedEvents.splice(0)] : events;
  };

  const origRequest = Connection.prototype.request;
  Connection.prototype.request = function patchedRequest(build) {
    const message = build(0);
    if (message?.type !== 'callTool' || !REVIEW_TOOLS.has(message.tool)) return origRequest.call(this, build);
    connection = this;
    const { tool, deviceId } = message;
    firstDevice ??= deviceId;
    const args = JSON.parse(message.argumentsJson);
    calls.push({ tool, deviceId, args });
    if (!records.has(deviceId)) records.set(deviceId, ['r1', 'r2'].map((id) => makeRecord(id, deviceId)));
    const list = records.get(deviceId);

    const gate = deferred.find((d) => !d.used && d.tool === tool && d.predicate(args));
    if (gate) { gate.used = true; return gate.promise; }
    if (tool === 'describe_ui') return Promise.resolve(reply({ elements: [] }));
    if (tool === 'list_reviews') {
      return Promise.resolve(reply({
        reviews: list.map(toSummary),
        pending: pendingList.filter((item) => item.deviceId === deviceId),
      }));
    }
    if (tool === 'get_review') {
      const target = list.find((r) => r.id === (args.id ?? args.review_id));
      return Promise.resolve(reply(target));
    }
    if (!args.review_id) {
      if (args.request_id) {
        const idx = pendingList.findIndex((item) => item.id === args.request_id && item.deviceId === deviceId);
        if (idx < 0) return Promise.resolve({ ...reply('No matching pending review request.'), isError: true });
        pendingList.splice(idx, 1);
      }
      if (args.outcome === 'declined') return Promise.resolve(reply('Declined the review request.'));
      if (args.outcome === 'approved' && !args.notes?.length) return Promise.resolve(reply('Approved the screen with no notes.'));
      const highest = list.reduce((max, rec) => {
        const m = /^r(\d+)$/.exec(rec.id);
        return m ? Math.max(max, Number(m[1])) : max;
      }, 0);
      const id = `r${highest + 1}`;
      const created = {
        id, deviceId, deviceName: 'Test Phone', deviceKind: 'simulator', editToken: `${id}-1`,
        prompt: args.prompt ?? null, createdAt: CREATED_AT, outcome: args.outcome ?? 'submitted',
        context: args.context ?? { ...NO_CONTEXT },
        screens: [{ index: 1, size: { width: 402, height: 874 }, scale: 1, imageFile: '', elements: [] }],
        notes: (args.notes ?? []).map((n) => ({
          number: n.number, screenIndex: 1, kind: n.kind ?? 'change', text: n.text ?? '',
          status: 'open', resolution: null, shapes: n.shapes ?? [], elements: n.elements ?? [],
          linkedNotes: n.linked_notes ?? [],
        })),
      };
      list.unshift(created);
      return Promise.resolve(reply(created));
    }
    const target = list.find((r) => r.id === (args.id ?? args.review_id));
    if (!target) return Promise.resolve({ ...reply('Unexpected write'), isError: true });
    if (args.remove) {
      const idx = list.indexOf(target);
      if (idx >= 0) list.splice(idx, 1);
      return Promise.resolve(reply(`Deleted review ${target.id}.`));
    }
    target.editToken = `${target.editToken}-next`;
    if (args.note_status) target.notes[0].status = args.note_status.status;
    if (args.notes?.[0]) target.notes[0].text = args.notes[0].text;
    return Promise.resolve(reply(target));
  };

  const writes = () => calls.filter((c) => c.tool === 'save_review');
  const panel = () => document.querySelector('#panel-review');
  const overlay = () => document.querySelector('#review-overlay');
  const find = (text, scope = panel()) => [...(scope?.querySelectorAll('button') ?? [])].find((b) => b.textContent?.trim() === text) ?? null;
  const row = (id) => [...(panel()?.querySelectorAll('button') ?? [])].find((b) => b.textContent?.includes(`Subject ${id}`)) ?? null;
  const rowAction = (id, title) => row(id)?.closest('.group')?.querySelector(`button[title="${title}"]`) ?? null;
  const byTitle = (title, scope = document) => scope?.querySelector(`button[title="${title}"]`) ?? null;
  const byLabel = (label, scope = document) => scope?.querySelector(`button[aria-label="${label}"]`) ?? null;
  const otherDevice = () => [...document.querySelectorAll('[data-device-id]')].find(
    (b) => b.dataset.deviceId !== firstDevice && b.dataset.state === 'booted',
  ) ?? null;
  const makePending = (id, message, deviceId = firstDevice, clientName = null) => ({
    id, deviceId, deviceName: 'Test Phone', ...(clientName ? { clientName } : {}), createdAt: CREATED_AT, message,
  });
  const agentCall = (id, outcome, deviceId = firstDevice) => {
    const startedAtMs = Date.now() + (++agentSeq);
    return {
      id, tool: 'request_review', summary: 'Request visual review', deviceId,
      startedAtMs,
      ...(outcome !== 'running' ? { finishedAtMs: startedAtMs + 1 } : {}),
      outcome, byThisClient: false,
    };
  };
  const unrelatedCall = (id, deviceId = firstDevice) => {
    const startedAtMs = Date.now() + (++agentSeq);
    return {
      id, tool: 'tap', summary: 'Tap screen', deviceId,
      startedAtMs, finishedAtMs: startedAtMs + 1,
      outcome: 'succeeded', byThisClient: false,
    };
  };

  async function waitFor(get, desc, timeoutMs = readyTimeoutMs) {
    const deadline = performance.now() + timeoutMs;
    while (true) {
      const value = get();
      if (value) return value;
      if (performance.now() >= deadline) throw new Error(`Timed out waiting for ${desc}`);
      await nextFrame();
    }
  }
  function deferNext(tool, predicate = () => true) {
    let resolve; let reject;
    const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
    const slot = { tool, predicate, resolve, reject, promise, used: false };
    deferred.push(slot);
    return slot;
  }
  async function click(btn, desc) {
    check(btn && !btn.disabled, `Unavailable ${desc}`);
    btn.click();
    await nextFrame();
  }
  async function type(input, text, desc = 'input') {
    check(input, `Missing ${desc}`);
    const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value')?.set;
    check(set, `Cannot set value on ${desc}`);
    set.call(input, text);
    input.dispatchEvent(new Event('input', { bubbles: true }));
    await nextFrame();
    await waitFor(() => input.value === text, `${desc} value`);
  }
  async function openEdit(id = 'r1') {
    await click(rowAction(id, 'Edit Annotations'), `Edit ${id}`);
    await waitFor(() => find('Save Changes'), `edit form for ${id}`);
  }
  async function changeDraft(text, id = 'r1') {
    await openEdit(id);
    await click(byTitle('Edit Note (⏎)', panel()), 'Edit Note');
    const input = await waitFor(() => document.querySelector('textarea[placeholder^="Describe"]'), 'note textarea');
    await type(input, text, 'note textarea');
    return input;
  }
  async function switchDevice() {
    const another = await waitFor(otherDevice, 'second booted device');
    const targetId = another.dataset.deviceId;
    const before = calls.length;
    await click(another, `device ${targetId}`);
    await waitFor(() => calls.slice(before).some((c) => c.deviceId === targetId && c.tool === 'list_reviews'), `list for ${targetId}`);
    await waitFor(() => row('r1') && !byTitle('Refresh Reviews', panel())?.disabled, `reviews for ${targetId}`);
  }
  // Review now lives in More Actions. Check that the actual command becomes
  // enabled after each connection and exercise the same menu to leave an edit.
  async function reviewCommand(label, select = false) {
    const trigger = document.querySelector('#button-more-actions');
    await click(trigger, 'More Actions');
    const item = await waitFor(() => [...document.querySelectorAll('[role="menuitem"]')].find(
      (el) => el.textContent.trim() === label && el.getClientRects().length &&
        !el.matches(':disabled, [data-disabled], [aria-disabled="true"]'),
    ), `enabled ${label}`);
    await click(select ? item : trigger, select ? label : 'Close More Actions');
    await waitFor(() => !item.isConnected, 'More Actions closed');
  }
  async function disconnect() {
    const prev = socket;
    check(prev?.readyState === 1 && typeof prev.onclose === 'function', 'Expected connected demo socket');
    const lists = calls.filter((c) => c.tool === 'list_reviews').length;
    prev.close();
    prev.onclose(new CloseEvent('close', { code: 1006 }));
    await waitFor(() => Boolean(
      socket !== prev && socket?.readyState === 1 && connection?.isConnected &&
      row('r1') &&
      !byTitle('Refresh Reviews', panel())?.disabled &&
      calls.filter((c) => c.tool === 'list_reviews').length > lists,
    ), 'reconnected list');
    await reviewCommand('Review Screen');
    await settle();
  }
  async function hold(kind, sinceMs = 12000, options = {}) {
    const holder = kind === 'person' ? { kind, name: 'Test person' } : { kind };
    pageSessions.book.apply(kind ? [{ deviceId: firstDevice, sinceMs, holder, ...options }] : [], Date.now(), 14);
    await settle();
  }
  async function claimHold(sinceMs = 12000, expectedId = 'r1') {
    const before = calls.length;
    await hold('you', sinceMs);
    await waitFor(
      () => calls.slice(before).some((c) => c.tool === 'list_reviews') && Boolean(row(expectedId)) && !byTitle('Refresh Reviews', panel())?.disabled,
      `review ${expectedId} after claim`,
    );
    await settle();
  }
  async function pushAgents(activity, replaces = false) {
    check(socket?.readyState === 1 && typeof socket.deliver === 'function', 'Expected connected demo socket');
    injectedEvents.push({
      type: 'agents',
      server: { status: 'running', agents: 1 },
      driving: [],
      replaces,
      activity,
      setup: [],
    });
    socket.deliver();
    await settle();
  }
  async function pushDevices(decorator, extraEvents = []) {
    check(socket?.readyState === 1 && typeof socket.deliver === 'function', 'Expected connected demo socket');
    check(latestDevices.length > 0, 'Expected demo devices inventory before pushDevices');
    deviceDecorator = decorator;
    const decorated = decorator ? decorator(latestDevices.map((d) => ({ ...d }))) : latestDevices.map((d) => ({ ...d }));
    for (const ev of extraEvents) injectedEvents.push(ev);
    injectedEvents.push({ type: 'devices', devices: decorated });
    socket.deliver();
    await settle();
  }
  const checkTokenHidden = (tokens) => {
    const html = document.body.innerHTML;
    for (const token of tokens) {
      check(!html.includes(token), `Registration token leaked into DOM: ${token}`);
      check(!storageHas(localStorage, token), `Registration token leaked into localStorage: ${token}`);
      check(!storageHas(sessionStorage, token), `Registration token leaked into sessionStorage: ${token}`);
      check(!clipboard.some((item) => item.includes(token)), `Registration token leaked into clipboard: ${token}`);
    }
  };
  async function drawRectNote(text) {
    const svg = await waitFor(() => document.querySelector('#review-overlay svg'), 'review overlay svg');
    const box = svg.getBoundingClientRect();
    check(box.width > 0 && box.height > 0, 'Review overlay svg has zero size');
    const origCapture = svg.setPointerCapture;
    svg.setPointerCapture = () => {};
    try {
      const at = (fx, fy) => ({
        bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', button: 0, buttons: 1,
        clientX: box.left + box.width * fx,
        clientY: box.top + box.height * fy,
      });
      svg.dispatchEvent(new PointerEvent('pointerdown', at(0.2, 0.25)));
      await nextFrame();
      svg.dispatchEvent(new PointerEvent('pointermove', at(0.65, 0.45)));
      await nextFrame();
      svg.dispatchEvent(new PointerEvent('pointerup', { ...at(0.65, 0.45), buttons: 0 }));
      await nextFrame();
    } finally {
      if (Object.hasOwn(svg, 'setPointerCapture')) delete svg.setPointerCapture;
      else svg.setPointerCapture = origCapture;
    }
    const input = await waitFor(() => document.querySelector('textarea[placeholder^="Describe"]'), 'new note textarea');
    await type(input, text, 'new note textarea');
    return input;
  }

  const scenarios = {
    async visible() {
      const p = panel();
      check(p && p.getClientRects().length > 0 && p.closest('[hidden]') === null, 'Review panel is hidden');
      check(Boolean(row('r1') && row('r2')), 'Expected r1 and r2 in list');
    },
    async tabs() {
      await click(document.querySelector('#tab-info'), 'Info tab');
      await waitFor(() => !panel(), 'Review panel closed on Info');
      await click(document.querySelector('#tab-review'), 'Review tab');
      await waitFor(() => Boolean(row('r1')?.getClientRects().length), 'Review tab visible');
    },
    async pending() {
      pendingList = [makePending('p1', 'Pending question')];
      const before = calls.length;
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews');
      await waitFor(() => calls.slice(before).some((c) => c.tool === 'list_reviews') && find('Approve'), 'pending banner');
      await openEdit('r1');
      check(!byLabel('Decline Review') && !find('Approve', document), 'Pending controls appeared in saved edit');
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => writes().length === 1 && !find('Save Changes') && panel()?.textContent.includes('Note on r1'), 'saved edit');
      const { args } = writes()[0];
      check(args.review_id === 'r1' && args.edit_token === 'r1-1' && !args.request_id &&
        args.outcome === 'submitted' && args.notes?.[0]?.text === 'Note on r1', 'Wrong saved edit payload');
    },
    async cancelled() {
      const lookup = deferNext('describe_ui');
      await click(find('New'), 'New review');
      await waitFor(() => lookup.used, 'describe_ui');
      await switchDevice();
      const before = calls.length;
      lookup.reject(new Error('unavailable'));
      await settle();
      check(!calls.slice(before).some((c) => c.deviceId === firstDevice), 'Queried previous device after switch');
    },
    async navigation() {
      await click(row('r1'), 'r1');
      await waitFor(() => find('Accept'), 'r1 detail');
      const refresh = deferNext('list_reviews');
      await click(find('Accept'), 'Accept');
      await waitFor(() => refresh.used, 'post-accept refresh');
      await click(find('Reviews'), 'Back');
      await waitFor(() => row('r2'), 'list after back');
      await click(row('r2'), 'r2');
      await waitFor(() => find('Reopen…'), 'r2 detail');
      await click(find('Reopen…'), 'Reopen');
      const comment = await waitFor(() => panel()?.querySelector('input[type="text"]'), 'reopen input');
      await type(comment, 'r2 only', 'reopen comment');
      refresh.resolve(reply({ reviews: records.get(firstDevice).map(toSummary), pending: [] }));
      await settle();
      check(panel()?.textContent.includes('Note on r2') && comment.isConnected && comment.value === 'r2 only',
        'Late refresh disturbed reopen draft');
      await click(find('Reopen'), 'Reopen submit');
      await waitFor(() => writes().length === 2, 'r2 reopen save');
      check(writes()[1].args.review_id === 'r2' && writes()[1].args.note_status?.comment === 'r2 only',
        'Reopen comment reached wrong review');
    },
    async version() {
      records.get(firstDevice)[0].editToken = 'r1-2';
      const before = calls.length;
      await click(rowAction('r1', 'Edit Annotations'), 'Edit stale r1');
      await waitFor(() => calls.slice(before).some((c) => c.tool === 'get_review' && c.args.raw_screens), 'stale lookup');
      await waitFor(() => panel()?.textContent.includes('Refresh Reviews'), 'refresh advice');
      check(!find('Save Changes') && writes().length === 0, 'Edited or wrote to replacement review');
    },
    async lateEdit() {
      const lookup = deferNext('get_review', (a) => Boolean(a.raw_screens));
      await click(rowAction('r1', 'Edit Annotations'), 'Edit r1');
      await waitFor(() => lookup.used, 'pending raw_screens');
      await click(row('r2'), 'r2');
      await waitFor(() => panel()?.textContent.includes('Note on r2') && find('Reviews'), 'r2 detail');
      lookup.resolve(reply(records.get(firstDevice)[0]));
      await settle();
      check(!find('Save Changes') && panel()?.textContent.includes('Note on r2'), 'Late edit stole selection');
    },
    async copy() {
      records.get(firstDevice)[0].editToken = 'r1-2';
      const before = calls.length;
      await click(rowAction('r1', 'Copy Prompt'), 'Copy stale r1');
      await waitFor(() => calls.slice(before).some((c) => c.tool === 'get_review' && c.args.id === 'r1'), 'copy lookup');
      await waitFor(() => panel()?.textContent.includes('Refresh Reviews'), 'copy refresh advice');
      check(clipboard.length === 0, 'Copied prompt from replacement review');
    },
    async malformed() {
      await openEdit('r1');
      const save = deferNext('save_review');
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => save.used, 'in-flight save');
      save.resolve(reply({}));
      await waitFor(() => Boolean(panel()?.textContent.includes('could not be confirmed') && find('Save Changes') && !find('Save Changes').disabled), 'unconfirmed error');
      check(panel()?.textContent.includes('Note on r1') && writes().length === 1, 'Unconfirmed write erased draft or replayed');
    },
    async busy() {
      await openEdit('r1');
      const save = deferNext('save_review');
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => save.used, 'in-flight save');
      await reviewCommand('Exit Review', true);
      await waitFor(() => row('r1') && !find('Save Changes'), 'list after exit');
      await openEdit('r1');
      save.resolve(reply({ ...records.get(firstDevice)[0], editToken: 'r1-2' }));
      await settle();
      check(Boolean(find('Save Changes') && !find('Save Changes').disabled && writes().length === 1), 'Stale save disabled next edit');
    },
    async ceilings() {
      await openEdit('r1');
      // Base UI uses a switch with a hidden input. Glass uses a native button.
      const switches = [...panel().querySelectorAll('fieldset [role="switch"]')];
      check(switches.length === 5, `Expected 5 sharing switches, got ${switches.length}`);
      for (const label of ['Screenshot', 'Crops', 'Elements', 'Network 10 s', 'Logs']) {
        const control = switches.find(node => node.getAttribute('aria-label') === label);
        check(control?.matches(':disabled, [aria-disabled="true"]'), `${label} was not disabled`);
        const input = control.closest('label').querySelector('input[type="checkbox"]');
        if (input) check(input.disabled, `${label} form input was not disabled`);
        control.click();
        check(control.getAttribute('aria-checked') === 'false', `${label} exceeded the sharing limit`);
      }
      check(document.body.textContent.includes('Screen not shared'), 'Live picture visible when screenshot unshared');
    },
    async freeze() {
      const input = await changeDraft('Keep these changes');
      const save = deferNext('save_review');
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => save.used && (input.disabled || input.readOnly), 'frozen textarea');
      check(writes()[0]?.args.notes?.[0]?.text === 'Keep these changes', 'Note lost on dispatch');
      save.resolve({ ...reply('Unable to save'), isError: true });
      await waitFor(() => !input.disabled && !input.readOnly, 'unfrozen textarea');
      check(input.value === 'Keep these changes' && panel()?.textContent.includes('Unable to save'), 'Failed save lost text or error');
    },
    async recovery() {
      await changeDraft('Local edits from this draft');
      const save = deferNext('save_review');
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => save.used, 'in-flight save');
      await disconnect();
      save.resolve(reply({ ...records.get(firstDevice)[0], editToken: 'r1-2' }));
      await settle();
      const recovered = await waitFor(() => panel()?.querySelector('textarea[readonly]'), 'recovery textarea');
      check(recovered.value === 'Local edits from this draft' && !find('Save Changes'), 'Missing text-only recovery');
      check(writes().length === 1, 'Replayed lost save');
      check(!storageHas(localStorage, 'Local edits') && !storageHas(sessionStorage, 'Local edits'), 'Persisted recovery in storage');
      await switchDevice();
      await waitFor(() => !panel()?.querySelector('textarea[readonly]'), 'recovery cleared on switch');
    },
    async noChanges() {
      await openEdit('r1');
      await disconnect();
      check(!panel()?.querySelector('textarea[readonly]') && !find('Save Changes') && writes().length === 0,
        'Unchanged disconnect produced recovery or save');
    },
    async refreshOnce() {
      await openEdit('r1');
      const before = calls.length;
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => !find('Save Changes') && panel()?.textContent.includes('Note on r1') &&
        calls.slice(before).some((c) => c.tool === 'list_reviews'), 'accepted review');
      await settle();
      check(calls.slice(before).filter((c) => c.tool === 'list_reviews').length === 1 && writes().length === 1,
        'Wrong refresh or save count');
    },
    async mirrorSave() {
      await changeDraft('Saved from mirror overlay');
      const before = calls.length;
      await click(byLabel('Save Changes to r1', overlay()), 'Mirror overlay Save');
      await waitFor(() => !find('Save Changes') && panel()?.textContent.includes('Saved from mirror overlay') &&
        calls.slice(before).some((c) => c.tool === 'list_reviews'), 'mirror save accepted');
      await settle();
      check(writes().length === 1 && writes()[0].args.notes?.[0]?.text === 'Saved from mirror overlay', 'Wrong mirror save payload');
      check(calls.slice(before).filter((c) => c.tool === 'list_reviews').length === 1, 'Wrong mirror post-save refresh count');
    },
    async failedRefresh() {
      await changeDraft('New review wording');
      const refresh = deferNext('list_reviews');
      await click(find('Save Changes'), 'Save Changes');
      await waitFor(() => refresh.used, 'post-save refresh');
      refresh.reject(new Error('List failed'));
      await waitFor(() => panel()?.textContent.includes('List failed'), 'failed refresh error');
      await settle();
      check(panel()?.textContent.includes('New review wording') && !find('Save Changes') && writes().length === 1,
        'Lost accepted review or retried save');
    },
    async tabExit() {
      const lookup = deferNext('get_review', (a) => Boolean(a.raw_screens));
      await click(rowAction('r1', 'Edit Annotations'), 'Edit r1');
      await waitFor(() => lookup.used, 'pending edit');
      await click(document.querySelector('#tab-info'), 'Info tab');
      await waitFor(() => !panel(), 'Review unmounted on Info');
      lookup.resolve(reply(records.get(firstDevice)[0]));
      await settle();
      check(!panel() && !document.querySelector('textarea[placeholder^="Describe"]'), 'Old edit reopened on Info');
      await click(document.querySelector('#tab-review'), 'Review tab');
      await waitFor(() => row('r1'), 'list on return');
      check(!find('Save Changes') && writes().length === 0, 'Old edit returned on Review');
    },
    async filter() {
      await click(find('Open'), 'Open filter');
      await waitFor(() => !row('r1') && !row('r2') && panel()?.textContent.includes('All notes across your saved reviews are addressed'), 'empty Open filter');
      records.get(firstDevice).splice(0, 1);
      const before = calls.length;
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews');
      await waitFor(() => calls.slice(before).some((c) => c.tool === 'list_reviews') && !byTitle('Refresh Reviews', panel())?.disabled, 'refresh done');
      await click(await waitFor(() => find('All'), 'All filter'), 'All filter');
      await waitFor(() => row('r2') && !row('r1'), 'remaining closed review visible');
    },
    async replacedImage() {
      const target = records.get(firstDevice)[0];
      target.context = { ...target.context, includeScreenshot: true };
      target.screens[0].imageFile = 'screen-1.png';
      target.editToken = 'with-screen';
      const screen = deferNext('get_review', (a) => Boolean(a.screens_only));
      await click(byTitle('Refresh Reviews', panel()), 'Refresh with screen');
      await waitFor(() => screen.used, 'thumbnail fetch');
      screen.resolve({
        ...reply({ ...target, inlineImages: ['screen-1.png'] }),
        images: [{ mimeType: 'image/png', data: Uint8Array.from(atob(PNG_1X1), (c) => c.charCodeAt(0)) }],
      });
      await waitFor(() => panel()?.querySelector('img'), 'original thumbnail');
      target.editToken = 'without-screen';
      target.context = { ...target.context, includeScreenshot: false };
      target.screens[0].imageFile = '';
      const before = calls.length;
      await click(byTitle('Refresh Reviews', panel()), 'Refresh without screen');
      await waitFor(() => calls.slice(before).some((c) => c.tool === 'list_reviews') && !byTitle('Refresh Reviews', panel())?.disabled &&
        !panel()?.querySelector('img') && row('r1'), 'evicted thumbnail');
      await openEdit('r1');
      await waitFor(() => document.body.textContent.includes('Screen not shared'), 'unshared placeholder');
    },
    async ownerLost() {
      await claimHold();
      await click(row('r1'), 'r1');
      await waitFor(() => panel()?.textContent.includes('Note on r1'), 'detail to retire');
      const reads = calls.length;
      await hold('person', 12100);
      await waitFor(() => !panel()?.textContent.includes('Note on r1') && !row('r1'), 'review retired on hold loss');
      await settle();
      check(calls.length === reads && writes().length === 0, 'Request after loss of control');
    },
    async ownerLate() {
      await claimHold();
      const read = deferNext('get_review', (a) => Boolean(a.raw_screens));
      await click(rowAction('r1', 'Edit Annotations'), 'Edit r1');
      await waitFor(() => read.used, 'pending edit');
      await hold('agent', 12001);
      read.resolve(reply(records.get(firstDevice)[0]));
      await settle();
      check(!find('Save Changes') && !document.body.textContent.includes('Note on r1'), 'Edit from earlier hold returned');
      check(writes().length === 0, 'Edit on a held device');
    },
    async ownerReturn() {
      await claimHold();
      const lookup = deferNext('list_reviews');
      const old = records.get(firstDevice)[0];
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews');
      await waitFor(() => lookup.used, 'in-flight list');
      await hold('person', 12100);
      await waitFor(() => !row('r1'), 'list retired on hold loss');
      records.get(firstDevice).splice(0, 1);
      await claimHold(12200, 'r2');
      lookup.resolve(reply({ reviews: [toSummary(old)], pending: [] }));
      await settle();
      check(!row('r1') && Boolean(row('r2')), 'Earlier list displaced a fresh hold');
      await click(row('r2'), 'r2');
      await waitFor(() => panel()?.textContent.includes('Note on r2'), 'current review detail');
      check(writes().length === 0, 'Unexpected write');
    },
    async ownerRenew() {
      await claimHold();
      await click(row('r1'), 'r1');
      await waitFor(() => find('Reopen…'), 'r1 detail');
      await click(find('Reopen…'), 'Reopen');
      const input = await waitFor(() => panel()?.querySelector('input[type="text"]'), 'reopen input');
      await type(input, 'First hold comment', 'reopen comment');
      await claimHold(12200, 'r1');
      check(!input.isConnected && Boolean(row('r1')) && !find('Reopen'), 'Carried a comment over to a fresh hold');
      check(writes().length === 0, 'Unexpected write');
    },
    async ownerPending() {
      await claimHold();
      await changeDraft('Retire this note on loss of control');
      await hold('person', 12000);
      await waitFor(() => !find('Save Changes') && !document.querySelector('textarea[placeholder^="Describe"]'), 'draft retired on hold loss');
      await claimHold(12345, 'r1');
      check(!find('Save Changes') && Boolean(row('r1')) && !panel()?.querySelector('textarea[readonly]'), 'Old draft shown on reclaim');
      check(writes().length === 0, 'Unexpected write');
    },
    async ownerDirectGuestChange() {
      // Direct connection, unchanged host/device ID/socket, synthetic opaque guest registration tokens.
      const SYNTH_REG_A = 'reg-synth-alpha-01';
      const SYNTH_REG_B = 'reg-synth-beta-02';
      const SYNTH_REG_C = 'reg-synth-gamma-03';
      const SYNTH_REG_OTHER = 'reg-synth-other-99';
      const secondDevId = otherDevice()?.dataset.deviceId;
      check(Boolean(secondDevId), 'Missing second booted device');
      check(!pageSessions.keepsSessions, 'Expected direct connection without kept sessions');
      const origSocket = socket;

      const decorate = (firstReg, { firstName = null, otherReg = null } = {}) => (list) => list.map((d) => {
        if (d.id === firstDevice) {
          return { ...d, state: 'booted', ...(firstName ? { name: firstName } : {}), registrationId: firstReg };
        }
        if (otherReg && d.id === secondDevId) {
          return { ...d, registrationId: otherReg };
        }
        return d;
      });

      // Part A: Pin SYNTH_REG_A on direct connection; verify ordinary rename and unrelated device token change
      // leave draft & snapped refs unaffected, and all save_review sends include top-level device_registration.
      const streamInit = streamIdsByDevice.get(firstDevice);
      const listsBeforeA = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(decorate(SYNTH_REG_A));
      await waitFor(() => Boolean(
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeA &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled &&
        streamIdsByDevice.get(firstDevice) !== streamInit &&
        document.querySelector('canvas.screen:not([hidden])'),
      ), 'guest A list and fresh mirror stream');
      check(socket === origSocket, 'Expected same direct WebSocket on guest A');

      const refsA = deferNext('describe_ui');
      await click(find('New'), 'New standalone draft on guest A');
      await waitFor(() => Boolean(overlay()) && refsA.used, 'guest A overlay and describe_ui');
      refsA.resolve(reply({
        screen: { width: 402, height: 874 },
        elements: [{ ref: '@e1', role: 'Button', label: 'Continue', frame: { x: 60, y: 180, width: 220, height: 180 } }],
      }));
      await settle();
      await drawRectNote('Guest A pinned note');
      await waitFor(() => Boolean(panel()?.textContent.includes('@e1')), 'snapped @e1 ref on guest A');

      // Ordinary rename of firstDevice (keeping SYNTH_REG_A) + token change on unrelated second device must NOT retire draft.
      const streamOnA = streamIdsByDevice.get(firstDevice);
      await pushDevices(decorate(SYNTH_REG_A, { firstName: 'Renamed Phone A', otherReg: SYNTH_REG_OTHER }));
      check(socket === origSocket, 'Expected same direct WebSocket after rename');
      check(
        Boolean(overlay()) && Boolean(find('Save Note')) &&
        Boolean(document.querySelector('#review-overlay svg rect')) &&
        Boolean(panel()?.textContent.includes('Guest A pinned note')) &&
        Boolean(panel()?.textContent.includes('@e1')) &&
        streamIdsByDevice.get(firstDevice) === streamOnA,
        'Ordinary rename or unrelated device token change disrupted guest A draft or stream',
      );

      // Save standalone note, Accept a saved note, and Delete a saved review: all must send device_registration: SYNTH_REG_A.
      await click(find('Save Note'), 'Save Note on guest A');
      await waitFor(() => writes().length === 1 && !overlay() && panel()?.textContent.includes('Guest A pinned note'), 'saved guest A note');
      check(writes()[0].args.device_registration === SYNTH_REG_A, 'Standalone save missing pinned device_registration');
      check(!JSON.stringify(writes()[0].args.notes).includes(SYNTH_REG_A), 'Registration leaked into saved notes');

      await click(find('Reviews'), 'Back to list on guest A');
      await waitFor(() => Boolean(row('r1')) && !byTitle('Refresh Reviews', panel())?.disabled, 'list ready for Accept');
      await click(row('r1'), 'Open r1 detail on guest A');
      await waitFor(() => Boolean(find('Accept')), 'Accept button on r1');
      await click(find('Accept'), 'Accept note on guest A');
      await waitFor(() => writes().length === 2, 'note_status write on guest A');
      check(
        writes()[1].args.device_registration === SYNTH_REG_A && writes()[1].args.note_status?.status === 'accepted',
        'Accept note_status missing pinned device_registration',
      );

      await click(find('Reviews'), 'Back to list for Delete');
      await waitFor(() => Boolean(row('r2')) && !byTitle('Refresh Reviews', panel())?.disabled, 'list ready for Delete');
      await click(rowAction('r2', 'Delete Review'), 'Delete r2 on guest A');
      await waitFor(() => writes().length === 3 && !row('r2') && !byTitle('Refresh Reviews', panel())?.disabled, 'deleted r2 on guest A');
      check(
        writes()[2].args.device_registration === SYNTH_REG_A && writes()[2].args.remove === true,
        'Delete Review missing pinned device_registration',
      );

      // Part B: Booted-to-booted token change (SYNTH_REG_A -> SYNTH_REG_B) with streamEnded on same host/ID/socket
      // retires active draft, stale describe_ui refs, stale in-flight save_review, and stale stream.
      const staleRefs = deferNext('describe_ui');
      await click(find('New'), 'New draft before guest B replacement');
      await waitFor(() => Boolean(overlay()) && staleRefs.used, 'overlay and deferred describe_ui before replacement');
      await drawRectNote('Stale guest A draft');

      const staleSave = deferNext('save_review');
      await click(find('Save Note'), 'In-flight Save Note before replacement');
      await waitFor(() => staleSave.used && writes().length === 4, 'in-flight save_review pinned to guest A');
      check(writes()[3].args.device_registration === SYNTH_REG_A, 'In-flight save did not pin SYNTH_REG_A');

      const streamBeforeB = streamIdsByDevice.get(firstDevice);
      const listsBeforeB = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(
        decorate(SYNTH_REG_B),
        streamBeforeB != null ? [{ type: 'streamEnded', streamId: streamBeforeB, reason: 'Guest restarted.' }] : [],
      );
      await waitFor(() => Boolean(
        !overlay() && !find('Save Note') &&
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeB &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled &&
        streamIdsByDevice.get(firstDevice) !== streamBeforeB &&
        document.querySelector('canvas.screen:not([hidden])'),
      ), 'retired guest A draft and restarted stream for guest B');
      check(socket === origSocket, 'Expected same direct WebSocket after guest B replacement');

      // Resolving guest A's stale describe_ui and stale save_review must not affect guest B.
      staleRefs.resolve(reply({
        screen: { width: 402, height: 874 },
        elements: [{ ref: '@e9', role: 'Button', label: 'Stale Guest A', frame: { x: 60, y: 180, width: 220, height: 180 } }],
      }));
      staleSave.resolve(reply({
        ...makeRecord('r99', firstDevice),
        notes: [{
          number: 1, screenIndex: 1, kind: 'change', text: 'Stale guest A draft', status: 'open',
          resolution: null, shapes: [], elements: [], linkedNotes: [],
        }],
      }));
      await settle();
      check(!overlay() && !panel()?.textContent.includes('Stale guest A draft') && writes().length === 4,
        'Stale guest A callbacks leaked into guest B');

      // Fresh draft on guest B must pin SYNTH_REG_B and never inherit @e9 from guest A.
      await click(find('New'), 'New draft on guest B');
      await waitFor(() => Boolean(overlay()) && Boolean(find('Save Note')), 'guest B overlay');
      await drawRectNote('Fresh guest B note');
      check(!panel()?.textContent.includes('@e9'), 'Stale guest A ref @e9 appeared on guest B');
      await click(find('Save Note'), 'Save Note on guest B');
      await waitFor(() => writes().length === 5 && !overlay() && panel()?.textContent.includes('Fresh guest B note'), 'saved guest B note');
      check(writes()[4].args.device_registration === SYNTH_REG_B, 'Guest B save did not pin SYNTH_REG_B');

      // Part C: Booted-to-booted token change WITHOUT streamEnded still retires draft and restarts stale stream.
      await click(find('Reviews'), 'Back to list on guest B');
      await waitFor(() => Boolean(row('r1')) && !byTitle('Refresh Reviews', panel())?.disabled, 'guest B list');
      const streamBeforeC = streamIdsByDevice.get(firstDevice);
      await click(find('New'), 'New draft on guest B before silent replacement');
      await waitFor(() => Boolean(overlay()) && Boolean(find('Save Note')), 'overlay before guest C');
      await drawRectNote('Draft retired without streamEnded');
      const listsBeforeC = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(decorate(SYNTH_REG_C));
      await waitFor(() => Boolean(
        !overlay() && !find('Save Note') &&
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeC &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled &&
        streamIdsByDevice.get(firstDevice) !== streamBeforeC,
      ), 'retired draft and stale stream without streamEnded');
      check(socket === origSocket && writes().length === 5, 'Unexpected reconnect or write on guest C replacement');
      checkTokenHidden([SYNTH_REG_A, SYNTH_REG_B, SYNTH_REG_C, SYNTH_REG_OTHER]);
    },
    async ownerDirectGuestPendingAndRecovery() {
      const SYNTH_REG_A = 'reg-synth-alpha-11';
      const SYNTH_REG_B = 'reg-synth-beta-12';
      const SYNTH_REG_C = 'reg-synth-gamma-13';
      const SYNTH_REG_D = 'reg-synth-delta-14';
      check(!pageSessions.keepsSessions, 'Expected direct connection without kept sessions');
      const origSocket = socket;

      const decorate = (firstReg, firstName = null) => (list) => list.map((d) => (
        d.id === firstDevice
          ? { ...d, state: 'booted', ...(firstName ? { name: firstName } : {}), registrationId: firstReg }
          : d
      ));

      // Part A: Pending request + bound draft + late pending read retired on booted-to-booted token change.
      const streamInit = streamIdsByDevice.get(firstDevice);
      const listsBeforeA = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(decorate(SYNTH_REG_A));
      await waitFor(() => Boolean(
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeA &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled &&
        streamIdsByDevice.get(firstDevice) !== streamInit &&
        document.querySelector('canvas.screen:not([hidden])'),
      ), 'guest A ready');

      const pA = makePending('p-a1', 'Guest A pending prompt', firstDevice, 'Agent Alpha');
      pendingList = [pA];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Guest A pending prompt'), 'pA banner on guest A');
      await click(find('Annotate'), 'Annotate pA');
      await waitFor(() => Boolean(overlay()) && byLabel('Decline Review', overlay()), 'pA overlay on guest A');
      await drawRectNote('Bound note on guest A');

      const stalePendingRead = deferNext('list_reviews', (a) => a.limit === 1);
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => stalePendingRead.used, 'in-flight limit:1 pending read on guest A');

      // Replace guest A -> guest B on same direct socket; host retires pA.
      pendingList = [];
      const streamBeforeB = streamIdsByDevice.get(firstDevice);
      const listsBeforeB = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(decorate(SYNTH_REG_B));
      await pushAgents([agentCall('a1', 'failed'), agentCall('a2', 'failed')]);
      await waitFor(() => Boolean(
        !overlay() && !find('Approve') && !panel()?.textContent.includes('Guest A pending prompt') &&
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeB &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled &&
        streamIdsByDevice.get(firstDevice) !== streamBeforeB &&
        document.querySelector('canvas.screen:not([hidden])'),
      ), 'guest B clean list after retiring guest A pending draft');
      check(socket === origSocket, 'Expected same direct WebSocket on guest B');

      // Late limit:1 reply from guest A must not resurrect pA on guest B.
      stalePendingRead.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [pA],
      }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Guest A pending prompt'),
        'Stale guest A pending read resurrected pA on guest B');

      // Approving a new pending request on guest B sends pinned device_registration: SYNTH_REG_B.
      const pB = makePending('p-b1', 'Guest B pending prompt', firstDevice, 'Agent Beta');
      pendingList = [pB];
      await pushAgents([agentCall('a3', 'running')]);
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Guest B pending prompt'), 'pB banner on guest B');
      await click(find('Approve'), 'Approve pB on guest B');
      await waitFor(() => writes().length === 1 && !find('Approve') && !byTitle('Refresh Reviews', panel())?.disabled, 'approved pB on guest B');
      check(
        writes()[0].args.request_id === 'p-b1' &&
        writes()[0].args.outcome === 'approved' &&
        writes()[0].args.device_registration === SYNTH_REG_B,
        'Approve on guest B missing pinned device_registration',
      );
      await pushAgents([agentCall('a3', 'succeeded')]);

      // Part B: Pre-disconnect text recovery survives same-token reconnect & ordinary rename,
      // and retires immediately on booted-to-booted token change on the same socket.
      await changeDraft('Recovered text for guest B only');
      await disconnect();
      const recovered = await waitFor(() => panel()?.querySelector('textarea[readonly]'), 'recovery banner on same token');
      check(recovered.value === 'Recovered text for guest B only', 'Wrong recovered text on same token');

      const socketAfterReconnect = socket;
      await pushDevices(decorate(SYNTH_REG_B, 'Guest B Renamed'));
      check(
        panel()?.querySelector('textarea[readonly]')?.value === 'Recovered text for guest B only' &&
        socket === socketAfterReconnect,
        'Ordinary rename cleared recovery on same guest token',
      );

      const listsBeforeC = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(decorate(SYNTH_REG_C));
      await waitFor(() => Boolean(
        !panel()?.querySelector('textarea[readonly]') &&
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeC &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled,
      ), 'recovery retired on guest C token change');
      check(socket === socketAfterReconnect, 'Expected same socket on guest C token change');

      // Part C: Kept-mode guest token change with unchanged hold sinceMs still retires draft and pins new token.
      await claimHold(12000, 'r1');
      await changeDraft('Kept mode guest C draft');
      const listsBeforeD = calls.filter((c) => c.tool === 'list_reviews').length;
      await pushDevices(decorate(SYNTH_REG_D));
      await waitFor(() => Boolean(
        !find('Save Changes') && !overlay() &&
        calls.filter((c) => c.tool === 'list_reviews').length > listsBeforeD &&
        row('r1') && !byTitle('Refresh Reviews', panel())?.disabled &&
        document.querySelector('canvas.screen:not([hidden])'),
      ), 'kept-mode draft retired when guest token changed under same hold sinceMs');

      await changeDraft('Kept mode guest D edit');
      await click(find('Save Changes'), 'Save Changes on kept guest D');
      await waitFor(() => writes().length === 2 && !find('Save Changes'), 'saved edit on kept guest D');
      check(
        writes()[1].args.review_id === 'r1' && writes()[1].args.device_registration === SYNTH_REG_D,
        'Kept-mode edit save missing pinned SYNTH_REG_D',
      );
      checkTokenHidden([SYNTH_REG_A, SYNTH_REG_B, SYNTH_REG_C, SYNTH_REG_D]);
    },
    async requestStandalone() {
      check(!find('Approve') && !find('Annotate'), 'Unexpected initial pending banner');
      await click(find('New'), 'New standalone review');
      await waitFor(() => Boolean(overlay()) && Boolean(find('Save Note')), 'standalone overlay');
      check(!byLabel('Decline Review', overlay()) && !find('Approve', overlay()), 'Pending banner appeared on standalone draft');
      await drawRectNote('Standalone note without pending');
      check(Boolean(document.querySelector('#review-overlay svg rect')), 'Missing drawn rect on standalone draft');

      await click(find('Save Note'), 'Standalone Save Note');
      await waitFor(() => writes().length === 1 && !overlay() && panel()?.textContent.includes('Standalone note without pending'), 'saved standalone review');
      const { args } = writes()[0];
      check(!args.request_id && !args.prompt && !args.review_id && !args.edit_token && args.outcome === 'submitted' &&
        args.notes?.[0]?.text === 'Standalone note without pending' && args.notes?.[0]?.shapes?.[0]?.kind === 'rect',
        'Wrong standalone save payload');
      check(!panel()?.querySelector('.text-error'), 'Unexpected error after standalone save');
    },
    async requestSubmit() {
      pendingList = [makePending('p1', 'Check header layout')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Check header layout'), 'p1 banner');
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(() => overlay()?.textContent.includes('Check header layout') && byLabel('Decline Review', overlay()), 'p1 overlay banner');
      await drawRectNote('Tighten header spacing');

      // A second pending request arrives ahead of p1 while p1 is still pending: retain p1 binding.
      const before = calls.length;
      pendingList = [makePending('p2', 'Secondary footer request'), makePending('p1', 'Check header layout')];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => calls.slice(before).some((c) => c.tool === 'list_reviews'), 'multi-pending list update');
      await settle();
      check(overlay()?.textContent.includes('Check header layout') && !overlay()?.textContent.includes('Secondary footer request'),
        'Lost or switched still-pending p1 binding when p2 arrived ahead of it');

      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note'), 'Send 1 Note');
      await waitFor(() => writes().length === 1 && !overlay() && panel()?.textContent.includes('Tighten header spacing'), 'submitted review');
      const { args } = writes()[0];
      check(args.request_id === 'p1' && args.prompt === 'Check header layout' && args.outcome === 'submitted' &&
        !args.review_id && !args.edit_token && args.notes?.[0]?.text === 'Tighten header spacing' &&
        args.notes?.[0]?.shapes?.[0]?.kind === 'rect', 'Wrong pending submit payload');
      check(pendingList.length === 1 && pendingList[0].id === 'p2', 'Second pending request p2 should remain waiting');

      await click(find('Reviews'), 'Back to list');
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Secondary footer request'), 'p2 waiting after p1 submit');
    },
    async requestApproveDecline() {
      pendingList = [makePending('p1', 'Approve this screen')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Approve this screen'), 'p1 approve banner');
      await click(find('Approve'), 'Approve p1');
      await waitFor(() => writes().length === 1 && !find('Approve'), 'approved p1');
      check(writes()[0].args.request_id === 'p1' && writes()[0].args.outcome === 'approved' &&
        !writes()[0].args.notes && !writes()[0].args.review_id, 'Wrong approve payload');
      await pushAgents([agentCall('a1', 'succeeded')]);

      pendingList = [makePending('p2', 'Decline this screen')];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Decline this screen'), 'p2 banner');
      await click(find('Annotate'), 'Annotate p2');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p2 overlay banner');
      await click(byLabel('Decline Review', overlay()), 'Decline p2');
      await waitFor(() => writes().length === 2 && !overlay() && !find('Approve'), 'declined p2');
      check(writes()[1].args.request_id === 'p2' && writes()[1].args.outcome === 'declined' &&
        !writes()[1].args.notes && !writes()[1].args.review_id, 'Wrong decline payload');
      check(pendingList.length === 0, 'Pending requests were not cleared');
    },
    async requestEnded() {
      pendingList = [makePending('p1', 'Check pricing card')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Check pricing card'), 'p1 banner');
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p1 overlay banner');
      await drawRectNote('Preserve this note after end');
      check(Boolean(document.querySelector('#review-overlay svg rect')), 'Missing drawn rect before end');

      pendingList = [];
      await pushAgents([agentCall('a1', 'failed')]);
      await waitFor(() => Boolean(overlay()) && !byLabel('Decline Review', overlay()) && Boolean(find('Save Note')), 'detached standalone draft');
      check(!overlay()?.textContent.includes('Check pricing card') && !find('Approve', overlay()), 'Dead banner remained visible');
      check(Boolean(document.querySelector('#review-overlay svg rect')) && panel()?.textContent.includes('Preserve this note after end'),
        'Draft notes or shape were lost when request ended');
      check(!panel()?.querySelector('.text-error'), 'Unexpected error shown on clean request end');

      await click(find('Save Note'), 'Standalone Save Note');
      await waitFor(() => writes().length === 1 && !overlay() && panel()?.textContent.includes('Preserve this note after end'), 'saved standalone review');
      const { args } = writes()[0];
      check(!args.request_id && !args.prompt && !args.review_id && args.outcome === 'submitted' &&
        args.notes?.[0]?.text === 'Preserve this note after end' && args.notes?.[0]?.shapes?.[0]?.kind === 'rect',
        'Standalone save after ended request carried wrong payload');
    },
    async requestReplaced() {
      pendingList = [makePending('p1', 'Original agent request')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Original agent request'), 'p1 banner');
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p1 overlay banner');
      await drawRectNote('Keep draft separate from p2');

      const before = calls.length;
      pendingList = [makePending('p2', 'Replacement agent request')];
      await pushAgents([agentCall('a1', 'succeeded'), agentCall('a2', 'running')]);
      await waitFor(
        () => calls.slice(before).some((c) => c.tool === 'list_reviews') && !byLabel('Decline Review', overlay()) && Boolean(find('Save Note')),
        'detached draft after replacement',
      );
      check(!overlay()?.textContent.includes('Original agent request') && !overlay()?.textContent.includes('Replacement agent request'),
        'Old or replacement banner attached to draft');
      check(Boolean(document.querySelector('#review-overlay svg rect')) && panel()?.textContent.includes('Keep draft separate from p2'),
        'Draft note or shape lost on replacement');

      await click(find('Save Note'), 'Standalone Save Note after replacement');
      await waitFor(() => writes().length === 1 && !overlay() && panel()?.textContent.includes('Keep draft separate from p2'), 'standalone review saved');
      const { args } = writes()[0];
      check(!args.request_id && !args.prompt && args.outcome === 'submitted' &&
        args.notes?.[0]?.text === 'Keep draft separate from p2' && args.notes?.[0]?.shapes?.[0]?.kind === 'rect',
        'Replacement request was attached to standalone save');
      check(pendingList.length === 1 && pendingList[0].id === 'p2', 'Replacement request p2 was answered or cleared');

      await click(find('Reviews'), 'Back to list');
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Replacement agent request'), 'p2 waiting in list');
    },
    async requestRefusedAndUnknown() {
      // Part A: Unknown/unconfirmed reply while p1 is replaced by p2 never auto-retries and never attaches p2.
      pendingList = [makePending('p1', 'Uncertain request')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Uncertain request'), 'p1 banner');
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p1 overlay banner');
      await drawRectNote('Keep draft on uncertain reply');

      const uncertainSave = deferNext('save_review');
      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note'), 'Send 1 Note');
      await waitFor(() => uncertainSave.used, 'in-flight uncertain save');
      const beforeReplace = calls.length;
      pendingList = [makePending('p2', 'Replacement after uncertain')];
      await pushAgents([agentCall('a1', 'succeeded'), agentCall('a2', 'running')]);
      await waitFor(() => calls.slice(beforeReplace).some((c) => c.tool === 'list_reviews'), 'replacement list during in-flight save');
      uncertainSave.resolve(reply({}));
      await waitFor(() => Boolean(panel()?.textContent.includes('could not be confirmed')) && !byLabel('Decline Review', overlay()) && Boolean(find('Save Note')), 'reconciled after uncertain reply');
      await settle();
      check(writes().length === 1 && writes()[0].args.request_id === 'p1', 'Auto-retried unconfirmed write');
      check(!overlay()?.textContent.includes('Replacement after uncertain'), 'Attached replacement p2 after unconfirmed reply');
      check(Boolean(document.querySelector('#review-overlay svg rect')) && panel()?.textContent.includes('Keep draft on uncertain reply'),
        'Lost draft note or shape after unconfirmed reply');
      check(pendingList.length === 1 && pendingList[0].id === 'p2', 'Replacement p2 was touched by uncertain p1 write');

      await click(find('Done', overlay()), 'Exit after uncertain reply');
      await waitFor(() => !overlay() && find('Annotate') && panel()?.textContent.includes('Replacement after uncertain'), 'p2 waiting in list');

      // Part B: Definite host refusal before agentStore notifies detaches p2 without reissuing or attaching p3.
      await click(find('Annotate'), 'Annotate p2');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p2 overlay banner');
      await drawRectNote('Survives late refusal');
      pendingList = [makePending('p3', 'Later queued request')];
      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note'), 'Send 1 Note for p2');
      await waitFor(() => writes().length === 2 && !byLabel('Decline Review', overlay()) && Boolean(find('Save Note')), 'reconciled after host refusal');
      await settle();
      check(writes().length === 2 && writes()[1].args.request_id === 'p2', 'Reissued failed write automatically');
      check(Boolean(document.querySelector('#review-overlay svg rect')) && panel()?.textContent.includes('Survives late refusal'),
        'Lost draft notes or shape after refusal');
      check(panel()?.textContent.includes('ended'), 'Missing ended-request guidance');
      check(pendingList.length === 1 && pendingList[0].id === 'p3', 'Replacement p3 was touched by refused p2 write');

      await click(find('Save Note'), 'Explicit standalone Save Note');
      await waitFor(() => writes().length === 3 && !overlay() && panel()?.textContent.includes('Survives late refusal'), 'standalone save after refusal');
      check(!writes()[2].args.request_id && !writes()[2].args.prompt && writes()[2].args.notes?.[0]?.shapes?.[0]?.kind === 'rect',
        'Explicit standalone save after refusal carried stale or replacement request');
      check(pendingList.length === 1 && pendingList[0].id === 'p3', 'Standalone save answered p3');
    },
    async requestLateDisconnectAndHold() {
      // Part A: Late list_reviews from a1 must not resurrect the banner once a1 already ended.
      const lateList = deferNext('list_reviews', (a) => a.limit === 1);
      pendingList = [makePending('p1', 'Late banner question')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => lateList.used, 'in-flight a1 list');
      pendingList = [];
      await pushAgents([agentCall('a1', 'failed')]);
      lateList.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [makePending('p1', 'Late banner question')],
      }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Late banner question'), 'Late list resurrected ended banner');

      // Part B: Disconnection while a bound save is in flight drops the late reply without auto-retry.
      pendingList = [makePending('p2', 'Pre-disconnect request')];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Pre-disconnect request'), 'p2 banner');
      await click(find('Annotate'), 'Annotate p2');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p2 overlay banner');
      await drawRectNote('Bound note before disconnect');
      const lostSave = deferNext('save_review');
      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note'), 'Send 1 Note before disconnect');
      await waitFor(() => lostSave.used, 'in-flight save before disconnect');
      pendingList = [];
      await disconnect();
      lostSave.resolve({ ...reply('No matching pending review request.'), isError: true });
      await settle();
      const recovered = await waitFor(() => panel()?.querySelector('textarea[readonly]'), 'post-disconnect recovery');
      check(recovered.value === 'Bound note before disconnect' && !overlay() && writes().length === 1,
        'Late reply across disconnect replayed save or broke text-only recovery');

      // Part C: Losing and reclaiming a hold during a bound draft never exposes the old draft to the new holder.
      await claimHold();
      pendingList = [makePending('p3', 'Pre-handover request')];
      await pushAgents([agentCall('a3', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Pre-handover request'), 'p3 banner');
      await click(find('Annotate'), 'Annotate p3');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p3 overlay banner');
      await drawRectNote('Old holder private note');
      const writesBeforeHold = writes().length;
      await hold('person', 12100);
      await waitFor(() => !overlay() && !document.querySelector('textarea[placeholder^="Describe"]'), 'bound draft retired on hold loss');
      await claimHold(12200, 'r1');
      check(!overlay() && !panel()?.textContent.includes('Old holder private note') && !panel()?.querySelector('textarea[readonly]'),
        'Old bound draft exposed to new holder');
      check(writes().length === writesBeforeHold, 'Unexpected write during hold handover');
    },
    async requestEvictedAndGenuineEnd() {
      // Part A: Rust clientName displays requester label; 100 newer completed calls on another device confirm P1 instead of detaching it.
      const secondDevId = otherDevice()?.dataset.deviceId;
      check(Boolean(secondDevId), 'Missing second booted device');
      pendingList = [makePending('p1', 'Verify checkout button', firstDevice, 'Design Assistant')];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(
        () => find('Annotate') && panel()?.textContent.includes('Design Assistant is waiting for review'),
        'p1 banner with clientName',
      );
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(
        () => overlay()?.textContent.includes('Design Assistant is waiting for your review') && byLabel('Decline Review', overlay()),
        'p1 overlay banner with clientName',
      );
      await drawRectNote('Keep bound after 100 calls');

      const beforeEvict = calls.length;
      const hundredNewer = Array.from({ length: 100 }, (_, i) => unrelatedCall(`bg-${i}`, secondDevId));
      await pushAgents(hundredNewer);
      await waitFor(
        () => calls.slice(beforeEvict).some((c) => c.tool === 'list_reviews' && c.args.limit === 1),
        'confirming list_reviews after 100-row eviction',
      );
      await settle();
      check(
        Boolean(find('Send 1 Note', overlay())) && !find('Save Note') &&
        overlay()?.textContent.includes('Design Assistant is waiting for your review') &&
        Boolean(document.querySelector('#review-overlay svg rect')) &&
        panel()?.textContent.includes('Keep bound after 100 calls'),
        '100-row activity eviction detached still-live request P1',
      );

      // Part B: While evicted P1 stays pending, a newer Q starts and ends; P1 still keeps Send and receives the single submission.
      const beforeQ = calls.length;
      pendingList = [makePending('p2', 'Check footer copy', firstDevice, 'Second Client'), pendingList[0]];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => calls.slice(beforeQ).some((c) => c.tool === 'list_reviews'), 'list after Q started');
      const beforeQEnd = calls.length;
      pendingList = pendingList.filter((item) => item.id !== 'p2');
      await pushAgents([agentCall('a2', 'succeeded')]);
      await waitFor(() => calls.slice(beforeQEnd).some((c) => c.tool === 'list_reviews'), 'confirming list after Q ended');
      await settle();
      check(Boolean(find('Send 1 Note', overlay())) && overlay()?.textContent.includes('Verify checkout button'),
        'Ending newer Q detached older evicted P1');

      const beforeSend = calls.length;
      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note to P1'), 'Send 1 Note to P1');
      await waitFor(
        () => writes().length === 1 && !overlay() && panel()?.textContent.includes('Keep bound after 100 calls') &&
          calls.slice(beforeSend).some((c) => c.tool === 'list_reviews' && c.args.limit === 20),
        'submitted review for P1 and refreshed list',
      );
      check(writes()[0].args.request_id === 'p1' && writes()[0].args.prompt === 'Verify checkout button' &&
        writes()[0].args.notes?.[0]?.shapes?.[0]?.kind === 'rect', 'Wrong submission payload for evicted P1');
      check(pendingList.length === 0, 'P1 remained pending after submission');

      // Part C: Genuine end of the sole request clears the banner with ZERO extra list_reviews fetch.
      await click(find('Reviews'), 'Back to list');
      await waitFor(() => Boolean(row('r1')) && !byTitle('Refresh Reviews', panel())?.disabled, 'clean list before genuine end');
      pendingList = [makePending('p3', 'Check header spacing', firstDevice, 'Code Assistant')];
      await pushAgents([agentCall('a3', 'running')]);
      await waitFor(
        () => find('Approve') && panel()?.textContent.includes('Code Assistant is waiting for review') &&
          panel()?.textContent.includes('Check header spacing'),
        'p3 banner',
      );
      await settle();
      const listCallsBeforeEnd = calls.filter((c) => c.tool === 'list_reviews').length;
      pendingList = [];
      await pushAgents([agentCall('a3', 'failed')]);
      await waitFor(() => !find('Approve') && !panel()?.textContent.includes('Check header spacing'), 'p3 banner cleared on genuine end');
      await settle();
      check(calls.filter((c) => c.tool === 'list_reviews').length === listCallsBeforeEnd,
        'Genuine end triggered an unexpected extra list_reviews fetch');
    },
    async requestReversedPendingReads() {
      // Part A: Delayed tab limit:20 with P1 resolving after P1->P2 via limit:1 must not resurrect P1, while still updating history.
      const p1 = makePending('p1', 'Old request P1', firstDevice, 'Client One');
      const p2 = makePending('p2', 'New request P2', firstDevice, 'Client Two');
      pendingList = [p1];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Old request P1'), 'p1 banner');

      const staleTab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews');
      await waitFor(() => staleTab.used, 'deferred tab limit:20');

      pendingList = [p2];
      await pushAgents([agentCall('a1', 'succeeded'), agentCall('a2', 'running')]);
      await waitFor(
        () => panel()?.textContent.includes('Client Two is waiting for review') && panel()?.textContent.includes('New request P2'),
        'p2 banner from activity limit:1',
      );

      const extraHistory = makeRecord('r99', firstDevice);
      records.get(firstDevice).unshift(extraHistory);
      staleTab.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p1],
      }));
      await waitFor(() => Boolean(row('r99')), 'history updated from delayed tab reply');
      await settle();
      check(panel()?.textContent.includes('New request P2') && !panel()?.textContent.includes('Old request P1'),
        'Delayed tab reply resurrected finished P1 over P2');

      // Part B: Delayed empty tab limit:20 resolving after P3 arrives via limit:1 must not hide P3.
      pendingList = [];
      await pushAgents([agentCall('a2', 'failed')]);
      await waitFor(() => !find('Approve'), 'p2 ended');

      const emptyTab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews before P3');
      await waitFor(() => emptyTab.used, 'deferred empty tab limit:20');

      const p3 = makePending('p3', 'Fresh request P3', firstDevice, 'Client Three');
      pendingList = [p3];
      await pushAgents([agentCall('a3', 'running')]);
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Fresh request P3'), 'p3 banner');

      emptyTab.resolve(reply({ reviews: records.get(firstDevice).map(toSummary), pending: [] }));
      await settle();
      check(Boolean(find('Approve')) && panel()?.textContent.includes('Fresh request P3'),
        'Delayed empty tab reply hid newly displayed P3');

      // Part C: Delayed tab limit:20 with P3 resolving after P3 genuinely ends must not resurrect P3.
      const staleP3Tab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews before P3 ends');
      await waitFor(() => staleP3Tab.used, 'deferred tab limit:20 with P3');
      pendingList = [];
      await pushAgents([agentCall('a3', 'failed')]);
      await waitFor(() => !find('Approve'), 'p3 cleared on genuine end');
      staleP3Tab.resolve(reply({ reviews: records.get(firstDevice).map(toSummary), pending: [p3] }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Fresh request P3'),
        'Delayed tab reply resurrected genuinely ended P3');

      // Part D: Delayed activity limit:1 resolving after a newer tab limit:20 refresh must not resurrect P4.
      const p4 = makePending('p4', 'Stale activity P4', firstDevice, 'Client Four');
      const staleActivity = deferNext('list_reviews', (a) => a.limit === 1);
      pendingList = [p4];
      await pushAgents([agentCall('a4', 'running')]);
      await waitFor(() => staleActivity.used, 'deferred activity limit:1');
      pendingList = [];
      const beforeTab = calls.length;
      await click(byTitle('Refresh Reviews', panel()), 'Newer Refresh Reviews');
      await waitFor(
        () => calls.slice(beforeTab).some((c) => c.tool === 'list_reviews' && c.args.limit === 20) &&
          !byTitle('Refresh Reviews', panel())?.disabled,
        'newer tab refresh completed',
      );
      staleActivity.resolve(reply({ reviews: records.get(firstDevice).map(toSummary), pending: [p4] }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Stale activity P4'),
        'Delayed activity limit:1 resurrected P4 after newer tab refresh');
    },
    async requestCancelledRefreshPending() {
      // Part A: Start with r1 visible and no pending; push P1 (defer limit:1), click Refresh Reviews (defer limit:20),
      // click Copy Prompt on r1 while loading, then return reversed successful replies (limit:20 then limit:1) with
      // unchanged running IDs. P1 must become visible without mutating saved review history.
      check(Boolean(row('r1')) && !find('Approve') && !find('Annotate'), 'Expected clean r1 list with no pending request');
      const p1 = makePending('p1', 'Refresh cancelled P1', firstDevice, 'Client Five');
      const actRead = deferNext('list_reviews', (a) => a.limit === 1);
      pendingList = [p1];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => actRead.used, 'deferred activity limit:1 for P1');

      const tabRead = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews');
      await waitFor(() => tabRead.used, 'deferred tab limit:20');

      await click(rowAction('r1', 'Copy Prompt'), 'Copy Prompt on r1 while loading');
      await waitFor(() => clipboard.length === 1 && clipboard[0].includes('Review r1'), 'copied r1 prompt while loading');

      const cancelledOnlyHistory = makeRecord('r98', firstDevice);
      tabRead.resolve(reply({
        reviews: [toSummary(cancelledOnlyHistory), ...records.get(firstDevice).map(toSummary)],
        pending: [p1],
      }));
      await waitFor(
        () => Boolean(find('Approve')) &&
          panel()?.textContent.includes('Client Five is waiting for review') &&
          panel()?.textContent.includes('Refresh cancelled P1'),
        'p1 banner settled after cancelled refresh (reversed order)',
      );
      actRead.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p1],
      }));
      await settle();
      check(
        Boolean(find('Approve')) &&
        panel()?.textContent.includes('Client Five is waiting for review') &&
        panel()?.textContent.includes('Refresh cancelled P1'),
        'Earlier activity reply cleared or broke P1 banner',
      );
      check(!row('r98'), 'Cancelled refresh mutated saved review history after Copy Prompt');

      // Part B: Same cancelled refresh schedule with forward reply order (limit:1 first, cancelled limit:20 second).
      pendingList = [];
      await pushAgents([agentCall('a1', 'failed')]);
      await waitFor(() => !find('Approve'), 'p1 cleared before Part B');

      const p2 = makePending('p2', 'Refresh cancelled P2', firstDevice, 'Client Six');
      const actRead2 = deferNext('list_reviews', (a) => a.limit === 1);
      pendingList = [p2];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => actRead2.used, 'deferred activity limit:1 for P2');

      const tabRead2 = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews for P2');
      await waitFor(() => tabRead2.used, 'deferred tab limit:20 for P2');

      await click(rowAction('r1', 'Copy Prompt'), 'Copy Prompt on r1 during P2 refresh');
      await waitFor(() => clipboard.length === 2, 'copied r1 prompt before P2 replies');

      actRead2.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p2],
      }));
      await settle();
      tabRead2.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p2],
      }));
      await waitFor(
        () => Boolean(find('Approve')) &&
          panel()?.textContent.includes('Client Six is waiting for review') &&
          panel()?.textContent.includes('Refresh cancelled P2'),
        'p2 banner settled after cancelled refresh (forward order)',
      );

      // Part C: Local answer protection — a cancelled refresh carrying P2 cannot resurrect P2 after Approve.
      const staleLocalTab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews before local Approve');
      await waitFor(() => staleLocalTab.used, 'deferred tab limit:20 before local Approve');
      await click(rowAction('r1', 'Copy Prompt'), 'Copy Prompt before local Approve');
      await waitFor(() => clipboard.length === 3, 'copied r1 prompt before local Approve');

      const postApproveTab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(find('Approve'), 'Approve P2 locally');
      await waitFor(() => writes().length === 1 && !find('Approve'), 'P2 locally approved');
      staleLocalTab.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p2],
      }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Refresh cancelled P2'),
        'Cancelled refresh resurrected locally approved P2');
      if (postApproveTab.used) {
        postApproveTab.resolve(reply({ reviews: records.get(firstDevice).map(toSummary), pending: [] }));
        await waitFor(() => !byTitle('Refresh Reviews', panel())?.disabled, 'post-approve refresh settled');
      }
      await pushAgents([agentCall('a2', 'succeeded')]);

      // Part D: Expiry protection — a cancelled refresh carrying P3 cannot resurrect P3 after definite completion.
      const p3 = makePending('p3', 'Expiring P3', firstDevice, 'Client Seven');
      pendingList = [p3];
      await pushAgents([agentCall('a3', 'running')]);
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Expiring P3'), 'P3 banner');

      const staleExpireTab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews before P3 expires');
      await waitFor(() => staleExpireTab.used, 'deferred tab limit:20 before P3 expires');
      await click(rowAction('r1', 'Copy Prompt'), 'Copy Prompt before P3 expires');
      await waitFor(() => clipboard.length === 4, 'copied r1 prompt before P3 expires');

      pendingList = [];
      await pushAgents([agentCall('a3', 'failed')]);
      await waitFor(() => !find('Approve'), 'P3 cleared on definite completion');
      staleExpireTab.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p3],
      }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Expiring P3'),
        'Cancelled refresh resurrected expired P3');

      // Part E: New-owner protection — a cancelled refresh from an earlier hold cannot leak P4 into a fresh hold.
      await claimHold(12000, 'r1');
      const p4 = makePending('p4', 'Old holder P4', firstDevice, 'Client Eight');
      pendingList = [p4];
      await pushAgents([agentCall('a4', 'running')]);
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Old holder P4'), 'P4 banner on first hold');

      const staleOwnerTab = deferNext('list_reviews', (a) => a.limit === 20);
      await click(byTitle('Refresh Reviews', panel()), 'Refresh Reviews on first hold');
      await waitFor(() => staleOwnerTab.used, 'deferred tab limit:20 on first hold');
      await click(rowAction('r1', 'Copy Prompt'), 'Copy Prompt on first hold');
      await waitFor(() => clipboard.length === 5, 'copied r1 prompt on first hold');

      await hold('person', 12100);
      await waitFor(() => !row('r1'), 'retired first hold');
      pendingList = [];
      await pushAgents([agentCall('a4', 'succeeded')]);
      await claimHold(12200, 'r1');

      staleOwnerTab.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p4],
      }));
      await settle();
      check(!find('Approve') && !panel()?.textContent.includes('Old holder P4'),
        'Cancelled refresh leaked previous owner pending P4 into new hold');
      check(writes().length === 1, 'Unexpected extra write in requestCancelledRefreshPending');
    },
    async requestDelayedSaveOrderingAndBusy() {
      // Part A: Host busy response keeps the current draft, shapes, and bound request without auto-retry.
      const p1 = makePending('p1', 'Inspect busy flow', firstDevice, 'Client Alpha');
      pendingList = [p1];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Inspect busy flow'), 'p1 banner');
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p1 overlay banner');
      await drawRectNote('Keep draft on busy');

      const busyDecline = deferNext('save_review');
      await click(byLabel('Decline Review', overlay()), 'Decline p1 while busy');
      await waitFor(() => busyDecline.used, 'in-flight busy decline');
      busyDecline.resolve({ ...reply('This review request is already being answered.'), isError: true });
      await waitFor(
        () => Boolean(panel()?.textContent.includes('This review request is already being answered.')) &&
          Boolean(find('Send 1 Note', overlay())) && !find('Send 1 Note', overlay()).disabled,
        'busy response preserved draft',
      );
      await settle();
      check(writes().length === 1 && writes()[0].args.request_id === 'p1' && writes()[0].args.outcome === 'declined',
        'Busy response auto-retried or sent wrong payload');
      check(
        Boolean(overlay()) && Boolean(byLabel('Decline Review', overlay())) &&
        overlay()?.textContent.includes('Client Alpha is waiting for your review') &&
        Boolean(document.querySelector('#review-overlay svg rect')) &&
        panel()?.textContent.includes('Keep draft on busy') &&
        pendingList.some((item) => item.id === 'p1'),
        'Busy response detached request or lost draft annotations',
      );

      // Part B: Delayed save succeeding while a concurrent list_reviews is in flight must not let the stale read resurrect P1.
      const delayedSave = deferNext('save_review');
      await click(find('Send 1 Note', overlay()), 'Send 1 Note after busy cleared');
      await waitFor(() => delayedSave.used, 'in-flight delayed save');

      const p2 = makePending('p2', 'Next queued request', firstDevice, 'Client Beta');
      const staleDuringSave = deferNext('list_reviews', (a) => a.limit === 1);
      pendingList = [p2, p1];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => staleDuringSave.used, 'in-flight limit:1 during delayed save');

      pendingList = [p2];
      const created = {
        id: 'r3', deviceId: firstDevice, deviceName: 'Test Phone', deviceKind: 'simulator', editToken: 'r3-1',
        prompt: 'Inspect busy flow', createdAt: CREATED_AT, outcome: 'submitted', context: { ...NO_CONTEXT },
        screens: [{ index: 1, size: { width: 402, height: 874 }, scale: 1, imageFile: '', elements: [] }],
        notes: [{
          number: 1, screenIndex: 1, kind: 'change', text: 'Keep draft on busy', status: 'open',
          resolution: null, shapes: [{ kind: 'rect', frame: { x: 10, y: 10, width: 40, height: 40 }, color: '#ff3b30' }],
          elements: [], linkedNotes: [],
        }],
      };
      records.get(firstDevice).unshift(created);
      delayedSave.resolve(reply(created));
      await waitFor(() => !overlay() && panel()?.textContent.includes('Keep draft on busy'), 'delayed save accepted');

      staleDuringSave.resolve(reply({
        reviews: records.get(firstDevice).map(toSummary),
        pending: [p1],
      }));
      await settle();
      await click(find('Reviews'), 'Back to list after delayed save');
      await waitFor(() => find('Approve') && panel()?.textContent.includes('Next queued request'), 'p2 waiting after delayed save');
      // The saved P1 prompt belongs in history. Only P2 should be waiting.
      const banner = find('Approve')?.parentElement?.parentElement;
      check(banner?.textContent.includes('Client Beta is waiting for review') &&
        banner.textContent.includes('Next queued request') &&
        !banner.textContent.includes('Inspect busy flow') &&
        !panel()?.textContent.includes('Client Alpha is waiting for review') &&
        panel()?.textContent.includes('Inspect busy flow') && writes().length === 2,
        'Expected saved P1 in history and only P2 waiting');
      await click(find('Approve'), 'Approve the next queued request');
      await waitFor(() => writes().length === 3 && !find('Approve'), 'P2 approved');
      check(writes()[2].args.request_id === 'p2' && writes()[2].args.outcome === 'approved' &&
        !writes()[2].args.notes?.length && pendingList.length === 0,
        'Approve did not answer exactly P2 without resending P1 notes');
    },
    async requestUnknownSaveInspectHistory() {
      // Part A: Transport timeout on save_review is unconfirmed; person inspects history & detail and returns without losing annotations.
      const p1 = makePending('p1', 'Check timeout recovery', firstDevice, 'Client Gamma');
      pendingList = [p1];
      await pushAgents([agentCall('a1', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Check timeout recovery'), 'p1 banner');
      await click(find('Annotate'), 'Annotate p1');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p1 overlay banner');
      await drawRectNote('Uncertain timeout note');

      const timedOutSave = deferNext('save_review');
      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note'), 'Send 1 Note');
      await waitFor(() => timedOutSave.used, 'in-flight timed-out save');
      timedOutSave.reject(new Error('save_review took longer than 30 seconds and was stopped.'));
      await waitFor(
        () => Boolean(panel()?.textContent.includes('could not be confirmed')) && Boolean(find('Check Saved Reviews')),
        'timeout unconfirmed guidance with Check Saved Reviews',
      );
      check(writes().length === 1, 'Timed-out save auto-retried');

      await click(find('Check Saved Reviews'), 'Check Saved Reviews');
      await waitFor(
        () => Boolean(row('r1')) && Boolean(find('Back to Draft')) && !byTitle('Refresh Reviews', panel())?.disabled,
        'history list while keeping draft',
      );
      check(Boolean(overlay()) && Boolean(document.querySelector('#review-overlay svg rect')),
        'Checking history closed the draft overlay or cleared drawn shapes');
      check(!find('New') && !find('Annotate') && !find('Approve'),
        'History check exposed conflicting draft/answer actions while active draft is kept');

      await click(row('r1'), 'Inspect saved r1 detail');
      await waitFor(() => panel()?.textContent.includes('Note on r1') && Boolean(find('Back to Draft')), 'read-only detail while keeping draft');
      check(!find('Edit') && !byTitle('Delete Review', panel()), 'Read-only history detail exposed Edit or Delete while draft active');

      await click(find('Back to Draft'), 'Back to Draft');
      await waitFor(
        () => panel()?.textContent.includes('Uncertain timeout note') && Boolean(find('Send 1 Note', overlay())),
        'restored draft after history check',
      );
      check(
        Boolean(document.querySelector('#review-overlay svg rect')) &&
        overlay()?.textContent.includes('Client Gamma is waiting for your review'),
        'Returning from history lost shapes or pending request binding',
      );

      await click(find('Send 1 Note', overlay()), 'Explicit Send 1 Note after checking history');
      await waitFor(() => writes().length === 2 && !overlay() && panel()?.textContent.includes('Uncertain timeout note'), 'explicit save succeeded');
      check(writes()[1].args.request_id === 'p1' && writes()[1].args.notes?.[0]?.shapes?.[0]?.kind === 'rect',
        'Explicit retry after history check sent wrong payload');

      // Part B: Malformed reply where the host actually saved the review: checking history shows it, detaches P2, and lets user exit with no duplicate write.
      await click(find('Reviews'), 'Back to list for Part B');
      await waitFor(() => Boolean(row('r1')) && !byTitle('Refresh Reviews', panel())?.disabled, 'list ready for Part B');
      const p2 = makePending('p2', 'Check landed save', firstDevice, 'Client Delta');
      pendingList = [p2];
      await pushAgents([agentCall('a2', 'running')]);
      await waitFor(() => find('Annotate') && panel()?.textContent.includes('Check landed save'), 'p2 banner');
      await click(find('Annotate'), 'Annotate p2');
      await waitFor(() => byLabel('Decline Review', overlay()), 'p2 overlay banner');
      await drawRectNote('Actually landed note');

      const malformedSave = deferNext('save_review');
      await click(await waitFor(() => find('Send 1 Note', overlay()), 'Send 1 Note for p2'), 'Send 1 Note for p2');
      await waitFor(() => malformedSave.used, 'in-flight malformed save');
      const landed = {
        ...makeRecord('r9', firstDevice),
        prompt: 'Check landed save',
        notes: [{
          number: 1, screenIndex: 1, kind: 'change', text: 'Actually landed note', status: 'open',
          resolution: null, shapes: [], elements: [], linkedNotes: [],
        }],
      };
      records.get(firstDevice).unshift(landed);
      pendingList = [];
      malformedSave.resolve(reply({}));
      await waitFor(
        () => Boolean(panel()?.textContent.includes('could not be confirmed')) && Boolean(find('Check Saved Reviews')),
        'malformed save unconfirmed guidance',
      );

      await click(find('Check Saved Reviews'), 'Check Saved Reviews after landed save');
      await waitFor(
        () => Boolean(panel()?.textContent.includes('r9')) && Boolean(panel()?.textContent.includes('Check landed save')),
        'landed review visible in history',
      );
      await click(find('Back to Draft'), 'Back to Draft after seeing landed review');
      await waitFor(
        () => !byLabel('Decline Review', overlay()) && Boolean(find('Save Note')) &&
          panel()?.textContent.includes('Actually landed note'),
        'draft preserved and detached after history confirmed p2 answered',
      );
      await click(find('Done', overlay()), 'Exit without duplicate write');
      await waitFor(() => !overlay() && Boolean(panel()?.textContent.includes('r9')), 'exited cleanly');
      check(writes().length === 3, 'Duplicate write occurred after inspecting landed review');
    },
  };

  const registry = validateScenarioRegistry(Object.keys(scenarios), SCENARIO_NAMES);
  if (!registry.ok) throw new Error(`Scenario registry mismatch: ${registry.error}`);

  return {
    async runScenario(name) {
      check(Object.hasOwn(scenarios, name), `Unknown test case: ${name}`);
      await waitFor(() => Boolean(
        socket?.readyState === 1 && connection?.isConnected && firstDevice &&
        panel()?.getClientRects().length && row('r1') && row('r2') &&
        !byTitle('Refresh Reviews', panel())?.disabled && otherDevice(),
      ), 'initial review list and connected demo');
      await reviewCommand('Review Screen');
      await settle();
      await scenarios[name]();
      await settle();
      check(uncaughtErrors.length === 0, `Uncaught page error: ${uncaughtErrors.join('; ')}`);
    },
    snapshot() {
      return { calls: calls.map(({ tool, args }) => [tool, args.id ?? args.review_id ?? null]), uncaughtErrors: [...uncaughtErrors] };
    },
    cleanup() {
      window.removeEventListener('error', onError);
      window.removeEventListener('unhandledrejection', onReject);
      DemoClient.prototype.attach = origAttach;
      DemoClient.prototype.receive = origReceive;
      Connection.prototype.request = origRequest;
    },
  };
}
