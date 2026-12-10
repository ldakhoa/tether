// The debugging & info inspector column beside the mirror: Device Settings, Device Info &
// Session, Elements tree & picker, Apps list & launch/quit controls, Logs (with level/window
// filters) & Diagnostic Reports, App Actions (Push/Permissions/Relaunch), Accessibility Audit, Web
// Views and Network.

import { Check, ChevronRight, Copy } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, KeyboardEvent, RefObject } from 'react';
import type { Connection } from '../lib/connection.ts';
import type { StatisticsStore } from '../lib/liveStore.ts';
import type { Mirror } from '../lib/mirror.ts';
import { errorMessage } from '../types.ts';
import type {
  CallTool,
  Device,
  ElementHighlight,
  ElementTree,
  InspectAPI,
  MirrorStatus,
  MirrorView,
  Orientation,
  RemoteTool,
  Point,
  Size,
  StagePicker,
} from '../types.ts';
import {
  LOG_LIMIT,
  LOG_POLL_MS,
  LOG_SECONDS,
  TABS,
  availableTabs,
  canReadReports,
  callToolMessage,
  elementAt,
  elementDetails,
  elementTitle,
  filterLogs,
  flattenTree,
  parseApps,
  parseLogs,
  parseTree,
  replyText,
  shortTime,
} from '../lib/tools.ts';
import { MacSearchField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { AccessibilityTab } from './AccessibilityTab.tsx';
import { AppActions } from './AppActions.tsx';
import { DeviceInfo } from './DeviceInfo.tsx';
import { DeviceSettings } from './DeviceSettings.tsx';
import { DiagnosticReports } from './DiagnosticReports.tsx';
import { Icon } from './Icon.tsx';
import { NetworkTab } from './NetworkTab.tsx';
import { WebViewsTab } from './WebViewsTab.tsx';
import { forPeople } from '../lib/wording.ts';
import { rereadTree } from '../lib/screenCheck.ts';
import { appScopeOptions, appsInList, isDeveloperApp } from '../lib/apps.ts';
import type { AppScope } from '../lib/apps.ts';
import { AppRow } from './AppRow.tsx';
import { UserDefaultsView } from './UserDefaultsView.tsx';
import { AppFilesView } from './AppFilesView.tsx';

const TAB_KEY = 'tether.remote.toolsTab';
/** How often the Elements tab reads the screen again while an element is outlined or picked. */
const SCREEN_CHECK_MS = 2000;

const REPORT_SECTIONS = [
  { value: 'logs', label: 'Logs' },
  { value: 'diagnostics', label: 'Reports' },
] as const;

const LOG_LEVEL_OPTIONS = [
  { value: 'debug', label: 'Debug' },
  { value: 'info', label: 'Info' },
  { value: 'default', label: 'Default' },
  { value: 'error', label: 'Error' },
  { value: 'fault', label: 'Fault' },
] as const;

const LOG_WINDOW_OPTIONS = [
  { value: '60', label: '1 min' },
  { value: '300', label: '5 min' },
  { value: '900', label: '15 min' },
  { value: '1800', label: '30 min' },
] as const;

const BADGE_PALETTE = [
  'bg-[#ff2d55] text-white',
  'bg-[#0a84ff] text-white',
  'bg-[#30d158] text-white',
  'bg-[#ff9f0a] text-white',
  'bg-[#5e5ce6] text-white',
  'bg-[#64d2ff] text-black/85',
  'bg-[#bf5af2] text-white',
  'bg-[#ffd60a] text-black/85',
] as const;

function appBadgeStyle(key: string): string {
  let hash = 0;
  for (let i = 0; i < key.length; i += 1) {
    hash = ((hash << 5) - hash + key.charCodeAt(i)) | 0;
  }
  return BADGE_PALETTE[Math.abs(hash) % BADGE_PALETTE.length];
}

function roleAccentClass(role?: string): string {
  const lower = (role ?? '').toLowerCase();
  if (lower.includes('button') || lower.includes('link')) return 'text-accent-text';
  if (lower.includes('textfield') || lower.includes('secure') || lower.includes('search')) return 'text-success';
  if (lower.includes('image') || lower.includes('icon')) return 'text-warning';
  return 'text-secondary';
}

function readStorage(key: string) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Storage full or unavailable.
  }
}

export class StaleReply extends Error {
  constructor() {
    super('Stale reply');
    this.name = 'StaleReply';
  }
}

interface ToolsPanelProps {
  offeredTools: RemoteTool[];
  open: boolean;
  selectedDevice: Device | null;
  device: Device | null;
  connection: Connection | null;
  mirror: Mirror | null;
  mirrorView: MirrorView;
  statistics: StatisticsStore;
  booting: boolean;
  shuttingDown: boolean;
  onReconnect: () => void;
  onBoot: (device: Device) => void;
  onShutdown: (device: Device) => void;
  mirrorOrientation: Orientation;
  mirrorStatus: MirrorStatus;
  inspecting: boolean;
  onSetInspecting: (value: boolean) => void;
  onStagePicker: (picker: StagePicker | null) => void;
  onHighlightChange: (value: ElementHighlight | null) => void;
  /** Taps a point of the element tree's screen; false when the screen takes no touch now. */
  onTapScreen: (point: Point, treeScreen: Size) => boolean;
  inspectApiRef: RefObject<InspectAPI | null>;
  onResizeStart?: (event: React.PointerEvent<HTMLDivElement>) => void;
}

