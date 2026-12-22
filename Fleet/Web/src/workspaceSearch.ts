import { filterSessions, outcomeLabel, runID, type FleetView } from './dashboard.ts';

export type Scope = 'All' | 'Devices' | 'Sessions' | 'Builds' | 'Runs';
export type Result = {
  key: string;
  type: 'Device' | 'Session' | 'App' | 'Build' | 'Run';
  name: string;
  detail: string;
  open: () => void;
};

export function scopes(accounts: boolean): Scope[] {
  return accounts ? ['All', 'Devices', 'Sessions', 'Builds', 'Runs'] : ['All', 'Devices', 'Sessions'];
}

export function liveResults(fleet: FleetView, query: string, scope: Scope): Result[] {
  if (!query.trim()) return [];
  const rows: Result[] = [];
  if (fleet.canOpen && (scope === 'All' || scope === 'Devices')) {
    for (const device of fleet.searchDevices?.(query) ?? []) {
      rows.push({ ...device, key: 'device:' + device.key, type: 'Device' });
    }
  }
  if (scope === 'All' || scope === 'Sessions') {
    for (const row of filterSessions(fleet.sessions.rows, { words: query, filter: '' })) {
      const href = row.href;
      if (!href?.startsWith('#sessions/') || (row.expires !== null && row.expires <= Date.now())) continue;
      rows.push({ key: row.key, type: 'Session', name: row.name,
        detail: [row.holder, row.detail, row.build?.label].filter(Boolean).join(' · '),
        open: () => { if (row.expires === null || row.expires > Date.now()) location.assign(href); } });
    }
  }
  return rows;
}

type Catalog = NonNullable<FleetView['searchCatalog']>;
type Source = 'apps' | 'builds' | 'runs';

function items(data: unknown): Record<string, unknown>[] {
  if (!Array.isArray(data)) throw new Error('Invalid search response');
  return data.filter(row => row && typeof row === 'object');
}

async function searchSource(api: Catalog, source: Source, words: string, signal: AbortSignal) {
  const params = new URLSearchParams({ [source === 'runs' ? 'context' : 'q']: words, limit: '25' });
  const data = await api(source === 'apps' ? source : source + '?' + params, 'GET', undefined, signal);
  const rows: Result[] = [];
  const terms = words.toLowerCase().split(/\s+/);
  for (const row of items(source === 'apps' ? data : (data as { items: unknown }).items)) {
    const id = row.id;
    if (source === 'runs') {
      if (typeof id !== 'string' || !runID.test(id) || typeof row.status !== 'string') continue;
      const run = row as { build?: { appName?: string }; ci?: { branch?: string } };
      const name = run.build?.appName;
      rows.push({ key: 'run:' + id, type: 'Run', name: typeof name === 'string' && name ? name : id,
        detail: [outcomeLabel({ status: row.status, failureKind: typeof row.failureKind === 'string' ? row.failureKind : null,
          flaky: row.flaky === true }), run.ci?.branch, row.createdBy, id.slice(0, 8)].filter(Boolean).join(' · '),
        open: () => location.assign('/?run=' + id + '#runs') });
    } else if (typeof id === 'number' && Number.isSafeInteger(id) && id > 0 && typeof row.name === 'string') {
      if (source === 'apps') {
        const ids = row.bundle_ids as { ios?: string; android?: string } | undefined;
        const text = [row.name, ids?.ios, ids?.android].join(' ').toLowerCase();
        if (terms.every(term => text.includes(term))) rows.push({ key: 'app:' + id, type: 'App', name: row.name,
          detail: Array.from(new Set([ids?.ios, ids?.android].filter(Boolean))).join(' · '), open: () => location.assign('/?app=' + id + '#builds') });
      } else {
        rows.push({ key: 'build:' + id, type: 'Build', name: row.name,
          detail: [row.platform === 'ios' ? 'iOS' : row.platform === 'android' ? 'Android' : '', row.version_name, row.build_number, row.version_label, row.status_label].filter(Boolean).join(' · '),
          open: () => location.assign('/?build=' + id + '#builds') });
      }
    }
  }
  return rows;
}

export async function catalogResults(api: Catalog, query: string, scope: Scope, signal: AbortSignal) {
  signal.throwIfAborted();
  query = query.trim();
  const sources: Source[] = [];
  if (query && (scope === 'All' || scope === 'Builds')) sources.push('apps', 'builds');
  if (query && (scope === 'All' || scope === 'Runs')) sources.push('runs');
  const replies = await Promise.allSettled(sources.map(source => searchSource(api, source, query, signal)));
  signal.throwIfAborted();
  return {
    rows: replies.flatMap(reply => reply.status === 'fulfilled' ? reply.value : []),
    failed: sources.filter((_, i) => replies[i].status === 'rejected'),
  };
}

export function orderResults(rows: Result[], query: string, namesOnly: boolean, alphabetical: boolean) {
  const lower = query.toLowerCase();
  const terms = lower.split(/\s+/);
  function rank(row: Result) {
    const name = row.name.toLowerCase();
    if (name === lower) return 0;
    if (name.startsWith(lower)) return 1;
    return terms.every(term => name.includes(term)) ? 2 : 3;
  }
  return rows.filter(row => !namesOnly || rank(row) < 3).sort((a, b) =>
    alphabetical ? a.name.localeCompare(b.name, undefined, { numeric: true }) : rank(a) - rank(b));
}
