export interface ReviewHook {
  id: number;
  url: string;
  enabled: boolean;
  has_secret: boolean;
  created_at: number;
}

export interface HookFields {
  url?: string;
  enabled?: boolean;
  secret?: string | null;
}

export interface HookSettings {
  owner: string;
  request: {
    (method: 'GET'): Promise<ReviewHook[]>;
    (method: 'POST' | 'PATCH', id: number | undefined, fields: HookFields): Promise<ReviewHook>;
    (method: 'DELETE', id: number): Promise<{ ok: true }>;
  };
}

export function hookChanges(previous: ReviewHook | null, address: string, enabled: boolean, signing: string, secret: string) {
  const url = address.trim();
  const fields: HookFields = {};
  if (url !== previous?.url) fields.url = url;
  if (enabled !== previous?.enabled) fields.enabled = enabled;
  if (signing === 'remove' && previous?.has_secret) fields.secret = null;
  if (signing === 'set') fields.secret = secret;
  return fields;
}

// Match the literal address checked by public_https::domain and webhooks::destination.
// URL parsing would silently remove an explicit default port or a dot segment.
function destinationError(url: string) {
  const match = /^https:\/\/([a-z0-9.-]+\.[a-z]+)(\/[a-zA-Z0-9/_.~-]*)$/.exec(url);
  if (!match || url.length > 2048 || match[2].includes('//')
    || match[2].split('/').some(part => part === '.' || part === '..')) {
    return 'Use an HTTPS address with a lowercase host and a path, without credentials, a port, a query or a fragment.';
  }
  const host = match[1], labels = host.split('.');
  if (host.length > 253 || labels.some(label => !label || label.length > 63 || label.startsWith('-') || label.endsWith('-'))
    || ['localhost', 'local', 'internal', 'arpa'].includes(labels.at(-1)!)) {
    return 'Use a public DNS name for the HTTPS destination.';
  }
  return '';
}

export function reviewEntry(address: string, approved: string[]) {
  const url = address.trim();
  if (!url) return { error: '' };
  const error = destinationError(url);
  if (error) return { error };
  if (approved.includes(url)) return { error: 'This exact destination is already approved.' };
  if (approved.length >= 32) return { error: 'The hub already has 32 approved destinations.' };
  // An existing entry may have private settings invisible to a browser. Never rewrite it.
  return { json: JSON.stringify(approved.length ? url : [url]) };
}

export function hookError(fields: HookFields) {
  if (fields.url !== undefined) {
    const error = destinationError(fields.url);
    if (error) return error;
  }
  if (typeof fields.secret === 'string' && (!fields.secret.trim() || /\p{Cc}/u.test(fields.secret) || new TextEncoder().encode(fields.secret).length > 512)) {
    return 'Use a nonempty secret of up to 512 UTF-8 bytes on one line.';
  }
  return '';
}

export function filterHooks(items: ReviewHook[], query: string, filter: string) {
  const text = query.trim().toLowerCase();
  return items.filter(item => item.url.toLowerCase().includes(text) && (!filter
    || filter === (item.enabled ? 'enabled' : 'paused') || filter === (item.has_secret ? 'signed' : 'unsigned')));
}
