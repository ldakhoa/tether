// Restart… and Erase All Content and Settings…, without the DOM: who they are offered for, what
// they ask first, and how the page follows a device that goes off and comes back.
//
// Each is one call that the host finishes by itself (`restart_device`, `erase_device`), so a page
// that closes or loses its connection does not leave a device turned off. Meanwhile the page says
// what is happening in place of the picture. It never claims more than it knows: a reply that does
// not come is "not heard yet", not a failure, and the device is still followed.

import type { Device } from '../types.ts';

export const RESTART_TOOL = 'restart_device';
export const ERASE_TOOL = 'erase_device';

export type CycleKind = 'restart' | 'erase';

/** How long the page waits for the answer before it says it has not heard yet. An emulator that
 *  starts cold takes a minute or two on a busy Mac. */
export const CYCLE_LATE_MS = 90_000;

/** A restart or an erase this page asked for and has not seen the end of. */
export interface PowerCycle {
  kind: CycleKind;
  name: string;
  /** Whether the device was running when asked: an erase starts only such a device again. */
  wasRunning: boolean;
  /** Whether the device list has shown the device off, or on its way, since. */
  wentDown: boolean;
  /** No answer in time: the page says so and keeps following the device. */
  late: boolean;
  /** The connection dropped before the answer, which therefore never comes. */
  lost: boolean;
  /** Why it did not work, while the device is off. */
  failure: string | null;
}

/** What is left of a cycle after something happened, and what to tell the person in passing. */
export interface CycleStep {
  cycle: PowerCycle | null;
  toast?: string;
}

const isVirtual = (device: Pick<Device, 'kind' | 'platform'>): boolean =>
  device.kind === 'simulator' || (device.kind === 'emulator' && device.platform === 'android');

/** Restart…: a running simulator or Android emulator, on a host that offers the tool. A real
 *  device has no such item, as it has none for Shut Down. */
export function canRestart(device: Device, tools: ReadonlySet<string>): boolean {
  return isVirtual(device) && device.state === 'booted' && tools.has(RESTART_TOOL);
}

/** Erase All Content and Settings…: a simulator or an Android emulator, running or shut down. */
export function canErase(device: Device, tools: ReadonlySet<string>): boolean {
  return isVirtual(device) && (device.state === 'booted' || device.state === 'shutdown')
    && tools.has(ERASE_TOOL);
}

/** The question before a restart or an erase. */
export interface CyclePrompt {
  title: string;
  message: string;
  /** The button that goes ahead. */
  button: string;
  /** Drawn in the destructive colour, with Cancel focused first. */
  destructive: boolean;
}

export function cyclePrompt(kind: CycleKind, device: Pick<Device, 'name' | 'kind' | 'state'>): CyclePrompt {
  if (kind === 'restart') {
    const cold = device.kind === 'emulator' ? ' It starts without its saved state.' : '';
    return {
      title: `Restart “${device.name}”?`,
      message: `Everything running on it closes. Installed apps and their data stay.${cold}`,
      button: 'Restart',
      destructive: false,
    };
  }
  const then = device.state === 'booted'
    ? ' It is shut down, erased and started again.'
    : ' It stays shut down.';
  return {
    title: `Erase all content and settings of “${device.name}”?`,
    message: `Every app and all the data on ${device.name} are removed. This can’t be undone.${then}`,
    button: 'Erase',
    destructive: true,
  };
}

export function startCycle(kind: CycleKind, device: Pick<Device, 'name' | 'state'>): PowerCycle {
  return {
    kind,
    name: device.name,
    wasRunning: device.state === 'booted',
    wentDown: false,
    late: false,
    lost: false,
    failure: null,
  };
}

const notDone = (cycle: Pick<PowerCycle, 'kind' | 'name'>): string =>
  `${cycle.name} was not ${cycle.kind === 'restart' ? 'restarted' : 'erased'}`;

/** A new device list. A cycle whose answer is still on its way only notes that the device went
 *  down; one that was given up on ends when the device is running again. */
export function cycleObserved(cycle: PowerCycle, device: Pick<Device, 'state'> | undefined): CycleStep {
  if (!device) return { cycle: null };
  const running = device.state === 'booted';
  if (running && cycle.failure !== null) return { cycle: null };
  if (running && cycle.lost) {
    // Nothing says whether the host got the call, unless the device was seen to go down.
    return cycle.wentDown
      ? { cycle: null }
      : { cycle: null, toast: `The connection dropped before Tether answered. Check that ${cycle.name} was ${cycle.kind === 'restart' ? 'restarted' : 'erased'}.` };
  }
  if (running && cycle.late && cycle.wentDown) return { cycle: null };
  if (!running && !cycle.wentDown) return { cycle: { ...cycle, wentDown: true } };
  return { cycle };
}

/** No answer yet after `CYCLE_LATE_MS`. */
export function cycleLate(cycle: PowerCycle): PowerCycle {
  return cycle.failure === null ? { ...cycle, late: true } : cycle;
}

/** The host answered that it worked. */
export function cycleSucceeded(cycle: PowerCycle): CycleStep {
  // A restart shows itself; an erase looks like one, so it is said.
  const toast = cycle.kind === 'erase' ? `Erased ${cycle.name}.`
    : cycle.late ? `Restarted ${cycle.name}.` : undefined;
  return { cycle: null, toast };
}

/** What a host ends its answer with when it stops waiting for a restart or an erase that goes on.
 *  The same as `STILL_RUNNING_CODE` in `tether-core/src/tools/remote.rs`. */
export const STILL_RUNNING_CODE = '[still-running]';

/** A host from before the code sends the sentence alone, begun with the tool's name. */
const STILL_RUNNING_BEFORE_CODES = /^(?:restart|erase)_device took longer than /;

/** The call ended without saying it worked. `lost`: the connection dropped, so no answer can
 *  come; a message that says Tether is still at it is no failure either. */
export function cycleFailed(
  cycle: PowerCycle,
  message: string,
  device: Pick<Device, 'state'> | undefined,
  lost: boolean,
): CycleStep {
  if (lost) return { cycle: { ...cycle, late: true, lost: true } };
  if (message.endsWith(STILL_RUNNING_CODE) || STILL_RUNNING_BEFORE_CODES.test(message)) {
    return { cycle: { ...cycle, late: true } };
  }
  const reason = message.startsWith(notDone(cycle)) ? message : `${notDone(cycle)}. ${message}`;
  // A device that is running has its picture back: the reason is said once and gets out of the way.
  if (!device || device.state === 'booted') return { cycle: null, toast: reason };
  return { cycle: { ...cycle, failure: reason, late: false } };
}

/** What stands in place of the picture while a cycle is under way or has failed. */
export function cycleStage(cycle: PowerCycle): { title: string; text: string; style: 'busy' | 'warning' } {
  if (cycle.failure !== null) {
    const title = notDone(cycle);
    const rest = cycle.failure.slice(title.length).replace(/^[:.]\s*/, '');
    return { title, text: rest.charAt(0).toUpperCase() + rest.slice(1), style: 'warning' };
  }
  const doing = cycle.kind === 'restart' ? 'Restarting…' : 'Erasing…';
  if (cycle.lost) {
    return { title: doing, text: `The connection to Tether dropped. ${cycle.name} shows here when it is back.`, style: 'busy' };
  }
  if (cycle.late) {
    return {
      title: doing,
      text: `Tether has not heard yet that ${cycle.name} is back. The picture returns when it is.`,
      style: 'busy',
    };
  }
  return { title: '', text: doing, style: 'busy' };
}
