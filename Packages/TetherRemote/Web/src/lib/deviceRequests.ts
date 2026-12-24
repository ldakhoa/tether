// What devices need their person for, as the host's `device_requests` tool tells it: a passcode an
// app asks for, a fingerprint, an agent's "your turn". Checked under Node without a browser; shown
// by components/RequestCard.tsx, announced by requestNotifications.ts.
//
// A typed passcode passes through `RequestFeed.enter` and nothing here keeps it or repeats it.

import type { RemoteResult } from '../types.ts';
import { replyText } from './tools.ts';

export const DEVICE_REQUESTS_TOOL = 'device_requests';

const KINDS = ['passcode', 'unlock', 'biometric', 'account', 'purchase', 'turn'] as const;
/**
 * What is saved on the Mac: `available` to this browser, `not_allowed` until the passcode is entered
 * here once to be remembered, or behind the Mac's Touch ID.
 */
const SAVED = ['none', 'available', 'not_allowed', 'touch_id'] as const;

export interface DeviceRequest {
  id: string;
  /** Null when it is about no device in particular. */
  device: string | null;
  deviceName: string | null;
  kind: typeof KINDS[number];
  title: string;
  message: string;
  askedBy: string | null;
  /** An agent waits for "I’m Done" or "Decline"; otherwise it goes when the device's prompt goes. */
  waiting: boolean;
  /** Set when Tether can type the passcode. */
  passcode: { canRemember: boolean; saved: typeof SAVED[number] } | null;
  /** The passcode is being entered, perhaps from another page. */
  working: boolean;
}

export type RequestCall =
  | { action: 'wait'; seen?: string }
  | { action: 'answer'; id: string; answer: 'done' | 'declined' }
  | { action: 'enter'; id: string; code: string; remember?: true }
  | { action: 'saved'; id: string };

interface RequestReply {
  revision: string;
  requests: DeviceRequest[];
  notSaved: boolean;
}

const text = (value: unknown): string => (typeof value === 'string' ? value.trim() : '');

function readRequest(value: unknown): DeviceRequest | null {
  if (!value || typeof value !== 'object') return null;
  const data = value as Record<string, unknown>;
  const id = text(data.id);
  const title = text(data.title);
  if (!id || !title) return null;
  const passcode = data.passcode && typeof data.passcode === 'object' ? data.passcode as Record<string, unknown> : null;
  return {
    id,
    title,
    device: text(data.device) || null,
    deviceName: text(data.device_name) || null,
    // A kind this page does not know still needs the person.
    kind: KINDS.find((kind) => kind === data.kind) ?? 'turn',
    message: text(data.message),
    askedBy: text(data.asked_by) || null,
    waiting: data.waiting === true,
    passcode: passcode && {
      canRemember: passcode.can_remember === true,
      saved: SAVED.find((saved) => saved === passcode.saved) ?? 'none',
    },
    working: data.working === true,
  };
}

/** Reads a reply, or throws what the tool or Tether said. */
export function readRequestReply(reply: RemoteResult): RequestReply {
  const said = replyText(reply, 'list of requests');
  let data: Record<string, unknown> | null = null;
  try {
    data = JSON.parse(said) as Record<string, unknown> | null;
  } catch {
    // Said below, without the text.
  }
  if (!data || typeof data.revision !== 'string' || !Array.isArray(data.requests)) {
    throw new Error('Tether sent a list of requests the page cannot read.');
  }
  return {
    revision: data.revision,
    requests: data.requests.map(readRequest).filter((request) => request !== null),
    notSaved: data.result === 'accepted_not_saved',
  };
}

/** The oldest request for the device shown or for none in particular, and how many wait behind it. */
export function shownRequest(requests: readonly DeviceRequest[], deviceId: string | null): { request: DeviceRequest; more: number } | null {
  const here = requests.filter((request) => request.device === null || request.device === deviceId);
  return here.length ? { request: here[0], more: here.length - 1 } : null;
}

/** What each device that is not shown needs, for its mark in the lists: its oldest request's title. */
export function requestMarks(requests: readonly DeviceRequest[], shownId: string | null): ReadonlyMap<string, string> {
  const marks = new Map<string, string>();
  for (const { device, title } of requests) {
    if (device !== null && device !== shownId && !marks.has(device)) marks.set(device, title);
  }
  return marks;
}

/** How long to wait after each error in a row. */
export const FEED_RETRIES_MS = [5000, 10_000, 20_000, 30_000] as const;
/** A host that answers sooner than this with nothing new is asked again only after the first retry. */
const TOO_SOON_MS = 1000;

