// One session with Tether: the WebSocket, the protocol client on top of it, requests and their
// replies, the ping and feedback timer, and reconnecting when the connection drops.

import { HANDSHAKE_TIMEOUT_MS, HostUnreachable, SignedOut, loadConfig, openSocket, writeBytes } from './transport.ts';
import type { PageSessions } from './pageSessions.ts';
import type { HostConfig } from './transport.ts';
import { fleetRoute } from './deviceLink.ts';
import type { SessionTarget } from './deviceLink.ts';
import { nowUs } from './protocol.ts';
import { BookedScreen, EMULATOR } from './bookedScreen.ts';
import { MJPEG_PROTOCOL_VERSION } from './streamCodec.ts';
import { bench } from './bench.ts';
import { streamLatency } from './streamLatency.ts';
import { flowInput } from './flowCapture.ts';
import type { Credentials, PairedHost } from './credentials.ts';
import type { ConnectionState, Device, Protocol, RemoteResult, StreamInfo, StreamStatistics, VideoCodec, WasmClient } from '../types.ts';
import { errorMessage, RemoteRequestError } from '../types.ts';

/** Waits between attempts after a drop, longest last (repeated). A hidden page waits this long. */
const RETRY_DELAYS_MS = [1000, 2000, 4000, 8000, 15000, 30000];
// Someone is looking at a visible page, so it asks sooner: each wait is capped, then moved up to
// this share either way, so that many pages do not ask in step. With the jitter the caps come to
// 3 s, and to 10 s once nothing has answered for a long time, as with a Mac asleep overnight.
const RETRY_JITTER = 0.2;
const VISIBLE_RETRY_CAP_MS = 2500;
const LONG_OUTAGE_MS = 10 * 60_000;
const LONG_OUTAGE_RETRY_CAP_MS = 10_000 / (1 + RETRY_JITTER);
/** Switching tabs back and forth starts no more than one attempt in this time. */
const SHOWN_RETRY_SPACING_MS = 1000;
// Count unanswered, regularly spaced probes. Suspended timers cannot tell us the link is dead.
const MISSED_PONG_LIMIT = 8;
// On a responsive video session a lost link silences both video and pongs.
const SILENT_VIDEO_LIMIT = 4;

const MESSAGES = {
  wrongCode: 'That code is not the one Tether shows. Check it and try again.',
  pairingNotOpen: 'Pairing is not open in Tether. In Settings ▸ Remote, click Pair a Device… and enter the code it shows.',
  pairingBusy: 'Another device is pairing with Tether right now. Try again in a moment.',
  forgotten: 'Tether no longer knows this browser. Pair it again with a new code from Settings ▸ Remote.',
  revoked: 'This browser was removed from Tether’s paired devices. Pair it again to reconnect.',
  lost: 'The connection to Tether was lost.',
  stopped: 'Remote control was turned off in Tether.',
  signedOut: 'You’re signed out. Sign in to the fleet to open this device again.',
  unavailable: 'This link is no longer available. Open Devices and choose the device again.',
} as const;

/** Whether a request failed because the connection dropped, so its answer can never come. */
export const isLost = (error: unknown): boolean => error instanceof Error && error.message === MESSAGES.lost;

/**
 * What to say when the page and Tether share no protocol version. `pageVersion` is the newest
 * the page speaks, `host` the range Tether on the Mac speaks. Tether serves the page itself, so
 * there the cure is a reload, or a newer Tether; under a fleet hub the page is the hub's, so the
 * message names the side that is behind and who can update it.
 */
export function versionsMessage(pageVersion: number, host: { min: number; max: number }, fleetHub: boolean): string {
  if (!fleetHub) {
    return 'This page and Tether speak different protocol versions. Reload the page; if that does not help, update Tether.';
  }
  if (pageVersion < host.min) {
    return 'Tether on this Mac is newer than the fleet hub’s copy of this page. Ask whoever runs the hub to update the page it serves.';
  }
  return 'Tether on this Mac is too old for the fleet hub’s copy of this page. Update Tether on this Mac.';
}

/**
 * What the page says while it cannot read `config.json` from where it was served. Served by Tether
 * itself, the page asks whether Tether runs with browser access on. Under a fleet hub the page's
 * address is the hub's, so that is what cannot be reached, and the page tries again by itself.
 */
export function unreachableMessage(error: unknown, fleetHub: boolean): string {
  if (error instanceof HostUnreachable) return sentence(error.message);
  if (!fleetHub) {
    return error instanceof TypeError
      ? 'Tether is not reachable. Is it running, with browser access on?'
      : `Tether is not reachable. ${sentence(errorMessage(error))}`.trim();
  }
  const reconnects = 'This page reconnects by itself when it is back.';
  return error instanceof TypeError
    ? `The fleet’s hub cannot be reached. ${reconnects}`
    : `The fleet’s hub cannot be reached. ${sentence(errorMessage(error))} ${reconnects}`;
}

