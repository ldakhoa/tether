import type { Connection } from './connection.ts';
import { LiveStore } from './liveStore.ts';
import {
  EXACT_TAKEOVER_VERSION,
  SESSIONS_PROTOCOL_VERSION,
  SessionBook,
  ShownDevicesSender,
  sameSession,
  takeOverQuestion,
} from './sessions.ts';
import type { DeviceSessionMessage, HeldSession, SessionEndedMessage, TakeOverQuestion } from './sessions.ts';
import type { Device } from '../types.ts';

type SessionLink = Pick<Connection, 'on' | 'send' | 'request' | 'protocolVersion' | 'isConnected'>;

interface Question extends TakeOverQuestion {
  deviceId: string;
  hold: HeldSession;
}

interface InFlightTakeOver {
  readonly hold: HeldSession;
  claimed: HeldSession | null;
  invalidated: boolean;
}

/** The page's sessions: one connection, so one copy. */
export class PageSessions {
  readonly book = new SessionBook();
  readonly notices = new LiveStore<readonly SessionEndedMessage[]>([]);
  readonly question = new LiveStore<Question | null>(null);
  /** Devices with an active in-flight takeover request on this connection. */
  readonly takingOver = new LiveStore<ReadonlySet<string>>(new Set());
  /**
   * The devices whose session this person ended here, until they hold one again. Neither someone
   * else's session on a device nor a connection that drops and comes back undoes it: afterwards
   * the page still says the person ended theirs, and does not start the device again on its own.
   */
  readonly endedHere = new LiveStore<ReadonlySet<string>>(new Set());
  /**
   * The devices whose stream ended here for a reason other than the connection dropping, with
   * the reason, until the person starts one again. The page does not show them to the host (which
   * hands a free device it newly shows to the person) and does not start them on its own.
   */
  readonly endedStreams = new LiveStore<ReadonlyMap<string, string>>(new Map());
  #connection: SessionLink | null = null;
  #connectionGeneration = 0;
  #inFlight = new Map<string, InFlightTakeOver>();
  #kept = false;
  #carried = new Map<string, string>();
  #listed: Set<string> | null = null;
  #sender: ShownDevicesSender | null = null;
  #toast: (message: string) => void = () => {};