export interface FeedSnapshot {
  /** Whether the list is the host's now: false until the first answer, and without a connection. */
  live: boolean;
  requests: readonly DeviceRequest[];
  /** The requests an answer or a passcode is on its way for. */
  busy: ReadonlySet<string>;
  /** Why the last try on a request did not work. */
  failures: ReadonlyMap<string, string>;
}

const NOTHING: FeedSnapshot = { live: false, requests: [], busy: new Set(), failures: new Map() };

interface FeedOptions {
  call: (request: RequestCall) => Promise<RemoteResult>;
  now?: () => number;
  setTimer?: (run: () => void, ms: number) => unknown;
  clearTimer?: (timer: unknown) => void;
}

/** Keeps the list of requests current: one long `wait` after another while it is active. */
export class RequestFeed {
  readonly #options: FeedOptions;
  readonly #listeners = new Set<() => void>();
  #snapshot = NOTHING;
  #active = false;
  /** Changes with every start and stop: an answer to an earlier one no longer counts. */
  #round = 0;
  #seen: string | undefined;
  #errors = 0;
  #timer: unknown;

  constructor(options: FeedOptions) { this.#options = options; }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  getSnapshot = (): FeedSnapshot => this.#snapshot;

  /** Active while the page is connected to a host that offers the tool, also when it is hidden. */
  setActive(active: boolean): void {
    if (active === this.#active) return;
    this.#active = active;
    this.#round += 1;
    this.#seen = undefined;
    this.#errors = 0;
    if (this.#timer !== undefined) {
      (this.#options.clearTimer ?? ((timer) => clearTimeout(timer as number)))(this.#timer);
      this.#timer = undefined;
    }
    if (active) void this.#wait();
    else this.#set(NOTHING);
  }

  answer(id: string, answer: 'done' | 'declined'): Promise<void> {
    return this.#act(id, { action: 'answer', id, answer }).then(() => {});
  }

  /** Sends a typed passcode, once. True when the device took it but the Mac did not keep it. */
  enter(id: string, code: string, remember: boolean): Promise<boolean> {
    return this.#act(id, { action: 'enter', id, code, ...(remember ? { remember: true } : {}) });
  }

  useSaved(id: string): Promise<boolean> { return this.#act(id, { action: 'saved', id }); }

  #set(next: FeedSnapshot): void {
    this.#snapshot = next;
    for (const listener of this.#listeners) listener();
  }

  #take({ revision, requests }: RequestReply): void {
    const { busy, failures } = this.#snapshot;
    this.#seen = revision;
    const open = new Set(requests.map((request) => request.id));
    this.#set({ live: true, requests, busy, failures: new Map([...failures].filter(([id]) => open.has(id))) });
  }

  #mark(id: string, busy: boolean, failure?: string): void {
    const { busy: before, failures: said, ...rest } = this.#snapshot;
    const nowBusy = new Set(before);
    const failures = new Map(said);
    if (busy) nowBusy.add(id);
    else nowBusy.delete(id);
    if (failure === undefined) failures.delete(id);
    else failures.set(id, failure);
    this.#set({ ...rest, busy: nowBusy, failures });
  }

  async #wait(): Promise<void> {
    const round = this.#round;
    const now = this.#options.now ?? Date.now;
    while (round === this.#round) {
      const seen = this.#seen;
      const asked = now();
      let pause = 0;
      try {
        const reply = readRequestReply(await this.#options.call(seen === undefined ? { action: 'wait' } : { action: 'wait', seen }));
        if (round !== this.#round) return;
        this.#errors = 0;
        if (reply.revision === seen && now() - asked < TOO_SOON_MS) pause = FEED_RETRIES_MS[0];
        this.#take(reply);
      } catch {
        // Nobody asked for this, so nothing is said; what is open stays until the host tells more.
        if (round !== this.#round) return;
        pause = FEED_RETRIES_MS[Math.min(this.#errors, FEED_RETRIES_MS.length - 1)];
        this.#errors += 1;
      }
      if (pause) {
        await new Promise<void>((resolve) => {
          this.#timer = (this.#options.setTimer ?? setTimeout)(resolve, pause);
        });
        if (round === this.#round) this.#timer = undefined;
      }
    }
  }

  async #act(id: string, request: RequestCall): Promise<boolean> {
    if (!this.#active || this.#snapshot.busy.has(id)) return false;
    const round = this.#round;
    this.#mark(id, true);
    try {
      const reply = readRequestReply(await this.#options.call(request));
      if (round !== this.#round) return false;
      this.#take(reply);
      this.#mark(id, false);
      return reply.notSaved;
    } catch (error) {
      if (round !== this.#round) return false;
      let message = error instanceof Error && error.message ? error.message : 'That did not work.';
      if (request.action === 'enter' && message.includes(request.code)) message = 'The passcode was not entered.';
      this.#mark(id, false, message);
      return false;
    }
  }
}
