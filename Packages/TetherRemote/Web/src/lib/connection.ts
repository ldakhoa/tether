// One session with Tether: the WebSocket, the protocol client on top of it, requests and their
// replies, the ping and feedback timer, and reconnecting when the connection drops.

import { HANDSHAKE_TIMEOUT_MS, HostUnreachable, loadConfig, openSocket, writeBytes } from './transport.ts';
import type { HostConfig } from './transport.ts';
import type { SessionTarget } from './deviceLink.ts';
import { nowUs } from './protocol.ts';
import { bench } from './bench.ts';
import { streamLatency } from './streamLatency.ts';
import { flowInput } from './flowCapture.ts';
import type { Credentials, PairedHost } from './credentials.ts';
import type { ConnectionState, Protocol, RemoteResult, StreamInfo, StreamStatistics, VideoCodec, WasmClient } from '../types.ts';
import { errorMessage, RemoteRequestError } from '../types.ts';

/** Waits between attempts after a drop, longest last (repeated). */
const RETRY_DELAYS_MS = [1000, 2000, 4000, 8000, 15000, 30000];

const MESSAGES = {
  wrongCode: 'That code is not the one Tether shows. Check it and try again.',
  pairingNotOpen: 'Pairing is not open in Tether. In Settings ▸ Remote, click Pair a Device… and enter the code it shows.',
  pairingBusy: 'Another device is pairing with Tether right now. Try again in a moment.',
  forgotten: 'Tether no longer knows this browser. Pair it again with a new code from Settings ▸ Remote.',
  revoked: 'This browser was removed from Tether’s paired devices. Pair it again to reconnect.',
  lost: 'The connection to Tether was lost.',
  stopped: 'Remote control was turned off in Tether.',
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

type ConnectionMode =
  | { kind: 'pair'; code: string }
  | { kind: 'connect'; host: PairedHost };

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

export class Connection {
  #protocol: Protocol;
  #credentials: Credentials;
  #listeners = new Map<string, Listener[]>();
  #attempt = 0;
  #socket: WebSocket | null = null;
  #client: WasmClient | null = null;
  #mode: ConnectionMode | null = null;
  #fallbackCode: string | null = null;
  #requests = new Map<number, PendingRequest>();
  #streamStarts = new Map<AbortSignal, Promise<RemoteResult>>();
  #nextRequestId = 1;
  #handshakeTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #tickTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #unansweredPings = 0;
  #retryTimer: ReturnType<typeof setTimeout> | undefined = undefined;
  #retries = 0;
  #established = false;
  resumeTarget: SessionTarget | 'invalid' | null = null;
  #resuming: { ready: () => void; reports: Map<string, unknown> } | null = null;
  #counters: ConnectionCounters = { messages: 0, bytes: 0, receiveUs: 0, receiveMaxUs: 0 };

  config: HostConfig | null = null;
  protocolVersion = 0;
  state: ConnectionState = { name: 'connecting', message: 'Connecting to Tether…' };

  constructor(protocol: Protocol, credentials: Credentials) {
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
    this.#fallbackCode = pairingCode;
    void this.#begin(null);
  }

  pair(code: string): void {
    this.#fallbackCode = null;
    void this.#begin(this.#protocol.normalizeCode(code) ?? null);
  }

  retryNow(): void {
    if (this.state.name === 'waiting') void this.#begin(null);
  }

  leave(): void {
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

  async #begin(pairingCode: string | null): Promise<void> {
    this.#teardown();
    const attempt = ++this.#attempt;
    this.#setState(pairingCode ? 'pairing' : 'connecting', {
      message: pairingCode ? 'Pairing with Tether…' : 'Connecting to Tether…',
    });
    let config: HostConfig;
    try {
      config = await loadConfig();
    } catch (error) {
      if (attempt === this.#attempt) {
        this.#scheduleRetry(error instanceof TypeError
          ? 'Tether is not reachable. Is it running, with browser access on?'
          : error instanceof HostUnreachable ? sentence(error.message)
          : `Tether is not reachable. ${sentence(errorMessage(error))}`.trim());
      }
      return;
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
      this.#setState('failed', { message: this.resumeTarget === 'invalid' ? 'Invalid session link. Open Sessions in Fleet.'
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
      this.#setState('needsPairing', { message: '' });
    }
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
      this.#setState('needsPairing', { message: `This browser’s keys could not be used (${errorMessage(error)}). Pair again.` });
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
          this.#retries = 0;
          this.#setState('connected', { message: `Connected to ${event.hostName}`, hostName: event.hostName });
          this.send({ type: 'subscribeDevices' });
          this.#startTicking();
          this.#emit('established', { ...event, storageKey: this.config?.storageKey ?? event.hostId });
        };
        if (!this.resumeTarget) ready();
        else if (this.resumeTarget === 'invalid' || !(event.version >= 13)) {
          this.#teardown();
          this.#setState('failed', { message: 'This Mac cannot resume this session safely. Return to Fleet.' });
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
            this.#setState('failed', { message: 'This session has ended or is not yours. Open Sessions in Fleet.' });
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
          this.#setState('needsPairing', { message: MESSAGES.revoked });
        } else if (event.reason === 'serverStopping') {
          this.#teardown();
          this.#scheduleRetry(MESSAGES.stopped);
        }
        break;
      case 'pong':
        this.#unansweredPings = 0;
        break;
      default:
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
          this.#setState('needsPairing', { message: MESSAGES.forgotten });
          return;
        }
        this.#setState('needsPairing', { message: event.message });
        return;
      case 'wrongCode':
        this.#setState('needsPairing', { message: MESSAGES.wrongCode });
        return;
      case 'rateLimited':
        this.#setState('needsPairing', {
          message: 'Too many wrong codes. Wait a moment, then try again.',
          retryAfterMs: event.retryAfterMs,
        });
        return;
      case 'pairingNotOpen':
        this.#setState('needsPairing', { message: MESSAGES.pairingNotOpen });
        return;
      case 'pairingBusy':
        this.#setState('needsPairing', { message: MESSAGES.pairingBusy });
        return;
      default:
        if (pairing) {
          this.#setState('needsPairing', { message: sentence(event.message) });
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
      this.#setState('needsPairing', { message: `Pairing did not finish. ${reason}` });
    } else {
      this.#scheduleRetry(wasEstablished ? MESSAGES.lost : reason);
    }
  }

  #scheduleRetry(message: string): void {
    const delay = RETRY_DELAYS_MS[Math.min(this.#retries, RETRY_DELAYS_MS.length - 1)];
    this.#retries += 1;
    const attempt = this.#attempt;
    this.#setState('waiting', { message, retryAt: Date.now() + delay });
    this.#retryTimer = setTimeout(() => {
      if (attempt === this.#attempt) void this.#begin(null);
    }, delay);
  }

  #teardown(): void {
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
    const run = () => {
      if (!this.#established || !this.#client) return;
      try {
        this.#client.ping(nowUs());
        // The first few go close together to set the clock, faster than a far host answers.
        if (tick >= 5) this.#unansweredPings += 1;
        if (tick >= 5) this.#client.sendFeedback();
        this.#flush();
      } catch (error) {
        console.warn('ping failed', error);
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
    if (!this.#established || !this.#client) return false;
    this.#client.send(message);
    this.#flush();
    if ((message as { type?: string })?.type === 'stopStream') this.#emit('streamStopped', message);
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
    if (!this.#established) return Promise.reject(new Error('Not connected to Tether.'));
    const id = this.#nextRequestId;
    this.#nextRequestId = this.#nextRequestId >= 0xFFFF_FFFF ? 1 : this.#nextRequestId + 1;
    const message = build(id);
    return new Promise((resolve, reject) => {
      this.#requests.set(id, { resolve, reject, acceptStream });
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
    options: { deviceId: string; maxFps: number; maxLongSide: number; codecs: VideoCodec[] },
    signal: AbortSignal,
    accept: (info: StreamInfo) => boolean,
  ): Promise<void> {
    // A replacement page or view waits for any abandoned starts to get their stopStream.
    // Starts for the current page can all proceed together.
    while (!signal.aborted) {
      const abandoned = [...this.#streamStarts].filter(([owner]) => owner.aborted).map(([, reply]) => reply);
      if (!abandoned.length) break;
      await Promise.allSettled(abandoned);
    }
    if (signal.aborted) return;
    const reply = this.#request(
      (requestId) => ({ type: 'startStream', requestId, ...options }),
      (info) => !signal.aborted && accept(info),
    );
    this.#streamStarts.set(signal, reply);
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
