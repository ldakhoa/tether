export interface TokenInfo {
  id: string;
  name: string;
  host: string | null;
  write: boolean;
  devices: boolean;
  operations?: boolean;
  admin?: boolean;
  last_used?: number | null;
  created?: number | null;
  expires: number | null;
  expired: boolean;
}

export interface TokenSettings {
  owner: string;
  role: string;
  items: TokenInfo[];
  create: (button: HTMLButtonElement, fields: NonNullable<ReturnType<typeof tokenRequest>>) => Promise<boolean>;
  revoke: (button: HTMLButtonElement, id: string) => Promise<boolean>;
}

export const accessOptions = [
  { value: 'view', label: 'Read only', hint: 'Read the fleet, builds and run reports without changing them.' },
  { value: 'write', label: 'Build write', hint: 'Read the fleet, upload builds and publish reviews and run reports. No device control.' },
  { value: 'devices', label: 'Device control', hint: 'Read screens, send input, start or shut down virtual devices and request installs. Mac approvals still apply. No build writes.' },
  { value: 'host', label: 'Connect a Mac', hint: 'Register a Mac under this name. Give the token only to the person operating that Mac.' },
  { value: 'operations', label: 'Operations', hint: 'Read booking history, events and usage. No changes or device access.' },
  { value: 'administrator', label: 'Administrator', hint: 'Manage the hub remotely, including releasing holds and revoking tokens. Requires admin-tokens on the hub computer.' },
];

export function allowedAccess(role: string) {
  const writer = role === 'admin' || role === 'developer' || role === 'qa';
  return accessOptions.filter(option => role === 'admin' || option.value === 'view'
    || (writer && ['write', 'devices'].includes(option.value)));
}

export function tokenRequest(role: string, name: string, access: string, lifetime: string, custom: string) {
  if (!name.trim() || name.length > 60 || !allowedAccess(role).some(option => option.value === access)) return null;
  const raw = lifetime === 'custom' ? custom : lifetime;
  const days = lifetime === 'never' ? null : Number(raw);
  if (days !== null && (!/^\d{1,3}$/.test(raw) || days < 1 || days > 365)) return null;
  if (access === 'administrator') {
    if (days === null || days > 90) return null;
    return { name: name.trim(), days, administrator: true as const };
  }
  return { name: name.trim(), days, ...(access === 'operations' ? { operations: true } : {}), host: access === 'host', write: access === 'write', devices: access === 'devices' };
}

export function tokenStatus(token: TokenInfo, now: number) {
  if (token.expired || (token.expires !== null && token.expires <= now)) return 'expired';
  if (token.expires === null) return 'permanent';
  return token.expires <= now + 7 * 86400 ? 'soon' : 'active';
}

export function filterTokens(tokens: TokenInfo[], term: string, filter: string, now: number) {
  const text = term.trim().toLowerCase();
  return tokens.filter(token => {
    const status = tokenStatus(token, now);
    return token.name.toLowerCase().includes(text) && (!filter || (filter === 'active' ? status !== 'expired' : status === filter));
  });
}
