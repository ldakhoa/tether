// One person per device on the page: who holds each device, the line above a device this person
// has or an agent drives, the question before taking a device from someone, and the notice after
// a session ended while its person was away. `lib/sessions.ts` has the rules and the words; this
// file keeps the page's one copy of them and draws them. A host that keeps no sessions never says
// who holds anything, and then none of this shows.

import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { FormEvent } from 'react';
import type { Connection } from '../lib/connection.ts';
import { LiveStore } from '../lib/liveStore.ts';
import {
  SESSIONS_PROTOCOL_VERSION,
  SessionBook,
  ShownDevicesSender,
  sessionBar,
  sessionEndedNotice,
  takeOverQuestion,
  tickInterval,
} from '../lib/sessions.ts';
import type { DeviceSessionMessage, SessionEndedMessage, SessionsSnapshot, TakeOverQuestion } from '../lib/sessions.ts';
import type { Device } from '../types.ts';

interface Question extends TakeOverQuestion {
  deviceId: string;
}

/** The page's sessions: one connection, so one copy. */
class PageSessions {
  readonly book = new SessionBook();
  readonly notices = new LiveStore<readonly SessionEndedMessage[]>([]);
  readonly question = new LiveStore<Question | null>(null);
  #connection: Connection | null = null;
  #sender: ShownDevicesSender | null = null;
  #toast: (message: string) => void = () => {};

  /** Follows the connection's session messages; returns what stops following them. */
  attach(connection: Connection, toast: (message: string) => void): () => void {
    this.#connection = connection;
    this.#toast = toast;
    const sender = new ShownDevicesSender((message) => connection.send(message), () => connection.protocolVersion);
    this.#sender = sender;
    const offs = [
      connection.on('established', () => {
        // A host keeps sessions when it says who holds its devices, right after this.
        this.book.clear();
        this.question.set(null);
        sender.established();
      }),
      connection.on('deviceSessions', ({ sessions }: { sessions: DeviceSessionMessage[] }) => {
        this.book.apply(sessions, Date.now());
      }),
      connection.on('sessionEnded', (ended: SessionEndedMessage) => {
        this.notices.set([...this.notices.getSnapshot(), ended]);
      }),
    ];
    return () => {
      for (const off of offs) off();
      if (this.#connection === connection) {
        this.#connection = null;
        this.#sender = null;
      }
    };
  }

  /** The devices the page shows now (see `shownDevices`). */
  show(ids: readonly string[]): void {
    this.#sender?.set(ids);
  }

  get supported(): boolean {
    return (this.#connection?.protocolVersion ?? 0) >= SESSIONS_PROTOCOL_VERSION;
  }

  async endSession(deviceId: string): Promise<void> {
    await this.#ask((requestId) => ({ type: 'endSession', requestId, deviceId }));
  }

  /** Asks before taking over `device`; the dialog's confirmation takes it. */
  askTakeOver(device: Pick<Device, 'id' | 'name'>): void {
    const session = this.book.session(device.id);
    const question = session ? takeOverQuestion(device.name, session, Date.now()) : null;
    if (question) this.question.set({ ...question, deviceId: device.id });
  }

  async takeOver(deviceId: string): Promise<void> {
    await this.#ask((requestId) => ({ type: 'takeOver', requestId, deviceId }));
  }

  dismissNotice(ended: SessionEndedMessage): void {
    this.notices.set(this.notices.getSnapshot().filter((entry) => entry !== ended));
  }

  async #ask(build: (requestId: number) => object): Promise<void> {
    const connection = this.#connection;
    if (!connection) return;
    try {
      const result = await connection.request(build);
      if (result?.type === 'failed') this.#toast(result.message);
    } catch (error) {
      this.#toast(error instanceof Error ? error.message : String(error));
    }
  }
}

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
          <span className="min-w-0 flex-1">{bar.text}</span>
          {bar.action && (
            <button
              type="button"
              className="push-button"
              onClick={() => {
                if (bar.action?.kind === 'end') {
                  onEnd();
                  void pageSessions.endSession(device.id);
                } else pageSessions.askTakeOver(device);
              }}
            >
              {bar.action.label}
            </button>
          )}
        </>
      )}
    </div>
  );
}

/** The question before a takeover, and the notices of sessions that ended while away. */
export function SessionLayer() {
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

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (question) void pageSessions.takeOver(question.deviceId);
    pageSessions.question.set(null);
  }

  return (
    <>
      <dialog
        ref={dialogRef}
        id="take-over-dialog"
        className="dialog"
        aria-labelledby="take-over-title"
        aria-describedby="take-over-message"
        onClose={() => pageSessions.question.set(null)}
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
