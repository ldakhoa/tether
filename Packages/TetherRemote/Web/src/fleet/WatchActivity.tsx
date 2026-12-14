import { Button } from './components/ui/button.tsx';
import { Activity, CircleCheck, CircleDashed, CircleX, Copy, Download } from 'lucide-react';
import { useLayoutEffect, useRef, useSyncExternalStore } from 'react';
import { createRoot } from 'react-dom/client';
import { LiveStore } from '../lib/liveStore.ts';

interface Timeline {
  note: string;
  groups: Array<{
    id: string;
    title: string;
    collapsed?: boolean;
    result?: { status: 'running' | 'passed' | 'failed' | 'unknown'; label: string };
    file?: { copy: () => Promise<void>; download: () => void };
    notice?: string;
    rows: Array<{ step: number; label: string; status: 'running' | 'passed' | 'failed'; outcome: string }>;
  }>;
}

declare function connectWatchDashboard(draw: (timeline: Timeline) => void): void;

function WatchActivity({ store, container }: { store: LiveStore<Timeline>; container: HTMLElement }) {
  const { groups, note } = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const following = useRef(true);
  useLayoutEffect(() => {
    const track = () => {
      following.current = container.scrollHeight - container.clientHeight - container.scrollTop < 32;
    };
    container.addEventListener('scroll', track);
    return () => container.removeEventListener('scroll', track);
  }, [container]);
  useLayoutEffect(() => {
    if (following.current) container.scrollTop = container.scrollHeight;
  }, [container, groups]);
  return <>
    <div className="watch-heading">
      <h2 className="flex items-center gap-2"><Activity size={15} className="text-accent-text" aria-hidden />Agent Activity</h2>
      <p>{note}</p>
    </div>
    {!groups.length && <p className="watch-empty">No steps received yet.</p>}
    {groups.map(({ id, title, rows, collapsed, result, file, notice }) => <details key={id} open={!collapsed}>
      <summary>{title}{result && <span className="watch-result" data-status={result.status}>{result.label}</span>}</summary>
      {rows.map(row => {
        const Symbol = row.status === 'failed' ? CircleX : row.status === 'passed' ? CircleCheck : CircleDashed;
        return <div key={row.step} className="watch-step" data-status={row.status}>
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
  const store = new LiveStore<Timeline>({ groups: [], note: '' });
  connectWatchDashboard(snapshot => store.set(snapshot));
  createRoot(container).render(<WatchActivity store={store} container={container} />);
}
