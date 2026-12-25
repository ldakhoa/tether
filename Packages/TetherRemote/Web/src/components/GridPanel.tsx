import { ChevronLeft, ChevronRight, LayoutGrid, Play, Power } from 'lucide-react';
import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { Connection } from '../lib/connection.ts';
import { describeSystem, inDisplayOrder } from '../lib/devices.ts';
import { GRID_PREVIEW, gridPage } from '../lib/grid.ts';
import { watchInView } from '../lib/inView.ts';
import { Mirror } from '../lib/mirror.ts';
import { mayPreview, sessionAccess, sessionLabel } from '../lib/sessions.ts';
import type { StreamCodecPreference } from '../lib/streamCodec.ts';
import type { Device, MirrorStatus, Protocol } from '../types.ts';
import { RequestMark } from './RequestCard.tsx';
import { DeviceGlyph } from './DeviceGlyph.tsx';
import { pageSessions, useEndedStreams, useSessionClock, useSessions, useTakingOver } from './Sessions.tsx';

interface GridPanelProps {
  devices: Device[];
  connection: Connection | null;
  protocol: Protocol | null;
  codecPreference: StreamCodecPreference;
  waiting: boolean;
  waitingMessage: string;
  bootingIds: ReadonlySet<string>;
  shuttingDownIds: ReadonlySet<string>;
  stoppedMirrorId?: string | null;
  onFocus: (deviceId: string) => void;
  onBoot: (device: Device) => void;
  onShutdown: (device: Device) => void;
}

interface GridTileProps {
  device: Device;
  connection: Connection;
  protocol: Protocol;
  codecPreference: StreamCodecPreference;
  shuttingDown: boolean;
  mirrorStopped: boolean;
  onFocus: GridPanelProps['onFocus'];
  onShutdown: GridPanelProps['onShutdown'];
}

function GridTile({
  device, connection, protocol, codecPreference, shuttingDown, mirrorStopped, onFocus, onShutdown,
}: GridTileProps) {
  const { id, name } = device;
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [view, setView] = useState<{ status: MirrorStatus; reason: string }>({
    status: 'starting', reason: '',
  });
  // On a Mac that keeps one person per device the Grid draws only devices this person may already
  // see, so opening it takes no free device; Focus opens one. Ended or expressly stopped streams
  // never resume on their own here.
  const sessions = useSessions();
  const takingOver = useTakingOver(id);
  const endedStreams = useEndedStreams();
  const managed = sessions.kept || pageSessions.keepsSessions || connection.config?.fleetHub === true;
  const endedReason = managed ? endedStreams.get(id) : undefined;
  const session = sessions.byDevice.get(id);
  const access = sessionAccess(session);
  const intent = pageSessions.view(id);
  const streams = intent !== 'idle' && mayPreview(session, managed) && !takingOver && endedReason === undefined && !mirrorStopped;
  const sessionText = sessionLabel(sessions, id, useSessionClock(sessions));

  useLayoutEffect(() => {
    const stage = stageRef.current;
    const canvas = canvasRef.current;
    if (!stage || !canvas || !streams) return;
    let mounted = true;
    const mirror = new Mirror({
      protocol, connection, stage, canvas, preview: GRID_PREVIEW, codecPreference,
      keepsEnded: () => pageSessions.keepsSessions,
      canRestartLegacy: id => pageSessions.view(id) === 'open' && !pageSessions.isTakingOver(id),
      onEnded: (deviceId, reason) => pageSessions.streamEnded(deviceId, reason),
      onChange: () => {
        if (!mounted) return;
        const { status, reason } = mirror;
        setView((old) => old.status === status && old.reason === reason ? old : { status, reason });
      },
    });
    void mirror.show(id, device, intent === 'preview');
    const stopWatching = watchInView(stage, stage.closest('section'), (shows) => mirror.setInView(shows));
    return () => {
      mounted = false;
      stopWatching();
      mirror.destroy();
    };
  }, [connection, protocol, codecPreference, id, device.platform, streams, access, intent]);

  const live = streams && view.status === 'live';
  const status = shuttingDown ? 'Shutting down…'
    : takingOver ? sessionText ?? 'Connecting…'
      : endedReason !== undefined ? 'Unavailable'
        : !streams ? (mirrorStopped ? 'Stopped' : sessionText ?? '')
          : live ? 'Live' : view.status === 'ended' ? 'Unavailable' : 'Connecting…';

  return (
    <article className="relative flex min-w-0 flex-col rounded-2xl border border-card-border bg-card p-2.5 hover:border-strong-separator">
      <div
        ref={stageRef}
        className="relative aspect-[4/3] max-h-[280px] overflow-hidden rounded-xl border border-card-border bg-control"
      >
        <canvas ref={canvasRef} className="screen" aria-hidden="true" hidden />
        {!live && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-1.5 p-3 text-center text-[11px] text-secondary">
            <div className="h-12 w-12 shrink-0">
              <DeviceGlyph device={device} />
            </div>
            {!takingOver && endedReason ? <span>{endedReason}</span> : streams && view.status === 'ended' && <span>{view.reason}</span>}
          </div>
        )}
      </div>
      <div className="flex min-w-0 items-start gap-2 px-1 py-2.5">
        <div className="min-w-0 flex-1">
          <h3 className="truncate text-[13px] font-semibold" title={name}>{name}</h3>
          <p className="mt-1 inline-flex rounded-full bg-control px-2 py-0.5 text-[11px] text-secondary">
            {describeSystem(device)}
          </p>
          {streams && sessionText && sessionText !== 'Free' && (
            <p className="mt-1 text-[11px] text-secondary" data-session-label={id}>{sessionText}</p>
          )}
        </div>
        <p className="mt-0.5 flex shrink-0 items-center gap-1.5 text-[11px] text-secondary">
          <RequestMark deviceId={id} />
          <span className={`h-1.5 w-1.5 rounded-full ${live && !shuttingDown ? 'bg-success' : 'bg-tertiary'}`} aria-hidden="true" />
          {status}
        </p>
      </div>
      <div className="mt-auto flex justify-end gap-1.5">
        {device.kind !== 'physical' && (
          <button
            type="button"
            className="push-button small relative z-10"
            aria-label={`Shut down ${name}`}
            disabled={shuttingDown}
            onClick={() => onShutdown(device)}
          >
            <Power size={12} aria-hidden="true" />
            Shut Down
          </button>
        )}
        <button
          type="button"
          className="group border-0 bg-transparent p-0 after:absolute after:inset-0 after:cursor-pointer after:rounded-2xl"
          aria-label={`Focus ${name}`}
          onClick={() => onFocus(id)}
        >
          <span className="push-button small group-hover:bg-hover">Focus</span>
        </button>
      </div>
    </article>
  );
}

