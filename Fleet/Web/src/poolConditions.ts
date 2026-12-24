export interface DeviceProfile {
  session_id: string;
  model: string;
  os_version: string;
  traits: string;
  disposable_qa?: boolean;
}

export interface Conditions {
  tags?: string[];
  lab_phones?: string[];
  limits?: { ports?: (number | string)[] };
  profiles?: DeviceProfile[];
}

export function editConditions(rule: Conditions) {
  const ports = rule.limits?.ports;
  return {
    tags: rule.tags?.join(', ') ?? '',
    phones: rule.lab_phones?.join(', ') ?? '',
    restricted: ports != null,
    ports: ports?.join(', ') ?? '',
    profiles: rule.profiles ?? [],
  };
}

export type ConditionDraft = ReturnType<typeof editConditions>;

function list(value: string) {
  return value.trim() ? value.split(',').map(part => part.trim()) : [];
}

function portList(value: string) {
  const ports = list(value);
  if (ports.length > 32) throw Error('Enter at most 32 ports or ranges.');
  return ports.map(entry => {
    const match = /^(\d+)(?:-(\d+))?$/.exec(entry);
    const first = Number(match?.[1]);
    const last = Number(match?.[2] ?? first);
    if (!match || first < 1024 || last > 65535 || first > last) {
      throw Error('Enter ports from 1024 to 65535. Separate ports or ranges with commas.');
    }
    return first === last ? first : first + '-' + last;
  });
}

/** A missing port list follows the Mac. An empty list blocks every port. */
export function readConditions(initial: Conditions, draft: ConditionDraft, mode: string): Conditions {
  const tags = list(draft.tags);
  if (tags.length > 16 || tags.some(tag => !/^[a-z0-9][a-z0-9._-]{0,31}$/.test(tag))) {
    throw Error('Use up to 16 device tags. Start each with a lowercase letter or digit.');
  }
  const phones = list(draft.phones);
  if (phones.length && mode !== 'agents_only') {
    throw Error('Choose Agents only or clear the lab phone list before changing the Mac mode.');
  }
  if (phones.length > 256 || phones.some(entry => !/^(?:lab-(?:ios|android)-[a-f0-9]{8}|tag:[a-z0-9_-]{1,32})$/.test(entry))) {
    throw Error('Use up to 256 enrolled aliases or tags such as tag:qa.');
  }
  const sessions = new Set<string>();
  for (const [index, profile] of draft.profiles.entries()) {
    if (!/^[A-Za-z0-9_-]{43}$/.test(profile.session_id) || sessions.has(profile.session_id)) {
      throw Error('Profile ' + (index + 1) + ' needs a unique 43-character session ID.');
    }
    sessions.add(profile.session_id);
    if (!profile.model.trim() || !profile.os_version.trim() || !profile.traits.trim()) {
      throw Error('Enter the model, system version and traits for profile ' + (index + 1) + '.');
    }
  }
  const limits = { ...initial.limits };
  if (draft.restricted) limits.ports = portList(draft.ports);
  else delete limits.ports;
  return {
    ...(tags.length || initial.tags ? { tags } : {}),
    ...(phones.length || initial.lab_phones ? { lab_phones: phones } : {}),
    ...(draft.profiles.length || initial.profiles ? { profiles: draft.profiles } : {}),
    ...(Object.keys(limits).length ? { limits } : {}),
  };
}