/**
 * What the page says when the host will not resume the session its address names. After the
 * connection had been up and dropped, the session ended while the page was away, which a Mac that
 * restarted does too; the page cannot tell the reasons apart. Opened on a link to a session that
 * is over, it says what it always has.
 */
export function sessionEndedMessage(connectedBefore: boolean): string {
  return connectedBefore
    ? 'This session ended while the page was disconnected, for example because the Mac restarted. Open the device to start a new one.'
    : 'This session has ended or is not yours. Open the device to start a new one.';
}

type ConnectionMode =
  | { kind: 'pair'; code: string }
  | { kind: 'connect'; host: PairedHost };

export interface VideoFrameMessage {
  streamId: number;
  keyframe: boolean;
  captureTimeUs: number;
  parameterSets: Uint8Array[];
  data: Uint8Array<ArrayBuffer>;
  /** The picture itself, when the app runs in this page and nothing had to encode it. `data` is then empty. */
  picture?: ImageBitmap;
}

/** What a device looks like beyond its name (protocol version 17). */
type DeviceAppearance = Pick<Device, 'modelIdentifier' | 'enclosureColor'> & { deviceId: string };

interface PendingRequest {
  resolve: (result: RemoteResult) => void;
  reject: (error: Error) => void;
  acceptStream?: (info: StreamInfo) => boolean;
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Listener = (detail: any) => void;

export interface ConnectionCounters {
  messages: number;
  bytes: number;
  receiveUs: number;
  receiveMaxUs: number;
}

/** The host reads nothing more from a page that asks for a stream while this many are starting. */
const MAX_PENDING_STARTS = 9;

export class Connection {
  #booking: string | null | undefined;
  #screen?: BookedScreen;
  #protocol: Protocol;
  #credentials: Credentials;
  #listeners = new Map<string, Listener[]>();
  #video = new Map<number, (frame: VideoFrameMessage) => void>();
  #attempt = 0;
  #socket: WebSocket | null = null;
  #configRequest: AbortController | null = null;
  #client: WasmClient | null = null;
  #mode: ConnectionMode | null = null;
  #fallbackCode: string | null = null;
  #requests = new Map<number, PendingRequest>();
  // A foldable touch names a stream instead of a device. Only active
  // streams on this connection can supply the target for its session check.
  #streamDevices = new Map<number, string>();
  #streamStarts = new Map<AbortSignal, { deviceId: string; reply: Promise<RemoteResult> }>();
  #nextRequestId = 1;
  #handshakeTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #tickTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #unansweredPings = 0;
  #retryTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #retries = 0;
  /** When the current attempt, or the last one, started. */
  #attemptedAt = 0;
  /** When the current wait for an answer began; showing the page or asking to try starts it anew. */
  #unansweredSince: number | undefined = undefined;
  /** Sessions in a row that ended before they were stable. */
  #unstableSessions = 0;
  #missedPongs = 0;
  #silentVideoProbes = 0;
  #receivedPongs = 0;
  #established = false;
  #connectedBefore = false;
  resumeTarget: SessionTarget | 'invalid' | null = null;
  #resuming: { ready: () => void; reports: Map<string, unknown> } | null = null;
  /** What the host said the devices look like, by device id. */
  #appearances = new Map<string, Pick<Device, 'modelIdentifier' | 'enclosureColor'>>();
  #counters: ConnectionCounters = { messages: 0, bytes: 0, receiveUs: 0, receiveMaxUs: 0 };

  config: HostConfig | null = null;
  protocolVersion = 0;
  sessionAccess?: Pick<PageSessions, 'view' | 'controlKey' | 'followControl' | 'isTakingOver' | 'ending' | 'maySendInput'>;
  state: ConnectionState = { name: 'connecting', message: 'Connecting to Tether…' };

  constructor(protocol: Protocol, credentials: Credentials, booking?: string | null) {
    this.#booking = booking;
    this.#protocol = protocol;
    this.#credentials = credentials;
    bench?.setClock((hostUs) => this.#client?.hostToClientUs(hostUs));
  }

  /**
   * Turns a time on the host's clock into the page's `performance.now()` clock, or undefined until
   * the first ping has measured the offset between the two.
   */
  hostTimeToPageMs(hostUs: number): number | undefined {
    const clientUs = this.#client?.hostToClientUs(hostUs);
    return clientUs === undefined ? undefined : clientUs / 1000 - performance.timeOrigin;
  }

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  on(type: string, listener: (detail: any) => void): () => void {
    let list = this.#listeners.get(type);
    if (!list) {
      list = [];
      this.#listeners.set(type, list);
    }
    list.push(listener);
    return () => {
      const index = list.indexOf(listener);
      if (index >= 0) list.splice(index, 1);
    };
  }

  /** A canvas has one owner per stream. Deliver a picture only to its decoder. */
  onVideoFrame(streamId: number, receive: (frame: VideoFrameMessage) => void): () => void {
    this.#video.set(streamId, receive);
    return () => {
      if (this.#video.get(streamId) === receive) this.#video.delete(streamId);
    };
  }

  #emit(type: string, detail: unknown): void {
    for (const listener of this.#listeners.get(type)?.slice() ?? []) {
      try {
        listener(detail);
      } catch (error) {
        console.error(error);
      }
    }
  }

  #setState(name: ConnectionState['name'], details: Omit<ConnectionState, 'name'>): void {
    this.state = { name, ...details };
    this.#emit('state', this.state);
  }

