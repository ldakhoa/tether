// Top-level Tether Remote browser application: wires the WebAssembly protocol session, live
// mirror, input controller, responsive sidebar, toolbar, debugging tools and dialogs together.

import { browserPreview } from './lib/browserPreview.ts';
import { DeviceGlyphLight } from '../../../TetherWebShared/DeviceGlyph.tsx';
import { EMULATOR, takeOpening } from './lib/bookedScreen.ts';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { usePanelWidth } from './ui/usePanelWidth.ts';
import type { CSSProperties, PointerEvent as ReactPointerEvent } from 'react';
import { flushSync } from 'react-dom';
import { LogOut } from 'lucide-react';
import { Connection, isLost } from './lib/connection.ts';
import { Credentials } from './lib/credentials.ts';
import {
  canShake, canTouchFingerprint, describeState, isShakeShortcut, startingText, unavailabilityAdvice,
} from './lib/devices.ts';
import { FoldSender } from './lib/foldSender.ts';
import { foldableDisplayLabel } from './lib/frame.ts';
import { InputController, isEditableTarget, stagePoint } from './lib/input.ts';
import { LiveStore, TouchStore, createStatisticsStore } from './lib/liveStore.ts';
import { canHoldButtons, sameButtons, toolButtonName } from './lib/frameButtons.ts';
import type { PlacedButton } from './lib/frameButtons.ts';
import { decoding } from './lib/sessionStatus.ts';
import { SessionIndicators, useKeysToDevice } from './components/SessionIndicators.tsx';
import { buildProcess } from './lib/logProcess.ts';
import { SideButtons } from './components/SideButtons.tsx';
import { CrownTurner, hasDigitalCrown, rotateCrownArguments } from './lib/crown.ts';
import { acceptsMedia } from './lib/mediaUpload.ts';
import { keepRoutes } from './lib/routes.ts';
import { keepDebugOptions } from './lib/simulatorTools.ts';
import { formatBytes } from './lib/network.ts';
import { framedScreenshotPNG } from './lib/framedScreenshot.ts';
import { ScreenUnlockButton, UnlockButton } from './components/PasscodeKeypad.tsx';
import { RequestCard, RequestMark, RequestMarks } from './components/RequestCard.tsx';
import { DEVICE_REQUESTS_TOOL, RequestFeed, requestMarks, shownRequest, type RequestCall } from './lib/deviceRequests.ts';
import { RequestNotifier, type NotificationClass } from './lib/requestNotifications.ts';
import { LockWatch, PASSCODE_KEYPAD_TOOL, canUseKeypad } from './lib/passcodeKeypad.ts';
import type { KeypadRequest } from './lib/passcodeKeypad.ts';
import { captureName, downloadURL, parseRecordingReply, saveURL } from './lib/saving.ts';
import { normalizeText, sendTypedText, typingRefusal } from './lib/typing.ts';
import { DeviceCopier, PASTE_TOO_LARGE, pasteTooLarge, type CopyAnswer } from './lib/clipboard.ts';
import { Mirror, screenCanvas } from './lib/mirror.ts';
import { bench } from './lib/bench.ts';
import { loadProtocol } from './lib/protocol.ts';
import { hasWebCodecs, readStreamCodec, saveStreamCodec } from './lib/streamCodec.ts';
import { StreamPerformance } from './components/StreamPerformance.tsx';
import type { StreamCodecPreference } from './lib/streamCodec.ts';
import {
  TOOLS_PROTOCOL_VERSION,
  availableTabs,
  callToolMessage,
  elementRect,
  replyText,
  treePoint,
} from './lib/tools.ts';
import { INSECURE_CONTEXT_MESSAGE, takePairingCode } from './lib/transport.ts';
import { GridPanel } from './components/GridPanel.tsx';
import { Comparison } from './lib/comparisonState.ts';
import { CanvasPanel } from './components/CanvasPanel.tsx';
import type { CanvasEngine, CanvasHandle, CanvasZoomState } from './components/CanvasPanel.tsx';
import { useCanvasModel } from './components/canvasModel.ts';
import { addRefusal, canvasSubtitle, selectionAfterRemoval, selectionOnEntering } from './lib/canvas.ts';
import { NewSimulatorDialog } from './components/NewSimulatorDialog.tsx';
import { FleetDeviceDialog } from './components/FleetDeviceDialog.tsx';
import { linkedManagement } from './lib/deviceLink.ts';
import { DEVICES_LINK, FLEET_CHOOSE_DEVICE, FLEET_DEVICES_URL, FLEET_NO_DEVICES, SHORT_WINDOW, SMALL_WINDOW, fleetConnectionCover, resumeFailedCover, sessionEndedCover, toolsOpenByDefault } from './lib/fleetPage.ts';
import { DuplicateEmulatorDialog, EditEmulatorDialog } from './components/EmulatorEditDialogs.tsx';
import {
  BOOT_TOOL,
  CLONE_TOOL,
  ERASE_TOOL as ERASE_SIMULATOR_TOOL,
  SET_SETTING_TOOL,
  SYSTEM_ACTION_TOOL,
  canRequestUnlock,
  buttonNote,
  canMute,
  deviceRowMenu,
  eraseCandidate,
  muteArguments,
  muteProgress,
  stoppedSimulator,
  systemMenuItems,
  volumeFrom,
} from './lib/deviceActions.ts';
import type { EraseKind, RowAction, SystemActionName } from './lib/deviceActions.ts';
import { deviceWindowURL, fleetRoute, linkedBuild, linkedSession, reviewWindowURL, sessionWindowURL, takeLinkedDevice, windowFeatures, withoutDeviceLink } from './lib/deviceLink.ts';
import { appInstallRefusal } from './lib/appUpload.ts';
import { buildMatches, buildRefusal } from './lib/fleetBuild.ts';
import { buildSelection } from './lib/fleetIntent.ts';
import { StartQA } from './components/StartQA.tsx';
import { FleetBuildBar, useFleetBuild } from './components/FleetBuild.tsx';
import { EraseDeviceDialog, NameDeviceDialog } from './components/DeviceRowDialogs.tsx';
import { createdSimulatorId } from './lib/newSimulator.ts';
import type { DeviceAction } from './components/Sidebar.tsx';
import { PairDialog } from './components/PairDialog.tsx';
import { ScreenshotDialog } from './components/ScreenshotDialog.tsx';
import { SettingsDialog } from './components/SettingsDialog.tsx';
import { GlassAppearance, useWindowGlass } from './ui/WindowGlass.tsx';
import { offersJev } from './lib/jev.ts';
import { offersRunGoal } from './lib/runGoal.ts';
import { canChangeHostSettings } from './lib/tetherSettings.ts';
import { readThemeSettings, setPageTheme } from './lib/pageTheme.ts';
import type { ThemeMode } from './lib/pageTheme.ts';
import { Sidebar } from './components/Sidebar.tsx';
import { Stage } from './components/Stage.tsx';
import { DEFAULT_DESIGN_TOOLS } from './components/DesignSurface.tsx';
import { AppInstallLayer, useAppInstall } from './components/AppInstall.tsx';
import { RecordingLayer, useSessionRecording } from './components/SessionRecording.tsx';
import { useManualCapture } from './components/useManualCapture.ts';
import { FlowCaptureLayer } from './components/FlowCapture.tsx';
import type { FrameSource } from './lib/flowPictures.ts';
import type { StageMode } from './components/Stage.tsx';
import { ReviewOverlay } from './components/ReviewOverlay.tsx';
import {
  DEFAULT_REVIEW_COLOR,
  DEFAULT_REVIEW_CONTEXT,
  PendingReviewCoordinator,
  addShapeToNotes,
  bytesToDataUrl,
  captureReviewCanvas,
  deleteAndRenumberNotes,
  endedPendingRequestMessage,
  evaluatePendingActivityTransition,
  isMissingPendingRequestError,
  isSavedReviewEditCurrent,
  matchedElementsForShape,
  normalizeDeviceRegistration,
  parseRefElements,
  parseReviewList,
  reconcileDraftPendingRequest,
  resolveReviewSubmitPlan,
  reviewOwnerKey,
  runningReviewRequestIds,
  submitSavedReview,
} from './lib/review.ts';
import type {
  DraftReviewNote,
  PendingReviewRequest,
  PreparedSavedReviewEdit,
  ReviewContextOptions,
  ReviewElementAnchor,
  ReviewShape,
  ReviewTool,
  SavedReviewEditSnapshot,
  SavedReviewRecord,
} from './lib/review.ts';
import { Titlebar } from './components/Titlebar.tsx';
import type { DevicesLayout } from './components/Titlebar.tsx';
import { deviceTools } from './lib/deviceTools.ts';
import { DeviceControlDialog } from './components/DeviceControlDialog.tsx';
import { offersControl, readControl, requestSetup, SET_UP, type ControlStatus } from './lib/deviceControl.ts';
import { Toolbar } from './components/Toolbar.tsx';
import { ToolsPanel } from './components/ToolsPanel.tsx';
import { ShutdownDialog } from './components/ShutdownDialog.tsx';
import { PowerCycleDialog } from './components/PowerCycleDialog.tsx';
import { useOffline } from './components/OfflineToggle.tsx';
import { pageSound, useSpeaker } from './components/Speaker.tsx';
import { pageMicrophone } from './lib/microphone.ts';
import {
  CYCLE_LATE_MS, ERASE_TOOL, RESTART_TOOL, canErase, canRestart, cycleFailed, cycleLate, cycleObserved,
  cycleStage, cycleSucceeded, startCycle,
} from './lib/powerCycle.ts';
import type { CycleKind, CycleStep, PowerCycle } from './lib/powerCycle.ts';
import { OpenURLDialog } from './components/OpenURLDialog.tsx';
import { TypeTextDialog } from './components/TypeTextDialog.tsx';
import { ClipboardDialog } from './components/ClipboardDialog.tsx';
import type { ClipboardSheet } from './components/ClipboardDialog.tsx';
import {
  browserClipboard,
  canGetClipboard,
  canSendClipboard,
  deliverScreenshot,
  toolbarClipboard,
  writeClipboard,
} from './lib/clipboard.ts';
import { ViewInspector } from './components/ViewInspector.tsx';
import { canInspectViews } from './lib/viewInspector.ts';
import { MacTooltipProvider } from './ui/MacTooltip.tsx';
import { errorMessage } from './types.ts';
import { forPeople, inputRefusedNotice } from './lib/wording.ts';
import { forgetStopped, readStoppedMirrors, rememberStopped } from './lib/stoppedMirrors.ts';
import { CONNECT_DEVICE, remembersSelection, showsConnectDevice } from './lib/selection.ts';
import { AgentStore } from './lib/agents.ts';
import { openURL, openURLRefusal, openedMessage } from './lib/openURL.ts';
import { canToggleKeyboard, toggleKeyboard } from './lib/keyboardToggle.ts';
import { ACTING_SHORTCUTS, hasOpenDialog, keyboardPlace, shortcutAvailable, shortcutFor, shortcutVerdict } from './lib/shortcuts.ts';
import type { ShortcutAction } from './lib/shortcuts.ts';
import { AgentSetupDialog } from './components/AgentSetupDialog.tsx';
import { pageSessions, SessionBar, SessionLayer, useEnding, useEndedHere, useEndedStreams, useSessionCleanup, useSessionClock, useSessions, useTakingOverDevices } from './components/Sessions.tsx';
import { deviceControlState, endedStays, heldCover, heldReason, mayShow, sessionLabel, shownDevices, streamStep, takeControlStreamStep } from './lib/sessions.ts';
import type {
  AccessibilitySeverity,
  ConnectionState,
  DesignToolsState,
  Device,
  ElementHighlight,
  ElementTree,
  FoldTarget,
  HardwareButton,
  MirrorView,
  Orientation,
  Posture,
  Rect,
  RemoteTool,
  Screenshot,
  Point,
  Size,
  StageMessage,
  StagePicker,
} from './types.ts';

interface FoldRequest {
  deviceId: string;
  target: FoldTarget;
}

declare global {
  var tetherStats: Record<string, unknown>[] | undefined;
}

/** The device shown last, chosen again when the page opens. */
const SELECTION_KEY = 'tether.remote.selectedDevice';
/** The layout the title bar's button shows several devices in: the canvas unless the Grid was chosen. */
const DEVICES_LAYOUT_KEY = 'tether.remote.devicesLayout';
/** Whether the debugging tools panel was left open. */
const TOOLS_OPEN_KEY = 'tether.remote.toolsOpen';
/** Whether the device frame bezel is shown around the screen. */
const SHOW_FRAME_KEY = 'tether.remote.showFrame';
/** Whether touch indicator rings are drawn on clicks/drags. */
const SHOW_TOUCHES_KEY = 'tether.remote.showTouches';
/** Persisted Design Tools grid/ruler settings. */
const DESIGN_TOOLS_KEY = 'tether.remote.designTools';
/** Persisted panel widths (CSS px). The theme is kept by lib/pageTheme.ts. */
const SIDEBAR_WIDTH_KEY = 'tether.remote.sidebarWidth';
const INSPECTOR_WIDTH_KEY = 'tether.remote.inspectorWidth';
const SCREENSHOT_FRAME_KEY = 'tether.remote.screenshotFrame';
/** Below this width the sidebar leaves the window and opens over the canvas, as a popover. */
const COMPACT_LAYOUT = '(max-width: 699px)';
/**
 * Below this width the window cannot hold the sidebar, the canvas and the debugging tools side
 * by side: while the tools show, the sidebar opens over the canvas as in a narrow window.
 */
const MEDIUM_LAYOUT = '(max-width: 959px)';
/** Too short for the sidebar to stay beside the canvas, whatever the width. */
const SHORT_LAYOUT = SHORT_WINDOW;

// Read the fragment exactly once. The pairing reader also clears non-pairing fragments.
const { booking, pairing: initialPairingCode } = takeOpening(takePairingCode);
const booked = booking !== undefined;
const management = !booked && globalThis.location ? linkedManagement(location) : null;
const linkedBuildId = globalThis.location ? linkedBuild(location) : null;
const buildLink = globalThis.location && fleetRoute(location.pathname) && new URLSearchParams(location.search).has('build');
const initialSession = globalThis.location ? linkedSession(location) : null;
/** The device this window was opened for with Open in New Window, read once as the page loads. */
const linkedDevice = booked ? EMULATOR : management ? null : takeLinkedDevice();

function readSelection() {
  if (linkedDevice) return linkedDevice;
  try {
    return localStorage.getItem(SELECTION_KEY);
  } catch {
    return null;
  }
}

/** Open as the person left it; where they never chose, open on a roomy window and closed on a small one. */
function readToolsOpen() {
  const small = typeof matchMedia === 'function' && matchMedia(SMALL_WINDOW).matches;
  try {
    return toolsOpenByDefault(localStorage.getItem(TOOLS_OPEN_KEY), small);
  } catch {
    return toolsOpenByDefault(null, small);
  }
}

function readShowFrame() {
  try {
    return localStorage.getItem(SHOW_FRAME_KEY) !== 'false';
  } catch {
    return true;
  }
}

/** On until turned off, as the Mac app's setting of the same name is. */
function readShowTouches(): boolean {
  try {
    return localStorage.getItem(SHOW_TOUCHES_KEY) !== 'false';
  } catch {
    return true;
  }
}

function readScreenshotFrame(): boolean {
  try {
    return localStorage.getItem(SCREENSHOT_FRAME_KEY) === 'true';
  } catch {
    return false;
  }
}

function readDesignTools(): DesignToolsState {
  const defaults = DEFAULT_DESIGN_TOOLS;
  try {
    const raw = localStorage.getItem(DESIGN_TOOLS_KEY);
    if (!raw) return defaults;
    const saved = JSON.parse(raw) as Partial<DesignToolsState>;
    return {
      ...defaults,
      showGrid: Boolean(saved.showGrid),
      gridSpacing: Number(saved.gridSpacing) || defaults.gridSpacing,
      gridColor: typeof saved.gridColor === 'string' ? saved.gridColor : defaults.gridColor,
      gridOpacity: Number.isFinite(saved.gridOpacity) ? Number(saved.gridOpacity) : defaults.gridOpacity,
      showRulers: Boolean(saved.showRulers),
    };
  } catch {
    return defaults;
  }
}

/** "iPhone 17 Pro 2026-12-05 at 14.03.27.png" */
function screenshotName(deviceName: string) {
  return `${captureName(deviceName)}.png`;
}

function followVisibility(listener: () => void): () => void {
  document.addEventListener('visibilitychange', listener);
  return () => document.removeEventListener('visibilitychange', listener);
}
const isPageVisible = () => document.visibilityState !== 'hidden';

interface AppProps {
  onFrozenReview?: (deviceId: string, image: string) => void;
  onSelection?: (deviceId: string | null, held: boolean) => void;
}

export function App(props: AppProps = {}) {
  return management ? <FleetDeviceDialog target={management} pairingCode={initialPairingCode} /> : <RemoteApp {...props} />;
}

