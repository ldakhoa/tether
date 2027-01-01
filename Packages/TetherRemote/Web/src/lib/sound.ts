// The device's sound in the page (protocol version 11), without the DOM: what the speaker button
// says in each state, which device the page asks to hear, and when each piece of sound plays.
//
// The page asks the host for nothing until it says `listen`. Its first `listen` names no device:
// the host then reports what the page could hear of each running device (`deviceSound`) and sends
// no sound. Only once the person has turned the sound on, and the browser lets the page play it
// (after a click), does the page name the one device it wants to hear: the selected one. On a host
// that keeps device sessions only the person holding a device hears it.
//
// Sound comes as Opus packets of 20 ms stamped with the host's clock, as video frames are. The page
// keeps a short buffer: a packet plays right after the one before it, starting `TARGET_LEAD_MS`
// ahead of now. A packet that took much longer on its way than the quickest recent one is dropped
// as late, unless a whole second has come late in a row, which is a slower route and not a stall;
// when more than `MOST_LEAD_MS` is waiting, packets are dropped until less is, so the
// sound catches up instead of drifting behind the picture; when nothing is left to play, the next
// packet starts the buffer again.

import { isLinuxHost } from './host.ts';
import type { Connection } from './connection.ts';
import { LiveStore } from './liveStore.ts';
import type { Device } from '../types.ts';
import type { SessionEndedMessage, SessionsSnapshot } from './sessions.ts';

export const SOUND_PROTOCOL_VERSION = 11;
export const SOUND_STORAGE_KEY = 'tether.sound';

/** How far ahead of now the first packet after a start or a gap is played. */
export const TARGET_LEAD_MS = 60;
/** The most sound waiting to play; beyond it, packets are dropped to catch up. */
export const MOST_LEAD_MS = 160;
/** How much longer than the quickest recent packet a packet may take on its way before it is dropped. */
export const LATE_MS = 100;
/** Below this much waiting, the buffer is considered empty and starts again. */
const LEAST_LEAD_MS = 5;
/** How fast the quickest recent journey is forgotten, in milliseconds a second. */
const QUICKEST_FORGETS_MS_PER_SECOND = 1;
/** After this much sound in a row was late, the journey it took becomes the usual one. */
const LONGEST_LATE_RUN_S = 1;

export type SoundStatus =
  | { kind: 'available' }
  | { kind: 'playing'; codec: string; sampleRate: number; channels: number }
  | { kind: 'unavailable'; reason: string }
  | { kind: 'heldByOther' }
  | { kind: 'permissionMissing'; reason: string };

/** The host's `deviceSound` event. */
export interface DeviceSoundMessage {
  enabled: boolean;
  devices: { deviceId: string; status: SoundStatus }[];
}

/** The host's `soundPacket` event: one Opus packet. */
export interface SoundPacketMessage {
  deviceId: string;
  sequence: number;
  /** The host's clock, in microseconds. */
  captureTimeUs: number;
  frames: number;
  data: Uint8Array<ArrayBuffer>;
}

/** What the host last said about sound. */
export interface SoundReport {
  enabled: boolean;
  byDevice: ReadonlyMap<string, SoundStatus>;
}

export function soundReport(message: DeviceSoundMessage): SoundReport {
  return {
    enabled: message.enabled,
    byDevice: new Map(message.devices.map(({ deviceId, status }) => [deviceId, status])),
  };
}

/** Something like `localStorage`; reading or writing it may throw. */
export interface SoundStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function storage(): SoundStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** Whether the person turned the sound on in this browser; off until they do. */
export function readSoundPreference(store: SoundStorage | null = storage()): boolean {
  try {
    return store?.getItem(SOUND_STORAGE_KEY) === 'on';
  } catch {
    return false;
  }
}

export function writeSoundPreference(on: boolean, store: SoundStorage | null = storage()): void {
  try {
    store?.setItem(SOUND_STORAGE_KEY, on ? 'on' : 'off');
  } catch {
    // A browser that keeps nothing asks again next time.
  }
}

