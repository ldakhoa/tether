import { memo } from 'react';
import { Turtle } from 'lucide-react';
import {
  formatBytes, formatDurationMs, rowStatus, statusTone, timeLabel, typeLabel,
  type NetworkEntry, type StatusTone,
} from '../lib/network.ts';

export const TONE_CLASSES: Record<StatusTone, string> = {
  success: 'text-success',
  redirect: 'text-secondary',
  warning: 'text-warning',
  error: 'text-error',
  pending: 'text-tertiary',
  tunnel: 'text-secondary',
};

export const RequestRow = memo(function RequestRow({ entry, onOpen, statusLabel }: {
  entry: NetworkEntry;
  statusLabel?: string;
  onOpen: (id: number) => void;
}) {
  const tunnel = entry.kind === 'tunnel';
  // The host gives way first when the column is narrow; type, size and duration stay whole.
  const facts = [
    typeLabel(entry.mediaType),
    entry.responseBodySize > 0 ? formatBytes(entry.responseBodySize) : '',
    entry.durationMs !== null ? formatDurationMs(entry.durationMs) : '',
  ].filter(Boolean).join(' · ');
  return (
    <li>
      <button
        type="button"
        data-request-id={entry.id}
        className="flex w-full flex-col gap-0.5 px-2 py-1.5 rounded-[7px] border-0 bg-transparent text-left hover:bg-hover active:bg-pressed focus-visible:bg-selection transition-colors"
        title={entry.url}
        onClick={() => onOpen(entry.id)}
      >
        <span className="flex w-full items-baseline gap-1.5 min-w-0">
          <span className="flex-none font-mono text-[10px] font-semibold text-secondary">{tunnel ? 'TLS' : entry.method}</span>
          <span className="flex-1 min-w-0 truncate font-mono text-[11px] text-primary">{tunnel ? entry.host : entry.path || '/'}</span>
          <span className={`flex-none text-[11px] font-medium tabular-nums ${TONE_CLASSES[statusTone(entry)]}`}>{statusLabel ?? rowStatus(entry)}</span>
        </span>
        <span className="flex w-full items-center gap-1.5 min-w-0 text-[10.5px] text-secondary">
          {entry.conditions && (
            <Turtle className="w-3 h-3 flex-none text-warning" strokeWidth={1.9} aria-label={`Slowed by ${entry.conditions}`} />
          )}
          <span className="flex flex-1 min-w-0">
            <span className="min-w-0 truncate">{tunnel ? 'Encrypted, not read' : entry.host}</span>
            {!tunnel && facts && <span className="flex-none whitespace-pre">{` · ${facts}`}</span>}
          </span>
          <span className="flex-none tabular-nums text-tertiary">{timeLabel(entry.startedAt)}</span>
        </span>
      </button>
    </li>
  );
});

export function Timing({ entry }: { entry: NetworkEntry }) {
  const total = entry.durationMs;
  const waiting = entry.timeToResponseMs;
  if (total === null || total <= 0 || waiting === null) return null;
  const waitShare = Math.min(100, Math.max(2, (waiting / total) * 100));
  return (
    <div className="flex flex-col gap-1 px-0.5" aria-label="Timing">
      <h4 className="text-[11px] font-semibold text-secondary">Timing</h4>
      <div className="flex h-1.5 w-full overflow-hidden rounded-full bg-control" aria-hidden>
        <span className="h-full bg-accent/50" style={{ width: `${waitShare}%` }} />
        <span className="h-full bg-accent" style={{ width: `${100 - waitShare}%` }} />
      </div>
      <p className="flex justify-between gap-2 text-[10.5px] text-secondary tabular-nums">
        <span>{`Waiting ${formatDurationMs(waiting)}`}</span>
        <span>{`Receiving ${formatDurationMs(Math.max(0, total - waiting))}`}</span>
      </p>
    </div>
  );
}
