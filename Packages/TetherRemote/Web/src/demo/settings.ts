// The device settings, location and language tools. Each kind of device supports what a real one
// of its kind does, and says why it cannot do the rest; a change is remembered, and only the
// appearance changes what is drawn.

import { json, type ToolOutput } from './network.ts';
import { refused, said } from './memory.ts';
import type { DeviceSpec } from './screens.ts';
import type { ToolDevice } from './tools.ts';

export const TEXT_SIZES = ['extra-small', 'small', 'medium', 'large', 'extra-large', 'extra-extra-large',
  'extra-extra-extra-large', 'accessibility-medium', 'accessibility-large', 'accessibility-extra-large',
  'accessibility-extra-extra-large', 'accessibility-extra-extra-extra-large'];

const CHOICES: Record<string, string[]> = {
  appearance: ['light', 'dark'],
  text_size: TEXT_SIZES,
  increase_contrast: [],
  reduce_motion: [],
  reduce_transparency: [],
  show_borders: [],
  voice_over: [],
  slow_animations: [],
  color_filter: ['none', 'grayscale', 'protanopia', 'deuteranopia', 'tritanopia'],
  liquid_glass: [],
  volume: [],
  battery_level: [],
  charger: ['none', 'ac'],
  battery_status: ['unknown', 'charging', 'discharging', 'not-charging', 'full'],
  battery_health: ['good', 'overheat', 'dead', 'overvoltage', 'failure'],
  network_speed: ['gsm', 'hscsd', 'gprs', 'umts', 'edge', 'hsdpa', 'lte', 'evdo', 'full'],
  network_latency: ['none', 'umts', 'edge', 'gsm'],
  cellular_data: ['home', 'roaming', 'searching', 'denied', 'off'],
  cellular_voice: ['home', 'roaming', 'searching', 'denied', 'off'],
  signal_strength: [],
};

const SWITCHES = new Set(['increase_contrast', 'reduce_motion', 'reduce_transparency', 'show_borders', 'voice_over', 'slow_animations']);

const SPEEDS: Record<string, [number, number]> = {
  gsm: [14.4, 14.4], hscsd: [14.4, 57.6], gprs: [28.8, 57.6], umts: [384, 384], edge: [473.6, 473.6],
  hsdpa: [5760, 13980], lte: [58000, 173000], evdo: [75000, 280000], full: [0, 0],
};
const LATENCIES: Record<string, [number, number]> = { none: [0, 0], umts: [35, 200], edge: [80, 400], gsm: [150, 550] };

const EMULATOR_ONLY = 'Only an Android emulator has an emulated battery, network link and cellular radio.';
/** What an iOS simulator does not do, in Tether's words. */
const NOT_ON_IOS: Record<string, string> = {
  voice_over: 'The iOS Simulator cannot run the VoiceOver screen reader. Use Accessibility Inspector instead.',
  color_filter: 'The iOS Simulator\'s display does not apply colour filters.',
};
const ON_ANDROID = new Set(['appearance', 'text_size', 'reduce_motion', 'slow_animations', 'increase_contrast', 'color_filter',
  'volume', 'battery_level', 'charger', 'battery_status', 'battery_health', 'network_speed', 'network_latency',
  'cellular_data', 'cellular_voice', 'signal_strength']);
const ON_IOS = new Set(['appearance', 'text_size', 'liquid_glass', 'increase_contrast', 'reduce_motion', 'reduce_transparency',
  'show_borders', 'slow_animations', 'volume']);

/** Whether an iOS simulator's Liquid Glass is clear or tinted only, as before iOS 27. */
export function glassTintOnly(spec: DeviceSpec): boolean {
  return spec.platform === 'ios' && Number.parseInt(spec.osVersion, 10) < 27;
}

function unsupportedReason(spec: DeviceSpec, setting: string): string | null {
  if (spec.platform === 'android') {
    return ON_ANDROID.has(setting) ? null : 'Android does not expose this setting to Tether.';
  }
  return ON_IOS.has(setting) ? null : NOT_ON_IOS[setting] ?? EMULATOR_ONLY;
}

