import type { Device, RemoteResult } from '../types.ts';
import type { Connection } from './connection.ts';
import type { PageSessions } from './pageSessions.ts';
import { callToolMessage, parseJSON, replyText } from './tools.ts';

export const CONTROL_STATUS = 'get_device_control';
export const SET_UP = 'set_up_device_control';
export const REMOVE = 'remove_device_control';

export type ControlCall = (id: string, tool: string, args: Record<string, unknown>, signal?: AbortSignal) => Promise<RemoteResult>;
export interface ControlStatus {
  enabled: boolean;
  live: boolean;
  hasTeam: boolean;
  locked?: boolean;
  stage?: number;
  runner?: 'notSetUp' | 'building' | 'starting' | 'running' | 'installed' | 'failed';
}

export function offersControl(device: Device, tools: ReadonlySet<string>) {
  return device.kind === 'physical' && (device.platform === 'ios' || device.platform === 'ipadOs')
    && [CONTROL_STATUS, SET_UP, REMOVE].every(name => tools.has(name));
}

export function controlLabel(status?: ControlStatus) {
  return status?.enabled ? 'Control Settings…' : 'Set Up Control…';
}

/** Opening Control or pressing Check Again may take a free device. A timer must never do that. */
export async function readControl(call: ControlCall, id: string, sessions: Pick<PageSessions, 'controlKey'>, checkLock = false) {
  const key = sessions.controlKey(id);
  const reopen = 'Open this device again to check control.';
  if (!key && !checkLock) throw new Error(reopen);
  const result = await call(id, CONTROL_STATUS, checkLock ? { check_lock: true } : {});
  if (key && key !== sessions.controlKey(id)) throw new Error(reopen);
  return parseJSON<ControlStatus>(result, 'control status');
}

export function signingProblem(status: ControlStatus, team: string, prefix: string) {
  if (!team && !status.hasTeam && (!status.live || prefix)) return 'Enter your Apple developer team ID.';
  if (team && !/^[a-zA-Z0-9]{10}$/.test(team)) return 'A team ID is 10 letters and digits.';
  if (prefix && !/^[a-zA-Z0-9-]+(\.[a-zA-Z0-9-]+)*$/.test(prefix)) return 'Use a bundle prefix like com.example.';
  return '';
}

/** Keep the request number and connection together. A delayed Cancel from this sheet
 * cannot stop a subsequent setup, including one from a reconnected page. */
export async function requestSetup(connection: Pick<Connection, 'request'>, id: string, args: Record<string, unknown>, signal: AbortSignal) {
  signal.throwIfAborted();
  let pending: number | undefined;
  const cancel = () => {
    if (pending === undefined) return;
    void connection.request(requestId =>
      callToolMessage(requestId, id, 'cancel_device_control_setup', { requestId: pending })).catch(() => {});
  };
  signal.addEventListener('abort', cancel, { once: true });
  try {
    return await connection.request(requestId => {
      pending = requestId;
      return callToolMessage(requestId, id, SET_UP, args);
    });
  } finally {
    signal.removeEventListener('abort', cancel);
  }
}

export async function changeControl(call: ControlCall, id: string, remove: boolean, team: string, prefix: string, signal?: AbortSignal) {
  const args: Record<string, string> = {};
  if (!remove && team) args.team = team;
  if (!remove && prefix) args.bundle_prefix = prefix;
  const reply = signal && !remove ? await call(id, SET_UP, args, signal) : await call(id, remove ? REMOVE : SET_UP, args);
  return replyText(reply, 'device control reply');
}

// The same three checks as DeviceControlChecklist in the Mac app.
// A device whose lock state is unknown may still be set up.
export function controlChecklist(device: Device, locked?: boolean) {
  const reason = device.unavailabilityReason?.toLowerCase() ?? '';
  const ready = device.state === 'booted' ? true : undefined;
  return [
    { title: 'Trusted and paired with this Mac', done: /paired|trust/.test(reason) ? false : ready,
      hint: 'Connect it with a cable, unlock it and tap Trust.' },
    { title: 'Developer Mode on', done: reason.includes('developer mode') ? false : ready,
      hint: 'Settings › Privacy & Security › Developer Mode, then restart the device.' },
    { title: 'Unlocked', done: reason.includes('locked') ? false : locked === undefined ? undefined : !locked,
      hint: 'Keep it unlocked and awake while Tether sets it up.' },
  ];
}
