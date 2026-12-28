// The debugging & info inspector column beside the mirror: Device Settings, Device Info &
// Session, Apps list & launch/quit controls, Logs (with level/window
// filters) & Diagnostic Reports, App Actions (Push/Permissions/Relaunch), Accessibility Audit, Web
// Views and Network.

import { Check, Copy, Plus } from 'lucide-react';
import { Component, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { copyText } from '../lib/saving.ts';
import { MacContextMenu, MacMenuItem } from '../ui/MacMenu.tsx';
import type { KeyboardEvent, ReactNode, SyntheticEvent } from 'react';
import { inspectorFocus, restoreInspectorFocus } from '../lib/inspectorFocus.ts';
import type { Connection } from '../lib/connection.ts';
import { appHint } from '../lib/appUpload.ts';
import type { AppInstall } from './AppInstall.tsx';
import type { StatisticsStore } from '../lib/liveStore.ts';
import { errorMessage } from '../types.ts';
import type {
  CallTool,
  Device,
  ElementHighlight,
  MirrorView,
  Orientation,
  RemoteTool,
  Point,
  Size,
  StagePicker,
} from '../types.ts';
import {
  LOG_SECONDS,
  TABS,
  availableTabs,
  canReadReports,
  callToolMessage,
  filterLogs,
  parseApps,
  replyText,
  shortTime,
  type InstalledAppEntry as InstalledApp,
  type LogEntry,
} from '../lib/tools.ts';
import { MacFilterField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip, MacTooltipGroup } from '../ui/MacTooltip.tsx';
import { AccessibilityTab } from './AccessibilityTab.tsx';
import { AppActions } from './AppActions.tsx';
import type { SessionStatus } from '../lib/sessionStatus.ts';
import { DeviceInfo, type ControlAction } from './DeviceInfo.tsx';
import { DeviceSettings } from './DeviceSettings.tsx';
import { DiagnosticReports } from './DiagnosticReports.tsx';
import { LogProcess } from './LogProcess.tsx';
import { LogReader, logWatchMode } from '../lib/logReader.ts';
import { isFrameworkLog } from '../lib/logProcess.ts';
import { FleetReview } from './FleetReview.tsx';
import { Icon } from './Icon.tsx';
import { NetworkTab } from './NetworkTab.tsx';
import { WebViewsTab } from './WebViewsTab.tsx';
import { forPeople } from '../lib/wording.ts';
import {
  appScopeOptions, appsInList, canUninstall, canClearAppData, canInspectNotifications, clearAppDataPrompt, isDeveloperApp, uninstalledMessage, uninstallWaitingMessage,
} from '../lib/apps.ts';
import type { AppScope } from '../lib/apps.ts';
import { AppRow } from './AppRow.tsx';
import { UserDefaultsView } from './UserDefaultsView.tsx';
import { AppFilesView } from './AppFilesView.tsx';
import { NotificationsView } from './NotificationsView.tsx';
import { ConfirmEraseDialog } from './DeviceRowDialogs.tsx';
import { AgentPanel, useAgents } from './AgentTab.tsx';
import { offersJev } from '../lib/jev.ts';
import type { AgentStore } from '../lib/agents.ts';
import { ReviewTab, type ReviewTabProps } from './ReviewTab.tsx';
import { normalizeDeviceRegistration } from '../lib/review.ts';

export type ToolsPanelReviewProps = Omit<ReviewTabProps, 'device' | 'callTool' | 'active' | 'currentDeviceRegistration'>;

const TAB_KEY = 'tether.remote.toolsTab';

const REPORT_SECTIONS = [
  { value: 'logs', label: 'Logs' },
  { value: 'diagnostics', label: 'Reports' },
] as const;

const LOG_LEVEL_OPTIONS = [
  { value: 'debug', label: 'Debug' },
  { value: 'info', label: 'Info' },
  { value: 'notice', label: 'Notice' },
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

interface InspectorProps {
  fleet: boolean;
  shown: boolean;
  label: string;
  children: ReactNode;
}

class Inspector extends Component<InspectorProps, unknown, Element | null> {
  override getSnapshotBeforeUpdate(previous: InspectorProps) {
    return previous.fleet ? inspectorFocus(document) : null;
  }

  override componentDidUpdate(_previous: InspectorProps, _state: unknown, focused: Element | null) {
    restoreInspectorFocus(document, focused);
  }

  override render() {
    const { label, shown, children } = this.props;
    return <aside id="tools" className="inspector" aria-label={label} hidden={!shown}>{children}</aside>;
  }
}

// One menu for the log, even for a long stream. Snapshot the text before
// opening it, since Follow can replace the clicked line while the menu is up.
function LogContextMenu({ lines, onCopy, children }: {
  lines: readonly LogEntry[];
  onCopy: (text: string) => void;
  children: ReactNode;
}) {
  const [text, setText] = useState('');
  function rememberLine(event: SyntheticEvent<HTMLDivElement>) {
    const row = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-log-index]') : null;
    const selection = window.getSelection();
    if (selection && !selection.isCollapsed && event.currentTarget.contains(selection.anchorNode)
      && event.currentTarget.contains(selection.focusNode) && (!row || selection.containsNode(row, true))) {
      setText(selection.toString());
    } else {
      setText(row ? lines[Number(row.dataset.logIndex)]?.text ?? '' : '');
    }
  }
  const list = (
    <div className="mac-card inspector-list flex flex-1 flex-col min-h-0 overflow-hidden"
      onContextMenuCapture={rememberLine} onTouchStartCapture={rememberLine}>
      {children}
    </div>
  );
  return (
    <MacContextMenu trigger={list}>
      <MacMenuItem label="Copy" disabled={!text} onClick={() => onCopy(text)} />
    </MacContextMenu>
  );
}

interface ToolsPanelProps {
  control?: ControlAction;
  offeredTools: RemoteTool[];
  open: boolean;
  reviewBuildId: number | null;
  /** Automatic reads can acquire a free device. Only target a device we control. */
  canReadInfo: boolean;
  settingsUnavailable: string | null;
  settingsKey?: string | null;
  logHold: number | 'direct' | null;
  reviewProcess: string | null;
  reviewBundleID: string | null;
  waitingForBuild: boolean;
  uploadRevision: number;
  selectedDevice: Device | null;
  device: Device | null;
  connection: Connection | null;
  appInstall: AppInstall;
  mirrorView: MirrorView;
  statistics: StatisticsStore;
  session: SessionStatus | null;
  booting: boolean;
  shuttingDown: boolean;
  onReconnect: () => void;
  onBoot: (device: Device) => void;
  onShutdown: (device: Device) => void;
  mirrorOrientation: Orientation;
  onStagePicker: (picker: StagePicker | null) => void;
  onHighlightChange: (value: ElementHighlight | null) => void;
  /** Taps a point of the element tree's screen; false when the screen takes no touch now. */
  onTapScreen: (point: Point, treeScreen: Size) => boolean;
  onResizeStart?: (event: React.PointerEvent<HTMLDivElement>) => void;
  /** The host's agent activity: the Agent tab, while the host sends it. */
  agents?: AgentStore | null;
  /** A tab to show now (the MCP pill's Show All Activity); a new object each time. */
  tabRequest?: { id: string } | null;
  /** Visual review session & callbacks for the Review inspector tab. */
  reviewOwner: string | null;
  currentDeviceRegistration?: (deviceId: string) => string | null;
  review?: ToolsPanelReviewProps | null;
}

interface VisibleInspectorTab {
  id: string;
  title: string;
  icon: string;
}

export function ToolsPanel({
  control,
  offeredTools,
  open,
  reviewBuildId,
  canReadInfo,
  settingsUnavailable,
  settingsKey = null,
  logHold,
  reviewProcess,
  reviewBundleID,
  waitingForBuild,
  uploadRevision,
  selectedDevice,
  device,
  connection,
  appInstall,
  mirrorView,
  statistics,
  session,
  booting,
  shuttingDown,
  onReconnect,
  onBoot,
  onShutdown,
  mirrorOrientation,
  onStagePicker,
  onHighlightChange,
  onTapScreen,
  onResizeStart,
  agents = null,
  tabRequest = null,
  reviewOwner,
  currentDeviceRegistration,
  review = null,
}: ToolsPanelProps) {
  const agentsAvailable = useAgents(agents).available;
  const toolTabIds = useMemo(() => availableTabs(offeredTools), [offeredTools]);
  const toolNames = useMemo(() => new Set(offeredTools.map((tool) => tool.name)), [offeredTools]);
  const hasLogs = toolNames.has('read_logs');
  const hasReports = canReadReports(toolNames);

  // Build ordered inspector tabs: Settings, Info (always when a device is selected),
  // Apps, Reports, App Actions, Accessibility, Web Views, Network.
  const hasSelection = Boolean(selectedDevice);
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
    if (reviewBuildId !== null) list.push({ id: 'build-review', title: 'Build Review', icon: 'review' });
    pushTool('settings');
    if (hasSelection) {
      list.push({ id: 'info', title: 'Info', icon: 'info' });
    }
    pushTool('apps');
    pushTool('logs');
    pushTool('actions');
    pushTool('accessibility');
    pushTool('webviews');
    pushTool('network');
    // Last, as on the Mac (Agent, then Review).
    if (agentsAvailable) list.push({ id: 'agent', title: 'Agent', icon: 'sparkle' });
    pushTool('review');
    return list;
  }, [toolTabIds, hasReports, hasSelection, agentsAvailable, reviewBuildId]);

  const tabIds = useMemo(() => visibleTabs.map((t) => t.id), [visibleTabs]);
  const [preferredTab, setPreferredTab] = useState(() => readStorage(TAB_KEY) ?? 'settings');
  const [reviewSelected, setReviewSelected] = useState(true);
  const [handledRequest, setHandledRequest] = useState(tabRequest);
  if (tabRequest !== handledRequest) {
    setHandledRequest(tabRequest);
    if (tabRequest) showTab(tabRequest.id);
  }
  const activeTab = reviewBuildId !== null && reviewSelected ? 'build-review'
    : tabIds.includes(preferredTab) ? preferredTab : tabIds[0] ?? 'info';
  const shown = visibleTabs.length > 0 && open;
  const [reportsSection, setReportsSection] = useState<'logs' | 'diagnostics'>('logs');
  const readingReports = hasReports && (!hasLogs || reportsSection === 'diagnostics');
  const logsActive = shown && activeTab === 'logs' && hasLogs && !readingReports;
  // The Network tab asks the host nothing until it is first opened for a device.
  const [networkOpened, setNetworkOpened] = useState(false);
  if (shown && activeTab === 'network' && !networkOpened) setNetworkOpened(true);

  const [apps, setApps] = useState<InstalledApp[]>([]);
  const [appsFilter, setAppsFilter] = useState('');
  const [appScope, setAppScope] = useState<AppScope>('all');
  const [appsStatus, setAppsStatus] = useState('');
  const [appsBusy, setAppsBusy] = useState(false);
  const [busyApps, setBusyApps] = useState(() => new Set<string>());
  /** The app whose data is shown in place of the apps list. */
  const [requestedData, setAppData] = useState<{ view: 'defaults' | 'files' | 'notifications'; app: InstalledApp; deviceId: string } | null>(null);
  const [clearAsked, setClearAsked] = useState<{ deviceId: string; bundleId: string } | null>(null);

  const logScope = JSON.stringify([device?.id, reviewBuildId, reviewProcess, logHold]);
  const [selection, setSelection] = useState({ scope: logScope, process: reviewProcess });
  if (selection.scope !== logScope) setSelection({ scope: logScope, process: reviewProcess });
  const logProcess = selection.scope === logScope ? selection.process : reviewProcess;
  const [logsFilter, setLogsFilter] = useState('');
  const [logsLevel, setLogsLevel] = useState('info');
  const [logsWindow, setLogsWindow] = useState(String(LOG_SECONDS));
  const [logsFollow, setLogsFollow] = useState(true);
  const [logCopy, setLogCopy] = useState<'copied' | 'failed' | null>(null);

  const generationRef = useRef(0);
  const logsListRef = useRef<HTMLOListElement>(null);
  const tabButtonRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const deviceScopeRef = useRef<string | null>(null);

  const deviceId = device?.id;
  const deviceRegistration = normalizeDeviceRegistration(device?.registrationId);
  const deviceScope = deviceId ? JSON.stringify([deviceId, deviceRegistration, settingsKey]) : null;
  // Advance generation synchronously during render before any keyed child's mount `useEffect`
  // calls `callTool`; incrementing inside `useEffect` runs AFTER child effects and causes the
  // child's initial request to throw `StaleReply`.
  if (deviceScopeRef.current !== deviceScope) {
    deviceScopeRef.current = deviceScope;
    generationRef.current += 1;
  }
  const generation = generationRef.current;
  const callTool = useCallback<CallTool>(async (tool, args) => {
    if (!deviceId || !connection) throw new Error('No device is shown.');
    if (generation !== generationRef.current) throw new StaleReply();
    const pinnedRegistration = deviceRegistration;
    if (currentDeviceRegistration && currentDeviceRegistration(deviceId) !== pinnedRegistration) {
      throw new StaleReply();
    }
    const result = await connection.request((requestId) => callToolMessage(requestId, deviceId, tool, args));
    if (
      generation !== generationRef.current ||
      (currentDeviceRegistration && currentDeviceRegistration(deviceId) !== pinnedRegistration)
    ) {
      throw new StaleReply();
    }
    return result;
  }, [connection, deviceId, generation, deviceRegistration, currentDeviceRegistration]);

  const readScreenshot = useCallback(async (id: string) => {
    const current = () => generation === generationRef.current
      && (!currentDeviceRegistration || currentDeviceRegistration(id) === deviceRegistration);
    if (!connection || id !== deviceId || !current()) throw new StaleReply();
    const result = await connection.request((requestId) => ({ type: 'screenshot', requestId, deviceId: id }));
    if (!current()) throw new StaleReply();
    if (result.type !== 'screenshot') throw new Error('Tether sent no picture.');
    return result.png;
  }, [connection, deviceId, generation, currentDeviceRegistration, deviceRegistration]);

  const refreshApps = useCallback(async (success = '') => {
    if (!device) return;
    setAppsBusy(true);
    setAppsStatus('Reading the apps…');
    try {
      const parsed = parseApps(await callTool('list_apps', { format: 'json', include_system: true }));
      setApps(parsed);
      setAppsStatus(parsed.length ? success : 'No apps.');
    } catch (error) {
      if (error instanceof StaleReply) return;
      setAppsStatus(errorMessage(error));
    } finally {
      setAppsBusy(false);
    }
  }, [callTool, device]);

  const buildLogs = reviewBuildId !== null && reviewProcess !== null && logProcess === reviewProcess;
  const logMode = logWatchMode({ hold: logHold, buildProcess: buildLogs, visible: logsActive, follow: logsFollow,
    available: Boolean(deviceId) && hasLogs && !waitingForBuild && !booting && !shuttingDown });
  const canReadLogs = logMode !== 'off';
  const installRevision = buildLogs ? appInstall.revision : 0;
  const [showFrameworks, setShowFrameworks] = useState(false);
  const liveLogs = toolNames.has('watch_app_logs') && mirrorView.status === 'live' && mirrorView.deviceId === deviceId;
  const logSource = buildLogs ? (liveLogs ? 'live' : 'session') : false;
  const logBundle = buildLogs && toolNames.has('list_apps') ? reviewBundleID : null;
  const reader = useMemo(() => new LogReader(callTool, logsLevel, Number(logsWindow), logProcess, logSource, logBundle),
    [callTool, logsLevel, logsWindow, logProcess, logScope, hasLogs, logSource, installRevision, logBundle]);
  const { lines: logs, status: logsStatus, busy: logsBusy } = useSyncExternalStore(reader.subscribe, reader.getSnapshot);
  useEffect(() => {
    if (canReadLogs) return reader.watch(document, logsFollow);
  }, [canReadLogs, reader, logsFollow]);

  // Reset per-device panel state whenever the selected booted device changes.
  const prevScope = useRef(deviceScope);
  useEffect(() => {
    if (deviceScope === prevScope.current) return;
    prevScope.current = deviceScope;
    setApps((prev) => (prev.length ? [] : prev));
    setAppData(null);
    setClearAsked(null);
    setAppsStatus('');
  }, [deviceScope]);

  // An install changes the apps: read them again when they are next shown.
  useEffect(() => {
    if (!appInstall.revision) return;
    setApps([]);
    setAppsStatus('');
  }, [appInstall.revision]);

  // Load the shown tab's data the first time it opens for the current device.
  useEffect(() => {
    if (!shown || !device) return;
    if ((activeTab === 'apps' || activeTab === 'actions') && !apps.length && !appsBusy && !appsStatus) refreshApps();
  }, [shown, activeTab, device, apps.length, appsBusy, appsStatus, refreshApps]);

  const uprightScreen = useMemo<Size | null>(() => {
    const info = mirrorView.info;
    if (!info || !info.pointWidth || !info.pointHeight) return null;
    const turned = mirrorOrientation === 'landscapeLeft' || mirrorOrientation === 'landscapeRight';
    return {
      width: turned ? info.pointHeight : info.pointWidth,
      height: turned ? info.pointWidth : info.pointHeight,
    };
  }, [mirrorView.info, mirrorOrientation]);

  const isAndroidDevice = device?.platform === 'android';
  const canReadNotifications = device && canInspectNotifications(device, toolNames);
  const appData = requestedData && requestedData.deviceId === deviceId
    && (requestedData.view !== 'notifications' || canReadNotifications) ? requestedData : null;
  const clearTarget = device && clearAsked?.deviceId === device.id
    ? apps.find((app) => app.bundleId === clearAsked.bundleId && canClearAppData(device, app, toolNames)) : undefined;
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

  const matchingLogs = useMemo(() => filterLogs(logs, logsFilter), [logs, logsFilter]);
  const focusedLogs = useMemo(() => buildLogs ? matchingLogs.filter((line) => !isFrameworkLog(line, isAndroidDevice)) : matchingLogs,
    [matchingLogs, buildLogs, isAndroidDevice]);
  const frameworkCount = matchingLogs.length - focusedLogs.length;
  const filteredLogs = showFrameworks ? matchingLogs : focusedLogs;

  // Keep the logs scrolled to the bottom when new lines arrive while already at the bottom.
  const wasAtBottomRef = useRef(true);
  useEffect(() => {
    const list = logsListRef.current;
    if (list && wasAtBottomRef.current) {
      list.scrollTop = list.scrollHeight;
    }
  }, [filteredLogs, logsActive]);

  function handleLogsScroll() {
    const list = logsListRef.current;
    if (!list) return;
    wasAtBottomRef.current = list.scrollHeight - list.scrollTop - list.clientHeight < 24;
  }

  useEffect(() => {
    if (!logCopy) return;
    const timer = setTimeout(() => setLogCopy(null), logCopy === 'copied' ? 1600 : 4000);
    return () => clearTimeout(timer);
  }, [logCopy]);

  async function copyLogs(content: string) {
    setLogCopy(await copyText(content) ? 'copied' : 'failed');
  }

  function showTab(id: string) {
    if (reviewBuildId !== null) setReviewSelected(id === 'build-review');
    if (id === 'build-review') return;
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

  async function handleUninstall(app: InstalledApp) {
    const key = `uninstall_app:${app.bundleId}`;
    const name = app.name || app.bundleId;
    const generation = generationRef.current;
    setBusyApps((prev) => new Set(prev).add(key));
    setAppsStatus(uninstallWaitingMessage(name));
    try {
      replyText(await callTool('uninstall_app', { bundle_id: app.bundleId }), 'answer');
      await refreshApps();
      if (generation === generationRef.current) setAppsStatus(uninstalledMessage(name));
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

  const showSettingsReason = activeTab === 'settings' && selectedDevice?.state === 'booted' && Boolean(settingsUnavailable);
  const noRunningDevice = !device && !showSettingsReason;
  const needsRunningDevice = activeTab !== 'info' && activeTab !== 'agent' && activeTab !== 'build-review';

  return (
    <Inspector fleet={logHold !== 'direct'} shown={shown} label={reviewBuildId === null ? 'Debugging tools' : 'Build review and debugging tools'}>
      {onResizeStart && (
        <div
          className="resize-handle resize-handle-left"
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize inspector"
          onPointerDown={onResizeStart}
        />
      )}

      <MacTooltipGroup disabled={!shown}>
      {/* A scrollable glass surface paints into a sibling canvas. Anchor both
          to the centered header when the inspector grows past the tab width. */}
      <header className="relative isolate flex h-[52px] w-[calc(100%-1rem)] max-w-[366px] flex-none self-center items-center">
        <div
          className="capsule w-full min-w-0 gap-0 overflow-x-auto no-scrollbar"
          role="tablist"
          aria-label="Inspector"
        >
          {visibleTabs.map((tab) => {
            const selected = tab.id === activeTab;
            return (
              <MacTooltip key={tab.id} label={tab.title}>
                <button
                  ref={(el) => { tabButtonRefs.current[tab.id] = el; }}
                  id={`tab-${tab.id}`}
                  type="button"
                  className="grid flex-1 place-items-center min-w-6 h-7 p-0 border-0 rounded-full bg-transparent text-secondary hover:bg-hover hover:text-primary aria-selected:bg-pressed aria-selected:text-primary transition-colors"
                  role="tab"
                  data-tab={tab.id}
                  aria-controls={`panel-${tab.id}`}
                  aria-selected={selected}
                  aria-label={tab.title}
                  tabIndex={selected ? 0 : -1}
                  onClick={() => showTab(tab.id)}
                  onKeyDown={handleTabKeyDown}
                >
                  <Icon name={tab.icon} className="icon size-4" />
                </button>
              </MacTooltip>
            );
          })}
        </div>
      </header>
      </MacTooltipGroup>

      {reviewBuildId !== null && <section id="panel-build-review" role="tabpanel" aria-labelledby="tab-build-review"
        hidden={activeTab !== 'build-review'} className="inspector-panel flex min-h-0 flex-1 flex-col px-2">
        <FleetReview key={reviewBuildId} buildId={reviewBuildId} active={shown && activeTab === 'build-review'} uploadRevision={uploadRevision} />
      </section>}

      {/* Info tab works for any selected device (booted, shut down or unavailable). */}
      {shown && activeTab === 'info' && (
        <section
          id="panel-info"
          className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
          role="tabpanel"
          aria-labelledby="tab-info"
        >
          <DeviceInfo
            control={control}
            device={selectedDevice}
            mirrorView={mirrorView}
            statistics={statistics}
            session={session}
            hasStream={Boolean(canReadInfo && device && device.id === selectedDevice?.id && mirrorView.status === 'live')}
            readScreenshot={readScreenshot}
            booting={booting}
            canShutdown={toolNames.has('shutdown_device')}
            shuttingDown={shuttingDown}
            onReconnect={onReconnect}
            onBoot={onBoot}
            onShutdown={onShutdown}
            connection={canReadInfo ? connection : null}
            toolNames={toolNames}
          />
        </section>
      )}

      {/* The Agent tab is about the host, so it needs no device. */}
      {shown && activeTab === 'agent' && agents && (
        <section
          id="panel-agent"
          className="inspector-panel flex flex-1 flex-col min-h-0 px-3"
          role="tabpanel"
          aria-labelledby="tab-agent"
        >
          <AgentPanel store={agents} jev={connection && offersJev(toolNames)
            ? { connection, tools: toolNames } : null} />
        </section>
      )}

      <p
        id="tools-empty"
        className="px-4 py-3 text-[12px] text-secondary"
        hidden={!needsRunningDevice || !noRunningDevice}
      >
        {selectedDevice?.state === 'booted' && settingsUnavailable ? settingsUnavailable : 'Choose a running device to inspect it.'}
      </p>

      <div
        id="tools-content"
        className="flex flex-1 flex-col min-h-0"
        hidden={!needsRunningDevice || noRunningDevice}
      >
        {/* Apps tab */}
        <section
          id="panel-apps"
          className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
          role="tabpanel"
          data-tab="apps"
          aria-labelledby="tab-apps"
          hidden={activeTab !== 'apps'}
        >
          {device && clearTarget && (
            <ConfirmEraseDialog id="clear-app-data" kind="clearAppData" target={clearTarget.bundleId}
              prompt={clearAppDataPrompt(device, clearTarget)}
              onClose={() => setClearAsked(null)}
              onConfirm={async () => {
                replyText(await callTool('clear_app_data', { bundle_id: clearTarget.bundleId }), 'app data reply');
                setClearAsked(null);
                await refreshApps(`Cleared data for ${clearTarget.name || clearTarget.bundleId}.`);
              }} />
          )}
          {shown && activeTab === 'apps' && appData?.view === 'notifications' && device && (
            <NotificationsView key={`${device.id}:${appData.app.bundleId}`} device={device} app={appData.app}
              callTool={callTool} toolNames={toolNames} onDone={() => setAppData(null)} />
          )}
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
              <MacFilterField
                value={appsFilter}
                placeholder="Filter"
                ariaLabel="Filter apps"
                onChange={setAppsFilter}
                accessory={(
                  <MacSelect
                    variant="popup"
                    ariaLabel="Show"
                    value={appScope}
                    options={appScopeOptions(isAndroidDevice)}
                    onValueChange={(next) => setAppScope(next as AppScope)}
                  />
                )}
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
                    onUninstall={canUninstall(app, toolNames) ? () => handleUninstall(app) : undefined}
                    uninstalling={busyApps.has(`uninstall_app:${app.bundleId}`)}
                    onUserDefaults={toolNames.has('get_user_defaults') && device?.kind === 'simulator' && !app.system
                      ? () => setAppData({ view: 'defaults', app, deviceId: device.id })
                      : undefined}
                    onDataContainer={toolNames.has('list_app_files') && toolNames.has('read_app_file')
                      && device && device.kind !== 'physical' && isDeveloperApp(app)
                      ? () => setAppData({ view: 'files', app, deviceId: device.id })
                      : undefined}
                    onNotifications={canReadNotifications && device
                      ? () => setAppData({ view: 'notifications', app, deviceId: device.id })
                      : undefined}
                    onClearData={device && canClearAppData(device, app, toolNames)
                      ? () => setClearAsked({ deviceId: device.id, bundleId: app.bundleId })
                      : undefined}
                  />
                ))}
              </ul>
            </div>

            <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
              <span id="apps-status" className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words" role="status">
                {appsStatus || (apps.length ? `${filteredApps.length} of ${apps.length} apps` : '')}
              </span>
              {appInstall.available && device && (
                <MacTooltip label="Add Apps…" side="top">
                  <button
                    id="apps-add"
                    type="button"
                    className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                    aria-label="Add Apps…"
                    aria-describedby="apps-add-hint"
                    disabled={appInstall.busy}
                    onClick={() => appInstall.choose(device)}
                  >
                    <Plus className="w-3.5 h-3.5" strokeWidth={2} aria-hidden />
                  </button>
                </MacTooltip>
              )}
              <MacTooltip label="Refresh Apps" side="top">
                <button
                  id="apps-refresh"
                  type="button"
                  className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                  aria-label="Refresh Apps"
                  disabled={appsBusy}
                  onClick={() => refreshApps()}
                >
                  <Icon name="refresh" className={`icon w-3.5 h-3.5 ${appsBusy ? 'animate-spin' : ''}`} />
                </button>
              </MacTooltip>
            </footer>
            {appInstall.available && device && (
              <p id="apps-add-hint" className="flex-none -mx-3 px-3.5 pb-1.5 text-[11px] text-secondary">{appHint(device)}</p>
            )}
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
          {shown && activeTab === 'logs' && hasLogs && hasReports && (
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
            {logsActive && canReadLogs && <LogProcess key={logScope} build={reviewProcess} selected={logProcess} lines={logs}
              onSelect={(process) => setSelection({ scope: logScope, process })} />}
            <div className="inspector-bar flex flex-none items-center gap-1.5">
              <MacFilterField
                id="logs-filter"
                value={logsFilter}
                placeholder="Filter logs"
                ariaLabel="Filter log lines"
                onChange={setLogsFilter}
                accessory={(
                  <MacSelect
                    variant="popup"
                    ariaLabel="Minimum log level"
                    value={logsLevel}
                    options={LOG_LEVEL_OPTIONS}
                    onValueChange={setLogsLevel}
                  />
                )}
              />
              <MacTooltip label={logCopy === 'copied' ? 'Copied' : 'Copy Visible Logs'}>
                <button
                  type="button"
                  aria-label="Copy visible logs"
                  disabled={!filteredLogs.length}
                  onClick={() => void copyLogs(filteredLogs.map(line => line.text).join('\n'))}
                  className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                >
                  {logCopy === 'copied'
                    ? <Check className="w-3.5 h-3.5 text-success" strokeWidth={2.2} aria-hidden />
                    : <Copy className="w-3.5 h-3.5" strokeWidth={1.85} aria-hidden />}
                </button>
              </MacTooltip>
            </div>

            <div className="flex flex-none items-center gap-1.5 pl-1">
              <MacSelect
                variant="popup"
                ariaLabel="Log time window"
                value={logsWindow}
                options={LOG_WINDOW_OPTIONS}
                onValueChange={setLogsWindow}
              />
              <div className="flex flex-none items-center gap-1.5 ml-auto text-[11px] text-secondary">
                <span>Follow</span>
                <MacSwitch
                  id="logs-follow"
                  ariaLabel="Follow logs"
                  checked={logsFollow}
                  onCheckedChange={setLogsFollow}
                />
              </div>
            </div>

            {buildLogs && (frameworkCount > 0 || showFrameworks) && (
              <button type="button" className="self-start px-1 text-[11px] text-accent hover:underline"
                onClick={() => setShowFrameworks(!showFrameworks)}>
                {showFrameworks ? 'Hide' : 'Show'} {frameworkCount} framework {frameworkCount === 1 ? 'line' : 'lines'}
              </button>
            )}
            <LogContextMenu key={deviceId} lines={filteredLogs} onCopy={copyLogs}>
              <ol
                ref={logsListRef}
                id="logs-list"
                tabIndex={logHold === 'direct' ? undefined : 0}
                className="flex-1 min-h-0 m-0 p-1.5 overflow-auto thin-scroll list-none font-mono text-[10.5px] leading-relaxed select-text divide-y divide-separator"
                aria-label="Log lines"
                onScroll={handleLogsScroll}
              >
                {filteredLogs.length === 0 && !logsBusy && (
                  <li className="px-2.5 py-6 text-center font-sans text-[11.5px] text-secondary">
                    {waitingForBuild ? 'Reading the build…' : logHold === null ? 'Hold this device to read logs.'
                      : frameworkCount ? 'Only framework lines match.'
                      : logsFilter ? 'No matching log lines.' : 'No recent log lines.'}
                  </li>
                )}
                {logsActive && filteredLogs.map((line, index) => (
                  line.note ? (
                    <li
                      key={`note-${index}`}
                      className="py-1 px-1 text-secondary italic whitespace-pre-wrap break-words"
                      data-log-index={index} data-note="true"
                    >
                      {forPeople(line.text)}
                    </li>
                  ) : line.event ? (
                    <li key={`${line.time}-${index}`} data-log-index={index} data-event={line.event} title={line.text}
                      className="flex items-center gap-2 py-1.5 px-1 text-secondary tabular-nums">
                      <span className="text-tertiary">{shortTime(line.time)}</span>
                      <span className="font-sans font-medium">{line.message} · PID {line.pid}</span>
                      <span aria-hidden="true" className="h-px flex-1 bg-separator" />
                    </li>
                  ) : (
                    <li
                      key={`${line.time}-${index}`}
                      className="py-1 px-1 whitespace-pre-wrap break-words"
                      data-log-index={index} data-level={line.level}
                      title={line.time}
                    >
                      {buildLogs && line.pid !== undefined && line.pid !== filteredLogs[index - 1]?.pid && (
                        <div className="py-1 font-sans text-secondary font-medium tabular-nums">{line.process} · PID {line.pid}</div>
                      )}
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
            </LogContextMenu>

            <footer className="inspector-footer flex flex-none items-center gap-2 min-h-[36px] mt-auto -mx-3 pl-3.5 pr-2 py-1 border-t border-separator">
              <span className="inspector-status flex-1 min-w-0 text-[11px] text-secondary break-words">
                <span id="logs-count">
                  {logs.length ? `${filteredLogs.length} of ${logs.length} lines` : ''}
                </span>
                <span id="logs-status" role="status">{logCopy === 'failed' ? 'Couldn’t copy logs to the clipboard.' : logsStatus}</span>
              </span>
              <MacTooltip label="Refresh Logs" side="top">
                <button
                  id="logs-refresh"
                  type="button"
                  className="grid place-items-center flex-none w-7 h-7 rounded-full border-0 bg-transparent text-secondary hover:text-primary hover:bg-hover active:bg-pressed disabled:opacity-40 transition-colors"
                  aria-label="Refresh Logs"
                  disabled={!canReadLogs || (logHold === 'direct' && logsBusy)}
                  aria-disabled={logsBusy || !canReadLogs}
                  onClick={() => { if (!logsBusy) void reader.refresh(); }}
                >
                  <Icon name="refresh" className={`icon w-3.5 h-3.5 ${logsBusy ? 'animate-spin' : ''}`} />
                </button>
              </MacTooltip>
            </footer>
          </div>
        </section>

        {/* Device Settings tab */}
        {shown && activeTab === 'settings' && (device || showSettingsReason) && (
          <section
            id="panel-settings"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-settings"
          >
            {!device || !deviceId || settingsUnavailable ? (
              <p className="px-1 py-3 text-[12px] text-secondary" role="status">{settingsUnavailable}</p>
            ) : (
              <DeviceSettings
                key={settingsKey ? `${deviceId}:${settingsKey}` : deviceId}
                device={device}
                mirror={mirrorView}
                callTool={callTool}
                toolNames={toolNames}
              />
            )}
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
            <NetworkTab
              key={deviceId}
              callTool={callTool}
              device={device}
              active={shown && activeTab === 'network'}
              canRelaunch={toolNames.has('launch_app') && toolNames.has('get_foreground_app')}
            />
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
              toolNames={toolNames}
              fallbackScreen={uprightScreen}
              android={device?.platform === 'android'}
              onTap={onTapScreen}
              onHighlightChange={onHighlightChange}
            />
          </section>
        )}

        {/* Visual Review tab */}
        {shown && activeTab === 'review' && device && deviceId && review && (
          <section
            id="panel-review"
            className="inspector-panel flex flex-1 flex-col gap-2 min-h-0 px-3"
            role="tabpanel"
            aria-labelledby="tab-review"
          >
            {reviewOwner === null ? (
              <p className="px-1 py-3 text-[12px] text-secondary" role="status">
                Hold this device to see its reviews.
              </p>
            ) : (
              <ReviewTab
                key={reviewOwner}
                device={device}
                callTool={callTool}
                active={shown && activeTab === 'review'}
                currentDeviceRegistration={currentDeviceRegistration}
                {...review}
              />
            )}
          </section>
        )}
      </div>
    </Inspector>
  );
}
