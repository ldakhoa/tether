import { hubRequest } from './hubRequest.ts';
import type { Conditions } from './poolConditions.ts';

export const rulesRoute = '/api/v1/admin/device-pools';
export const poolsRoute = '/api/v1/admin/pools';

export interface Pool {
  host: string;
  host_name: string;
  connected: boolean;
  draining: boolean;
  queue: { waiting: number; oldest_seconds: number | null };
  mode?: string;
  agents?: boolean;
  free?: number;
  total?: number;
}

type Token = string | { id: string; max_held?: number };
type Member = { id: string; name: string | null; person: string | null };
export interface Rule extends Conditions {
  mac: string;
  mode: string;
  tokens: Token[];
  allow?: string[];
  downloads?: boolean;
  max_lease_seconds?: number;
  [key: string]: unknown;
}
export interface Rules {
  pools: Rule[];
  names: Record<string, string[]>;
}
export interface Policy {
  version: string;
  configured: boolean;
  pools: Rule[] | null;
  names: Rules['names'];
  macs: { id: string | null; host: string; name: string; mode: string | null }[];
  tokens: Member[];
  problems: string[];
  refused?: string;
}

export const tokenId = (token: Token) => typeof token === 'string' ? token : token.id;
export const tokenName = (token: Member) => [token.person, token.name, token.id].filter(Boolean).join(' · ');

export const featureNames = new Map([
  ['screen', 'Live screen and input'],
  ['files', 'File transfer'],
  ['ports', 'Port forwarding'],
  ['egress', 'Route web traffic through the holder'],
  ['commands', 'Emulator commands'],
  ['adb', 'Android Debug Bridge (adb)'],
  ['baselines', 'Save device versions'],
]);

export function describeFeatures(allow?: string[]) {
  if (allow == null) return 'Use the Mac’s permissions. Saving device versions is off.';
  if (!allow.length) return 'No hold features allowed.';
  return allow.map(key => featureNames.get(key) ?? key).join(', ');
}

export function draftRule(row: Rule, fields: Conditions, allow: string[] | undefined, lease: string): Rule {
  if (!fields || typeof fields !== 'object' || Array.isArray(fields) ||
    Object.keys(fields).some(key => !['tags', 'limits', 'profiles', 'lab_phones'].includes(key))) {
    throw Error('Device conditions cannot change access, downloads or duration.');
  }
  if (lease && (!/^[0-9]+$/.test(lease) || Number(lease) < 1 || Number(lease) > 4294967295)) {
    throw Error('Enter a whole number of seconds from 1 to 4294967295 or leave the limit blank.');
  }
  const next = { ...row };
  for (const key of ['tags', 'limits', 'profiles', 'lab_phones'] as const) delete next[key];
  Object.assign(next, fields);
  if (allow == null) delete next.allow;
  else next.allow = [...allow];
  if (lease) next.max_lease_seconds = Number(lease);
  else delete next.max_lease_seconds;
  return next;
}

export function changeRule(rules: Rules, id: string, change?: Rule): Rules {
  const pools = rules.pools.filter(row => row.mac !== id);
  if (change) {
    if (change.mac !== id) throw Error('Choose the Mac again.');
    const index = rules.pools.findIndex(row => row.mac === id);
    pools.splice(index < 0 ? pools.length : index, 0, change);
    return { pools, names: rules.names };
  }
  const names = Object.fromEntries(Object.entries(rules.names)
    .map(([name, ids]) => [name, ids.filter(item => item !== id)] as const)
    .filter(([, ids]) => ids.length));
  return { pools, names };
}

export function toggleToken(row: Rule, id: string): Rule {
  const tokens = row.tokens.some(token => tokenId(token) === id)
    ? row.tokens.filter(token => tokenId(token) !== id) : [...row.tokens, id];
  return { ...row, tokens };
}

interface Difference {
  mac: string | null;
  host: string;
  name: string;
  gained: Member[];
  gained_count: number;
  lost: Member[];
  lost_count: number;
  alone_before: Member | null;
  mode: { from: string | null; to: string | null; now: string | null };
  settings: string[];
  names_changed: boolean;
  people: string | null;
}

interface Preview {
  version: string;
  dry_run: true;
  changes: Difference[];
  problems: string[];
  losses: string[];
  needs_yes: boolean;
}

export async function previewRules(version: string, rules: Rules) {
  const body = structuredClone({ version, pools: rules.pools, names: rules.names });
  const result = await hubRequest<Preview>(rulesRoute, { method: 'PUT', body: { ...body, dry_run: true } });
  if (!result.dry_run || result.version !== version || !Array.isArray(result.changes) || !Array.isArray(result.losses)) {
    throw Error('The hub did not confirm the preview. Review the rules again.');
  }
  return { body, result };
}

export function applyRules(review: Awaited<ReturnType<typeof previewRules>>) {
  return hubRequest<Policy>(rulesRoute, {
    method: 'PUT', body: { ...review.body, ...(review.result.needs_yes && { yes: true }) },
  });
}
