// Scenario manifest and result validators for the opt-in mounted browser review suite.

export const SUITE_NAME = 'review-browser';
export const RESULT_ELEMENT_ID = 'review-results';
export const RESULT_MESSAGE_TYPE = 'tether-review-browser-result';
export const DEFAULT_CASE_TIMEOUT_MS = 15_000;
export const DEFAULT_READY_TIMEOUT_MS = 6_000;

export const SCENARIO_GROUPS = Object.freeze({
  core: Object.freeze([
    'visible', 'tabs', 'pending', 'cancelled', 'navigation', 'version',
    'lateEdit', 'copy', 'malformed', 'busy', 'ceilings', 'freeze',
  ]),
  extended: Object.freeze([
    'recovery', 'noChanges', 'refreshOnce', 'mirrorSave',
    'failedRefresh', 'tabExit', 'filter', 'replacedImage',
  ]),
  owner: Object.freeze([
    'ownerLost', 'ownerLate', 'ownerReturn', 'ownerRenew', 'ownerPending',
    'ownerDirectGuestChange', 'ownerDirectGuestPendingAndRecovery',
  ]),
  requests: Object.freeze([
    'requestStandalone',
    'requestSubmit',
    'requestApproveDecline',
    'requestEnded',
    'requestReplaced',
    'requestRefusedAndUnknown',
    'requestLateDisconnectAndHold',
    'requestEvictedAndGenuineEnd',
    'requestReversedPendingReads',
    'requestCancelledRefreshPending',
    'requestDelayedSaveOrderingAndBusy',
    'requestUnknownSaveInspectHistory',
  ]),
});

export const SCENARIO_NAMES = Object.freeze([
  ...SCENARIO_GROUPS.core,
  ...SCENARIO_GROUPS.extended,
  ...SCENARIO_GROUPS.owner,
  ...SCENARIO_GROUPS.requests,
]);

export function validateScenarioRegistry(registeredNames, expectedNames = SCENARIO_NAMES) {
  const expectedSet = new Set(expectedNames);
  const seen = new Set();
  const duplicate = [];
  const unexpected = [];
  for (const name of registeredNames) {
    if (seen.has(name)) duplicate.push(name);
    else seen.add(name);
    if (!expectedSet.has(name)) unexpected.push(name);
  }
  const missing = expectedNames.filter((name) => !seen.has(name));
  const ok = missing.length === 0 && unexpected.length === 0 && duplicate.length === 0;
  const error = ok ? null : [
    missing.length ? `missing scenarios: ${missing.join(', ')}` : null,
    unexpected.length ? `unexpected scenarios: ${unexpected.join(', ')}` : null,
    duplicate.length ? `duplicate scenarios: ${duplicate.join(', ')}` : null,
  ].filter(Boolean).join('; ');
  return { ok, missing, unexpected, duplicate, error };
}

function passed(item) {
  return item?.suite === SUITE_NAME && item.mode === 'single' && item.ok === true &&
    item.error === null && Number.isSafeInteger(item.durationMs) && item.durationMs >= 0 &&
    Array.isArray(item.uncaughtErrors) && item.uncaughtErrors.length === 0 &&
    Array.isArray(item.calls) && item.calls.some((call) => call?.[0] === 'list_reviews');
}

export function evaluateRunAllResults({
  expectedCases = SCENARIO_NAMES,
  results = [],
  suiteErrors = [],
  durationMs = 0,
}) {
  const expected = [...expectedCases];
  const expectedSet = new Set(expected);
  const seen = new Set();
  const duplicateCases = [];
  const unexpectedCases = [];
  const executedCases = [];
  const failedCases = [];

  for (const item of results) {
    const name = typeof item?.case === 'string' ? item.case : '';
    if (!name) {
      unexpectedCases.push('<unnamed>');
      continue;
    }
    if (seen.has(name)) duplicateCases.push(name);
    else {
      seen.add(name);
      executedCases.push(name);
    }
    if (!expectedSet.has(name)) unexpectedCases.push(name);
    if (!passed(item)) failedCases.push(name);
  }

  const missingCases = expected.filter((name) => !seen.has(name));
  const coverageComplete =
    expected.length > 0 &&
    missingCases.length === 0 &&
    unexpectedCases.length === 0 &&
    duplicateCases.length === 0 &&
    executedCases.length === expected.length;

  const normalizedErrors = suiteErrors.map(String);
  const ok = coverageComplete && failedCases.length === 0 && normalizedErrors.length === 0;
  const reasons = [];
  if (missingCases.length) reasons.push(`Incomplete coverage: missing ${missingCases.length} of ${expected.length} (${missingCases.join(', ')})`);
  if (unexpectedCases.length) reasons.push(`Unexpected scenarios: ${unexpectedCases.join(', ')}`);
  if (duplicateCases.length) reasons.push(`Duplicate scenarios: ${duplicateCases.join(', ')}`);
  if (failedCases.length) reasons.push(`Failed scenarios (${failedCases.length}): ${failedCases.join(', ')}`);
  if (normalizedErrors.length) reasons.push(`Suite errors: ${normalizedErrors.join('; ')}`);

  const passedCount = results.filter((item) => passed(item) && expectedSet.has(item.case)).length;

  return {
    suite: SUITE_NAME,
    mode: 'all',
    ok,
    error: reasons.length ? reasons.join(' | ') : null,
    coverageComplete,
    expectedCount: expected.length,
    executedCount: executedCases.length,
    passedCount,
    failedCount: failedCases.length,
    expectedCases: expected,
    executedCases,
    missingCases,
    unexpectedCases,
    duplicateCases,
    failedCases,
    suiteErrors: normalizedErrors,
    durationMs: Math.round(durationMs),
    results,
  };
}

export function assertValidResultsEvidence(payload, expectedCases = SCENARIO_NAMES) {
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
    throw new Error('Results evidence must be a JSON object.');
  }
  if (payload.suite !== SUITE_NAME) {
    throw new Error(`Unexpected suite identifier: ${String(payload.suite)}`);
  }
  if (payload.mode === 'all') {
    if (!Array.isArray(payload.results) || !Array.isArray(payload.suiteErrors) ||
        !Number.isSafeInteger(payload.durationMs) || payload.durationMs < 0) {
      throw new Error('Invalid run-all results, errors or duration.');
    }
    const recomputed = evaluateRunAllResults({
      expectedCases,
      results: payload.results,
      suiteErrors: payload.suiteErrors,
      durationMs: payload.durationMs,
    });
    // Compare every summary field, including the names of the executed cases.
    const matches = Object.entries(recomputed).every(([key, value]) =>
      key === 'results' || JSON.stringify(value) === JSON.stringify(payload[key]));
    if (!recomputed.ok || !matches) {
      throw new Error(recomputed.error || payload.error || 'Run-all evidence has invalid coverage or counts.');
    }
    return recomputed;
  }
  if (payload.mode === 'single') {
    if (typeof payload.case !== 'string' || !expectedCases.includes(payload.case)) {
      throw new Error(`Unknown scenario in single-case evidence: ${String(payload.case)}`);
    }
    if (!passed(payload)) throw new Error(payload.error || `Invalid result for ${payload.case}.`);
    return payload;
  }
  throw new Error(`Unsupported results mode: ${String(payload.mode)}`);
}
