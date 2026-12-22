// One person per device, as the page sees it. A Mac joined to a fleet hub, or one started with
// `tether serve --device-sessions`, keeps each device for one holder at a time and tells the page
// (protocol version 10) who holds each one: the page's own person ("you"), someone else by the
// name everyone sees, or an agent, never by name. A device missing from the list is free.
//
// The page says which devices it shows (`showDevices`): a free one it shows becomes this
// person's, and one of theirs that no browser of theirs shows any more waits for them for the
// Mac's grace period. Someone else's device is not shown: the page says who has it and since
// when instead of its picture. A device an agent drives can be watched and taken over; one that
// waits for its person can be taken over once the asker confirms. Both require a version 14 offer.
//
// Everything here is plain data and sentences, so it runs under Node; `components/Sessions.tsx`
// draws it.

import { LiveStore } from './liveStore.ts';
import type { MirrorStatus } from '../types.ts';

/** Version 14 binds confirmation to the hold shown when the dialog opened. */
export const EXACT_TAKEOVER_VERSION = 14;
/** Both device declarations and streams support passive previews from version 15. */
export const PREVIEW_VERSION = 15;

/** Who holds a device, as the host says it to this person. */
export type SessionHolder =
  | { kind: 'you' }
  | { kind: 'person'; name: string }
  | { kind: 'agent'; name?: string };

/** One device's session as the host sends it. */
export interface DeviceSessionMessage {
  deviceId: string;
  holder: SessionHolder;
  /** When it started, in milliseconds since 1970 on the host's clock. */
  sinceMs: number;
  takeoverId?: string;
  /** While it waits for its person: milliseconds left when the host sent it. */
  waitingMsLeft?: number;
}

/** One device's session as the page keeps it. */
export interface HeldSession {
  holder: SessionHolder;
  sinceMs: number;
  takeoverId?: string;
  /** While it waits for its person: when it ends, on this page's clock. */
  waitingUntilMs?: number;
}

/** Why a session of this person's ended without them. */
export type SessionEndReason =
  | { kind: 'takenOver'; by: string }
  | { kind: 'expired' }
  | { kind: 'revoked' }
  | { kind: 'stopped' };

export interface SessionEndedMessage {
  deviceId: string;
  deviceName: string;
  reason: SessionEndReason;
  atMs: number;
}

export interface SessionsSnapshot {
  /** Whether the host keeps one person per device: it said who holds its devices at least once. */
  kept: boolean;
  byDevice: ReadonlyMap<string, HeldSession>;
}

const NOBODY: SessionsSnapshot = { kept: false, byDevice: new Map() };

function sameHolder(a: SessionHolder, b: SessionHolder): boolean {
  return a.kind === b.kind && (a.kind !== 'person' || a.name === (b as { name: string }).name);
}

/** A second's difference in a deadline is the same deadline: the host rounds to milliseconds sent. */
export function sameSession(a: HeldSession, b: HeldSession): boolean {
  if (!sameHolder(a.holder, b.holder) || a.sinceMs !== b.sinceMs || a.takeoverId !== b.takeoverId) return false;
  if (a.waitingUntilMs === undefined || b.waitingUntilMs === undefined) return a.waitingUntilMs === b.waitingUntilMs;
  return Math.abs(a.waitingUntilMs - b.waitingUntilMs) < 1000;
}

function sameSnapshot(a: SessionsSnapshot, b: SessionsSnapshot): boolean {
  if (a.kept !== b.kept || a.byDevice.size !== b.byDevice.size) return false;
  for (const [id, session] of a.byDevice) {
    const other = b.byDevice.get(id);
    if (!other || !sameSession(session, other)) return false;
  }
  return true;
}

/** Who holds each device, for the components that show it. */
export class SessionBook extends LiveStore<SessionsSnapshot> {
  constructor() {
    super(NOBODY, sameSnapshot);
  }

  /** The host's list, received at `nowMs` on this page's clock. */
  apply(sessions: readonly DeviceSessionMessage[], nowMs: number, protocolVersion = 0): void {
    const byDevice = new Map<string, HeldSession>();
    for (const session of sessions) {
      const { takeoverId } = session;
      const eligible = session.holder.kind === 'agent' ? session.waitingMsLeft === undefined
        : session.holder.kind === 'person' && (session.waitingMsLeft ?? 0) > 0;
      const exact = protocolVersion >= EXACT_TAKEOVER_VERSION && eligible && !byDevice.has(session.deviceId)
        && typeof takeoverId === 'string' && takeoverId.length > 0 && takeoverId.trim() === takeoverId;
      byDevice.set(session.deviceId, {
        ...(exact ? { takeoverId } : {}),
        holder: session.holder,
        sinceMs: session.sinceMs,
        ...(session.waitingMsLeft === undefined ? {} : { waitingUntilMs: nowMs + session.waitingMsLeft }),
      });
    }
    this.set({ kept: true, byDevice });
  }