// MARK: - The speaker button

export type SpeakerState =
  | 'oldHost'
  | 'hostOff'
  | 'unavailable'
  | 'heldByOther'
  | 'permissionMissing'
  | 'noDecoder'
  | 'off'
  | 'needsClick'
  | 'starting'
  | 'on';

export type SpeakerIcon = 'speaker' | 'speaker-waiting' | 'speaker-off';

export interface SpeakerControl {
  state: SpeakerState;
  /** The button's name: what a click does. */
  label: string;
  /** The state in a sentence, for the tooltip and for screen readers. */
  description: string;
  icon: SpeakerIcon;
  /** The sound is on. */
  pressed: boolean;
  /** Why a click can turn nothing on; null when it can. */
  unavailable: string | null;
}

export interface SpeakerInput {
  /** The device the page would play, the selected one; null when none is selected. */
  device: Pick<Device, 'id' | 'name' | 'state'> | null;
  /** The protocol version the connection speaks; 0 before it is established. */
  version: number;
  /** What the host last said; null until it has. */
  report: SoundReport | null;
  /** The person turned the sound on in this browser. */
  wanted: boolean;
  /** The browser lets the page play sound: the person has clicked since the page loaded. */
  unlocked: boolean;
  /** The browser has an Opus decoder. */
  decoder: boolean;
  /** The page shows more than one device, of which only the selected one plays. */
  several: boolean;
  /** Synchronous control/listening eligibility for the device; true when omitted. */
  eligible?: boolean;
}

export const SPEAKER_WORDS = {
  oldHost: 'This host’s Tether is too old to send sound. Update it to hear its devices.',
  get hostOff() {
    return isLinuxHost() ? 'Tether on Linux sends no sound.'
      : 'This host sends no sound. Whoever runs it can turn on Let Browsers Hear Devices in Tether’s Remote settings, or start tether serve with --device-sound.';
  },
  noDecoder: 'This browser cannot play the device’s sound: it has no Opus decoder (WebCodecs, on an https or localhost page).',
  needsClick: 'Sound is on and starts with your next click on the page: browsers play nothing before one.',
  heldByOther: (name: string) => `Only the person using ${name} hears it.`,
  off: (name: string) => `Sound is off. Turn it on to hear ${name}.`,
  starting: (name: string) => `Sound is on: waiting for ${name}’s sound.`,
  on: (name: string) => `Sound is on: you hear ${name}.`,
  onlySelected: 'Only the selected device plays.',
} as const;

const UNAVAILABLE_LABEL = 'Sound Unavailable';

function unavailable(state: SpeakerState, reason: string): SpeakerControl {
  return { state, label: UNAVAILABLE_LABEL, description: reason, icon: 'speaker-off', pressed: false, unavailable: reason };
}

/** The speaker button for the selected device, or null when there is no device to hear. */
export function speakerControl(input: SpeakerInput): SpeakerControl | null {
  const { device, version, report, wanted, unlocked, decoder, several, eligible = true } = input;
  if (!device || device.state !== 'booted' || version === 0) return null;
  if (version < SOUND_PROTOCOL_VERSION) return unavailable('oldHost', SPEAKER_WORDS.oldHost);
  if (report && !report.enabled) return unavailable('hostOff', SPEAKER_WORDS.hostOff);
  const status = report?.byDevice.get(device.id);
  if (status?.kind === 'unavailable') return unavailable('unavailable', status.reason);
  if (status?.kind === 'heldByOther') return unavailable('heldByOther', SPEAKER_WORDS.heldByOther(device.name));
  if (!decoder) return unavailable('noDecoder', SPEAKER_WORDS.noDecoder);
  if (status?.kind === 'permissionMissing') {
    // A click asks the host again, as the sentence says.
    return {
      state: 'permissionMissing',
      label: 'Try Sound Again',
      description: status.reason,
      icon: 'speaker-off',
      pressed: false,
      unavailable: null,
    };
  }
  if (!wanted) {
    return { state: 'off', label: 'Turn Sound On', description: SPEAKER_WORDS.off(device.name), icon: 'speaker-off', pressed: false, unavailable: null };
  }
  if (!unlocked) {
    return { state: 'needsClick', label: 'Start Sound', description: SPEAKER_WORDS.needsClick, icon: 'speaker-waiting', pressed: true, unavailable: null };
  }
  const playing = eligible && status?.kind === 'playing';
  const sentence = playing ? SPEAKER_WORDS.on(device.name) : SPEAKER_WORDS.starting(device.name);
  return {
    state: playing ? 'on' : 'starting',
    label: 'Turn Sound Off',
    description: several ? `${sentence} ${SPEAKER_WORDS.onlySelected}` : sentence,
    icon: playing ? 'speaker' : 'speaker-waiting',
    pressed: true,
    unavailable: null,
  };
}

