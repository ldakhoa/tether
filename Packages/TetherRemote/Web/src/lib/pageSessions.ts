import type { Connection } from './connection.ts';
import { LiveStore } from './liveStore.ts';
import { normalizeDeviceRegistration } from './review.ts';
import {
  EXACT_TAKEOVER_VERSION,
  PREVIEW_VERSION,
  heldReason,
  mayPreview,
  SessionBook,
  ShownDevicesSender,
  sameSession,
  takeOverQuestion,
} from './sessions.ts';
import type { DeviceSessionMessage, HeldSession, SessionEndedMessage, TakeOverQuestion } from './sessions.ts';
import type { Device } from '../types.ts';

type SessionLink = Pick<Connection, 'on' | 'send' | 'request' | 'protocolVersion' | 'isConnected'> & Partial<Pick<Connection, 'config' | 'sessionAccess'>>;

interface Question extends TakeOverQuestion {
  deviceId: string;
  hold: HeldSession;
}

interface InFlightTakeOver {
  readonly hold: HeldSession;
  claimed: HeldSession | null;
  invalidated: boolean;
}

interface Listing {
  id: number;
  name: string;
  registration: string | null;
}

interface ViewGrant {
  id: number;
  kind: 'agent' | 'you';
  sinceMs: number;
  takeoverId?: string;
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
  readonly ending = new LiveStore<ReadonlySet<string>>(new Set());
  readonly endedHere = new LiveStore<ReadonlySet<string>>(new Set());
  /**
   * The devices whose stream ended here for a reason other than the connection dropping, with
   * the reason, until the person starts one again. The page does not show them to the host (which
   * hands a free device it newly shows to the person) and does not start them on its own.
   */
  readonly endedStreams = new LiveStore<ReadonlyMap<string, string>>(new Map());
  #connection: SessionLink | null = null;
  #connectionGeneration = 0;
  #nextGrant = 0;
  // A notice can invalidate a hold without changing the displayed roster.
  #grants = new LiveStore<ReadonlyMap<string, ViewGrant>>(new Map());
  #devices = new LiveStore<ReadonlyMap<string, Listing> | null>(null);
  readonly subscribeControls = (check: () => void): (() => void) => {
    const stores = [this.#grants, this.#devices, this.ending, this.endedHere, this.endedStreams, this.takingOver];
    const stops = stores.map(store => store.subscribe(check));
    return () => { for (const stop of stops) stop(); };
  };
  #inFlight = new Map<string, InFlightTakeOver>();
  #kept = false;
  #carried = new Map<string, string>();
  get #listed(): ReadonlyMap<string, Listing> | null { return this.#devices.getSnapshot(); }
  #sender: ShownDevicesSender | null = null;
  // An Add or retry can open a free device. Older hosts also need the ordinary
  // declaration while the resulting hold is shown, but never for a later hold.
  #opening = new Map<string, HeldSession | undefined>();
  // An ended picture can offer a transfer without a wire declaration. Remember only
  // covers continuously visible through their confirmed Take Over.
  #waitingCovers = new Set<string>();
  #toast: (message: string) => void = () => {};

  /** Follows the connection's session messages; returns what stops following them. */
  attach(connection: SessionLink, toast: (message: string) => void): () => void {
    this.#forget();
    this.#connection = connection;
    connection.sessionAccess = this;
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
        // The host rounds the start time to milliseconds. An observed
        // release must end the old draft even if the next hold has the
        // same timestamp and both reports arrive before React renders.
        const grants = new Map<string, ViewGrant>();
        for (const { deviceId, holder, sinceMs, waitingMsLeft, takeoverId } of sessions) {
          if ((holder.kind !== 'you' && holder.kind !== 'agent') || waitingMsLeft !== undefined) {
            grants.delete(deviceId);
            continue;
          }
          const previous = this.#grants.getSnapshot().get(deviceId);
          const offer = holder.kind === 'agent' ? takeoverId : undefined;
          grants.set(deviceId, previous?.kind === holder.kind && previous.sinceMs === sinceMs
            && previous.takeoverId === offer ? previous
            : { id: ++this.#nextGrant, kind: holder.kind, sinceMs, takeoverId: offer });
        }
        this.#grants.set(grants);
        this.book.apply(sessions, Date.now(), connection.protocolVersion);
        for (const [id, previous] of this.#opening) {
          const current = this.book.session(id);
          if (previous) {
            // Showing my own waiting device resumes the same hold. A
            // replacement or a new waiting period needs a fresh choice.
            if (previous.holder.kind === 'you' && previous.waitingUntilMs !== undefined
                && current?.holder.kind === 'you' && current.waitingUntilMs === undefined
                && current.sinceMs === previous.sinceMs) {
              this.#opening.set(id, current);
            } else if (!current || !sameSession(previous, current)) this.#opening.delete(id);
          } else if (current) {
            if (connection.protocolVersion < PREVIEW_VERSION && current.holder.kind === 'you') {
              this.#opening.set(id, current);
            } else {
              this.#opening.delete(id);
            }
          }
        }
        this.#forgetEnded(sessions.filter(session => session.holder.kind === 'you').map(session => session.deviceId));
        this.#reconcileTakeOvers();
        const pending = this.question.getSnapshot();
        if (pending && !this.#current(pending.deviceId, pending.hold)) this.question.set(null);
      }),
      connection.on('devices', ({ devices }: { devices: Device[] }) => {
        // A slot can get a new guest without changing the hold or the socket.
        // Ignore renames, but never reuse a key after even a brief disappearance.
        const previous = this.#listed;
        const listed = new Map<string, Listing>();
        for (const device of devices) {
          const old = previous?.get(device.id);
          const registration = normalizeDeviceRegistration(device.registrationId);
          const id = old?.registration === registration ? old.id : ++this.#nextGrant;
          listed.set(device.id, { id, registration, name: device.name });
        }
        this.#devices.set(listed);
        const gone = (id: string) => {
          const old = previous?.get(id);
          return !listed.has(id) || (old !== undefined && old.id !== listed.get(id)?.id);
        };
        for (const id of this.#opening.keys()) if (gone(id)) this.#opening.delete(id);
        for (const id of this.#waitingCovers) if (gone(id)) this.#waitingCovers.delete(id);
        for (const deviceId of [...this.#inFlight.keys()]) {
          if (gone(deviceId)) this.#invalidateTakeOver(deviceId);
        }
        const pending = this.question.getSnapshot();
        if (pending && gone(pending.deviceId)) this.question.set(null);
      }),
      connection.on('sessionEnded', (ended: SessionEndedMessage) => {
        // A notice can precede the new roster. At reconnect, a queued notice
        // from an older hold can also follow the current one.
        const current = this.book.session(ended.deviceId);
        if (current?.holder.kind === 'you' && ended.atMs >= current.sinceMs) {
          const grants = new Map(this.#grants.getSnapshot());
          grants.delete(ended.deviceId);
          this.#grants.set(grants);
        }
        this.#opening.delete(ended.deviceId);
        this.#invalidateTakeOver(ended.deviceId);
        if (this.question.getSnapshot()?.deviceId === ended.deviceId) this.question.set(null);
        this.notices.set([...this.notices.getSnapshot(), ended]);
      }),
    ];
    return () => {
      for (const off of offs) off();
      if (this.#connection === connection) {
        this.#forget();
        connection.sessionAccess = undefined;
        this.#connection = null;
        this.#sender = null;
        this.#toast = () => {};
      }
    };
  }

  /** A control response can be used only by the same connection and active holder. */
  controlKey(deviceId: string): string | null {
    return this.#grantKey(deviceId, 'control');
  }

  /** A screenshot needs a view grant, even when the host has disabled live
   * video. Watching an agent does not give the viewer control. */
  screenshotKey(deviceId: string): string | null {
    return this.#grantKey(deviceId, 'screenshot');
  }

  #grantKey(deviceId: string, action: 'control' | 'screenshot'): string | null {
    const link = this.#connection;
    const listing = this.#listed?.get(deviceId);
    if (!link?.isConnected || !listing || this.isTakingOver(deviceId)
        || this.ending.getSnapshot().has(deviceId) || this.endedHere.getSnapshot().has(deviceId)) return null;
    if (!this.#kept && !link.config?.fleetHub) return `${this.#connectionGeneration}:direct:${listing.id}`;
    const grant = this.#grants.getSnapshot().get(deviceId);
    if (!grant || (action === 'control' && (grant.kind !== 'you' || this.endedStreams.getSnapshot().has(deviceId)))) return null;
    return `${this.#connectionGeneration}:${grant.kind}:${grant.id}:${listing.id}`;
  }

  /** Stop pending permissions, uploads or microphone sharing at the first
   * loss of control, even between renders. Also stop on unmount. */
  followControl(deviceId: string, key: string, stop: () => void): () => void {
    let watching = true;
    const finish = () => {
      if (!watching) return;
      watching = false;
      unsubscribe();
      stop();
    };
    const check = () => { if (this.controlKey(deviceId) !== key) finish(); };
    const unsubscribe = this.subscribeControls(check);
    check();
    return finish;
  }

  /** A spectator's input could arrive after release and take a free device.
   * Explain the refusal here. Never retry an input or toast a late lift. */
  maySendInput(deviceId: string, continuation: boolean): boolean {
    if (this.controlKey(deviceId)) return true;
    if (!continuation && !this.isTakingOver(deviceId) && !this.endedStreams.getSnapshot().has(deviceId)) {
      const reason = heldReason(this.#listed?.get(deviceId)?.name ?? 'this device', this.book.session(deviceId));
      if (reason) this.#toast(reason);
    }
    return false;
  }

  /** A layout can preview a device the person already holds or can watch. */
  view(deviceId: string): 'open' | 'preview' | 'idle' {
    const connection = this.#connection;
    if (!connection?.isConnected || !this.#listed?.has(deviceId)
        || this.ending.getSnapshot().has(deviceId) || this.endedHere.getSnapshot().has(deviceId)) return 'idle';
    if (!this.#kept && !connection.config?.fleetHub) return 'open';
    if (this.#opening.has(deviceId)) return 'open';
    const snapshot = this.book.getSnapshot();
    if (!snapshot.kept || connection.protocolVersion < PREVIEW_VERSION) return 'idle';
    return mayPreview(snapshot.byDevice.get(deviceId), true) ? 'preview' : 'idle';
  }

  /** The person chose the device again, even if it is free or its last picture ended. */
  open(deviceId: string): void {
    if (this.ending.getSnapshot().has(deviceId)) return;
    this.#forgetEnded([deviceId]);
    this.streamEnded(deviceId, null);
    const current = this.book.session(deviceId);
    if (this.#connection?.isConnected && (!current || (this.#connection.protocolVersion < PREVIEW_VERSION && mayPreview(current, true)))) {
      this.#opening.set(deviceId, current);
    }
  }

  leave(deviceId?: string): void {
    if (deviceId === undefined) {
      this.#opening.clear();
      this.#waitingCovers.clear();
    } else {
      this.#opening.delete(deviceId);
      this.#waitingCovers.delete(deviceId);
    }
  }

  /** Declare the current view using fresh permissions, never a cached pre-disconnect list. */
  show(ids: readonly string[], singleId?: string): void {
    if (!this.#connection?.isConnected || !this.#listed) return;
    const visible: string[] = [];
    const previews: string[] = [];
    const waiting = new Set<string>();
    // A prior End removes Single from the wire list, but the selected
    // cover remains visible. Never re-add an offer that left during transfer.
    if (singleId && this.#listed.has(singleId) && (this.isTakingOver(singleId)
      ? this.#waitingCovers.has(singleId) : this.book.session(singleId)?.takeoverId)) {
      waiting.add(singleId);
    }
    for (const id of ids) {
      if (!this.#listed.has(id) || (this.#kept && this.endedStreams.getSnapshot().has(id) && !this.isTakingOver(id))) continue;
      // A v14 spectator loses its stream before the host confirms the
      // transfer. Retain only an existing declaration. Adding it back
      // after the tile left could claim a free device on an older Mac.
      const legacy = this.#connection.protocolVersion === EXACT_TAKEOVER_VERSION;
      const pending = this.isTakingOver(id);
      const keepShown = legacy && pending && this.#sender?.includes(id);
      const session = this.book.session(id);
      const offer = session?.takeoverId && session.holder.kind === 'person';
      if (pending ? this.#waitingCovers.has(id) : offer) {
        waiting.add(id);
      }
      const kind = keepShown ? 'open' : this.view(id);
      // A waiting person's cover offers Take Over. Declare the visible tile
      // passively so a successful transfer stays shown. It has no stream.
      if (kind === 'idle' && !(this.#connection.protocolVersion >= PREVIEW_VERSION && session?.takeoverId)) continue;
      visible.push(id);
      if (kind !== 'open') previews.push(id);
    }
    this.#waitingCovers = waiting;
    this.#sender?.set(visible, previews);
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
    if (reason === null) this.#carried.delete(deviceId);
    else this.#opening.delete(deviceId);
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

  /** Whether a takeover for `deviceId` is still awaiting the host's final reply. */
  isTakingOver(deviceId: string): boolean {
    return this.#inFlight.has(deviceId);
  }

  async endSession(deviceId: string): Promise<void> {
    if (this.ending.getSnapshot().has(deviceId)) return;
    const generation = this.#connectionGeneration;
    this.ending.set(new Set(this.ending.getSnapshot()).add(deviceId));
    this.#invalidateTakeOver(deviceId);
    try {
      const done = await this.#ask((requestId) => ({ type: 'endSession', requestId, deviceId }));
      if (done && generation === this.#connectionGeneration) {
        this.#opening.delete(deviceId);
        this.endedHere.set(new Set(this.endedHere.getSnapshot()).add(deviceId));
      }
    } finally {
      if (generation === this.#connectionGeneration) {
        const pending = new Set(this.ending.getSnapshot());
        pending.delete(deviceId);
        this.ending.set(pending);
      }
    }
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
    this.#grants.set(new Map());
    if (this.ending.getSnapshot().size) this.ending.set(new Set());
    this.leave();
    this.#devices.set(null);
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
    const wasEnded = this.endedStreams.getSnapshot().has(deviceId);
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
        && generation === this.#connectionGeneration
        && this.#connection?.isConnected && (!this.#listed || this.#listed.has(deviceId))
        && attempt.claimed && current && sameSession(attempt.claimed, current)
        && current.holder.kind === 'you' && current.waitingUntilMs === undefined,
      );
      if (this.#inFlight.get(deviceId) === attempt) this.#inFlight.delete(deviceId);
      // Restart before clearing `takingOver` so the ended spectator stream leaves `endedStreams`
      // before `shownDevices` drops the takeover exemption.
      if (confirmed) {
        const agent = hold.holder.kind === 'agent';
        const visible = this.#waitingCovers.has(deviceId) || (!wasEnded && agent && this.#sender?.includes(deviceId));
        if (current && visible && this.#connection?.protocolVersion === EXACT_TAKEOVER_VERSION) {
          this.#opening.set(deviceId, current);
        }
        // A waiting person usually has no stream. When a previous End
        // left its picture frozen, restart it only on this confirmed offer.
        if (wasEnded ? visible : agent) onTakeControl?.(deviceId);
      }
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
