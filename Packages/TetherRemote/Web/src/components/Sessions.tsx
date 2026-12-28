// One person per device on the page: who holds each device, the line above a device this person
// has or an agent drives, the question before taking a device from someone, and the notice after
// a session ended while its person was away. `lib/sessions.ts` has the rules and the words; this
// file keeps the page's one copy of them and draws them. A host that keeps no sessions never says
// who holds anything, and then none of this shows.

import { LogOut } from 'lucide-react';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { FormEvent } from 'react';
import type { Connection } from '../lib/connection.ts';
import { PageSessions } from '../lib/pageSessions.ts';
import { sessionBar, sessionEndedNotice, tickInterval } from '../lib/sessions.ts';
import type { SessionEndedMessage, SessionsSnapshot } from '../lib/sessions.ts';
import type { Device } from '../types.ts';

export const pageSessions = new PageSessions();

export function useSessionCleanup(connection: Connection | null, deviceId: string | undefined, cleanup: () => void) {
  useLayoutEffect(() => {
    if (!deviceId || !connection) return;
    const ended = connection.on('sessionEnded', (event: SessionEndedMessage) => {
      if (event.deviceId === deviceId) cleanup();
    });
    const disconnected = connection.on('disconnected', cleanup);
    window.addEventListener('pagehide', cleanup);
    return () => {
      ended();
      disconnected();
      window.removeEventListener('pagehide', cleanup);
      cleanup();
    };
  }, [deviceId, connection, cleanup]);
}

/** Who holds each device, redrawn when that changes. */
export function useSessions(): SessionsSnapshot {
  return useSyncExternalStore(pageSessions.book.subscribe, pageSessions.book.getSnapshot);
}

export function useEnding(deviceId: string | undefined): boolean {
  const pending = useSyncExternalStore(pageSessions.ending.subscribe, pageSessions.ending.getSnapshot);
  return deviceId !== undefined && pending.has(deviceId);
}

/** Whether this person ended their session on the device here, so the page does not call it a failure. */
export function useEndedHere(deviceId: string | undefined): boolean {
  const ended = useSyncExternalStore(pageSessions.endedHere.subscribe, pageSessions.endedHere.getSnapshot);
  return deviceId !== undefined && ended.has(deviceId);
}

/** The devices whose stream ended and is not started again yet, with the reasons. */
export function useEndedStreams(): ReadonlyMap<string, string> {
  return useSyncExternalStore(pageSessions.endedStreams.subscribe, pageSessions.endedStreams.getSnapshot);
}

/** Devices with an active in-flight takeover request. */
export function useTakingOverDevices(): ReadonlySet<string> {
  return useSyncExternalStore(pageSessions.takingOver.subscribe, pageSessions.takingOver.getSnapshot);
}

/** Whether a takeover request is currently in flight for `deviceId`. */
export function useTakingOver(deviceId: string | undefined): boolean {
  const takingOver = useTakingOverDevices();
  return deviceId !== undefined && takingOver.has(deviceId);
}

/** The time now, redrawn every 15 seconds while a session waits, so minutes left stay true. */
export function useSessionClock(snapshot: SessionsSnapshot): number {
  const [now, setNow] = useState(() => Date.now());
  const interval = tickInterval(snapshot);
  useEffect(() => {
    setNow(Date.now());
    if (interval === null) return undefined;
    const timer = setInterval(() => setNow(Date.now()), interval);
    return () => clearInterval(timer);
  }, [interval, snapshot]);
  return now;
}

/**
 * The line above a device this person has (with End Session) or an agent drives (with Take
 * Control). It is a status region, so a change is read out.
 */
