'use strict';

const connectWatchDashboard = (() => {
  const get = id => document.getElementById(`watch-${id}`);
  const canvas = get('canvas');
  const context = canvas.getContext('2d');
  const placeholder = get('placeholder');
  const inspector = get('activity');
  const status = get('status');
  const retry = get('retry');
  const signIn = get('sign-in');
  const report = get('report');
  const uuid = /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i;
  const id = location.hash.slice(1);
  const actions = {
    run_in_guest: 'Run device command', network: 'Change network',
    turn_on: 'Turn on', turn_off: 'Turn off',
    boot: 'Start device', shutdown: 'Shut down device', install: 'Install build',
    screenshot: 'Take screenshot', query: 'Read UI tree',
    tap: 'Tap', double_tap: 'Double tap', long_press: 'Long press', pinch: 'Pinch', swipe: 'Swipe',
    scroll: 'Scroll', key: 'Press key', button: 'Press button', launch: 'Launch app', terminate: 'Terminate app',
    open_url: 'Open URL', rotate: 'Rotate', fold: 'Change posture', back: 'Go back', visible: 'Check visible',
    absent: 'Check absent', field_value: 'Check focused field', settle: 'Wait for idle', wait_for: 'Wait for element', type: 'Type', clear_state: 'Clear app data',
    ime_action: 'Press keyboard action',
  };
  const messages = {
    connecting: 'Connecting…', live: 'Live', stalled: 'Waiting for updates', ended: 'Session ended', retrying: 'Reconnecting…',
    full: 'Four viewers are already connected.', invalid: 'Invalid watch link.', access: 'Sign in to watch.',
  };
  const steps = new Map();
  const sections = new Map();
  let currentTest;
  let socket;
  let retryTimer;
  let backoff = 1000;
  let draw;
  let image;
  let incoming;
  let pictureVersion = 0;
  let decoding = false;
  let gesture;
  let fade;
  let missed = false;
  let paused = false;
  let finished = false;
  let accessVersion = 0;
  let member;
  let visible = false;
  let received = 0;
  let failures = 0;

  function state(name) {
    status.dataset.state = name;
    status.textContent = messages[name];
    signIn.hidden = name !== 'access';
    if (name === 'access') {
      // A signed-out browser must not keep the previous member's screen or exports.
      clearTimeout(fade);
      finished = false;
      member = null;
      image?.close();
      image = gesture = currentTest = null;
      canvas.width = canvas.height = 1;
      canvas.hidden = true;
      placeholder.hidden = false;
      sections.clear();
      steps.clear();
      received = failures = 0;
      missed = false;
      render();
      report.hidden = true;
      report.removeAttribute('href');
    }
    retry.hidden = !['full', 'access', 'retrying'].includes(name);
    // A live update can arrive before the tab's sign-in check has finished.
    if (canvas.hidden && (visible || name === 'access' || name === 'invalid')) {
      placeholder.textContent = name === 'live' ? 'Waiting for the device screen…' : messages[name];
    }
  }

  function node(tag, className, text) {
    const result = document.createElement(tag);
    result.className = className;
    result.textContent = text;
    return result;
  }

  function interrupt() {
    missed = true;
    for (const group of sections.values()) {
      if (group.result?.status === 'running') group.interrupted = true;
      for (const [key, row] of group.rows) {
        if (row.status === 'running') group.rows.set(key, { ...row, status: 'unknown', outcome: 'Unknown' });
      }
    }
    render();
  }

  function render() {
    const groups = Array.from(sections.values(), section => {
      const result = section.result?.status === 'running' && (finished || section.interrupted)
        ? { status: 'unknown', label: finished ? 'Session ended · No result received' : 'Verification status unknown' } : section.result;
      const closed = finished || result?.status === 'passed' || result?.status === 'failed';
      const rows = Array.from(section.rows.values(), row => {
        if (!closed || (row.status !== 'running' && row.status !== 'unknown')) return row;
        if (result?.status === 'failed' && result.step === row.step) return { ...row, status: 'failed', outcome: 'Failed' };
        return { ...row, status: 'unknown', outcome: 'No result' };
      });
      return { ...section, result, rows };
    });
    const note = missed ? 'Some updates may be missing · Not saved' : 'Up to 100 steps · Not saved';
    if (draw) {
      const targets = [];
      for (const group of groups) {
        for (const row of group.rows) {
          if (row.failure && row.step !== group.result?.step) {
            targets.push({ order: row.failure, id: group.id, step: row.step });
          }
        }
        if (group.result?.failure) {
          targets.push({ order: group.result.failure, id: group.id, step: group.result.step });
        }
      }
      targets.sort((left, right) => left.order - right.order);
      draw({ groups, note, received, targets, failure: targets.at(-1) });
      return;
    }
    const following = inspector.scrollHeight - inspector.clientHeight - inspector.scrollTop < 32;
    const opened = new Map(Array.from(inspector.querySelectorAll('details'), item => [item.dataset.flow, item.open]));
    const heading = node('div', 'watch-heading', '');
    heading.append(node('h2', '', 'Agent Activity'), node('p', '', note));
    inspector.replaceChildren(heading);
    if (!groups.length) inspector.append(node('p', 'watch-empty', 'No steps received yet.'));
    for (const group of groups) {
      const details = node('details', '', '');
      details.dataset.flow = group.id;
      details.open = !group.closeNow && (opened.get(group.id) ?? !group.collapsed);
      sections.get(group.id).closeNow = false;
      const summary = node('summary', '', group.title);
      if (group.result) {
        const status = node('span', 'watch-result', group.result.label);
        status.dataset.status = group.result.status;
        summary.append(status);
      }
      details.append(summary);
      for (const row of group.rows) {
        const item = node('div', 'watch-step', `${row.step}. ${row.label}`);
        item.dataset.status = row.status;
        item.append(node('small', '', row.outcome));
        details.append(item);
      }
      if (group.file) {
        const actions = node('div', 'watch-export', '');
        const copy = node('button', '', 'Copy YAML');
        const download = node('button', '', 'Download');
        copy.onclick = group.file.copy;
        download.onclick = group.file.download;
        actions.append(copy, download, node('small', '', group.notice ?? ''));
        details.append(actions);
      }
      inspector.append(details);
    }
    if (following) inspector.scrollTop = inspector.scrollHeight;
  }

  function exportFile(group, yaml, flow) {
    return {
      async copy() {
        if (!visible || sections.get(group.id) !== group) return;
        try {
          await navigator.clipboard.writeText(yaml);
          group.notice = 'Copied';
        } catch {
          group.notice = 'Cannot copy. Try Download instead.';
        }
        render();
      },
      download() {
        if (!visible || sections.get(group.id) !== group) return;
        const link = document.createElement('a');
        link.download = `verified-flow-${flow}.yaml`;
        try {
          const url = URL.createObjectURL(new Blob([yaml], { type: 'application/yaml' }));
          link.href = url;
          setTimeout(() => URL.revokeObjectURL(url), 30000);
          link.click();
        } catch {
          group.notice = 'Cannot download. Try Copy YAML instead.';
          render();
        }
      },
    };
  }

  const positive = value => Number.isInteger(value) && value > 0 && value <= 0xffffffff;

  function verification(event) {
    const meta = event.verification;
    if (!meta || !positive(meta.flow) || !positive(meta.attempt) || !positive(meta.steps) || meta.steps < 2
        || typeof meta.refined !== 'boolean' || event.test !== undefined || event.direct
        || (event.action !== undefined && (event.flow !== meta.flow || event.step > meta.steps || event.result !== undefined))
        || (meta.name !== undefined && (typeof meta.name !== 'string' || !meta.name.trim()
          || new Blob([meta.name]).size > 128 || /[\u0000-\u001f\u007f-\u009f]/.test(meta.name)))) return;
    const id = `verify:${meta.flow}`;
    const title = `Verify · try ${meta.attempt}${meta.refined ? ' · refined' : ''}${meta.name ? ` · ${meta.name}` : ''}`;
    const group = sections.get(id) ?? { id, title, total: meta.steps, rows: new Map(), result: { status: 'running', label: 'Verifying…' } };
    if (group.title !== title || group.total !== meta.steps || group.result.status !== 'running') return;
    const result = event.result;
    if (result !== undefined) {
      if (!result || (result.status !== 'passed' && (result.yaml !== undefined || result.oversized !== undefined))) return;
      if (result.status === 'unavailable') {
        group.result = { status: 'failed', label: 'Preflight failed · No steps ran' };
      } else if (result.status === 'failed' && positive(result.step) && result.step <= meta.steps) {
        group.result = { status: 'failed', label: result.step === 1 ? 'Reset failed' : `Failed at step ${result.step}` };
      } else if (result.status === 'passed' && (result.oversized === undefined || typeof result.oversized === 'boolean')) {
        if (result.yaml !== undefined) {
          if (typeof result.yaml !== 'string' || result.oversized || new Blob([JSON.stringify(result.yaml)]).size > 32768
              || !result.yaml.startsWith(`# MCP capture verified on try ${meta.attempt} (`)) return;
          group.file = exportFile(group, result.yaml, meta.flow);
        }
        group.result = { status: 'passed', label: result.oversized ? 'Passed · YAML too large to share' : 'Passed' };
      } else return;
      if (group.result.status === 'failed') {
        group.result.failure = ++failures;
        if (result.status === 'failed') group.result.step = result.step;
      }
    }
    if (!sections.has(id) && currentTest) {
      currentTest.collapsed = currentTest.closeNow = true;
      currentTest = null;
    }
    sections.set(id, group);
    return group;
  }

  function paint() {
    if (!visible || !image) return;
    const { width, height } = image;
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    context.drawImage(image, 0, 0);
    placeholder.hidden = true;
    canvas.hidden = false;
    if (!gesture) return;
    const { point, end } = gesture;
    const radius = Math.max(width, height) * 0.022;
    context.beginPath();
    context.lineCap = 'round';
    context.strokeStyle = '#007aff';
    context.lineWidth = radius * 0.55;
    if (end) {
      context.moveTo(point[0] * width, point[1] * height);
      context.lineTo(end[0] * width, end[1] * height);
      context.stroke();
      context.beginPath();
    }
    const center = end || point;
    context.arc(center[0] * width, center[1] * height, radius, 0, Math.PI * 2);
    context.fillStyle = '#007aff75';
    context.fill();
    context.lineWidth = radius * 0.23;
    context.stroke();
  }

  // Keep the last displayed picture on reconnect or a normal end. A decode
  // started on the old connection may still finish after the next one opens.
  function discardPending() {
    pictureVersion++;
    incoming = null;
  }

  async function frame(bytes) {
    incoming = bytes;
    if (decoding) return;
    decoding = true;
    while (incoming) {
      const version = pictureVersion;
      const blob = new Blob([incoming], { type: 'image/png' });
      incoming = null;
      try {
        const next = await createImageBitmap(blob);
        if (version !== pictureVersion) {
          next.close();
          continue;
        }
        image?.close();
        image = next;
        paint();
      } catch {
        if (visible && version === pictureVersion && !image) placeholder.textContent = 'Could not display this frame.';
      }
    }
    decoding = false;
  }

  function validPoint(point) {
    return Array.isArray(point) && point.length === 2
      && point.every(value => Number.isFinite(value) && value >= 0 && value <= 1);
  }

  // Retries reuse the flow number. A viewer joining at a later step already
  // knows the flow got past step 1. Repeated points on step 1 are still one step.
  function flowGroup(source, event) {
    let group;
    // The last retained row identifies the latest attempt, even if its
    // first step has already left the 100-step history.
    for (const section of steps.values()) {
      if (section.source === source) group = section;
    }
    if (!group || (event.step === 1 && event.status === 'running' && group.firstFinished)) {
      const attempt = (group?.attempt ?? 0) + 1;
      const id = attempt === 1 ? source : `${source}:attempt:${attempt}`;
      const title = `Flow ${event.flow}` + (attempt === 1 ? '' : ` · Attempt ${attempt}`);
      group = { id, title, source, attempt, rows: new Map() };
    }
    if (event.step > 1 || event.status !== 'running') group.firstFinished = true;
    return group;
  }

  function activity(event) {
    if (event.verification !== undefined && event.action === undefined) {
      if (verification(event)) render();
      return;
    }
    if (!Object.hasOwn(actions, event.action) || !['running', 'passed', 'failed'].includes(event.status)
        || !positive(event.flow) || !positive(event.step) || event.result !== undefined
        || (event.test !== undefined && !positive(event.test))
        || (event.characters !== undefined && (!Number.isSafeInteger(event.characters) || event.characters < 0))
        || ((event.action === 'turn_on' || event.action === 'turn_off') && event.characters !== undefined)
        || (event.point !== undefined && !validPoint(event.point))
        || (event.action === 'scroll' && !!event.point !== !!event.end)
        || (event.end !== undefined && (!event.point || !['swipe', 'scroll'].includes(event.action) || !validPoint(event.end)))) return;
    const direct = event.direct === true;
    const source = `${direct ? 'device' : 'flow'}:${event.flow}`;
    let group;
    if (event.verification !== undefined) {
      group = verification(event);
      if (!group) return;
    } else {
      if (event.test || direct) {
        const id = event.test ? `test:${event.test}` : source;
        const title = event.test ? 'Test' : 'Device actions';
        group = sections.get(id) ?? { id, title, rows: new Map(), count: 0 };
      } else group = flowGroup(source, event);
      sections.set(group.id, group);
      currentTest = event.test ? group : null;
    }
    const key = `${group.id}:${source}:${event.step}`;
    const label = event.action === 'type' && Number.isSafeInteger(event.characters)
      ? `Type ${event.characters} character${event.characters === 1 ? '' : 's'}` : actions[event.action];
    const prior = group.rows.get(key);
    if (!prior) received++;
    const step = event.test ? (prior?.step ?? ++group.count) : event.step;
    const failure = event.status === 'failed' ? prior?.failure ?? ++failures : undefined;
    group.rows.set(key, { step, failure, label: event.test && !direct ? `Flow ${event.flow} · ${label}` : label, status: event.status,
      outcome: { running: 'Running', failed: 'Failed', passed: 'Passed' }[event.status] });
    steps.set(key, group);
    if (steps.size > 100) {
      const [oldest, parent] = steps.entries().next().value;
      steps.delete(oldest);
      parent.rows.delete(oldest);
      if (!parent.rows.size && !parent.result) sections.delete(parent.id);
    }
    if (event.point && gesture?.key !== key) {
      gesture = { key, point: event.point, end: event.end };
      paint();
      clearTimeout(fade);
      fade = setTimeout(() => { gesture = null; paint(); }, 800);
    }
    render();
  }

  function receive(data) {
    if (typeof data !== 'string') {
      if (status.dataset.state === 'live') void frame(data);
      return;
    }
    let event;
    try { event = JSON.parse(data); } catch { return; }
    if (!event || typeof event !== 'object' || Array.isArray(event)) return;
    if ((event.state === 'live' || event.state === 'lagged') && typeof event.runId === 'string' && uuid.test(event.runId)) {
      report.setAttribute('href', `/?run=${event.runId}#runs`);
      report.hidden = !visible;
    }
    if (event.state === 'live') {
      backoff = 1000;
      state('live');
    } else if (event.state === 'stalled') {
      discardPending();
      state('stalled');
    } else if (event.state === 'lagged') {
      interrupt();
    } else if (event.state === 'ended' || event.state === 'full') {
      finished = event.state === 'ended';
      state(event.state);
      if (finished) render();
      closeSocket();
      // An end can mean sign-out. A full feed can also interrupt a returning tab's check.
      if (finished || !visible) void checkAccess();
    } else if (!event.state) activity(event);
  }

  function closeSocket() {
    accessVersion++;
    clearTimeout(retryTimer);
    discardPending();
    if (socket) {
      socket.onclose = socket.onmessage = null;
      socket.close();
      socket = null;
    }
  }

  // Keep the last authorized view in memory during a check, but don't expose
  // it to a returning tab until we know it still belongs to the same member.
  function showView(allowed) {
    visible = allowed && !document.hidden && !paused;
    inspector.hidden = !visible;
    report.hidden = !visible || !report.getAttribute('href');
    canvas.hidden = !visible || !image;
    placeholder.hidden = !canvas.hidden;
    if (visible && image) paint();
    else if (visible) state(status.dataset.state);
  }

  function retryLater(version, task) {
    retryTimer = setTimeout(() => {
      if (version === accessVersion) task();
    }, backoff);
    backoff = Math.min(10000, backoff * 2);
  }

  async function checkAccess(ready) {
    // Pin the viewer before the first socket, not at the first end notice.
    // A superseded check must neither clear a new view nor open a socket.
    const version = ++accessVersion;
    clearTimeout(retryTimer);
    showView(false);
    placeholder.textContent = 'Checking sign-in…';
    let account;
    try {
      const reply = await fetch('/api/account', { cache: 'no-store', signal: AbortSignal.timeout(5000) });
      if (reply.ok) account = await reply.json();
      else if (reply.status !== 401 && reply.status !== 403) throw new Error();
    } catch {
      if (version === accessVersion) {
        placeholder.textContent = 'Could not check sign-in. Retrying…';
        retryLater(version, () => checkAccess(ready));
      }
      return;
    }
    if (version !== accessVersion) return;
    // Setup and signed-out pages also get HTTP 200, without a profile.
    const id = account?.profile?.id;
    if (typeof id !== 'string' || !id || (member && member !== id)) {
      closeSocket();
      state('access');
      return;
    }
    member = id;
    showView(true);
    ready?.(version);
  }

  function reconnect(previous) {
    if (previous !== socket) return;
    closeSocket();
    if (sections.size) interrupt();
    state('retrying');
    void checkAccess(version => retryLater(version, openSocket));
  }

  function openSocket() {
    if (finished || paused) return;
    closeSocket();
    if (!uuid.test(id)) return state('invalid');
    state('connecting');
    void checkAccess(() => {
      const url = new URL(`/api/watch/${id}`, location.href);
      url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
      const opened = new WebSocket(url);
      socket = opened;
      opened.binaryType = 'arraybuffer';
      opened.onmessage = event => { if (opened === socket) receive(event.data); };
      opened.onclose = () => reconnect(opened);
    });
  }

  retry.onclick = openSocket;
  document.addEventListener('visibilitychange', () => {
    if (paused || ['access', 'invalid'].includes(status.dataset.state)) return;
    if (document.hidden) showView(false);
    else if (socket || finished || status.dataset.state === 'full') void checkAccess();
    else openSocket();
  });
  addEventListener('pagehide', () => { paused = true; showView(false); closeSocket(); });
  addEventListener('pageshow', () => {
    if (!paused) return;
    paused = false;
    if (status.dataset.state === 'access') return;
    if (finished) return void checkAccess();
    if (sections.size) interrupt();
    openSocket();
  });
  addEventListener('hashchange', () => location.reload());
  render();
  openSocket();
  return update => {
    draw = update;
    inspector.replaceChildren();
    render();
  };
})();
