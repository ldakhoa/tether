export type View = 'devices' | 'catalog' | 'saved';

export const availabilityViews = [
  { value: 'devices', label: 'Availability' },
  { value: 'catalog', label: 'Models' },
  { value: 'saved', label: 'Saved devices' },
] as const;

export const filters = {
  model: 'Exact model or key', minOs: 'Minimum OS', maxOs: 'Maximum OS', pool: 'Pool',
  kind: 'Kind (simulator or emulator)', form: 'Form', capabilities: 'Capabilities, comma-separated',
  serviceTier: 'Service tier', imageTag: 'Android image tag', tag: 'Tags, comma-separated', baseline: 'Saved name or name@version',
  require: 'Traits (e.g. abi=arm64,form=phone)',
};
export const requirements = {
  buildId: 'Build ID', sessionId: 'Session ID', revision: 'Revision',
};

export function availabilityPath(view: View, form: FormData, tokenID = '') {
  if (view === 'saved') return '/api/account/baselines';
  const query = new URLSearchParams();
  if (view === 'devices' && tokenID) query.set('tokenId', tokenID);
  for (const key of ['platform', ...Object.keys(filters), ...(view === 'devices' ? Object.keys(requirements) : [])]) {
    const field = form.get(key);
    if (typeof field === 'string' && field.trim()) query.set(key, field.trim());
  }
  const location = form.get('deviceLocation');
  if (typeof location === 'string' && location) {
    // Leave a second, conflicting requirement for the hub to refuse.
    query.set('require', [query.get('require'), 'device_location=' + location].filter(Boolean).join(','));
  }
  const path = view === 'devices' ? '/api/account/devices/explain' : '/api/account/catalog';
  return query.size ? path + '?' + query : path;
}

interface Model {
  platform: string; kind: string; model: string; osVersion: string;
  deviceLocation?: 'eu' | 'us'; image?: string; abi?: string | null;
}
export interface ModelList {
  items: (Omit<Model, 'model'> & {
    name: string; modelKey: string; form?: string; abi?: string; image: string; imageTag?: string; workers: number; open: number;
  })[];
  cut?: boolean;
}
export interface SavedList {
  items: { name: string; version: number; kind: 'recipe' | 'image'; platform: string; digest: string; stale?: string; workers: number }[];
}
export interface DeviceMatch {
  sessionId: string; displayName: string; name: string; host: string; platform: string; osVersion: string | null;
  status: string; reason: string; blockers?: { message: string; retryable: boolean }[];
  missing?: string[]; unknown?: string[]; tags?: string[]; tagSources?: Record<string, string[]>;
  traits?: { abi?: string[]; gpu?: string; form?: string; modelKey?: string; retention?: string };
  declared?: { device_location?: 'eu' | 'us' };
  conflicts?: string[]; requirements?: Record<string, {
    actual: string | string[] | null; source: string; declared?: string; stale?: boolean; supported?: boolean;
  }>;
  saveBaseline?: boolean; madeForBooking?: boolean;
}
interface Slots {
  held: number; waiting: number; left: number | null;
}
export interface Availability {
  status: string; advice: string; items: DeviceMatch[];
  slots: { account: Slots; token?: Slots };
  hosts: { host: string; state: string; capacity: string; system?: string; platforms: { platform: string; reason: string | null }[] }[];
  creatable?: (Model & { open: boolean })[];
  downloadable?: { platform: string; version: string; tag?: string; macs: number; missing: string | null };
  available?: { platform: string | null; model: string | null; osVersion: string | null }[];
}

export function slotSummary(slots: Slots) {
  return slots.held + ' held · ' + slots.waiting + ' waiting'
    + (slots.left == null ? '' : ' · ' + slots.left + ' more allowed');
}

export function deviceEvidence(row: Pick<DeviceMatch, 'traits' | 'declared' | 'conflicts' | 'requirements' | 'tags' | 'tagSources'>) {
  const traits = row.traits;
  return [
    'Form · ' + (traits?.form ?? 'Not measured'), 'Processor · ' + (traits?.abi?.join(', ') || 'Not measured'),
    'Graphics · ' + (traits?.gpu ?? 'Not measured'),
    ...(!row.requirements?.device_location && row.declared?.device_location
      ? ['Device location · ' + row.declared.device_location.toUpperCase() + ' (operator)'] : []),
    ...[traits?.modelKey, traits?.retention].filter(Boolean),
    ...(row.tags ?? []).map(tag => tag + ' · ' + (row.tagSources?.[tag] ?? ['mac']).join(' + ')),
    ...Object.entries(row.requirements ?? {}).map(([key, value]) =>
      key + ' · ' + (value.actual ?? 'Unknown') + ' (' + value.source + ')'
      + (value.declared ? ' · Declared ' + value.declared : '') + (value.stale ? ' · Stale' : '')
      + (value.supported === false ? ' · Unsupported request' : '')),
    ...(row.conflicts ?? []).map(key => 'Conflicting values for ' + key),
  ];
}

export function systemAdvice(system: NonNullable<Availability['downloadable']>) {
  const component = [system.platform, system.version, system.tag].filter(Boolean).join(' ');
  return system.missing == null
    ? component + ' can be installed for a booking that allows downloads (' + system.macs + ' eligible).'
    : component + ' cannot be installed for this booking. Check the ' + ({
      hub: 'hub’s install setting', pool: 'pool’s download permission', mac: 'Mac’s install setting',
      allowlist: 'list of allowed versions',
    }[system.missing] ?? system.missing) + '.';
}