export function SessionBar({ device, onEnd }: { device: Pick<Device, 'id' | 'name'> | null; onEnd: () => void }) {
  const snapshot = useSessions();
  const takingOver = useTakingOver(device?.id);
  const ending = useEnding(device?.id);
  const session = device ? snapshot.byDevice.get(device.id) : undefined;
  const bar = device && session ? sessionBar(device.name, session) : null;
  return (
    <div
      id="session-bar"
      className="flex flex-none items-center gap-3 border-b border-separator bg-control px-4 py-1.5 text-[12px] text-secondary"
      role="status"
      hidden={!bar}
    >
      {bar && device && (
        <>
          <span className="min-w-0 flex-1 wrap-anywhere">{bar.text}
            {bar.detail && <span className="max-[700px]:sr-only"> {bar.detail}</span>}
          </span>
          {bar.action?.kind === 'end' ? (
            <DestructiveButton key={bar.action.kind} icon={LogOut} disabled={takingOver || ending} onClick={() => {
              if (takingOver || ending) return;
              onEnd();
              void pageSessions.endSession(device.id);
            }}>{bar.action.label}</DestructiveButton>
          ) : bar.action && (
            <button key={bar.action.kind} type="button" className="push-button" disabled={takingOver || ending}
              onClick={() => {
                if (!takingOver && !ending) pageSessions.askTakeOver(device, session);
              }}>
              {takingOver ? 'Taking Control…' : bar.action.label}
            </button>
          )}
        </>
      )}
    </div>
  );
}

/** The question before a takeover, and the notices of sessions that ended while away. */
export function SessionLayer({ onTakeControl }: { onTakeControl: (deviceId: string) => void }) {
  const question = useSyncExternalStore(pageSessions.question.subscribe, pageSessions.question.getSnapshot);
  const notices = useSyncExternalStore(pageSessions.notices.subscribe, pageSessions.notices.getSnapshot);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (question && !dialog.open) {
      dialog.showModal();
      confirmRef.current?.focus();
    } else if (!question && dialog.open) {
      dialog.close();
    }
  }, [question]);

  useEffect(() => {
    const deadline = question?.hold.waitingUntilMs;
    if (deadline === undefined) return;
    const timer = window.setTimeout(() => {
      if (pageSessions.question.getSnapshot() === question) pageSessions.question.set(null);
    }, Math.max(0, deadline - Date.now()));
    return () => window.clearTimeout(timer);
  }, [question]);

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (question) void pageSessions.takeOver(question, onTakeControl);
  }

  return (
    <>
      <dialog
        ref={dialogRef}
        id="take-over-dialog"
        className="dialog"
        aria-labelledby="take-over-title"
        aria-describedby="take-over-message"
        onCancel={() => pageSessions.question.set(null)}
        onClose={() => {
          if (pageSessions.question.getSnapshot() === question) pageSessions.question.set(null);
        }}
      >
        <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
          <div className="min-w-0">
            <h2 id="take-over-title" className="text-[14px] font-semibold text-primary break-words">
              {question?.title ?? ''}
            </h2>
            <p id="take-over-message" className="mt-1 text-[12px] leading-relaxed text-secondary">
              {question?.text ?? ''}
            </p>
          </div>
          <div className="flex items-center justify-end gap-2">
            <button type="button" className="push-button" onClick={() => pageSessions.question.set(null)}>
              Cancel
            </button>
            <button ref={confirmRef} type="submit" className="push-button primary">
              {question?.confirm ?? 'Take Over'}
            </button>
          </div>
        </form>
      </dialog>
      <div
        id="session-notices"
        className="pointer-events-none absolute inset-x-0 top-14 z-30 flex flex-col items-center gap-2 px-4"
        role="alert"
      >
        {notices.map((ended) => (
          <div
            key={`${ended.deviceId}-${ended.atMs}`}
            className="pointer-events-auto flex max-w-[560px] items-center gap-3 rounded-lg border border-separator bg-elevated px-3.5 py-2 text-[12px] text-primary shadow-lg"
          >
            <span className="min-w-0 flex-1">{sessionEndedNotice(ended)}</span>
            <button type="button" className="push-button" onClick={() => pageSessions.dismissNotice(ended)}>
              OK
            </button>
          </div>
        ))}
      </div>
    </>
  );
}
