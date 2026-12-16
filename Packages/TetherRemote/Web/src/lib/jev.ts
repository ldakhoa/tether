import type { RemoteResult } from '../types.ts';
import { parseJSON } from './tools.ts';

export const GET_JEV = 'get_jev_settings';
export const SET_JEV = 'set_jev_settings';
export const SET_JEV_KEY = 'set_jev_api_key';

export interface JevStatus {
  scope: 'off' | 'all' | `app:${string}`;
  hasKey?: boolean;
  keychain: boolean;
}

export function offersJev(names: ReadonlySet<string>): boolean {
  return names.has(GET_JEV) && names.has(SET_JEV);
}

export function jevStatus(reply: RemoteResult): JevStatus {
  const status = parseJSON<Partial<JevStatus> | null>(reply, 'Jev settings');
  const scope = status?.scope;
  if (!status || typeof scope !== 'string'
    || (scope !== 'off' && scope !== 'all' && !/^app:[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*$/.test(scope))
    || typeof status.keychain !== 'boolean' || (status.hasKey !== undefined && typeof status.hasKey !== 'boolean')) {
    throw new Error('Tether sent invalid Jev settings.');
  }
  return { scope, hasKey: status.hasKey, keychain: status.keychain };
}

export function jevChange(current: JevStatus, enabled: boolean) {
  return { expected: current.scope, scope: enabled ? 'all' : 'off' };
}
