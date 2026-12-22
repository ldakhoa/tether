// Browser bootstrap for the mounted review regression suite (`?case=all` or `?case=<name>`).

import {
  DEFAULT_CASE_TIMEOUT_MS,
  DEFAULT_READY_TIMEOUT_MS,
  RESULT_ELEMENT_ID,
  RESULT_MESSAGE_TYPE,
  SCENARIO_NAMES,
  SUITE_NAME,
  evaluateRunAllResults,
} from './manifest.mjs';
import { createMountedReviewHarness } from './scenarios.mjs';

function positiveInt(raw, fallback) {
  const value = Number(raw);
  return raw && Number.isFinite(value) && value > 0 ? Math.floor(value) : fallback;
}

function writeResult(payload, embedded = false) {
  const status = payload.ok === true ? 'pass' : payload.ok === false ? 'fail' : 'running';
  document.documentElement.dataset.reviewTestStatus = status;
  window.__reviewBrowserResults = payload;
  let el = document.getElementById(RESULT_ELEMENT_ID);
  if (!el) {
    el = document.createElement('pre');
    el.id = RESULT_ELEMENT_ID;
    if (!embedded && payload.mode === 'single') {
      Object.assign(el.style, {
        position: 'fixed', left: '12px', bottom: '12px', zIndex: '99999',
        maxWidth: '520px', maxHeight: '220px', overflow: 'auto', margin: '0',
        padding: '8px 10px', borderRadius: '8px', fontSize: '11px',
        background: 'rgba(18,20,26,0.94)', color: '#f4f6fa',
      });
    }
    document.body.appendChild(el);
  }
  el.dataset.mode = payload.mode;
  el.dataset.status = status;
  el.textContent = JSON.stringify(payload, null, 2);
}

function notifyParent(payload, runId) {
  if (!runId || !window.parent || window.parent === window) return;
  try {
    window.parent.postMessage(
      { type: RESULT_MESSAGE_TYPE, runId, result: payload },
      location.origin && location.origin !== 'null' ? location.origin : '*',
    );
  } catch { /* Parent falls back to polling same-origin #review-results. */ }
}

function withTimeout(promise, ms, label) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`Timed out after ${ms}ms (${label})`)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

function runIframeCase({ caseName, runId, timeoutMs, stage }) {
  const started = performance.now();
  return new Promise((resolve) => {
    const iframe = document.createElement('iframe');
    iframe.title = `Review case: ${caseName}`;
    iframe.dataset.case = caseName;
    Object.assign(iframe.style, {
      width: '1280px', height: '800px', display: 'block',
      border: '1px solid rgba(128,128,128,0.35)', borderRadius: '8px',
    });
    const url = new URL('./index.html', location.href);
    url.searchParams.set('case', caseName);
    url.searchParams.set('embed', '1');
    url.searchParams.set('runId', runId);
    url.searchParams.set('timeoutMs', String(timeoutMs));

    let done = false;
    let poll;
    let deadline;
    const finish = (result) => {
      if (done) return;
      done = true;
      window.removeEventListener('message', onMessage);
      clearInterval(poll);
      clearTimeout(deadline);
      iframe.remove();
      resolve(result);
    };
    const makeError = (error) => ({
      suite: SUITE_NAME, mode: 'single', case: caseName, ok: false, error,
      durationMs: Math.round(performance.now() - started), calls: [], uncaughtErrors: [],
    });
    const onMessage = (event) => {
      if (event.source !== iframe.contentWindow) return;
      if (location.origin !== 'null' && event.origin !== location.origin) return;
      const d = event.data;
      if (d?.type === RESULT_MESSAGE_TYPE && d.runId === runId && d.result?.case === caseName) finish(d.result);
    };

    iframe.addEventListener('error', () => finish(makeError(`Failed to load iframe for ${caseName}`)));
    window.addEventListener('message', onMessage);
    poll = setInterval(() => {
      try {
        const pre = iframe.contentDocument?.getElementById(RESULT_ELEMENT_ID);
        if (!pre || (pre.dataset.status !== 'pass' && pre.dataset.status !== 'fail')) return;
        const parsed = JSON.parse(pre.textContent || '{}');
        if (parsed.case === caseName) finish(parsed);
      } catch { /* Loading. */ }
    }, 50);
    deadline = setTimeout(() => finish(makeError(`Timed out after ${timeoutMs}ms waiting for ${caseName}`)), timeoutMs + 1_000);

    stage.replaceChildren(iframe);
    iframe.src = url.toString();
  });
}