  get isConnected(): boolean {
    return this.#established;
  }

  start(pairingCode: string | null = null): void {
    if (this.#booking !== undefined) {
      this.#openBooking();
      return;
    }
    this.#fallbackCode = pairingCode;
    void this.#begin(null);
  }

  // Use the same device selection, mirror, decoder and input handlers as the Mac page.
  // This reservation has exactly one attachment. Never retry it or fall back to pairing.
  #openBooking(): void {
    const path = this.#booking;
    this.#booking = null;
    const ended = (message: string) => {
      this.#teardown();
      this.#setState('unavailable', { message });
    };
    if (!path) return ended('Open a reserved emulator from My bookings.');
    this.#setState('connecting', { message: 'Starting the emulator…' });
    try {
      this.#screen = new BookedScreen(path, {
        ready: () => {
          this.#established = true;
          this.protocolVersion = MJPEG_PROTOCOL_VERSION;
          const hostName = 'Fleet';
          this.config = { hostName, hostId: EMULATOR, storageKey: '/booked/', fleetHub: true,
            versions: { min: this.protocolVersion, max: this.protocolVersion } };
          this.#setState('connected', { message: 'Connected to the emulator.', hostName });
          this.#emit('established', { hostName, version: this.protocolVersion, storageKey: '/booked/' });
          this.#emit('devices', { devices: [{ id: EMULATOR, name: 'Android emulator', platform: 'android',
            kind: 'emulator', state: 'booted', canBoot: false } satisfies Device] });
        },
        notice: (type, value) => this.#emit(type, value),
        frame: frame => this.#video.get(frame.streamId)?.(frame),
        ended,
      });
    } catch { ended('Could not open the emulator. Check the booking and try again.'); }
  }

  pair(code: string): void {
    if (this.#booking !== undefined) return;
    this.#fallbackCode = null;
    void this.#begin(this.#protocol.normalizeCode(code) ?? null);
  }

  retryNow(): void {
    this.#unansweredSince = undefined;
    if (this.state.name === 'waiting') void this.#begin(null);
  }

  leave(): void {
    globalThis.document?.removeEventListener?.('visibilitychange', this.#visibilityChanged);
    if (this.#established && this.#client) {
      try {
        this.#client.send({ type: 'goodbye', reason: 'clientLeaving' });
        this.#flush();
      } catch {
        // Closing anyway.
      }
    }
    this.#attempt += 1;
    this.#teardown();
    this.#setState('connecting', { message: 'Disconnected.' });
  }

  /** A page that comes back into view while it waits tries at once. */
  #visibilityChanged = (): void => {
    if (document.visibilityState === 'hidden') return;
    this.#unansweredSince = undefined;
    const { name, message = '', retryAt = 0 } = this.state;
    if (name !== 'waiting') return;
    const spacing = this.#attemptedAt + SHOWN_RETRY_SPACING_MS - Date.now();
    if (spacing <= 0) void this.#begin(null);
    else this.#retryIn(Math.min(spacing, Math.max(0, retryAt - Date.now())), message);
  };

  async #begin(pairingCode: string | null): Promise<void> {
    this.#teardown();
    // Adding the same listener again does nothing.
    globalThis.document?.addEventListener?.('visibilitychange', this.#visibilityChanged);
    this.#attemptedAt = Date.now();
    const attempt = ++this.#attempt;
    this.#setState(pairingCode ? 'pairing' : 'connecting', {
      message: pairingCode ? 'Pairing with Tether…' : 'Connecting to Tether…',
    });
    let config: HostConfig;
    const request = this.#configRequest = new AbortController();
    const timeout = setTimeout(() => request.abort(), HANDSHAKE_TIMEOUT_MS);
    try {
      config = await loadConfig(undefined, request.signal);
    } catch (error) {
      if (attempt === this.#attempt && error instanceof SignedOut) {
        // Trying again cannot help: the person has to sign in.
        this.#setState('signedOut', { message: MESSAGES.signedOut });
      } else if (attempt === this.#attempt) {
        this.#scheduleRetry(unreachableMessage(error, this.config
          ? this.config.fleetHub : typeof location !== 'undefined' && fleetRoute(location.pathname)));
      }
      return;
    } finally {
      clearTimeout(timeout);
      if (this.#configRequest === request) this.#configRequest = null;
    }
    if (attempt !== this.#attempt) return;
    if (this.config && this.config.fleetMember !== config.fleetMember) {
      this.#fallbackCode = null;
      this.#setState('failed', { message: 'The fleet account changed. Open this device again from the fleet.' });
      return;
    }
    if (!this.config && config.fleetMember) this.#credentials = this.#credentials.forMember(config.fleetMember);
    this.config = config;
    const version = this.#protocol.protocolVersion();
    if (this.resumeTarget && (this.resumeTarget === 'invalid' || !config.fleetHub || Math.min(version, config.versions.max) < 13)) {
      this.#setState('failed', { message: this.resumeTarget === 'invalid' ? 'This session link is not complete. Open Devices and choose the device again.'
        : 'Update the Mac and Fleet to resume this session safely.' });
      return;
    }
    if (version < config.versions.min) {
      this.#setState('failed', { message: versionsMessage(version, config.versions, config.fleetHub) });
      return;
    }
    const host = this.#credentials.host(config.storageKey);
    if (pairingCode) {
      this.#open({ kind: 'pair', code: pairingCode });
    } else if (host) {
      this.#open({ kind: 'connect', host });
    } else if (this.#fallbackCode) {
      const code = this.#fallbackCode;
      this.#fallbackCode = null;
      this.#open({ kind: 'pair', code });
    } else {
      this.#needsPairing('');
    }
  }

  /**
   * This browser has no way in. On its own address that asks for the Mac's pairing code. A fleet
   * member has no such code and never needs one: the hub lets them in to every Mac of the fleet, so
   * what is missing is a device or session link the fleet still offers, and the page says so.
   */
  #needsPairing(message: string, details: Omit<ConnectionState, 'name' | 'message'> = {}): void {
    if (this.config?.fleetHub) this.#setState('unavailable', { message: MESSAGES.unavailable });
    else this.#setState('needsPairing', { message, ...details });
  }

  #open(mode: ConnectionMode): void {
    const credentials = this.#credentials;
    try {
      this.#client = mode.kind === 'pair'
        ? this.#protocol.Client.pair(credentials.clientId, credentials.clientName,
          credentials.privateKey, credentials.publicKey, mode.code)
        : this.#protocol.Client.connect(credentials.clientId, credentials.clientName,
          credentials.privateKey, credentials.publicKey, mode.host.hostId, mode.host.hostName,
          mode.host.hostPublicKey);
    } catch (error) {
      this.#needsPairing(`This browser’s keys could not be used (${errorMessage(error)}). Pair again.`);
      return;
    }
    this.#mode = mode;
    let socket: WebSocket;
    try {
      socket = openSocket();
    } catch (error) {
      this.#scheduleRetry(`Tether is not reachable. ${errorMessage(error)}`);
      return;
    }
    this.#socket = socket;
    socket.onopen = () => {
      if (socket === this.#socket) this.#flush();
    };
    socket.onmessage = (event) => this.#receive(socket, event.data);
    socket.onclose = () => {
      if (socket === this.#socket) this.#dropped(MESSAGES.lost);
    };
    this.#handshakeTimer = setTimeout(() => {
      if (socket === this.#socket && !this.#established) {
        this.#dropped('Tether did not answer in time.');
      }
    }, HANDSHAKE_TIMEOUT_MS);
  }

  #flush(): void {
    const socket = this.#socket;
    if (!socket || socket.readyState !== WebSocket.OPEN || !this.#client) return;
    const bytes = this.#client.takeOutgoing();
    if (bytes.length > 0) writeBytes(socket, bytes);
  }

  #receive(socket: WebSocket, data: unknown): void {
    if (socket !== this.#socket || !(data instanceof ArrayBuffer) || !this.#client) return;
    this.#silentVideoProbes = 0;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    let events: any[];
    const started = performance.now();
    const arrivedMs = started;
    try {
      events = this.#client.receive(new Uint8Array(data), nowUs());
      const spentUs = (performance.now() - started) * 1000;
      const counters = this.#counters;
      counters.messages += 1;
      counters.bytes += data.byteLength;
      counters.receiveUs += spentUs;
      counters.receiveMaxUs = Math.max(counters.receiveMaxUs, spentUs);
    } catch (error) {
      this.#dropped(`Tether sent something this page does not understand (${errorMessage(error)}).`);
      return;
    }
    this.#flush();
    for (const event of events) {
      if (event.type === 'videoFrame' && streamLatency?.tracks(event.streamId)) {
        streamLatency.received(event.streamId, event.captureTimeUs, arrivedMs, this.hostTimeToPageMs(event.captureTimeUs));
      }
      if (bench && event.type === 'videoFrame') {
        bench.frameReceived(event.captureTimeUs, event.data.byteLength, event.keyframe, arrivedMs);
      } else if (bench && event.type === 'foldableModelFrame') {
        bench.modelFrameReceived(
          event.sequence, event.shellPng.byteLength, event.streamId, event.settled, data.byteLength,
          arrivedMs, event.activeDisplay, event.hingeAngle, event.presentationUs,
        );
      }
      this.#handle(event);
      if (socket !== this.#socket) return;
    }
  }

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  #handle(event: any): void {
    if (this.#resuming && (event.type === 'deviceSessions' || event.type === 'sessionLinks')) {
      this.#resuming.reports.set(event.type, event);
      return;
    }
    switch (event.type) {
      case 'videoFrame': {
        const receive = this.#video.get(event.streamId);
        if (!receive) bench?.frameDropped(event.captureTimeUs, 'streamReplaced');
        else {
          try { receive(event); } catch (error) { console.error(error); }
        }
        break;
      }
      case 'paired':
        this.#credentials.rememberHost(event, this.config?.storageKey);
        break;
      case 'established': {
        this.#fallbackCode = null;
        this.#credentials.renameHost(this.config?.storageKey ?? event.hostId, event.hostName);
        const ready = () => {
          clearTimeout(this.#handshakeTimer);
          this.#established = true;
          this.protocolVersion = event.version ?? 1;
          this.#receivedPongs = 0;
          this.#missedPongs = 0;
          this.#connectedBefore = true;
          this.#unansweredSince = undefined;
          this.#unstableSessions += 1;
          this.#setState('connected', { message: `Connected to ${event.hostName}`, hostName: event.hostName });
          this.send({ type: 'subscribeDevices' });
          this.#startTicking();
          this.#emit('established', { ...event, storageKey: this.config?.storageKey ?? event.hostId });
        };
        if (!this.resumeTarget) ready();
        else if (this.resumeTarget === 'invalid' || !(event.version >= 13)) {
          this.#teardown();
          this.#setState('failed', { message: 'This Mac cannot resume this session safely. Open Devices and choose the device again.' });
        } else {
          this.#mode = null;
          this.#resuming = { ready, reports: new Map() };
          this.#client?.send({ type: 'resumeSession', requestId: 0, ...this.resumeTarget });
          this.#flush();
        }
        break;
      }
      case 'rejected':
        this.#rejected(event);
        break;
      case 'reply': {
        if (this.#resuming && event.requestId === 0) {
          const pending = this.#resuming;
          this.#resuming = null;
          if (event.result?.type !== 'done') {
            this.#teardown();
            this.#setState('failed', {
              message: sessionEndedMessage(this.#connectedBefore), sessionEnded: true,
            });
            break;
          }
          pending.ready();
          for (const [type, report] of pending.reports) this.#emit(type, report);
          break;
        }
        const request = this.#requests.get(event.requestId);
        this.#requests.delete(event.requestId);
        const result = event.result as RemoteResult;
        if (result.type === 'streamStarted') {
          // Attach the owner before handling video from the same batch. A page, view or device
          // may have changed while the host prepared the stream.
          try {
            if (!request?.acceptStream?.(result.info)) {
              this.send({ type: 'stopStream', streamId: result.info.streamId });
            }
          } catch (error) {
            this.send({ type: 'stopStream', streamId: result.info.streamId });
            request?.reject(new Error(errorMessage(error)));
            break;
          }
        }
        if (!request) break;
        if (result.type === 'failed') {
          request.reject(new RemoteRequestError(result.code, result.message));
        } else {
          request.resolve(result);
        }
        break;
      }
      case 'goodbye':
        if (event.reason === 'revoked') {
          if (this.config) this.#credentials.forgetHost(this.config.storageKey);
          this.#teardown();
          this.#needsPairing(MESSAGES.revoked);
        } else if (event.reason === 'serverStopping') {
          this.#teardown();
          this.#scheduleRetry(MESSAGES.stopped);
        }
        break;
      case 'deviceAppearances':
        // The list they belong to follows at once and carries them to everyone who reads it.
        this.#appearances = new Map((event.devices as DeviceAppearance[])
          .map(({ deviceId, ...appearance }) => [deviceId, appearance]));
        break;
      case 'devices':
        this.#emit('devices', { ...event, devices: (event.devices as Device[])
          .map((device) => ({ ...device, ...this.#appearances.get(device.id) })) });
        break;
      case 'pong':
        this.#unansweredPings = 0;
        this.#missedPongs = 0;
        // A successful handshake followed by another immediate close must still back off.
        if (++this.#receivedPongs === 5) {
          this.#retries = 0;
          this.#unstableSessions = 0;
        }
        break;
      default:
        if (event.type === 'streamEnded') this.#streamDevices.delete(event.streamId);
        this.#emit(event.type, event);
    }
  }

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  #rejected(event: any): void {
    const pairing = this.#mode?.kind === 'pair';
    this.#teardown();
    switch (event.reason) {
      case 'versionMismatch': {
        const host = typeof event.minVersion === 'number' && typeof event.maxVersion === 'number'
          ? { min: event.minVersion, max: event.maxVersion }
          : this.config?.versions ?? { min: 1, max: 1 };
        const message = versionsMessage(this.#protocol.protocolVersion(), host, this.config?.fleetHub === true);
        this.#setState('failed', { message });
        return;
      }
      case 'notPaired':
      case 'authenticationFailed':
      case 'hostMismatch':
        if (!pairing) {
          if (this.config) this.#credentials.forgetHost(this.config.storageKey);
          if (this.#fallbackCode) {
            const code = this.#fallbackCode;
            this.#fallbackCode = null;
            void this.#begin(code);
            return;
          }
          this.#needsPairing(MESSAGES.forgotten);
          return;
        }
        this.#needsPairing(event.message);
        return;
      case 'wrongCode':
        this.#needsPairing(MESSAGES.wrongCode);
        return;
      case 'rateLimited':
        this.#needsPairing('Too many wrong codes. Wait a moment, then try again.', { retryAfterMs: event.retryAfterMs });
        return;
      case 'pairingNotOpen':
        this.#needsPairing(MESSAGES.pairingNotOpen);
        return;
      case 'pairingBusy':
        this.#needsPairing(MESSAGES.pairingBusy);
        return;
      default:
        if (pairing) {
          this.#needsPairing(sentence(event.message));
        } else {
          this.#scheduleRetry(sentence(event.message));
        }
    }
  }

  #dropped(reason: string): void {
    const pairing = this.#mode?.kind === 'pair' && !this.#established;
    const wasEstablished = this.#established;
    this.#teardown();
    if (pairing) {
      this.#needsPairing(`Pairing did not finish. ${reason}`);
    } else {
      this.#scheduleRetry(wasEstablished ? MESSAGES.lost : reason, wasEstablished);
    }
  }

  #scheduleRetry(message: string, reconnect = false): void {
    // Reopen a working session right away. If it keeps dropping, back off until it is stable.
    const delay = reconnect && this.#retries === 0 ? 0 : this.#retryDelay(reconnect);
    this.#retries += 1;
    this.#retryIn(delay, message);
  }

  #retryDelay(reconnect: boolean): number {
    const now = Date.now();
    this.#unansweredSince ??= now;
    // A host that answers and then loses each session is in trouble. The short waits are for one
    // that does not answer, so here the waits grow all the way, in view or not.
    const step = reconnect ? this.#unstableSessions - 1 : this.#retries;
    const delay = RETRY_DELAYS_MS[Math.max(0, Math.min(step, RETRY_DELAYS_MS.length - 1))];
    if (reconnect || globalThis.document?.visibilityState === 'hidden') return delay;
    const cap = now - this.#unansweredSince < LONG_OUTAGE_MS ? VISIBLE_RETRY_CAP_MS : LONG_OUTAGE_RETRY_CAP_MS;
    return Math.round(Math.min(delay, cap) * (1 + RETRY_JITTER * (2 * Math.random() - 1)));
  }

  /** Waits, saying until when, and then tries again. */
  #retryIn(delay: number, message: string): void {
    clearTimeout(this.#retryTimer);
    const attempt = this.#attempt;
    this.#setState('waiting', { message, retryAt: Date.now() + delay });
    this.#retryTimer = setTimeout(() => {
      if (attempt === this.#attempt) void this.#begin(null);
    }, delay);
  }

  #teardown(): void {
    this.#screen?.close();
    this.#screen = undefined;
    this.#configRequest?.abort();
    this.#configRequest = null;
    clearTimeout(this.#handshakeTimer);
    clearTimeout(this.#tickTimer);
    clearTimeout(this.#retryTimer);
    const socket = this.#socket;
    this.#socket = null;
    if (socket) {
      socket.onopen = socket.onmessage = socket.onclose = null;
      if (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING) {
        socket.close(1000);
      }
    }
    this.#client?.free();
    this.#client = null;
    this.#resuming = null;
    this.#mode = null;
    const requests = [...this.#requests.values()];
    this.#requests.clear();
    this.#video.clear();
    this.#streamDevices.clear();
    this.#appearances.clear();
    for (const request of requests) request.reject(new Error(MESSAGES.lost));
    if (this.#established) {
      this.#established = false;
      this.protocolVersion = 0;
      this.#emit('disconnected', {});
    }
  }

  /** Pings sent since the host last answered one, counted at the pace of one a second. */
  unansweredPings(): number {
    return this.#unansweredPings;
  }

  #startTicking(): void {
    let tick = 0;
    this.#unansweredPings = 0;
    let previous = performance.now();
    const run = () => {
      if (!this.#established || !this.#client) return;
      const now = performance.now();
      if (document.visibilityState === 'hidden' || now - previous > 2500) {
        this.#missedPongs = 0;
        this.#silentVideoProbes = 0;
      } else if (tick >= 5) {
        // Allow the usual grace period for slow networks and host operations.
        // Any incoming data breaks the shorter run of unanswered probes.
        const watching = this.#video.size > 0 && this.#requests.size === 0 && this.#receivedPongs >= 5
          && (this.roundTripMs() ?? Infinity) < 100;
        if (!watching) this.#silentVideoProbes = 0;
        if (this.#missedPongs >= MISSED_PONG_LIMIT || this.#silentVideoProbes >= SILENT_VIDEO_LIMIT) {
          this.#dropped(MESSAGES.lost);
          return;
        }
        this.#missedPongs += 1;
        if (watching) this.#silentVideoProbes += 1;
      }
      previous = now;
      try {
        this.#client.ping(nowUs());
        // The first few go close together to set the clock, faster than a far host answers.
        if (tick >= 5) this.#unansweredPings += 1;
        if (tick >= 5) this.#client.sendFeedback();
        this.#flush();
      } catch (error) {
        console.warn('ping failed', error);
        this.#dropped(MESSAGES.lost);
        return;
      }
      tick += 1;
      this.#tickTimer = setTimeout(run, tick < 5 ? 100 : 1000);
    };
    this.#tickTimer = setTimeout(run, 100);
  }

  // MARK: Messages

  sendMicrophonePacket(microphoneId: number, data: Uint8Array): boolean {
    if (!this.#established || !this.#client || this.#socket?.readyState !== WebSocket.OPEN
      || this.protocolVersion < 12 || data.byteLength !== 1920) return false;
    if (this.#socket.bufferedAmount > 8192) return true;
    this.#client.send({ type: 'microphonePacket', microphoneId, data });
    this.#flush();
    return true;
  }

  send(message: unknown): boolean {
    if (this.#screen) return this.#screen.send(message);
    if (!this.#established || !this.#client) return false;
    const { type, deviceId, touches, streamId } = message as {
      type?: string; deviceId?: string; touches?: { phase: string }[]; streamId?: number;
    };
    const touch = type === 'touches' || type === 'foldableTouches';
    if (this.sessionAccess && (touch || type === 'button' || type === 'text' || type === 'key')) {
      const target = type === 'foldableTouches' ? streamId !== undefined && this.#streamDevices.get(streamId) : deviceId;
      const continuation = touch && (!touches?.length || touches.some(touch => touch.phase !== 'began'));
      if (!target || !this.sessionAccess.maySendInput(target, continuation)) return false;
    }
    if (type === 'stopStream' && streamId !== undefined) this.#streamDevices.delete(streamId);
    this.#client.send(message);
    this.#flush();
    if (type === 'stopStream') this.#emit('streamStopped', message);
    if (this.#listeners.get('flowInput')?.length) {
      const input = flowInput(message);
      if (input) this.#emit('flowInput', input);
    }
    return true;
  }

  request(build: (requestId: number) => object): Promise<RemoteResult> {
    return this.#request(build);
  }

  #request(build: (requestId: number) => object, acceptStream?: PendingRequest['acceptStream']): Promise<RemoteResult> {
    if (this.#booking !== undefined) return Promise.reject(new Error('This action is unavailable on a booked emulator.'));
    if (!this.#established) return Promise.reject(new Error('Not connected to Tether.'));
    const id = this.#nextRequestId;
    this.#nextRequestId = this.#nextRequestId >= 0xFFFF_FFFF ? 1 : this.#nextRequestId + 1;
    const message = build(id);
    const { type, deviceId, tool } = message as { type?: string; deviceId?: string; tool?: string };
    const textTool = type === 'callTool'
      && ['type_text', 'paste_text', 'get_pasteboard', 'copy_selection', 'open_url'].includes(tool ?? '');
    const control = textTool && deviceId ? this.sessionAccess?.controlKey(deviceId) : undefined;
    if (control === null) return Promise.reject(new Error('Open this device again to use this tool.'));
    if (deviceId && this.sessionAccess && type === 'callTool'
        && (this.sessionAccess.ending.getSnapshot().has(deviceId)
          || (['describe_simulator', 'list_reviews', 'describe_ui'].includes(tool ?? '')
            && !this.sessionAccess.controlKey(deviceId)))) {
      return Promise.reject(new Error('Open this device again to inspect it.'));
    }
    return new Promise((resolve, reject) => {
      // A late tool reply belongs to the requesting hold, even when the
      // replacement uses the same device and start time.
      const finish = control && deviceId ? (result: RemoteResult) => {
        if (this.sessionAccess?.controlKey(deviceId) === control) resolve(result);
        else reject(new Error('Open this device again to use this tool.'));
      } : resolve;
      this.#requests.set(id, { resolve: finish, reject, acceptStream });
      try {
        this.send(message);
      } catch (error) {
        this.#requests.delete(id);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  // MARK: Streams

  async startStream(
    options: { deviceId: string; maxFps: number; maxLongSide: number; codecs: VideoCodec[]; previewOnly?: boolean },
    signal: AbortSignal,
    accept: (info: StreamInfo) => boolean,
    foreground = false,
    returning = false,
  ): Promise<void> {
    if (this.#booking !== undefined) {
      if (!this.#screen || options.previewOnly) throw new Error('Open the emulator from My bookings.');
      if (!signal.aborted) this.#screen.listen(options.deviceId, accept);
      return;
    }
    const attempt = this.#attempt;
    // A new single-device view need not wait for a slow start on another device.
    // Allow one such overlap. Never race a replacement on the same device or let
    // rapid clicks build up unlimited abandoned captures. Grid pages drain as a group.
    // A device that returns to view shows an old picture or none until its stream starts, so it waits
    // only for its own abandoned start, and for a place among those the host works on at once.
    while (!signal.aborted) {
      if (returning) {
        const starts = [...this.#streamStarts];
        const own = starts.filter(([owner, start]) => owner.aborted && start.deviceId === options.deviceId);
        if (!own.length && starts.length < MAX_PENDING_STARTS) break;
        await Promise.race((own.length ? own : starts).map(([, start]) => start.reply)).catch(() => {});
        continue;
      }
      const abandoned = [...this.#streamStarts].filter(([owner]) => owner.aborted);
      if (!abandoned.length || (foreground && abandoned.length === 1 && abandoned[0][1].deviceId !== options.deviceId)) break;
      const pending = abandoned.map(([, start]) => start.reply);
      if (foreground) await Promise.race(pending).catch(() => {});
      else await Promise.allSettled(pending);
    }
    if (signal.aborted) return;
    // Permission can change while another picture finishes starting. A
    // managed opening may now be a preview or may have ended altogether.
    const intent = this.sessionAccess?.view(options.deviceId);
    if (attempt !== this.#attempt || intent === 'idle' || this.sessionAccess?.isTakingOver(options.deviceId)) {
      throw new Error('Open this device again to show its screen.');
    }
    if (intent === 'preview') options = { ...options, previewOnly: true };
    const reply = this.#request(
      (requestId) => ({ type: 'startStream', requestId, ...options }),
      (info) => {
        if (signal.aborted) return false;
        this.#streamDevices.set(info.streamId, options.deviceId);
        return accept(info);
      },
    );
    this.#streamStarts.set(signal, { deviceId: options.deviceId, reply });
    try {
      const result = await reply;
      if (result.type !== 'streamStarted') throw new Error('Tether sent no video stream.');
    } finally {
      this.#streamStarts.delete(signal);
    }
  }

  frameDisplayed(streamId: number, captureTimeUs: number, sizeBytes: number): void {
    this.#client?.frameDisplayed(streamId, captureTimeUs, sizeBytes, nowUs());
  }

  frameDropped(streamId: number, sizeBytes: number): void {
    if (!this.#established || !this.#client) return;
    if (this.#client.frameDropped(streamId, sizeBytes)) bench?.keyframeRequested();
    this.#flush();
  }

  framesDiscarded(streamId: number, count: number, sizeBytes: number): void {
    this.#client?.framesDiscarded(streamId, count, sizeBytes);
  }

  /**
   * A decoded frame passed over at the display's refresh for a newer one: it leaves the backlog,
   * but it is not a drop and asks for no keyframe.
   */
  frameSkipped(streamId: number, sizeBytes: number): void {
    this.#client?.frameSkipped(streamId, sizeBytes);
  }

  statistics(streamId: number): StreamStatistics | undefined {
    return this.#client?.statistics(streamId, nowUs());
  }

  roundTripMs(): number | undefined {
    return this.#client?.roundTripMs();
  }

  takeCounters(): ConnectionCounters {
    const counters = this.#counters;
    this.#counters = { messages: 0, bytes: 0, receiveUs: 0, receiveMaxUs: 0 };
    return counters;
  }
}

function sentence(text: unknown): string {
  const trimmed = String(text ?? '').trim();
  if (!trimmed) return '';
  const capitalised = trimmed[0].toUpperCase() + trimmed.slice(1);
  return /[.!?]$/.test(capitalised) ? capitalised : `${capitalised}.`;
}
