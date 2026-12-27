import { HubRefusal, hubRequest, message } from './hubRequest.ts';
import type { TokenInfo } from './tokenSettings.ts';

export type DeviceToken = Pick<TokenInfo, 'id' | 'name' | 'devices' | 'expired' | 'host' | 'expires'>;

export function usableTokens(tokens: DeviceToken[], now: number) {
  return tokens.filter(t => t.devices && !t.host && !t.expired && (t.expires == null || t.expires > now));
}

export interface BookingAccount {
  member_id?: string;
  profile?: { role: string };
  tokens?: DeviceToken[];
}

// Another account may have signed in since the page opened. The dashboard knows its member by
// `member_id`, which is not the account's own id in `profile`.
export function bookingRole(account: BookingAccount | undefined, owner: string) {
  if (!account?.profile || account.member_id !== owner || account.profile.role === 'viewer') return;
  return account.profile.role;
}

// A booking id is public. Generate it when reviewing, so a lost response can be retried
// with the same id and exact request. HTTP hubs may lack crypto.randomUUID.
export function bookingID(now = Date.now()) {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  return Math.floor(now / 1000) + '-' + hex.replace(/^(.{8})(.{4})(.{4})(.{4})(.*)$/, '$1-$2-$3-$4-$5');
}

export function validBookingID(id: string) {
  return /^\d{10}-[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/.test(id);
}

export function attachCommand(id: string) {
  if (!validBookingID(id)) return null;
  return 'tether-fleet device connect phone --booking ' + id;
}

// Keep these choices in step with ServiceTier::fits in tether-hub-link.
const shared = ['calendar', 'mail', 'maps', 'photos'];
const emulator = [...shared, 'assistant', 'car', 'drive', 'music', 'wellbeing', 'youtube'].sort();
const simulator = [...shared, 'app-store', 'contacts', 'find-my', 'game-center', 'health', 'homekit',
  'icloud', 'imessage', 'keychain-sync', 'news', 'push', 'reminders', 'screen-time', 'siri', 'spotlight',
  'storekit', 'universal-links', 'wallet', 'weather', 'widgets'].sort();

export function tierFeatures(android: boolean) {
  return android ? emulator : simulator;
}

export function reservation(form: FormData, token: DeviceToken) {
  const text = (key: string) => String(form.get(key) ?? '').trim();
  const seconds = (key: string, min: number) => {
    const raw = text(key);
    const n = Number(raw);
    if (!/^\d+$/.test(raw) || !Number.isSafeInteger(n) || n < min) throw Error('Check the hold and queue times in seconds.');
    return n;
  };
  const list = (key: string) => text(key).split(',').map(value => value.trim());
  const device = text('device'), platform = text('platform'), os = text('os');
  const saved = form.has('saved'), baseline = text('baseline');
  const create = form.has('create'), allowDownload = form.has('allowDownload');
  if (!['ios', 'android'].includes(platform) || (!device && !saved)) throw Error('Choose a platform and enter a device name.');
  if (saved && (!baseline || create || allowDownload)) throw Error('Choose a saved device without creation or download.');
  if (saved && (!/^[a-z](?:[a-z0-9-]{0,46}[a-z0-9])?(?:@[1-9]\d{0,9})?$/.test(baseline) || Number(baseline.split('@')[1]) > 4294967295)) {
    throw Error('Use a saved name or name@version, such as store@3.');
  }
  if (allowDownload && (!create || !os)) throw Error('To download a system, allow creation and give an exact OS version.');
  const name = text('tier'), features = form.getAll('features').map(String);
  if (name && !['stock', 'lean', 'slim'].includes(name)) throw Error('Choose a service tier.');
  const exceptions: { keep?: string[]; except?: string[] } = {};
  if (features.length) {
    if (saved) throw Error('A saved device keeps its own service tier features.');
    if (!['lean', 'slim'].includes(name)) throw Error('Choose Lean or Slim for feature overrides.');
    if (new Set(features).size !== features.length) throw Error('Choose each feature only once.');
    const android = platform === 'android', mode = text('mode') || 'keep';
    if (android && mode !== 'keep') throw Error('Android can only keep features enabled.');
    if (mode !== 'keep' && mode !== 'except') throw Error('Choose how to apply the feature override.');
    for (const feature of features) {
      if (!tierFeatures(android).includes(feature)) throw Error('Unsupported feature for this platform: ' + feature);
    }
    exceptions[mode] = features;
  }
  const leaseSeconds = seconds('leaseSeconds', 1);
  const maxLeaseSeconds = text('maxLeaseSeconds') ? seconds('maxLeaseSeconds', 1) : undefined;
  if (maxLeaseSeconds != null && maxLeaseSeconds < leaseSeconds) throw Error('The maximum must cover the initial hold.');
  return {
    tokenId: token.id, platform, device: device || undefined, os: os || undefined, pool: text('pool') || undefined,
    ...(saved && { baseline }),
    ...(text('capabilities') && { capabilities: list('capabilities').join(',') }),
    ...(text('require') && { require: list('require').join(',') }),
    ...(platform === 'android' && text('imageTag') && { imageTag: text('imageTag') }),
    ...(name && { serviceTier: { name, ...exceptions } }),
    ...(form.has('discard') && { retention: 'none' }),
    label: text('label') || undefined, create, allowDownload,
    leaseSeconds, maxLeaseSeconds, waitSeconds: seconds('waitSeconds', 0),
  };
}

export interface Preparation {
  untilMyTurn?: boolean;
  download?: { platform: string; version: string; tag?: string; state: string };
  creation?: { stage: string; ms: number; limitMs: number; reason?: string | null };
  baseline?: { state: string; reason?: string | null };
  deviceDeleted?: 'yes' | 'unconfirmed' | null;
}

export function preparation(row: Preparation & { status: string }) {
  const { download, creation, baseline } = row;
  return [
    row.untilMyTurn && row.status === 'pending' && 'Keep the waiting terminal open. This page cannot keep your place in line.',
    download && ['System', download.platform, download.version, download.tag, download.state].filter(Boolean).join(' '),
    creation && ['Device', creation.stage, creation.reason?.replaceAll('_', ' '),
      Math.ceil(creation.ms / 1000) + 's of ' + Math.ceil(creation.limitMs / 1000) + 's'].filter(Boolean).join(' '),
    baseline && ['Baseline', baseline.state, baseline.reason?.replaceAll('_', ' ')].filter(Boolean).join(' '),
    row.deviceDeleted === 'yes' && 'Device deleted',
    row.deviceDeleted === 'unconfirmed' && 'Device deletion unconfirmed',
  ].filter(Boolean).join(' · ');
}

export interface Receipt extends Preparation {
  browserScreen?: boolean; sessionId?: string | null; revision?: string | null;
  status: string; code?: string | null; reason?: string | null; queuePosition?: number | null;
  attachBy?: number | null; handover?: string | null;
  release?: { state: string } | null;
  retention?: 'none';
}

export function awaitingTerminal(status: string) {
  return ['pending', 'preparing', 'reserved'].includes(status);
}

export function nextRead(row: Receipt) {
  if (row.release?.state === 'pending') return 2000;
  if (row.status === 'attached') return 10000;
  return awaitingTerminal(row.status) || ['attaching', 'cancelling'].includes(row.status) ? 2000 : 0;
}

export function connectBy({ status, attachBy }: Pick<Receipt, 'status' | 'attachBy'>) {
  return status === 'reserved' && attachBy ? 'Connect by ' + new Date(attachBy * 1000).toLocaleTimeString() : '';
}

export function receiptMessage(row: Receipt) {
  const expiry = row.code === 'attach_expired' ? 'Expired · No terminal connected within 15 seconds.'
    : row.code === 'queue_expired' ? 'Expired · The wait for a device ended.' : '';
  return [expiry || row.status, !expiry && (row.reason || row.code?.replaceAll('_', ' ')), preparation(row),
    row.release?.state === 'pending' && (row.retention === 'none' ? 'Confirming deletion…' : 'Confirming release…'),
    row.release?.state === 'unconfirmed' && !row.deviceDeleted && 'Release unconfirmed',
    row.queuePosition != null && 'Queue position ' + row.queuePosition,
    connectBy(row),
  ].filter(Boolean).join(' · ');
}

export function reserve(id: string, body: ReturnType<typeof reservation>) {
  if (!attachCommand(id)) throw Error('Check the booking id.');
  return hubRequest<Receipt>('/api/account/bookings/' + id, { body });
}

export interface BookingStats {
  minimumSamples: number;
  items: {
    sessionId: string; revision: string; attempts: number; statuses: Record<string, number>;
    grantPercent: number | null; queueMs: { samples: number; last: number | null; p50: number | null; p90: number | null };
  }[];
}

// A request stays in this tab until its owner learns the result or checks their list.
// Keep the identifier and name only. Never save token values or form data to disk.
export type BookingRequest = { id: string; token: Pick<DeviceToken, 'id' | 'name'>; body: ReturnType<typeof reservation> };
export type Submission =
  | { state: 'sending' | 'unknown' | 'stale'; request: BookingRequest }
  | { state: 'refused'; error: string }
  | { state: 'accepted'; id: string; tokenId: string };
const submissions = new Map<string, Submission>();
const listeners = new Set<() => void>();

export function subscribeBookings(notify: () => void) {
  listeners.add(notify);
  return () => { listeners.delete(notify); };
}

export function submission(owner: string) {
  return submissions.get(owner);
}

function publish(owner: string, state?: Submission) {
  if (state) submissions.set(owner, state);
  else submissions.delete(owner);
  for (const notify of listeners) notify();
}

export function checkedBookings(owner: string) {
  if (submission(owner)?.state !== 'sending') publish(owner);
}

export async function submitBooking(owner: string, request: BookingRequest) {
  const prior = submission(owner);
  if (prior?.state === 'sending' || prior?.state === 'stale' || prior?.state === 'unknown' && prior.request !== request) {
    throw Error('Check your last request first.');
  }
  publish(owner, { state: 'sending', request });
  try {
    await reserve(request.id, request.body);
    publish(owner, { state: 'accepted', id: request.id, tokenId: request.token.id });
  } catch (error) {
    if (error instanceof HubRefusal && error.reply.code === 'stale_id') {
      const reason = 'This review is too old or your clock is wrong. Check My bookings and your clock, then review again and copy the new command.';
      publish(owner, prior?.state === 'unknown' ? { state: 'stale', request } : { state: 'refused', error: reason });
      throw Error(reason);
    }
    if (prior?.state === 'unknown' || !(error instanceof HubRefusal) || error.status >= 500) {
      publish(owner, { state: 'unknown', request });
    } else {
      publish(owner, { state: 'refused', error: message(error) });
    }
    throw error;
  }
}
