import { useEffect, useMemo, useRef, useState } from 'react';
import { Icon } from '../components/Icon.tsx';
import { InfoRow } from '../components/InspectorRows.tsx';
import { LogFilters, LogList } from '../components/LogList.tsx';
import { RequestRow, Timing } from '../components/NetworkRows.tsx';
import { filterRequests, formatBytes, formatDurationMs, type NetworkEntry } from '../lib/network.ts';
import { copyText } from '../lib/saving.ts';
import { filterLogs, LOG_SECONDS, type LogEntry } from '../lib/tools.ts';
import { MacFilterField, MacSection } from '../ui/MacControls.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { previewRequest, recentEvents } from './diagnostics.ts';

export function PreviewLogs({ logs, active }: { logs: LogEntry[]; active: boolean }) {
  const [query, setQuery] = useState('');
  const [level, setLevel] = useState('info');
  const [seconds, setSeconds] = useState(String(LOG_SECONDS));
  const [follow, setFollow] = useState(true);
  const [copy, setCopy] = useState<'copied' | 'failed' | null>(null);
  const [now, setNow] = useState(Date.now);
  const list = useRef<HTMLOListElement>(null);

  useEffect(() => {
    if (!active) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 3000);
    return () => clearInterval(timer);
  }, [active]);

  useEffect(() => {
    if (!copy) return;
    const timer = setTimeout(() => setCopy(null), copy === 'copied' ? 1600 : 4000);
    return () => clearTimeout(timer);
  }, [copy]);

  const lines = useMemo(() => filterLogs(recentEvents(logs, level, Number(seconds), now), query),
    [logs, query, seconds, level, now]);

  useEffect(() => {
    if (active && follow && list.current) list.current.scrollTop = list.current.scrollHeight;
  }, [active, follow, lines]);

  async function copyLogs(text: string) {
    setCopy(await copyText(text) ? 'copied' : 'failed');
  }

  return (
    <>
      <LogFilters filteredLogs={lines} copyLogs={copyLogs} logCopy={copy}
        logsFilter={query} setLogsFilter={setQuery} logsLevel={level} setLogsLevel={setLevel}
        logsWindow={seconds} setLogsWindow={setSeconds} logsFollow={follow} setLogsFollow={setFollow} />
      <LogList filteredLogs={lines} copyLogs={copyLogs} logsListRef={list} logsActive={active}
        handleLogsScroll={() => {
          const node = list.current;
          if (node && node.scrollHeight - node.clientHeight - node.scrollTop > 8) setFollow(false);
        }}
        empty={query ? 'No matching log lines.' : 'No recent log lines.'} />
      <footer className="inspector-footer text-secondary text-[11px] py-2" role="status">
        {copy === 'failed' ? 'Couldn’t copy logs to the clipboard.' : lines.length + ' of ' + logs.length + ' Tether preview events'}
      </footer>
    </>
  );
}

function requests() {
  const rows: NetworkEntry[] = [];
  for (const timing of performance.getEntriesByType('resource') as PerformanceResourceTiming[]) {
    const row = previewRequest(timing, rows.length + 1, location.origin, performance.timeOrigin);
    if (row) rows.push(row);
  }
  return rows;
}

export function PreviewNetwork({ active }: { active: boolean }) {
  const [entries, setEntries] = useState<NetworkEntry[]>([]);
  const [query, setQuery] = useState('');
  const [errors, setErrors] = useState(false);
  const [detail, setDetail] = useState<NetworkEntry | null>(null);

  useEffect(() => {
    if (!active) return;
    setEntries(requests());
    if (typeof PerformanceObserver === 'undefined' || !PerformanceObserver.supportedEntryTypes.includes('resource')) return;
    const observer = new PerformanceObserver(() => setEntries(requests()));
    observer.observe({ entryTypes: ['resource'] });
    return () => observer.disconnect();
  }, [active]);

  const filtered = filterRequests(entries, query, errors);
  if (detail) return (
    <div className="flex flex-col gap-3 min-h-0 overflow-y-auto pb-3 thin-scroll">
      <button type="button" className="push-button small self-start" onClick={() => setDetail(null)}>
        <Icon name="back" className="size-3" /> Requests
      </button>
      <MacSection title={detail.method + ' ' + detail.path}>
        <div className="divide-y divide-separator">
          <InfoRow label="Status" value={detail.status ? String(detail.status) : 'Unavailable'} />
          {detail.httpVersion && <InfoRow label="Protocol" value={detail.httpVersion} />}
          <InfoRow label="Started" value={new Date(detail.startedAt).toLocaleTimeString()} />
          {detail.durationMs !== null && <InfoRow label="Duration" value={formatDurationMs(detail.durationMs)} />}
          {detail.responseBodySize > 0 && <InfoRow label="Encoded body" value={formatBytes(detail.responseBodySize)} />}
        </div>
      </MacSection>
      <Timing entry={detail} />
    </div>
  );

  return (
    <>
      <MacFilterField value={query} onChange={setQuery} placeholder="Filter requests" ariaLabel="Filter requests" />
      <div className="flex items-center justify-between px-1 text-[11px] text-secondary">
        Errors Only <MacSwitch ariaLabel="Errors Only" checked={errors} onCheckedChange={setErrors} />
      </div>
      <ol aria-label="Tether requests" className="mac-card inspector-list flex-1 min-h-0 overflow-auto thin-scroll p-1.5 divide-y divide-separator">
        {filtered.map(entry => <RequestRow key={entry.id} entry={entry}
          statusLabel={entry.status === null ? '—' : undefined} onOpen={() => setDetail(entry)} />)}
        {!filtered.length && <li className="px-2.5 py-6 text-center text-[11.5px] text-secondary">No matching requests.</li>}
      </ol>
      <footer className="inspector-footer text-secondary text-[11px] py-2">
        {filtered.length} Tether page requests · Browser timings only
      </footer>
    </>
  );
}
