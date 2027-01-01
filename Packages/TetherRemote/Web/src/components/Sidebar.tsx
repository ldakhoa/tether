// The sidebar: mirrors Tether Mac's DeviceSidebar — a neutral fill on the selected row,
// collapsible sections (Devices, Simulators capped at 5 with "Show N More", Android Emulators,
// Unavailable), double-click to boot, the Mac's context menu on a row, with what does not apply
// greyed out (see lib/deviceActions.ts), bottom Filter (⌘F) capsule with Sort & Show, and the Add Simulator
// menu: New Simulator… when Tether lets this browser make one, then Start a Simulator and Start an
// Emulator for the ones that are shut down.

import { ArrowUpDown, ChevronDown, Plus, Settings } from 'lucide-react';
import { Fragment, useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactNode, Ref } from 'react';
import type { ConnectionState, Device } from '../types.ts';
import {
  DEVICE_STATUS_LABELS,
  arrangeDeviceSections,
  describeDevice,
  describeState,
  describeSubtitle,
  deviceStatus,
  inDisplayOrder,
  startingText,
} from '../lib/devices.ts';
import { SHORTCUTS } from '../lib/shortcuts.ts';
import type { DeviceGroupFilter, DeviceSortOrder } from '../lib/devices.ts';
import { DEVICE_DRAG_TYPE } from '../lib/canvas.ts';
import { NO_DEVICES_ROW } from '../lib/selection.ts';
import { MacFilterField } from '../ui/MacControls.tsx';
import { MacContextMenu, MacMenu, MacMenuGroup, MacMenuItem, MacMenuNote, MacMenuRadioGroup, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { DeviceGlyph } from './DeviceGlyph.tsx';
import { Icon } from './Icon.tsx';

/** Simulators listed before "Show N More", matching Mac's `DeviceSidebar.simulatorLimit`. */
const SIMULATOR_LIMIT = 5;

const SORT_KEY = 'tether.remote.sidebarSort';
const GROUP_KEY = 'tether.remote.sidebarGroup';
const COLLAPSED_KEY = 'tether.remote.sidebarCollapsed';

const SORT_OPTIONS: readonly { value: DeviceSortOrder; label: string }[] = [
  { value: 'recent', label: 'Recent' },
  { value: 'name', label: 'Name' },
  { value: 'osVersion', label: 'Operating System' },
];

const GROUP_OPTIONS: readonly { value: DeviceGroupFilter; label: string }[] = [
  { value: 'all', label: 'All Devices' },
  { value: 'physical', label: 'Devices' },
  { value: 'simulator', label: 'Simulators' },
  { value: 'emulator', label: 'Android Emulators' },
];

function readSortOrder(): DeviceSortOrder {
  try {
    const raw = localStorage.getItem(SORT_KEY);
    if (raw === 'recent' || raw === 'name' || raw === 'osVersion') return raw;
  } catch { /* ignore */ }
  return 'recent';
}

function readGroupFilter(): DeviceGroupFilter {
  try {
    const raw = localStorage.getItem(GROUP_KEY);
    if (raw === 'all' || raw === 'physical' || raw === 'simulator' || raw === 'emulator') return raw;
  } catch { /* ignore */ }
  return 'all';
}

function readCollapsed(): Set<string> {
  try {
    const raw = localStorage.getItem(COLLAPSED_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (Array.isArray(parsed)) return new Set(parsed.filter((item): item is string => typeof item === 'string'));
    }
  } catch { /* ignore */ }
  return new Set();
}

function DeviceTile({ device, status }: { device: Device | null; status: string | null }) {
  return (
    <span className="device-tile">
      <DeviceGlyph device={device} />
      {status && <span className="status-dot" data-status={status} />}
    </span>
  );
}

/** An item in a device row's context menu, or a line between groups. */
export type DeviceAction = {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  destructive?: boolean;
  /** Why it is switched off: someone else holds the device. */
  reason?: string;
} | 'separator';

/** The reason the menu's acting items are off, said once at its top. */
function heldNote(actions: DeviceAction[]): string | undefined {
  for (const action of actions) if (action !== 'separator' && action.reason) return action.reason;
  return undefined;
}

interface RowInfo {
  sessionText?: string | null;
  needs?: string;
  mark?: ReactNode;
}

function DeviceRow({ device, selected, liveId, onSelect, onBoot, actions, info, local }: {
  device: Device;
  selected: boolean;
  liveId: string | null;
  onSelect: (id: string) => void;
  onBoot: (device: Device) => void;
  actions: DeviceAction[];
  info?: RowInfo;
  local: boolean;
}) {
  const status = deviceStatus(device, liveId);
  const stateText = device.state === 'unavailable' && device.unavailabilityReason
    ? device.unavailabilityReason
    : device.state === 'booting' && device.unavailabilityReason?.trim()
      ? startingText(device)
      : describeState(device);
  const { sessionText, needs, mark } = info ?? {};
  const details = [needs, describeDevice(device), stateText, status === 'live' ? DEVICE_STATUS_LABELS.live : '', sessionText]
    .filter(Boolean)
    .join(' · ');

  const row = (
    <button
      type="button"
      className={`device group grid grid-cols-[var(--tile-size)_minmax(0,1fr)_auto] gap-2.5 items-center w-full min-h-[50px] my-0.5 px-2 py-1 rounded-[10px] border-0 text-left transition-colors ${
        selected ? '' : 'bg-transparent hover:bg-hover active:bg-pressed'
      }`}
      data-device-id={device.id}
      data-state={device.state}
      data-status={status ?? undefined}
      aria-current={selected ? 'true' : undefined}
      title={details}
      aria-label={`${device.name}, ${details}`}
      draggable={!local}
      onDragStart={(event) => {
        // The canvas takes a row dropped on it; nothing else on the page does.
        event.dataTransfer.setData(DEVICE_DRAG_TYPE, device.id);
        event.dataTransfer.effectAllowed = 'copy';
      }}
      onClick={() => onSelect(device.id)}
      onDoubleClick={() => {
        if (device.state === 'shutdown' && device.canBoot) onBoot(device);
      }}
    >
      <DeviceTile device={device} status={status} />
      <span className="flex flex-col gap-0.5 min-w-0">
        <span
          className="text-[13px] font-medium truncate leading-tight text-primary"
        >
          {device.name}
        </span>
        <span
          className="text-[11px] truncate leading-tight text-secondary"
        >
          {describeSubtitle(device)}
        </span>
        {sessionText && (
          <span className="text-[11px] truncate leading-tight text-secondary" data-session-label={device.id}>
            {sessionText}
          </span>
        )}
      </span>
      <span
        className="flex items-center gap-1.5 text-[11px] tabular-nums whitespace-nowrap text-secondary"
      >
        {mark}
        {device.osVersion ?? ''}
      </span>
    </button>
  );

  return (
    <li>
      {actions.length ? (
        <MacContextMenu trigger={row}>
          {heldNote(actions) && <MacMenuNote>{heldNote(actions)}</MacMenuNote>}
          {actions.map((action, index) => (action === 'separator'
            ? <MacMenuSeparator key={`separator-${index}`} />
            : (
              <MacMenuItem
                key={action.label}
                label={action.label}
                disabled={action.disabled}
                destructive={action.destructive}
                reason={action.reason}
                onClick={action.onClick}
              />
            )))}
        </MacContextMenu>
      ) : row}
    </li>
  );
}

/** The "No devices" row under Devices: selectable like a device row, and choosing it shows
 *  Connect a Device, as on the Mac (`NoDevicesRow`). */
function EmptyPhysicalRow({ selected, onSelect }: { selected: boolean; onSelect: (id: string) => void }) {
  return (
    <li>
      <button
        type="button"
        className={`device grid grid-cols-[var(--tile-size)_minmax(0,1fr)] gap-2.5 items-center w-full min-h-[50px] my-0.5 px-2 py-1 rounded-[10px] border-0 text-left transition-colors ${
          selected ? '' : 'bg-transparent hover:bg-hover active:bg-pressed'
        }`}
        data-device-id={NO_DEVICES_ROW}
        aria-current={selected ? 'true' : undefined}
        aria-label="No devices, Connect an iPhone, iPad or Android"
        onClick={() => onSelect(NO_DEVICES_ROW)}
      >
        <DeviceTile device={null} status={null} />
        <span className="flex flex-col gap-0.5 min-w-0">
          <span className="text-[13px] font-medium text-primary truncate leading-tight">
            No devices
          </span>
          <span className="text-[11px] text-secondary leading-tight line-clamp-2">
            Connect an iPhone, iPad or Android
          </span>
        </span>
      </button>
    </li>
  );
}

function ConnectionBanner({ connectionState, onRetryNow, onOpenPairing }: {
  connectionState: ConnectionState;
  onRetryNow: () => void;
  onOpenPairing: () => void;
}) {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (connectionState.name !== 'waiting') return undefined;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [connectionState]);

  let text;
  let actionLabel: string | null = null;
  let actionHandler: (() => void) | undefined;
  if (connectionState.name === 'waiting') {
    const seconds = Math.max(0, Math.ceil(((connectionState.retryAt ?? now) - now) / 1000));
    text = `${connectionState.message ?? ''} Trying again in ${seconds} s.`.trim();
    actionLabel = 'Try Now';
    actionHandler = onRetryNow;
  } else if (connectionState.name === 'needsPairing') {
    text = 'This browser is not paired with Tether.';
    actionLabel = 'Pair…';
    actionHandler = onOpenPairing;
  } else {
    text = connectionState.message ?? '';
  }

  return (
    <div
      id="status"
      className="status flex flex-wrap items-center gap-x-2 gap-y-1 min-h-[26px] mx-2.5 mb-2 px-2.5 py-1.5 rounded-[10px] bg-control border border-card-border text-[11px] text-secondary"
      role="status"
      data-state={connectionState.name}
      hidden={connectionState.name === 'connected'}
    >
      <span className="status-dot" aria-hidden="true" />
      <span id="status-text" className="flex-1 min-w-0 break-words leading-snug">
        {text}
      </span>
      <button
        id="status-action"
        className="push-button small h-[20px] px-2 text-[11px]"
        type="button"
        hidden={!actionLabel}
        onClick={actionHandler ?? undefined}
      >
        {actionLabel ?? ''}
      </button>
    </div>
  );
}