export function GridPanel({
  devices, connection, protocol, codecPreference, waiting, waitingMessage, bootingIds, shuttingDownIds,
  stoppedMirrorId = null, onFocus, onBoot, onShutdown,
}: GridPanelProps) {
  const [requestedPage, setRequestedPage] = useState(0);
  const page = useMemo(() => gridPage(devices, requestedPage), [devices, requestedPage]);
  const stopped = useMemo(() => devices.filter((device) =>
    (device.canBoot && device.state === 'shutdown') || device.state === 'booting').sort(inDisplayOrder), [devices]);
  if (page.page !== requestedPage) setRequestedPage(page.page);

  if (waiting || !connection || !protocol) {
    return (
      <section aria-label="Device grid" className="grid flex-1 place-items-center p-6 text-center text-[13px] text-secondary">
        <p role="status">{waitingMessage}</p>
      </section>
    );
  }

  return (
    <section aria-label="Device grid" className="min-h-0 flex-1 overflow-y-auto px-4 pb-4 thin-scroll">
      {page.pageCount > 1 && (
        <nav aria-label="Device grid pages" className="mb-3 flex items-center justify-end gap-2">
          <span className="text-[11px] text-secondary tabular-nums" aria-live="polite">
            Page {page.page + 1} of {page.pageCount}
          </span>
          <div className="capsule">
            <button
              type="button" className="capsule-button" aria-label="Previous page"
              disabled={page.page === 0} onClick={() => setRequestedPage(page.page - 1)}
            >
              <ChevronLeft size={16} aria-hidden="true" />
            </button>
            <button
              type="button" className="capsule-button" aria-label="Next page"
              disabled={page.page + 1 === page.pageCount} onClick={() => setRequestedPage(page.page + 1)}
            >
              <ChevronRight size={16} aria-hidden="true" />
            </button>
          </div>
        </nav>
      )}
      {page.devices.length ? (
        <div className="device-grid">
          {page.devices.map((device) => (
            <GridTile
              key={device.id}
              device={device}
              connection={connection}
              protocol={protocol}
              codecPreference={codecPreference}
              shuttingDown={shuttingDownIds.has(device.id)}
              mirrorStopped={stoppedMirrorId === device.id}
              onFocus={onFocus}
              onShutdown={onShutdown}
            />
          ))}
        </div>
      ) : (
        <div className="flex flex-col items-center justify-center gap-2 py-12 text-[13px] text-secondary">
          <LayoutGrid size={24} strokeWidth={1.6} aria-hidden="true" />
          <p>No running devices</p>
        </div>
      )}
      {stopped.length > 0 && (
        <details className="mt-4 rounded-xl border border-card-border bg-card px-3">
          <summary className="cursor-pointer py-2.5 text-[12px] font-semibold text-secondary">
            Simulators and emulators to start
          </summary>
          <ul className="m-0 max-h-64 list-none overflow-y-auto p-0 thin-scroll">
            {stopped.map((device) => {
              const booting = bootingIds.has(device.id) || device.state === 'booting';
              return (
                <li key={device.id} className="flex items-center gap-2 border-t border-separator py-2">
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-[12px] font-medium" title={device.name}>{device.name}</p>
                    <p className="text-[11px] text-secondary">{describeSystem(device)}</p>
                  </div>
                  <button
                    type="button" className="push-button small" aria-label={`Start ${device.name}`}
                    disabled={booting} onClick={() => onBoot(device)}
                  >
                    <Play size={12} aria-hidden="true" />
                    {booting ? 'Starting…' : 'Start'}
                  </button>
                </li>
              );
            })}
          </ul>
        </details>
      )}
    </section>
  );
}