/** What a click on the speaker does. */
export type SpeakerAction = 'turnOn' | 'turnOff' | 'start' | 'retry' | 'explain';

export function speakerAction(control: SpeakerControl): SpeakerAction {
  switch (control.state) {
    case 'off': return 'turnOn';
    case 'on':
    case 'starting': return 'turnOff';
    case 'needsClick': return 'start';
    case 'permissionMissing': return 'retry';
    default: return 'explain';
  }
}

// MARK: - What the page asks to hear

export interface ListenInput {
  device: Pick<Device, 'id' | 'state'> | null;
  report: SoundReport | null;
  sessions?: SessionsSnapshot;
  retryPermission?: boolean;
  wanted: boolean;
  unlocked: boolean;
  /** Synchronous session eligibility for `device` (not ending, ended, waiting, or taking over). */
  eligible?: boolean;
}

/**
 * The device the page asks to hear, or null for none. The page keeps listening while its tab is
 * hidden and plays nothing then: were it to stop, a simulator would start playing on the host's
 * speakers each time the person switched tabs.
 */
export function listenTarget({ device, report, sessions, retryPermission, wanted, unlocked, eligible = true }: ListenInput): string | null {
  if (!wanted || !unlocked || !eligible || !device || device.state !== 'booted' || !report?.enabled) return null;
  const session = sessions?.byDevice.get(device.id);
  if (sessions?.kept && (session?.holder.kind !== 'you' || session.waitingUntilMs !== undefined)) return null;
  const status = report.byDevice.get(device.id);
  if (retryPermission && status?.kind === 'permissionMissing') return device.id;
  return status?.kind === 'available' || status?.kind === 'playing' ? device.id : null;
}

export type ListenMessage = { type: 'listen'; deviceId?: string };

/**
 * Sends `listen` when what the page asks to hear changes, and once after each connection so the
 * host reports what can be heard. Nothing is sent to a host older than version 11.
 */
export class ListenSender {
  #send: (message: ListenMessage) => boolean;
  #version: () => number;
  #wanted: string | null = null;
  /** What the host was last told; undefined before anything was sent on this connection. */
  #sent: string | null | undefined = undefined;

  constructor(send: (message: ListenMessage) => boolean, version: () => number) {
    this.#send = send;
    this.#version = version;
  }

  set(deviceId: string | null): void {
    this.#wanted = deviceId;
    this.#flush();
  }

  /** The connection was established again: the host knows nothing of this page yet. */
  established(): void {
    this.#wanted = null;
    this.#sent = undefined;
    this.#flush();
  }