/** A device's settings as they start; a setting it cannot change has no value. */
export function initialSettings(spec: DeviceSpec): Record<string, unknown> {
  const start: Record<string, unknown> = {
    text_size: 'large',
    increase_contrast: false,
    reduce_motion: false,
    reduce_transparency: false,
    show_borders: false,
    slow_animations: false,
    color_filter: 'none',
    liquid_glass: glassTintOnly(spec) ? 0 : 0.5,
    volume: 0.5,
    battery_level: 100,
    charger: 'ac',
    battery_status: 'charging',
    battery_health: 'good',
    network_speed: { preset: 'full', upload_kbps: 0, download_kbps: 0 },
    network_latency: { preset: 'none', minimum_ms: 0, maximum_ms: 0 },
    cellular_data: 'home',
    cellular_voice: 'home',
    signal_strength: 4,
  };
  return Object.fromEntries(Object.entries(start).filter(([name]) => unsupportedReason(spec, name) === null));
}

export function readSettings(device: ToolDevice): ToolOutput {
  const settings: Record<string, unknown> = {
    location: {
      value: device.location, supported: true, reason: null, choices: [],
    },
  };
  for (const [name, choices] of Object.entries(CHOICES)) {
    const reason = unsupportedReason(device.spec, name);
    settings[name] = {
      value: name === 'appearance' ? device.appearance : device.settings[name] ?? null,
      supported: reason === null,
      reason,
      choices,
    };
  }
  return said(json({
    settings,
    locale: { ...device.memory.locale, supported: true, reason: null },
    liquidGlassTintOnly: glassTintOnly(device.spec),
    readError: null,
  }));
}

function pair(text: string): [number, number] | null {
  const parts = text.split(':');
  if (parts.length !== 2) return null;
  const [a, b] = parts.map(Number);
  return Number.isFinite(a) && Number.isFinite(b) ? [a, b] : null;
}

/** A value as the answer of a change writes it. */
function written(name: string, value: unknown): string {
  if (typeof value === 'boolean') return value ? 'on' : 'off';
  if (name === 'battery_level') return `${value}%`;
  if (name === 'network_speed') {
    const speed = value as { preset: string | null; upload_kbps: number; download_kbps: number };
    return speed.preset ?? `${speed.upload_kbps} kbit/s up, ${speed.download_kbps} kbit/s down`;
  }
  if (name === 'network_latency') {
    const latency = value as { preset: string | null; minimum_ms: number; maximum_ms: number };
    return latency.preset ?? `${latency.minimum_ms} to ${latency.maximum_ms} ms`;
  }
  return String(value);
}

