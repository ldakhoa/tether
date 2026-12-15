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

export function hookError(fields: HookFields) {
  if (fields.url !== undefined && (fields.url.length > 2048 || !/^https:\/\/[a-z0-9.-]+\.[a-z]+\/[a-zA-Z0-9/_.~-]*$/.test(fields.url)
    || fields.url.slice(8).includes('//') || fields.url.split('/').some(part => part === '.' || part === '..'))) {
    return 'Use the approved HTTPS address with a lowercase host and a path, without credentials, a query or a fragment.';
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