  /** A host from before sessions, or another host: nobody holds anything. */
  clear(): void {
    this.set(NOBODY);
  }

  session(deviceId: string): HeldSession | undefined {
    return this.getSnapshot().byDevice.get(deviceId);
  }
}

/**
 * What this person may do with a device: `free` (nobody holds it, or the host keeps no sessions),
 * `yours`, `watch` (an agent drives it: its picture, no input) or `blocked` (someone else has it,
 * or keeps it while they are away).
 */
export type SessionAccess = 'free' | 'yours' | 'watch' | 'blocked';

export function sessionAccess(session: HeldSession | undefined): SessionAccess {
  if (!session) return 'free';
  switch (session.holder.kind) {
    case 'you': return 'yours';
    case 'agent': return 'watch';
    default: return 'blocked';
  }
}

/** A preview starts without a click, so it must never acquire a free device. */
export function mayPreview(session: HeldSession | undefined, managed: boolean): boolean {
  const access = sessionAccess(session);
  return access === 'yours' || access === 'watch' || (!managed && access === 'free');
}

/** Whether the page may stream the device: its own, a free one, or one an agent drives. */
export function mayShow(session: HeldSession | undefined): boolean {
  return sessionAccess(session) !== 'blocked';
}

/** What a page does next with the stream on one of its mirrors: start the device's, stop it, or leave it. */
export type StreamStep = 'start' | 'stop' | 'leave';

/**
 * Whether an ended stream stays ended: the host keeps one person per device (`kept`) and the
 * stream ended for a reason other than the connection dropping (`lost`): this person ended their
 * session, the host ended it (its time ran out, access was removed, an administrator ended it). The
 * session is over, so the page neither starts the device again nor names it to the host (which would
 * hand it over: see `shownDevices`) until the person chooses it again (Use Again, Try Again,
 * selecting the device, Start Mirroring, the canvas's retry). Nothing in between changes that: not
 * someone else using the device and freeing it, and not a connection that drops and comes back.
 *
 * A stream cut by the connection dropping is not over: within the grace period the host still
 * holds the device for this person, and the page starts it again by itself when the connection is
 * back. Neither is any stream on a host that keeps no sessions, which a page starts again whenever
 * it can, as it always did.
 */
export function endedStays({ kept, status, lost }: { kept: boolean; status: MirrorStatus; lost: boolean }): boolean {
  return kept && status === 'ended' && !lost;
}

/**
 * What to do with the mirror a page shows a device in, when the device, who holds it or the mirror
 * changes. The device is `wanted` (null: none is shown here); `streamable` says nothing but who
 * holds it stands in the way (it is running, the page is connected and the person has not stopped
 * the picture). The mirror is on `shown` in `status`; `lost` says its stream ended because the
 * connection dropped, and `kept` that the host keeps sessions (see `endedStays`).
 *
 * A stream that stays ended is left as it is, whatever else changes. A stream that ended while
 * someone else has the device is not stopped by their session starting either: stopping it would
 * make the mirror look new, and the page would start it again as soon as the device is free, which
 * takes the device for a tab nobody is using. It stays as it is, saying that it ended, until the
 * person chooses the device again.
 */
export function streamStep({ wanted, streamable, session, shown, status, lost, kept, takingOver = false }: {
  wanted: string | null;
  streamable: boolean;
  session: HeldSession | undefined;
  shown: string | null;
  status: MirrorStatus;
  lost: boolean;
  kept: boolean;
  takingOver?: boolean;
}): StreamStep {
  if (wanted !== null && shown === wanted && endedStays({ kept, status, lost })) return 'leave';
  if (wanted === null || !streamable) return shown === null ? 'leave' : 'stop';
  if (takingOver && (shown === null || shown === wanted)) return 'leave';
  if (!mayShow(session)) return shown === null || (shown === wanted && status === 'ended') ? 'leave' : 'stop';
  return shown === wanted ? 'leave' : 'start';
}

export interface TakeControlStreamStep {
  main: 'restart' | 'clearEnded' | 'leave';
  canvasId: string | null;
  /** Clears an orphaned `endedStreams` entry (e.g. Canvas spectator moved to Grid before `done`). */
  clearEndedStream: boolean;
}