type SidebarProps = {
  hostName: string;
  /** Whether a fleet hub serves the page: the Mac's own prompts to connect a device do not apply. */
  fleet?: boolean;
  /** Whether a real device can be connected to the host, so an empty Devices section says how. */
  plugsInDevices?: boolean;
  devices: Device[];
  selectedId: string | null;
  liveId: string | null;
  onSelect: (id: string) => void;
  onBoot: (device: Device) => void;
  /** Per-device session text and request marks from the current host. */
  rowInfo?: (device: Device) => RowInfo;
  /** Opens the New Simulator sheet; absent when Tether does not let this browser make one. */
  onNewSimulator?: () => void;
  /** What a device row's context menu offers. */
  deviceActions?: (device: Device) => DeviceAction[];
  shown: boolean;
  compact: boolean;
  onHide: () => void;
  /** Opens the page's Settings window. */
  onOpenSettings: () => void;
  sidebarRef: Ref<HTMLElement>;
  hideButtonRef: Ref<HTMLButtonElement>;
  onResizeStart?: (event: React.PointerEvent<HTMLDivElement>) => void;
} & ({
  local: true;
  connectionState?: never;
  onRetryNow?: never;
  onOpenPairing?: never;
} | {
  local?: false;
  connectionState: ConnectionState;
  onRetryNow: () => void;
  onOpenPairing: () => void;
});

