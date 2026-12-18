// Whether the hub is answering, on every page of the dashboard. Every request the pages make to
// the hub goes through one `fetch`, which notes when the hub does not answer and says so in plain
// sentences, instead of the browser's "Failed to fetch". The pages show one banner for it, turn the
// actions that could not work off, and clear what they said about a failure when the hub is back.
//
// Nothing here repeats a request: a person decides whether to try an action again.

import { LiveStore } from '../../../Packages/TetherWebShared/liveStore.ts';

/** What a page says when a read, or an action that changed nothing, got no answer. */
export const NO_ANSWER = 'The hub did not answer.';
/** What it adds for a request that may have reached the hub before the connection was lost. */
export const MAY_BE_SAVED = 'The change may not have been saved. Check before trying again.';

const READS = new Set(['GET', 'HEAD', 'OPTIONS']);
/** How often a page that has lost the hub asks whether it is back. */
export const RECOVERY_CHECK_MS = 5000;
/** How long a request may wait for its answer before the page asks whether the hub is there at all. */
export const SILENCE_MS = 10000;
/** How long the hub has to answer that question. It does no work for it. */
export const CHECK_TIMEOUT_MS = 5000;

/** The sentence for a request of this method that got no answer from the hub. */
export function noAnswerMessage(method: string): string {
  return READS.has(method.toUpperCase()) ? NO_ANSWER : `${NO_ANSWER} ${MAY_BE_SAVED}`;
}

/** Whether `text` is one of the sentences above, so that a page may clear it once the hub is back. */
export function isNoAnswerMessage(text: string | null | undefined): boolean {
  const said = text?.trim() ?? '';
  return said === NO_ANSWER || said === noAnswerMessage('POST') || said === `${NO_ANSWER} Check your changes before retrying.`;
}

/** The hub could not be reached, so a request got no answer. The message is for a person. */
export class HubUnreachable extends Error {
  readonly method: string;
  constructor(method: string) {
    super(noAnswerMessage(method));
    this.name = 'HubUnreachable';
    this.method = method;
  }
}

/** Whether the hub answered the last request, or the last check made while it did not. */
export const hubReachable = new LiveStore<boolean>(true);

const recovered = new Set<() => void>();

/** Calls `listener` each time the hub answers again after it had not. */
export function onHubRecovered(listener: () => void): () => void {
  recovered.add(listener);
  return () => { recovered.delete(listener); };
}

export interface HubScope {
  fetch: typeof fetch;
  location: { origin: string };
  setTimeout: (handler: () => void, delay: number) => unknown;
  clearTimeout: (timer: never) => void;
  /** The page, when there is one: a tab that is not visible does not ask the hub anything. */
  document?: {
    hidden: boolean;
    addEventListener: (type: 'visibilitychange', listener: () => void) => void;
    removeEventListener: (type: 'visibilitychange', listener: () => void) => void;
  };
}

function requestMethod(input: RequestInfo | URL, init?: RequestInit): string {
  return init?.method ?? (typeof Request !== 'undefined' && input instanceof Request ? input.method : 'GET');
}

/**
 * Whether this is a reverse proxy's own page saying it could not reach the hub behind it. The hub's
 * errors are JSON; the codes from 520 are what some hosted proxies use for the same thing.
 */
function fromProxy(response: Response): boolean {
  const gateway = [502, 503, 504].includes(response.status) || (response.status >= 520 && response.status <= 530);
  return gateway && !/^application\/(problem\+)?json\b/i.test(response.headers.get('content-type') ?? '');
}

function sameOrigin(input: RequestInfo | URL, scope: HubScope): boolean {
  try {
    const address = typeof input === 'string' || input instanceof URL ? input : input.url;
    return new URL(address, scope.location.origin).origin === scope.location.origin;
  } catch {
    return false;
  }
}