/**
 * Which mirror to restart once Take Control is confirmed for `deviceId`: only the view that still
 * shows `deviceId` (its own canvas tile even when another tile is selected, or the single view
 * when `deviceId` is still selected). Hidden single-view mirrors left in an ended spectator state
 * are cleared without starting a hidden stream, and a Canvas spectator that moved to Grid before
 * confirmation clears only its own ended-stream marker so Grid retains and previews the device.
 */
export function takeControlStreamStep({
  deviceId,
  deviceState,
  gridActive,
  canvasActive,
  selectedId,
  stoppedMirrorId,
  cycling,
  mainMirror,
  hasCanvasEngine,
  endedStream = false,
}: {
  deviceId: string;
  deviceState: 'booted' | 'booting' | 'shutdown' | 'shuttingDown' | 'unavailable' | undefined;
  gridActive: boolean;
  canvasActive: boolean;
  selectedId: string | null;
  stoppedMirrorId: string | null;
  cycling: boolean;
  mainMirror: { deviceId: string | null; status: MirrorStatus } | null;
  hasCanvasEngine: boolean;
  endedStream?: boolean;
}): TakeControlStreamStep {
  const mainEndedHere = mainMirror?.deviceId === deviceId && mainMirror.status === 'ended';
  if (deviceState !== 'booted' || cycling || stoppedMirrorId === deviceId) {
    return { main: 'leave', canvasId: null, clearEndedStream: false };
  }
  if (gridActive) {
    return {
      main: mainEndedHere ? 'clearEnded' : 'leave',
      canvasId: null,
      clearEndedStream: !mainEndedHere && endedStream,
    };
  }
  if (canvasActive) {
    return {
      main: hasCanvasEngine && mainEndedHere ? 'clearEnded' : 'leave',
      canvasId: hasCanvasEngine ? deviceId : null,
      clearEndedStream: false,
    };
  }
  if (selectedId === deviceId && mainMirror && (mainMirror.deviceId === deviceId || mainMirror.deviceId === null)) {
    return { main: 'restart', canvasId: null, clearEndedStream: false };
  }
  return { main: 'leave', canvasId: null, clearEndedStream: false };
}

export interface DeviceControlState {
  ready: boolean;
  settingsUnavailable: string | null;
  /** Identifies the active holder session so Settings reloads when control changes hands. */
  settingsKey: string | null;
}

/**
 * Whether this browser currently controls `device` (not merely watching an agent, waiting for
 * Take Control cleanup to finish, or awaiting a session report), and why Settings must wait when
 * it does not.
 */
export function deviceControlState({
  connected,
  devicesReady,
  fleet,
  keepsSessions,
  device,
  selectedHeld,
  session,
  takingOver,
}: {
  connected: boolean;
  devicesReady: boolean;
  fleet: boolean;
  keepsSessions: boolean;
  device: { name: string } | null;
  selectedHeld: string | null;
  session: HeldSession | undefined;
  takingOver: boolean;
}): DeviceControlState {
  if (!connected || !devicesReady || !device) {
    return {
      ready: false,
      settingsUnavailable: selectedHeld ?? 'Hold this device to read its settings.',
      settingsKey: null,
    };
  }
  if (takingOver) {
    return {
      ready: false,
      settingsUnavailable: `Taking control of ${device.name}…`,
      settingsKey: null,
    };
  }
  const held = heldReason(device.name, session);
  if (held) {
    return { ready: false, settingsUnavailable: held, settingsKey: null };
  }
  if (!fleet && !keepsSessions) {
    return { ready: true, settingsUnavailable: null, settingsKey: 'direct' };
  }
  if (session?.holder.kind === 'you' && session.waitingUntilMs === undefined) {
    return { ready: true, settingsUnavailable: null, settingsKey: `you:${session.sinceMs}` };
  }
  return {
    ready: false,
    settingsUnavailable: 'Hold this device to read its settings.',
    settingsKey: null,
  };
}

/**
 * Why this person's controls that act on a device are switched off, or null when they may act:
 * the device is an agent's, which they can watch, or someone else's. Controls that only look stay.
 */
export function heldReason(deviceName: string, session: HeldSession | undefined): string | null {
  if (!session) return null;
  switch (session.holder.kind) {
    case 'you':
      return null;
    case 'agent':
      return session.takeoverId ? `An agent is driving ${deviceName}. Take control to use it.`
        : `An agent is driving ${deviceName}. You can watch it until the agent finishes.`;
    case 'person':
      return session.waitingUntilMs === undefined
        ? `${session.holder.name} is using ${deviceName}.`
        : `${deviceName} is kept for ${session.holder.name}, who is away.`;
  }
}

