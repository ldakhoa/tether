// What became of the last edit, while the app's source is followed (build.py watch). The code itself
// goes from the server to the app and never through this page.
export interface EditNews {
  version: number;
  status: 'ready' | 'building' | 'failed';
  message: string;
}

let news: EditNews = { version: 0, status: 'ready', message: '' };
const listeners = new Set<() => void>();

export const editNews = () => news;

export function onEditNews(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function readEditNews(value: unknown): EditNews | null {
  const { version, status, message } = (value ?? {}) as Partial<EditNews>;
  if (typeof version !== 'number' || typeof message !== 'string') return null;
  return status === 'ready' || status === 'building' || status === 'failed' ? { version, status, message } : null;
}

export function setEditNews(next: EditNews) {
  news = next;
  for (const listener of listeners) listener();
}

/** The line for the app's log. */
export function editEvent({ status, message }: EditNews): [string, 'info' | 'error'] {
  if (status === 'failed') return ['Could not build the edit. ' + message, 'error'];
  return [status === 'building' ? message : 'Loaded the latest edit.', 'info'];
}

/** The first line of the compiler's output, as a person would say it. */
export function firstProblem(message: string) {
  const line = message.split('\n', 1)[0];
  const found = /^(.+?):(\d+):\d+: error: (.+)$/.exec(line);
  return found ? `${found[1]}, line ${found[2]}: ${found[3]}` : line;
}