  /** Follows the connection's session messages; returns what stops following them. */
  attach(connection: SessionLink, toast: (message: string) => void): () => void {
    this.#forget();
    this.#connection = connection;
    this.#toast = toast;
    const sender = new ShownDevicesSender((message) => connection.send(message), () => connection.protocolVersion);
    this.#sender = sender;
    const offs = [
      connection.on('established', () => {
        // A host keeps sessions when it says who holds its devices, right after this.
        this.#clear();
        sender.established();
      }),
      connection.on('disconnected', () => {
        // The canvas makes its mirrors again when the connection is back: they start from this.
        if (this.#kept) this.#carried = new Map(this.endedStreams.getSnapshot());
        this.#clear();
      }),
      connection.on('deviceSessions', ({ sessions }: { sessions: DeviceSessionMessage[] }) => {
        if (!connection.isConnected) return;
        this.#kept = true;
        this.book.apply(sessions, Date.now(), connection.protocolVersion);
        this.#forgetEnded(sessions.filter(session => session.holder.kind === 'you').map(session => session.deviceId));
        this.#reconcileTakeOvers();
        const pending = this.question.getSnapshot();
        if (pending && !this.#current(pending.deviceId, pending.hold)) this.question.set(null);
      }),
      connection.on('devices', ({ devices }: { devices: Device[] }) => {
        this.#listed = new Set(devices.map(device => device.id));
        for (const deviceId of [...this.#inFlight.keys()]) {
          if (!this.#listed.has(deviceId)) this.#invalidateTakeOver(deviceId);
        }
        const pending = this.question.getSnapshot();
        if (pending && !this.#listed.has(pending.deviceId)) this.question.set(null);
      }),
      connection.on('sessionEnded', (ended: SessionEndedMessage) => {
        this.#invalidateTakeOver(ended.deviceId);
        if (this.question.getSnapshot()?.deviceId === ended.deviceId) this.question.set(null);
        this.notices.set([...this.notices.getSnapshot(), ended]);
      }),
    ];
    return () => {
      for (const off of offs) off();
      if (this.#connection === connection) {
        this.#forget();
        this.#connection = null;
        this.#sender = null;
        this.#toast = () => {};
      }
    };
  }

  /** The devices the page shows now (see `shownDevices`). */
  show(ids: readonly string[]): void {
    this.#sender?.set(ids);
  }

  /**
   * Whether the host keeps one person per device: it has said who holds its devices on this
   * connection, now or before it dropped. Unlike the book, which empties while there is no
   * connection, this stays: a page that lost its connection to a host that keeps sessions still
   * leaves an ended session ended when it is back (see `endedStays`).
   */
  get keepsSessions(): boolean {
    return this.#kept;
  }

  /** A mirror says its device's stream ended, with the reason, or was started or stopped (`null`). */
  streamEnded(deviceId: string, reason: string | null): void {
    const ended = new Map(this.endedStreams.getSnapshot());
    if (reason === null ? !ended.delete(deviceId) : ended.get(deviceId) === reason) return;
    if (reason !== null) ended.set(deviceId, reason);
    this.endedStreams.set(ended);
  }

  /** The reason a stream the host ended was remembered with across a lost connection, once. */
  takeCarriedEnd(deviceId: string): string | undefined {
    const reason = this.#carried.get(deviceId);
    this.#carried.delete(deviceId);
    return reason;
  }

  get supported(): boolean {
    return (this.#connection?.protocolVersion ?? 0) >= SESSIONS_PROTOCOL_VERSION;
  }

  /** Whether a takeover for `deviceId` is still awaiting the host's final reply. */
  isTakingOver(deviceId: string): boolean {
    return this.#inFlight.has(deviceId);
  }

  async endSession(deviceId: string): Promise<void> {
    this.#invalidateTakeOver(deviceId);
    const done = await this.#ask((requestId) => ({ type: 'endSession', requestId, deviceId }));
    if (done) this.endedHere.set(new Set(this.endedHere.getSnapshot()).add(deviceId));
  }

  #forgetEnded(deviceIds: readonly string[]): void {
    for (const id of deviceIds) this.#carried.delete(id);
    const ended = this.endedHere.getSnapshot();
    if (!deviceIds.some(id => ended.has(id))) return;
    this.endedHere.set(new Set([...ended].filter(id => !deviceIds.includes(id))));
  }

  #publishTakingOver(): void {
    const current = this.takingOver.getSnapshot();
    if (current.size === this.#inFlight.size && [...this.#inFlight.keys()].every(id => current.has(id))) return;
    this.takingOver.set(new Set(this.#inFlight.keys()));
  }

  #invalidateTakeOver(deviceId?: string): void {
    if (deviceId === undefined) {
      if (!this.#inFlight.size) return;
      for (const attempt of this.#inFlight.values()) attempt.invalidated = true;
      this.#inFlight.clear();
      this.#publishTakingOver();
      return;
    }
    const attempt = this.#inFlight.get(deviceId);
    if (!attempt) return;
    attempt.invalidated = true;
    this.#inFlight.delete(deviceId);
    this.#publishTakingOver();
  }

  #reconcileTakeOvers(): void {
    if (!this.#inFlight.size) return;
    let changed = false;
    for (const [deviceId, attempt] of [...this.#inFlight]) {
      const latest = this.book.session(deviceId);
      if (attempt.claimed === null) {
        if (latest && sameSession(attempt.hold, latest)) continue;
        if (latest && latest.holder.kind === 'you' && latest.waitingUntilMs === undefined) {
          attempt.claimed = latest;
          continue;
        }
      } else if (latest && sameSession(attempt.claimed, latest) && latest.waitingUntilMs === undefined) {
        continue;
      }
      attempt.invalidated = true;
      this.#inFlight.delete(deviceId);
      changed = true;
    }
    if (changed) this.#publishTakingOver();
  }

  /** What the page knows of who holds the devices, which a lost or new connection makes stale. */
  #clear(): void {
    this.#connectionGeneration++;
    this.#listed = null;
    this.#invalidateTakeOver();
    this.question.set(null);
    this.book.clear();
  }

  /** Everything, for another connection, or none: it may be another host, or another person. */
  #forget(): void {
    this.#clear();
    this.#kept = false;
    this.#carried.clear();
    if (this.endedStreams.getSnapshot().size) this.endedStreams.set(new Map());
    if (this.endedHere.getSnapshot().size) this.endedHere.set(new Set());
  }

  #current(deviceId: string, hold: HeldSession): boolean {
    const latest = this.book.session(deviceId);
    return Boolean(this.#connection?.isConnected && this.#connection.protocolVersion >= EXACT_TAKEOVER_VERSION
      && (!this.#listed || this.#listed.has(deviceId))
      && latest && hold.takeoverId && sameSession(hold, latest)
      && (hold.waitingUntilMs === undefined || hold.waitingUntilMs > Date.now())
      && (latest.waitingUntilMs === undefined || latest.waitingUntilMs > Date.now()));
  }

  /** Bind the prompt to the rendered hold, even if a newer report arrived before this click. */
  askTakeOver(device: Pick<Device, 'id' | 'name'>, hold: HeldSession | undefined): void {
    if (!hold || this.#inFlight.has(device.id) || this.book.session(device.id) !== hold || !this.#current(device.id, hold)) return;
    const question = takeOverQuestion(device.name, hold, Date.now());
    if (question) this.question.set({ ...question, deviceId: device.id, hold });
  }

  /** A dismissed or replaced dialog cannot submit, even after the same device is offered again. */
  async takeOver(question: Question, onTakeControl?: (deviceId: string) => void): Promise<void> {
    if (this.question.getSnapshot() !== question) return;
    this.question.set(null);
    const { deviceId, hold } = question;
    if (this.#inFlight.has(deviceId) || !this.#current(deviceId, hold)) return;
    const generation = this.#connectionGeneration;
    const attempt: InFlightTakeOver = { hold, claimed: null, invalidated: false };
    this.#inFlight.set(deviceId, attempt);
    this.#publishTakingOver();
    try {
      const done = await this.#ask((requestId) => ({ type: 'takeOverExact', requestId, deviceId, takeoverId: hold.takeoverId }));
      // The host ends every spectator stream, including the new holder's. Only this
      // confirmed Take Control may start a fresh picture on the same connection.
      const current = this.book.session(deviceId);
      const confirmed = Boolean(
        done && !attempt.invalidated && this.#inFlight.get(deviceId) === attempt
        && hold.holder.kind === 'agent' && generation === this.#connectionGeneration
        && this.#connection?.isConnected && (!this.#listed || this.#listed.has(deviceId))
        && attempt.claimed && current && sameSession(attempt.claimed, current)
        && current.holder.kind === 'you' && current.waitingUntilMs === undefined,
      );
      if (this.#inFlight.get(deviceId) === attempt) this.#inFlight.delete(deviceId);
      // Restart before clearing `takingOver` so the ended spectator stream leaves `endedStreams`
      // before `shownDevices` drops the takeover exemption.
      if (confirmed) onTakeControl?.(deviceId);
    } finally {
      if (this.#inFlight.get(deviceId) === attempt) this.#inFlight.delete(deviceId);
      this.#publishTakingOver();
    }
  }

  dismissNotice(ended: SessionEndedMessage): void {
    this.notices.set(this.notices.getSnapshot().filter((entry) => entry !== ended));
  }

  /** Whether the host did what was asked; a refusal or a lost connection says why and is false. */
  async #ask(build: (requestId: number) => object): Promise<boolean> {
    const connection = this.#connection;
    if (!connection) return false;
    try {
      const result = await connection.request(build);
      if (result?.type === 'failed') {
        if (this.#connection === connection) this.#toast(result.message);
        return false;
      }
      return result?.type === 'done';
    } catch (error) {
      if (this.#connection === connection) this.#toast(error instanceof Error ? error.message : String(error));
      return false;
    }
  }
}