export function Sidebar({
  hostName,
  fleet = false,
  plugsInDevices = !fleet,
  local,
  rowInfo,
  devices,
  selectedId,
  liveId,
  onSelect,
  onBoot,
  connectionState,
  onRetryNow,
  onOpenPairing,
  onNewSimulator,
  deviceActions,
  shown,
  compact,
  onHide,
  onOpenSettings,
  sidebarRef,
  hideButtonRef,
  onResizeStart,
}: SidebarProps) {
  const listRef = useRef<HTMLUListElement>(null);
  const filterInputRef = useRef<HTMLInputElement>(null);
  const [filter, setFilter] = useState('');
  const [sortOrder, setSortOrder] = useState<DeviceSortOrder>(() => local ? 'recent' : readSortOrder());
  const [groupFilter, setGroupFilter] = useState<DeviceGroupFilter>(() => local ? 'simulator' : readGroupFilter());
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(() => readCollapsed());
  const [showsAllSimulators, setShowsAllSimulators] = useState(false);

  // Global ⌘F shortcut focuses the sidebar filter field, matching macOS "Filter (⌘F)".
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.metaKey && !event.altKey && !event.shiftKey && event.code === 'KeyF' && shown) {
        const target = event.target as HTMLElement | null;
        if (target?.closest('dialog[open]')) return;
        event.preventDefault();
        filterInputRef.current?.focus();
        filterInputRef.current?.select();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [shown]);

  const filtering = filter.trim().length > 0;

  const sections = useMemo(
    () => (devices.length
      ? arrangeDeviceSections(devices, { query: filter, group: groupFilter, order: sortOrder, plugsInDevices })
      : []),
    [devices, filter, groupFilter, sortOrder, plugsInDevices],
  );

  function updateSortOrder(next: DeviceSortOrder) {
    setSortOrder(next);
    if (local) return;
    try { localStorage.setItem(SORT_KEY, next); } catch { /* ignore */ }
  }

  function updateGroupFilter(next: DeviceGroupFilter) {
    setGroupFilter(next);
    try { localStorage.setItem(GROUP_KEY, next); } catch { /* ignore */ }
  }

  function toggleSection(id: string) {
    setCollapsedSections((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      try { localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...next])); } catch { /* ignore */ }
      return next;
    });
  }

  function handleListKeyDown(event: KeyboardEvent<HTMLUListElement>) {
    const list = listRef.current;
    if (!list) return;
    const buttons = [...list.querySelectorAll<HTMLButtonElement>('button.device')];
    const index = buttons.findIndex((button) => button === document.activeElement);
    if (index < 0) return;
    let next;
    switch (event.key) {
      case 'ArrowDown': next = buttons[index + 1]; break;
      case 'ArrowUp': next = buttons[index - 1]; break;
      case 'Home': next = buttons[0]; break;
      case 'End': next = buttons[buttons.length - 1]; break;
      default: return;
    }
    if (next) {
      event.preventDefault();
      next.focus();
    }
  }

  function handleSidebarKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (event.key === 'Escape' && compact && shown) {
      event.preventDefault();
      onHide();
    }
  }

  return (
    <>
      <nav
        ref={sidebarRef}
        id="sidebar"
        className="sidebar"
        aria-label="Devices"
        inert={!shown ? true : undefined}
        onKeyDown={handleSidebarKeyDown}
      >
        <header className="flex flex-none items-center gap-2 h-[52px] pl-3.5 pr-2.5">
          <div className="flex flex-1 items-center gap-2 min-w-0">
            {connectionState?.name === 'connected' && (
              <span
                className="w-2 h-2 rounded-full bg-success flex-none"
                title={connectionState.message || `Connected to ${hostName}`}
                aria-hidden="true"
              />
            )}
            <h1
              id="host-name"
              className="flex-1 min-w-0 text-[13px] font-semibold text-secondary truncate"
            >
              {hostName}
            </h1>
          </div>
          <AddSimulatorMenu devices={devices} onNewSimulator={onNewSimulator} onStart={(device) => {
            onSelect(device.id);
            onBoot(device);
          }} />
          <MacTooltip label="Hide Sidebar" shortcut={SHORTCUTS.sidebar.symbols}>
            <button
              ref={hideButtonRef}
              id="sidebar-hide"
              type="button"
              className="glass-button"
              aria-label="Hide Sidebar"
              aria-controls="sidebar"
              aria-expanded={shown}
              onClick={onHide}
            >
              <Icon name="sidebar" />
            </button>
          </MacTooltip>
        </header>

        <ul
          ref={listRef}
          id="device-list"
          className="flex-1 min-h-0 m-0 px-2.5 pb-3 overflow-y-auto thin-scroll list-none"
          onKeyDown={handleListKeyDown}
        >
          {sections.map((section, index) => {
            const collapsed = !filtering && collapsedSections.has(section.id);
            const limited = section.id === 'simulator'
              && !filtering
              && !showsAllSimulators
              && section.devices.length > SIMULATOR_LIMIT;
            const visibleDevices = limited
              ? section.devices.slice(0, SIMULATOR_LIMIT)
              : section.devices;
            const hiddenCount = section.devices.length - visibleDevices.length;

            return (
              <li key={section.id} className={index > 0 ? 'mt-3.5' : ''}>
                <button
                  type="button"
                  aria-expanded={!collapsed}
                  onClick={() => toggleSection(section.id)}
                  className="group/sec flex items-center justify-between w-full px-1.5 pt-0.5 pb-1 pointer-coarse:items-end pointer-coarse:min-h-11 pointer-coarse:pb-1.5 border-0 bg-transparent text-left rounded-[6px] hover:text-primary transition-colors"
                >
                  <h2
                    className="text-[11px] font-semibold text-secondary tracking-[0.01em]"
                    id={`section-${section.id}`}
                  >
                    {section.title}
                  </h2>
                  <ChevronDown
                    className={`w-3.5 h-3.5 text-tertiary transition-all duration-150 ${
                      collapsed
                        ? '-rotate-90 opacity-100'
                        : 'opacity-0 group-hover/sec:opacity-100'
                    }`}
                    strokeWidth={2}
                    aria-hidden
                  />
                </button>

                {!collapsed && (
                  <ul className="m-0 p-0 list-none" aria-labelledby={`section-${section.id}`}>
                    {visibleDevices.length > 0
                      ? visibleDevices.map((device) => (
                        <DeviceRow
                          key={device.id}
                          device={device}
                          selected={device.id === selectedId}
                          liveId={liveId}
                          onSelect={onSelect}
                          onBoot={onBoot}
                          actions={deviceActions?.(device) ?? []}
                          info={rowInfo?.(device)}
                          local={Boolean(local)}
                        />
                      ))
                      : <EmptyPhysicalRow selected={selectedId === NO_DEVICES_ROW} onSelect={onSelect} />}
                    {limited && hiddenCount > 0 && (
                      <li>
                        <button
                          type="button"
                          onClick={() => setShowsAllSimulators(true)}
                          className="w-full pointer-coarse:min-h-11 px-2 py-1.5 border-0 bg-transparent text-left text-[11px] font-medium text-secondary hover:text-primary transition-colors"
                        >
                          Show {hiddenCount} More
                        </button>
                      </li>
                    )}
                  </ul>
                )}
              </li>
            );
          })}
        </ul>

        <p
          id="device-empty"
          className="flex-1 px-4 py-3 text-[12px] text-secondary"
          hidden={sections.length > 0}
        >
          {devices.length > 0 ? 'No matching devices.' : 'No Devices'}
        </p>

        {!local && <ConnectionBanner
          connectionState={connectionState}
          onRetryNow={onRetryNow}
          onOpenPairing={onOpenPairing}
        />}

        {/* Bottom Filter (⌘F) pill + Sort & Show menu, matching macOS DeviceSidebar */}
        <footer className="flex flex-none items-center gap-1.5 px-2.5 py-2.5 border-t border-separator">
          <MacFilterField
            className="flex-1 min-w-0"
            inputRef={filterInputRef}
            id="sidebar-filter"
            value={filter}
            placeholder="Filter (⌘F)"
            ariaLabel="Filter devices"
            onChange={setFilter}
            accessory={(
              <MacMenu
                align="end"
                side="top"
                trigger={(
                  <button
                    type="button"
                    aria-label="Sort and Show"
                    title="Sort and Show"
                    className={`sidebar-sort grid place-items-center flex-none w-5 h-5 pointer-coarse:w-7 pointer-coarse:h-7 rounded-full border-0 bg-transparent transition-colors hover:bg-hover ${
                      !local && groupFilter !== 'all' ? 'text-accent' : 'text-secondary hover:text-primary'
                    }`}
                  >
                    <ArrowUpDown className="w-3.5 h-3.5" strokeWidth={1.9} aria-hidden />
                  </button>
                )}
              >
                <MacMenuRadioGroup
                  label="Sort By"
                  value={sortOrder}
                  options={local ? SORT_OPTIONS.filter(item => item.value !== 'osVersion') : SORT_OPTIONS}
                  onValueChange={updateSortOrder}
                />
                {!local && <MacMenuSeparator />}
                {!local && <MacMenuRadioGroup
                  label="Show"
                  value={groupFilter}
                  options={GROUP_OPTIONS}
                  onValueChange={updateGroupFilter}
                />}
              </MacMenu>
            )}
          />
          {/* A browser has no app menu to hold Settings, so it sits here, where it shows whatever
              device is chosen. The title bar's menu and ⌘, open the same window. */}
          <button
            type="button"
            id="button-settings"
            aria-label="Settings"
            title="Settings (⌘,)"
            className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary transition-colors hover:bg-hover hover:text-primary"
            onClick={onOpenSettings}
          >
            <Settings className="w-4 h-4" strokeWidth={1.8} aria-hidden />
          </button>
        </footer>

        {!compact && onResizeStart && (
          <div
            className="resize-handle resize-handle-right"
            role="separator"
            aria-orientation="vertical"
            aria-label="Resize sidebar"
            onPointerDown={onResizeStart}
          />
        )}
      </nav>

      <div
        id="sidebar-scrim"
        className="sidebar-scrim"
        hidden={!(compact && shown)}
        onClick={onHide}
      />
    </>
  );
}