  reported(previous: SoundReport | null, next: SoundReport): void {
    if (this.#wanted && previous?.byDevice.get(this.#wanted)?.kind === 'playing'
      && next.byDevice.get(this.#wanted)?.kind === 'available') {
      this.#wanted = null;
      this.#sent = undefined;
    }
  }

  get target(): string | null {
    return this.#wanted;
  }

  #flush(): void {
    if (this.#version() < SOUND_PROTOCOL_VERSION) return;
    const deviceId = this.#wanted;
    if (this.#sent === deviceId) return;
    const message: ListenMessage = deviceId ? { type: 'listen', deviceId } : { type: 'listen' };
    if (this.#send(message)) this.#sent = deviceId;
  }
}

export type SoundLink = Pick<Connection, 'on' | 'send' | 'protocolVersion' | 'hostTimeToPageMs'>;

/** Session state checked synchronously before passive or unlocked sound requests. */
export interface SoundSessions {
  readonly book: Pick<LiveStore<SessionsSnapshot>, 'subscribe' | 'getSnapshot'>;
  readonly ending: Pick<LiveStore<ReadonlySet<string>>, 'subscribe' | 'getSnapshot'>;
  readonly endedHere: Pick<LiveStore<ReadonlySet<string>>, 'subscribe' | 'getSnapshot'>;
  readonly endedStreams: Pick<LiveStore<ReadonlyMap<string, string>>, 'subscribe' | 'getSnapshot'>;
  readonly takingOver: Pick<LiveStore<ReadonlySet<string>>, 'subscribe' | 'getSnapshot'>;
  controlKey(deviceId: string): string | null;
}

export interface SoundPlayback {
  readonly unlocked: boolean;
  unlock(): void;
  setHidden(hidden: boolean): void;
  play(packet: SoundPacketMessage, ageMs: number | undefined): void;
  stop(): void;
  close(): void;
}

export interface PageSoundOptions {
  sessions: SoundSessions;
  createPlayer: (onUnlocked: () => void) => SoundPlayback;
  storage?: SoundStorage | null;
  document?: Pick<Document, 'hidden' | 'addEventListener' | 'removeEventListener'> | null;
  window?: Pick<Window, 'addEventListener' | 'removeEventListener'> | null;
}

/**
 * The page's one sound coordinator: tracks host sound status, browser preference and unlock state,
 * and checks synchronous session control eligibility on every retarget, unlock and packet so sound
 * never passively acquires a device while ending or after losing control.
 */
export class PageSound {
  readonly report = new LiveStore<SoundReport | null>(null);
  readonly wanted: LiveStore<boolean>;
  readonly unlocked = new LiveStore<boolean>(false);
  readonly version = new LiveStore<number>(0);
  readonly target = new LiveStore<string | null>(null);
  readonly eligible = new LiveStore<boolean>(false);
  readonly player: SoundPlayback;
  #sessions: SoundSessions;
  #storage: SoundStorage | null | undefined;
  #document: Pick<Document, 'hidden' | 'addEventListener' | 'removeEventListener'> | null | undefined;
  #window: Pick<Window, 'addEventListener' | 'removeEventListener'> | null | undefined;
  #sender: ListenSender | null = null;
  #device: Pick<Device, 'id' | 'state'> | null = null;
  #retryDevice: string | null = null;
  // Blocks passive re-listening if `sessionEnded` arrives before `deviceSessions` clears the old hold.
  #endedControlKey = new Map<string, string>();

  constructor(options: PageSoundOptions) {
    this.#sessions = options.sessions;
    this.#storage = options.storage;
    this.#document = options.document;
    this.#window = options.window;
    this.wanted = new LiveStore<boolean>(readSoundPreference(options.storage));
    this.player = options.createPlayer(() => {
      this.unlocked.set(this.player.unlocked);
      this.#retarget();
    });
  }

  /** Whether this page synchronously holds active listening eligibility for `deviceId`. */
  isEligible(deviceId: string): boolean {
    if (!this.#sender) return false;
    const key = this.#sessions.controlKey(deviceId);
    return key !== null && key !== this.#endedControlKey.get(deviceId);
  }

  /** Follows the connection's sound messages; returns what stops following them. */
  attach(connection: SoundLink): () => void {
    const sender = new ListenSender((message) => connection.send(message), () => connection.protocolVersion);
    this.#sender = sender;
    const forget = () => {
      this.#retryDevice = null;
      this.#endedControlKey.clear();
      this.report.set(null);
      this.player.stop();
    };
    const retarget = () => this.#retarget();
    const offs = [
      this.#sessions.book.subscribe(retarget),
      this.#sessions.ending.subscribe(retarget),
      this.#sessions.endedHere.subscribe(retarget),
      this.#sessions.endedStreams.subscribe(retarget),
      this.#sessions.takingOver.subscribe(retarget),
      connection.on('established', () => {
        forget();
        this.version.set(connection.protocolVersion);
        sender.established();
        this.#retarget();
      }),
      connection.on('devices', retarget),
      connection.on('deviceSound', (message: DeviceSoundMessage) => {
        this.#retryDevice = null;
        const report = soundReport(message);
        sender.reported(this.report.getSnapshot(), report);
        this.report.set(report);
        this.#retarget();
      }),
      connection.on('soundPacket', (packet: SoundPacketMessage) => {
        const report = this.report.getSnapshot();
        if (!this.isEligible(packet.deviceId)) {
          if (sender.target === packet.deviceId) this.#retarget();
          return;
        }
        if (packet.deviceId !== sender.target || !report?.enabled || report.byDevice.get(packet.deviceId)?.kind !== 'playing') return;
        const capturedAt = connection.hostTimeToPageMs(packet.captureTimeUs);
        this.player.play(packet, capturedAt === undefined ? undefined : performance.now() - capturedAt);
      }),
      connection.on('sessionEnded', (ended: SessionEndedMessage) => {
        const key = this.#sessions.controlKey(ended.deviceId);
        if (key !== null) this.#endedControlKey.set(ended.deviceId, key);
        if (this.#retryDevice === ended.deviceId) this.#retryDevice = null;
        this.#retarget();
      }),
      connection.on('disconnected', () => {
        forget();
        this.version.set(0);
        sender.set(null);
        this.target.set(null);
        this.eligible.set(false);
      }),
    ];
    const doc = this.#document === undefined ? (typeof document === 'undefined' ? null : document) : this.#document;
    const win = this.#window === undefined ? (typeof window === 'undefined' ? null : window) : this.#window;
    const visibility = () => this.player.setHidden(Boolean(doc?.hidden));
    // Browsers start no sound before a click: the first click or key press anywhere on the page
    // starts sound that was left on. Eligibility is rechecked synchronously when unlock fires.
    const gesture = () => {
      if (this.report.getSnapshot()?.enabled && this.wanted.getSnapshot() && !this.player.unlocked) this.player.unlock();
    };
    doc?.addEventListener('visibilitychange', visibility);
    win?.addEventListener('pointerdown', gesture, true);
    win?.addEventListener('keydown', gesture, true);
    visibility();
    return () => {
      for (const off of offs) off();
      doc?.removeEventListener('visibilitychange', visibility);
      win?.removeEventListener('pointerdown', gesture, true);
      win?.removeEventListener('keydown', gesture, true);
      sender.set(null);
      if (this.#sender === sender) {
        this.#sender = null;
        this.#retryDevice = null;
        this.#endedControlKey.clear();
        this.report.set(null);
        this.version.set(0);
        this.target.set(null);
        this.eligible.set(false);
        this.player.close();
        this.unlocked.set(false);
      }
    };
  }

  /** The device the page would play: the selected one. */
  setDevice(device: Pick<Device, 'id' | 'state'> | null): void {
    if (device?.id !== this.#device?.id || device?.state !== 'booted') this.#retryDevice = null;
    this.#device = device;
    this.#retarget();
  }

  /** A click on the speaker; `say` tells the person why nothing changed. */
  click(control: SpeakerControl, say: (message: string) => void): void {
    switch (speakerAction(control)) {
      case 'turnOn':
      case 'start':
        this.#setWanted(true);
        this.player.unlock();
        break;
      case 'turnOff':
        this.#setWanted(false);
        break;
      case 'retry':
        this.#retryDevice = this.#device && this.isEligible(this.#device.id) ? this.#device.id : null;
        this.#setWanted(true);
        this.player.unlock();
        break;
      case 'explain':
        say(control.description);
        break;
    }
  }

  #setWanted(on: boolean): void {
    writeSoundPreference(on, this.#storage);
    this.wanted.set(on);
    this.#retarget();
  }

  #retarget(): void {
    const sender = this.#sender;
    const device = this.#device;
    const eligible = sender !== null && device !== null && device.state === 'booted' && this.isEligible(device.id);
    this.eligible.set(eligible);
    if (!sender) {
      this.target.set(null);
      return;
    }
    if (this.#retryDevice && !this.isEligible(this.#retryDevice)) this.#retryDevice = null;
    const target = listenTarget({
      device,
      report: this.report.getSnapshot(),
      sessions: this.#sessions.book.getSnapshot(),
      retryPermission: this.#retryDevice === device?.id,
      wanted: this.wanted.getSnapshot(),
      unlocked: this.unlocked.getSnapshot(),
      eligible,
    });
    if (target !== sender.target) this.player.stop();
    sender.set(target);
    this.target.set(target);
  }
}

// MARK: - When each packet plays

export interface ScheduleCounts {
  played: number;
  /** Took too long on the way. */
  late: number;
  /** Dropped because too much was already waiting. */
  skipped: number;
  /** The buffer ran empty and started again. */
  restarts: number;
}

/**
 * When each packet plays, on the audio clock (seconds). Packets play one after another; the age
 * of a packet is how long ago the host captured it, on the page's clock, when that is known.
 */
export class SoundSchedule {
  #end = 0;
  #started = false;
  #quickest: number | null = null;
  #quickestAt = 0;
  #lateRun = 0;
  readonly counts: ScheduleCounts = { played: 0, late: 0, skipped: 0, restarts: 0 };

  /**
   * The audio-clock time at which a packet of `durationS` seconds that arrives at `now` (audio
   * clock, seconds) plays, or null to drop it. `ageMs` is how long ago it was captured, and
   * `pageMs` the page's clock at arrival.
   */
  place(durationS: number, now: number, ageMs?: number, pageMs = 0): number | null {
    if (ageMs !== undefined && Number.isFinite(ageMs)) {
      if (this.#quickest === null) {
        this.#quickest = ageMs;
      } else {
        // The quickest journey slowly forgets itself, so a change in the clocks' offset or the
        // route cannot leave every packet late for good.
        const forgotten = this.#quickest + Math.max(0, pageMs - this.#quickestAt) / 1000 * QUICKEST_FORGETS_MS_PER_SECOND;
        this.#quickest = Math.min(forgotten, ageMs);
      }
      this.#quickestAt = pageMs;
      if (ageMs - this.#quickest > LATE_MS) {
        this.#lateRun += durationS;
        if (this.#lateRun < LONGEST_LATE_RUN_S) {
          this.counts.late += 1;
          return null;
        }
        // Not a stall but a slower route, or a clock that moved: catch up from here.
        this.#quickest = ageMs;
      }
      this.#lateRun = 0;
    }
    if (!this.#started || this.#end < now + LEAST_LEAD_MS / 1000) {
      if (this.#started) this.counts.restarts += 1;
      this.#started = true;
      this.#end = now + TARGET_LEAD_MS / 1000;
    } else if (this.#end - now > MOST_LEAD_MS / 1000) {
      this.counts.skipped += 1;
      return null;
    }
    const at = this.#end;
    this.#end += durationS;
    this.counts.played += 1;
    return at;
  }

  /** How much sound waits to play at `now`, in milliseconds. */
  leadMs(now: number): number {
    return this.#started ? Math.max(0, (this.#end - now) * 1000) : 0;
  }

  /** Forgets what was scheduled: another device, a hidden tab, the sound turned off. */
  reset(): void {
    this.#end = 0;
    this.#started = false;
    this.#quickest = null;
    this.#lateRun = 0;
  }
}