/** "under a minute", "1 min", "4 min", "1 h 5 min": time left, rounded up to the minute. */
export function minutesLeft(ms: number): string {
  if (ms < 60_000) return 'under a minute';
  const minutes = Math.ceil(ms / 60_000);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours} h ${rest} min` : `${hours} h`;
}

/** The time of day a session started or ended, as the person's browser writes times. */
export type TimeFormat = (ms: number) => string;

export const clockTime: TimeFormat = (ms) =>
  new Date(ms).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });

/**
 * A device's session in a few words, for its row in the sidebar or a tile of the Grid; null for a
 * host that keeps no sessions. States are told apart by words, never only by colour. A device
 * nobody holds is called free only when it can be used: an unavailable one says why elsewhere.
 */
export function sessionLabel(
  snapshot: SessionsSnapshot,
  deviceId: string,
  nowMs: number,
  usable = true,
): string | null {
  if (!snapshot.kept) return null;
  const session = snapshot.byDevice.get(deviceId);
  if (!session) return usable ? 'Free' : null;
  const left = session.waitingUntilMs === undefined ? null : minutesLeft(session.waitingUntilMs - nowMs);
  switch (session.holder.kind) {
    case 'you':
      return left ? `Yours, kept for ${left}` : 'Yours';
    case 'agent':
      return 'An agent is driving it';
    case 'person':
      return left ? `Waiting for ${session.holder.name}, ${left} left` : `In use by ${session.holder.name}`;
  }
}

/** What the page shows instead of someone else's device. */
export interface HeldCover {
  title: string;
  text: string;
  /** A device that waits for its person can be taken over. */
  takeOver: boolean;
}

/** What shows instead of the picture of a device someone else has; null when the page may show it. */
export function heldCover(
  deviceName: string,
  session: HeldSession | undefined,
  nowMs: number,
  time: TimeFormat = clockTime,
): HeldCover | null {
  if (!session || session.holder.kind !== 'person') return null;
  const { name } = session.holder;
  const since = time(session.sinceMs);
  if (session.waitingUntilMs !== undefined) {
    const left = minutesLeft(session.waitingUntilMs - nowMs);
    const takeOver = Boolean(session.takeoverId) && nowMs < session.waitingUntilMs;
    return {
      title: `Waiting for ${name}`,
      text: `${name} has had ${deviceName} since ${since} and is away. It stays theirs for ${left} more`
        + (takeOver ? ', unless you take it over. They will be told.' : '.'),
      takeOver,
    };
  }
  return {
    title: `In Use by ${name}`,
    text: `${name} has had ${deviceName} since ${since}. You can use it once they end their session or leave it.`,
    takeOver: false,
  };
}

/** The line above a device this person may see that has a session: theirs, or an agent's. */
export interface SessionBar {
  text: string;
  detail?: string;
  action: { kind: 'end'; label: string } | { kind: 'takeControl'; label: string } | null;
}

export function sessionBar(
  deviceName: string,
  session: HeldSession | undefined,
  time: TimeFormat = clockTime,
): SessionBar | null {
  if (!session) return null;
  switch (session.holder.kind) {
    case 'you':
      return {
        text: `${deviceName} is yours since ${time(session.sinceMs)}.`,
        detail: 'Nobody else can use it until you end your session.',
        action: { kind: 'end', label: 'End Session' },
      };
    case 'agent':
      if (!session.takeoverId) return { text: `An agent is driving ${deviceName}. You can watch it until the agent finishes.`, action: null };
      return {
        text: `An agent is driving ${deviceName}. You can watch it; to use it yourself, take control.`,
        action: { kind: 'takeControl', label: 'Take Control…' },
      };
    default:
      return null;
  }
}

/** What the page asks before taking a device from someone. */
export interface TakeOverQuestion {
  title: string;
  text: string;
  confirm: string;
}

export function takeOverQuestion(
  deviceName: string,
  session: HeldSession,
  nowMs: number,
): TakeOverQuestion | null {
  if (!session.takeoverId || (session.waitingUntilMs !== undefined && session.waitingUntilMs <= nowMs)) return null;
  switch (session.holder.kind) {
    case 'agent':
      return {
        title: `Take Control of ${deviceName}?`,
        text: 'An agent is using it. Its calls on this device are refused until your session ends.',
        confirm: 'Take Control',
      };
    case 'person': {
      if (session.waitingUntilMs === undefined) return null;
      const { name } = session.holder;
      return {
        title: `Take Over ${deviceName}?`,
        text: `${name} is away, and it stays theirs for ${minutesLeft(session.waitingUntilMs - nowMs)} more. `
          + `${name} will be told that you took it over, and when.`,
        confirm: 'Take Over',
      };
    }
    default:
      return null;
  }
}

/** The one-time notice after a session of this person's ended while they were away. */
export function sessionEndedNotice(ended: SessionEndedMessage, time: TimeFormat = clockTime): string {
  const at = time(ended.atMs);
  const device = ended.deviceName || 'A device';
  switch (ended.reason.kind) {
    case 'takenOver':
      return `${ended.reason.by} took over ${device} at ${at}.`;
    case 'expired':
      return `Your session on ${device} ended at ${at}: you were away longer than the Mac keeps a device for you.`;
    case 'revoked':
      return `Your session on ${device} ended at ${at}: this browser's pairing was removed.`;
    case 'stopped':
      return `Your session on ${device} ended at ${at}, when Tether stopped on the Mac.`;
  }
}

