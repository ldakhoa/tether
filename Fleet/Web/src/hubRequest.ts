import { noAnswerMessage } from './hubLink.ts';

export interface Refusal {
  error?: string;
  code?: string;
  key?: string;
  id?: string;
  matches?: string[];
  more?: number;
}

export class HubRefusal extends Error {
  readonly status: number;
  readonly reply: Refusal;
  constructor(status: number, reply: Refusal) {
    const fallback = status === 401 ? 'Sign in again to continue.'
      : status === 403 ? 'Your account cannot do this.'
      : status === 404 ? 'This hub does not have this page yet.'
      : 'The hub could not complete the request.';
    super(typeof reply.error === 'string' && reply.error.trim() || fallback);
    this.status = status;
    this.reply = reply;
  }
}

export function message(error: unknown) {
  return error instanceof Error ? error.message : 'The hub did not answer.';
}

// Keep a hub identifier in exactly one path segment, including when it came from a form.
export function segment(value: string) {
  if (!value || value === '.' || value === '..') throw new Error('Choose a valid identifier.');
  return encodeURIComponent(value);
}

export async function hubRequest<T>(path: string, options: {
  signal?: AbortSignal; method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'; body?: object;
} = {}): Promise<T> {
  const { signal, body, method = body === undefined ? 'GET' : 'POST' } = options;
  let response: Response;
  try {
    response = await fetch(path, {
      method, cache: 'no-store', redirect: 'error', mode: 'same-origin', signal,
      ...(body === undefined ? {} : { headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }),
    });
  } catch (error) {
    if (signal?.aborted) throw error;
    throw new Error(noAnswerMessage(method));
  }
  const reply = await response.json().catch(() => null);
  if (!response.ok) throw new HubRefusal(response.status, reply ?? {});
  if (!reply || typeof reply !== 'object') {
    throw new Error(method === 'GET' ? 'The hub returned an unreadable reply.' : noAnswerMessage(method));
  }
  return reply;
}
