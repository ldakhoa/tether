// The toolbar's Take Offline / Bring Online button, and the hook that keeps it showing what the
// selected device says about its own network.

import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import {
  AIRPLANE_SETTING,
  SETTINGS_READ_TOOL,
  SETTINGS_SET_TOOL,
  SIMULATOR_NETWORK_TOOL,
  OfflineMonitor,
  networkFrom,
  offlineControl,
  readsNetwork,
  simulatorNetworkFrom,
  usesSimulatorFilter,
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
  held: string | null;
  keepsSessions: boolean;
  sessionSince?: number;
  /** The device is being restarted or erased, so is asked again once that ends. */
  busy: boolean;
  tools: ReadonlySet<string>;
  callTool: (deviceId: string, tool: string, args: Record<string, unknown>) => Promise<RemoteResult>;
  say: (message: string) => void;
}

export function useOffline({ device, connected, held, keepsSessions, sessionSince, busy, tools, callTool, say }: UseOffline) {
  const [snapshot, setSnapshot] = useState<{ source: OfflineMonitor; state: NetworkState; waiting: boolean } | null>(null);
  const monitor = useRef<OfflineMonitor | null>(null);
  const id = device?.id ?? null;
  const name = device?.name;
  const simulator = usesSimulatorFilter(device, tools);
  const fleetEmulator = keepsSessions && device?.kind === 'emulator' && device.platform === 'android';
  const readable = Boolean(device && connected && !busy && readsNetwork(device, tools));

  useLayoutEffect(() => {
    setSnapshot(null);
    if (!id || !readable) return;
    const active = new OfflineMonitor(name ?? id,
      async () => simulator
        ? simulatorNetworkFrom(replyText(await callTool(id, SIMULATOR_NETWORK_TOOL, {}), 'network reply'))
        : { ...networkFrom(replyText(await callTool(id, SETTINGS_READ_TOOL, { format: 'json' }), 'settings reply')), fleetEmulator },
      (state, waiting) => setSnapshot({ source: active, state, waiting }), say);
    monitor.current = active;
    const reread = () => {
      if (!document.hidden) void active.refresh();
    };
    reread();
    window.addEventListener('focus', reread);
    document.addEventListener('visibilitychange', reread);
    return () => {
      active.stop();
      monitor.current = null;
      window.removeEventListener('focus', reread);
      document.removeEventListener('visibilitychange', reread);
    };
  }, [id, name, sessionSince, readable, simulator, fleetEmulator, callTool, say]);

  const control = offlineControl(device, tools, snapshot?.state, snapshot?.waiting ?? false, held);
  const source = snapshot?.source;
  const monitoring = simulator && snapshot?.state.filtered === true && !snapshot.waiting;
  useLayoutEffect(() => {
    if (!monitoring || !source) return;
    const timer = setInterval(() => {
      if (!document.hidden) void source.refresh();
    }, 4000);
    return () => clearInterval(timer);
  }, [monitoring, source]);

  const toggle = useCallback(() => {
    if (!id || !control) return;
    if (control.unavailable) {
      if (control.retry && source === monitor.current) void source.refresh(true);
      else say(control.unavailable);
      return;
    }
    if (source !== monitor.current) return;
    void source.change(control.take, async () => simulator
      ? replyText(await callTool(id, SIMULATOR_NETWORK_TOOL, { offline: control.take }), 'network reply')
      : replyText(await callTool(id, SETTINGS_SET_TOOL, { setting: AIRPLANE_SETTING, value: control.take }), 'airplane mode reply'));
  }, [id, control, source, callTool, say, simulator]);

  const replayNetwork = fleetEmulator || simulator
    ? { kind: simulator ? 'simulator' as const : 'emulator' as const, monitor: source }
    : undefined;
  return { control, toggle, replayNetwork };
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
        aria-disabled={control.unavailable && !control.retry ? true : undefined}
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