/** The page's views of devices, for what it says it shows. */
export interface ShownView {
  view: 'single' | 'canvas' | 'grid';
  selectedId: string | null;
  canvasIds: readonly string[];
  /** Every device the Grid would draw. */
  gridIds: readonly string[];
}

/**
 * The devices the page shows, sorted. The single view shows the selected device, the canvas each
 * of its devices; the Grid shows only devices this person may already see (their own and those an
 * agent drives), so that opening it does not take every free device. Devices whose stream ended
 * (`ended`, with the reasons) are left out until the person starts them again.
 */
export function shownDevices(
  shown: ShownView,
  snapshot: SessionsSnapshot,
  ended: ReadonlyMap<string, string> = new Map(),
  takingOver: ReadonlySet<string> = new Set(),
): string[] {
  let ids: readonly string[];
  switch (shown.view) {
    case 'canvas':
      ids = shown.canvasIds;
      break;
    case 'grid':
      ids = shown.gridIds.filter((id) => mayPreview(snapshot.byDevice.get(id), true));
      break;
    default:
      ids = shown.selectedId ? [shown.selectedId] : [];
  }
  // A device the person's stream on ended stays out: telling the host the page shows it would take
  // it again, which is for the person to choose (the host takes a free device the page newly shows).
  // While Take Control is in flight the host ends the spectator stream before replying; keeping
  // the device in `shownDevices` avoids putting the new hold into waiting grace mid-handover.
  return [...new Set(ids)].filter((id) => !ended.has(id) || takingOver.has(id)).sort();
}

type ShownMessage = { type: 'showDevices'; deviceIds: string[]; previewIds?: string[] };

/** One declaration per change on this connection. A new connection needs a fresh view. */
export class ShownDevicesSender {
  #send: (message: ShownMessage) => boolean;
  #version: () => number;
  #sent: ShownMessage | null = null;

  constructor(send: (message: ShownMessage) => boolean, version: () => number) {
    this.#send = send;
    this.#version = version;
  }

  includes(deviceId: string): boolean {
    return this.#sent?.deviceIds.includes(deviceId) ?? false;
  }

  set(ids: readonly string[], previews: readonly string[] = []): void {
    const version = this.#version();
    if (version < SESSIONS_PROTOCOL_VERSION) return;
    const deviceIds = version >= PREVIEW_VERSION ? [...ids] : ids.filter(id => !previews.includes(id));
    const previewIds = version >= PREVIEW_VERSION ? [...previews] : [];
    const same = (a: string[], b: string[]) => a.length === b.length && a.every((id, index) => id === b[index]);
    if (this.#sent && same(this.#sent.deviceIds, deviceIds) && same(this.#sent.previewIds ?? [], previewIds)) return;
    const message: ShownMessage = { type: 'showDevices', deviceIds };
    if (previewIds.length) message.previewIds = previewIds;
    if (this.#send(message)) this.#sent = message;
  }

  established(): void {
    this.#sent = null;
  }
}

/** The protocol version that has device sessions. */
export const SESSIONS_PROTOCOL_VERSION = 10;

/**
 * How often the page redraws minutes left: every 15 seconds while something waits, never while
 * nothing does.
 */
export function tickInterval(snapshot: SessionsSnapshot): number | null {
  for (const session of snapshot.byDevice.values()) {
    if (session.waitingUntilMs !== undefined) return 15_000;
  }
  return null;
}