/**
 * Replaces `scope.fetch` with one that tells the pages when the hub does not answer. A request to
 * the hub that fails without any answer, or that only the proxy in front of the hub answered,
 * rejects with a `HubUnreachable`; a request that is cancelled, and anything the hub did answer, passes through as it was. Returns what undoes it.
 *
 * A hub behind a lost VPN, or on a Mac that went to sleep, refuses nothing: requests to it only
 * wait. One that waits for `SILENCE_MS` makes the page ask `/healthz`, which a working hub answers
 * at once however long the request itself takes. With no answer to that either, the hub is down and
 * the reads that waited are given up. A change is never cut short: it may have arrived.
 *
 * A tab that is not visible does not ask. When it becomes visible it asks once at once, so that
 * what it says about the hub is not as old as the time it was away.
 */
export function installHubLink(scope: HubScope = globalThis as unknown as HubScope): () => void {
  const original = scope.fetch.bind(scope);
  let checking: unknown;
  const up = () => {
    if (checking !== undefined) scope.clearTimeout(checking as never);
    checking = undefined;
    if (hubReachable.getSnapshot()) return;
    hubReachable.set(true);
    for (const listener of [...recovered]) listener();
  };
  const answers = async () => {
    const asked = new AbortController();
    const timer = scope.setTimeout(() => asked.abort(), CHECK_TIMEOUT_MS);
    try {
      return (await original('/healthz', { cache: 'no-store', signal: asked.signal })).ok;
    } catch {
      return false;
    } finally {
      scope.clearTimeout(timer as never);
    }
  };
  const hidden = () => scope.document?.hidden === true;
  const check = () => {
    if (hidden()) return;
    checking = scope.setTimeout(async () => {
      const turn = checking;
      if (hidden()) {
        checking = undefined;
        return;
      }
      const answered = await answers();
      if (checking !== turn) return;
      checking = undefined;
      if (answered) up();
      else check();
    }, RECOVERY_CHECK_MS);
  };
  const down = () => {
    hubReachable.set(false);
    if (checking === undefined) check();
  };
  let asking: Promise<boolean> | undefined;
  const ask = () => asking ??= answers().finally(() => { asking = undefined; });
  const silent = async () => {
    if (!hubReachable.getSnapshot()) return true;
    if (await ask()) return false;
    down();
    return true;
  };
  const shown = async () => {
    if (hidden()) return;
    if (checking !== undefined) scope.clearTimeout(checking as never);
    checking = undefined;
    if (await ask()) up();
    else down();
  };
  scope.document?.addEventListener('visibilitychange', shown);
  const wrapped: typeof fetch = async (input, init) => {
    if (!sameOrigin(input, scope)) return original(input, init);
    const method = requestMethod(input, init);
    const signal = init?.signal ?? (typeof Request !== 'undefined' && input instanceof Request ? input.signal : undefined);
    const givenUp = new AbortController();
    const read = READS.has(method.toUpperCase());
    let waiting = true;
    const timer = scope.setTimeout(async () => {
      if (await silent() && waiting && read) givenUp.abort();
    }, SILENCE_MS);
    try {
      const response = await original(input, read
        ? { ...init, signal: signal ? AbortSignal.any([signal, givenUp.signal]) : givenUp.signal } : init);
      if (!fromProxy(response)) {
        up();
        return response;
      }
      down();
      throw new HubUnreachable(method);
    } catch (error) {
      if (error instanceof HubUnreachable) throw error;
      if (!givenUp.signal.aborted && !(error instanceof TypeError)) throw error;
      down();
      throw new HubUnreachable(method);
    } finally {
      waiting = false;
      scope.clearTimeout(timer as never);
    }
  };
  scope.fetch = wrapped;
  return () => {
    scope.document?.removeEventListener('visibilitychange', shown);
    if (checking !== undefined) scope.clearTimeout(checking as never);
    checking = undefined;
    if (scope.fetch === wrapped) scope.fetch = original;
  };
}
