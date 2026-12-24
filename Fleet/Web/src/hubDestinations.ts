import { hubRequest, segment } from './hubRequest.ts';

export const alertsRoute = '/api/v1/admin/alerts';
export const defaultsRoute = '/api/v1/admin/launch-defaults';

export interface Destination {
  name: string;
  type: 'slack' | 'webhook';
  events: string[];
  private: boolean;
  secret: 'set' | 'not set' | 'local_only';
  state: string;
  last_error: { at: number; reason: string } | null;
  last_delivered: number | null;
}

export interface Alerts {
  version: string;
  destinations: Destination[];
  events: { name: string; lasting: boolean }[];
  most: number;
  refused?: string;
}

export interface AlertDraft extends Pick<Destination, 'name' | 'type' | 'events'> {
  url: string;
  secret: string | null;
}

export function alertChanges(before: Destination | undefined, draft: AlertDraft) {
  const { type, events, secret } = draft;
  const url = draft.url.trim();
  if (!draft.name.trim()) throw Error('Give the destination a name.');
  if (!events.length) throw Error('Choose at least one alert.');
  if (before?.private && (url || type !== before.type)) throw Error('Change a private address on the hub computer.');
  if (before?.secret === 'local_only' && (secret !== '' || type !== before.type)) {
    throw Error('The secret is kept on the hub computer.');
  }
  if ((!before || before.type !== type) && !url) throw Error('Enter the destination address.');
  if (url) {
    let address: URL;
    try { address = new URL(url); } catch { throw Error('Enter an HTTPS address.'); }
    if (address.protocol !== 'https:' || address.username || address.password || address.pathname === '/') {
      throw Error('Enter an HTTPS address with a path and no username or password.');
    }
  }
  return { type, events, ...(url && { url }), ...(type === 'webhook' && secret !== '' && { secret }) };
}

export function saveAlert(version: string, before: Destination | undefined, draft: AlertDraft) {
  return hubRequest<Alerts>(alertsRoute + '/' + segment(before?.name ?? draft.name.trim()), {
    method: 'PUT', body: { version, ...alertChanges(before, draft) },
  });
}

export function testAlert(name: string) {
  return hubRequest<{ delivered: boolean; message: string }>(alertsRoute + '/' + segment(name) + '/test', { method: 'POST' });
}

export interface LaunchApp {
  app: string;
  arguments: string[];
  variables: string[];
  from_hub: string[];
}

export interface Defaults {
  version: string;
  apps: LaunchApp[];
  most_apps: number;
  most_variables: number;
  refused?: string;
}

export interface LaunchEdit {
  group: 'arguments' | 'variables';
  key: string;
  type: 'text' | 'number' | 'boolean' | 'remove';
  value: string;
}

function launchValue(edit: LaunchEdit) {
  if (edit.type === 'remove') return null;
  if (edit.type === 'text') return edit.value;
  if (edit.group === 'variables') throw Error('Variables take text values.');
  if (edit.type === 'boolean') {
    if (!['true', 'false'].includes(edit.value)) throw Error('Choose true or false.');
    return edit.value === 'true';
  }
  if (!edit.value.trim() || !Number.isFinite(Number(edit.value))) throw Error('Enter a number.');
  return Number(edit.value);
}

export function launchChanges(before: LaunchApp | undefined, edits: LaunchEdit[]) {
  const fields: Record<string, Record<string, string | number | boolean | null>> = {};
  if (!edits.length) throw Error('Choose a launch argument or variable.');
  for (const edit of edits) {
    const name = edit.key.trim();
    if (!name) throw Error('Enter a name for each value.');
    const group = fields[edit.group] ??= Object.create(null);
    if (Object.hasOwn(group, name)) throw Error('Enter each name only once.');
    if (edit.group === 'variables' && before?.from_hub.includes(name) && edit.type !== 'remove') {
      throw Error(name + ' comes from the hub computer. You can only remove it here.');
    }
    group[name] = launchValue(edit);
  }
  return fields;
}

export function saveDefaults(version: string, app: string, before: LaunchApp | undefined, edits: LaunchEdit[]) {
  return hubRequest<Defaults>(defaultsRoute + '/' + segment(app.trim()), {
    method: 'PUT', body: { version, ...launchChanges(before, edits) },
  });
}

export function removeEntry(route: typeof defaultsRoute | typeof alertsRoute, name: string, version: string) {
  return hubRequest(route + '/' + segment(name), { method: 'DELETE', body: { version } });
}