export function setSetting(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const name = typeof args.setting === 'string' ? args.setting : '';
  if (!Object.hasOwn(CHOICES, name)) {
    return refused(`set_device_setting: the demo changes ${Object.keys(CHOICES).join(', ')}.`);
  }
  const reason = unsupportedReason(device.spec, name);
  if (reason) return refused(`set_device_setting: ${reason}`);
  const raw = args.value;
  const text = typeof raw === 'string' ? raw.trim().toLowerCase() : null;
  const number = typeof raw === 'number' ? raw : text !== null && text !== '' ? Number(text) : Number.NaN;
  const invalid = () => refused(`set_device_setting: ${name} cannot be ${raw === undefined || raw === null ? 'empty' : String(raw)}.`);
  let value: unknown;
  switch (name) {
    case 'appearance': {
      if (text !== 'light' && text !== 'dark') return invalid();
      const refusal = device.setAppearance(text);
      if (refusal) return refused(`set_device_setting: ${refusal}`);
      value = text;
      break;
    }
    case 'liquid_glass':
      if (!(number >= 0 && number <= 1)) return invalid();
      value = glassTintOnly(device.spec) ? Math.round(number) : number;
      break;
    case 'volume':
      if (!(number >= 0 && number <= 1)) return invalid();
      value = number;
      break;
    case 'battery_level':
      if (!(Number.isInteger(number) && number >= 0 && number <= 100)) return invalid();
      value = number;
      break;
    case 'signal_strength':
      if (!(Number.isInteger(number) && number >= 0 && number <= 4)) return invalid();
      value = number;
      break;
    case 'network_speed': {
      const speed = text && SPEEDS[text] ? SPEEDS[text] : text ? pair(text) : Number.isFinite(number) ? [number, number] : null;
      if (!speed || speed[0] < 0 || speed[1] < 0) return invalid();
      const preset = Object.entries(SPEEDS).find(([, entry]) => entry[0] === speed[0] && entry[1] === speed[1])?.[0] ?? null;
      value = { preset, upload_kbps: speed[0], download_kbps: speed[1] };
      break;
    }
    case 'network_latency': {
      const latency = text && LATENCIES[text] ? LATENCIES[text] : text ? pair(text) : Number.isInteger(number) ? [number, number] : null;
      if (!latency || latency[0] < 0 || latency[1] < latency[0]) return invalid();
      const preset = Object.entries(LATENCIES).find(([, entry]) => entry[0] === latency[0] && entry[1] === latency[1])?.[0] ?? null;
      value = { preset, minimum_ms: latency[0], maximum_ms: latency[1] };
      break;
    }
    default:
      if (SWITCHES.has(name)) {
        if (raw === true || text === 'on' || text === 'true') value = true;
        else if (raw === false || text === 'off' || text === 'false') value = false;
        else return invalid();
      } else {
        if (!text || !CHOICES[name].includes(text)) return invalid();
        value = text;
      }
  }
  if (name !== 'appearance') device.settings[name] = value;
  const shown = written(name, value);
  return said(`Set ${name} to ${shown} on ${device.name}. The device reports ${name}: ${shown}.`);
}

/** A number without a needless ".0", at most six decimals. */
function degrees(value: number): string {
  const text = value.toFixed(6).replace(/\.?0+$/, '');
  return text === '-0' ? '0' : text;
}

function place(latitude: unknown, longitude: unknown): { latitude: number; longitude: number } | null {
  return typeof latitude === 'number' && typeof longitude === 'number'
    && Math.abs(latitude) <= 90 && Math.abs(longitude) <= 180 ? { latitude, longitude } : null;
}

export function setLocation(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const location = place(args.latitude, args.longitude);
  if (!location) return refused('set_location: latitude must be from -90 to 90 and longitude from -180 to 180.');
  device.location = location;
  return said(`Set the location of ${device.name} to ${degrees(location.latitude)}, ${degrees(location.longitude)}. Apps see it until clear_location.`);
}

export function clearLocation(device: ToolDevice): ToolOutput {
  device.location = null;
  return said(`Cleared the simulated location of ${device.name}; it uses its own location again.`);
}

/** A route is not travelled: the device is left at its start. */
export function playRoute(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const points = Array.isArray(args.points) ? args.points : [];
  const route = points.map((point) => {
    const entry = point as { latitude?: unknown; longitude?: unknown } | [unknown, unknown] | null;
    if (Array.isArray(entry)) return place(entry[0], entry[1]);
    return place(entry?.latitude, entry?.longitude);
  });
  if (route.length < 2 || route.some((point) => point === null)) {
    return refused('play_route: a route needs at least two points, each a latitude and a longitude.');
  }
  device.location = route[0];
  return said(`The demo does not travel the route: ${device.name} is left at the first of its ${route.length} points.`);
}

export function setLanguage(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const language = typeof args.language === 'string' ? args.language.trim() : '';
  const region = typeof args.region === 'string' ? args.region.trim().toUpperCase() : '';
  if (!language && !region) return refused('set_device_language: give a language, a region or both.');
  if ((language && !/^[a-z]{2,3}(-[A-Za-z]{2,4})?$/.test(language)) || (region && !/^([A-Z]{2}|\d{3})$/.test(region))) {
    return refused('set_device_language: a language is a code such as fr or zh-Hans, and a region one such as FR.');
  }
  const next = { language: language || device.memory.locale.language, region: region || device.memory.locale.region };
  device.memory.locale = next;
  return said(`Set the language of ${device.name} to ${next.language} and the region to ${next.region}. The demo’s screens stay in English.`);
}
