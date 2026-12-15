// What a demo device remembers of the changes made to it, and how a tool answers. A change stays
// here so that reading it back gives the new value; most of them change nothing on the drawn
// screens.

import type { ToolOutput } from './network.ts';
import type { DeviceSpec } from './screens.ts';
import type { DeliveredNotification } from '../lib/simulatorTools.ts';

export function said(text: string): ToolOutput {
  return { text };
}

/** An answer the page shows as the reason a thing was not done. */
export function refused(text: string): ToolOutput {
  return { text, isError: true };
}

export interface DemoSnapshot {
  id: string;
  name: string;
  /** Seconds since 1970. */
  created_at: number;
  size_bytes: number;
  status: 'compatible' | 'loaded';
}

export interface DeviceMemory {
  locale: { language: string; region: string };
  timeZone: string | null;
  radios: Map<string, boolean>;
  enrolled: boolean;
  notifications: DeliveredNotification[];
  camera: { source: 'placeholder' | 'off'; mirror: 'auto' | 'on' | 'off' };
  /** The permissions a tool set, over what Lakeside asked for itself. */
  permissions: Map<string, 'granted' | 'denied' | 'reset'>;
  recording: boolean;
  /** An emulator's saved states. */
  snapshots: DemoSnapshot[];
  /** When each booking that succeeded was made, as Lakeside writes the time. */
  bookings: string[];
  /** The text Send Clipboard or an agent put on the pasteboard, which Get Clipboard reads. */
  pasteboard: string | null;
}

export function initialMemory(spec: DeviceSpec, now: number): DeviceMemory {
  return {
    locale: { language: 'en', region: 'US' },
    timeZone: null,
    radios: new Map(),
    enrolled: false,
    notifications: [],
    camera: { source: 'placeholder', mirror: 'auto' },
    permissions: new Map(),
    recording: false,
    snapshots: spec.kind === 'emulator'
      ? [{ id: 'Signed_in', name: 'Signed_in', created_at: Math.floor(now / 1000) - 86_400, size_bytes: 1_240_000_000, status: 'compatible' }]
      : [],
    bookings: [],
    pasteboard: null,
  };
}
