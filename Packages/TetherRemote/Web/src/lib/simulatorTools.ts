import type { Rect, RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export const CAMERA_MIRRORS = ['auto', 'on', 'off'] as const;
export type CameraMirror = typeof CAMERA_MIRRORS[number];

export function parseCameraFeed(result: RemoteResult) {
  const value = parseJSON<{ source?: unknown; mirror?: unknown } | null>(result, 'camera state');
  if (typeof value?.source !== 'string' || !CAMERA_MIRRORS.some((mode) => mode === value.mirror)) {
    throw new Error('Tether sent an invalid camera state.');
  }
  return { source: value.source, mirror: value.mirror as CameraMirror };
}

export const CA_DEBUG_OPTIONS = [
  ['color_blended', 'Color Blended Layers'],
  ['color_copies', 'Color Copied Images'],
  ['color_misaligned', 'Color Misaligned Images'],
  ['color_offscreen', 'Color Offscreen Rendered'],
  ['slow_animations', 'Slow Animations'],
] as const;

export type CADebugOption = typeof CA_DEBUG_OPTIONS[number][0];

// Like the Mac's Core Animation menu, remember successful changes while the simulator runs.
// Only Slow Animations can also be read back from device settings.
const debugByDevice = new Map<string, Partial<Record<CADebugOption, boolean>>>();

export function debugOptions(deviceId: string) {
  return debugByDevice.get(deviceId) ?? {};
}

export function rememberDebugOption(deviceId: string, option: CADebugOption, enabled: boolean) {
  const next = { ...debugOptions(deviceId), [option]: enabled };
  debugByDevice.set(deviceId, next);
  return next;
}

export function keepDebugOptions(running: ReadonlySet<string>) {
  for (const deviceId of debugByDevice.keys()) {
    if (!running.has(deviceId)) debugByDevice.delete(deviceId);
  }
}

export interface PermissionEntry {
  bundle_id: string;
  service: string;
  authorization: string;
}

export function parsePermissions(result: RemoteResult): PermissionEntry[] {
  const value = parseJSON<{ entries?: Array<Partial<PermissionEntry> | null> } | null>(result, 'permissions list');
  if (!Array.isArray(value?.entries)) throw new Error('Tether sent an invalid permissions list.');
  return value.entries.filter((entry): entry is PermissionEntry =>
    typeof entry?.bundle_id === 'string' && typeof entry.service === 'string' && typeof entry.authorization === 'string');
}

export interface DeliveredNotification {
  id: string;
  date: string;
  title: string;
  subtitle: string;
  body: string;
}

export function parseNotifications(result: RemoteResult, bundleId: string): DeliveredNotification[] {
  const data = parseJSON<{ bundle_id?: string; count?: number; notifications?: DeliveredNotification[] } | null>(
    result, 'delivered notifications',
  );
  if (data?.bundle_id !== bundleId || !Array.isArray(data.notifications) || data.count !== data.notifications.length
    || data.notifications.some((row) => !row || typeof row.id !== 'string' || typeof row.date !== 'string' || !Number.isFinite(Date.parse(row.date))
      || typeof row.title !== 'string' || typeof row.subtitle !== 'string' || typeof row.body !== 'string')) {
    throw new Error('Tether sent an invalid list of delivered notifications.');
  }
  return data.notifications.sort((a, b) => Date.parse(b.date) - Date.parse(a.date));
}

export function clearedNotifications(result: RemoteResult, bundleId: string): number {
  const data = parseJSON<{ bundle_id?: string; cleared?: number } | null>(result, 'notification reply');
  if (data?.bundle_id !== bundleId || typeof data.cleared !== 'number' || !Number.isSafeInteger(data.cleared) || data.cleared < 0) {
    throw new Error('Tether could not confirm how many notifications were cleared.');
  }
  return data.cleared;
}

export function parseWebViews(text: string): Array<{ id: string; label: string }> {
  return Array.from(text.matchAll(/^- (PID:\d+\/[^:\s]+): (.+)$/gm), ([, id, label]) => ({ id, label }));
}

export function filterWebConsole(text: string, level: string): string {
  if (!level) return text;
  const entries = text.split(/\n(?=\[[^\]\n]+\] )/).slice(1);
  return entries.filter((entry) => entry.toLowerCase().startsWith(`[${level}] `)).join('\n');
}

export function parseWebElementFrame(text: string): Rect | null {
  // Match the screen-space line near the end of the formatted report, below the CSS rectangle.
  const numeric = '(-?\\d+(?:\\.\\d+)?)';
  const pattern = new RegExp(`^element on the screen \\(points\\): x ${numeric}, y ${numeric}, width ${numeric}, height ${numeric}$`, 'gm');
  const match = Array.from(text.matchAll(pattern)).at(-1);
  if (!match) return null;
  const [x, y, width, height] = match.slice(1).map(Number);
  if (![x, y, width, height].every(Number.isFinite) || width <= 0 || height <= 0) return null;
  return { x, y, width, height };
}
