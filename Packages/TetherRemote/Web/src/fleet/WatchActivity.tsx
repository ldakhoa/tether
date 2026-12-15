import { Button } from './components/ui/button.tsx';
import { Activity, ArrowDownToLine, CircleCheck, CircleDashed, CircleHelp, CircleX, Copy, Download } from 'lucide-react';
import { useLayoutEffect, useState, useSyncExternalStore } from 'react';
import { createRoot } from 'react-dom/client';
import { LiveStore } from '../lib/liveStore.ts';

interface Timeline {
  note: string;
  received: number;
  failure?: { id: string; step?: number };
  groups: Array<{
    id: string;
    title: string;
    collapsed?: boolean;
    result?: { status: 'running' | 'passed' | 'failed' | 'unknown'; label: string };
    file?: { copy: () => Promise<void>; download: () => void };
    notice?: string;
    rows: Array<{ step: number; label: string; status: 'running' | 'passed' | 'failed' | 'unknown'; outcome: string }>;
  }>;
}

declare function connectWatchDashboard(draw: (timeline: Timeline) => void): void;

function WatchActivity({ store, container }: { store: LiveStore<Timeline>; container: HTMLElement }) {
  const { groups, note, received, failure } = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const [pausedAt, setPausedAt] = useState<number | null>(null);
  useLayoutEffect(() => {
    const track = () => {
      const following = container.scrollHeight - container.clientHeight - container.scrollTop < 8;
      setPausedAt(previous => following ? null : previous ?? store.getSnapshot().received);
    };
    container.addEventListener('scroll', track);
    const resize = new ResizeObserver(track);
    resize.observe(container);
    return () => {
      container.removeEventListener('scroll', track);
      resize.disconnect();
    };
  }, [container, store]);
  useLayoutEffect(() => {
    if (pausedAt === null) container.scrollTop = container.scrollHeight;
    else if (container.scrollHeight <= container.clientHeight) setPausedAt(null);
  }, [container, groups, pausedAt]);
  const jumpToFailure = () => {
    if (!failure) return;
    const group = container.querySelector<HTMLDetailsElement>(`details[data-flow="${failure.id}"]`);
    if (!group) return;
    group.open = true;
    const target = group.querySelector<HTMLElement>(`[data-step="${failure.step}"]`) ?? group.querySelector('summary')!;
    target.focus({ preventScroll: true });
    const heading = container.querySelector('.watch-heading')!.getBoundingClientRect();
    container.scrollTop += target.getBoundingClientRect().top - heading.bottom - 8;
    if (container.scrollHeight - container.clientHeight - container.scrollTop >= 8) setPausedAt(previous => previous ?? received);
  };
  const unseen = received - (pausedAt ?? received);
  return <>
    <div className="watch-heading">
      <div className="flex h-7 items-center gap-1">
        <h2 className="mr-auto flex items-center gap-2"><Activity size={15} className="text-accent-text" aria-hidden />Agent Activity</h2>
        {failure && <Button variant="ghost" size="icon-sm" aria-label="Jump to last failure" title="Jump to last failure" onClick={jumpToFailure}>
          <CircleX size={15} aria-hidden className="watch-failure" />
        </Button>}
        {pausedAt !== null && <Button variant="outline" size="sm" aria-label="Jump to latest step" title="Jump to latest step"
          onClick={() => {
            container.focus({ preventScroll: true });
            setPausedAt(null);
          }}>
          <ArrowDownToLine size={13} aria-hidden />{unseen ? `${unseen > 99 ? '99+' : unseen} new` : 'Latest'}
        </Button>}
      </div>
      <p>{note}</p>
    </div>
    {!groups.length && <p className="watch-empty">No steps received yet.</p>}
    {groups.map(({ id, title, rows, collapsed, result, file, notice }) => <details key={id} data-flow={id} open={!collapsed}>
      <summary>{title}{result && <span className="watch-result" data-status={result.status}>{result.label}</span>}</summary>
      {rows.map(row => {
        const Symbol = { failed: CircleX, passed: CircleCheck, unknown: CircleHelp, running: CircleDashed }[row.status];
        return <div key={row.step} className="watch-step" data-step={row.step} data-status={row.status} tabIndex={-1}>
          <span className="min-w-5 text-right text-xs text-secondary tabular-nums">{row.step}.</span>
          <span>{row.label}</span>
          <small className="flex items-center gap-1"><Symbol size={12} aria-hidden />{row.outcome}</small>
        </div>;
      })}
      {file && <div className="watch-export">
        <Button variant="outline" size="sm" onClick={file.copy}><Copy size={13} aria-hidden />Copy YAML</Button>
        <Button variant="outline" size="sm" onClick={file.download}><Download size={13} aria-hidden />Download</Button>
        <small role="status">{notice}</small>
      </div>}
    </details>)}
  </>;
}

export function mountActivity(container: HTMLElement) {
  container.tabIndex = 0;
  const store = new LiveStore<Timeline>({ groups: [], note: '', received: 0 });
  connectWatchDashboard(snapshot => store.set(snapshot));
  createRoot(container).render(<WatchActivity store={store} container={container} />);
}