function RemoteApp({ onFrozenReview, onSelection }: AppProps) {
  // DOM refs for Mirror & focus management.
  const stageRef = useRef<HTMLDivElement>(null);
  const mediaInputRef = useRef<HTMLInputElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const modelCanvasRef = useRef<HTMLCanvasElement>(null);
  const modelOverlayRef = useRef<SVGSVGElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const homeButtonRef = useRef<HTMLDivElement>(null);
  const hingeRef = useRef<HTMLDivElement>(null);
  const foldPanelsRef = useRef<HTMLDivElement>(null);
  const cutoutRef = useRef<HTMLDivElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);
  const highlightRef = useRef<HTMLDivElement>(null);
  const sidebarRef = useRef<HTMLElement>(null);
  const hideSidebarButtonRef = useRef<HTMLButtonElement>(null);
  const showSidebarButtonRef = useRef<HTMLButtonElement>(null);

  // Imperative engine handles (not React render state).
  const protocolRef = useRef<Awaited<ReturnType<typeof loadProtocol>> | null>(null);
  const connectionRef = useRef<Connection | null>(null);
  // The single view's mirror and input. The page's actions go through `mirrorRef` and `inputRef`,
  // which are the selected device's on the canvas while it shows, and these otherwise.
  const mainMirrorRef = useRef<Mirror | null>(null);
  const captureFrame = useCallback<FrameSource>(screen => mainMirrorRef.current?.captureFrame(screen) ?? null, []);
  const mainInputRef = useRef<InputController | null>(null);
  const canvasActiveRef = useRef(false);
  const canvasEnginesRef = useRef(new Map<string, CanvasEngine>());
  const canvasHandleRef = useRef<CanvasHandle>(null);
  const inputFactoryRef = useRef<((mirror: Mirror, stage: HTMLElement, touches: TouchStore) => InputController) | null>(null);
  const activeEngine = useCallback((): CanvasEngine | null => (canvasActiveRef.current
    ? canvasEnginesRef.current.get(selectedIdRef.current ?? '') ?? null
    : null), []);
  const mirrorRef = useMemo(() => ({
    get current(): Mirror | null {
      return canvasActiveRef.current ? activeEngine()?.mirror ?? null : mainMirrorRef.current;
    },
  }), [activeEngine]);
  const inputRef = useMemo(() => ({
    get current(): InputController | null {
      return canvasActiveRef.current ? activeEngine()?.input ?? null : mainInputRef.current;
    },
  }), [activeEngine]);
  /** Gives the keyboard to the screen the page's actions use. */
  const focusStage = useCallback(() => {
    (canvasActiveRef.current ? activeEngine()?.stage : stageRef.current)?.focus({ preventScroll: true });
  }, [activeEngine]);
  const highlightStateRef = useRef<ElementHighlight | null>(null);

  // Core UI state.
  const [fatalError, setFatalError] = useState<string | null>(null);
  const [connectionState, setConnectionState] = useState<ConnectionState>({
    name: 'connecting',
    message: 'Connecting to Tether…',
  });
  const [hostName, setHostName] = useState('Tether');
  const [reviewHost, setReviewHost] = useState<string | null>(null);
  /** The connected Mac's identifier, once the page knows it: the canvas is kept per Mac. */
  const [hostId, setHostId] = useState<string | null>(null);
  const comparison = useMemo(() => new Comparison(hostId), [hostId]);
  const [devices, setDevices] = useState<Device[]>([]);
  const [devicesReady, setDevicesReady] = useState(false);
  const [chosenId, setSelectedId] = useState(() => readSelection());
  const [gridActive, setGridActive] = useState(false);
  const [devicesLayout, setDevicesLayout] = useState<DevicesLayout>(() => {
    try {
      return localStorage.getItem(DEVICES_LAYOUT_KEY) === 'grid' ? 'grid' : 'canvas';
    } catch {
      return 'canvas';
    }
  });
  const gridActiveRef = useRef(false);

  const focusStageOnReturn = useRef(false);
  const [bootingIds, setBootingIds] = useState(() => new Set<string>());
  const [shuttingDownIds, setShuttingDownIds] = useState(() => new Set<string>());
  const [offeredTools, setOfferedTools] = useState<RemoteTool[]>([]);
  const [toolsOpen, setToolsOpen] = useState(() => readToolsOpen());
  // The host's agent activity (Agent tab, MCP pill), and a tab the pill asked the inspector for.
  const [agentStore, setAgentStore] = useState<AgentStore | null>(null);
  const [toolsTabRequest, setToolsTabRequest] = useState<{ id: string } | null>(null);
  const [showsFrame, setShowsFrame] = useState(() => readShowFrame());
  const [sessionLinks, setSessionLinks] = useState<ReadonlyMap<string, string> | null>(null);
  const sessionsSnapshot = useSessions();
  const canvas = useCanvasModel(
    hostId,
    devices,
    devicesReady,
    showsFrame,
    linkedDevice !== null || initialSession !== null,
    {
      sessions: sessionsSnapshot,
      keepsSessions: pageSessions.keepsSessions,
      fleetHub: connectionRef.current?.config?.fleetHub === true,
      protocolVersion: connectionRef.current?.protocolVersion ?? 0,
    },
  );
  const canvasActive = canvas.active && !gridActive;
  // A saved choice is a navigation preference. Actions need an actual, visible target.
  const connected = connectionState.name === 'connected';
  const canvasReady = connected && devicesReady && !canvas.waitingForSessions;
  const selectedId = gridActive || (canvasActive && (!canvasReady || !canvas.isMember(chosenId))) ? null : chosenId;
  // Clicking the selected row again can change permission without changing
  // its ID, including when the device is off and has no mirror to refresh.
  const [openRevision, setOpenRevision] = useState(0);
  // Shown when the page opens, as it was left.
  if (canvasActive && !canvasActiveRef.current && !gridActiveRef.current) canvasActiveRef.current = true;
  const canvasMembersRef = useRef(canvas.members);
  canvasMembersRef.current = canvas.members;
  const [showTouches, setShowTouches] = useState(() => readShowTouches());
  // Both change too often to be state of this component: see `lib/liveStore.ts`.
  const [touchStore] = useState(() => new TouchStore(readShowTouches()));
  const [statisticsStore] = useState(createStatisticsStore);
  const [sideButtonStore] = useState(() => new LiveStore<PlacedButton[]>([], sameButtons));
  useLayoutEffect(() => {
    touchStore.setEnabled(showTouches);
  }, [touchStore, showTouches]);
  const [capturesKeyboard, setCapturesKeyboard] = useState(false);
  const [typingFor, setTypingFor] = useState<string | null>(null);
  const [openURLFor, setOpenURLFor] = useState<string | null>(null);
  const [clipboardSheet, setClipboardSheet] = useState<{ owner: string; sheet: ClipboardSheet } | null>(null);
  // The device whose Shut Down is waiting to be confirmed.
  const [shutdownAsked, setShutdownAsked] = useState<string | null>(null);
  const [cycleAsked, setCycleAsked] = useState<{ id: string; kind: CycleKind } | null>(null);
  // Restarts and erases under way, by device. The ref is read where events arrive.
  const [cycles, setCycles] = useState<ReadonlyMap<string, PowerCycle>>(() => new Map());
  const cyclesRef = useRef(cycles);
  const [newSimulatorOpen, setNewSimulatorOpen] = useState(false);
  // The stopped Android emulator whose Edit… or Duplicate… sheet is open.
  const [editingEmulator, setEditingEmulator] = useState<Device | null>(null);
  const [duplicatingEmulator, setDuplicatingEmulator] = useState<Device | null>(null);
  const [nameAsked, setNameAsked] = useState<{ id: string; kind: 'rename' | 'clone' } | null>(null);
  /** The device whose destructive action is waiting for confirmation. */
  const [eraseAsked, setEraseAsked] = useState<{ id: string; kind: EraseKind } | null>(null);
  /** The devices whose mirror the person stopped; each stays stopped until Start Mirroring. */
  const [stoppedMirrorIds, setStoppedMirrorIds] = useState<ReadonlySet<string>>(
    () => (booked ? new Set() : readStoppedMirrors()),
  );
  const stoppedMirrorIdsRef = useRef(stoppedMirrorIds);
  /** Simulators this page muted, with the volume each had (null when it was not known). */
  const [mutedVolumes, setMutedVolumes] = useState(() => new Map<string, number | null>());
  /** Devices whose Mute or Unmute is still stepping the volume. */
  const [mutingIds, setMutingIds] = useState<ReadonlySet<string>>(() => new Set());
  const runRowActionRef = useRef<(device: Device, action: RowAction) => void>(() => {});
  const [viewInspectorOpen, setViewInspectorOpen] = useState(false);
  const [designTools, setDesignTools] = useState<DesignToolsState>(() => readDesignTools());
  const [screenGeometry, setScreenGeometry] = useState<{ rect: Rect | null; radius: string }>({
    rect: null,
    radius: '',
  });
  const [extraHighlights, setExtraHighlights] = useState<Array<{ rect: Rect; severity?: AccessibilitySeverity }>>([]);
  const [theme, setTheme] = useState(readThemeSettings);
  const glass = useWindowGlass(theme);
  const [streamCodec, setStreamCodec] = useState(() => booked ? 'mjpeg' as const : readStreamCodec());
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [screenshotFrame, setScreenshotFrame] = useState(readScreenshotFrame);
  const streamCodecRef = useRef(streamCodec);
  const [sidebarWidth, resizeSidebar] = usePanelWidth('sidebar', SIDEBAR_WIDTH_KEY);
  const [inspectorWidth, resizeInspector] = usePanelWidth('inspector', INSPECTOR_WIDTH_KEY);
  const [zoomState, setZoomState] = useState<{ mode: 'fit' | number; canZoomIn: boolean; canZoomOut: boolean }>({
    mode: 'fit',
    canZoomIn: true,
    canZoomOut: true,
  });
  // The Web Views tab's element picker, which takes the stage: input does not reach the device.
  const [stagePicker, setStagePicker] = useState<StagePicker | null>(null);
  // Visual review annotation mode on the frozen mirror screen.
  const [reviewActive, setReviewActive] = useState(false);
  const [reviewEditingReviewId, setReviewEditingReviewId] = useState<string | null>(null);
  const [reviewEditingToken, setReviewEditingToken] = useState<string | null>(null);
  const [reviewFrozenUrl, setReviewFrozenUrl] = useState<string | null>(null);
  const [reviewElements, setReviewElements] = useState<ReviewElementAnchor[]>([]);
  const [reviewNotes, setReviewNotes] = useState<DraftReviewNote[]>([]);
  const [reviewUndoStack, setReviewUndoStack] = useState<DraftReviewNote[][]>([]);
  const [reviewTool, setReviewTool] = useState<ReviewTool>('rect');
  const [reviewColor, setReviewColor] = useState<string>(DEFAULT_REVIEW_COLOR);
  const [reviewSnap, setReviewSnap] = useState(true);
  const [reviewSelectedId, setReviewSelectedId] = useState<string | null>(null);
  const [reviewEditingId, setReviewEditingId] = useState<string | null>(null);
  const [reviewAddingToId, setReviewAddingToId] = useState<string | null>(null);
  const [reviewContext, setReviewContext] = useState<ReviewContextOptions>(DEFAULT_REVIEW_CONTEXT);
  const [reviewPendingList, setReviewPendingList] = useState<PendingReviewRequest[]>([]);
  const reviewPending = reviewPendingList[0] ?? null;
  const [reviewDraftRequest, setReviewDraftRequest] = useState<PendingReviewRequest | null>(null);
  const [reviewLimits, setReviewLimits] = useState<ReviewContextOptions>();
  const [savedReview, setSavedReview] = useState<SavedReviewRecord | null>(null);
  const [reviewSubmitting, setReviewSubmitting] = useState(false);
  const [reviewError, setReviewError] = useState<string | null>(null);
  const [reviewErrorUnconfirmed, setReviewErrorUnconfirmed] = useState(false);

  const stageMode: StageMode = reviewActive ? 'review'
    : stagePicker ? 'inspect'
    : designTools.measuring ? 'measure' : designTools.magnifying ? 'magnify' : null;
  const stageModeRef = useRef(stageMode);
  useLayoutEffect(() => {
    onSelection?.(selectedId, stageMode !== null);
    return () => onSelection?.(null, true);
  }, [onSelection, selectedId, stageMode]);
  stageModeRef.current = stageMode;
  useLayoutEffect(() => {
    inputRef.current?.setHeld(stageMode !== null);
  }, [stageMode]);

  // Mirror snapshot state (updated only when mirror status, info, orientation or posture changes).
  const [mirrorView, setMirrorView] = useState<MirrorView>({
    deviceId: null,
    status: 'idle',
    reason: '',
    orientation: 'portrait',
    posture: null,
    capabilities: undefined,
    info: null,
    isModel3D: false,
    decoderFailed: false,
    softwareDecoding: false,
  });
  const [pendingFoldAngle, setPendingFoldAngle] = useState<number | null>(null);
  // The posture asked for, shown pressed while the hinge moves there, not the ones it passes.
  const [pendingFoldPosture, setPendingFoldPosture] = useState<Posture | null>(null);
  const [capturingScreenshot, setCapturingScreenshot] = useState(false);
  const [screenshot, setScreenshot] = useState<Screenshot | null>(null);
  const [recording, setRecording] = useState<{ deviceId: string; startedAt: number } | null>(null);
  const [hostRecordingBusy, setHostRecordingBusy] = useState(false);
  const [captureSession, setCaptureSession] = useState<string | null>(null);
  const [controlId, setControlId] = useState<string | null>(null);
  const [controlHint, setControlHint] = useState<string | null>(null);
  const [controlStates, setControlStates] = useState(new Map<string, ControlStatus>());
  const [toastMessage, setToastMessage] = useState('');
  const [pairDialogRequested, setPairDialogRequested] = useState(false);

  // Responsive sidebar layout.
  const [narrowMatches, setNarrowMatches] = useState(
    () => (typeof matchMedia === 'function' ? matchMedia(COMPACT_LAYOUT).matches : false),
  );
  const [mediumMatches, setMediumMatches] = useState(
    () => (typeof matchMedia === 'function' ? matchMedia(MEDIUM_LAYOUT).matches : false),
  );
  const [shortMatches, setShortMatches] = useState(
    () => (typeof matchMedia === 'function' ? matchMedia(SHORT_LAYOUT).matches : false),
  );
  // A Fleet device link has already answered the device picker. Opening the Mac
  // itself still shows that picker. A narrow popover never changes this choice.
  const [sidebarHidden, setSidebarHidden] = useState(() => !!linkedDevice && fleetRoute(location.pathname));
  const [sidebarPopover, setSidebarPopover] = useState(false);

  const toolsTabs = useMemo(() => availableTabs(offeredTools), [offeredTools]);
  const toolNameSet = useMemo(() => new Set(offeredTools.map((tool) => tool.name)), [offeredTools]);
  // For callbacks made once: the tools the host offers now.
  const toolNamesRef = useRef(toolNameSet);
  toolNamesRef.current = toolNameSet;
  const canReview = toolNameSet.has('save_review');
  const canGoBack = booked || toolNameSet.has('go_back');
  const canOpenURL = toolNameSet.has('open_url');
  const canHideKeyboard = toolNameSet.has('hide_keyboard');
  const canSendClipboardNow = canSendClipboard(toolNameSet);
  const canGetClipboardNow = canGetClipboard(toolNameSet);
  const canShutdown = toolNameSet.has('shutdown_device');
  const canInspect = canInspectViews(toolNameSet);
  const inspectorAvailable = !gridActive
    && (toolsTabs.length > 0 || Boolean(selectedId && devices.some((d) => d.id === selectedId)));
  const inspectorShown = inspectorAvailable && toolsOpen;
  const compact = narrowMatches || shortMatches || (mediumMatches && inspectorShown);
  const sidebarState = compact ? (sidebarPopover ? 'popover' : '') : (sidebarHidden ? 'hidden' : '');
  const sidebarShown = compact ? sidebarPopover : !sidebarHidden;
  useEffect(() => {
    if (!compact) setSidebarPopover(false);
  }, [compact]);

  useEffect(() => {
    if (typeof matchMedia !== 'function') return undefined;
    const narrow = matchMedia(COMPACT_LAYOUT);
    const medium = matchMedia(MEDIUM_LAYOUT);
    const short = matchMedia(SHORT_LAYOUT);
    const onNarrow = (event: MediaQueryListEvent) => setNarrowMatches(event.matches);
    const onMedium = (event: MediaQueryListEvent) => setMediumMatches(event.matches);
    const onShort = (event: MediaQueryListEvent) => setShortMatches(event.matches);
    narrow.addEventListener('change', onNarrow);
    medium.addEventListener('change', onMedium);
    short.addEventListener('change', onShort);
    return () => {
      narrow.removeEventListener('change', onNarrow);
      medium.removeEventListener('change', onMedium);
      short.removeEventListener('change', onShort);
    };
  }, []);

  // Toast helper.
  const toastTimerRef = useRef(0);
  const showToast = useCallback((message: string) => {
    clearTimeout(toastTimerRef.current);
    setControlHint(null);
    setToastMessage(message);
    toastTimerRef.current = setTimeout(() => setToastMessage(''), 6000);
  }, []);

  const pictureRect = useCallback(() => mirrorRef.current?.pictureFrame ?? null, [mirrorRef]);

  // Element highlight layout over either the 2D flat/bent screen or the 3D foldable surface.
  const layoutHighlight = useCallback(() => {
    const mirror = mirrorRef.current;
    const protocol = protocolRef.current;
    const engine = activeEngine();
    const overlay = engine ? engine.overlay : overlayRef.current;
    const highlight = engine ? engine.highlight : highlightRef.current;
    const active = highlightStateRef.current;
    if (!mirror || !protocol || !overlay || !highlight) return;

    // The frozen screenshot and SVG share the flat display, even when the live shell is folded.
    const projected = mirror.isModel3D && stageModeRef.current !== 'review';
    const nextRect = mirror.status === 'live' ? (projected ? mirror.screenBounds : mirror.frame) : null;
    const nextRadius = projected ? '0px' : mirror.screenRadius;
    setScreenGeometry((prev) => {
      if (
        prev.radius === nextRadius
        && prev.rect?.x === nextRect?.x
        && prev.rect?.y === nextRect?.y
        && prev.rect?.width === nextRect?.width
        && prev.rect?.height === nextRect?.height
      ) {
        return prev;
      }
      return { rect: nextRect ? { ...nextRect } : null, radius: nextRadius };
    });

    const picture = active && mirror.status === 'live' && mirror.touchTarget ? mirror.frame : null;
    if (typeof mirror.setHighlight === 'function') {
      const turns = protocol.quarterTurns(mirror.orientation);
      const handledBy3D = mirror.setHighlight(active, turns);
      if (handledBy3D) {
        overlay.hidden = true;
        for (const entry of mirror.overlays(overlay, highlight)) entry.overlay.hidden = true;
        setExtraHighlights((prev) => (prev.length ? [] : prev));
        return;
      }
    }
    overlay.hidden = true;
    const turns = protocol.quarterTurns(mirror.orientation);
    for (const { overlay: layer, highlight: box, x, y } of mirror.overlays(overlay, highlight)) {
      layer.hidden = !active?.frame || !picture;
      if (!active?.frame || !picture) continue;
      const rect = elementRect(active.frame, active.treeScreen, picture, turns);
      layer.style.left = `${picture.x - x}px`;
      layer.style.top = `${picture.y - y}px`;
      layer.style.width = `${picture.width}px`;
      layer.style.height = `${picture.height}px`;
      layer.style.borderRadius = mirror.screenRadius;
      box.style.left = `${rect.x - picture.x}px`;
      box.style.top = `${rect.y - picture.y}px`;
      box.style.width = `${Math.max(rect.width, 1)}px`;
      box.style.height = `${Math.max(rect.height, 1)}px`;
      box.dataset.hover = String(Boolean(active.isHover));
      if (active.severity) box.dataset.severity = active.severity;
      else delete box.dataset.severity;
    }
    if (active?.extraFrames?.length && picture) {
      setExtraHighlights(
        active.extraFrames.map((frame) => ({
          rect: elementRect(frame, active.treeScreen, picture, turns),
          severity: active.severity,
        })),
      );
    } else {
      setExtraHighlights((prev) => (prev.length ? [] : prev));
    }
  }, [mirrorRef, activeEngine]);

  useLayoutEffect(() => {
    layoutHighlight();
  }, [reviewActive, layoutHighlight]);

  const handleHighlightChange = useCallback((active: ElementHighlight | null) => {
    highlightStateRef.current = active;
    layoutHighlight();
  }, [layoutHighlight]);

  const devicesRef = useRef(devices);
  devicesRef.current = devices;
  const offeredToolsRef = useRef(offeredTools);
  offeredToolsRef.current = offeredTools;
  const selectedIdRef = useRef(chosenId);
  selectedIdRef.current = chosenId;
  const shownRegistrationRef = useRef<string | null>(null);
  const onSelectedRegistrationChangeRef = useRef<() => void>(() => {});

  const awaitingChoice = useRef(buildLink);
  const syncMirror = useCallback((list = devicesRef.current, chosenId = selectedIdRef.current) => {
    const connection = connectionRef.current;
    const mirror = mainMirrorRef.current;
    const input = mainInputRef.current;
    if (!connection || !mirror || !input) return;
    const device = list.find((entry) => entry.id === chosenId) ?? null;
    const nextRegistration = normalizeDeviceRegistration(device?.registrationId);
    const kept = pageSessions.keepsSessions;
    if (
      mirror.deviceId !== null &&
      device?.id === mirror.deviceId &&
      shownRegistrationRef.current !== nextRegistration &&
      !endedStays({ kept, status: mirror.status, lost: mirror.endedByConnection })
    ) {
      input.cancelAll();
      mirror.stop();
      shownRegistrationRef.current = null;
    }
    const step = streamStep({
      wanted: device?.id ?? null,
      // Being restarted or erased: the page says so in place of the picture, so there is none to
      // show behind that, or to touch.
      streamable: !gridActiveRef.current && !canvasActiveRef.current && device?.state === 'booted'
        && connection.isConnected && !stoppedMirrorIdsRef.current.has(device.id) && !cyclesRef.current.has(device.id),
      session: device ? pageSessions.book.session(device.id) : undefined,
      shown: mirror.deviceId,
      status: mirror.status,
      lost: mirror.endedByConnection,
      kept,
      takingOver: device ? pageSessions.isTakingOver(device.id) : false,
    });
    if (step === 'stop') {
      input.cancelAll();
      mirror.stop(true);
      shownRegistrationRef.current = null;
    } else if (step === 'start' && device) {
      input.cancelAll();
      const ended = pageSessions.endedStreams.getSnapshot().get(device.id);
      if (pageSessions.keepsSessions && ended !== undefined) {
        mirror.restoreEnded(device.id, ended);
        return;
      }
      if (awaitingChoice.current) return;
      const intent = pageSessions.view(device.id);
      if (intent === 'idle') {
        if (mirror.deviceId) mirror.stop(true);
        return;
      }
      shownRegistrationRef.current = nextRegistration;
      mirror.show(device.id, device, intent === 'preview');
    } else if (device) {
      mirror.updateDevice(device);
    }
  }, []);

  /** Shows the state of the mirror the page's actions use, or of none. */
  const publishMirror = useCallback(() => {
    inputRef.current?.syncDisplay();
    const m = mirrorRef.current;
    setMirrorView({
      deviceId: m?.deviceId ?? null,
      status: m?.status ?? 'idle',
      reason: m?.reason ?? '',
      orientation: m?.orientation ?? 'portrait',
      posture: m?.posture ?? null,
      capabilities: m?.capabilities,
      info: m?.info ?? null,
      isModel3D: m?.isModel3D ?? false,
      decoderFailed: m?.decoderFailed ?? false,
      softwareDecoding: m?.softwareDecoding ?? false,
    });
    if (m && !canvasActiveRef.current) {
      setZoomState({
        mode: m.zoomState.mode,
        canZoomIn: m.zoomState.canZoomIn,
        canZoomOut: m.zoomState.canZoomOut,
      });
    }
    layoutHighlight();
  }, [inputRef, mirrorRef, layoutHighlight]);

  const recoveryRef = useRef<{ owner: string; text: string } | null>(null);
  const [recovery, setRecovery] = useState<{ owner: string; text: string } | null>(null);
  const reviewEditTokenRef = useRef(0);
  const reviewDraftSessionRef = useRef<SavedReviewEditSnapshot | null>(null);
  const submittingReview = useRef<SavedReviewEditSnapshot | null>(null);
  const originalNoteText = useRef(new Map<string, string>());

  const endReview = useCallback(() => {
    reviewEditTokenRef.current += 1;
    reviewDraftSessionRef.current = null;
    submittingReview.current = null;
    recoveryRef.current = null;
    originalNoteText.current.clear();
    setReviewActive(false);
    setReviewDraftRequest(null);
    setReviewEditingReviewId(null);
    setReviewEditingToken(null);
    setReviewLimits(undefined);
    setReviewFrozenUrl(null);
    setReviewElements((prev) => (prev.length ? [] : prev));
    setReviewNotes((prev) => (prev.length ? [] : prev));
    setReviewUndoStack((prev) => (prev.length ? [] : prev));
    setReviewSelectedId(null);
    setReviewEditingId(null);
    setReviewAddingToId(null);
    setReviewError(null);
    setReviewErrorUnconfirmed(false);
    setReviewSubmitting(false);
  }, []);

  const toggleGrid = useCallback(() => {
    if (gridActiveRef.current) {
      setGridActive(false);
      return;
    }
    gridActiveRef.current = true;
    pageSessions.leave();
    endReview();
    if (canvasActiveRef.current) {
      canvasActiveRef.current = false;
      canvas.setActive(false);
    }
    syncMirror();
    setGridActive(true);
  }, [syncMirror, canvas, endReview]);

  useLayoutEffect(() => {
    // The tiles dispose their mirrors during layout cleanup before the single mirror starts.
    if (gridActive || !gridActiveRef.current) return;
    gridActiveRef.current = false;
    syncMirror();
    if (focusStageOnReturn.current) focusStage();
    focusStageOnReturn.current = false;
  }, [gridActive, syncMirror, focusStage]);

  // The canvas already owns the target mirror. Publish its controls with the
  // selection so the toolbar need not wait for an effect after the switch.
  const selectId = useCallback((id: string | null) => {
    if (selectedIdRef.current === id) return;
    endReview();
    setRecovery(null);
    selectedIdRef.current = id;
    setSelectedId(id);
    if (canvasActiveRef.current) publishMirror();
  }, [publishMirror, endReview]);

  /** A click on the canvas's empty space selected nothing: no device is selected for it meanwhile. */
  const canvasDeselectedRef = useRef(false);
  const chooseSelection = useCallback((id: string) => {
    canvasDeselectedRef.current = false;
    selectId(id);
    try {
      if (!booked && remembersSelection(id)) localStorage.setItem(SELECTION_KEY, id);
    } catch {
      // Storage unavailable.
    }
  }, [selectId]);

  const toggleCanvas = useCallback(() => {
    if (canvasActiveRef.current) {
      pageSessions.leave();
      focusStageOnReturn.current = true;
      canvas.setActive(false);
      return;
    }
    canvasActiveRef.current = true;
    pageSessions.leave();
    // The single view's mirror stops: the canvas draws the selected device itself.
    if (gridActiveRef.current) setGridActive(false);
    else syncMirror();
    setCapturesKeyboard(false);
    mainInputRef.current?.setCapturesKeyboard(false);
    setDesignTools((prev) => (prev.measuring || prev.magnifying ? { ...prev, measuring: false, magnifying: false } : prev));
    endReview();
    canvas.setActive(true);
    const next = selectionOnEntering(canvas.members, selectedIdRef.current);
    if (next && next !== selectedIdRef.current) chooseSelection(next);
    else publishMirror();
  }, [canvas, syncMirror, chooseSelection, publishMirror, endReview]);

  useLayoutEffect(() => {
    // The canvas's devices dispose their mirrors during layout cleanup before the single one starts.
    if (canvas.active || !canvasActiveRef.current) return;
    canvasActiveRef.current = false;
    // Left with nothing selected, the page shows the canvas's first device alone.
    if (selectedIdRef.current === null && canvasMembersRef.current.length) chooseSelection(canvasMembersRef.current[0].id);
    syncMirror();
    publishMirror();
    if (focusStageOnReturn.current) focusStage();
    focusStageOnReturn.current = false;
  }, [canvas.active, syncMirror, publishMirror, focusStage, chooseSelection]);

  /** Selects nothing on the canvas, until a device is clicked or chosen in the sidebar. */
  const clearCanvasSelection = useCallback(() => {
    if (!canvasActiveRef.current || selectedIdRef.current === null) return;
    canvasDeselectedRef.current = true;
    selectId(null);
    setCapturesKeyboard(false);
  }, [selectId]);

  /** One device, or several on the canvas or in the Grid; the layout chosen is the button's next time. */
  const chooseView = useCallback((view: 'single' | DevicesLayout) => {
    if (view !== 'single') {
      setDevicesLayout(view);
      try {
        localStorage.setItem(DEVICES_LAYOUT_KEY, view);
      } catch {
        // Storage unavailable.
      }
    }
    if (view === 'canvas') {
      if (!canvasActiveRef.current) toggleCanvas();
    } else if (view === 'grid') {
      if (!gridActiveRef.current) toggleGrid();
    } else if (gridActiveRef.current) {
      toggleGrid();
    } else if (canvasActiveRef.current) {
      toggleCanvas();
    }
  }, [toggleCanvas, toggleGrid]);

  // On the canvas the selection is one of its devices, while it has any, unless a click on the
  // empty space selected nothing.
  useEffect(() => {
    if (!canvasActive || !canvasReady || !canvas.members.length) return;
    if (chosenId === null && canvasDeselectedRef.current) return;
    const next = selectionOnEntering(canvas.members, chosenId);
    if (next && next !== chosenId) chooseSelection(next);
  }, [canvasActive, canvasReady, canvas.members, chosenId, chooseSelection]);

  const canvasEngine = useCallback((id: string, engine: CanvasEngine | null) => {
    if (engine) canvasEnginesRef.current.set(id, engine);
    else if (canvasEnginesRef.current.get(id)) canvasEnginesRef.current.delete(id);
    if (id === selectedIdRef.current && canvasActiveRef.current) publishMirror();
  }, [publishMirror]);

  const canvasZoomChange = useCallback((zoom: CanvasZoomState) => {
    if (canvasActiveRef.current) setZoomState(zoom);
  }, []);

  /** What the zoom controls and shortcuts act on: the canvas's surface, or the single mirror. */
  const zoomTarget = useCallback(() => (canvasActiveRef.current ? canvasHandleRef.current : mainMirrorRef.current), []);

  // Bootstrap WASM protocol, Connection, Mirror and InputController once on mount.
  useEffect(() => {
    if (!globalThis.isSecureContext) {
      setFatalError(INSECURE_CONTEXT_MESSAGE);
      setConnectionState({ name: 'failed', message: INSECURE_CONTEXT_MESSAGE });
      return undefined;
    }

    let cancelled = false;
    let cleanupAll = () => {};

    const onHashChange = () => {
      if (location.hash.startsWith('#pair=')) location.reload();
    };
    window.addEventListener('hashchange', onHashChange);

    loadProtocol().then((protocol) => {
      if (cancelled) return;
      const stage = stageRef.current;
      const canvas = canvasRef.current;
      if (!stage || !canvas) return;
      protocolRef.current = protocol;

      const credentials = new Credentials(protocol.generateIdentity);
      const connection = new Connection(protocol, credentials, booking);
      // A build review can name an existing hold, but opening it must not resume that hold.
      connection.resumeTarget = buildLink && initialSession !== 'invalid' ? null : initialSession;
      connectionRef.current = connection;
      const agents = new AgentStore(connection);
      setAgentStore(agents);

      const mirror = new Mirror({
        followsDisplayRate: true,
        protocol,
        connection,
        stage,
        canvas,
        codecPreference: streamCodecRef.current,
        keepsEnded: () => pageSessions.keepsSessions,
        inUse: () => Boolean(mainInputRef.current?.isTouching),
        canRestartLegacy: id => pageSessions.view(id) === 'open' && !pageSessions.isTakingOver(id),
        onEnded: (deviceId, reason) => pageSessions.streamEnded(deviceId, reason),
        modelCanvas: modelCanvasRef.current,
        modelOverlay: modelOverlayRef.current,
        frame: {
          body: bodyRef.current,
          cutout: cutoutRef.current,
          homeButton: homeButtonRef.current,
          hinge: hingeRef.current,
          foldPanels: foldPanelsRef.current,
          sideButtons: sideButtonStore,
        },
        // While the canvas shows, its selected device's mirror is the one shown.
        onChange: () => {
          if (canvasActiveRef.current) mainInputRef.current?.syncDisplay();
          else publishMirror();
        },
      });
      mirror.setShowsFrame(readShowFrame());
      mainMirrorRef.current = mirror;

      // Turns go out one call at a time; a failed turn says why once and drops the rest.
      const crown = new CrownTurner(
        (deviceId, turn) => connection.request((requestId) =>
          callToolMessage(requestId, deviceId, 'rotate_crown', rotateCrownArguments(turn)))
          .then((result) => { if (result.type === 'tool' && result.isError) throw new Error(result.text); }),
        (error) => showToast(forPeople(errorMessage(error))),
      );
      // ⌘C and ⌘X: the host presses the key and sends back what the device copied.
      const copier = new DeviceCopier({
        controlKey: id => pageSessions.controlKey(id),
        offered: () => (offeredToolsRef.current.length
          ? offeredToolsRef.current.some((tool) => tool.name === 'copy_selection') : null),
        copy: async (deviceId, cut) => {
          const result = await connection.request((requestId) =>
            callToolMessage(requestId, deviceId, 'copy_selection', { cut, format: 'json' }));
          if (result.type !== 'tool') throw new Error('Tether sent no answer to the copy.');
          if (result.isError) throw new Error(forPeople(result.text));
          return JSON.parse(result.text) as CopyAnswer;
        },
        deviceName: (deviceId) => devicesRef.current.find((entry) => entry.id === deviceId)?.name,
        say: showToast,
      });
      // The single view's input, and each canvas device's, are made alike.
      const hintControl = (id: string) => {
        const device = devicesRef.current.find(entry => entry.id === id);
        if (!device || !offersControl(device, new Set(offeredToolsRef.current.map(tool => tool.name)))) return false;
        showToast(`${device.name} is view only.`);
        setControlHint(device.id);
        return true;
      };
      const makeInput = (shown: Mirror, target: HTMLElement, touches: TouchStore) => new InputController({
        protocol,
        connection,
        mirror: shown,
        stage: target,
        touchVisuals: touches,
        onViewOnlyTap: hintControl,
        prepareText: (text) => {
          const typed = normalizeText(text);
          const device = devicesRef.current.find((entry) => entry.id === shown.deviceId);
          const refusal = pasteTooLarge(typed)
            ? PASTE_TOO_LARGE : typingRefusal(device, typed, connection.protocolVersion);
          if (refusal) showToast(refusal);
          return refusal ? null : typed;
        },
        copy: (deviceId, cut, press) => copier.take(deviceId, cut, press),
        pendingCopy: () => copier.pending(),
        crownFor: (deviceId) => {
          const device = devicesRef.current.find((entry) => entry.id === deviceId);
          if (!hasDigitalCrown(device, offeredToolsRef.current.map((tool) => tool.name))) return null;
          return (turn) => crown.turn(deviceId, turn);
        },
      });
      inputFactoryRef.current = makeInput;
      const input = makeInput(mirror, stage, touchStore);
      input.setHeld(stageModeRef.current !== null);
      mainInputRef.current = input;

      let devicesArrived = false;
      let firstLink = linkedDevice;
      let toolsSession = 0;

      const unsubscribers = [
        // Update the list and invalidate obsolete choices before syncing mirrors.
        pageSessions.attach(connection, showToast),
        connection.on('state', (state: ConnectionState) => {
          setConnectionState(state);
          if (connection.config?.storageKey) setHostId(connection.config.storageKey);
          if (state.name === 'connected' && state.hostName) {
            setHostName(state.hostName);
          } else if (connection.config?.hostName) {
            setHostName(connection.config.hostName);
          }
          if (state.name === 'needsPairing') {
            setPairDialogRequested(true);
          } else if (state.name !== 'pairing' && state.name !== 'connecting') {
            setPairDialogRequested(false);
          }
        }),
        connection.on('established', async (event: { version?: number }) => {
          // A picture the connection cut starts again; one that ended for another reason, with the
          // person's session, waits for them (see `endedStays`).
          const kept = pageSessions.keepsSessions;
          if (mirror.status === 'ended' && !endedStays({ kept, status: mirror.status, lost: mirror.endedByConnection })) {
            mirror.stop();
            shownRegistrationRef.current = null;
          }
          devicesArrived = false;
          const session = ++toolsSession;
          setOfferedTools([]);
          const version = event.version ?? 1;
          if (version >= TOOLS_PROTOCOL_VERSION) {
            let offered: RemoteTool[] = [];
            try {
              const result = await connection.request((requestId) => ({ type: 'listTools', requestId }));
              offered = result?.type === 'tools' ? result.tools : [];
            } catch {
              // A host that cannot list its tools offers none.
            }
            if (!cancelled && session === toolsSession) {
              setOfferedTools(offered);
            }
          }
        }),
        connection.on('devices', ({ devices: list }: { devices: Device[] }) => {
          setBootingIds((prev) => {
            if (!prev.size) return prev;
            const next = new Set(prev);
            for (const id of prev) {
              if (list.find((d) => d.id === id)?.state !== 'shutdown') next.delete(id);
            }
            return next.size === prev.size ? prev : next;
          });
          setShuttingDownIds((prev) => {
            if (!prev.size) return prev;
            const next = new Set(prev);
            for (const id of prev) {
              if (list.find((d) => d.id === id)?.state !== 'booted') next.delete(id);
            }
            return next.size === prev.size ? prev : next;
          });
          const prevList = devicesRef.current;
          const prevSelectedId = selectedIdRef.current;
          const prevSelected = prevSelectedId ? prevList.find((d) => d.id === prevSelectedId) ?? null : null;
          const nextSelected = prevSelectedId ? list.find((d) => d.id === prevSelectedId) ?? null : null;
          const selectedRegistrationChanged = Boolean(
            prevSelected &&
            nextSelected &&
            normalizeDeviceRegistration(prevSelected.registrationId) !== normalizeDeviceRegistration(nextSelected.registrationId),
          );
          setDevices(list);
          setDevicesReady(true);
          devicesRef.current = list;
          if (selectedRegistrationChanged) {
            onSelectedRegistrationChangeRef.current();
          }
          if (canvasActiveRef.current) {
            const kept = pageSessions.keepsSessions;
            for (const [id, engine] of canvasEnginesRef.current) {
              const prevEntry = prevList.find((d) => d.id === id);
              const nextEntry = list.find((d) => d.id === id);
              if (
                prevEntry &&
                nextEntry &&
                nextEntry.state === 'booted' &&
                normalizeDeviceRegistration(prevEntry.registrationId) !== normalizeDeviceRegistration(nextEntry.registrationId) &&
                !endedStays({ kept, status: engine.mirror.status, lost: engine.mirror.endedByConnection })
              ) {
                engine.restart();
              }
            }
          }
          for (const id of cyclesRef.current.keys()) {
            stepCycle(id, (cycle) => cycleObserved(cycle, list.find((d) => d.id === id)));
          }
          let chosen = selectedIdRef.current;
          if (!devicesArrived) {
            devicesArrived = true;
            const managed = pageSessions.keepsSessions || connection.config?.fleetHub;
            const resume = connection.resumeTarget;
            const hold = chosen ? pageSessions.book.session(chosen) : undefined;
            const resumed = resume && resume !== 'invalid' && resume.deviceId === chosen
              && hold?.holder.kind === 'you' && hold.waitingUntilMs === undefined;
            // A build link can resume only through an explicit click and the host's exact check.
            if (resumed) awaitingChoice.current = false;
            // A fresh device link is an explicit choice once. A resume has
            // already passed the host's exact session check. A stored ID
            // alone is never permission to open a device on a managed Mac.
            if (chosen && list.some(d => d.id === chosen) && !canvasActiveRef.current && !gridActiveRef.current
                && !pageSessions.endedStreams.getSnapshot().has(chosen)
                && !awaitingChoice.current && (resumed || (!initialSession && firstLink === chosen))) {
              pageSessions.open(chosen);
            } else if (!managed && !canvasActiveRef.current && !gridActiveRef.current
                && !linkedDevice && !initialSession && !list.some(d => d.id === chosen)) {
              chosen = list.find(d => d.state === 'booted')?.id ?? null;
              selectId(chosen);
            }
            firstLink = null;
            // The toolbars and the inspector come with the first device and leave its picture less
            // room. Drawn now, they are counted in the size its stream is asked for.
            flushSync(() => {
              setDevices(list);
              setDevicesReady(true);
              setSelectedId(chosen);
            });
          }
          syncMirror(list, chosen);
        }),
        // Input has no reply: the host says once why a device refused it.
        connection.on('inputRefused', ({ deviceId, message }: { deviceId: string; message: string }) => {
          const device = devicesRef.current.find((entry) => entry.id === deviceId);
          if (/control is not set up|tether control on/i.test(message) && hintControl(deviceId)) return;
          showToast(inputRefusedNotice(device?.name, message));
        }),
        connection.on('sessionLinks', ({ links }: { links: [string, string][] }) => setSessionLinks(new Map(links))),
        pageSound.attach(connection),
        pageMicrophone.attach(connection, showToast),
        pageMicrophone.status.subscribe(() => mirror.setSharingMicrophone(pageMicrophone.status.getSnapshot() !== 'off')),
        connection.on('disconnected', () => {
          setSessionLinks(null);
          setReviewHost(null);
          toolsSession += 1;
          setCaptureSession(null);
          setControlId(null);
          input.cancelAll();
          copier.reset();
          setDevicesReady(false);
          setOfferedTools([]);
        }),
      ];

      // Diagnostics and 1-second stats readout.
      const logsStats = new URLSearchParams(location.search).has('stats')
        || (() => { try { return localStorage.getItem('tether.stats') === '1'; } catch { return false; } })();
      const samples: Record<string, unknown>[] | null = logsStats ? [] : null;
      if (samples) {
        mirror.countPresented();
        globalThis.tetherStats = samples;
      }
      const statsTimer = setInterval(() => {
        const shown = mirrorRef.current;
        statisticsStore.set(shown?.statistics() ?? null);
        if (samples) {
          const entry = {
            visibility: document.visibilityState,
            ...connection.takeCounters(),
            ...mirror.takeCounters(),
            ...(mirror.streamId === null ? {} : connection.statistics(mirror.streamId)),
          };
          samples.push(entry);
          if (samples.length > 300) samples.shift();
          console.info('tether stats', JSON.stringify(entry));
        }
      }, 1000);

      const resizeObserver = new ResizeObserver(() => layoutHighlight());
      if (stageRef.current) resizeObserver.observe(stageRef.current);

      const onPageHide = () => connection.leave();
      const onOnline = () => connection.retryNow();
      const onPageShow = (event: PageTransitionEvent) => {
        if (event.persisted) connection.start(null);
      };
      window.addEventListener('pagehide', onPageHide);
      window.addEventListener('online', onOnline);
      window.addEventListener('pageshow', onPageShow);

      connection.start(initialPairingCode);

      cleanupAll = () => {
        clearInterval(statsTimer);
        resizeObserver.disconnect();
        window.removeEventListener('pagehide', onPageHide);
        window.removeEventListener('online', onOnline);
        window.removeEventListener('pageshow', onPageShow);
        for (const off of unsubscribers) off();
        input.destroy();
        mirror.destroy();
        connection.leave();
        agents.dispose();
      };
    }).catch((error: unknown) => {
      if (cancelled) return;
      console.error(error);
      const message = 'This page could not load its protocol module. Reload the page; if that does not '
        + 'help, rebuild Tether.';
      setFatalError(message);
      setConnectionState({ name: 'failed', message });
    });

    return () => {
      cancelled = true;
      window.removeEventListener('hashchange', onHashChange);
      clearTimeout(toastTimerRef.current);
      cleanupAll();
    };
  }, [layoutHighlight, publishMirror, selectId, syncMirror, touchStore, statisticsStore, mirrorRef, showToast]);

  const visibleDevice = useMemo(
    () => devices.find((device) => device.id === selectedId) ?? null,
    [devices, selectedId],
  );
  const hostConfig = connectionRef.current?.config;
  const fleet = hostConfig?.fleetHub === true && fleetRoute(location.pathname);
  const qaMember = fleet && hostConfig.fleetQA && hostConfig.fleetMember;
  const fleetBuildId = fleet && connected && devicesReady ? linkedBuildId : null;
  const buildTarget = fleetBuildId !== null && !gridActive && !canvasActive ? linkedDevice : null;
  const idle = !!visibleDevice && !sessionsSnapshot.byDevice.has(visibleDevice.id)
    && !pageSessions.endedStreams.getSnapshot().has(visibleDevice.id) && pageSessions.view(visibleDevice.id) === 'idle';
  // Only review metadata and the confirmation dialog can see a passive build target.
  const { unopened, selectedDevice, reviewDevice } = buildSelection(
    visibleDevice, idle, buildTarget, awaitingChoice.current,
  );
  const selectedDeviceRef = useRef(selectedDevice);
  selectedDeviceRef.current = selectedDevice;

  // One person per device: the page shows no picture of a device someone else has, and tells the
  // host which devices it shows (`lib/sessions.ts`).
  const sessionNow = useSessionClock(sessionsSnapshot);
  const endedStreams = useEndedStreams();
  const takingOverDevices = useTakingOverDevices();
  useEffect(() => syncMirror(), [sessionsSnapshot, takingOverDevices, syncMirror]);
  useEffect(() => {
    if (!connected || !devicesReady || ((gridActive || canvasActive) && !canvasReady)) return;
    if (awaitingChoice.current && !gridActive && !canvasActive) return;
    pageSessions.show(shownDevices({
      view: gridActive ? 'grid' : canvasActive ? 'canvas' : 'single',
      selectedId: selectedDevice?.id ?? null,
      canvasIds: canvas.members.map((member) => member.id),
      gridIds: devices.map((device) => device.id),
    }, sessionsSnapshot, endedStreams, takingOverDevices), !gridActive && !canvasActive ? selectedDevice?.id : undefined);
  }, [connected, devicesReady, gridActive, canvasActive, canvasReady, selectedDevice, canvas.members, devices,
    sessionsSnapshot, endedStreams, takingOverDevices, openRevision]);

  const canTouchFingerprintSelected =
    Boolean(selectedDevice && canTouchFingerprint(selectedDevice)) && toolNameSet.has('system_action');
  const liveDevice = connected && selectedDevice?.state === 'booted' ? selectedDevice : null;
  // Why this person may not act on the selected device: someone else holds it.
  const selectedHeld = selectedDevice
    ? heldReason(selectedDevice.name, sessionsSnapshot.byDevice.get(selectedDevice.id)) : null;
  const holder = selectedDevice ? sessionsSnapshot.byDevice.get(selectedDevice.id) : null;
  const control = deviceControlState({
    connected,
    devicesReady,
    fleet,
    keepsSessions: sessionsSnapshot.kept || pageSessions.keepsSessions,
    device: selectedDevice,
    selectedHeld,
    session: holder ?? undefined,
    takingOver: Boolean(selectedDevice && takingOverDevices.has(selectedDevice.id)),
  });
  const ending = useEnding(selectedDevice?.id);
  const endedVisible = useEndedHere(visibleDevice?.id);
  const endedHere = !!selectedDevice && endedVisible;
  useLayoutEffect(() => {
    // The End Session button disappears on success. Keep the next Tab in the
    // device area unless the user has already moved to another control.
    if (endedVisible && document.activeElement === document.body && !document.querySelector('dialog[open]')) {
      document.getElementById('device-title')?.focus({ preventScroll: true });
    }
  }, [endedVisible]);
  const ended = ending || endedHere || Boolean(selectedDevice && pageSessions.keepsSessions && endedStreams.has(selectedDevice.id));
  const controlReady = Boolean(liveDevice && control.ready && !ended);
  const canShakeSelected = controlReady && Boolean(selectedDevice && canShake(selectedDevice)) && toolNameSet.has('system_action');
  const liveDeviceRegistration = normalizeDeviceRegistration(liveDevice?.registrationId);
  const viewedId = liveDevice?.id ?? null;
  const viewGrant = useSyncExternalStore(pageSessions.subscribeControls,
    () => viewedId && pageSessions.screenshotKey(viewedId));
  // Returning to a selection must not resume a request begun before leaving
  // it. Watching an agent allows a screenshot but never typing or flow capture.
  const screenTarget = useMemo(() => viewedId && viewGrant ? {
    deviceId: viewedId, grant: viewGrant, registration: liveDeviceRegistration,
  } : null, [viewedId, viewGrant, liveDeviceRegistration]);
  const activeScreenTarget = useRef(screenTarget);
  useLayoutEffect(() => {
    activeScreenTarget.current = screenTarget;
    return () => { activeScreenTarget.current = null; };
  }, [screenTarget]);
  const screenCurrent = () => !!screenTarget && screenTarget === activeScreenTarget.current
    && selectedIdRef.current === screenTarget.deviceId && !gridActiveRef.current
    && pageSessions.screenshotKey(screenTarget.deviceId) === screenTarget.grant
    && devicesRef.current.some(device => device.id === screenTarget.deviceId && device.state === 'booted'
      && normalizeDeviceRegistration(device.registrationId) === screenTarget.registration);
  const controlTarget = controlReady && screenTarget && pageSessions.controlKey(screenTarget.deviceId) === screenTarget.grant
    ? screenTarget : null;
  const controlOwner = controlTarget && JSON.stringify(controlTarget);
  const activeControlTarget = useRef(controlTarget);
  useLayoutEffect(() => {
    activeControlTarget.current = controlTarget;
    setClipboardSheet(null);
    setTypingFor(null);
    setOpenURLFor(null);
    return () => { activeControlTarget.current = null; };
  }, [controlTarget]);
  const controlCurrent = () => !!controlTarget && controlTarget === activeControlTarget.current && screenCurrent()
    && pageSessions.controlKey(controlTarget.deviceId) === controlTarget.grant;
  const captureKey = liveDevice && !canvasActive && mirrorView.deviceId === liveDevice.id
    && mirrorView.status === 'live' && mirrorView.info ? controlOwner : null;
  // Keep microphone ownership tied to the stream and session, including when
  // a new session reuses the same stream ID.
  const captureStream = captureKey ? mirrorView.info?.streamId : undefined;
  const microphoneStreams = useSyncExternalStore(pageMicrophone.available.subscribe, pageMicrophone.available.getSnapshot);
  const microphoneStatus = useSyncExternalStore(pageMicrophone.status.subscribe, pageMicrophone.status.getSnapshot);
  const captureCurrent = () => controlCurrent() && !canvasActiveRef.current && captureStream !== undefined
    && mirrorRef.current?.deviceId === liveDevice?.id && mirrorRef.current?.streamId === captureStream;
  useLayoutEffect(() => {
    if (captureStream === undefined || !controlTarget) return;
    return pageSessions.followControl(controlTarget.deviceId, controlTarget.grant, () => pageMicrophone.stop());
  }, [captureStream, controlTarget]);
  useLayoutEffect(() => {
    if (captureSession && captureKey !== captureSession) setCaptureSession(null);
  }, [captureKey, captureSession]);
  const autoDevice = fleet && captureKey && !captureSession && holder?.holder.kind === 'you'
    && holder.waitingUntilMs === undefined ? liveDevice?.id : undefined;
  const autoControl = autoDevice && pageSessions.controlKey(autoDevice);
  const eligible = useCallback(() => !!autoDevice && !!autoControl && connectionRef.current?.isConnected === true
    && pageSessions.controlKey(autoDevice) === autoControl, [autoDevice, autoControl]);
  const recovering = ['connecting', 'waiting'].includes(connectionState.name)
    || (connected && (!devicesReady || !sessionLinks || (!!holder && holder.holder.kind === 'you'
      && !!selectedId && sessionLinks.has(selectedId) && !captureKey && !ended && !canvasActive && !gridActive)));
  const automatic = useManualCapture(hostConfig?.fleetCapture ? hostConfig.fleetMember : undefined, autoDevice,
    autoDevice ? sessionLinks?.get(autoDevice) : undefined, recovering, eligible);
  const buildId = reviewDevice ? fleetBuildId : null;
  const buildDetails = useFleetBuild(buildId);
  const build = buildDetails.build;
  const matchingBuild = build && reviewDevice && buildMatches(build, reviewDevice) ? build.id : null;
  const sharedBuild = selectedDevice ? matchingBuild : null;
  const [reviewEnded, setReviewEnded] = useState(false);
  const endSharedBuildReview = useCallback(() => setReviewEnded(true), []);
  useSessionCleanup(connectionRef.current, sharedBuild === null ? undefined : selectedDevice?.id, endSharedBuildReview);
  useLayoutEffect(() => {
    if (sharedBuild !== null) setReviewEnded(false);
  }, [sharedBuild]);
  useLayoutEffect(() => {
    const connection = connectionRef.current;
    if (!fleet || !connected || !devicesReady || !connection) return;
    let address = location.href;
    if (linkedDevice && (selectedId !== linkedDevice || gridActive || canvasActive)) {
      address = withoutDeviceLink(address) ?? address;
    } else if (linkedDevice && linkedBuildId && (reviewEnded || build || buildDetails.error)) {
      address = reviewWindowURL(address, linkedDevice, reviewEnded ? null : matchingBuild) ?? address;
    }
    if (!awaitingChoice.current && sessionLinks && !gridActive && !canvasActive && selectedId) {
      const previous = connection.resumeTarget;
      const sessionId = sessionLinks.get(selectedId);
      const target = previous && previous !== 'invalid' && previous.deviceId === selectedId ? previous
        : sessionId ? { deviceId: selectedId, sessionId } : null;
      connection.resumeTarget = target;
      address = sessionWindowURL(address, target) ?? address;
    } else if (gridActive || canvasActive || !selectedId) {
      connection.resumeTarget = null;
      address = sessionWindowURL(address, null) ?? address;
    }
    if (address !== location.href) {
      try { history.replaceState(history.state, '', address); } catch {}
    }
  }, [fleet, connected, devicesReady, build, buildDetails.error, matchingBuild, reviewEnded, sessionLinks, gridActive, canvasActive, selectedId, openRevision]);
  const installBlocked = reviewDevice ? heldReason(reviewDevice.name, sessionsSnapshot.byDevice.get(reviewDevice.id))
    ?? appInstallRefusal(connectionRef.current?.protocolVersion ?? 0, toolNameSet) : null;
  const installRefusal = build && reviewDevice ? buildRefusal(build, reviewDevice) ?? installBlocked : null;
  const qaSession = reviewDevice ? sessionLinks?.get(reviewDevice.id) ?? null : null;
  const resumeOnly = awaitingChoice.current && initialSession && initialSession !== 'invalid'
    && initialSession.deviceId === reviewDevice?.id
    ? reviewWindowURL(location.href, initialSession.deviceId, null) : null;
  const qaRefusal = matchingBuild !== null && build?.status_label !== 'Done' ? installBlocked : installRefusal;
  const fleetTarget = build && !installRefusal ? liveDevice : null;
  const activeCapabilities = connected && mirrorView.deviceId === selectedDevice?.id
    ? mirrorView.capabilities
    : undefined;
  // The device photos and videos go to, when the live mirror's device takes them.
  const mediaDeviceId = controlTarget && mirrorView.status === 'live' && liveDevice?.id === mirrorView.deviceId
    && liveDevice && acceptsMedia(liveDevice) ? liveDevice.id : null;
  const appInstall = useAppInstall(connectionRef.current, toolNameSet, fleetTarget);
  /** Installs files on a device by its ID, when that device is running. */
  const installApps = (id: string | null, files: File[], folders: string[]) => {
    const visible = canvasActive
      ? canvasReady && canvasActiveRef.current && id && canvasEnginesRef.current.has(id)
      : !gridActiveRef.current && !canvasActiveRef.current && id === selectedIdRef.current;
    const device = connected && visible ? devicesRef.current.find(entry => entry.id === id && entry.state === 'booted') : null;
    const ready = device && deviceControlState({
      connected, devicesReady, fleet, keepsSessions: pageSessions.keepsSessions,
      device, selectedHeld: null, session: pageSessions.book.session(device.id), takingOver: pageSessions.isTakingOver(device.id),
    }).ready;
    void appInstall.install(ready ? device : null, files, folders);
  };

  const handleThemeModeChange = useCallback((mode: ThemeMode) => {
    setTheme((current) => ({ ...current, mode }));
  }, []);

  const handleThemeIdChange = useCallback((themeId: string) => {
    setTheme((current) => ({ ...current, themeId }));
  }, []);

  const handleScreenshotFrameChange = useCallback((included: boolean) => {
    setScreenshotFrame(included);
    try {
      localStorage.setItem(SCREENSHOT_FRAME_KEY, String(included));
    } catch {
      // The choice lasts for this page only.
    }
  }, []);

  const handleStreamCodecChange = useCallback((preference: StreamCodecPreference) => {
    if (preference === streamCodecRef.current) return;
    streamCodecRef.current = preference;
    setStreamCodec(preference);
    saveStreamCodec(preference);
    inputRef.current?.cancelAll();
    mirrorRef.current?.setCodecPreference(preference);
  }, []);

  useEffect(() => {
    setPageTheme(theme.themeId, theme.mode);
    mainMirrorRef.current?.syncAppearance();
    for (const engine of canvasEnginesRef.current.values()) engine.mirror.syncAppearance();
  }, [theme]);

  // Sidebar controls.
  const showSidebar = useCallback((visible: boolean, moveFocus = true) => {
    if (compact) setSidebarPopover(visible);
    else setSidebarHidden(!visible);
    if (!moveFocus) return;
    requestAnimationFrame(() => {
      if (visible) {
        (sidebarRef.current?.querySelector<HTMLButtonElement>('button.device[aria-current="true"]')
          ?? sidebarRef.current?.querySelector<HTMLButtonElement>('button.device')
          ?? hideSidebarButtonRef.current)?.focus();
      } else {
        showSidebarButtonRef.current?.focus();
      }
    });
  }, [compact]);

  // A hidden Single mirror can still remember the end of this device.
  // Clear only that mirror on a deliberate return from Canvas or Grid.
  const openSingle = useCallback((id: string) => {
    awaitingChoice.current = false;
    pageSessions.leave();
    pageSessions.open(id);
    const mirror = mainMirrorRef.current;
    if (mirror?.deviceId === id && mirror.status === 'ended') mirror.stop();
    setOpenRevision(n => n + 1);
  }, []);

  const selectDevice = useCallback((id: string) => {
    const inCanvas = canvasActiveRef.current && canvasMembersRef.current.some(member => member.id === id);
    if (inCanvas) pageSessions.open(id);
    else openSingle(id);
    chooseSelection(id);
    if (compact) {
      setSidebarPopover(false);
    }
    if (gridActiveRef.current) {
      focusStageOnReturn.current = true;
      setGridActive(false);
      return;
    }
    if (canvasActiveRef.current) {
      // A device on the canvas is selected there; another shows alone, leaving the canvas.
      if (inCanvas) {
        canvasHandleRef.current?.reveal(id);
        const engine = canvasEnginesRef.current.get(id);
        if (engine && (engine.mirror.status === 'ended' || engine.mirror.status === 'idle')) engine.restart();
        if (compact) engine?.stage.focus({ preventScroll: true });
        return;
      }
      focusStageOnReturn.current = true;
      canvas.setActive(false);
      return;
    }
    if (compact) stageRef.current?.focus({ preventScroll: true });
    syncMirror(devicesRef.current, id);
  }, [compact, syncMirror, chooseSelection, canvas, openSingle]);

  const bootDevice = useCallback(async (device: Device, registration?: string) => {
    const connection = connectionRef.current;
    if (!connection) return;
    setBootingIds((prev) => new Set(prev).add(device.id));
    try {
      await connection.request(requestId => registration === undefined
        ? { type: 'boot', requestId, deviceId: device.id }
        : callToolMessage(requestId, device.id, 'flow_boot', { registration }));
    } catch (error) {
      setBootingIds((prev) => {
        const next = new Set(prev);
        next.delete(device.id);
        return next;
      });
      showToast(`${device.name} did not start. ${errorMessage(error)}`);
    }
  }, [showToast]);

  /** Calls a tool that acts on the Mac rather than a device: it names no device. */
  const callHostTool = useCallback(async (tool: string, args: Record<string, unknown>) => {
    const connection = connectionRef.current;
    if (!connection) throw new Error('Not connected to Tether.');
    return connection.request((requestId) => callToolMessage(requestId, '', tool, args));
  }, []);

  /** Calls a tool on one device. */
  const callDeviceTool = useCallback(async (deviceId: string, tool: string, args: Record<string, unknown>, signal?: AbortSignal) => {
    const connection = connectionRef.current;
    if (!connection) throw new Error('Not connected to Tether.');
    if (tool === SET_UP && signal) return requestSetup(connection, deviceId, args, signal);
    return connection.request((requestId) => callToolMessage(requestId, deviceId, tool, args));
  }, []);

  // In the canvas and the grid the toolbar acts on no single device, so none is asked.
  const offline = useOffline({
    device: gridActive || canvasActive ? null : selectedDevice,
    connected: controlReady && (selectedDevice?.kind !== 'simulator' || captureKey !== null),
    held: selectedHeld,
    keepsSessions: sessionsSnapshot.kept,
    sessionSince: holder?.sinceMs,
    busy: Boolean(selectedDevice && cycles.has(selectedDevice.id)),
    tools: toolNameSet,
    callTool: callDeviceTool,
    say: showToast,
  });

  const putCycle = useCallback((id: string, cycle: PowerCycle | null) => {
    const next = new Map(cyclesRef.current);
    if (cycle) next.set(id, cycle);
    else next.delete(id);
    cyclesRef.current = next;
    setCycles(next);
    syncMirror();
  }, [syncMirror]);

  /** Moves the device's restart or erase on, if one is under way. */
  const stepCycle = useCallback((id: string, step: (cycle: PowerCycle) => CycleStep) => {
    const current = cyclesRef.current.get(id);
    if (!current) return;
    const { cycle, toast } = step(current);
    if (cycle !== current) putCycle(id, cycle);
    if (toast) showToast(toast);
  }, [putCycle, showToast]);

  // The request that is each device's cycle now: an answer to an earlier one changes nothing.
  const cycleRequestRef = useRef(new Map<string, symbol>());
  const runCycle = useCallback(async (kind: CycleKind, device: Device) => {
    const request = Symbol();
    cycleRequestRef.current.set(device.id, request);
    const current = () => cycleRequestRef.current.get(device.id) === request;
    putCycle(device.id, startCycle(kind, device));
    const late = setTimeout(() => {
      if (current()) stepCycle(device.id, (cycle) => ({ cycle: cycleLate(cycle) }));
    }, CYCLE_LATE_MS);
    try {
      const tool = kind === 'restart' ? RESTART_TOOL : ERASE_TOOL;
      replyText(await callDeviceTool(device.id, tool, {}), 'answer');
      if (current()) stepCycle(device.id, cycleSucceeded);
    } catch (error) {
      if (current()) {
        stepCycle(device.id, (cycle) => cycleFailed(
          cycle, errorMessage(error), devicesRef.current.find((entry) => entry.id === device.id), isLost(error),
        ));
      }
    } finally {
      clearTimeout(late);
    }
  }, [callDeviceTool, putCycle, stepCycle]);

  const controlDevices = devices.filter(device => offersControl(device, toolNameSet)
    && !heldReason(device.name, sessionsSnapshot.byDevice.get(device.id)));
  const controlDevice = controlDevices.find(device => device.id === controlId);
  // A tool request can acquire a session. Never claim a free phone to update a menu label.
  const controlIds = JSON.stringify(controlDevices.filter(device => pageSessions.controlKey(device.id)).map(device => device.id));
  useEffect(() => {
    if (controlId) {
      if (!controlDevice) setControlId(null);
      return;
    }
    const ids: string[] = JSON.parse(controlIds);
    let current = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      const states = new Map<string, ControlStatus>();
      // A session has a small concurrency limit. Leave room for mirror tools.
      for (const id of ids) {
        if (!current) return;
        try { states.set(id, await readControl(callDeviceTool, id, pageSessions)); }
        catch { /* Opening the sheet retries and shows the reason. */ }
      }
      if (!current) return;
      setControlStates(states);
      if (ids.length) timer = setTimeout(refresh, 15000);
    }
    void refresh();
    return () => { current = false; clearTimeout(timer); };
  }, [controlIds, controlId, controlDevice, callDeviceTool]);

  const deviceActions = useCallback((device: Device): DeviceAction[] => {
    const mirroring = mirrorView.deviceId === device.id && mirrorView.status !== 'idle';
    const mirrorStopped = stoppedMirrorIds.has(device.id) && selectedId === device.id;
    const canCopy = globalThis.isSecureContext && typeof navigator.clipboard?.writeText === 'function';
    const busy = bootingIds.has(device.id) || shuttingDownIds.has(device.id) || cycles.has(device.id);
    const entries = deviceRowMenu(device, {
      tools: toolNameSet, mirroring, mirrorStopped, canCopy, canOpenWindow: typeof window.open === 'function', busy,
      held: heldReason(device.name, sessionsSnapshot.byDevice.get(device.id)),
      canvas: canvas.isMember(device.id) ? 'member' : addRefusal(canvas.members) ? 'full' : 'available',
      control: controlStates.get(device.id),
    });
    return entries.map((entry) => (entry === 'separator'
      ? entry
      : {
        label: entry.label,
        disabled: entry.disabled,
        destructive: entry.destructive,
        reason: entry.reason,
        onClick: () => runRowActionRef.current(device, entry.action),
      }));
  }, [controlStates, toolNameSet, mirrorView.deviceId, mirrorView.status, stoppedMirrorIds, selectedId, bootingIds, shuttingDownIds, cycles, canvas, sessionsSnapshot]);

  const emulatorSaved = useCallback((message: string) => {
    setEditingEmulator(null);
    showToast(message);
  }, [showToast]);

  /** The copy was made: select it, as after New Simulator. */
  const emulatorDuplicated = useCallback((id: string | null) => {
    setDuplicatingEmulator(null);
    if (id) selectDevice(id);
  }, [selectDevice]);

  /** The sheet made a simulator: select it, so it shows with Start as soon as Tether lists it. */
  const simulatorCreated = useCallback((id: string | null) => {
    setNewSimulatorOpen(false);
    if (id) selectDevice(id);
  }, [selectDevice]);

  // Foldable requests: sent on as the slider moves, the newest angle each interval.
  const foldSenderRef = useRef<FoldSender<FoldRequest> | null>(null);

  const fold = useCallback((target: FoldTarget) => {
    const mirror = mirrorRef.current;
    if (!mirror?.deviceId || !mirror.posture || !connectionRef.current) return;
    foldSenderRef.current ??= new FoldSender<FoldRequest>({
      send: async (request) => {
        const connection = connectionRef.current;
        const shown = mirrorRef.current;
        if (!connection || shown?.deviceId !== request.deviceId || !shown.posture) return;
        inputRef.current?.cancelAll();
        await connection.request((requestId) => ({ type: 'setPosture', requestId, ...request }));
      },
      failed: (request, error) => {
        if (request.deviceId === mirrorRef.current?.deviceId) {
          showToast(`The device did not fold. ${errorMessage(error)}`);
        }
      },
      idle: () => {
        setPendingFoldAngle(null);
        setPendingFoldPosture(null);
      },
    });
    bench?.foldRequested();
    setPendingFoldAngle(target.type === 'hingeAngle' ? target.degrees : null);
    setPendingFoldPosture(target.type === 'posture' ? target.posture : null);
    foldSenderRef.current.request({ deviceId: mirror.deviceId, target });
  }, [showToast]);

  const pressButton = useCallback((button: HardwareButton) => {
    const mirror = mirrorRef.current;
    const connection = connectionRef.current;
    if (!mirror?.deviceId || !connection) return;
    connection.send({ type: 'button', deviceId: mirror.deviceId, button });
    const device = devicesRef.current.find((entry) => entry.id === mirror.deviceId);
    const note = device && buttonNote(device, button);
    if (note) showToast(note);
  }, [showToast]);

  /** A button on the drawn device, held down for as long as the click that asked was. */
  const holdButton = useCallback((button: HardwareButton, ms: number) => {
    const deviceId = mirrorRef.current?.deviceId;
    if (!deviceId) return;
    callDeviceTool(deviceId, 'press_button', { button: toolButtonName(button), hold_ms: ms })
      .then((result) => replyText(result, 'button reply'))
      .catch((error: unknown) => showToast(`The button was not held. ${forPeople(errorMessage(error))}`));
  }, [callDeviceTool, showToast]);

  const rotateDevice = useCallback(async (direction: 'left' | 'right') => {
    const mirror = mirrorRef.current;
    const connection = connectionRef.current;
    const protocol = protocolRef.current;
    if (!mirror?.deviceId || !connection || !protocol) return;
    const turn = direction === 'left' ? protocol.rotatedLeft : protocol.rotatedRight;
    const orientation = turn(mirror.orientation);
    if (booked) {
      connection.send({ type: 'setOrientation', deviceId: mirror.deviceId, orientation });
      return;
    }
    try {
      await connection.request((requestId) => ({
        type: 'setOrientation', requestId, deviceId: mirror.deviceId, orientation,
      }));
    } catch (error) {
      showToast(`The device did not turn. ${errorMessage(error)}`);
    }
  }, [showToast]);

  const screenshotUrlRef = useRef<string[]>([]);
  const requestScreen = (accept: Parameters<typeof deliverScreenshot>[2]) => {
    const connection = connectionRef.current;
    if (!screenTarget || !connection) {
      showToast('Open this device again to take a screenshot.');
      return;
    }
    return deliverScreenshot(screenCurrent, () => connection.request(requestId => ({
      type: 'screenshot', requestId, deviceId: screenTarget.deviceId,
    })), accept);
  };
  const takeScreenshot = async () => {
    if (!liveDevice) return;
    setCapturingScreenshot(true);
    try {
      await requestScreen(async (blob, orientation) => {
        const frame = mirrorRef.current?.screenshotFrame(orientation) ?? null;
        const framedBlob = frame ? await framedScreenshotPNG(blob, frame).catch(() => null) : null;
        if (!screenCurrent()) return;
        for (const old of screenshotUrlRef.current) URL.revokeObjectURL(old);
        const url = URL.createObjectURL(blob);
        const framed = framedBlob ? { url: URL.createObjectURL(framedBlob), blob: framedBlob } : null;
        screenshotUrlRef.current = framed ? [url, framed.url] : [url];
        setScreenshot({ url, blob, deviceName: liveDevice.name, filename: screenshotName(liveDevice.name), framed });
      });
    } catch (error) {
      if (screenCurrent()) showToast(`No screenshot. ${errorMessage(error)}`);
    } finally {
      setCapturingScreenshot(false);
    }
  };

  const clearScreenshot = useCallback(() => {
    for (const old of screenshotUrlRef.current) URL.revokeObjectURL(old);
    screenshotUrlRef.current = [];
    setScreenshot(null);
  }, []);
  useLayoutEffect(clearScreenshot, [clearScreenshot, screenTarget]);
  const closeScreenshot = useCallback(() => {
    if (!screenshotUrlRef.current.length) return;
    clearScreenshot();
    focusStage();
  }, [clearScreenshot, focusStage]);

  const recordInBrowser = fleet || browserPreview;
  const recordingDevice = recordInBrowser && liveDevice
    && mayShow(sessionsSnapshot.byDevice.get(liveDevice.id)) ? liveDevice : null;
  const browserRecording = useSessionRecording(connectionRef.current, recordingDevice, canvasActive, sharedBuild);
  const canRecord = recordInBrowser || (toolNameSet.has('start_recording') && toolNameSet.has('stop_recording'));
  const readyToRecord = recordingDevice && mirrorView.deviceId === recordingDevice.id && mirrorView.status === 'live'
    && (buildId === null || build || buildDetails.error);
  const recordingBusy = recordInBrowser ? browserRecording.saving || (browserRecording.startedAt === null && !readyToRecord)
    : hostRecordingBusy;
  const isRecordingSelected = recordInBrowser ? browserRecording.startedAt !== null || Boolean(browserRecording.notice?.preparing)
    : Boolean(recording && selectedId && recording.deviceId === selectedId);
  useEffect(() => {
    if (connectionState.name !== 'connected' && recording) {
      setRecording(null);
    }
  }, [connectionState.name, recording]);

  const toggleHostRecording = useCallback(async () => {
    const device = selectedDeviceRef.current;
    const connection = connectionRef.current;
    if (!device || !connection) return;
    const stopping = Boolean(recording && recording.deviceId === device.id);
    setHostRecordingBusy(true);
    try {
      const tool = stopping ? 'stop_recording' : 'start_recording';
      const result = await connection.request((requestId) => callToolMessage(requestId, device.id, tool, {}));
      const message = replyText(result, 'recording reply').trim();
      if (stopping) {
        setRecording(null);
        const reply = parseRecordingReply(message, device.name);
        if (reply.download) {
          saveURL(downloadURL(reply.download, document.baseURI), reply.download.name);
          showToast(`Recording Saved. Downloading “${reply.download.name}” (${formatBytes(reply.download.size)}).`);
        } else {
          showToast(reply.message);
        }
      } else {
        setRecording({ deviceId: device.id, startedAt: Date.now() });
      }
    } catch (error) {
      if (stopping) setRecording(null);
      showToast(errorMessage(error));
    } finally {
      setHostRecordingBusy(false);
    }
  }, [recording, showToast]);

  const toggleRecording = recordInBrowser
    ? () => browserRecording.toggle(mirrorRef.current, inputRef.current)
    : toggleHostRecording;

  // Inspect layer pointer mapping.
  const inspectTreePoint = useCallback((event: Pick<PointerEvent, 'clientX' | 'clientY'>, tree: Pick<ElementTree, 'screen'>) => {
    const mirror = mirrorRef.current;
    const protocol = protocolRef.current;
    const stage = canvasActiveRef.current ? activeEngine()?.stage : stageRef.current;
    if (!mirror || !protocol || !stage || !tree || mirror.status !== 'live' || !mirror.touchTarget) {
      return null;
    }
    const { x: viewX, y: viewY } = stagePoint(stage, event);
    if (typeof mirror.treePointForView === 'function') {
      const mapped = mirror.treePointForView(viewX, viewY, tree.screen, protocol.quarterTurns(mirror.orientation));
      if (mapped !== undefined) return mapped;
    }
    const picture = mirror.frame;
    if (!picture) return null;
    const flat = mirror.flatPoint(viewX, viewY);
    return treePoint(flat.x, flat.y, tree.screen, picture, protocol.quarterTurns(mirror.orientation));
  }, [mirrorRef, activeEngine]);

  const handleInspectMove = useCallback((event: ReactPointerEvent) => {
    event.stopPropagation();
    stagePicker?.move(inspectTreePoint(event, stagePicker));
  }, [inspectTreePoint, stagePicker]);

  const handleInspectDown = useCallback((event: ReactPointerEvent) => {
    event.preventDefault();
    event.stopPropagation();
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    if (!stagePicker) return;
    const point = inspectTreePoint(event, stagePicker);
    if (point) stagePicker.pick(point);
  }, [inspectTreePoint, stagePicker]);

  const handleInspectLeave = useCallback(() => {
    stagePicker?.move(null);
  }, [stagePicker]);

  const tapScreen = useCallback((point: Point, treeScreen: Size) => inputRef.current?.tapAt(point, treeScreen) ?? false, []);

  // Stage overlay message.
  const stageMessage = useMemo<StageMessage>(() => {
    if (fatalError) {
      return { visible: true, title: 'Tether Remote is unavailable', text: fatalError, button: null };
    }
    let title = '';
    let text = '';
    let button: StageMessage['button'] = null;
    let link: StageMessage['link'];
    let secondary: StageMessage['secondary'];
    // Like the Mac's canvas, a selected device without its picture is drawn, with the message on
    // its screen.
    let device: Device | null = null;
    let style: StageMessage['style'];
    const hold = selectedDevice ? sessionsSnapshot.byDevice.get(selectedDevice.id) : undefined;
    const cover = selectedDevice ? heldCover(selectedDevice.name, hold, sessionNow) : null;
    const fleetCover = fleetConnectionCover(connectionState, `${location.pathname}${location.search}`);
    if (!connected && !(selectedDevice && mirrorView.status === 'live')) {
      title = connectionState.name === 'needsPairing' ? 'Pair This Browser' : 'Not Connected';
      text = connectionState.name === 'needsPairing'
        ? 'Enter the code shown in Tether’s Settings ▸ Remote.'
        : connectionState.message;
      if (fleetCover) {
        ({ title, text, link } = fleetCover);
      }
      if (connectionState.name === 'needsPairing') {
        button = { label: 'Pair…', action: () => setPairDialogRequested(true) };
      }
      if (connectionState.name === 'waiting') {
        button = { label: 'Try Now', action: () => connectionRef.current?.retryNow() };
      }
      if (connectionState.name === 'failed' && connectionRef.current?.resumeTarget) {
        ({ title, text, link } = resumeFailedCover(connectionState, location.href, connectionRef.current.resumeTarget));
      }
    } else if (unopened && devicesReady && !canvasActive) {
      device = unopened;
      title = device.name;
      if (resumeOnly) text = 'Resume this session to return to the device.';
      else if (reviewDevice && qaMember) {
        if (build && !qaRefusal) text = 'Choose Start QA to review the build and device.';
      } else button = { label: 'Open', action: () => selectDevice(unopened.id) };
    } else if (devicesReady && linkedDevice && selectedId === linkedDevice && !selectedDevice) {
      title = 'Device Unavailable';
      text = 'The linked device is no longer listed on this Mac. Choose another device in the sidebar or wait for it to return.';
      if (fleet) button = { label: 'Open Sessions', action: () => location.assign('/#sessions') };
    } else if (showsConnectDevice(devices.length, Boolean(selectedDevice))) {
      if (fleet) {
        ({ title, text } = FLEET_CHOOSE_DEVICE);
      } else {
        title = CONNECT_DEVICE.title;
        text = CONNECT_DEVICE.text;
        style = 'connect';
      }
    } else if (!selectedDevice) {
      if (fleet) {
        ({ title, text } = FLEET_NO_DEVICES);
      } else {
        title = 'No Devices';
        text = 'Devices appear here when Tether finds simulators, emulators or connected devices.';
      }
    } else if (cover) {
      device = selectedDevice;
      title = cover.title;
      text = cover.text;
      if (cover.takeOver) button = { label: 'Take Over…', action: () => pageSessions.askTakeOver(selectedDevice, hold) };
    } else if (cycles.has(selectedDevice.id)) {
      const cycle = cycles.get(selectedDevice.id)!;
      device = selectedDevice;
      ({ title, text, style } = cycleStage(cycle));
      if (cycle.failure !== null && selectedDevice.state === 'shutdown' && selectedDevice.canBoot) {
        button = {
          label: 'Start', help: `Start ${selectedDevice.name}`,
          action: () => {
            putCycle(selectedDevice.id, null);
            void bootDevice(selectedDevice);
          },
        };
      }
    } else if (selectedDevice.state !== 'booted') {
      device = selectedDevice;
      if (bootingIds.has(selectedDevice.id) || selectedDevice.state === 'booting'
          || selectedDevice.state === 'shuttingDown') {
        style = 'busy';
        text = selectedDevice.state === 'shuttingDown' ? 'Shutting Down…' : startingText(selectedDevice);
      } else if (selectedDevice.state === 'shutdown' && selectedDevice.canBoot) {
        style = 'start';
        button = {
          label: 'Start', help: `Start ${selectedDevice.name}`, action: () => bootDevice(selectedDevice),
        };
      } else if (selectedDevice.state === 'unavailable') {
        // The Mac also offers Check Again, which lists devices again; a browser has no way to ask
        // for that, and the list updates by itself when the device comes back.
        style = 'warning';
        title = selectedDevice.unavailabilityReason?.trim() || 'Unavailable';
        text = unavailabilityAdvice(selectedDevice);
      } else {
        text = describeState(selectedDevice);
      }
    } else {
      device = mirrorView.status === 'live' ? null : selectedDevice;
      if (stoppedMirrorIds.has(selectedDevice.id)) {
        title = 'Mirroring Stopped';
        text = 'The device keeps running, and agents can still use it.';
        button = { label: 'Start Mirroring', action: () => runRowActionRef.current(selectedDevice, 'reconnect') };
      } else if (mirrorView.status === 'idle' && pageSessions.view(selectedDevice.id) === 'idle') {
        title = selectedDevice.name;
        button = { label: 'Open', action: () => selectDevice(selectedDevice.id) };
      } else if (mirrorView.status === 'starting') {
        style = 'busy';
        text = 'Starting the picture…';
      } else if (mirrorView.status === 'ended' && endedHere) {
        // The person's own choice, not a failure: Devices is the way on, and the device can be
        // taken again from there or from here.
        ({ title, text } = sessionEndedCover(selectedDevice.name));
        const again = { label: 'Use Again', action: () => selectDevice(selectedDevice.id) };
        if (fleet) {
          button = { label: DEVICES_LINK.label, action: () => location.assign(DEVICES_LINK.href) };
          secondary = again;
        } else button = again;
      } else if (mirrorView.status === 'ended') {
        title = selectedDevice.name;
        text = mirrorView.reason;
        button = { label: 'Try Again', action: () => selectDevice(selectedDevice.id) };
      }
    }
    return { visible: Boolean(title || text || button || link), title, text, button, secondary, link, device, style };
  }, [
    fatalError, connected, fleet, devicesReady, selectedId, selectedDevice, unopened, canvasActive, mirrorView.status, mirrorView.reason,
    connectionState, devices.length, bootingIds, bootDevice, selectDevice, stoppedMirrorIds, cycles, putCycle,
    sessionsSnapshot, sessionNow, endedHere, reviewDevice, qaMember, qaRefusal, resumeOnly, build,
  ]);

  const toggleTools = useCallback(() => {
    if (fleet && document.activeElement?.closest('#tools:not([hidden])')) {
      document.getElementById('button-tools')?.focus({ preventScroll: true });
    }
    setToolsOpen((prev) => {
      const next = !prev;
      try { localStorage.setItem(TOOLS_OPEN_KEY, String(next)); } catch { /* ignore */ }
      return next;
    });
  }, [fleet]);

  const showAgentActivity = useCallback(() => {
    setToolsOpen(true);
    try { localStorage.setItem(TOOLS_OPEN_KEY, 'true'); } catch { /* ignore */ }
    setToolsTabRequest({ id: 'agent' });
  }, []);

  const reviewTargetId = controlReady && liveDevice ? liveDevice.id : null;
  const reviewControlKey = reviewTargetId && control.settingsKey
    ? pageSessions.controlKey(reviewTargetId)
    : null;
  // Recover only text written here. Images, references, edit tokens and pending
  // requests belong to the old connection and cannot be used to resume a save.
  // The same device may be handed back to this browser while the inspector is
  // open, or a booted guest may be replaced under the same ID. Never carry a
  // list, draft, recovery, ref, comment or pending request into a new guest or hold.
  const reviewOwner = liveDevice && reviewControlKey && canReview
    ? reviewOwnerKey({
        hostId,
        deviceId: liveDevice.id,
        registrationId: liveDeviceRegistration,
        kept: fleet || sessionsSnapshot.kept,
        holdSinceMs: holder?.sinceMs ?? null,
        sessionLink: sessionLinks?.get(liveDevice.id) ?? null,
      })
    : null;
  const reviewOwnerRef = useRef<string | null>(null);
  reviewOwnerRef.current = reviewOwner;
  const reviewPendingListRef = useRef<PendingReviewRequest[]>([]);
  const reviewSessionEpochRef = useRef(0);
  const pendingOrderRef = useRef(new PendingReviewCoordinator());

  const currentDeviceRegistration = useCallback((deviceId: string | null): string | null => {
    if (!deviceId) return null;
    return normalizeDeviceRegistration(
      devicesRef.current.find((entry) => entry.id === deviceId)?.registrationId,
    );
  }, []);

  const currentReviewDevice = useCallback(() => {
    const id = selectedIdRef.current;
    return id && !gridActiveRef.current && reviewControlKey && pageSessions.controlKey(id) === reviewControlKey
      ? id : null;
  }, [reviewControlKey]);
  const reviewingCurrentScreen = Boolean(reviewActive && reviewOwner && reviewDraftSessionRef.current
    && currentReviewDevice() === reviewDraftSessionRef.current.deviceId
    && reviewDraftSessionRef.current.deviceRegistration === liveDeviceRegistration);

  const currentReviewSnapshot = useCallback((): SavedReviewEditSnapshot => {
    const devId = currentReviewDevice();
    return {
      token: reviewEditTokenRef.current,
      deviceId: devId,
      connection: connectionRef.current,
      deviceRegistration: currentDeviceRegistration(devId),
    };
  }, [currentDeviceRegistration, currentReviewDevice]);

  const publishReviewPendingList = useCallback((next: PendingReviewRequest[]) => {
    reviewPendingListRef.current = next;
    setReviewPendingList(next);
  }, []);

  const beginReviewPendingRead = useCallback((
    deviceId: string | null = selectedIdRef.current,
  ) => {
    const owner = reviewOwnerRef.current;
    const token = pendingOrderRef.current.beginRead(owner);
    return (pending: readonly PendingReviewRequest[]): boolean => {
      const result = pendingOrderRef.current.commitRead(token, deviceId, pending);
      if (!result.applied) return false;
      publishReviewPendingList(result.list);
      return true;
    };
  }, [publishReviewPendingList]);

  const clearDefiniteReviewPending = useCallback(() => {
    const result = pendingOrderRef.current.clearDefinite(reviewOwnerRef.current);
    if (!result.applied) return;
    publishReviewPendingList(result.list);
  }, [publishReviewPendingList]);

  const removeLocalReviewPending = useCallback((requestId: string) => {
    const result = pendingOrderRef.current.removeLocal(reviewOwnerRef.current, requestId);
    if (!result.applied) return;
    publishReviewPendingList(result.list);
  }, [publishReviewPendingList]);

  const updateReviewPendingList = useCallback((
    next: readonly PendingReviewRequest[],
    deviceId: string | null = selectedIdRef.current,
  ) => {
    const commit = beginReviewPendingRead(deviceId);
    commit(next);
  }, [beginReviewPendingRead]);

  useLayoutEffect(() => {
    if (!reviewActive || !reviewOwner) return;
    const changed = reviewNotes.filter((note) =>
      note.text.trim() && note.text !== originalNoteText.current.get(note.id),
    );
    recoveryRef.current = changed.length
      ? { owner: reviewOwner, text: changed.map((note) => note.text).join('\n\n') }
      : null;
  }, [reviewActive, reviewNotes, reviewOwner]);

  const resetReviewSession = useCallback((forceReset = false) => {
    reviewSessionEpochRef.current += 1;
    endReview();
    setSavedReview(null);
    if (forceReset) pendingOrderRef.current.reset(null);
    else pendingOrderRef.current.syncOwner(reviewOwnerRef.current);
    publishReviewPendingList([]);
  }, [endReview, publishReviewPendingList]);

  onSelectedRegistrationChangeRef.current = () => {
    resetReviewSession(true);
    setRecovery(null);
  };

  useLayoutEffect(() => {
    if (!reviewActive || reviewEditingReviewId || !reviewDraftRequest || reviewSubmitting) return;
    const next = reconcileDraftPendingRequest({
      draftRequest: reviewDraftRequest,
      livePending: reviewPendingList,
      deviceId: selectedId,
      submitting: reviewSubmitting,
    });
    if (!next) setReviewDraftRequest(null);
  }, [reviewActive, reviewEditingReviewId, reviewDraftRequest, reviewPendingList, selectedId, reviewSubmitting]);

  useLayoutEffect(() => {
    resetReviewSession(false);
    const conn = connectionRef.current;
    if (!conn) return;
    const offDisconnected = conn.on('disconnected', () => {
      if (recoveryRef.current) setRecovery(recoveryRef.current);
      resetReviewSession(true);
    });
    const offEstablished = conn.on('established', () => resetReviewSession(true));
    return () => {
      offDisconnected();
      offEstablished();
    };
  }, [connectionState.name, reviewOwner, reviewControlKey, resetReviewSession]);

  useLayoutEffect(() => {
    if (!recovery) return;
    const terminal = !['connected', 'connecting', 'waiting'].includes(connectionState.name);
    if (terminal || (connected && devicesReady && (!controlReady || (canReview && recovery.owner !== reviewOwner)))) {
      setRecovery(null);
    }
  }, [recovery, reviewOwner, connected, devicesReady, controlReady, canReview, connectionState.name]);

  // An agent's `request_review` on the selected device shows up in the pushed agent activity; fetch
  // the pending request then (so the banner appears without opening the Review tab first) and
  // bring the Review tab forward. On definite completion of the only waiting call, clear without
  // an extra fetch; on ambiguous eviction from the 100-row activity window, confirm against the
  // host's authoritative pending list using the shared pending coordinator.
  useLayoutEffect(() => {
    if (!agentStore || !reviewOwner) return;
    const owner = reviewOwner;
    const expectedRegistration = liveDeviceRegistration;
    let cancelled = false;
    let prevRunningIds: string[] = [];
    const update = () => {
      if (cancelled) return;
      pendingOrderRef.current.syncOwner(owner);
      const snapshot = agentStore.getSnapshot();
      const step = evaluatePendingActivityTransition({
        state: snapshot,
        deviceId: selectedId,
        prevRunningIds,
        prevAmbiguous: pendingOrderRef.current.ambiguous,
        knownPendingCount: reviewPendingListRef.current.length,
      });
      pendingOrderRef.current.setAmbiguous(step.ambiguous);
      if (step.transition === 'unchanged') return;
      prevRunningIds = step.runningIds;
      if (step.transition === 'clear') {
        clearDefiniteReviewPending();
        return;
      }
      const conn = connectionRef.current;
      if (!selectedId || !conn || currentReviewDevice() !== selectedId) return;
      const devId = selectedId;
      const epoch = reviewSessionEpochRef.current;
      const commitPending = beginReviewPendingRead(devId);
      const openTabOnPending = step.runningIds.length > 0;
      void (async () => {
        try {
          const reply = await conn.request((requestId) =>
            callToolMessage(requestId, devId, 'list_reviews', { format: 'json', limit: 1 }),
          );
          if (
            cancelled ||
            reviewSessionEpochRef.current !== epoch ||
            currentReviewDevice() !== devId ||
            connectionRef.current !== conn ||
            reviewOwnerRef.current !== owner ||
            currentDeviceRegistration(devId) !== expectedRegistration
          ) return;
          const listed = parseReviewList(reply).pending.filter((p) => p.deviceId === devId);
          const applied = commitPending(listed);
          if (!applied || !openTabOnPending || !listed.length || reviewDraftSessionRef.current) return;
          if (!runningReviewRequestIds(agentStore.getSnapshot(), devId).length) return;
          // Opened for the person, not by them: it is not remembered as their choice.
          setToolsOpen(true);
          setToolsTabRequest({ id: 'review' });
        } catch {
          // The Review tab's own refresh still finds the request.
        }
      })();
    };
    update();
    const unsubscribe = agentStore.subscribe(update);
    return () => {
      cancelled = true;
      prevRunningIds = [];
      unsubscribe();
    };
  }, [agentStore, selectedId, currentReviewDevice, connectionState.name, reviewOwner, liveDeviceRegistration, currentDeviceRegistration, beginReviewPendingRead, clearDefiniteReviewPending]);

  // A 3D mirror only paints its WebGL surface. Wait for the upright host image before
  // enabling drawing, and discard late replies when the user leaves or switches reviews.
  useEffect(() => {
    const conn = connectionRef.current;
    const session = reviewDraftSessionRef.current;
    if (!reviewActive || reviewFrozenUrl || reviewEditingReviewId || !conn || !selectedId || !session) return;
    let cancelled = false;
    const isStillCurrent = () => !cancelled && isSavedReviewEditCurrent(session, currentReviewSnapshot());
    void conn.request((requestId) => ({ type: 'screenshot', requestId, deviceId: selectedId }))
      .then((shot) => {
        if (!isStillCurrent()) return;
        if (shot.type !== 'screenshot' || !shot.png.length) throw new Error('Missing screenshot');
        setReviewFrozenUrl(bytesToDataUrl(shot.png));
      })
      .catch(() => {
        if (!isStillCurrent()) return;
        endReview();
        showToast('Couldn’t capture the screen for review. Try again.');
      });
    return () => { cancelled = true; };
  }, [reviewActive, reviewFrozenUrl, reviewEditingReviewId, selectedId, reviewOwner, currentReviewSnapshot, showToast, endReview]);

  useEffect(() => {
    if (selectedId && reviewActive && !reviewEditingReviewId && reviewFrozenUrl) {
      onFrozenReview?.(selectedId, reviewFrozenUrl);
    }
  }, [selectedId, reviewActive, reviewEditingReviewId, reviewFrozenUrl, onFrozenReview]);

  const startReview = useCallback((request: PendingReviewRequest | null = reviewPending) => {
    const conn = connectionRef.current;
    const devId = currentReviewDevice();
    if (!conn || !devId || !reviewOwner || submittingReview.current || reviewDraftSessionRef.current) return;
    if (currentDeviceRegistration(devId) !== liveDeviceRegistration) return;
    if (request && request.deviceId !== devId) return;
    const token = ++reviewEditTokenRef.current;
    const session: SavedReviewEditSnapshot = {
      token,
      deviceId: devId,
      connection: conn,
      deviceRegistration: liveDeviceRegistration,
    };
    reviewDraftSessionRef.current = session;
    const frozen = captureReviewCanvas(canvasActiveRef.current
      ? screenCanvas(activeEngine()?.stage.querySelector<HTMLCanvasElement>('canvas.screen') ?? null)
      : screenCanvas(canvasRef.current));
    // ReviewOverlay mounts inside the single-device <Stage>, so leave Grid or multi-device Canvas
    // mode into focus view for this device before freezing the annotation surface.
    if (gridActiveRef.current) {
      setGridActive(false);
    }
    if (canvasActiveRef.current) {
      focusStageOnReturn.current = true;
      canvas.setActive(false);
    }
    setReviewEditingReviewId(null);
    setReviewEditingToken(null);
    setReviewFrozenUrl(frozen);
    setReviewElements([]);
    setReviewNotes([]);
    setReviewUndoStack([]);
    setReviewTool('rect');
    setReviewSelectedId(null);
    setReviewEditingId(null);
    setReviewAddingToId(null);
    const resolvedRequest = request
      ? reconcileDraftPendingRequest({
          draftRequest: request,
          livePending: reviewPendingListRef.current,
          deviceId: devId,
        })
      : null;
    setReviewError(null);
    setReviewErrorUnconfirmed(false);
    setReviewDraftRequest(resolvedRequest);
    setReviewLimits(undefined);
    setReviewActive(true);
    // On a phone, the inspector would leave the screen too small to draw on.
    const narrow = matchMedia(COMPACT_LAYOUT).matches;
    setToolsOpen(!narrow);
    if (!narrow) try { localStorage.setItem(TOOLS_OPEN_KEY, 'true'); } catch { /* ignore */ }
    setToolsTabRequest({ id: 'review' });

    const isStillCurrent = () => isSavedReviewEditCurrent(session, currentReviewSnapshot());
    void (async () => {
      try {
        const uiReply = await conn.request((requestId) =>
          callToolMessage(requestId, devId, 'describe_ui', { refs: true, format: 'json' }),
        );
        if (!isStillCurrent()) return;
        setReviewElements(parseRefElements(uiReply).elements);
      } catch {
        // Element snapping is best-effort; freehand/rect annotations still work without refs.
      }
    })();
  }, [activeEngine, canvas, currentDeviceRegistration, currentReviewSnapshot, liveDeviceRegistration, reviewOwner, reviewPending]);

  const editSavedReview = useCallback((
    edit: PreparedSavedReviewEdit,
    deviceId: string,
    expectedRegistration?: string | null,
  ) => {
    const conn = connectionRef.current;
    if (!conn || deviceId !== currentReviewDevice() || !reviewOwner ||
        submittingReview.current || reviewDraftSessionRef.current) return;
    if (
      expectedRegistration !== undefined &&
      normalizeDeviceRegistration(expectedRegistration) !== liveDeviceRegistration
    ) return;
    if (currentDeviceRegistration(deviceId) !== liveDeviceRegistration) return;
    reviewDraftSessionRef.current = {
      token: ++reviewEditTokenRef.current,
      deviceId,
      connection: conn,
      deviceRegistration: liveDeviceRegistration,
    };
    originalNoteText.current = new Map(edit.notes.map((note) => [note.id, note.text]));
    setReviewError(null);
    setReviewErrorUnconfirmed(false);
    setReviewDraftRequest(null);
    setReviewLimits(edit.context);
    if (gridActiveRef.current) setGridActive(false);
    if (canvasActiveRef.current) {
      focusStageOnReturn.current = true;
      canvas.setActive(false);
    }
    setReviewEditingReviewId(edit.reviewId);
    setReviewEditingToken(edit.editToken);
    setReviewFrozenUrl(edit.frozenUrl);
    setReviewElements(edit.elements);
    setReviewNotes(edit.notes);
    setReviewUndoStack([]);
    setReviewTool('rect');
    setReviewSelectedId(edit.initialTargetId);
    setReviewEditingId(edit.initialTargetId);
    setReviewAddingToId(null);
    setReviewContext(edit.context);
    setReviewActive(true);
    setToolsOpen(true);
    try { localStorage.setItem(TOOLS_OPEN_KEY, 'true'); } catch { /* ignore */ }
    setToolsTabRequest({ id: 'review' });
  }, [canvas, currentReviewDevice, currentDeviceRegistration, liveDeviceRegistration, reviewOwner]);

  const selectReviewNote = useCallback((id: string | null, openEditor = false) => {
    // An explicit selection ends “Add Another Region” on the previous note.
    setReviewAddingToId(null);
    setReviewSelectedId(id);
    setReviewEditingId(openEditor ? id : null);
  }, []);

  const startReviewRegion = useCallback((id: string) => {
    setReviewSelectedId(id);
    setReviewAddingToId(id);
    setReviewEditingId(null);
    setReviewTool((cur) => (cur === 'select' ? 'rect' : cur));
  }, []);

  const uprightPointsRef = useRef<Size | null>(null);
  const addReviewShape = useCallback((shape: ReviewShape, explicitElements?: ReviewElementAnchor[]) => {
    if (submittingReview.current || !reviewDraftSessionRef.current) return;
    const matched = explicitElements ?? matchedElementsForShape(shape, reviewElements, uprightPointsRef.current, reviewSnap);
    setReviewNotes((prev) => {
      setReviewUndoStack((stack) => [...stack.slice(-39), prev]);
      const next = addShapeToNotes(prev, shape, matched, reviewAddingToId);
      setReviewSelectedId(next.activeId);
      setReviewEditingId(next.activeId);
      setReviewAddingToId(null);
      return next.notes;
    });
  }, [reviewElements, reviewSnap, reviewAddingToId]);

  const updateReviewNote = useCallback((id: string, mutate: (note: DraftReviewNote) => DraftReviewNote) => {
    if (submittingReview.current || !reviewDraftSessionRef.current) return;
    setReviewNotes((prev) => prev.map((n) => {
      if (n.id !== id) return n;
      const updated = mutate(n);
      return {
        ...updated,
        shapes: updated.shapes.map((shape) =>
          shape.kind === 'text' ? { ...shape, text: updated.text } : shape,
        ),
      };
    }));
  }, []);

  const deleteReviewNote = useCallback((id: string) => {
    if (submittingReview.current || !reviewDraftSessionRef.current) return;
    setReviewNotes((prev) => {
      setReviewUndoStack((stack) => [...stack.slice(-39), prev]);
      return deleteAndRenumberNotes(prev, id);
    });
    setReviewSelectedId((cur) => (cur === id ? null : cur));
    setReviewEditingId((cur) => (cur === id ? null : cur));
    setReviewAddingToId((cur) => (cur === id ? null : cur));
  }, []);

  const undoReview = useCallback(() => {
    if (submittingReview.current || !reviewDraftSessionRef.current) return;
    setReviewUndoStack((stack) => {
      if (stack.length === 0) return stack;
      const last = stack[stack.length - 1];
      setReviewNotes(last);
      setReviewEditingId(null);
      setReviewAddingToId(null);
      return stack.slice(0, -1);
    });
  }, []);

  const submitReview = useCallback(async (
    overrideOutcome?: 'submitted' | 'approved' | 'declined',
    overrideRequestId?: string | null,
  ): Promise<SavedReviewRecord | null> => {
    const conn = connectionRef.current;
    const devId = currentReviewDevice();
    if (!conn || !devId) return null;
    if (submittingReview.current || !reviewOwner) return null;
    if (reviewActive !== !!reviewDraftSessionRef.current) return null;
    const plan = resolveReviewSubmitPlan({
      deviceId: devId,
      reviewActive,
      editingReviewId: reviewEditingReviewId,
      draftRequest: reviewDraftRequest,
      pendingRequest: reviewPending,
      livePending: reviewPendingListRef.current,
      noteCount: reviewNotes.length,
      overrideOutcome,
      overrideRequestId,
    });
    if (!plan) return null;
    const { isUpdate, outcome: outcomeKind, request } = plan;
    const expected: SavedReviewEditSnapshot = reviewDraftSessionRef.current ?? {
      token: reviewEditTokenRef.current,
      deviceId: devId,
      connection: conn,
      deviceRegistration: liveDeviceRegistration,
    };
    const current = currentReviewSnapshot;
    if (!isSavedReviewEditCurrent(expected, current())) return null;
    submittingReview.current = expected;
    setReviewSubmitting(true);
    setReviewError(null);
    setReviewErrorUnconfirmed(false);
    try {
      const result = await submitSavedReview({
        expected,
        current,
        options: {
          reviewId: reviewEditingReviewId,
          editToken: isUpdate ? reviewEditingToken : null,
          requestId: plan.requestId,
          outcome: outcomeKind,
          prompt: plan.prompt,
          contextLimits: reviewLimits,
          notes: outcomeKind === 'submitted' ? reviewNotes : [],
          context: reviewContext,
          deviceRegistration: expected.deviceRegistration,
        },
        sendSave: (args) => conn.request((requestId) =>
          callToolMessage(requestId, devId, 'save_review', args),
        ),
      });
      if (result.status === 'stale') return null;
      if (result.status === 'error') {
        if (request && !result.unconfirmed && isMissingPendingRequestError(result.message)) {
          removeLocalReviewPending(request.id);
          setReviewDraftRequest((draft) => (draft?.id === request.id ? null : draft));
          const message = endedPendingRequestMessage(reviewActive && !isUpdate && reviewNotes.length > 0);
          setReviewError(message);
          setReviewErrorUnconfirmed(false);
          showToast(message);
          return null;
        }
        setReviewError(result.message);
        setReviewErrorUnconfirmed(Boolean(result.unconfirmed));
        showToast(result.message);
        return null;
      }
      const saved = result.review;
      endReview();
      setSavedReview(saved);
      if (request) {
        removeLocalReviewPending(request.id);
      }
      if (isUpdate) showToast(saved?.sent || (saved ? `Review ${saved.id} Updated.` : 'Review Updated.'));
      else if (outcomeKind === 'approved') showToast('Review Approved.');
      else if (outcomeKind === 'declined') showToast('Review Declined.');
      else showToast(saved?.sent || (saved ? `Review ${saved.id} Saved.` : 'Review Saved.'));
      return saved;
    } finally {
      if (submittingReview.current === expected) {
        submittingReview.current = null;
        setReviewSubmitting(false);
      }
    }
  }, [reviewOwner, liveDeviceRegistration, currentReviewSnapshot, reviewActive, reviewDraftRequest, reviewEditingReviewId, reviewEditingToken,
    reviewPending, reviewNotes, reviewContext, reviewLimits, endReview, showToast, removeLocalReviewPending]);

  const copyReviewText = useCallback(async (text: string) => {
    const copied = await writeClipboard(browserClipboard(), text);
    showToast(copied ? 'Review copied. Paste it into your agent.' : 'Couldn’t copy the review to the clipboard.');
    return copied;
  }, [showToast]);

  const toggleFrame = useCallback(() => {
    setShowsFrame((prev) => {
      const next = !prev;
      try { localStorage.setItem(SHOW_FRAME_KEY, String(next)); } catch { /* ignore */ }
      mainMirrorRef.current?.setShowsFrame(next);
      return next;
    });
  }, []);

  const toggleShowTouches = useCallback((next: boolean) => {
    setShowTouches(next);
    try { localStorage.setItem(SHOW_TOUCHES_KEY, String(next)); } catch { /* ignore */ }
  }, []);

  const toggleCaptureKeyboard = useCallback(() => {
    setCapturesKeyboard((prev) => {
      const next = !prev;
      inputRef.current?.setCapturesKeyboard(next);
      if (next) focusStage();
      return next;
    });
  }, [inputRef, focusStage]);

  useEffect(() => {
    if (mirrorView.status !== 'live' && capturesKeyboard) {
      setCapturesKeyboard(false);
      inputRef.current?.setCapturesKeyboard(false);
    }
  }, [mirrorView.status, capturesKeyboard]);

  const stopSessionRecording = browserRecording.stop;
  const openViewInspector = useCallback(() => {
    stopSessionRecording();
    // The inspector's outline takes arrow keys, which must not reach the device.
    setCapturesKeyboard(false);
    inputRef.current?.setCapturesKeyboard(false);
    setViewInspectorOpen(true);
  }, [stopSessionRecording, inputRef]);

  const closeViewInspector = useCallback(() => {
    setViewInspectorOpen(false);
    focusStage();
  }, [focusStage]);

  const comparisonUrlRef = useRef<string | null>(null);
  useEffect(() => () => {
    if (comparisonUrlRef.current) URL.revokeObjectURL(comparisonUrlRef.current);
  }, []);

  const changeDesignTools = useCallback((patch: Partial<DesignToolsState>) => {
    setDesignTools((prev) => {
      const next = { ...prev, ...patch };
      try {
        localStorage.setItem(DESIGN_TOOLS_KEY, JSON.stringify({
          showGrid: next.showGrid,
          gridSpacing: next.gridSpacing,
          gridColor: next.gridColor,
          gridOpacity: next.gridOpacity,
          showRulers: next.showRulers,
        }));
      } catch {
        // Storage unavailable.
      }
      return next;
    });
  }, []);

  const pickComparison = useCallback((file: File) => {
    if (comparisonUrlRef.current) URL.revokeObjectURL(comparisonUrlRef.current);
    const url = URL.createObjectURL(file);
    comparisonUrlRef.current = url;
    setDesignTools((prev) => ({
      ...prev,
      comparisonUrl: url,
      comparisonName: file.name,
      comparisonVisible: true,
    }));
  }, []);

  const clearComparison = useCallback(() => {
    if (comparisonUrlRef.current) {
      URL.revokeObjectURL(comparisonUrlRef.current);
      comparisonUrlRef.current = null;
    }
    setDesignTools((prev) => ({
      ...prev,
      comparisonUrl: null,
      comparisonName: '',
    }));
  }, []);

  const stopMeasuring = useCallback(() => {
    // Esc ends Measure or the Magnifier, whichever has the pointer.
    setDesignTools((prev) => (prev.measuring || prev.magnifying ? { ...prev, measuring: false, magnifying: false } : prev));
  }, []);

  const sendText = async (text: string) => {
    const connection = connectionRef.current;
    const deviceId = controlTarget?.deviceId;
    if (!deviceId || !connection || !text || !controlCurrent() || mirrorRef.current?.deviceId !== deviceId) {
      return { refusal: 'Open this device again to type.', keep: false };
    }
    return sendTypedText(text, {
      device: devicesRef.current.find((entry) => entry.id === deviceId),
      protocolVersion: connection.protocolVersion,
      tools: toolNamesRef.current,
      callTool: (typed) => connection.request((requestId) => callToolMessage(requestId, deviceId, 'type_text', { text: typed })),
      sendInput: (typed) => connection.send({ type: 'text', deviceId, text: typed }),
    });
  };

  const copyScreen = async () => {
    if (!liveDevice) return;
    if (typeof ClipboardItem === 'undefined' || !navigator.clipboard?.write) {
      showToast('This browser cannot copy images to the clipboard.');
      return;
    }
    try {
      await requestScreen(async blob => {
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
        if (screenCurrent()) showToast(`Copied ${liveDevice.name}’s screen.`);
      });
    } catch (error) {
      if (screenCurrent()) showToast(`Could not copy screen. ${errorMessage(error)}`);
    }
  };

  const textConnection = connectionRef.current;
  const clipboard = controlOwner && controlTarget && liveDevice && textConnection && toolbarClipboard({
    name: liveDevice.name,
    current: controlCurrent,
    call: (tool, args) => textConnection.request(requestId => callToolMessage(requestId, controlTarget.deviceId, tool, args)),
    show: sheet => setClipboardSheet({ owner: controlOwner, sheet }),
    say: showToast,
  });

  const [unlocking, setUnlocking] = useState(false);
  const requestUnlock = useCallback(async () => {
    const device = selectedDeviceRef.current;
    const connection = connectionRef.current;
    if (!device || !connection || unlocking) return;
    setUnlocking(true);
    showToast(`Waiting for someone at the Mac to unlock ${device.name}…`);
    try {
      const result = await connection.request(id => callToolMessage(id, device.id, 'request_unlock', {}));
      const message = replyText(result, 'unlock reply');
      if (selectedDeviceRef.current?.id === device.id && connectionRef.current === connection) showToast(message);
    } catch (error) {
      if (selectedDeviceRef.current?.id === device.id && connectionRef.current === connection) showToast(errorMessage(error));
    } finally {
      setUnlocking(false);
    }
  }, [showToast, unlocking]);

  // Never recorded or shown: a request may hold passcode digits.
  const callKeypad = useCallback((deviceId: string, request: KeypadRequest) => {
    const connection = connectionRef.current;
    if (!connection) return Promise.reject(new Error('Not connected to Tether.'));
    return connection.request((id) => callToolMessage(id, deviceId, PASSCODE_KEYPAD_TOOL, { ...request }));
  }, []);
  // Whether the device shown is locked, for the button on its screen.
  const [keypadOpen, setKeypadOpen] = useState(false);
  /** The keypad open now is the one of the button on the device's screen. */
  const [screenKeypadOpen, setScreenKeypadOpen] = useState(false);
  const onScreenKeypad = useCallback((open: boolean) => {
    setKeypadOpen(open);
    setScreenKeypadOpen(open);
  }, []);
  const [lockWatch] = useState(() => new LockWatch({ call: callKeypad }));
  const lockedId = useSyncExternalStore(lockWatch.subscribe, lockWatch.getSnapshot);
  const pageVisible = useSyncExternalStore(followVisibility, isPageVisible);
  const hasKeypad = canUseKeypad(selectedDevice, toolNameSet);
  const lockWatchId = hasKeypad && controlReady && !gridActive ? selectedDevice?.id ?? null : null;
  useEffect(() => lockWatch.watch(lockWatchId, keypadOpen || !pageVisible), [lockWatch, lockWatchId, keypadOpen, pageVisible]);
  useEffect(() => () => lockWatch.watch(null), [lockWatch]);
  const keypad = hasKeypad ? {
    call: callKeypad, say: showToast, onOpenChange: setKeypadOpen, onUnlocked: () => lockWatch.unlocked(),
  } : undefined;

  // What devices need their person for: the card, the marks in the lists, notifications, the title.
  const [requestFeed] = useState(() => new RequestFeed({
    // Never recorded or shown: a call may hold a passcode.
    call: (request: RequestCall) => callHostTool(DEVICE_REQUESTS_TOOL, { ...request }),
  }));
  const feed = useSyncExternalStore(requestFeed.subscribe, requestFeed.getSnapshot);
  const hasRequests = connected && toolNameSet.has(DEVICE_REQUESTS_TOOL);
  useEffect(() => requestFeed.setActive(hasRequests), [requestFeed, hasRequests]);
  useEffect(() => () => requestFeed.setActive(false), [requestFeed]);
  const requestedDevice = useRef(selectDevice);
  requestedDevice.current = selectDevice;
  const [notifier] = useState(() => new RequestNotifier({
    Notification: (globalThis as { Notification?: NotificationClass }).Notification,
    secure: globalThis.isSecureContext !== false,
    session: sessionStorage,
    local: localStorage,
    open: ({ device }) => {
      window.focus();
      if (device !== null && devicesRef.current.some((entry) => entry.id === device)) requestedDevice.current(device);
    },
  }));
  const notificationState = useSyncExternalStore(notifier.subscribe, notifier.getSnapshot);
  const requestDeviceId = gridActive ? null : selectedDevice?.id ?? null;
  useEffect(() => {
    if (feed.live) notifier.update(feed.requests, !pageVisible, requestDeviceId);
  }, [notifier, feed, pageVisible, requestDeviceId]);
  useEffect(() => {
    const close = () => notifier.closeAll();
    window.addEventListener('pagehide', close);
    return () => {
      window.removeEventListener('pagehide', close);
      close();
    };
  }, [notifier]);
  const openRequests = feed.requests.length;
  const shown = useMemo(() => shownRequest(feed.requests, requestDeviceId), [feed.requests, requestDeviceId]);
  const marks = useMemo(() => requestMarks(feed.requests, requestDeviceId), [feed.requests, requestDeviceId]);

  // Keep the browser tab title updated.
  const pageTitle = gridActive ? 'Devices – Tether'
    : canvasActive ? 'Canvas – Tether'
      : selectedDevice ? `${selectedDevice.name} – Tether`
        : connectionState.name === 'connected' && hostName ? `${hostName} – Tether` : 'Tether';
  useEffect(() => {
    document.title = openRequests ? `(${openRequests}) ${pageTitle}` : pageTitle;
  }, [openRequests, pageTitle]);

  const goBack = useCallback(async () => {
    const device = selectedDeviceRef.current;
    const connection = connectionRef.current;
    if (!device || !connection) return;
    if (booked) {
      connection.send({ type: 'button', deviceId: device.id, button: 'back' });
      return;
    }
    try {
      const result = await connection.request((requestId) => callToolMessage(requestId, device.id, 'go_back', {}));
      replyText(result, 'back reply');
    } catch (error) {
      showToast(errorMessage(error));
    }
  }, [showToast]);

  const hideKeyboard = useCallback(async () => {
    const device = selectedDeviceRef.current;
    const connection = connectionRef.current;
    if (!device || !connection) return;
    try {
      const result = await connection.request((requestId) => callToolMessage(requestId, device.id, 'hide_keyboard', {}));
      const msg = forPeople(replyText(result, 'keyboard reply').trim());
      if (msg) showToast(msg);
    } catch (error) {
      showToast(errorMessage(error));
    }
  }, [showToast]);

  const keyboardTogglable = canToggleKeyboard(selectedDevice, toolNameSet);
  const toggleSoftwareKeyboard = useCallback(() => {
    const device = selectedDeviceRef.current;
    if (device) void toggleKeyboard(callDeviceTool, device, showToast);
  }, [callDeviceTool, showToast]);

  const shake = useCallback(async () => {
    const device = selectedDeviceRef.current;
    const connection = connectionRef.current;
    if (!device || !connection) return;
    try {
      const result = await connection.request((requestId) =>
        callToolMessage(requestId, device.id, 'system_action', { action: 'shake' }));
      replyText(result, 'shake reply');
    } catch (error) {
      showToast(errorMessage(error));
    }
  }, [showToast]);

  const touchFingerprint = useCallback(async () => {
    const device = selectedDeviceRef.current;
    const connection = connectionRef.current;
    if (!device || !connection) return;
    try {
      const result = await connection.request((requestId) =>
        callToolMessage(requestId, device.id, 'system_action', { action: 'touch_fingerprint' }));
      // The reply says what the touch needs, which nothing on the screen would otherwise.
      showToast(forPeople(replyText(result, 'fingerprint reply')));
    } catch (error) {
      showToast(errorMessage(error));
    }
  }, [showToast]);

  const shutdownDevice = useCallback(async (device: Device) => {
    const connection = connectionRef.current;
    if (!connection) return false;
    setShuttingDownIds((prev) => new Set(prev).add(device.id));
    try {
      if (canShutdown) {
        const result = await connection.request((requestId) => callToolMessage(requestId, device.id, 'shutdown_device', {}));
        replyText(result, 'shutdown reply');
      } else {
        await connection.request((requestId) => ({ type: 'shutdown', requestId, deviceId: device.id }));
      }
      return true;
    } catch (error) {
      setShuttingDownIds((prev) => {
        const next = new Set(prev);
        next.delete(device.id);
        return next;
      });
      showToast(`${device.name} did not shut down. ${errorMessage(error)}`);
      return false;
    }
  }, [canShutdown, showToast]);

  const askToShutDown = useCallback((device: Device) => setShutdownAsked(device.id), []);
  useEffect(() => {
    const running = new Set(devices.filter((device) => device.state === 'booted').map((device) => device.id));
    keepRoutes(running);
    keepDebugOptions(running);
  }, [devices]);

  // Gone when the device leaves the list, or a wiped one starts, while the question is up.
  const eraseDevice = eraseAsked?.kind === 'erase' && !toolNameSet.has(ERASE_SIMULATOR_TOOL) ? null : eraseCandidate(devices, eraseAsked);
  const namingDevice = nameAsked?.kind === 'clone'
    ? (toolNameSet.has(CLONE_TOOL) ? stoppedSimulator(devices, nameAsked.id) : null)
    : devices.find((device) => device.id === nameAsked?.id) ?? null;
  // Gone when the device stops or leaves the list while the question is up.
  const shutdownCandidate = devices.find((device) => device.id === shutdownAsked && device.state === 'booted') ?? null;
  const cycleCandidate = devices.find((device) => device.id === cycleAsked?.id
    && (cycleAsked.kind === 'restart' ? canRestart(device, toolNameSet) : canErase(device, toolNameSet))) ?? null;
  // Restart… and Erase… for the selected device, while neither is under way for it.
  const askCycle = (kind: CycleKind) => (selectedDevice && !cycles.has(selectedDevice.id)
    && (kind === 'restart' ? canRestart(selectedDevice, toolNameSet) : canErase(selectedDevice, toolNameSet))
    ? () => setCycleAsked({ id: selectedDevice.id, kind })
    : undefined);

  const activeDisplayLabel = useMemo<'Cover' | 'Inner' | null>(() => {
    const info = mirrorView.info;
    if (!selectedDevice || !info || mirrorView.deviceId !== selectedDevice.id) return null;
    return foldableDisplayLabel(selectedDevice, info.pointWidth, info.pointHeight, Boolean(mirrorView.posture));
  }, [selectedDevice, mirrorView.deviceId, mirrorView.info, mirrorView.posture]);

  const uprightPoints = useMemo<Size | null>(() => {
    const info = mirrorView.info;
    if (!info || !info.pointWidth || !info.pointHeight) return null;
    const turned = mirrorView.orientation === 'landscapeLeft' || mirrorView.orientation === 'landscapeRight';
    return {
      width: turned ? info.pointHeight : info.pointWidth,
      height: turned ? info.pointWidth : info.pointHeight,
    };
  }, [mirrorView.info, mirrorView.orientation]);
  uprightPointsRef.current = uprightPoints;

  const reconnectMirror = useCallback(() => {
    const id = selectedIdRef.current;
    const mirror = mirrorRef.current;
    if (!id || (!mirror && !canvasActiveRef.current)) return;
    pageSessions.open(id);
    if (stoppedMirrorIdsRef.current.has(id)) {
      const next = new Set(stoppedMirrorIdsRef.current);
      next.delete(id);
      stoppedMirrorIdsRef.current = next;
      setStoppedMirrorIds(next);
      if (!booked) forgetStopped(id);
    }
    if (canvasActiveRef.current) {
      activeEngine()?.restart();
      return;
    }
    mirror?.stop();
    if (mirror === mainMirrorRef.current) shownRegistrationRef.current = null;
    syncMirror(devicesRef.current, id);
  }, [syncMirror, mirrorRef, activeEngine]);

  /** The Mac's Stop Mirroring: the picture stops and the device keeps running. */
  const stopMirroring = useCallback((device: Device) => {
    const next = new Set(stoppedMirrorIdsRef.current).add(device.id);
    stoppedMirrorIdsRef.current = next;
    setStoppedMirrorIds(next);
    if (!booked) rememberStopped(device);
    inputRef.current?.cancelAll();
    const shown = mirrorRef.current;
    if (shown?.deviceId === device.id) {
      shown.stop();
      if (shown === mainMirrorRef.current) shownRegistrationRef.current = null;
    }
  }, [inputRef, mirrorRef]);

  /** Starts a stopped Android emulator without its saved state. */
  const coldBootDevice = useCallback(async (device: Device) => {
    setBootingIds((prev) => new Set(prev).add(device.id));
    try {
      replyText(await callDeviceTool(device.id, BOOT_TOOL, { cold_boot: true }), 'boot reply');
    } catch (error) {
      setBootingIds((prev) => {
        const next = new Set(prev);
        next.delete(device.id);
        return next;
      });
      showToast(`${device.name} did not start. ${errorMessage(error)}`);
    }
  }, [callDeviceTool, showToast]);

  const copyIdentifier = useCallback(async (device: Device) => {
    try {
      // The browser's own clipboard, on the person's click; never the Mac's.
      await navigator.clipboard.writeText(device.id);
    } catch (error) {
      showToast(`Could not copy. ${errorMessage(error)}`);
    }
  }, [showToast]);

  /** The Mac's Open in New Window: the page again, in a window of its own, with the device
   *  selected and mirrored there. */
  const openDeviceWindow = (device: Device) => {
    window.open(deviceWindowURL(location.href, device.id), '_blank', windowFeatures(window.outerWidth, window.outerHeight));
  };

  function openControl(id: string) {
    pageSessions.open(id);
    setControlId(id);
  }

  const runRowAction = (device: Device, action: RowAction) => {
    switch (action) {
      case 'openInNewWindow': openDeviceWindow(device); break;
      case 'addToCanvas': addToCanvasRef.current(device, false); break;
      case 'removeFromCanvas': removeFromCanvasRef.current(device.id); break;
      case 'reconnect':
        if (selectedIdRef.current !== device.id) selectDevice(device.id);
        reconnectMirror();
        break;
      case 'stopMirroring': stopMirroring(device); break;
      case 'control': openControl(device.id); break;
      case 'copyIdentifier': void copyIdentifier(device); break;
      case 'rename':
      case 'clone': setNameAsked({ id: device.id, kind: action }); break;
      case 'edit': setEditingEmulator(device); break;
      case 'duplicate': setDuplicatingEmulator(device); break;
      case 'wipeData':
      case 'delete': setEraseAsked({ id: device.id, kind: action }); break;
      case 'start': void bootDevice(device); break;
      case 'coldBoot': void coldBootDevice(device); break;
      case 'restart':
        if (canRestart(device, toolNameSet)) {
          setCycleAsked({ id: device.id, kind: 'restart' });
        } else {
          // A host without `restart_device` is asked for the two steps.
          void shutdownDevice(device).then((done) => {
            if (done) void bootDevice(device);
          });
        }
        break;
      case 'erase':
        if (canErase(device, toolNameSet)) setCycleAsked({ id: device.id, kind: 'erase' });
        else if (toolNameSet.has(ERASE_SIMULATOR_TOOL) && stoppedSimulator(devices, device.id)) {
          setEraseAsked({ id: device.id, kind: 'erase' });
        }
        break;
      case 'shutDown': askToShutDown(device); break;
    }
  };
  runRowActionRef.current = runRowAction;

  /** Puts a device on the canvas, where it was dropped if it was, starting it first when asked; selects it there. */
  const addToCanvas = (device: Device, start: boolean, at?: Point) => {
    const refusal = canvas.add(device, at);
    if (refusal) {
      showToast(refusal);
      return;
    }
    pageSessions.open(device.id);
    if (start) void bootDevice(device);
    if (canvasActiveRef.current) chooseSelection(device.id);
  };
  const addToCanvasRef = useRef(addToCanvas);
  addToCanvasRef.current = addToCanvas;

  /** Takes a device off the canvas; the selection moves to its neighbour when it was selected. */
  const removeFromCanvas = (id: string) => {
    const next = selectionAfterRemoval(canvas.members, id, selectedIdRef.current);
    canvas.remove(id);
    pageSessions.leave(id);
    if (canvasActiveRef.current && next !== selectedIdRef.current) {
      if (next) chooseSelection(next);
      else selectId(null);
    }
  };
  const removeFromCanvasRef = useRef(removeFromCanvas);
  removeFromCanvasRef.current = removeFromCanvas;

  const openAlone = useCallback((id: string) => {
    openSingle(id);
    chooseSelection(id);
    focusStageOnReturn.current = true;
    canvas.setActive(false);
  }, [chooseSelection, canvas, openSingle]);

  const createCanvasInput = useCallback(
    (mirror: Mirror, stage: HTMLDivElement, touches: TouchStore) => inputFactoryRef.current!(mirror, stage, touches),
    [],
  );

  const systemAction = useCallback(async (action: SystemActionName) => {
    const device = selectedDeviceRef.current;
    if (!device) return;
    try {
      replyText(await callDeviceTool(device.id, SYSTEM_ACTION_TOOL, { action }), 'system action reply');
    } catch (error) {
      showToast(errorMessage(error));
    }
  }, [callDeviceTool, showToast]);

  /** Mute turns a simulator's volume to 0 and remembers the one it had; Unmute brings it back. */
  const toggleMute = useCallback(async () => {
    const device = selectedDeviceRef.current;
    if (!device || mutingIds.has(device.id)) return;
    const muted = mutedVolumes.has(device.id);
    setMutingIds((prev) => new Set(prev).add(device.id));
    showToast(muteProgress(device.name, !muted, false));
    try {
      let previous: number | null = null;
      if (!muted) {
        previous = await callDeviceTool(device.id, 'get_device_settings', { format: 'json' })
          .then(volumeFrom, () => null);
      }
      const args = muteArguments(!muted, muted ? mutedVolumes.get(device.id) ?? null : null);
      replyText(await callDeviceTool(device.id, SET_SETTING_TOOL, args), 'volume reply');
      setMutedVolumes((prev) => {
        const next = new Map(prev);
        if (muted) next.delete(device.id);
        else next.set(device.id, previous);
        return next;
      });
      showToast(muteProgress(device.name, !muted, true));
    } catch (error) {
      showToast(errorMessage(error));
    } finally {
      setMutingIds((prev) => {
        const next = new Set(prev);
        next.delete(device.id);
        return next;
      });
    }
  }, [callDeviceTool, mutedVolumes, mutingIds, showToast]);

  const setOrientation = useCallback(async (orientation: Orientation) => {
    const mirror = mirrorRef.current;
    const connection = connectionRef.current;
    if (!mirror?.deviceId || !connection || mirror.orientation === orientation) return;
    if (booked) {
      connection.send({ type: 'setOrientation', deviceId: mirror.deviceId, orientation });
      return;
    }
    try {
      await connection.request((requestId) => ({
        type: 'setOrientation', requestId, deviceId: mirror.deviceId, orientation,
      }));
    } catch (error) {
      showToast(`The device did not turn. ${errorMessage(error)}`);
    }
  }, [showToast]);

  // Global keyboard shortcuts matching the Mac app (⌥⌘I toggle inspector, ⌘+/⌘−/⌘0/⌘1 zoom).
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (gridActive || viewInspectorOpen || !event.metaKey) return;
      if (isEditableTarget(event.target)) return;
      if (event.altKey && event.code === 'KeyI' && inspectorAvailable) {
        if (fleet && (event.isComposing || event.defaultPrevented || hasOpenDialog(document))) return;
        event.preventDefault();
        if (!fleet || !event.repeat) toggleTools();
      } else if (!capturesKeyboard && !event.altKey && (event.code === 'Equal' || event.code === 'NumpadAdd')) {
        event.preventDefault();
        zoomTarget()?.zoomIn();
      } else if (!capturesKeyboard && !event.altKey && (event.code === 'Minus' || event.code === 'NumpadSubtract')) {
        event.preventDefault();
        zoomTarget()?.zoomOut();
      } else if (!capturesKeyboard && !event.altKey && event.code === 'Digit0') {
        event.preventDefault();
        zoomTarget()?.fitToWindow();
      } else if (!capturesKeyboard && !event.altKey && event.code === 'Digit1') {
        event.preventDefault();
        zoomTarget()?.actualSize();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [gridActive, viewInspectorOpen, inspectorAvailable, capturesKeyboard, toggleTools, zoomTarget, fleet]);

  // ⌘, opens Settings, as in the Mac app. While the keyboard is captured the keys are the device's.
  useEffect(() => {
    if (capturesKeyboard) return undefined;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.code !== 'Comma' || !event.metaKey || event.altKey || event.ctrlKey || event.shiftKey) return;
      if (document.querySelector('dialog[open]')) return;
      event.preventDefault();
      setSettingsOpen(true);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [capturesKeyboard]);

  // ⌃⌘Z shakes, as in the Mac app. It is taken before the screen's own key handling would send it
  // to the device; while the keyboard is captured, it is the device's like every other key.
  useEffect(() => {
    if (gridActive || capturesKeyboard || !canShakeSelected) return undefined;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (!isShakeShortcut(event)) return;
      if (isEditableTarget(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) void shake();
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [gridActive, capturesKeyboard, canShakeSelected, shake]);

  const showOpenURL = () => {
    const refusal = openURLRefusal(selectedDevice);
    if (refusal) showToast(refusal);
    else if (!controlCurrent()) showToast('Open this device again to send a link.');
    else setOpenURLFor(controlOwner);
  };

  // The toolbar's shortcuts. They are taken before the screen's own key handling, so they act on
  // the page while the keyboard is captured, as the Mac app's menu keys do.
  const runShortcutRef = useRef<(action: ShortcutAction) => void>(() => {});
  runShortcutRef.current = (action) => {
    if (booked && !['home', 'rotateLeft', 'rotateRight'].includes(action)) return;
    const available = shortcutAvailable(action, {
      shown: !gridActive && !viewInspectorOpen,
      connected,
      booted: selectedDevice?.state === 'booted',
      capabilities: activeCapabilities,
      canRecord,
      canOpenURL,
      canToggleKeyboard: keyboardTogglable,
      capturingScreenshot,
      recordingBusy,
    });
    if (!available) return;
    if (selectedHeld && ACTING_SHORTCUTS.has(action)) {
      showToast(selectedHeld);
      return;
    }
    switch (action) {
      case 'home': pressButton('home'); break;
      case 'screenshot': void takeScreenshot(); break;
      case 'record': void toggleRecording(); break;
      case 'rotateLeft': void rotateDevice('left'); break;
      case 'rotateRight': void rotateDevice('right'); break;
      case 'openURL': showOpenURL(); break;
      case 'keyboard': toggleSoftwareKeyboard(); break;
      // The keyboard stays where it was, unless it was in the sidebar that goes, or the sidebar
      // opens over the page and is to be used.
      case 'sidebar':
        showSidebar(!sidebarShown, compact || Boolean(sidebarRef.current?.contains(document.activeElement)));
        break;
    }
  };
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      const action = shortcutFor(event, fleet);
      if (!action) return;
      const verdict = shortcutVerdict(action, event, keyboardPlace(event.target, document));
      if (verdict === 'pass') return;
      event.preventDefault();
      event.stopPropagation();
      if (verdict === 'run') runShortcutRef.current(action);
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, [fleet]);

  // The single view's screen: in the grid and the canvas each tile takes keys of its own.
  const single = !gridActive && !canvasActive;
  const keysToDevice = useKeysToDevice(stageRef, {
    ready: single && mirrorView.status === 'live' && Boolean(mirrorView.capabilities?.keyboard)
      && stageMode === null,
    captures: capturesKeyboard,
  });
  const hasStream = Boolean(controlReady && selectedDevice && mirrorView.deviceId === selectedDevice.id
    && mirrorView.status === 'live');
  // A new stream or hold must not display the previous device's last sample.
  useLayoutEffect(() => {
    statisticsStore.set(null);
  }, [statisticsStore, mirrorView.deviceId, mirrorView.info?.streamId, hasStream, holder?.sinceMs]);
  const session = single && hasStream && selectedDevice ? {
    keys: keysToDevice,
    deviceName: selectedDevice.name,
    decoding: decoding({
      codec: mirrorView.info?.codec ?? null,
      direct: mirrorView.info?.direct,
      preference: streamCodec,
      secure: globalThis.isSecureContext !== false,
      webCodecs: hasWebCodecs(),
      decoderFailed: mirrorView.decoderFailed,
      software: mirrorView.softwareDecoding,
      fleet,
    }),
  } : null;

  // One device plays at a time, the selected one, also when the page shows several.
  const speaker = useSpeaker(
    selectedDevice,
    gridActive ? devices.length > 1 : canvasActive && canvas.members.length > 1,
    showToast,
  );

  // Someone else's device takes no action from this page, and its picture never starts.
  const deviceConnected = connected && (!selectedDevice || mayShow(sessionsSnapshot.byDevice.get(selectedDevice.id)));
  const menuTools = !gridActive && selectedDevice?.state === 'booted' ? deviceTools({
    connected: deviceConnected,
    live: mirrorView.status === 'live',
    held: selectedHeld,
    openURL: canOpenURL ? showOpenURL : undefined,
    speaker,
    shareMicrophone: microphoneStatus === 'off' && captureStream && microphoneStreams.has(captureStream)
      ? () => { if (captureCurrent()) void pageMicrophone.toggle(captureStream); }
      : undefined,
    reviewing: reviewingCurrentScreen,
    review: reviewOwner !== null ? () => (reviewActive ? endReview() : startReview()) : undefined,
  }) : [];
  const askAtMac = canRequestUnlock(selectedDevice, toolNameSet) ? () => void requestUnlock() : undefined;
  const sayNotSaved = (notSaved: boolean) => {
    if (notSaved) showToast('The passcode was entered, but not saved on the Mac.');
  };
  const unlockRequested = keypad && selectedDevice && shown?.request.kind === 'unlock' && !shown.request.passcode
    && shown.request.device === selectedDevice.id;
  const screenLocked = keypad && selectedDevice && lockedId === selectedDevice.id;
  const requestCard = shown && (
    <RequestCard
      key={shown.request.id}
      request={shown.request}
      more={shown.more}
      busy={feed.busy.has(shown.request.id)}
      failure={feed.failures.get(shown.request.id) ?? null}
      unlockButton={unlockRequested ? (
        <UnlockButton
          place="card"
          deviceId={selectedDevice.id}
          deviceName={selectedDevice.name}
          connected={deviceConnected}
          call={keypad.call}
          say={keypad.say}
          onOpenChange={keypad.onOpenChange}
          onUnlocked={keypad.onUnlocked}
          onAskAtMac={askAtMac}
          asking={unlocking}
        />
      ) : null}
      atBottom={Boolean(screenLocked && !unlockRequested)}
      overControls={canvasActive}
      onEnter={(code, remember) => void requestFeed.enter(shown.request.id, code, remember).then(sayNotSaved)}
      onUseSaved={() => void requestFeed.useSaved(shown.request.id).then(sayNotSaved)}
      onAnswer={(answer) => void requestFeed.answer(shown.request.id, answer)}
      onNotify={notificationState === 'default' ? () => void notifier.setOn(true) : undefined}
    />
  );
  // The card has the same button.
  const unlockButton = screenLocked && (!unlockRequested || screenKeypadOpen) && (
    <ScreenUnlockButton
      key={selectedDevice.id}
      screen={screenGeometry.rect}
      points={uprightPoints}
      deviceId={selectedDevice.id}
      deviceName={selectedDevice.name}
      connected={deviceConnected}
      call={keypad.call}
      say={keypad.say}
      onOpenChange={onScreenKeypad}
      onUnlocked={keypad.onUnlocked}
      onAskAtMac={askAtMac}
      asking={unlocking}
    />
  );
  const toolbar = (
    <Toolbar
      screenOnly={booked}
      microphoneStatus={microphoneStatus}
      device={selectedDevice}
      connected={deviceConnected}
      capabilities={activeCapabilities}
      posture={mirrorView.posture}
      pendingAngle={pendingFoldAngle}
      pendingPosture={pendingFoldPosture}
      capturingScreenshot={capturingScreenshot}
      canRecord={canRecord}
      sessionRecordingShortcut={fleet}
      canGoBack={canGoBack}
      recording={isRecordingSelected}
      recordingBusy={recordingBusy}
      recordingStartedAt={recordInBrowser ? browserRecording.startedAt : recording?.startedAt ?? null}
      onDiscardRecording={recordInBrowser ? browserRecording.discard : undefined}
      onPressButton={pressButton}
      unlocking={unlocking}
      onRequestUnlock={hasKeypad ? undefined : askAtMac}
      onGoBack={() => void goBack()}
      onScreenshot={takeScreenshot}
      onToggleRecording={toggleRecording}
      onRotateLeft={() => rotateDevice('left')}
      onRotateRight={() => rotateDevice('right')}
      orientation={mirrorView.orientation}
      onSetOrientation={(orientation) => void setOrientation(orientation)}
      onFoldPosture={(posture) => fold({ type: 'posture', posture })}
      onFoldAngle={(degrees) => fold({ type: 'hingeAngle', degrees })}
      agents={agentStore}
      onShowAgentActivity={showAgentActivity}
    />
  );

  return (
    <GlassAppearance.Provider value={glass.appearance}>
    <MacTooltipProvider>
    <RequestMarks.Provider value={marks}>
      <DeviceGlyphLight className="visually-hidden" />
      {speaker.control && <span className="visually-hidden" role="status">{speaker.announcement}</span>}

      <div
        id="window"
        className="window"
        data-compact={String(compact)}
        data-sidebar={sidebarState}
        style={{
          '--sidebar-width': `${sidebarWidth}px`,
          '--inspector-width': `${inspectorWidth}px`,
        } as CSSProperties}
      >
        {glass.layer}
        {!booked && <Sidebar
          hostName={hostName}
          fleet={fleet}
          devices={devices}
          selectedId={selectedId}
          liveId={mirrorView.status === 'live' ? mirrorView.deviceId : null}
          onSelect={selectDevice}
          onBoot={(dev) => void bootDevice(dev)}
          connectionState={connectionState}
          onRetryNow={() => connectionRef.current?.retryNow()}
          onOpenPairing={() => setPairDialogRequested(true)}
          onNewSimulator={toolNameSet.has('create_simulator') && toolNameSet.has('list_simulator_models')
            ? () => setNewSimulatorOpen(true)
            : undefined}
          deviceActions={deviceActions}
          rowInfo={device => ({
            needs: marks.get(device.id),
            mark: <RequestMark deviceId={device.id} />,
            sessionText: sessionLabel(sessionsSnapshot, device.id, sessionNow, device.state !== 'unavailable'),
          })}
          shown={sidebarShown}
          compact={compact}
          onHide={() => showSidebar(false)}
          onOpenSettings={() => setSettingsOpen(true)}
          sidebarRef={sidebarRef}
          hideButtonRef={hideSidebarButtonRef}
          onResizeStart={resizeSidebar}
        />}

        <main className="relative flex flex-1 flex-col min-w-0 min-h-0 overflow-hidden bg-canvas">
          {booked ? (
            <header className="flex flex-wrap items-center justify-between gap-2 p-3 text-sm">
              <h1 className="font-semibold">Android emulator</h1>
              {connected && <form className="flex items-center gap-2" onSubmit={event => {
                event.preventDefault();
                const form = event.currentTarget;
                if (connectionRef.current?.send({ type: 'text', deviceId: EMULATOR, text: new FormData(form).get('text') }))
                  form.reset();
              }}>
                <input aria-label="Text to type" name="text" required maxLength={4096} autoComplete="off"
                  className="mac-input min-w-0" placeholder="Type on device" />
                <button className="push-button primary" type="submit">Send</button>
              </form>}
              {connected ? (
                <a className="push-button destructive text-error" href="/#sessions">
                  <LogOut className="size-3.5 shrink-0" aria-hidden />
                  End booking
                </a>
              ) : <a className="push-button" href="/#sessions">Back to Sessions</a>}
            </header>
          ) : <Titlebar
            menuTools={menuTools}
            repeatVolume={fleet && !canvasActive}
            held={gridActive ? null : selectedHeld}
            gridActive={gridActive}
            devicesLayout={devicesLayout}
            onChooseView={chooseView}
            canvasActive={canvasActive}
            canvasSubtitle={canvasActive ? canvasSubtitle(canvas.members.length, selectedDevice) : ''}
            device={gridActive ? null : selectedDevice}
            activeDisplayLabel={activeDisplayLabel}
            mirrorStatus={mirrorView.status}
            capabilities={activeCapabilities}
            sidebarShown={sidebarShown}
            compact={compact}
            onShowSidebar={() => showSidebar(compact ? sidebarState !== 'popover' : true)}
            showSidebarButtonRef={showSidebarButtonRef}
            capturesKeyboard={capturesKeyboard}
            keyboardDestination={session?.keys ? session.deviceName : null}
            onToggleCaptureKeyboard={toggleCaptureKeyboard}
            zoom={zoomState}
            onZoomOut={() => zoomTarget()?.zoomOut()}
            onZoomFit={() => zoomTarget()?.fitToWindow()}
            onZoomActual={() => zoomTarget()?.actualSize()}
            onZoomIn={() => zoomTarget()?.zoomIn()}
            designTools={designTools}
            onChangeDesignTools={changeDesignTools}
            onPickComparison={pickComparison}
            onClearComparison={clearComparison}
            showsFrame={showsFrame}
            onToggleFrame={toggleFrame}
            showTouches={showTouches}
            onCaptureFlow={captureKey && !captureSession && !automatic
              ? () => { if (captureCurrent()) setCaptureSession(captureKey); } : undefined}
            onToggleShowTouches={toggleShowTouches}
            onImportMedia={mediaDeviceId && (connectionRef.current?.protocolVersion ?? 0) >= 5
              ? () => { if (controlCurrent()) mediaInputRef.current?.click(); }
              : undefined}
            onAddApps={liveDevice && appInstall.available && !appInstall.busy
              ? () => appInstall.choose(liveDevice)
              : undefined}
            onOpenTypeText={() => controlCurrent() ? setTypingFor(controlOwner) : showToast('Open this device again to type.')}
            canGoBack={canGoBack}
            onGoBack={() => void goBack()}
            canHideKeyboard={canHideKeyboard}
            onHideKeyboard={() => void hideKeyboard()}
            canToggleKeyboard={keyboardTogglable}
            onToggleKeyboard={toggleSoftwareKeyboard}
            canShake={canShakeSelected}
            onShake={() => void shake()}
            canTouchFingerprint={canTouchFingerprintSelected}
            onTouchFingerprint={() => void touchFingerprint()}
            systemItems={selectedDevice ? systemMenuItems(selectedDevice, toolNameSet) : []}
            onSystemAction={(action) => void systemAction(action)}
            canMute={Boolean(selectedDevice && canMute(selectedDevice, toolNameSet))}
            muted={Boolean(selectedDevice && mutedVolumes.has(selectedDevice.id))}
            muting={Boolean(selectedDevice && mutingIds.has(selectedDevice.id))}
            onToggleMute={() => void toggleMute()}
            onCopyScreen={() => void copyScreen()}
            onSendClipboard={canSendClipboardNow && clipboard ? () => void clipboard.send() : undefined}
            onGetClipboard={canGetClipboardNow && clipboard ? () => void clipboard.get() : undefined}
            canInspectViews={canInspect}
            onInspectViews={openViewInspector}
            onPressButton={pressButton}
            onReconnect={reconnectMirror}
            canShutdown={canShutdown}
            onBoot={(dev) => void bootDevice(dev)}
            onShutdown={askToShutDown}
            onRestart={askCycle('restart')}
            onErase={askCycle('erase')}
            offline={offline.control}
            // Never switched off: on a device someone else holds, choosing it says so.
            onToggleOffline={selectedHeld ? () => showToast(selectedHeld) : offline.toggle}
            inspectorAvailable={inspectorAvailable}
            inspectorShown={inspectorShown}
            onToggleInspector={toggleTools}
            onOpenSettings={() => setSettingsOpen(true)}
            fleetHome={fleet ? { label: 'Back to Devices', href: FLEET_DEVICES_URL } : undefined}
          />}

          {hasStream && !gridActive && <SessionIndicators statistics={statisticsStore} session={session} />}
          <SessionBar device={gridActive ? null : selectedDevice} onEnd={() => {
            endReview();
            setCaptureSession(null);
            browserRecording.discard();
            appInstall.cancelFleet();
          }} />
          {((captureSession && captureSession === captureKey) || automatic) && mirrorView.info && liveDevice && connectionRef.current && (
            <FlowCaptureLayer key={captureSession ?? automatic?.draft.id} automatic={automatic ?? undefined} connection={connectionRef.current} frame={captureFrame}
              network={offline.replayNetwork}
              kept={sessionsSnapshot.kept}
              keyboardDevice={liveDevice.kind === 'emulator' && liveDevice.platform === 'android' ? 'android'
                : liveDevice.kind === 'simulator' && (liveDevice.platform === 'ios' || liveDevice.platform === 'ipadOs') ? 'ios' : undefined}
              screen={{ deviceId: liveDevice.id, streamId: mirrorView.info.streamId,
                pointWidth: mirrorView.info.pointWidth, pointHeight: mirrorView.info.pointHeight,
                orientation: mirrorView.orientation, displayRevision: mirrorView.posture?.displayRevision }}
              canMatch={toolNameSet.has('describe_ui')} canReplay={toolNameSet.has('flow_step')
                && (liveDevice.kind === 'simulator' || liveDevice.kind === 'emulator') && liveDevice.state === 'booted'}
              build={buildId === null ? null : { id: sharedBuild, bundleId: sharedBuild !== null ? build?.bundle_id : null }}
              onClose={automatic?.close ?? (() => setCaptureSession(null))} />
          )}
          {fleetBuildId !== null && (
            <FleetBuildBar
              id={fleetBuildId}
              details={buildId === null ? null : buildDetails}
              refusal={resumeOnly ? null : qaMember ? qaRefusal : installRefusal}
              qa={resumeOnly ? <a className="push-button" href={resumeOnly} onClick={event => {
                if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
                event.preventDefault();
                const connection = connectionRef.current;
                if (!connection?.isConnected || !initialSession || initialSession === 'invalid') return;
                // Keep the review in this tab. The reconnect can only resume the named session.
                connection.resumeTarget = initialSession;
                connection.start();
              }}>Resume Session</a>
                : qaMember && sessionLinks && connectionRef.current && build && matchingBuild && !qaRefusal && reviewDevice
                && !appInstall.busy && !ended && !takingOverDevices.has(reviewDevice.id)
                && (!initialSession || (initialSession !== 'invalid' && qaSession === initialSession.sessionId))
                ? <StartQA key={JSON.stringify([qaMember, hostName, reviewDevice.id, reviewDevice.registrationId, reviewDevice.name, build.id])}
                    connection={connectionRef.current} member={qaMember} device={reviewDevice} onHostName={setReviewHost}
                    build={build} session={qaSession} ready={!!captureKey} attach={() => selectDevice(reviewDevice.id)} />
                : qaMember || !fleetTarget ? null : undefined}
              device={matchingBuild !== null && reviewDevice ? { hostName: qaMember ? reviewHost : hostName, name: reviewDevice.name } : null}
              showReview={sharedBuild === null ? undefined : () => {
                setReviewEnded(false);
                setToolsOpen(true);
                setToolsTabRequest({ id: 'build-review' });
              }}
              busy={appInstall.busy}
              install={() => {
                if (build && fleetTarget) void appInstall.install(fleetTarget, build);
              }}
            />
          )}
          <Stage
            hidden={gridActive || canvasActive}
            connection={connectionRef.current}
            mediaDeviceId={mediaDeviceId}
            mediaInputRef={mediaInputRef}
            installApps={(files, folders) => installApps(liveDevice?.id ?? null, files, folders)}
            stageRef={stageRef}
            frameDevice={selectedDevice}
            frameButtons={(
              <SideButtons
                store={sideButtonStore}
                device={mirrorView.deviceId === selectedDevice?.id ? selectedDevice : null}
                canHold={Boolean(selectedDevice && canHoldButtons(selectedDevice) && toolNameSet.has('press_button'))}
                canMute={Boolean(selectedDevice && canMute(selectedDevice, toolNameSet))}
                muted={Boolean(selectedDevice && mutedVolumes.has(selectedDevice.id))}
                onPress={pressButton}
                onHold={holdButton}
                onToggleMute={() => void toggleMute()}
              />
            )}
            canvasRef={canvasRef}
            modelCanvasRef={modelCanvasRef}
            modelOverlayRef={modelOverlayRef}
            bodyRef={bodyRef}
            homeButtonRef={homeButtonRef}
            hingeRef={hingeRef}
            foldPanelsRef={foldPanelsRef}
            cutoutRef={cutoutRef}
            overlayRef={overlayRef}
            highlightRef={highlightRef}
            mirrorStatus={mirrorView.status}
            screenRect={screenGeometry.rect}
            pictureRect={pictureRect}
            screenRadius={screenGeometry.radius}
            uprightPoints={uprightPoints}
            extraHighlights={extraHighlights}
            designTools={designTools}
            onStopMeasuring={stopMeasuring}
            touches={touchStore}
            mode={stageMode}
            unlockButton={canvasActive || gridActive ? null : unlockButton}
            onInspectDown={handleInspectDown}
            onInspectMove={handleInspectMove}
            onInspectLeave={handleInspectLeave}
            message={stageMessage}
            showsFrame={showsFrame}
            reviewOverlay={reviewingCurrentScreen && (reviewFrozenUrl || reviewEditingReviewId) && screenGeometry.rect && uprightPoints ? (
              <ReviewOverlay
                screenRect={screenGeometry.rect}
                screenRadius={screenGeometry.radius}
                uprightPoints={uprightPoints}
                frozenDataUrl={reviewFrozenUrl}
                elements={reviewElements}
                notes={reviewNotes}
                tool={reviewTool}
                color={reviewColor}
                snapToElements={reviewSnap}
                canUndo={reviewUndoStack.length > 0}
                selectedNoteId={reviewSelectedId}
                editingNoteId={reviewEditingId}
                editingReviewId={reviewEditingReviewId}
                addingToNoteId={reviewAddingToId}
                pendingRequest={reviewDraftRequest}
                submitting={reviewSubmitting}
                onToolChange={setReviewTool}
                onColorChange={setReviewColor}
                onToggleSnap={() => setReviewSnap((prev) => !prev)}
                onUndo={undoReview}
                onSelectNote={selectReviewNote}
                onAddShape={addReviewShape}
                onUpdateNote={updateReviewNote}
                onDeleteNote={deleteReviewNote}
                onStartAddRegion={startReviewRegion}
                onCancelAddRegion={() => setReviewAddingToId(null)}
                onCloseEditor={() => setReviewEditingId(null)}
                onDone={endReview}
                savesHere={!inspectorShown}
                onApprove={() => void submitReview('approved', reviewDraftRequest?.id ?? null)}
                onSend={() => void submitReview('submitted', reviewEditingReviewId ? undefined : (reviewDraftRequest?.id ?? null))}
                onDecline={() => void submitReview('declined', reviewDraftRequest?.id ?? null)}
              />
            ) : null}
          />

          {!gridActive && !canvasActive && requestCard}
          {gridActive ? (
            <GridPanel
              devices={devices}
              connection={connectionRef.current}
              protocol={protocolRef.current}
              codecPreference={streamCodec}
              waiting={!connected || !devicesReady || canvas.waitingForSessions}
              waitingMessage={connected ? 'Loading devices…' : connectionState.message}
              bootingIds={bootingIds}
              shuttingDownIds={shuttingDownIds}
              stoppedMirrorIds={stoppedMirrorIds}
              onFocus={selectDevice}
              onBoot={bootDevice}
              onShutdown={askToShutDown}
            />
          ) : canvasActive ? (
            <CanvasPanel
              comparison={comparison}
              model={canvas}
              devices={devices}
              connection={connectionRef.current}
              protocol={protocolRef.current}
              codecPreference={streamCodec}
              ready={canvasReady}
              waitingMessage={connected ? 'Loading devices…' : connectionState.message}
              selectedId={selectedId}
              showsFrame={showsFrame}
              showTouches={showTouches}
              capturesKeyboard={capturesKeyboard}
              bootingIds={bootingIds}
              shuttingDownIds={shuttingDownIds}
              stoppedMirrorIds={stoppedMirrorIds}
              stageMode={stageMode}
              mediaDeviceId={mediaDeviceId}
              mediaInputRef={mediaInputRef}
              installApps={installApps}
              createInput={createCanvasInput}
              onSelect={chooseSelection}
              onDeselect={clearCanvasSelection}
              onOpenAlone={openAlone}
              onAdd={(device, start, at) => addToCanvasRef.current(device, start, at)}
              onRemove={(id) => removeFromCanvasRef.current(id)}
              onBoot={(device, registration) => void bootDevice(device, registration)}
              onStartMirroring={(device) => runRowActionRef.current(device, 'reconnect')}
              onEngine={canvasEngine}
              onSelectedMirrorChange={publishMirror}
              onZoomChange={canvasZoomChange}
              onInspectDown={handleInspectDown}
              onInspectMove={handleInspectMove}
              onInspectLeave={handleInspectLeave}
              handleRef={canvasHandleRef}
              toolbar={toolbar}
              unlockButton={unlockButton}
            />
          ) : toolbar}
          {(gridActive || canvasActive) && requestCard}

          <span className="visually-hidden" role="status">{shown ? `${shown.request.title}. ${shown.request.message}` : ''}</span>
          <div id="toast" className="toast" role="alert" hidden={!toastMessage}>
            {toastMessage}
            {controlHint && controlDevices.some(d => d.id === controlHint) &&
              <button type="button" className="push-button ml-2" onClick={() => { openControl(controlHint); setToastMessage(''); }}>
                Set Up Control…
              </button>}
          </div>
          <AppInstallLayer apps={appInstall} />
          <RecordingLayer recording={browserRecording} />
          <SessionLayer onTakeControl={id => {
            const device = devicesRef.current.find((entry) => entry.id === id);
            const step = takeControlStreamStep({
              deviceId: id,
              deviceState: device?.state,
              gridActive: gridActiveRef.current,
              canvasActive: canvasActiveRef.current,
              selectedId: selectedIdRef.current,
              mirrorStopped: stoppedMirrorIdsRef.current.has(id),
              cycling: cyclesRef.current.has(id),
              mainMirror: mainMirrorRef.current,
              hasCanvasEngine: canvasEnginesRef.current.has(id),
              endedStream: pageSessions.endedStreams.getSnapshot().has(id),
            });
            if (step.main === 'clearEnded') {
              pageSessions.streamEnded(id, null);
              mainInputRef.current?.cancelAll();
              mainMirrorRef.current?.stop();
            } else if (step.main === 'restart') {
              pageSessions.streamEnded(id, null);
              mainInputRef.current?.cancelAll();
              mainMirrorRef.current?.stop();
              syncMirror(devicesRef.current, id);
            }
            if (step.clearEndedStream) pageSessions.streamEnded(id, null);
            if (step.canvasId) canvasEnginesRef.current.get(step.canvasId)?.restart();
          }} />
        </main>

        {!booked && <ToolsPanel
          control={!selectedHeld && selectedDevice && offersControl(selectedDevice, toolNameSet) ? {
            status: controlStates.get(selectedDevice.id),
            open: () => openControl(selectedDevice.id),
          } : undefined}
          offeredTools={offeredTools}
          open={!gridActive && toolsOpen}
          reviewBuildId={reviewEnded ? null : sharedBuild}
          settingsUnavailable={control.settingsUnavailable ?? (ended ? 'Open this device again to inspect it.' : null)}
          settingsKey={controlReady ? control.settingsKey : null}
          canReadInfo={control.ready && !ended}
          logHold={!fleet ? 'direct' : controlReady && !(reviewEnded && sharedBuild !== null) ? holder?.sinceMs ?? null : null}
          reviewProcess={!reviewEnded && sharedBuild !== null ? buildProcess(build) : null}
          reviewBundleID={!reviewEnded && sharedBuild === build?.id ? build.bundle_id ?? null : null}
          waitingForBuild={buildId !== null && !build && !buildDetails.error}
          uploadRevision={browserRecording.uploadRevision}
          selectedDevice={selectedDevice}
          device={controlReady ? liveDevice : null}
          connection={connectionRef.current}
          appInstall={appInstall}
          mirrorView={mirrorView}
          statistics={statisticsStore}
          session={session}
          booting={Boolean(selectedDevice && (bootingIds.has(selectedDevice.id) || selectedDevice.state === 'booting'
            || cycles.has(selectedDevice.id)))}
          shuttingDown={Boolean(selectedDevice && shuttingDownIds.has(selectedDevice.id))}
          onReconnect={reconnectMirror}
          onBoot={(dev) => void bootDevice(dev)}
          onShutdown={askToShutDown}
          mirrorOrientation={mirrorView.orientation}
          onStagePicker={setStagePicker}
          onHighlightChange={handleHighlightChange}
          onSelectDevice={selectDevice}
          onTapScreen={tapScreen}
          onResizeStart={resizeInspector}
          agents={agentStore}
          tabRequest={toolsTabRequest}
          reviewOwner={reviewOwner}
          currentDeviceRegistration={currentDeviceRegistration}
          review={canReview ? {
            isReviewing: reviewingCurrentScreen,
            editingReviewId: reviewEditingReviewId,
            notes: reviewNotes,
            selectedNoteId: reviewSelectedId,
            context: reviewContext,
            pendingRequest: reviewActive ? reviewDraftRequest : reviewPending,
            contextLimits: reviewLimits,
            savedReview,
            onSavedReviewShown: setSavedReview,
            recoveredText: controlReady && recovery?.owner === reviewOwner ? recovery.text : null,
            onDiscardText: () => setRecovery(null),
            submitting: reviewSubmitting,
            submitError: reviewError,
            submitUnconfirmed: reviewErrorUnconfirmed,
            onStartReview: startReview,
            onEditSavedReview: editSavedReview,
            onCancelReview: endReview,
            onSelectNote: (id, openEditor = reviewSelectedId === id) => selectReviewNote(id, openEditor),
            onStartAddRegion: startReviewRegion,
            onDeleteNote: deleteReviewNote,
            onContextChange: setReviewContext,
            onSubmit: () => submitReview('submitted', reviewEditingReviewId ? undefined : (reviewDraftRequest?.id ?? null)),
            onApprove: async (reqId) => { await submitReview('approved', reqId); },
            onCopyText: copyReviewText,
            onPendingUpdated: updateReviewPendingList,
            onBeginPendingRead: beginReviewPendingRead,
          } : null}
        />}
      </div>

      {import.meta.env.DEV && (
        <StreamPerformance
          streamId={session && mirrorView.status !== 'ended' ? mirrorView.info?.streamId ?? null : null}
          decoder={session?.decoding.label}
          bottomInspector={compact && inspectorShown}
        />
      )}
      {agentStore && <AgentSetupDialog store={agentStore} />}

      <PairDialog
        open={pairDialogRequested}
        state={connectionState}
        normalizeCode={(code) => protocolRef.current?.normalizeCode(code) ?? code.replace(/\D/g, '')}
        onSubmit={(code) => connectionRef.current?.pair(code)}
      />

      <ScreenshotDialog
        screenshot={screenshot}
        withFrame={screenshotFrame}
        onWithFrameChange={handleScreenshotFrameChange}
        onClose={closeScreenshot}
      />

      <SettingsDialog
        notifications={hasRequests ? { state: notificationState, setOn: (on) => void notifier.setOn(on) } : null}
        jev={connectionRef.current && offersJev(toolNameSet)
          ? { connection: connectionRef.current, tools: toolNameSet } : null}
        runGoal={connectionRef.current && offersRunGoal(toolNameSet) ? { connection: connectionRef.current } : null}
        open={settingsOpen}
        onClose={() => setSettingsOpen(false)}
        showsFrame={showsFrame}
        onShowsFrameChange={(shows) => { if (shows !== showsFrame) toggleFrame(); }}
        showTouches={showTouches}
        onShowTouchesChange={toggleShowTouches}
        streamCodec={streamCodec}
        onStreamCodecChange={handleStreamCodecChange}
        glass={glass.control}
        themeMode={theme.mode}
        onThemeModeChange={handleThemeModeChange}
        themeId={theme.themeId}
        onThemeIdChange={handleThemeIdChange}
        screenshotFrame={screenshotFrame}
        onScreenshotFrameChange={handleScreenshotFrameChange}
        hostName={hostName}
        callHostTool={canChangeHostSettings(toolNameSet) ? callHostTool : null}
      />

      <NewSimulatorDialog
        open={newSimulatorOpen}
        onClose={() => setNewSimulatorOpen(false)}
        callHostTool={callHostTool}
        onCreated={simulatorCreated}
      />
      {controlDevice && <DeviceControlDialog key={controlDevice.id} device={controlDevice} call={callDeviceTool}
        onClose={() => setControlId(null)}
        onChange={id => {
          if (canvasActiveRef.current) canvasEnginesRef.current.get(id)?.restart();
          else if (selectedIdRef.current === id && !stoppedMirrorIdsRef.current.has(id)) reconnectMirror();
        }}
      />}
      <EditEmulatorDialog
        device={editingEmulator}
        onClose={() => setEditingEmulator(null)}
        callDeviceTool={callDeviceTool}
        onSaved={emulatorSaved}
      />
      <DuplicateEmulatorDialog
        device={duplicatingEmulator}
        devices={devices}
        onClose={() => setDuplicatingEmulator(null)}
        callDeviceTool={callDeviceTool}
        onDuplicated={emulatorDuplicated}
      />
      <NameDeviceDialog
        device={namingDevice}
        clone={nameAsked?.kind === 'clone'}
        onClose={() => setNameAsked(null)}
        callDeviceTool={callDeviceTool}
        onSaved={(message) => {
          setNameAsked(null);
          if (nameAsked?.kind === 'clone') {
            const id = createdSimulatorId(message);
            if (id) selectDevice(id);
            else showToast('Simulator duplicated.');
            return;
          }
          showToast(message);
        }}
      />
      {viewInspectorOpen && !gridActive && (
        <ViewInspector
          device={selectedDevice}
          connection={connectionRef.current}
          tools={toolNameSet}
          onClose={closeViewInspector}
        />
      )}

      <EraseDeviceDialog
        device={eraseDevice}
        kind={eraseAsked?.kind ?? 'delete'}
        onClose={() => setEraseAsked(null)}
        callDeviceTool={callDeviceTool}
        onErased={(message) => {
          setEraseAsked(null);
          showToast(message);
        }}
      />

      <PowerCycleDialog
        device={cycleCandidate}
        kind={cycleAsked?.kind ?? 'restart'}
        onClose={() => setCycleAsked(null)}
        onConfirm={(kind, device) => void runCycle(kind, device)}
      />

      <ShutdownDialog
        device={shutdownCandidate}
        onClose={() => setShutdownAsked(null)}
        onConfirm={(device) => void shutdownDevice(device)}
      />

      <OpenURLDialog
        key={`open-url:${controlOwner}`}
        device={controlOwner && openURLFor === controlOwner ? liveDevice : null}
        onClose={() => {
          if (!controlCurrent()) return;
          setOpenURLFor(null);
          focusStage();
        }}
        onOpen={(device, url) => controlCurrent() && device.id === controlTarget?.deviceId
          ? openURL(callDeviceTool, device.id, url)
          : Promise.resolve('Open this device again to send a link.')}
        onOpened={device => { if (controlCurrent()) showToast(openedMessage(device.name)); }}
        onLateFailure={message => { if (controlCurrent()) showToast(message); }}
      />

      <TypeTextDialog
        open={!!controlOwner && typingFor === controlOwner}
        owner={controlOwner}
        current={controlCurrent}
        deviceName={selectedDevice?.name ?? 'Device'}
        onClose={() => setTypingFor(null)}
        onSend={sendText}
      />

      {clipboard && <ClipboardDialog
        key={`clipboard:${controlOwner}`}
        sheet={clipboardSheet && clipboardSheet.owner === controlOwner ? clipboardSheet.sheet : null}
        deviceName={selectedDevice?.name ?? 'Device'}
        onClose={() => { if (controlCurrent()) setClipboardSheet(null); }}
        onSend={text => void clipboard.sendText(text)}
        onCopy={clipboard.copy}
      />}
    </RequestMarks.Provider>
    </MacTooltipProvider>
    </GlassAppearance.Provider>
  );
}
