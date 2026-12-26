'use strict';

const flowPlayer = (() => {
  const millis = value => Number.isSafeInteger(value) && value >= 0;
  const coordinate = value => Number.isFinite(value) && value >= 0 && value <= 1;

  function clock(time) {
    const seconds = Math.floor(time / 1000);
    return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
  }

  function timeline(flow, index, length) {
    const { meta, chunks } = index;
    const steps = [];
    const offsets = Array.isArray(meta.stepStartsMs) ? meta.stepStartsMs : [];
    const attempts = Array.isArray(flow.attempts) ? flow.attempts : [];
    let start = millis(meta.flowStartMs) ? meta.flowStartMs : 0;
    for (const [position, step] of (flow.steps || []).entries()) {
      const exact = offsets[position];
      const estimated = !millis(exact) || exact < (steps.at(-1)?.start ?? 0);
      if (!estimated) start = exact;
      if (start >= length) break;
      steps.push({ start, failed: step.status === 'failed', label: `${position + 1}. ${step.name}`, attempt: 0, position, estimated });
      if (millis(step.durationMs)) start += step.durationMs;
    }
    let offset = steps.length;
    if (offset && offset === flow.steps.length && attempts[0]?.steps === offset) {
      retries: for (let attempt = 1; attempt < Math.min(4, attempts.length); attempt++) {
        const retry = attempts[attempt];
        if (!millis(retry?.steps) || !retry.steps || retry.steps > 10000) break;
        for (let position = 0; position < retry.steps; position++) {
          const exact = offsets[offset++];
          if (!millis(exact) || exact < steps.at(-1).start || exact >= length) break retries;
          const name = flow.steps[position]?.name;
          steps.push({ start: exact, attempt, position, estimated: false,
            failed: position === retry.steps - 1 && retry.outcome === 'product',
            label: name ? `${position + 1}. ${name}` : `Step ${position + 1}` });
        }
      }
    }
    const gaps = [];
    let next = 0;
    let previous = 0;
    for (const chunk of chunks) {
      if (!millis(chunk.startMs) || chunk.startMs < previous) continue;
      if (chunk.seq > next) {
        const estimate = (chunk.startMs - previous) / (chunk.seq - next + 1);
        gaps.push({ start: next ? previous + estimate : 0, end: Math.min(chunk.startMs, length) });
      }
      next = chunk.seq + 1;
      previous = chunk.startMs;
    }
    if (index.gaps.at(-1) >= next) gaps.push({ start: previous, end: length });
    return { steps, gaps: gaps.filter(gap => gap.end > gap.start) };
  }

  function gestures(meta) {
    if (!Array.isArray(meta.gestures)) return [];
    return meta.gestures.filter(mark => millis(mark?.startMs) && millis(mark.durationMs)
      && Array.isArray(mark.paths) && mark.paths.length >= 1 && mark.paths.length <= 2
      && mark.paths.every(path => Array.isArray(path) && path.length === 4 && path.every(coordinate)));
  }

  function draw(overlay, marks, time) {
    const circles = [];
    for (const mark of marks) {
      const elapsed = time - mark.startMs;
      if (elapsed < 0 || elapsed > Math.max(400, mark.durationMs)) continue;
      const progress = Math.min(1, elapsed / Math.max(1, mark.durationMs));
      for (const [left, top, right, bottom] of mark.paths) {
        circles.push(svg('circle', { cx: `${(left + (right - left) * progress) * 100}%`,
          cy: `${(top + (bottom - top) * progress) * 100}%`, r: '3.2%' }));
      }
    }
    overlay.replaceChildren(...circles);
  }

  function controls(video, overlay, flow, index, length, signal, dialog, target, shortcuts) {
    const { steps, gaps } = timeline(flow, index, length);
    const marks = gestures(index.meta);
    const panel = element('div', 'movie-controls');
    const markers = element('div', 'movie-markers');
    const scrub = element('input');
    scrub.type = 'range';
    scrub.min = '0';
    scrub.max = String(length);
    scrub.value = '0';
    scrub.setAttribute('aria-label', 'Video position');
    const notice = element('p', 'detail');
    notice.setAttribute('role', 'status');
    let chosen = -1;
    function seek(time, selected = -1) {
      chosen = selected;
      notice.textContent = '';
      video.currentTime = time / 1000;
      update();
    }
    const jump = element('select');
    jump.setAttribute('aria-label', 'Jump to step');
    jump.append(element('option', '', 'Start of video'));
    const marker = (label, kind, start, time, selected = -1) => {
      const point = button('', true, () => seek(time, selected));
      point.className = `movie-marker ${kind}`;
      point.title = label;
      point.setAttribute('aria-label', label);
      point.tabIndex = -1;
      point.style.left = `${100 * start / length}%`;
      markers.append(point);
      return point;
    };
    for (const gap of gaps) {
      const bar = marker(`Missing footage near ${clock(gap.start)} · Skip ahead`, 'gap', gap.start, gap.end);
      bar.style.width = `${100 * (gap.end - gap.start) / length}%`;
    }
    for (const [position, step] of steps.entries()) {
      const attempt = flow.attempts?.length ? `Attempt ${step.attempt + 1} · ` : '';
      const label = `${step.estimated ? '≈' : ''}${clock(step.start)} · ${attempt}${step.label}${step.failed ? ' (failed)' : ''}`;
      marker(label, step.failed ? 'failed' : 'step', step.start, step.start, position);
      jump.append(element('option', '', label));
    }
    const go = position => seek(steps[position]?.start ?? 0, position);
    jump.onchange = () => go(jump.selectedIndex - 1);
    scrub.oninput = () => {
      const time = Number(scrub.value);
      const radius = Math.min(300, length * 0.012);
      const closest = steps.reduce((best, step) => Math.abs(time - step.start) < Math.abs(time - best) ? step.start : best, Infinity);
      seek(time > 0 && time < length && Math.abs(time - closest) < radius ? closest : time);
    };
    const row = element('div', 'movie-row');
    const toggle = button('Play', true, () => video.paused ? video.play().catch(() => {}) : video.pause());
    const time = element('span');
    const speed = element('select');
    speed.setAttribute('aria-label', 'Playback speed');
    for (const rate of [0.5, 1, 1.5, 2, 3, 4]) {
      const option = element('option', '', `${rate}×`);
      option.value = String(rate);
      speed.append(option);
    }
    speed.value = '1';
    speed.onchange = () => { video.playbackRate = Number(speed.value); };
    row.append(toggle, time, speed);
    panel.append(markers, scrub, row);
    const previous = button('Previous', true, () => go(jump.selectedIndex - 2));
    const next = button('Next', true, () => go(jump.selectedIndex));
    previous.setAttribute('aria-label', 'Previous step');
    next.setAttribute('aria-label', 'Next step');
    if (steps.length) {
      const navigation = element('div', 'movie-steps');
      navigation.append(previous, jump, next);
      panel.append(navigation);
      if (shortcuts) {
        previous.setAttribute('aria-keyshortcuts', 'k');
        next.setAttribute('aria-keyshortcuts', 'j');
        previous.title = 'Previous step (K)';
        next.title = 'Next step (J)';
        dialog.addEventListener('keydown', event => {
          if (event.defaultPrevented || event.repeat || event.isComposing || event.metaKey || event.ctrlKey ||
              event.altKey || event.shiftKey || event.target.closest('select, input, textarea, [contenteditable]')) return;
          const control = event.key === 'j' ? next : event.key === 'k' ? previous : null;
          if (!control) return;
          event.preventDefault();
          control.click();
        }, { signal });
      }
    }
    panel.append(notice);
    let frame;
    function update() {
      const current = video.currentTime * 1000;
      time.textContent = `${clock(current)} / ${clock(length)}`;
      scrub.value = String(Math.round(current));
      scrub.setAttribute('aria-valuetext', time.textContent);
      if (chosen >= 0 && Math.abs(steps[chosen].start - current) > 0.5) chosen = -1;
      jump.selectedIndex = (chosen >= 0 ? chosen : steps.findLastIndex(step => step.start <= Math.round(current))) + 1;
      if ((jump.selectedIndex <= 1 && document.activeElement === previous) ||
          (jump.selectedIndex >= steps.length && document.activeElement === next)) toggle.focus({ preventScroll: true });
      previous.disabled = jump.selectedIndex <= 1;
      next.disabled = jump.selectedIndex >= steps.length;
      toggle.textContent = video.paused ? 'Play' : 'Pause';
      if (!video.paused && notice.textContent) notice.textContent = '';
      draw(overlay, marks, current);
    }
    function tick() {
      cancelAnimationFrame(frame);
      update();
      if (!video.paused && marks.length) frame = requestAnimationFrame(tick);
    }
    for (const event of ['play', 'pause', 'seeked', 'timeupdate']) video.addEventListener(event, tick, { signal });
    signal.addEventListener('abort', () => cancelAnimationFrame(frame));
    if (target) {
      const position = steps.findIndex(step => step.position === target.step && step.attempt === target.attempt);
      if (position < 0) notice.textContent = 'No video marker for this step. Showing the start of the recording.';
      else {
        const step = steps[position];
        if (gaps.some(gap => gap.start <= step.start && step.start < gap.end)) {
          notice.textContent = 'Footage is missing at this step. Showing the start of the recording.';
        } else go(position);
      }
    }
    update();
    return panel;
  }

  // The last clip played stays in this page's memory, never on disk, so that moving between a flow's
  // steps does not download it again. It plays only after the hub describes it the same way again.
  let kept = null;
  const forget = () => { kept = null; };

  async function download(path, bytes, signal) {
    async function read(address) {
      const response = await fetch(address, { cache: 'no-store', redirect: 'error', mode: 'same-origin', signal });
      if (!response.ok) forget();
      if (response.status === 401 && !signal.aborted) await signedOut(response);
      if (!response.ok) throw new Error('Unavailable video');
      return response;
    }
    if (kept?.path !== path) forget();
    const index = await (await read(`${path}/index`)).json();
    if (index.evicted || !index.ended || index.bytes !== bytes || index.meta?.formatVersion !== 1
        || !Array.isArray(index.chunks) || !Array.isArray(index.gaps)) throw new Error('Invalid video index');
    const described = JSON.stringify(index);
    if (kept?.index === described) return { index, clip: kept.clip };
    forget();
    const response = await read(path);
    if (Number(response.headers.get('content-length')) !== bytes) throw new Error('Invalid video length');
    const file = await response.blob();
    if (file.size !== bytes) throw new Error('Incomplete video');
    const header = new Uint8Array(await file.slice(0, 8).arrayBuffer());
    if (header.length < 8) throw new Error('Missing video header');
    const bytesView = new DataView(header.buffer);
    const mime = bytesView.getUint32(0) === 0x1a45dfa3 ? 'video/webm'
      : String.fromCharCode(...header.slice(4)) === 'ftyp' ? 'video/mp4' : null;
    if (!mime) throw new Error('Unknown container');
    const clip = file.slice(0, bytes, mime);
    if (!signal.aborted) kept = { path, index: described, clip };
    return { index, clip };
  }

  function open(dialog, path, flow, note, closed, target, shortcuts) {
    const controller = new AbortController();
    const { signal } = controller;
    const header = element('div', 'toolbar');
    const name = flow.suiteRecording === true ? 'Test suite' : flow.name;
    const title = element('h2', '', name);
    title.id = 'movie-title';
    header.append(title, button('Close', true, close));
    const message = element('p', 'detail', 'Loading video…');
    message.setAttribute('role', 'status');
    const video = element('video');
    video.muted = true;
    video.playsInline = true;
    video.setAttribute('aria-label', `${name} recording`);
    const frame = element('div', 'movie-frame');
    const overlay = svg('svg', { 'aria-hidden': true });
    frame.append(video, overlay);
    let url;
    function close() {
      if (signal.aborted) return;
      controller.abort();
      video.pause();
      video.removeAttribute('src');
      video.load();
      if (url) URL.revokeObjectURL(url);
      dialog.close();
      dialog.replaceChildren();
      closed();
    }
    function failed() {
      if (signal.aborted) return;
      forget();
      message.textContent = 'This video is missing, incomplete or not supported by this browser.';
      dialog.replaceChildren(header, message);
    }
    dialog.replaceChildren(header, message);
    dialog.addEventListener('close', () => { if (!dialog.open) close(); }, { signal });
    window.addEventListener('pagehide', close, { signal });
    // Outlasts the player: a page the browser keeps for Back must not keep a recording.
    window.addEventListener('pagehide', forget);
    dialog.showModal();
    download(path, flow.video.bytes, signal).then(({ index, clip }) => {
      if (signal.aborted) return;
      video.addEventListener('error', failed, { signal });
      video.addEventListener('loadedmetadata', () => {
        const length = Number.isFinite(video.duration) ? Math.round(video.duration * 1000) : index.meta.durationMs;
        if (!millis(length) || !length) return failed();
        message.textContent = [note, index.gaps.length && 'Some footage is missing.'].filter(Boolean).join(' ');
        dialog.append(frame, controls(video, overlay, flow, index, length, signal, dialog, target, shortcuts));
        if (!target) video.play().catch(() => {});
      }, { once: true, signal });
      url = URL.createObjectURL(clip);
      video.src = url;
    }).catch(failed);
    return close;
  }

  return { open, forget, timeline, gestures };
})();
