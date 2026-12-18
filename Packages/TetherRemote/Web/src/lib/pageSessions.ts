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

/** The page's sessions: one connection, so one copy. */
export class PageSessions {
  readonly book = new SessionBook();
  readonly notices = new LiveStore<readonly SessionEndedMessage[]>([]);
  readonly question = new LiveStore<Question | null>(null);
  /**
   * The devices whose session this person ended here, until they hold one again. Someone else's
   * session on a device does not undo it: when that ends, the page still says the person ended
   * theirs, and does not start the device again on its own.
   */
  readonly endedHere = new LiveStore<ReadonlySet<string>>(new Set());
  #connection: SessionLink | null = null;
  #listed: Set<string> | null = null;
  #sender: ShownDevicesSender | null = null;
  #toast: (message: string) => void = () => {};

  /** Follows the connection's session messages; returns what stops following them. */
  attach(connection: SessionLink, toast: (message: string) => void): () => void {
    this.#clear();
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
      connection.on('disconnected', () => this.#clear()),
      connection.on('deviceSessions', ({ sessions }: { sessions: DeviceSessionMessage[] }) => {
        if (!connection.isConnected) return;
        this.book.apply(sessions, Date.now(), connection.protocolVersion);
        this.#forgetEnded(sessions.filter(session => session.holder.kind === 'you').map(session => session.deviceId));
        const pending = this.question.getSnapshot();
        if (pending && !this.#current(pending.deviceId, pending.hold)) this.question.set(null);
      }),
      connection.on('devices', ({ devices }: { devices: Device[] }) => {
        this.#listed = new Set(devices.map(device => device.id));
        const pending = this.question.getSnapshot();
        if (pending && !this.#listed.has(pending.deviceId)) this.question.set(null);
      }),
      connection.on('sessionEnded', (ended: SessionEndedMessage) => {
        if (this.question.getSnapshot()?.deviceId === ended.deviceId) this.question.set(null);
        this.notices.set([...this.notices.getSnapshot(), ended]);
      }),
    ];
    return () => {
      for (const off of offs) off();
      if (this.#connection === connection) {
        this.#clear();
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
    const done = await this.#ask((requestId) => ({ type: 'endSession', requestId, deviceId }));
    if (done) this.endedHere.set(new Set(this.endedHere.getSnapshot()).add(deviceId));
  }

  #forgetEnded(deviceIds: readonly string[]): void {
    const ended = this.endedHere.getSnapshot();
    if (!deviceIds.some(id => ended.has(id))) return;
    this.endedHere.set(new Set([...ended].filter(id => !deviceIds.includes(id))));
  }

  #clear(): void {
    if (this.endedHere.getSnapshot().size) this.endedHere.set(new Set());
    this.#listed = null;
    this.question.set(null);
    this.book.clear();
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
    if (!hold || this.book.session(device.id) !== hold || !this.#current(device.id, hold)) return;
    const question = takeOverQuestion(device.name, hold, Date.now());
    if (question) this.question.set({ ...question, deviceId: device.id, hold });
  }

  /** A dismissed or replaced dialog cannot submit, even after the same device is offered again. */
  async takeOver(question: Question): Promise<void> {
    if (this.question.getSnapshot() !== question) return;
    this.question.set(null);
    const { deviceId, hold } = question;
    if (!this.#current(deviceId, hold)) return;
    await this.#ask((requestId) => ({ type: 'takeOverExact', requestId, deviceId, takeoverId: hold.takeoverId }));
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
        this.#toast(result.message);
        return false;
      }
      return true;
    } catch (error) {
      this.#toast(error instanceof Error ? error.message : String(error));
      return false;
    }
  }
}
