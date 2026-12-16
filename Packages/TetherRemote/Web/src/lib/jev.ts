import type { Device, RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export const GET_JEV = 'get_jev_settings';
export const SET_JEV = 'set_jev_settings';
export const SET_JEV_KEY = 'set_jev_api_key';

export interface JevStatus {
  bundleId: string;
  hasKey?: boolean;
  keychain: boolean;
}

export function offersJev(names: ReadonlySet<string>): boolean {
  return names.has(GET_JEV) && names.has(SET_JEV);
}

export function validBundleId(input: string): boolean {
  return /^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*$/.test(input) && !/^com\.apple\./i.test(input);
}

export function jevStatus(reply: RemoteResult): JevStatus {
  const status = parseJSON<Partial<JevStatus> | null>(reply, 'Jev settings');
  if (typeof status?.bundleId !== 'string' || (status.bundleId && !validBundleId(status.bundleId))
    || typeof status.keychain !== 'boolean' || (status.hasKey !== undefined && typeof status.hasKey !== 'boolean')) {
    throw new Error('Tether sent invalid Jev settings.');
  }
  return { bundleId: status.bundleId, hasKey: status.hasKey, keychain: status.keychain };
}

export function jevChange(current: JevStatus, enabled: boolean, draft: string) {
  const bundleId = enabled ? draft.trim() : '';
  if (enabled && (!validBundleId(bundleId) || current.bundleId)) throw new Error('Check the app bundle ID.');
  return { expected: current.bundleId, bundleId };
}

export function jevSimulator(device: Device | null): string | null {
  return device?.kind === 'simulator' && device.platform === 'ios' && device.state === 'booted' ? device.id : null;
}