async function runAllInPage({ subset, timeoutMs }) {
  const started = performance.now();
  const root = document.getElementById('root') || document.body;
  root.replaceChildren();

  const main = document.createElement('main');
  Object.assign(main.style, { padding: '16px', fontFamily: 'ui-sans-serif, system-ui, sans-serif' });
  const progress = document.createElement('p');
  progress.id = 'review-progress';
  const pre = document.createElement('pre');
  pre.id = RESULT_ELEMENT_ID;
  pre.dataset.mode = 'all';
  pre.dataset.status = 'running';
  Object.assign(pre.style, { maxHeight: '300px', overflow: 'auto', fontSize: '12px' });
  const stage = document.createElement('div');
  stage.id = 'review-stage';
  main.append(progress, pre, stage);
  root.append(main);

  const selected = subset ? subset.split(',').map((s) => s.trim()).filter(Boolean) : [...SCENARIO_NAMES];
  const runId = `run-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  const results = [];
  const suiteErrors = [];
  writeResult({ suite: SUITE_NAME, mode: 'all', ok: null, expectedCount: SCENARIO_NAMES.length, executedCount: 0 });

  try {
    if (!selected.length) suiteErrors.push('No scenarios selected.');
    for (let i = 0; i < selected.length; i += 1) {
      progress.textContent = `Running ${i + 1}/${selected.length}: ${selected[i]}`;
      results.push(await runIframeCase({ caseName: selected[i], runId, timeoutMs, stage }));
    }
  } catch (err) {
    suiteErrors.push(err instanceof Error ? err.message : String(err));
  } finally {
    stage.replaceChildren();
  }

  const summary = evaluateRunAllResults({
    expectedCases: SCENARIO_NAMES, results, suiteErrors, durationMs: performance.now() - started,
  });
  progress.textContent = summary.ok
    ? `PASS: ${summary.passedCount}/${summary.expectedCount} (${summary.durationMs}ms)`
    : `FAIL: ${summary.error}`;
  writeResult(summary);
}

export function bootstrapReviewBrowserTests() {
  const params = new URLSearchParams(location.search);
  const rawCase = params.get('case');
  const embedded = params.get('embed') === '1';
  const runId = params.get('runId') || '';
  const timeoutMs = positiveInt(params.get('timeoutMs'), DEFAULT_CASE_TIMEOUT_MS);
  const readyTimeoutMs = Math.min(timeoutMs, DEFAULT_READY_TIMEOUT_MS);

  if (!rawCase || rawCase === 'all') {
    void runAllInPage({ subset: params.get('subset'), timeoutMs });
    return true;
  }

  const started = performance.now();
  document.documentElement.dataset.reviewTestStatus = 'running';
  const emitSingle = (ok, error, snap = { calls: [], uncaughtErrors: [] }) => {
    const result = {
      suite: SUITE_NAME, mode: 'single', case: rawCase, ok, error,
      durationMs: Math.round(performance.now() - started),
      calls: snap.calls, uncaughtErrors: snap.uncaughtErrors,
    };
    writeResult(result, embedded);
    notifyParent(result, runId);
  };

  if (!SCENARIO_NAMES.includes(rawCase)) {
    emitSingle(false, `Unknown test case: ${rawCase}`);
    return true;
  }

  let harness;
  try {
    harness = createMountedReviewHarness({ readyTimeoutMs });
  } catch (err) {
    emitSingle(false, `Bootstrap failed: ${err instanceof Error ? err.message : String(err)}`);
    return true;
  }

  queueMicrotask(() => {
    void withTimeout(harness.runScenario(rawCase), timeoutMs, `case ${rawCase}`).then(
      () => { const snap = harness.snapshot(); harness.cleanup(); emitSingle(true, null, snap); },
      (err) => { const snap = harness.snapshot(); harness.cleanup(); emitSingle(false, err instanceof Error ? err.message : String(err), snap); },
    );
  });
  return false;
}
