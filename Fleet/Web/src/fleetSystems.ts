import { hubRequest, segment } from './hubRequest.ts';

export const componentsRoute = '/api/components';
export const baselinesRoute = '/api/v1/admin/baselines';

export interface Component {
  platform: 'ios' | 'android';
  version: string;
  tag?: string;
  build?: string;
  abi?: string;
  state: string;
  size_bytes: number;
  devices: { tether: number; others: number };
}

export interface Operation {
  id: string;
  action: 'list' | 'remove' | 'install';
  component?: string;
  name?: string;
  origin: string;
  started_at: number;
  settled: boolean;
  hosts: {
    id: string; name: string; result: string; phase?: string; percent?: number;
    message?: string; components?: Component[]; unavailable?: string[];
  }[];
}

export interface Systems {
  settings: { installs: string; ios: string; android: string };
  hosts: {
    id: string; name: string; connected: boolean; installs: string | null; accepts_android_licences: boolean | null;
    running: { id: string; component: string; phase: string; percent?: number }[];
  }[];
  requests: Operation[];
}

export interface Selection {
  hosts: string[];
  platform: 'ios' | 'android';
  version: string;
  tag: string;
  seconds: number;
}

export function componentRequest(selection: Selection, action: Operation['action'], reviewed?: Operation) {
  const hosts = [...new Set(selection.hosts)];
  if (!hosts.length) throw Error('Choose at least one Mac.');
  const { version, tag, platform, seconds } = selection;
  if (action !== 'list' && !version.trim()) throw Error('Enter a system version.');
  if (action === 'install' && (!Number.isInteger(seconds) || seconds < 300 || seconds > 21600)) {
    throw Error('Allow 300 to 21,600 seconds for installation.');
  }
  const ios = version.trim().split('.');
  if (ios.length === 1) ios.push('0');
  if (ios.length === 3 && ios[2] === '0') ios.pop();
  const expected = platform === 'android' ? 'android-' + version.trim() + '-' + tag : 'ios-' + ios.join('.');
  if (reviewed && (reviewed.component !== expected || action !== 'remove' || reviewed.action !== 'remove' || !reviewed.settled ||
    hosts.length !== reviewed.hosts.length || hosts.some(id =>
      !reviewed.hosts.some(row => row.id === id && row.result === 'would_remove')))) {
    throw Error('Choose only Macs that can remove this system and preview again.');
  }
  return hubRequest<Operation>(componentsRoute, { body: {
    hosts, action, platform,
    ...(action !== 'list' && { version: version.trim(), ...(platform === 'android' && { tag }) }),
    ...(action === 'install' && { seconds }),
    ...(action === 'remove' && !reviewed && { dry_run: true }),
  } });
}

export interface Baseline {
  name: string; version: number; digest: string; platform: string; kind: string; stale?: string; workers: number;
  hosts: { host: string; host_name: string; removes: boolean }[];
}

export async function removeBaseline(row: Baseline, host: string, apply: boolean) {
  const baseline = row.name + '@' + row.version;
  if (!row.hosts.some(item => item.host === host && item.removes)) throw Error('This Mac does not allow removal.');
  if (apply) {
    const current = await hubRequest<{ items: Baseline[] }>(baselinesRoute);
    if (!current.items.some(item => item.name === row.name && item.version === row.version &&
      item.digest === row.digest && item.hosts.some(choice => choice.host === host && choice.removes))) {
      throw Error('This version changed. Review the saved devices again.');
    }
  }
  return hubRequest<{ result: string; host: string; baseline: string }>(
    '/api/v1/admin/hosts/' + segment(host) + '/baselines/remove', { body: { baseline, ...(apply && { apply }) } });
}
