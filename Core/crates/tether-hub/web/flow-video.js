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
    let start = millis(meta.flowStartMs) ? meta.flowStartMs : 0;
    for (const [position, step] of (flow.steps || []).entries()) {
      const exact = Array.isArray(meta.stepStartsMs) ? meta.stepStartsMs[position] : null;
      if (millis(exact) && exact >= (steps.at(-1)?.start ?? 0)) start = exact;
      if (start < length) steps.push({ start, failed: step.status === 'failed', label: `${position + 1}. ${step.name}` });
      if (millis(step.durationMs)) start += step.durationMs;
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

  function controls(video, overlay, flow, index, length, signal) {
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
    const seek = time => { video.currentTime = time / 1000; };
    const jump = element('select');
    jump.setAttribute('aria-label', 'Jump to step');
    jump.append(element('option', '', 'Start of video'));
    const marker = (label, kind, start, target) => {
      const point = button('', true, () => seek(target));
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
    for (const step of steps) {
      const label = `${clock(step.start)} · ${step.label}${step.failed ? ' (failed)' : ''}`;
      marker(label, step.failed ? 'failed' : 'step', step.start, step.start);
      jump.append(element('option', '', label));
    }
    jump.onchange = () => seek(steps[jump.selectedIndex - 1]?.start ?? 0);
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
    if (steps.length) panel.append(jump);
    let frame;
    function update() {
      const current = video.currentTime * 1000;
      time.textContent = `${clock(current)} / ${clock(length)}`;
      scrub.value = String(Math.round(current));
      scrub.setAttribute('aria-valuetext', time.textContent);
      jump.selectedIndex = steps.findLastIndex(step => step.start <= current) + 1;
      toggle.textContent = video.paused ? 'Play' : 'Pause';
      draw(overlay, marks, current);
    }
    function tick() {
      cancelAnimationFrame(frame);
      update();
      if (!video.paused && marks.length) frame = requestAnimationFrame(tick);
    }
    for (const event of ['play', 'pause', 'seeked', 'timeupdate']) video.addEventListener(event, tick, { signal });
    signal.addEventListener('abort', () => cancelAnimationFrame(frame));
    update();
    return panel;
  }

  async function download(path, bytes, signal) {
    async function read(address) {
      const response = await fetch(address, { cache: 'no-store', redirect: 'error', mode: 'same-origin', signal });
      if (response.status === 401 && !signal.aborted) await signedOut(response);
      if (!response.ok) throw new Error('Unavailable video');
      return response;
    }
    const index = await (await read(`${path}/index`)).json();
    if (index.evicted || !index.ended || index.bytes !== bytes || index.meta?.formatVersion !== 1
        || !Array.isArray(index.chunks) || !Array.isArray(index.gaps)) throw new Error('Invalid video index');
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
    return { index, clip: file.slice(0, bytes, mime) };
  }

  function open(dialog, path, flow, note, closed) {
    const controller = new AbortController();
    const { signal } = controller;
    const header = element('div', 'toolbar');
    const title = element('h2', '', flow.name);
    title.id = 'movie-title';
    header.append(title, button('Close', true, close));
    const message = element('p', 'detail', 'Loading video…');
    message.setAttribute('role', 'status');
    const video = element('video');
    video.muted = true;
    video.playsInline = true;
    video.setAttribute('aria-label', `${flow.name} recording`);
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
      message.textContent = 'This video is missing, incomplete or not supported by this browser.';
      dialog.replaceChildren(header, message);
    }
    dialog.replaceChildren(header, message);
    dialog.addEventListener('close', () => { if (!dialog.open) close(); }, { signal });
    window.addEventListener('pagehide', close, { signal });
    dialog.showModal();
    download(path, flow.video.bytes, signal).then(({ index, clip }) => {
      if (signal.aborted) return;
      video.addEventListener('error', failed, { signal });
      video.addEventListener('loadedmetadata', () => {
        const length = Number.isFinite(video.duration) ? Math.round(video.duration * 1000) : index.meta.durationMs;
        if (!millis(length) || !length) return failed();
        message.textContent = [note, index.gaps.length && 'Some footage is missing.'].filter(Boolean).join(' ');
        dialog.append(frame, controls(video, overlay, flow, index, length, signal));
        video.play().catch(() => {});
      }, { once: true, signal });
      url = URL.createObjectURL(clip);
      video.src = url;
    }).catch(failed);
    return close;
  }

  return { open, timeline, gestures };
})();
