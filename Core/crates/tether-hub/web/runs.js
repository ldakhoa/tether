'use strict';

runHistory = (() => {
  const get = id => document.getElementById(id);
  const content = get('run-content');
  const pages = get('run-pages');
  const message = get('runs-message');
  const filters = { ci: get('run-source'), status: get('run-status'), failureKind: get('run-cause'), flaky: get('run-flaky'),
    flow: get('flow-name'), context: get('run-context'), flowFailureKind: get('flow-cause'),
    hasSelectorPatch: get('run-patch') };
  const labels = { pending: 'Pending', running: 'Running', passed: 'Passed', failed: 'Failed', skipped: 'Skipped', aborted: 'Cancelled', 'not-run': 'Not run' };
  const endings = new Map([
    ['size-limit', 'Recording stopped at the 100 MiB limit.'],
    ['storage-full', 'Recording stopped because video storage was full.'],
    ['cancelled', 'Recording stopped when the run was cancelled.'],
    ['runner-lost', 'Recording stopped when the runner disconnected.'],
    ['truncated', 'The end of this recording never arrived.'],
  ]);
  let generation = 0;
  let timer;
  let member;
  let previous = '';
  let snapshot = null;
  /** Whether the first answer is still to come, which the page says in place of an empty list. */
  let loading = false;
  let address = '';
  let closeVideo;
  let active = false;
  let live = true;
  let polling = false;
  let retry = 0;
  let request;

  function cancel() {
    generation++;
    clearTimeout(timer);
    request?.abort();
    request = null;
  }

  function schedule(delay, report) {
    clearTimeout(timer);
    polling = !!delay && (live || !!report) && active;
    if (polling && !document.hidden) timer = setTimeout(() => load(true), delay);
  }

  document.addEventListener?.('visibilitychange', () => {
    if (!polling) return;
    if (document.hidden) cancel();
    else load(true);
  });

  function toggle(enabled) {
    if (!active || !snapshot?.items || live === enabled) return;
    live = enabled;
    if (polling) cancel();
    polling = false;
    if (!live && retry) message.textContent = 'Live updates paused. Refresh to try again.';
    snapshot = { ...snapshot, live, updates: null };
    publishDashboard();
    if (live) load();
  }

  function validRun(run) {
    return typeof run === 'string' && /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i.test(run);
  }

  function assetPath(run, flow) {
    if (!validRun(run) || !Number.isSafeInteger(flow.idx) || flow.idx < 0 || flow.idx >= 500) return null;
    return `/api/v1/runs/${run}/flows/${flow.idx}`;
  }

  function link(label, address) {
    const node = element('a', '', label);
    node.href = address;
    return node;
  }

  function state(result) {
    if (result.status === 'failed' && result.flaky) return element('span', 'run-state failed', 'Flaky');
    if (result.status === 'failed' || result.status === 'aborted') {
      if (result.failureKind === 'environment') return element('span', 'run-state environment', 'Environment problem');
      if (result.failureKind === 'product') return element('span', 'run-state failed', 'Product failure');
    }
    return element('span', `run-state ${result.status}`, labels[result.status] || result.status);
  }

  function duration(milliseconds) {
    if (!Number.isFinite(milliseconds) || milliseconds < 0) return '—';
    if (milliseconds < 1000) return `${milliseconds} ms`;
    if (milliseconds < 60000) return `${(milliseconds / 1000).toFixed(1)} s`;
    return span(milliseconds / 1000);
  }

  function liveDevices(run) {
    if (run.status !== 'running' || !Array.isArray(run.watchDevices)) return [];
    return run.watchDevices.filter(device => /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i.test(device.id)
      && Number.isInteger(device.slot) && device.slot >= 0 && device.slot < 16).map(device => {
      const matching = run.flows.filter(flow => flow.device?.sessionId === device.sessionId);
      const current = matching.find(flow => flow.status === 'running');
      const source = (current || matching.at(-1))?.device;
      return { href: `/watch#${device.id}`, name: source?.deviceName || source?.deviceId || `Device ${device.slot + 1}`,
        platform: source?.platform, flow: current?.name || null };
    });
  }

  function overview(run, expanded) {
    const card = element('section');
    const top = element('div', 'toolbar');
    const heading = element('h2');
    const when = new Date(run.createdAt * 1000).toLocaleString();
    const source = run.isCi ? run.ci.provider || 'CI' : 'Local';
    const name = `${source} · ${when}`;
    if (expanded) heading.textContent = name;
    else heading.append(link(name, `/?run=${run.id}#runs`));
    top.append(heading, state(run));
    card.append(top);
    if (run.errorMessage) card.append(element('p', 'failure', run.errorMessage));
    const builds = run.build;
    const build = builds && [builds.appName, builds.versionName, builds.buildNumber && `(${builds.buildNumber})`].filter(Boolean).join(' ');
    const context = [build, run.createdBy, run.ci?.branch, run.ci?.commit?.slice(0, 10)].filter(Boolean).join(' · ');
    card.append(element('p', 'detail', context));
    if (run.serviceTier) {
      const keep = expanded && run.serviceTier.keep.length ? ` · Keep: ${run.serviceTier.keep.join(', ')}` : '';
      card.append(element('p', 'detail', `Requested services: ${run.serviceTier.name}${keep}`));
    }
    const failed = `${run.failed} failed${run.flakyCount ? ` (${run.flakyCount} flaky)` : ''}`;
    const counts = [`${run.total} ${run.total === 1 ? 'flow' : 'flows'}`, `${run.passed} passed`, failed, `${run.skipped} skipped`];
    if (run.finishedAt != null) counts.push(duration((run.finishedAt - run.createdAt) * 1000));
    card.append(element('div', '', counts.join(' · ')));
    if (expanded) {
      const links = element('div', 'actions');
      if (builds) links.append(link('Open Build', `/?build=${builds.id}#builds`), link('Runs for This Build', `/?build=${builds.id}#runs`));
      if (/^https?:\/\//i.test(run.ci?.jobUrl || '')) {
        const job = link('Open CI Job', run.ci.jobUrl);
        job.rel = 'noreferrer noopener';
        job.target = '_blank';
        links.append(job);
      }
      if (links.children.length) card.append(links);
      for (const device of run.live) {
        const row = element('div', 'toolbar');
        const open = link('Watch', device.href);
        open.target = '_blank';
        open.rel = 'noopener noreferrer';
        row.append(element('span', '', [device.name, device.flow].filter(Boolean).join(' · ')), open);
        card.append(row);
      }
      for (const device of run.deviceReset?.devices || []) {
        const done = device.runReset.done.join(', ');
        const failed = device.runReset.failed.join(', ');
        const summary = [device.deviceName || device.deviceId, device.cold && 'Cold start', done && `Reset: ${done}`, failed && `Failed: ${failed}`];
        card.append(element('p', 'detail', summary.filter(Boolean).join(' · ')));
      }
    }
    return card;
  }

  function preview(path, flow) {
    if (flow.status !== 'passed' && flow.status !== 'failed') return null;
    if (flow.hasScreenshot === true && path) {
      return {
        src: `${path}/screenshot`,
        label: flow.status === 'passed' ? 'Final screen' : 'Screen at failure',
      };
    }
    switch (flow.screenshotNote) {
      case 'too-large': return { note: 'The screenshot exceeded 5 MiB.' };
      case 'not-image': return { note: 'The device did not return a PNG or JPEG image.' };
      case 'storage-full': return { note: 'The hub had no space for the screenshot.' };
      case 'not-taken': return { note: 'The device did not return a screenshot.' };
      case 'connection-lost': return { note: 'The device connection ended before the screenshot arrived.' };
      default: return null;
    }
  }

  function movie(path, flow) {
    const video = flow.video;
    if (!path || !video) return null;
    if (video.notRecorded === 'jpeg') return { note: 'The device sent still images instead of video.' };
    if (video.notRecorded === 'no-keyframe') return { note: 'The stream had no keyframe to start a video.' };
    if (video.evicted) return { note: 'This video was removed to free space or meet the retention policy.' };
    if (video.ended !== true) return { note: 'Recording in progress…' };
    const note = endings.get(video.endReason);
    if (!Number.isSafeInteger(video.bytes) || video.bytes <= 0 || video.bytes > 100 * 1024 * 1024) {
      return { note: note || 'No video frames were recorded.' };
    }
    return { note, play: (target, shortcuts = false) => {
      if (!snapshot?.run?.flows.includes(flow)) return;
      if (target && (!Number.isSafeInteger(target.step) || target.step < 0 ||
          !Number.isSafeInteger(target.attempt) || target.attempt < 0 ||
          !(target.attempt === 0 ? flow.steps?.[target.step] : target.step === 0 && flow.attempts?.[target.attempt]?.steps))) return;
      closeVideo?.();
      closeVideo = flowPlayer.open(get('flow-video'), `${path}/video`, flow, note, () => { closeVideo = null; }, target, shortcuts);
    } };
  }

  function failedChecks(step) {
    if (step.status !== 'failed' || !Array.isArray(step.expectations) || !step.expectations.length) return [];
    const notes = step.expectations.flatMap(check => {
      const selector = ['id', 'text', 'role'].flatMap(key => typeof check.expected?.[key] === 'string'
        ? [key + ' ' + JSON.stringify(check.expected[key])] : []);
      const line = Number.isSafeInteger(check.line) && check.line > 0 ? 'Line ' + check.line + ' · ' : '';
      if (!line && !selector.length && !check.before) return [];
      const target = selector.join(' · ') || 'check #' + check.entry;
      if (check.before) {
        const state = check.group === 'gone' ? 'Already absent' : 'Already visible';
        return [line + state + ' before the touch · ' + target + '. No touch was sent.'];
      }
      const change = check.group === 'gone' ? 'to disappear' : 'to appear';
      return [line + 'Expected ' + target + ' ' + change];
    });
    const ranges = step.removeLines;
    if (!step.expectations.some(check => check.before) &&
      Array.isArray(ranges) && ranges.length && ranges.length <= 16 && ranges.every(pair =>
      Array.isArray(pair) && pair.length === 2 && pair.every(Number.isSafeInteger) &&
      pair[0] >= 1 && pair[0] <= pair[1] && pair[1] <= 1000000)) {
      const lines = ranges.map(([first, last]) => first === last ? first : first + '–' + last);
      notes.push('To accept this change, review removing these flow lines: ' + lines.join(', ') + '.');
    }
    return notes;
  }

  function switchEvidence(step) {
    if (step.name !== 'turn_on' && step.name !== 'turn_off') return null;
    const state = step.name === 'turn_on' ? 'on' : 'off';
    if (step.status === 'passed') {
      if (step.stateChange === 'already_satisfied') return `Already ${state} · No press needed`;
      if (step.stateChange === 'changed') return `Turned ${state}`;
    } else if (step.status === 'failed') {
      if (step.stateChange === 'refused') return 'Press refused · No input sent';
      if (step.stateChange === 'failed') return `Did not turn ${state}`;
      if (step.stateChange === 'uncertain') return 'Switch state uncertain';
    }
    return null;
  }

  function prepareFlow(run, flow) {
    const path = assetPath(run, flow);
    flow.preview = preview(path, flow);
    flow.movie = movie(path, flow);
    if (flow.skipReason === 'tag-filter') flow.skipReason = 'Excluded by tags';
    if (flow.skipReason === 'app-mismatch') flow.skipReason = 'For another app';
    for (const step of flow.steps || []) {
      const reach = step.reach === 'verified' ? 'Target verified' : step.reach === 'delivered' ? 'Gesture delivered'
        : step.reach === 'unchecked' ? 'Target not verified' : null;
      const effect = step.effect === 'confirmed' ? 'Expected change confirmed' : step.effect === 'failed' ? 'Expected change failed' : null;
      step.checkNotes = failedChecks(step);
      step.evidence = [reach, switchEvidence(step) ?? effect].filter(Boolean).join(' · ');
    }
  }

  function copySnippet(label, value) {
    const copy = button(label, true, async () => {
      try { await navigator.clipboard.writeText(value); copy.textContent = 'Copied'; }
      catch { copy.textContent = 'Select the text to copy it'; }
    });
    copy.setAttribute('aria-live', 'polite');
    return copy;
  }

  function timeline(flow) {
    const card = element('section');
    const top = element('div', 'toolbar');
    top.append(element('h3', '', `${flow.idx + 1}. ${flow.name}`), state(flow));
    const subtitle = [flow.file, flow.device?.deviceName || flow.device?.deviceId, flow.device?.platform,
      flow.durationMs != null && duration(flow.durationMs), flow.skipReason].filter(Boolean).join(' · ');
    card.append(top, element('p', 'detail', subtitle));
    if (flow.attempts) {
      const attempts = flow.attempts.map((attempt, index) => {
        const outcome = attempt.outcome === 'passed' ? 'Passed' : attempt.outcome === 'environment' ? 'Environment problem' : `Failed at step ${attempt.steps}`;
        return `${index + 1}. ${outcome} · ${duration(attempt.durationMs)}`;
      });
      card.append(element('p', 'detail', attempts.join(' → ')), element('p', 'detail', 'Showing the first failure.'));
    }
    if (flow.failureMessage) card.append(element('p', 'failure', flow.failureMessage));
    if (flow.movie?.play) {
      card.append(button('Play Video', true, () => flow.movie.play()));
      flow.attempts?.forEach((attempt, index) => {
        if (attempt.steps) card.append(button(`Attempt ${index + 1}`, true, () => flow.movie.play({ attempt: index, step: 0 })));
      });
    }
    if (flow.movie?.note) card.append(element('p', 'detail', flow.movie.note));
    if (flow.preview?.note) card.append(element('p', 'detail', flow.preview.note));
    if (flow.preview?.src) {
      const anchor = link('', flow.preview.src);
      anchor.target = '_blank';
      anchor.rel = 'noopener noreferrer';
      const image = element('img', 'flow-screen');
      image.loading = 'lazy';
      image.alt = `${flow.preview.label} for ${flow.name}`;
      image.src = flow.preview.src;
      anchor.append(image, element('span', '', flow.preview.label));
      card.append(anchor);
    }
    if (!flow.steps?.length) return card;
    const details = element('details');
    details.open = flow.status === 'failed';
    details.append(element('summary', '', `${flow.steps.length} ${flow.steps.length === 1 ? 'step' : 'steps'}`));
    const list = element('ol');
    for (const [position, step] of flow.steps.entries()) {
      const row = element('li');
      const text = element('div', '', step.name);
      text.append(element('div', 'detail', [duration(step.durationMs), step.evidence, step.reachNote].filter(Boolean).join(' · ')));
      if (step.message) text.append(element('p', 'failure', step.message));
      for (const note of step.checkNotes) text.append(element('p', 'detail', note));
      if (flow.movie?.play) text.append(button('View in video', true, () => flow.movie.play({ attempt: 0, step: position })));
      if (step.suggestions?.length) text.append(element('h3', '', 'Selectors to review'));
      for (const suggestion of step.suggestions || []) {
        text.append(element('pre', '', suggestion.yaml), copySnippet('Copy Selector', suggestion.yaml));
        if (suggestion.patch?.[0]) {
          const patch = JSON.stringify(suggestion.patch, null, 2);
          const review = element('details');
          review.append(element('summary', '', `Review patch · ${suggestion.patch[0].path}`),
            element('p', 'detail', 'Check the target and apply only one patch to the original flow.'),
            element('pre', '', patch), copySnippet('Copy Patch', patch));
          text.append(review);
        }
      }
      row.append(text, state(step));
      list.append(row);
    }
    details.append(list);
    details.ontoggle = () => { expanded.set(flow.idx, details.open); };
    if (expanded.has(flow.idx)) details.open = expanded.get(flow.idx);
    card.append(details);
    return card;
  }

  const expanded = new Map();
  function listing(result, query) {
    const pageLink = (direction, cursor) => {
      if (!cursor) return null;
      const params = new URLSearchParams(query);
      params.delete('after');
      params.delete('before');
      params.set(direction, cursor);
      return `/?${params}#runs`;
    };
    const owner = member;
    async function preview(id, signal) {
      const available = () => !signal.aborted && owner === member && location.hash === '#runs'
        && snapshot?.preview === preview && !snapshot.filtering && result.items.some(item => item.id === id);
      if (!available() || !validRun(id)) throw new Error('This run is no longer available.');
      const details = await buildLibrary.api(`runs/${id}`, 'GET', undefined, signal);
      if (!available() || details?.id !== id || !Array.isArray(details.flows)) throw new Error('This run is no longer available.');
      return details;
    }
    function open(href) {
      const match = /^\/\?run=([\da-f-]+)(?:&case=[1-9]\d{0,2}(?:&step=[1-9]\d{0,4})?)?#runs$/i.exec(href);
      if (!match || !validRun(match[1])) return false;
      const id = match[1];
      if (owner !== member || location.hash !== '#runs' || snapshot?.open !== open || snapshot.filtering ||
          !result.items.some(item => item.id === id)) return true;
      const params = new URLSearchParams(location.search);
      const list = new URLSearchParams();
      for (const key of ['build', ...Object.keys(filters), 'after', 'before']) {
        if (params.has(key)) list.set(key, params.get(key));
      }
      const returnTo = `/${list.size ? `?${list}` : ''}#runs`;
      history.replaceState({ owner, focusRun: id }, '', returnTo);
      history.pushState({ owner, run: id, returnTo }, '', href);
      showView();
      return true;
    }
    const restore = history.state?.owner === member && validRun(history.state?.focusRun) ? history.state.focusRun : null;
    return { items: result.items, newer: pageLink('after', result.prevCursor), older: pageLink('before', result.nextCursor), preview, open, restore, live, toggle };
  }

  function drawList(result) {
    const cards = result.items.map(run => overview(run, false));
    if (!cards.length) cards.push(element('p', 'detail', 'No runs found. Change the filters or record a run from the command line.'));
    content.replaceChildren(...cards);
    pages.replaceChildren();
    if (result.newer) pages.append(link('Newer', result.newer));
    if (result.older) pages.append(link('Older', result.older));
  }

  function syncAddress(filtering = false) {
    if (address !== location.search) {
      closeVideo?.();
      flowPlayer.forget();
      address = location.search;
      retry = 0;
      previous = '';
      // Only a dashboard that makes stale rows inert can keep them during the debounce.
      snapshot = filtering && dashboardFeatures.pendingRunFilters && snapshot?.items
        ? { ...snapshot, filtering: true, updates: null, restore: null } : null;
      expanded.clear();
      content.replaceChildren();
      pages.replaceChildren();
      publishDashboard();
    }
  }

  async function load(automatic = false) {
    cancel();
    polling = automatic;
    const serial = generation;
    const query = new URLSearchParams(location.search);
    const run = query.get('run');
    const build = query.get('build');
    syncAddress();
    loading = !snapshot;
    if (loading) publishDashboard();
    get('run-filters').hidden = !!run;
    const all = get('all-runs');
    const state = history.state;
    const returning = run && state?.owner === member && state?.run === run && /^\/(?:\?[^#]*)?#runs$/.test(state.returnTo);
    all.hidden = !run && !build;
    all.href = returning ? state.returnTo : '/#runs';
    all.textContent = returning ? 'Back to results' : 'All Runs';
    all.onclick = returning ? event => {
      if (event.button || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
      event.preventDefault();
      history.back();
    } : null;
    get('runs-title').textContent = run ? 'Run Details' : build ? `Runs for Build ${build}` : 'Flow Runs';
    query.set('limit', '25');
    try {
      request = new AbortController();
      const result = await buildLibrary.api(run ? `runs/${encodeURIComponent(run)}` : `runs?${query}`, 'GET', undefined, request.signal);
      if (serial !== generation) return;
      request = null;
      retry = 0;
      loading = false;
      message.textContent = '';
      const signature = JSON.stringify(result);
      const updating = run ? result.status === 'running' || result.flows.some(flow => flow.video?.ended === false)
        : result.items.some(item => item.status === 'running');
      schedule(updating ? 5000 : run ? 0 : 15000, run);
      if (previous !== signature && !run && automatic && dashboard && snapshot?.items?.length && result.items.length &&
          !snapshot.items.some(item => item.id === result.items[0].id) &&
          (window.scrollY > 0 || get('run-results').contains(document.activeElement) || document.querySelector('dialog[open]'))) {
        const apply = () => {
          if (snapshot?.updates !== apply) return;
          snapshot = listing(result, query);
          previous = signature;
          publishDashboard();
        };
        snapshot = { ...snapshot, updates: apply };
        publishDashboard();
      } else if (previous !== signature) {
        if (run) {
          result.live = liveDevices(result);
          for (const flow of result.flows) prepareFlow(result.id, flow);
        }
        snapshot = run ? { run: result, returning: !!returning } : listing(result, query);
        if (dashboard) publishDashboard();
        else if (run) {
          pages.replaceChildren();
          content.replaceChildren(overview(result, true), ...result.flows.map(timeline));
        } else drawList(snapshot);
        previous = signature;
      } else if (snapshot?.updates) {
        snapshot = { ...snapshot, updates: null };
        publishDashboard();
      }
    } catch (error) {
      if (serial !== generation) return;
      request = null;
      const transient = error instanceof TypeError || error.name === 'HubUnreachable' || error.status === 429 || error.status >= 500;
      schedule(transient ? Math.min(60000, 5000 * 2 ** retry++) : 0, run);
      if (!transient || snapshot?.filtering) {
        snapshot = null;
        previous = '';
        content.replaceChildren();
        pages.replaceChildren();
        publishDashboard();
      }
      loading = false;
      publishDashboard();
      message.textContent = error.message + (polling ? ' Retrying automatically.' : '');
    }
  }

  function filter() {
    cancel();
    polling = false;
    const query = new URLSearchParams(location.search);
    for (const key of ['after', 'before']) query.delete(key);
    for (const [key, control] of Object.entries(filters)) {
      if (control.value.trim()) query.set(key, control.value.trim());
      else query.delete(key);
    }
    history.replaceState(null, '', `/${query.size ? `?${query}` : ''}#runs`);
    syncAddress(true);
    timer = setTimeout(load, 200);
  }

  for (const [key, control] of Object.entries(filters)) {
    if (key === 'flow' || key === 'context') control.oninput = filter;
    else control.onchange = filter;
  }
  get('refresh-runs').onclick = () => load();

  function show(visible, fleet) {
    cancel();
    active = !!visible;
    polling = false;
    if (!visible || member !== fleet?.member_id) {
      live = true;
      retry = 0;
      closeVideo?.();
      flowPlayer.forget();
      member = fleet?.member_id;
      expanded.clear();
      previous = '';
      snapshot = null;
      content.replaceChildren();
      pages.replaceChildren();
      message.textContent = '';
    }
    if (!visible) return;
    const params = new URLSearchParams(location.search);
    for (const [key, control] of Object.entries(filters)) control.value = params.get(key) || '';
    load();
  }
  return { show, snapshot: () => snapshot ?? (loading ? { loading: true } : null) };
})();

if (joined) showSections();
