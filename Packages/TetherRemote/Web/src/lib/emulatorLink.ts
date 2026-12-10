// What the Settings tab shows and sends for an Android emulator's battery, network link and
// cellular radio, kept apart from the components so the page tests can check it.

/** `network_speed` as `get_device_settings` reports it in JSON. */
export interface NetworkSpeedValue {
  preset: string | null;
  upload_kbps: number;
  download_kbps: number;
}

/** `network_latency` as `get_device_settings` reports it in JSON. */
export interface NetworkLatencyValue {
  preset: string | null;
  minimum_ms: number;
  maximum_ms: number;
}

/** The fastest link and the longest delay the emulator accepts; 0 means no limit or no delay. */
export const MAX_NETWORK_KBPS = 10_000_000;
export const MAX_NETWORK_LATENCY_MS = 10_000;

const CHARGER_LABELS: Record<string, string> = { none: 'Not Plugged In', ac: 'AC Charger' };
const STATUS_LABELS: Record<string, string> = {
  unknown: 'Unknown',
  charging: 'Charging',
  discharging: 'Discharging',
  'not-charging': 'Not Charging',
  full: 'Full',
};
const HEALTH_LABELS: Record<string, string> = {
  good: 'Good',
  overheat: 'Overheated',
  dead: 'Dead',
  overvoltage: 'Over Voltage',
  failure: 'Failure',
};
const SPEED_LABELS: Record<string, string> = {
  full: 'No Limit',
  gsm: 'GSM',
  hscsd: 'HSCSD',
  gprs: 'GPRS',
  umts: 'UMTS',
  edge: 'EDGE',
  hsdpa: 'HSDPA',
  lte: 'LTE',
  evdo: 'EVDO',
};
const LATENCY_LABELS: Record<string, string> = { none: 'None', umts: 'UMTS', edge: 'EDGE', gsm: 'GSM' };
const CELLULAR_LABELS: Record<string, string> = {
  home: 'Home',
  roaming: 'Roaming',
  searching: 'Searching',
  denied: 'Denied',
  off: 'Off',
};
const SIGNAL_NAMES = ['None', 'Poor', 'Moderate', 'Good', 'Great'];

/** The signal strengths `signal_strength` takes, weakest first. */
export const SIGNAL_LEVELS = SIGNAL_NAMES.map((_, level) => level);

/** How long after a new signal strength the settings are read again: the device can take
 * half a minute to show it, and may not keep it. */
export const SIGNAL_RECHECK_MS = 31_000;

/** A menu title for how data or voice is registered. */
export function cellularStateLabel(state: string) {
  return CELLULAR_LABELS[state] ?? state;
}

/** "0 (None)" to "4 (Great)", with Android's names for the levels. */
export function signalLevelLabel(level: number) {
  const name = SIGNAL_NAMES[level];
  return name ? `${level} (${name})` : String(level);
}

/** A menu title for one of the battery settings' choices. */
export function batteryChoiceLabel(setting: 'charger' | 'battery_status' | 'battery_health', choice: string) {
  const labels = setting === 'charger' ? CHARGER_LABELS : setting === 'battery_status' ? STATUS_LABELS : HEALTH_LABELS;
  return labels[choice] ?? choice;
}

function kbps(value: number) {
  return value === 0 ? '∞' : `${Number(value.toFixed(1))}`;
}

/** A menu title for a speed preset name. */
export function speedPresetLabel(preset: string) {
  return SPEED_LABELS[preset] ?? preset.toUpperCase();
}

/** A menu title for a latency preset name. */
export function latencyPresetLabel(preset: string) {
  return LATENCY_LABELS[preset] ?? preset.toUpperCase();
}

/** How the current speed reads: its preset, or "1000 ↑ 500 ↓ kbps" for custom values. */
export function speedLabel(speed: NetworkSpeedValue) {
  if (speed.preset) return speedPresetLabel(speed.preset);
  return `${kbps(speed.upload_kbps)} ↑ ${kbps(speed.download_kbps)} ↓ kbps`;
}

/** How the current delay reads: its preset, "250 ms", or "100–300 ms" for a range. */
export function latencyLabel(latency: NetworkLatencyValue) {
  if (latency.preset) return latencyPresetLabel(latency.preset);
  return latency.minimum_ms === latency.maximum_ms
    ? `${latency.minimum_ms} ms`
    : `${latency.minimum_ms}–${latency.maximum_ms} ms`;
}

/** The speed presets in menu order, unlimited first and then fastest to slowest. */
export function speedPresetOrder(choices: readonly string[]) {
  return [...choices].reverse();
}

function number(text: string) {
  const trimmed = text.trim();
  return trimmed === '' ? NaN : Number(trimmed);
}

/**
 * The `network_speed` value for custom upload and download speeds in kbps, or the reason it
 * cannot be sent. Each is 0 (no limit) or from 1 to 10,000,000.
 */
export function customSpeed(upload: string, download: string): { value: string } | { error: string } {
  const up = number(upload);
  const down = number(download);
  const valid = (kbps: number) => Number.isFinite(kbps) && (kbps === 0 || (kbps >= 1 && kbps <= MAX_NETWORK_KBPS));
  if (!valid(up) || !valid(down)) {
    return { error: `Enter each speed in kbps: 0 for no limit, or 1 to ${MAX_NETWORK_KBPS.toLocaleString('en-US')}.` };
  }
  return { value: `${up}:${down}` };
}

/**
 * The `network_latency` value for a custom delay range in whole milliseconds, or the reason it
 * cannot be sent. Both are from 0 to 10,000 and the minimum is not above the maximum.
 */
export function customLatency(minimum: string, maximum: string): { value: string } | { error: string } {
  const min = number(minimum);
  const max = number(maximum);
  const valid = (ms: number) => Number.isInteger(ms) && ms >= 0 && ms <= MAX_NETWORK_LATENCY_MS;
  if (!valid(min) || !valid(max)) {
    return { error: `Enter whole milliseconds from 0 to ${MAX_NETWORK_LATENCY_MS.toLocaleString('en-US')}.` };
  }
  if (min > max) return { error: 'The minimum delay must not be longer than the maximum.' };
  return { value: `${min}:${max}` };
}
