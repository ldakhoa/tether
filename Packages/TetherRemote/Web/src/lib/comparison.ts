import { parseDocument } from 'yaml';
import type { Connection } from './connection.ts';
import { callToolMessage, parseJSON } from './tools.ts';
import type { Device } from '../types.ts';

type Selector = { id: string } | { label: string; exact?: boolean; within?: number };
type Check = { action: 'visible' | 'absent' | 'tap'; target: Selector };
type Recipient = { platform: string; id: string; name: string; host: string; registration: string };
export type Target = Recipient & { grant: string };
export type Result = { status: 'passed' | 'failed' | 'not reached' | 'stopped'; ms?: number };
export type Attempt = { target: Recipient; results: Result[]; retry: boolean };
export type Link = Pick<Connection, 'isConnected' | 'sessionAccess' | 'config' | 'request'>;

const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

export function readChecks(text: string): Check[] {
  const invalid = new Error('Use a YAML steps list with tap, visible or absent and an id or label.');
  if (text.length > 65536 || text.includes('${')) throw invalid;
  const parsed = parseDocument(text, { uniqueKeys: true, stringKeys: true });
  if (parsed.errors.length || parsed.warnings.length) throw invalid;
  const flow: unknown = parsed.toJS({ maxAliasCount: 0 });
  if (!object(flow) || Object.keys(flow).some(key => !['name', 'steps'].includes(key))
    || !Array.isArray(flow.steps) || !flow.steps.length || flow.steps.length > 100) throw invalid;
  return flow.steps.map((step: unknown) => {
    if (!object(step) || Object.keys(step).length !== 1) throw invalid;
    const [action] = Object.keys(step);
    const target = step[action];
    if ((action !== 'visible' && action !== 'absent' && action !== 'tap') || !object(target)
      || Object.keys(target).some(k => !['id', 'label', 'exact', 'within'].includes(k))
      || ('id' in target) === ('label' in target)
      || ('exact' in target && (typeof target.exact !== 'boolean' || !('label' in target)))
      || ('within' in target && (typeof target.within !== 'number' || !(target.within > 0 && target.within <= 10)))) throw invalid;
    const value = target.id ?? target.label;
    if (typeof value !== 'string' || !value.trim()) throw invalid;
    return { action, target: target as Selector };
  });
}

export function virtual(device: Device) {
  return (device.kind === 'simulator' && device.platform === 'ios')
    || (device.kind === 'emulator' && device.platform === 'android');
}

export function pin(link: Link, device: Device): Target {
  const grant = link.sessionAccess?.controlKey(device.id);
  const host = link.config?.storageKey;
  if (!virtual(device) || !device.registrationId?.trim() || !link.isConnected || !grant || !host || device.state !== 'booted') {
    throw new Error('Wait for control of both running devices.');
  }
  return { platform: device.platform, id: device.id, name: device.name, grant, host, registration: device.registrationId };
}

/** Match a result to a current registration before asking for a fresh
 * confirmation. A new hold must never continue a step already in flight. */
export function currentTarget(target: Recipient, link: Link, devices: Device[]): Target | null {
  const found = devices.filter(d => d.id === target.id);
  if (found.length !== 1 || found[0].platform !== target.platform || found[0].registrationId !== target.registration
    || found[0].name !== target.name || link.config?.storageKey !== target.host) return null;
  try { return pin(link, found[0]); } catch { return null; }
}

export function sameTarget(target: Target, link: Link, devices: Device[]) {
  const current = currentTarget(target, link, devices);
  return current !== null && current.grant === target.grant;
}

/** All checks must pass host validation on every recipient before the first real operation.
 * Once started, one target losing control never cancels or retries a sibling's input. */
export async function compare(link: Link, devices: () => Device[], checks: Check[], targets: Target[], signal: AbortSignal) {
  const valid = (target: Target) => !signal.aborted && sameTarget(target, link, devices());
  if (!checks.length || !targets.length || targets.length > 2
    || new Set(targets.map(t => t.id)).size !== targets.length || !targets.every(valid)) throw new Error('Check the selection.');
  const run = async (target: Target, step: Check, mode: 'check' | 'verify') => {
    if (!valid(target)) throw new Error('Control changed.');
    let pending: number | undefined;
    const stop = () => {
      if (pending !== undefined && link.isConnected && link.config?.storageKey === target.host
        && link.sessionAccess?.controlKey(target.id) === target.grant) {
        const requestId = pending;
        pending = undefined;
        void link.request(id => callToolMessage(id, target.id, 'flow_cancel', { requestId })).catch(() => {});
      }
    };
    signal.addEventListener('abort', stop, { once: true });
    const off = link.sessionAccess!.followControl(target.id, target.grant, stop);
    try {
      const reply = await link.request(id => {
        if (!valid(target)) throw new Error('Control changed.');
        pending = id;
        return callToolMessage(id, target.id, 'flow_step', { mode, registration: target.registration, step: { [step.action]: step.target } });
      });
      if (!valid(target) || reply.type !== 'tool' || reply.isError || reply.truncated) throw new Error('Stopped.');
      return parseJSON<{ status: string; kind?: string; elapsed_ms?: number }>(reply, 'step');
    } finally {
      pending = undefined;
      off();
      signal.removeEventListener('abort', stop);
    }
  };
  for (const check of checks) {
    const answers = await Promise.all(targets.map(t => run(t, check, 'check')));
    if (answers.some(a => a.status !== 'ready')) throw new Error('Check refused.');
  }
  if (!targets.every(valid)) throw new Error('Control changed.');
  return Promise.all(targets.map(async target => {
    const results: Result[] = checks.map(() => ({ status: 'not reached' }));
    const { id, name, platform, registration, host } = target;
    const attempt: Attempt = { target: { id, name, platform, registration, host }, results, retry: false };
    for (const [i, step] of checks.entries()) {
      try {
        const answer = await run(target, step, 'verify');
        if (answer.status !== 'passed' && answer.status !== 'failed') throw new Error('Stopped.');
        results[i] = { status: answer.status, ms: answer.elapsed_ms };
        if (answer.status === 'failed') {
          attempt.retry = targets.length === 2 && answer.kind === 'product' && step.action !== 'tap';
          break;
        }
      } catch {
        results[i] = { status: 'stopped' };
        break;
      }
    }
    return attempt;
  }));
}