interface InstalledApp {
  name: string;
  bundleId: string;
  version?: string;
  running: boolean;
}

interface VisibleInspectorTab {
  id: string;
  title: string;
  icon: string;
}

export function ToolsPanel({
  offeredTools,
  open,
  selectedDevice,
  device,
  connection,
  mirror,
  mirrorView,
  statistics,
  booting,
  shuttingDown,
  onReconnect,
  onBoot,
  onShutdown,
  mirrorOrientation,
  mirrorStatus,
  inspecting,
  onSetInspecting,
  onStagePicker,
  onHighlightChange,
  onTapScreen,
  inspectApiRef,
  onResizeStart,
}: ToolsPanelProps) {
  const toolTabIds = useMemo(() => availableTabs(offeredTools), [offeredTools]);
  const toolNames = useMemo(() => new Set(offeredTools.map((tool) => tool.name)), [offeredTools]);
  const hasLogs = toolNames.has('read_logs');
  const hasReports = canReadReports(toolNames);

  // Build ordered inspector tabs: Settings, Info (always when a device is selected),
  // Elements, Apps, Reports, App Actions, Accessibility, Web Views, Network.
  const visibleTabs = useMemo<VisibleInspectorTab[]>(() => {
    const list: VisibleInspectorTab[] = [];
    const byId = new Map(TABS.map((t) => [t.id, t]));
    const pushTool = (id: string) => {
      if (!toolTabIds.includes(id)) return;
      const spec = byId.get(id);
      if (!spec) return;
      const title = id === 'logs' && !hasReports ? 'Logs' : spec.title;
      list.push({ id: spec.id, title, icon: spec.icon });
    };
    pushTool('settings');
    if (selectedDevice) {
      list.push({ id: 'info', title: 'Info', icon: 'info' });
    }
    pushTool('elements');
    pushTool('apps');
    pushTool('logs');
    pushTool('actions');
    pushTool('accessibility');
    pushTool('webviews');
    pushTool('network');
    return list;
  }, [toolTabIds, hasReports, selectedDevice]);

  const tabIds = useMemo(() => visibleTabs.map((t) => t.id), [visibleTabs]);
  const [preferredTab, setPreferredTab] = useState(() => readStorage(TAB_KEY) ?? 'settings');
  const activeTab = tabIds.includes(preferredTab) ? preferredTab : tabIds[0] ?? 'info';
  const shown = visibleTabs.length > 0 && open;
  const [reportsSection, setReportsSection] = useState<'logs' | 'diagnostics'>('logs');
  const readingReports = hasReports && (!hasLogs || reportsSection === 'diagnostics');
  const logsActive = shown && activeTab === 'logs' && hasLogs && !readingReports;
  // The Network tab asks the host nothing until it is first opened for a device.
  const [networkOpened, setNetworkOpened] = useState(false);
  if (shown && activeTab === 'network' && !networkOpened) setNetworkOpened(true);

  const [tree, setTree] = useState<ElementTree | null>(null);
  const [treeFilter, setTreeFilter] = useState('');
  const [collapsedPaths, setCollapsedPaths] = useState(() => new Set<string>());
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [hoverPath, setHoverPath] = useState<string | null>(null);
  const [treeStatus, setTreeStatus] = useState('');
  const [treeBusy, setTreeBusy] = useState(false);

  const [apps, setApps] = useState<InstalledApp[]>([]);
  const [appsFilter, setAppsFilter] = useState('');
  const [appScope, setAppScope] = useState<AppScope>('all');
  const [appsStatus, setAppsStatus] = useState('');
  const [appsBusy, setAppsBusy] = useState(false);
  const [busyApps, setBusyApps] = useState(() => new Set<string>());
  /** The app whose data is shown in place of the apps list. */
  const [appData, setAppData] = useState<{ view: 'defaults' | 'files'; app: InstalledApp } | null>(null);

  const [logs, setLogs] = useState<ReturnType<typeof parseLogs>>([]);
  const [logsFilter, setLogsFilter] = useState('');
  const [logsLevel, setLogsLevel] = useState('info');
  const [logsWindow, setLogsWindow] = useState(String(LOG_SECONDS));
  const [logsFollow, setLogsFollow] = useState(true);
  const [logsStatus, setLogsStatus] = useState('');
  const [logsBusy, setLogsBusy] = useState(false);
  const [copiedLogs, setCopiedLogs] = useState(false);

  const generationRef = useRef(0);
  const treeOrientationRef = useRef<Orientation | null>(null);
  const logsInFlightRef = useRef(false);
  const logsListRef = useRef<HTMLOListElement>(null);
  const treeListRef = useRef<HTMLUListElement>(null);
  const tabButtonRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const treeRef = useRef<ElementTree | null>(null);
  const deviceIdRef = useRef<string | null>(null);

  treeRef.current = tree;

  const deviceId = device?.id;
  // Advance generation synchronously during render before any keyed child's mount `useEffect`
  // calls `callTool`; incrementing inside `useEffect` runs AFTER child effects and causes the
  // child's initial request to throw `StaleReply`.
  if (deviceIdRef.current !== (deviceId ?? null)) {
    deviceIdRef.current = deviceId ?? null;
    generationRef.current += 1;
  }

  const callTool = useCallback<CallTool>(async (tool, args) => {
    if (!deviceId || !connection) throw new Error('No device is shown.');
    const generation = generationRef.current;
    const result = await connection.request((requestId) => callToolMessage(requestId, deviceId, tool, args));
    if (generation !== generationRef.current) throw new StaleReply();
    return result;
  }, [connection, deviceId]);

  const readScreenshot = useCallback(async (id: string) => {
    if (!connection) throw new Error('No device is shown.');
    const result = await connection.request((requestId) => ({ type: 'screenshot', requestId, deviceId: id }));
    if (result.type !== 'screenshot') throw new Error('Tether sent no picture.');
    return result.png;
  }, [connection]);

  const refreshTree = useCallback(async () => {
    if (!device) return null;
    setTreeBusy(true);
    setTreeStatus('Reading the screen…');
    const orientation = mirror?.orientation ?? mirrorOrientation;
    try {
      const parsed = parseTree(await callTool('describe_ui', { format: 'json' }));
      treeOrientationRef.current = orientation;
      setTree(parsed);
      setSelectedPath((current) => (elementAt(parsed.root, current) ? current : null));
      setTreeStatus(parsed.omitted ? `${parsed.omitted} more elements are not shown.` : '');
      return parsed;
    } catch (error) {
      if (error instanceof StaleReply) return null;
      setTreeStatus(errorMessage(error));
      return null;
    } finally {
      setTreeBusy(false);
    }
  }, [callTool, device, mirror, mirrorOrientation]);

  const refreshApps = useCallback(async () => {
    if (!device) return;
    setAppsBusy(true);
    setAppsStatus('Reading the apps…');
    try {
      const parsed = parseApps(await callTool('list_apps', { format: 'json', include_system: true }));
      setApps(parsed);
      setAppsStatus(parsed.length ? '' : 'No apps.');
    } catch (error) {
      if (error instanceof StaleReply) return;
      setAppsStatus(errorMessage(error));
    } finally {
      setAppsBusy(false);
    }
  }, [callTool, device]);

  const refreshLogs = useCallback(async (level = logsLevel, windowSeconds = Number(logsWindow)) => {
    if (!device || logsInFlightRef.current) return;
    logsInFlightRef.current = true;
    setLogsBusy(true);
    try {
      const parsed = parseLogs(await callTool('read_logs', {
        last_seconds: windowSeconds,
        limit: LOG_LIMIT,
        level,
      }));
      setLogs(parsed);
      setLogsStatus(parsed.length ? '' : `No log lines in the last ${Math.round(windowSeconds / 60)} min.`);
    } catch (error) {
      if (error instanceof StaleReply) return;
      setLogsStatus(errorMessage(error));
    } finally {
      logsInFlightRef.current = false;
      setLogsBusy(false);
    }
  }, [callTool, device, logsLevel, logsWindow]);

  // Reset per-device panel state whenever the selected booted device changes.
  const prevResetDeviceIdRef = useRef<string | null>(deviceId ?? null);
  useEffect(() => {
    const nextId = deviceId ?? null;
    if (nextId === prevResetDeviceIdRef.current) return;
    prevResetDeviceIdRef.current = nextId;
    treeOrientationRef.current = null;
    setTree(null);
    setCollapsedPaths(new Set());
    setSelectedPath(null);
    setHoverPath(null);
    setApps([]);
    setAppData(null);
    setLogs([]);
    setTreeStatus('');
    setAppsStatus('');
    setLogsStatus('');
    onSetInspecting(false);
  }, [deviceId, onSetInspecting]);

  // Turn inspect mode off whenever the panel or Elements tab hides.
  useEffect(() => {
    if (!shown || activeTab !== 'elements' || !device) {
      onSetInspecting(false);
      setHoverPath(null);
    }
  }, [shown, activeTab, device, onSetInspecting]);

  // Load the shown tab's data the first time it opens for the current device.
  useEffect(() => {
    if (!shown || !device) return;
    if (activeTab === 'elements' && !tree && !treeBusy) refreshTree();
    if ((activeTab === 'apps' || activeTab === 'actions') && !apps.length && !appsBusy && !appsStatus) refreshApps();
    if (logsActive && !logs.length && !logsInFlightRef.current && !logsStatus) refreshLogs();
  }, [shown, activeTab, device, tree, apps.length, logs.length, treeBusy, appsBusy, appsStatus, logsStatus, logsActive, refreshTree, refreshApps, refreshLogs]);

  // A turned device lays its screen out again: read the tree in the new orientation.
  useEffect(() => {
    if (shown && activeTab === 'elements' && tree && device && mirrorStatus === 'live'
        && treeOrientationRef.current !== null && treeOrientationRef.current !== mirrorOrientation) {
      treeOrientationRef.current = mirrorOrientation;
      refreshTree();
    }
  }, [shown, activeTab, tree, device, mirrorStatus, mirrorOrientation, refreshTree]);

  // Poll logs while they are shown, the page is visible and Follow is on.
  useEffect(() => {
    let timer = 0;
    const syncPolling = () => {
      clearInterval(timer);
      if (logsActive && device && logsFollow && document.visibilityState === 'visible') {
        timer = setInterval(() => refreshLogs(), LOG_POLL_MS);
      }
    };
    syncPolling();
    document.addEventListener('visibilitychange', syncPolling);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', syncPolling);
    };
  }, [logsActive, device, logsFollow, refreshLogs]);

  // While an element is outlined or the picker is on, read the screen again every few seconds, as
  // the Accessibility tab does, so that the outline goes when the screen changes and the picker
  // chooses among what is shown now (a search field's suggestions cover the list below them).
  useEffect(() => {
    if (!shown || activeTab !== 'elements' || !tree || !device || mirrorStatus !== 'live') return undefined;
    if (!selectedPath && !inspecting) return undefined;
    let current = true;
    let timer = 0;
    const check = async () => {
      if (document.visibilityState === 'visible' && !treeBusy) {
        try {
          const now = parseTree(await callTool('describe_ui', { format: 'json' }));
          const next = current ? rereadTree(tree, now, selectedPath) : null;
          if (next) {
            setTree(next.tree);
            setSelectedPath(next.selectedPath);
            setHoverPath(null);
            setTreeStatus(next.tree.omitted ? `${next.tree.omitted} more elements are not shown.` : '');
          }
        } catch {
          // A failed read leaves the tree as it was; Refresh Elements shows the error.
        }
      }
      if (current) timer = window.setTimeout(check, SCREEN_CHECK_MS);
    };
    timer = window.setTimeout(check, SCREEN_CHECK_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [shown, activeTab, tree, device, mirrorStatus, selectedPath, inspecting, treeBusy, callTool]);

  // Hovering while inspecting needs a tree to pick from.
  useEffect(() => {
    if (inspecting && !tree && device && !treeBusy) refreshTree();
  }, [inspecting, tree, device, treeBusy, refreshTree]);

  // Escape leaves inspect mode before reaching the device.
  useEffect(() => {
    if (!inspecting) return undefined;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onSetInspecting(false);
      }
    };
    document.addEventListener('keydown', onKeyDown, { capture: true });
    return () => document.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [inspecting, onSetInspecting]);

  // Expose inspect helpers to App / Stage without re-rendering on pointer move.
  useEffect(() => {
    inspectApiRef.current = {
      getTree: () => treeRef.current,
      refreshTree,
      hover: (path) => setHoverPath(path),
      select: (path) => {
        const parts = path.split('.');
        if (parts.length > 1) {
          setCollapsedPaths((prev) => {
            if (!prev.size) return prev;
            const next = new Set(prev);
            let changed = false;
            for (let i = 1; i < parts.length; i += 1) {
              const ancestor = parts.slice(0, i).join('.');
              if (next.delete(ancestor)) changed = true;
            }
            return changed ? next : prev;
          });
        }
        setSelectedPath(path);
        setHoverPath(null);
        requestAnimationFrame(() => {
          const row = treeListRef.current?.querySelector<HTMLButtonElement>(`.element-row[data-path="${CSS.escape(path)}"]`);
          row?.scrollIntoView({ block: 'nearest' });
        });
      },
    };
    return () => { inspectApiRef.current = null; };
  }, [inspectApiRef, refreshTree]);

  // Tell Stage which element (if any) to highlight when on the Elements tab.
  const activeElement = useMemo(() => {
    if (!shown || activeTab !== 'elements' || !tree) return null;
    const path = hoverPath ?? selectedPath;
    const element = elementAt(tree.root, path);
    if (!element?.frame) return null;
    return {
      frame: element.frame,
      treeScreen: tree.screen,
      isHover: hoverPath !== null && hoverPath !== selectedPath,
    };
  }, [shown, activeTab, tree, hoverPath, selectedPath]);

  useEffect(() => {
    if (activeTab !== 'accessibility' && activeTab !== 'webviews') {
      onHighlightChange(activeElement);
    }
  }, [activeTab, activeElement, onHighlightChange]);

  const uprightScreen = useMemo<Size | null>(() => {
    const info = mirrorView.info;
    if (!info || !info.pointWidth || !info.pointHeight) return null;
    const turned = mirrorOrientation === 'landscapeLeft' || mirrorOrientation === 'landscapeRight';
    return {
      width: turned ? info.pointHeight : info.pointWidth,
      height: turned ? info.pointWidth : info.pointHeight,
    };
  }, [mirrorView.info, mirrorOrientation]);

  const allTreeRows = useMemo(() => flattenTree(tree?.root), [tree]);
  const visibleTreeRows = useMemo(() => {
    const query = treeFilter.trim().toLowerCase();
    if (query) {
      return allTreeRows.filter(({ element }) => {
        const hay = `${element.role ?? ''} ${element.label ?? ''} ${element.identifier ?? ''} ${element.value ?? ''}`.toLowerCase();
        return hay.includes(query);
      });
    }
    if (!collapsedPaths.size) return allTreeRows;
    const result: typeof allTreeRows = [];
    let skippedDepth: number | null = null;
    for (const row of allTreeRows) {
      if (skippedDepth !== null) {
        if (row.depth > skippedDepth) continue;
        skippedDepth = null;
      }
      result.push(row);
      if (collapsedPaths.has(row.element.path)) {
        skippedDepth = row.depth;
      }
    }
    return result;
  }, [allTreeRows, treeFilter, collapsedPaths]);

  const selectedElement = useMemo(() => elementAt(tree?.root, selectedPath), [tree, selectedPath]);
  const detailsRows = useMemo(
    () => (selectedElement ? elementDetails(selectedElement) : []),
    [selectedElement],
  );

  const isAndroidDevice = device?.platform === 'android';
  const filteredApps = useMemo(
    () => appsInList(apps, appScope, appsFilter, isAndroidDevice),
    [apps, appScope, appsFilter, isAndroidDevice],
  );

  function copyBundleID(app: InstalledApp) {
    const what = isAndroidDevice ? 'package name' : 'bundle identifier';
    if (!navigator.clipboard) {
      setAppsStatus(`This browser cannot copy the ${what}.`);
      return;
    }
    navigator.clipboard.writeText(app.bundleId)
      .then(() => setAppsStatus(`Copied ${app.bundleId}.`))
      .catch(() => setAppsStatus(`This browser did not let the page copy the ${what}.`));
  }

  const filteredLogs = useMemo(() => filterLogs(logs, logsFilter), [logs, logsFilter]);

  // Keep the logs scrolled to the bottom when new lines arrive while already at the bottom.
  const wasAtBottomRef = useRef(true);
  useEffect(() => {
    const list = logsListRef.current;
    if (list && wasAtBottomRef.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [filteredLogs]);

  function handleLogsScroll() {
    const list = logsListRef.current;
    if (!list) return;
    wasAtBottomRef.current = list.scrollHeight - list.scrollTop - list.clientHeight < 24;
  }

  function copyVisibleLogs() {
    if (!filteredLogs.length) return;
    const content = filteredLogs.map((line) => line.text).join('\n');
    navigator.clipboard?.writeText(content).then(() => {
      setCopiedLogs(true);
      setTimeout(() => setCopiedLogs(false), 1600);
    }).catch(() => {});
  }

  function showTab(id: string) {
    if (!tabIds.includes(id)) return;
    setPreferredTab(id);
    writeStorage(TAB_KEY, id);
  }

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    const directions: Record<string, number> = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 };
    const step = directions[event.key];
    if (!step) return;
    event.preventDefault();
    const index = tabIds.indexOf(activeTab);
    const next = tabIds[(index + step + tabIds.length) % tabIds.length];
    showTab(next);
    tabButtonRefs.current[next]?.focus();
  }

  function toggleCollapse(path: string) {
    setCollapsedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  async function handleAppAction(tool: 'launch_app' | 'terminate_app', app: InstalledApp) {
    const key = `${tool}:${app.bundleId}`;
    setBusyApps((prev) => new Set(prev).add(key));
    const verb = tool === 'launch_app' ? 'Launching' : 'Quitting';
    setAppsStatus(`${verb} ${app.name || app.bundleId}…`);
    try {
      replyText(await callTool(tool, { bundle_id: app.bundleId }), 'answer');
      setAppsStatus('');
      await refreshApps();
    } catch (error) {
      if (!(error instanceof StaleReply)) setAppsStatus(errorMessage(error));
    } finally {
      setBusyApps((prev) => {
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  }

  const noRunningDevice = !device;
  const needsRunningDevice = activeTab !== 'info';
  const selectedIndex = visibleTabs.findIndex((tab) => tab.id === activeTab);

  return (
    <aside id="tools" className="inspector" aria-label="Debugging tools" hidden={!shown}>
      {onResizeStart && (
        <div
          className="resize-handle resize-handle-left"
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize inspector"
          onPointerDown={onResizeStart}
        />
      )}

      <header className="flex flex-none items-center justify-center h-[52px] px-3">
        <div
          className="capsule w-full max-w-full min-w-0 gap-0 p-[3px] overflow-x-auto no-scrollbar"
          role="tablist"
          aria-label="Inspector"
        >
          {visibleTabs.map((tab, index) => {
            const selected = tab.id === activeTab;
            const showDivider = index > 0 && !selected && index - 1 !== selectedIndex;
            return (
              <MacTooltip key={tab.id} label={tab.title}>
                <button
                  ref={(el) => { tabButtonRefs.current[tab.id] = el; }}
                  id={`tab-${tab.id}`}
                  type="button"
                  className="inspector-icon-tab relative grid flex-1 place-items-center min-w-[28px] h-[28px] p-0 border-0 rounded-full bg-transparent text-secondary hover:text-primary aria-selected:bg-pressed aria-selected:text-primary transition-colors"
                  role="tab"
                  data-tab={tab.id}
                  data-divider={showDivider ? 'true' : undefined}
                  aria-controls={`panel-${tab.id}`}
                  aria-selected={selected}
                  aria-label={tab.title}
                  tabIndex={selected ? 0 : -1}
                  onClick={() => showTab(tab.id)}
                  onKeyDown={handleTabKeyDown}
                >
                  <Icon name={tab.icon} className="icon w-[15px] h-[15px]" />
                </button>
              </MacTooltip>
            );
          })}
        </div>
      </header>

      {/* Info tab works for any selected device (booted, shut down or unavailable). */}
      {shown && activeTab === 'info' && (
        <section
          id="panel-info"
          className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
          role="tabpanel"
          aria-labelledby="tab-info"
        >
          <DeviceInfo
            device={selectedDevice}
            mirrorView={mirrorView}
            statistics={statistics}
            readScreenshot={readScreenshot}
            booting={booting}
            canShutdown={toolNames.has('shutdown_device')}
            shuttingDown={shuttingDown}
            onReconnect={onReconnect}
            onBoot={onBoot}
            onShutdown={onShutdown}
          />
        </section>
      )}

      <p
        id="tools-empty"
        className="px-4 py-3 text-[12px] text-secondary"
        hidden={!needsRunningDevice || !noRunningDevice}
      >
        Choose a running device to inspect it.
      </p>

      <div
        id="tools-content"
        className="flex flex-1 flex-col min-h-0"
        hidden={!needsRunningDevice || noRunningDevice}
      >
        {/* Elements tab */}
        <section
          id="panel-elements"
          className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
          role="tabpanel"
          data-tab="elements"
          aria-labelledby="tab-elements"
          hidden={activeTab !== 'elements'}
        >
          <div className="inspector-bar flex flex-none items-center gap-1.5">
            <MacTooltip label="Pick an element on the screen (Esc stops)">
              <button
                id="tree-inspect"
                type="button"
                className="push-button small flex-none"
                aria-pressed={inspecting}
                disabled={noRunningDevice}
                onClick={() => onSetInspecting(!inspecting)}
              >
                <Icon name="scope" className="icon w-3.5 h-3.5" />
                Inspect
              </button>
            </MacTooltip>
            <MacSearchField
              value={treeFilter}
              placeholder="Filter elements"
              ariaLabel="Filter elements"
              onChange={setTreeFilter}
            />
          </div>

          <div className="mac-card inspector-list flex flex-1 flex-col min-h-0 overflow-hidden">
            <ul
              ref={treeListRef}
              id="tree"
              className="flex-1 min-h-0 m-0 p-1 overflow-auto thin-scroll list-none"
              role="tree"
              aria-label="Elements on the screen"
            >
              {visibleTreeRows.length === 0 && !treeBusy && (
                <li className="px-2.5 py-6 text-center text-[11.5px] text-secondary">
                  {treeFilter ? 'No matching elements.' : 'No elements loaded.'}
                </li>
              )}
              {visibleTreeRows.map(({ element, depth }) => {
                const hasChildren = Boolean(element.children?.length);
                const isCollapsed = collapsedPaths.has(element.path);
                const nameText = element.label || element.identifier || '';
                return (
                  <li key={element.path} role="none" className="flex items-center">
                    <button
                      type="button"
                      className="element-row group flex items-center gap-1 w-full min-h-[24px] py-0.5 pr-2 border-0 rounded-[6px] bg-transparent text-[11.5px] text-left truncate hover:bg-hover aria-selected:bg-selection aria-selected:font-medium transition-colors"
                      role="treeitem"
                      aria-level={depth + 1}
                      aria-expanded={hasChildren && !treeFilter ? !isCollapsed : undefined}
                      aria-selected={element.path === selectedPath}
                      data-path={element.path}
                      data-disabled={element.enabled === false ? 'true' : undefined}
                      style={{ '--depth': String(treeFilter ? 0 : Math.min(depth, 20)) } as CSSProperties}
                      title={elementTitle(element)}
                      onClick={() => setSelectedPath(element.path)}
                      onPointerEnter={() => setHoverPath(element.path)}
                      onPointerLeave={() => setHoverPath(null)}
                    >
                      {hasChildren && !treeFilter ? (
                        <span
                          role="presentation"
                          onClick={(event) => {
                            event.stopPropagation();
                            toggleCollapse(element.path);
                          }}
                          className="flex items-center justify-center w-3.5 h-3.5 flex-none rounded hover:bg-pressed text-tertiary"
                        >
                          <ChevronRight
                            className={`w-3 h-3 transition-transform duration-150 ${isCollapsed ? '' : 'rotate-90'}`}
                            strokeWidth={2}
                            aria-hidden
                          />
                        </span>
                      ) : (
                        <span className="w-3.5 flex-none" aria-hidden="true" />
                      )}
                      <span className={`font-medium flex-none ${roleAccentClass(element.role)}`}>
                        {element.role || 'Element'}
                      </span>
                      {nameText && (
                        <span className={`truncate ${element.enabled === false ? 'text-tertiary line-through' : 'text-primary'}`}>
                          “{nameText}”
                        </span>
                      )}
                    </button>
                  </li>
                );
              })}
            </ul>
          </div>

          <dl
            id="element-details"
            className="mac-card details grid grid-cols-[max-content_minmax(0,1fr)] flex-none max-h-[38%] px-2.5 overflow-auto thin-scroll text-[11.5px]"
            aria-label="Selected element"
            hidden={!selectedElement}
          >
            {detailsRows.flatMap(([term, value], index) => [
              <dt
                key={`${term}-dt`}
                className={`py-1.5 pr-3 text-secondary ${index > 0 ? 'border-t border-separator' : ''}`}
              >
                {term}
              </dt>,
              <dd
                key={`${term}-dd`}
                className={`m-0 py-1.5 text-right text-primary break-words select-text font-mono text-[11px] ${index > 0 ? 'border-t border-separator' : ''}`}
              >
                {value}
              </dd>,
            ])}
          </dl>

          <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
            <span id="tree-status" className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
              {treeStatus || (tree ? `${allTreeRows.length} elements` : '')}
            </span>
            <MacTooltip label="Refresh Elements" side="top">
              <button
                id="tree-refresh"
                type="button"
                className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-accent hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                aria-label="Refresh Elements"
                disabled={treeBusy}
                onClick={() => refreshTree()}
              >
                <Icon name="refresh" className={`icon w-3.5 h-3.5 ${treeBusy ? 'animate-spin' : ''}`} />
              </button>
            </MacTooltip>
          </footer>
        </section>

        {/* Apps tab */}
        <section
          id="panel-apps"
          className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
          role="tabpanel"
          data-tab="apps"
          aria-labelledby="tab-apps"
          hidden={activeTab !== 'apps'}
        >
          {appData?.view === 'files' && (
            <AppFilesView
              key={`${deviceId}:${appData.app.bundleId}`}
              appName={appData.app.name || appData.app.bundleId}
              bundleId={appData.app.bundleId}
              callTool={callTool}
              onDone={() => setAppData(null)}
            />
          )}
          {appData?.view === 'defaults' && (
            <UserDefaultsView
              key={`${deviceId}:${appData.app.bundleId}`}
              appName={appData.app.name || appData.app.bundleId}
              bundleId={appData.app.bundleId}
              callTool={callTool}
              onDone={() => setAppData(null)}
            />
          )}
          <div className="flex flex-1 flex-col gap-2 min-h-0" hidden={Boolean(appData)}>
            <div className="inspector-bar flex flex-none items-center gap-1.5">
              <MacSearchField
                value={appsFilter}
                placeholder="Filter"
                ariaLabel="Filter apps"
                onChange={setAppsFilter}
              />
              <MacSelect
                variant="boxed"
                ariaLabel="Show"
                value={appScope}
                options={appScopeOptions(isAndroidDevice)}
                className="w-[104px] flex-none"
                onValueChange={(next) => setAppScope(next as AppScope)}
              />
            </div>

            <div className="mac-card inspector-list flex flex-[0_1_auto] flex-col min-h-0 overflow-hidden">
              <ul
                id="apps-list"
                className="flex-1 min-h-0 m-0 p-1 overflow-y-auto thin-scroll list-none divide-y divide-separator"
                aria-label="Apps"
              >
                {filteredApps.length === 0 && !appsBusy && (
                  <li className="px-2.5 py-6 text-center text-[11.5px] text-secondary">
                    {appsFilter.trim() ? `No app matches “${appsFilter.trim()}”.` : 'No apps found.'}
                  </li>
                )}
                {filteredApps.map((app) => (
                  <AppRow
                    key={app.bundleId}
                    app={app}
                    badgeClass={appBadgeStyle(app.bundleId)}
                    isAndroid={isAndroidDevice}
                    canLaunch={toolNames.has('launch_app')}
                    canQuit={toolNames.has('terminate_app')}
                    launching={busyApps.has(`launch_app:${app.bundleId}`)}
                    quitting={busyApps.has(`terminate_app:${app.bundleId}`)}
                    onLaunch={() => handleAppAction('launch_app', app)}
                    onQuit={() => handleAppAction('terminate_app', app)}
                    onCopyID={() => copyBundleID(app)}
                    onUserDefaults={toolNames.has('get_user_defaults') && device?.kind === 'simulator' && !app.system
                      ? () => setAppData({ view: 'defaults', app })
                      : undefined}
                    onDataContainer={toolNames.has('list_app_files') && toolNames.has('read_app_file')
                      && device && device.kind !== 'physical' && isDeveloperApp(app)
                      ? () => setAppData({ view: 'files', app })
                      : undefined}
                  />
                ))}
              </ul>
            </div>

            <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
              <span id="apps-status" className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
                {appsStatus || (apps.length ? `${filteredApps.length} of ${apps.length} apps` : '')}
              </span>
              <MacTooltip label="Refresh Apps" side="top">
                <button
                  id="apps-refresh"
                  type="button"
                  className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-accent hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                  aria-label="Refresh Apps"
                  disabled={appsBusy}
                  onClick={() => refreshApps()}
                >
                  <Icon name="refresh" className={`icon w-3.5 h-3.5 ${appsBusy ? 'animate-spin' : ''}`} />
                </button>
              </MacTooltip>
            </footer>
          </div>
        </section>

        {/* Reports & Logs tab */}
        <section
          id="panel-logs"
          className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
          role="tabpanel"
          data-tab="logs"
          aria-labelledby="tab-logs"
          hidden={activeTab !== 'logs'}
        >
          {hasLogs && hasReports && (
            <MacSegmentedControl
              value={readingReports ? 'diagnostics' : 'logs'}
              options={REPORT_SECTIONS}
              ariaLabel="Report sections"
              onChange={setReportsSection}
            />
          )}

          {shown && activeTab === 'logs' && readingReports && deviceId && (
            <DiagnosticReports key={deviceId} callTool={callTool} />
          )}

          <div className="flex flex-1 flex-col gap-2 min-h-0" hidden={!logsActive}>
            <div className="inspector-bar flex flex-none items-center gap-1.5">
              <MacSearchField
                id="logs-filter"
                value={logsFilter}
                placeholder="Filter logs"
                ariaLabel="Filter log lines"
                onChange={setLogsFilter}
              />
              <MacTooltip label={copiedLogs ? 'Copied' : 'Copy Visible Logs'}>
                <button
                  type="button"
                  aria-label="Copy visible logs"
                  disabled={!filteredLogs.length}
                  onClick={copyVisibleLogs}
                  className="push-button small w-[26px] h-[26px] px-0 flex-none"
                >
                  {copiedLogs
                    ? <Check className="w-3 h-3 text-success" strokeWidth={2.2} aria-hidden />
                    : <Copy className="w-3 h-3" strokeWidth={1.85} aria-hidden />}
                </button>
              </MacTooltip>
            </div>

            <div className="flex flex-none items-center gap-1.5">
              <MacSelect
                variant="boxed"
                ariaLabel="Minimum log level"
                value={logsLevel}
                options={LOG_LEVEL_OPTIONS}
                className="flex-1"
                onValueChange={(next) => {
                  setLogsLevel(next);
                  void refreshLogs(next, Number(logsWindow));
                }}
              />
              <MacSelect
                variant="boxed"
                ariaLabel="Log time window"
                value={logsWindow}
                options={LOG_WINDOW_OPTIONS}
                className="w-[82px] flex-none"
                onValueChange={(next) => {
                  setLogsWindow(next);
                  void refreshLogs(logsLevel, Number(next));
                }}
              />
              <div className="flex flex-none items-center gap-1.5 pl-1 text-[11px] text-secondary">
                <span>Follow</span>
                <MacSwitch
                  id="logs-follow"
                  ariaLabel="Follow logs"
                  checked={logsFollow}
                  onCheckedChange={setLogsFollow}
                />
              </div>
            </div>

            <div className="mac-card inspector-list flex flex-1 flex-col min-h-0 overflow-hidden">
              <ol
                ref={logsListRef}
                id="logs-list"
                className="flex-1 min-h-0 m-0 p-1.5 overflow-auto thin-scroll list-none font-mono text-[10.5px] leading-relaxed select-text divide-y divide-separator"
                aria-label="Log lines"
                onScroll={handleLogsScroll}
              >
                {filteredLogs.length === 0 && !logsBusy && (
                  <li className="px-2.5 py-6 text-center font-sans text-[11.5px] text-secondary">
                    {logsFilter ? 'No matching log lines.' : 'No recent log lines.'}
                  </li>
                )}
                {filteredLogs.map((line, index) => (
                  line.note ? (
                    <li
                      key={`note-${index}`}
                      className="py-1 px-1 text-secondary italic whitespace-pre-wrap break-words"
                      data-note="true"
                    >
                      {forPeople(line.text)}
                    </li>
                  ) : (
                    <li
                      key={`${line.time}-${index}`}
                      className="py-1 px-1 whitespace-pre-wrap break-words"
                      data-level={line.level}
                      title={line.time}
                    >
                      <span className="text-tertiary tabular-nums">{shortTime(line.time)}</span>
                      {' '}
                      <span className="text-secondary font-medium">
                        {line.subsystem ? `${line.process} (${line.subsystem})` : line.process}
                      </span>
                      {' '}
                      <span
                        className={
                          line.level === 'error' || line.level === 'fault'
                            ? 'text-error'
                            : line.level === 'warning'
                              ? 'text-warning'
                              : 'text-primary'
                        }
                      >
                        {line.message}
                      </span>
                    </li>
                  )
                ))}
              </ol>
            </div>

            <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
              <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words">
                <span id="logs-count">
                  {logs.length ? `${filteredLogs.length} of ${logs.length} lines` : ''}
                </span>
                <span id="logs-status" role="status">{logsStatus}</span>
              </span>
              <MacTooltip label="Refresh Logs" side="top">
                <button
                  id="logs-refresh"
                  type="button"
                  className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-accent hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                  aria-label="Refresh Logs"
                  disabled={logsBusy}
                  onClick={() => refreshLogs()}
                >
                  <Icon name="refresh" className={`icon w-3.5 h-3.5 ${logsBusy ? 'animate-spin' : ''}`} />
                </button>
              </MacTooltip>
            </footer>
          </div>
        </section>

        {/* Device Settings tab */}
        {shown && activeTab === 'settings' && device && deviceId && (
          <section
            id="panel-settings"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-settings"
          >
            <DeviceSettings key={deviceId} device={device} callTool={callTool} toolNames={toolNames} />
          </section>
        )}

        {/* App Actions tab */}
        {shown && activeTab === 'actions' && device && deviceId && (
          <section
            id="panel-actions"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-actions"
          >
            <AppActions key={deviceId} device={device} apps={apps} callTool={callTool} toolNames={toolNames} />
          </section>
        )}

        {shown && activeTab === 'webviews' && deviceId && (
          <section
            id="panel-webviews"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-webviews"
          >
            <WebViewsTab
              key={`${deviceId}:${mirrorOrientation}`}
              callTool={callTool}
              toolNames={toolNames}
              screen={uprightScreen}
              onHighlightChange={onHighlightChange}
              onStagePicker={onStagePicker}
            />
          </section>
        )}

        {/* Network tab: kept while another tab is shown, so the list and its place stay */}
        {networkOpened && device && deviceId && (
          <section
            id="panel-network"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-network"
            hidden={!(shown && activeTab === 'network')}
          >
            <NetworkTab key={deviceId} callTool={callTool} device={device} active={shown && activeTab === 'network'} />
          </section>
        )}

        {/* Accessibility Audit tab */}
        {shown && activeTab === 'accessibility' && deviceId && (
          <section
            id="panel-accessibility"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-accessibility"
          >
            <AccessibilityTab
              key={deviceId}
              callTool={callTool}
              fallbackScreen={uprightScreen}
              android={device?.platform === 'android'}
              onTap={onTapScreen}
              onHighlightChange={onHighlightChange}
            />
          </section>
        )}
      </div>
    </aside>
  );
}
