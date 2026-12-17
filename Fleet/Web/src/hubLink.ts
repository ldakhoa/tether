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
}

function requestMethod(input: RequestInfo | URL, init?: RequestInit): string {
  return init?.method ?? (typeof Request !== 'undefined' && input instanceof Request ? input.method : 'GET');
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
 * the hub that fails without any answer rejects with a `HubUnreachable`; a request that is
 * cancelled, and anything the hub did answer, passes through as it was. Returns what undoes it.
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
  const check = () => {
    checking = scope.setTimeout(async () => {
      checking = undefined;
      try {
        await original('/healthz', { cache: 'no-store' });
        up();
      } catch {
        check();
      }
    }, RECOVERY_CHECK_MS);
  };
  const down = () => {
    hubReachable.set(false);
    if (checking === undefined) check();
  };
  const wrapped: typeof fetch = async (input, init) => {
    if (!sameOrigin(input, scope)) return original(input, init);
    try {
      const response = await original(input, init);
      up();
      return response;
    } catch (error) {
      if (!(error instanceof TypeError)) throw error;
      down();
      throw new HubUnreachable(requestMethod(input, init));
    }
  };
  scope.fetch = wrapped;
  return () => {
    if (checking !== undefined) scope.clearTimeout(checking as never);
    checking = undefined;
    if (scope.fetch === wrapped) scope.fetch = original;
  };
}