/** The Mac toolbar's Add Simulator menu: make a simulator, or start a simulator or an Android
 *  emulator that is shut down. Absent when it would be empty. */
function AddSimulatorMenu({
  devices,
  onNewSimulator,
  onStart,
}: {
  devices: Device[];
  onNewSimulator?: () => void;
  onStart: (device: Device) => void;
}) {
  // By name, as the Mac's menu lists them: `devices` arrives in the sidebar's Recent order.
  const stopped = (kind: Device['kind']) => devices
    .filter((device) => device.kind === kind && device.state === 'shutdown' && device.canBoot)
    .sort(inDisplayOrder);
  const groups = [
    { label: 'Start a Simulator', devices: stopped('simulator') },
    { label: 'Start an Emulator', devices: stopped('emulator') },
  ].filter((group) => group.devices.length > 0);
  if (!onNewSimulator && groups.length === 0) return null;
  return (
    <MacMenu
      align="end"
      trigger={(
        <button id="sidebar-add" type="button" className="glass-button" aria-label="Add Simulator" title="Add Simulator">
          <Plus className="icon" strokeWidth={1.75} aria-hidden />
        </button>
      )}
    >
      {onNewSimulator && <MacMenuItem label="New Simulator…" onClick={onNewSimulator} />}
      {groups.map((group, index) => (
        <Fragment key={group.label}>
          {(onNewSimulator || index > 0) && <MacMenuSeparator />}
          <MacMenuGroup label={group.label}>
            {group.devices.map((device) => (
              <MacMenuItem key={device.id} label={device.name} onClick={() => onStart(device)} />
            ))}
          </MacMenuGroup>
        </Fragment>
      ))}
    </MacMenu>
  );
}
