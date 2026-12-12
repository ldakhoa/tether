// The toolbar's Take Offline / Bring Online button, and the hook that keeps it showing what the
// selected device says about its own network.

import { useCallback, useEffect, useRef, useState } from 'react';
import {
  AIRPLANE_SETTING,
  SETTINGS_READ_TOOL,
  SETTINGS_SET_TOOL,
  changeNetwork,
  networkFrom,
  offlineControl,
  readsNetwork,
} from '../lib/offline.ts';
import type { NetworkState, OfflineControl } from '../lib/offline.ts';
import { replyText } from '../lib/tools.ts';
import type { Device, RemoteResult } from '../types.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

interface UseOffline {
  /** The device the toolbar acts on; null when it shows several, or none. */
  device: Device | null;
  connected: boolean;
  /** The device is being restarted or erased, so is asked again once that ends. */
  busy: boolean;
  tools: ReadonlySet<string>;
  callTool: (deviceId: string, tool: string, args: Record<string, unknown>) => Promise<RemoteResult>;
  say: (message: string) => void;
}

/** The button to show and what a click on it does. The device is asked when it is selected, when
 *  it has started, when the page comes back to the front, and after each change: not on a timer,
 *  as every question is listed in the host's activity. */
export function useOffline({ device, connected, busy, tools, callTool, say }: UseOffline) {
  const [snapshot, setSnapshot] = useState<{ id: string; state: NetworkState } | null>(null);
  const [waiting, setWaiting] = useState<ReadonlySet<string>>(new Set());
  // The newest question asked of each device: an older answer that arrives after it is dropped.
  const asked = useRef(new Map<string, number>());
  const id = device?.id ?? null;
  const readable = Boolean(device && connected && !busy && readsNetwork(device, tools));

  const read = useCallback(async (deviceId: string): Promise<NetworkState | null> => {
    const turn = (asked.current.get(deviceId) ?? 0) + 1;
    asked.current.set(deviceId, turn);
    let state: NetworkState;
    let answered = true;
    try {
      state = networkFrom(replyText(
        await callTool(deviceId, SETTINGS_READ_TOOL, { format: 'json' }), 'settings reply'));
    } catch (error) {
      answered = false;
      state = { airplane: null, wifiOn: false, reason: error instanceof Error ? error.message : String(error) };
    }
    if (asked.current.get(deviceId) === turn) setSnapshot({ id: deviceId, state });
    return answered ? state : null;
  }, [callTool]);

  useEffect(() => {
    setSnapshot(null);
    if (!id || !readable) return;
    const reread = () => {
      if (!document.hidden) void read(id);
    };
    void read(id);
    window.addEventListener('focus', reread);
    document.addEventListener('visibilitychange', reread);
    return () => {
      window.removeEventListener('focus', reread);
      document.removeEventListener('visibilitychange', reread);
    };
  }, [id, readable, read]);

  const state = snapshot && snapshot.id === id ? snapshot.state : undefined;
  const control = offlineControl(device, tools, state, Boolean(id && waiting.has(id)));

  const toggle = useCallback(() => {
    if (!device || !control) return;
    if (control.unavailable) {
      // A touch screen shows no tooltip, so the reason is said; and the device is asked again,
      // in case it can answer now.
      say(control.unavailable);
      if (readable && !control.waiting) void read(device.id);
      return;
    }
    const { id: deviceId, name } = device;
    setWaiting((before) => new Set(before).add(deviceId));
    void changeNetwork({
      name,
      take: control.take,
      set: async () => replyText(
        await callTool(deviceId, SETTINGS_SET_TOOL, { setting: AIRPLANE_SETTING, value: control.take }),
        'airplane mode reply'),
      read: () => read(deviceId),
      say,
    }).finally(() => setWaiting((before) => {
      const next = new Set(before);
      next.delete(deviceId);
      return next;
    }));
  }, [device, control, readable, read, callTool, say]);

  return { control, toggle };
}

export function OfflineButton({ control, onClick }: { control: OfflineControl; onClick: () => void }) {
  return (
    <MacTooltip label={control.tooltip} wrap>
      <button
        id="button-offline"
        type="button"
        className="capsule-button"
        aria-label={control.label}
        // Not `disabled`: the button keeps the focus and the pointer, which show why.
        aria-disabled={control.unavailable ? true : undefined}
        aria-busy={control.waiting || undefined}
        aria-description={control.unavailable ?? (control.pressed ? control.tooltip : undefined)}
        data-offline={control.pressed || undefined}
        onClick={onClick}
      >
        <Icon name="airplane" className="icon w-4 h-4" />
      </button>
    </MacTooltip>
  );
}
