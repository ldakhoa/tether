// Restart…, without the DOM: who it is offered for, what it asks first, and how the page follows a
// device that goes off and comes back.
//
// It is one call that the host finishes by itself (`restart_device`), so a page
// that closes or loses its connection does not leave a device turned off. Meanwhile the page says
// what is happening in place of the picture. It never claims more than it knows: a reply that does
// not come is "not heard yet", not a failure, and the device is still followed.

import type { Device } from '../types.ts';

export const RESTART_TOOL = 'restart_device';

export type CycleKind = 'restart';

/** How long the page waits for the answer before it says it has not heard yet. An emulator that
 *  starts cold takes a minute or two on a busy Mac. */
export const CYCLE_LATE_MS = 90_000;

/** A restart this page asked for and has not seen the end of. */
export interface PowerCycle {
  kind: CycleKind;
  name: string;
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

/** The question before a restart. */
export interface CyclePrompt {
  title: string;
  message: string;
  /** The button that goes ahead. */
  button: string;
}

export function cyclePrompt(device: Pick<Device, 'name' | 'kind'>): CyclePrompt {
  const cold = device.kind === 'emulator' ? ' It starts without its saved state.' : '';
  return {
    title: `Restart “${device.name}”?`,
    message: `Everything running on it closes. Installed apps and their data stay.${cold}`,
    button: 'Restart',
  };
}

export function startCycle(kind: CycleKind, device: Pick<Device, 'name' | 'state'>): PowerCycle {
  return {
    kind,
    name: device.name,
    wentDown: false,
    late: false,
    lost: false,
    failure: null,
  };
}

const notDone = (cycle: Pick<PowerCycle, 'kind' | 'name'>): string =>
  `${cycle.name} was not restarted`;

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
      : { cycle: null, toast: `The connection dropped before Tether answered. Check that ${cycle.name} was restarted.` };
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
  // A restart shows itself, unless the page had said it was still waiting.
  const toast = cycle.late ? `Restarted ${cycle.name}.` : undefined;
  return { cycle: null, toast };
}

/** The call ended without saying it worked. `lost`: the connection dropped, so no answer can
 *  come; a message that says Tether is still at it is no failure either. */
export function cycleFailed(
  cycle: PowerCycle,
  message: string,
  device: Pick<Device, 'state'> | undefined,
  lost: boolean,
): CycleStep {
  if (lost) return { cycle: { ...cycle, late: true, lost: true } };
  if (message.includes('took longer than')) return { cycle: { ...cycle, late: true } };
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
  const doing = 'Restarting…';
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
