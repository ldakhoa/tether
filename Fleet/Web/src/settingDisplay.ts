import type { Setting } from './hubSettings.ts';

// Keep the hub's keys and values intact for search, editing and review.
const sections: Record<string, Record<string, string>> = {
  'Bookings and queues': {
    'lease-default': 'Default booking length',
    'lease-max': 'Maximum booking length',
    'lease-idle': 'Idle hold timeout',
    'session-grace': 'Reconnect window',
    'queue-per-mac': 'Waiting requests per Mac',
    'queue-per-account': 'Waiting requests per account per Mac',
    'queue-wait': 'Default wait',
    'queue-wait-max': 'Maximum wait',
    'devices-per-account': 'Devices per account',
    'ios-devices-per-account': 'iOS and iPadOS devices per account',
    'android-devices-per-account': 'Android devices per account',
    routing: 'Device selection',
    'inspection-release-wait': 'Inspection release timeout',
  },
  'Access and permissions': {
    'web-administration': 'Web administration',
    'admin-tokens': 'Administrator tokens',
    'cli-logins': 'Command-line sign-in',
    'component-installs': 'System downloads',
    'component-ios': 'Allowed iOS versions',
    'component-android': 'Allowed Android images',
    'agents-only-macs': 'Restrict agents to dedicated Macs',
    'admission-command': 'Access check program',
    'admission-timeout': 'Access check timeout',
    TETHER_HUB_REQUIRE_DEVICE_POOLS: 'Device pool requirement',
    TETHER_HUB_ADMIN_EMAIL: 'Initial administrator email',
    TETHER_HUB_ADMIN_PASSWORD: 'Initial administrator password',
  },
  'Builds and recordings': {
    TETHER_MAX_BUILD_BYTES: 'Build upload limit',
    'build-unpacked-max': 'Unpacked build limit',
    'min-free-disk': 'Free space after upload',
    TETHER_BUILD_TTL_DAYS: 'Scheduled deletion delay',
    'recording-limit': 'Save browser recordings at',
    TETHER_MAX_RECORDING_BYTES: 'Recording upload limit',
    TETHER_MAX_COMMENT_BYTES: 'Comment size limit',
  },
  'Macs and devices': {
    'load-limit': 'CPU and memory limit',
    'agent-devices': 'Devices per Mac for agents',
    'host-reply-wait': 'Mac response timeout',
    'host-retention': 'Remove offline Macs after',
    'removed-devices': 'Show recently removed devices for',
  },
  'History and logs': {
    'booking-records': 'Keep ended bookings for',
    'booking-records-max': 'Maximum booking records',
    'load-history': 'Mac load history',
    'event-days': 'Event history',
    'usage-days': 'Usage history',
    'log-level': 'Log level',
  },
  'Network and folders': {
    listen: 'Listen address',
    'public-origin': 'Public URL',
    https: 'HTTPS address',
    'trusted-proxies': 'Trusted proxies',
    tunnel: 'SSH tunnel',
    'state-dir': 'Data folder',
    'web-root': 'Web folder',
  },
  Mail: {
    TETHER_HUB_SMTP_CONFIG: 'Mail settings file',
    TETHER_HUB_SMTP_HOST: 'Mail server',
    TETHER_HUB_SMTP_FROM: 'Sender address',
    TETHER_HUB_SMTP_PORT: 'Mail server port',
    TETHER_HUB_SMTP_SECURE: 'Connection security',
    TETHER_HUB_SMTP_USER: 'Mail account',
    TETHER_HUB_SMTP_PASSWORD_FILE: 'Password file',
    TETHER_HUB_SMTP_CA_FILE: 'Trusted certificate file',
    TETHER_HUB_SMTP_PASSWORD: 'SMTP password (unsupported)',
    TETHER_HUB_SMTP_PASS: 'SMTP pass (unsupported)',
  },
  'Configuration files': {
    'access.json': 'Access',
    'alerts.json': 'Alerts',
    'device-pools.json': 'Device pools',
    'launch-defaults.json': 'App launch defaults',
    'review-hooks.json': 'Review webhooks',
    'sign-in-proxy.json': 'Sign-in proxy',
  },
};

const labels = new Map(Object.values(sections).flatMap(group => Object.entries(group)));

export function settingName(row: Setting) {
  return labels.get(row.key) ?? row.key;
}

export function settingGroups(rows: Setting[]) {
  const remaining = new Map(rows.map(row => [row.key, row]));
  const groups = Object.entries(sections).map(([name, entries]) => {
    const items: Setting[] = [];
    for (const key of Object.keys(entries)) {
      const row = remaining.get(key);
      if (row) items.push(row);
      remaining.delete(key);
    }
    return { name, items };
  });
  // A newer hub can introduce settings the installed dashboard hasn't named yet.
  groups.push({ name: 'Other settings', items: [...remaining.values()] });
  return groups.filter(group => group.items.length);
}

function quantity(amount: string, unit: string) {
  return amount + ' ' + unit + (amount === '1' ? '' : 's');
}

const words = new Map([
  ['on', 'On'], ['off', 'Off'], ['auto', 'Automatic'], ['set', 'Set'], ['not set', 'Not set'],
  ['any', 'Any'], ['none', 'None'], ['administrators', 'Administrators'], ['bookings', 'Bookings and administrators'],
  ['list', 'List order'], ['warm', 'Started devices first'],
  ['none: a client states its length', 'Set by the client'], ['none: loopback names only', 'Local only'],
  ['the build size limit', 'Same as upload limit'],
]);

export function settingValue(row: Setting, value = row.value) {
  if (!value) return 'Empty';
  if (!labels.has(row.key)) return value;
  if (row.key === 'trusted-proxies' && value.includes(',')) return value.split(',').length + ' addresses';
  if (/^\d+$/.test(value)) {
    if (row.key === 'load-limit') return value + '%';
    if (row.key === 'recording-limit') return value + ' MiB';
    if (['load-history', 'event-days', 'usage-days', 'TETHER_BUILD_TTL_DAYS'].includes(row.key)) return quantity(value, 'day');
    if (row.key.startsWith('TETHER_MAX_') && row.key.endsWith('_BYTES')) {
      const bytes = BigInt(value);
      for (const [unit, size] of [['GiB', 1073741824n], ['MiB', 1048576n], ['KiB', 1024n]] as const) {
        if (bytes && bytes % size === 0n) return bytes / size + ' ' + unit;
      }
      return quantity(value, 'byte');
    }
  }
  if (row.kind === 'span' || row.kind === 'days') {
    const match = /^(\d+)(s|m|h|d)$/.exec(value);
    if (match) return quantity(match[1], { s: 'second', m: 'minute', h: 'hour', d: 'day' }[match[2]]!);
  }
  if (row.kind === 'size') return value.replace(/^(\d+)([KMGT]i?B)$/i, '$1 $2');
  return words.get(value) ?? value;
}
