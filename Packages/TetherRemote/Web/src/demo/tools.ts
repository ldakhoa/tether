// The tools the demo host offers the page: every one a Mac offers a browser, answered from the demo
// devices' state in the shapes Tether's core gives, so the page's own parsers read them. A tool
// that cannot do what is asked answers with an error a visitor can read, as a real device would.
// The screen's elements and the log are answered here; the rest by the modules beside this file.

import { FLOW, PRESSED, TEXTS, type Appearance, type Box, type DeviceSpec, type Layout, type PlaceName } from './screens.ts';
import { placeOf, type AppState, type LakesideApp } from './lakeside.ts';
import { json, type NetworkCapture, type ToolOutput } from './network.ts';
import { refused, said, type DeviceMemory } from './memory.ts';
import * as apps from './appData.ts';
import * as controls from './controls.ts';
import * as settings from './settings.ts';
import * as simulators from './simulators.ts';

/** A device's tools, in the order and with the titles the Mac lists them. */
const DEVICE_TOOLS: ReadonlyArray<readonly [name: string, title: string]> = [
  ['describe_ui', 'Describe UI'],
  ['accessibility_audit', 'Accessibility audit'],
  ['assert_ui', 'Assert UI state'],
  ['set_slider', 'Set slider'],
  ['scroll', 'Scroll'],
  ['drag', 'Drag'],
  ['press_key', 'Press key'],
  ['type_text', 'Type text'],
  ['shutdown_device', 'Shut down device'],
  ['boot_device', 'Boot device'],
  ['restart_device', 'Restart device'],
  ['describe_simulator', 'Describe simulator'],
  ['build_shared_cache', 'Build shared cache'],
  ['erase_device', 'Erase device'],
  ['press_button', 'Press button'],
  ['toggle_keyboard', 'Toggle software keyboard'],
  ['copy_selection', 'Copy selection'],
  ['open_url', 'Open URL'],
  ['uninstall_app', 'Uninstall app'],
  ['edit_emulator', 'Edit emulator'],
  ['clone_simulator', 'Clone simulator'],
  ['erase_simulator', 'Erase simulator'],
  ['simulate_biometric', 'Simulate biometrics'],
  ['set_radio', 'Change connectivity'],
  ['set_time_zone', 'Set time zone'],
  ['split_view', 'Control Split View'],
  ['clear_app_data', 'Clear app data'],
  ['list_notifications', 'List delivered notifications'],
  ['clear_notifications', 'Clear delivered notifications'],
  ['gesture', 'Perform a gesture'],
  ['fold_timeline', 'Play a fold timeline'],
  ['duplicate_emulator', 'Duplicate emulator'],
  ['rename_simulator', 'Rename simulator'],
  ['delete_simulator', 'Delete simulator'],
  ['wipe_emulator_data', 'Wipe emulator data'],
  ['go_back', 'Go back'],
  ['hide_keyboard', 'Hide keyboard'],
  ['system_action', 'System action'],
  ['rotate_crown', 'Turn the Digital Crown'],
  ['list_apps', 'List apps'],
  ['launch_app', 'Launch app'],
  ['terminate_app', 'Terminate app'],
  ['read_logs', 'Read logs'],
  ['list_crash_reports', 'List crash reports'],
  ['read_crash_report', 'Read crash report'],
  ['get_device_settings', 'Read device settings'],
  ['set_device_setting', 'Change device setting'],
  ['set_location', 'Set location'],
  ['clear_location', 'Clear location'],
  ['play_route', 'Play route'],
  ['set_device_language', 'Change device language'],
  ['send_push_notification', 'Send push notification'],
  ['set_app_permission', 'Set app permission'],
  ['set_status_bar', 'Set status bar'],
  ['clear_status_bar', 'Clear status bar'],
  ['start_recording', 'Start recording'],
  ['stop_recording', 'Stop recording'],
  ['list_app_permissions', 'List app permissions'],
  ['set_ca_debug', 'Set Core Animation debugging'],
  ['simulate_memory_warning', 'Simulate a memory warning'],
  ['incoming_call', 'Incoming call'],
  ['incoming_sms', 'Incoming SMS'],
  ['get_camera_feed', 'Read camera feed status'],
  ['set_camera_feed', 'Set camera feed'],
  ['list_webviews', 'List web views'],
  ['get_webview_console', 'Get web view console'],
  ['get_webview_html', 'Get web view HTML'],
  ['inspect_webview_element', 'Inspect web view element'],
  ['get_foreground_app', 'Get foreground app'],
  ['get_user_defaults', 'Get app preferences'],
  ['list_app_files', 'List app files'],
  ['read_app_file', 'Read app file'],
  ['lookin_status', 'View inspection status'],
  ['lookin_hierarchy', 'View hierarchy'],
  ['lookin_view_attributes', 'View attributes'],
  ['lookin_view_image', 'View image'],
  ['network_status', 'Network capture status'],
  ['network_requests', 'List network requests'],
  ['network_request', 'Read network request'],
  ['network_start', 'Start network capture'],
  ['network_stop', 'Stop network capture'],
  ['network_clear', 'Clear network requests'],
  ['network_set_conditions', 'Set network conditions'],
  ['list_emulator_snapshots', 'List emulator snapshots'],
  ['save_emulator_snapshot', 'Save emulator snapshot'],
  ['paste_text', 'Paste Unicode text'],
  ['get_pasteboard', 'Read pasteboard text'],
  ['list_reviews', 'List reviews'],
  ['get_review', 'Read review'],
  ['save_review', 'Save visual review'],
];

/** The tools that act on no one device. */
const HOST_TOOLS: ReadonlyArray<readonly [name: string, title: string]> = [
  ['list_simulator_models', 'List simulator models'],
  ['create_simulator', 'Create simulator'],
  ['get_tether_settings', 'Read Tether\'s settings'],
  ['set_tether_setting', 'Change a Tether setting'],
];

export const TOOLS: ReadonlyArray<{ name: string; title: string }> =
  [...DEVICE_TOOLS, ...HOST_TOOLS].map(([name, title]) => ({ name, title }));

export type LogLevel = 'debug' | 'info' | 'notice' | 'error' | 'fault';

export interface LogLine {
  time: number;
  level: LogLevel;
  process: string;
  pid: number;
  subsystem?: string;
  message: string;
}

/** What the tools read and change on a device. */
export interface ToolDevice {
  readonly spec: DeviceSpec;
  /** The name it is listed under, which a visitor may change. */
  readonly name: string;
  rename(name: string): void;
  /** What the tools set that the screen does not show. */
  readonly memory: DeviceMemory;
  readonly app: LakesideApp;
  readonly foldable: boolean;
  readonly posture: string;
  fold(degrees: number): Promise<void>;
  readonly network: NetworkCapture;
  readonly logs: LogLine[];
  readonly settings: Record<string, unknown>;
  log(level: LogLevel, message: string): void;
  location: { latitude: number; longitude: number } | null;
  /** The layout drawn now, for the screen's elements. */
  layout(): Layout;
  readonly appearance: Appearance;
  /** Changes the appearance; returns why it cannot, or null. */
  setAppearance(appearance: Appearance): string | null;
}

interface Element {
  role: string;
  label?: string;
  value?: string;
  identifier?: string;
  frame: { x: number; y: number; width: number; height: number };
  enabled: boolean;
  traits: string[];
  children: Element[];
}

const frame = (box: Box) => ({ x: box[0], y: box[1], width: box[2], height: box[3] });

/** Whether a control shows pressed: a row of Your trip, or House rules' button once agreed to. */
function pressed(place: PlaceName, state: AppState): boolean {
  if (place === 'remindMe') return state.reminder;
  if (place === 'showDistance') return state.locationAllowed;
  if (place === 'agree') return state.rulesAgreed;
  return false;
}

/** The screen's elements, as a simulator's accessibility tree lists them. */
export function uiTree(device: ToolDevice): { screen: { width: number; height: number }; root: Element } {
  const layout = device.layout();
  const state = device.app.state;
  const flow = FLOW[state.screen];
  const children: Element[] = [];
  const ios = device.spec.platform === 'ios';
  for (const listed of flow.texts) {
    // House rules' status line thanks the visitor once agreed to.
    const name = listed === 'rulesStatus' && state.rulesAgreed ? 'rulesThanks' : listed;
    // The sign-in form's title moves up for its error line.
    const box = (state.error ? layout.errorTexts?.[name] : undefined) ?? layout.texts[name];
    if (!box) continue;
    const text = TEXTS[name];
    children.push({
      role: text.role ?? 'StaticText', label: (ios ? undefined : text.androidLabel) ?? text.label, identifier: text.identifier, frame: frame(box), enabled: true,
      traits: text.heading ? ['header'] : [], children: [],
    });
  }
  for (const control of flow.controls) {
    const box = placeOf(layout, state, control.place);
    if (!box) continue;
    let label = (ios ? undefined : control.androidLabel) ?? control.label;
    let value: string | undefined;
    let enabled = true;
    const traits: string[] = control.role === 'Button' ? ['button'] : [];
    const after = PRESSED[control.place];
    if (after && pressed(control.place, state)) {
      label = after.label;
      enabled = after.enabled;
      if (!enabled) traits.push('notEnabled');
    }
    if (control.place === 'heart') {
      // Lakeside says whether the listing is saved as the button's value on iOS; TalkBack has
      // only the selected state.
      if (ios) value = state.favorite ? 'Saved' : 'Not saved';
      if (state.favorite) traits.push('selected');
    }
    if (control.place === 'stay' && ios && state.favorite) label += ', Saved';
    if (control.place === 'email') value = state.email || undefined;
    if (control.place === 'password') value = state.password ? '•'.repeat(state.password.length) : undefined;
    children.push({
      role: control.role, label, value, identifier: control.identifier, frame: frame(box), enabled,
      traits, children: [],
    });
  }
  if (state.screen === 'reserving' && layout.places.reserve) {
    children.push({
      role: 'Button', label: 'Reserving…', identifier: 'reserve', frame: frame(layout.places.reserve),
      enabled: false, traits: ['button', 'notEnabled'], children: [],
    });
  }
  if (state.screen === 'signing-in' && layout.places.signIn) {
    children.push({
      role: 'Button', label: 'Signing in…', identifier: 'sign_in', frame: frame(layout.places.signIn),
      enabled: false, traits: ['button', 'notEnabled'], children: [],
    });
  }
  children.sort((a, b) => a.frame.y - b.frame.y || a.frame.x - b.frame.x);
  const { width, height } = layout.size;
  return {
    screen: { width, height },
    root: {
      role: 'Application', label: 'Lakeside', frame: { x: 0, y: 0, width, height }, enabled: true, traits: [], children,
    },
  };
}

function readingOrder(device: ToolDevice): Record<string, unknown> {
  const tree = uiTree(device);
  return {
    screen: tree.screen,
    reader: device.spec.platform === 'android' ? 'TalkBack' : 'VoiceOver',
    stops: tree.root.children.map((element) => {
      const heading = element.traits.includes('header');
      const kind = heading ? 'Heading' : element.role === 'StaticText' ? null : element.role;
      return {
        announcement: [element.label, element.value, kind].filter(Boolean).join(', '),
        label: element.label ?? null,
        value: element.value ?? null,
        hint: null,
        traits: kind ? [kind] : [],
        heading,
        frame: element.frame,
        activation_point: { x: element.frame.x + element.frame.width / 2, y: element.frame.y + element.frame.height / 2 },
      };
    }),
    omitted: 0,
  };
}

const LEVELS: LogLevel[] = ['debug', 'info', 'notice', 'error', 'fault'];

export function formatLogLine(line: LogLine): string {
  return `${new Date(line.time).toISOString()} ${line.level} ${line.process}[${line.pid}]`
    + (line.subsystem ? ` (${line.subsystem})` : '') + ` ${line.message}`;
}

function readLogs(device: ToolDevice, args: Record<string, unknown>, now: number): string {
  const seconds = typeof args.last_seconds === 'number' && args.last_seconds > 0 ? args.last_seconds : 60;
  const limit = typeof args.limit === 'number' && args.limit > 0 ? Math.floor(args.limit) : 200;
  const level = typeof args.level === 'string' ? LEVELS.indexOf(args.level === 'default' ? 'notice' : args.level as LogLevel) : -1;
  const text = typeof args.text === 'string' ? args.text.toLowerCase() : null;
  const lines = device.logs
    .filter((line) => line.time >= now - seconds * 1000)
    .filter((line) => level < 0 || LEVELS.indexOf(line.level) >= level)
    .map(formatLogLine)
    .filter((line) => !text || line.toLowerCase().includes(text))
    .slice(-limit);
  return lines.length ? lines.join('\n') : `No log lines match in the last ${Math.round(seconds)} seconds.`;
}

interface DemoSavedReview {
  id: string;
  createdAt: string;
  deviceId: string;
  deviceName: string;
  deviceKind: string;
  prompt: string | null;
  outcome: string;
  notes: Array<{
    number: number;
    screenIndex: number;
    kind: string;
    text: string;
    status: string;
    elements: unknown[];
    linkedNotes: number[];
    resolution: null;
  }>;
}

const demoReviews = new WeakMap<ToolDevice, DemoSavedReview[]>();

function reviewsOf(device: ToolDevice): DemoSavedReview[] {
  let list = demoReviews.get(device);
  if (!list) {
    list = [];
    demoReviews.set(device, list);
  }
  return list;
}

function uiRefs(device: ToolDevice) {
  const tree = uiTree(device);
  const elements = tree.root.children.map((el, index) => ({
    ref: `@e${index + 1}`,
    role: el.role,
    label: el.label ?? null,
    identifier: el.identifier ?? null,
    value: el.value ?? null,
    frame: el.frame,
    enabled: el.enabled,
  }));
  return { screen: tree.screen, elements };
}

function listDemoReviews(device: ToolDevice): ToolOutput {
  const list = reviewsOf(device);
  return said(json({
    reviews: list.map((r) => ({
      id: r.id,
      createdAt: r.createdAt,
      updatedAt: r.createdAt,
      deviceId: r.deviceId,
      deviceName: r.deviceName,
      deviceKind: r.deviceKind,
      requestedBy: null,
      prompt: r.prompt,
      outcome: r.outcome,
      screenCount: 1,
      noteCount: r.notes.length,
      openNotes: r.notes.filter((n) => n.status === 'open').length,
      resolvedNotes: 0,
      acceptedNotes: 0,
      needsUserNotes: 0,
      previewText: r.notes.find((n) => n.text.trim())?.text.trim() ?? null,
    })),
    pending: [],
  }));
}

function getDemoReview(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  const id = typeof args.id === 'string' ? args.id.trim() : '';
  if (!id) return refused('Specify a review id.');
  const list = reviewsOf(device);
  const found = id === 'latest' ? list[0] : list.find((r) => r.id === id);
  if (!found) return refused(`No review "${id}" exists.`);
  return said(json(found));
}

function saveDemoReview(device: ToolDevice, args: Record<string, unknown>, now: number): ToolOutput {
  const list = reviewsOf(device);
  const existingId = typeof args.review_id === 'string' && args.review_id.trim() ? args.review_id.trim() : null;
  if (existingId && args.remove === true) {
    const idx = list.findIndex((r) => r.id === existingId);
    if (idx >= 0) list.splice(idx, 1);
    return said(`Deleted review ${existingId}.`);
  }
  if (existingId && args.note_status && typeof args.note_status === 'object') {
    const found = list.find((r) => r.id === existingId);
    if (!found) return refused(`Review "${existingId}" was not found.`);
    const upd = args.note_status as Record<string, unknown>;
    const noteNum = typeof upd.note === 'number' ? Math.floor(upd.note) : 0;
    const status = typeof upd.status === 'string' ? upd.status : 'open';
    const target = found.notes.find((n) => n.number === noteNum);
    if (target) {
      target.status = status;
      if (status === 'open') {
        const comment = typeof upd.comment === 'string' ? upd.comment.trim() : '';
        if (comment) target.text = target.text ? `${target.text}\nFollow-up: ${comment}` : comment;
        target.resolution = null;
      }
    }
    return said(json(found));
  }
  const rawNotes = Array.isArray(args.notes) ? args.notes : [];
  const notes = rawNotes
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === 'object'))
    .map((item, idx) => ({
      number: typeof item.number === 'number' && item.number >= 1 ? Math.floor(item.number) : idx + 1,
      screenIndex: 1,
      kind: typeof item.kind === 'string' ? item.kind : 'change',
      text: typeof item.text === 'string' ? item.text : '',
      status: 'open',
      elements: Array.isArray(item.elements) ? item.elements : [],
      linkedNotes: Array.isArray(item.linked_notes) ? item.linked_notes.filter((n): n is number => typeof n === 'number') : [],
      resolution: null,
    }));
  if (existingId) {
    const idx = list.findIndex((r) => r.id === existingId);
    if (idx < 0) return refused(`Review "${existingId}" was not found.`);
    list[idx] = {
      ...list[idx],
      prompt: typeof args.prompt === 'string' ? args.prompt : list[idx].prompt,
      outcome: typeof args.outcome === 'string' ? args.outcome : list[idx].outcome,
      notes,
    };
    return said(json(list[idx]));
  }
  const record: DemoSavedReview = {
    id: `r${list.length + 1}`,
    createdAt: new Date(now).toISOString(),
    deviceId: device.spec.id,
    deviceName: device.spec.name,
    deviceKind: device.spec.kind,
    prompt: typeof args.prompt === 'string' ? args.prompt : null,
    outcome: typeof args.outcome === 'string' ? args.outcome : (notes.length ? 'submitted' : 'approved'),
    notes,
  };
  list.unshift(record);
  return said(json(record));
}

type Handler = (device: ToolDevice, args: Record<string, unknown>, now: number) => ToolOutput | Promise<ToolOutput>;

const HANDLERS: Record<string, Handler> = {
  describe_ui: (device, args) => said(json(
    args.reading_order === true ? readingOrder(device)
      : args.refs === true ? uiRefs(device)
        : { ...uiTree(device), omitted: 0 },
  )),
  // No checks run on a drawing: the audit counts the screen's elements and says it is pretend.
  accessibility_audit: (device) => said(json({
    issues: [], elementsChecked: uiTree(device).root.children.length, contrastChecked: 0,
    notes: ['The demo’s devices are drawn in this page, so this audit is pretend: Tether on a Mac checks labels, touch targets and contrast on the real screen.'],
    text: '',
  })),
  assert_ui: (device, args) => {
    const matches = uiTree(device).root.children.filter((node) =>
      (['role', 'identifier', 'label', 'value'] as const).every((key) =>
        args[key] === undefined || node[key]?.toLowerCase() === String(args[key]).toLowerCase()));
    const predicate = String(args.predicate ?? 'visible');
    const passes = ['absent', 'hidden'].includes(predicate) ? matches.length === 0 : matches.some((node) =>
      predicate === 'visible' || predicate === 'exists'
      || (predicate === 'enabled' && node.enabled) || (predicate === 'disabled' && !node.enabled)
      || node.traits.includes(predicate));
    return passes ? said('Verified on the demo screen.') : refused('No match for that condition on the demo screen.');
  },
  set_slider: () => refused('The demo app has no sliders.'),
  scroll: () => refused('The demo screens do not scroll.'),
  drag: () => refused('The demo app does not support drag and drop.'),
  press_key: () => refused('The demo app does not accept hardware key sequences.'),
  read_logs: (device, args, now) => said(readLogs(device, args, now)),
  shutdown_device: simulators.shutdown,
  boot_device: simulators.boot,
  restart_device: simulators.shutdown,
  describe_simulator: simulators.describe,
  build_shared_cache: simulators.buildSharedCache,
  erase_device: simulators.wipe,
  press_button: () => refused('The demo has no hardware buttons.'),
  type_text: (device, args) => 'layout' in args ? refused('The demo app does not have a hardware keyboard layout.')
    : typeof args.text === 'string' && device.app.type(args.text)
    ? said('Typed the text.') : refused('Select a text field and give the text to type.'),
  toggle_keyboard: () => refused('The demo has no software keyboard.'),
  copy_selection: () => said(json({ copied: false, pressed: false, reason: 'The demo has no text selection.' })),
  open_url: () => refused('The demo only shows Lakeside and cannot open links.'),
  uninstall_app: () => refused('The demo keeps Lakeside installed.'),
  edit_emulator: simulators.editEmulator,
  clone_simulator: simulators.needsStoppedSimulator,
  erase_simulator: simulators.needsStoppedSimulator,
  simulate_biometric: controls.biometric,
  set_radio: controls.radio,
  set_time_zone: controls.timeZone,
  split_view: controls.splitView,
  clear_app_data: apps.clearAppData,
  list_notifications: apps.listNotifications,
  clear_notifications: apps.clearNotifications,
  gesture: controls.gesture,
  fold_timeline: controls.foldTimeline,
  duplicate_emulator: simulators.duplicate,
  rename_simulator: simulators.rename,
  delete_simulator: simulators.remove,
  wipe_emulator_data: simulators.wipe,
  list_emulator_snapshots: simulators.listSnapshots,
  save_emulator_snapshot: simulators.saveSnapshot,
  go_back: controls.goBack,
  hide_keyboard: controls.hideKeyboard,
  paste_text: controls.pasteText,
  get_pasteboard: controls.pasteboard,
  system_action: controls.systemAction,
  rotate_crown: controls.rotateCrown,
  list_crash_reports: controls.crashReports,
  read_crash_report: controls.crashReport,
  get_camera_feed: controls.cameraFeed,
  set_camera_feed: controls.setCameraFeed,
  set_ca_debug: controls.setCoreAnimationDebug,
  simulate_memory_warning: controls.memoryWarning,
  incoming_call: controls.incomingCall,
  incoming_sms: controls.incomingSms,
  set_status_bar: controls.setStatusBar,
  clear_status_bar: controls.clearStatusBar,
  start_recording: controls.startRecording,
  stop_recording: controls.stopRecording,
  list_webviews: controls.listWebViews,
  get_webview_console: controls.webView,
  get_webview_html: controls.webView,
  inspect_webview_element: controls.webView,
  lookin_status: controls.lookinStatus,
  lookin_hierarchy: controls.lookinDetail,
  lookin_view_attributes: controls.lookinDetail,
  lookin_view_image: controls.lookinDetail,
  get_device_settings: settings.readSettings,
  set_device_setting: settings.setSetting,
  set_location: settings.setLocation,
  clear_location: settings.clearLocation,
  play_route: settings.playRoute,
  set_device_language: settings.setLanguage,
  list_apps: apps.listApps,
  get_foreground_app: apps.foregroundApp,
  launch_app: apps.launchApp,
  terminate_app: apps.terminateApp,
  get_user_defaults: apps.userDefaults,
  list_app_files: apps.listFiles,
  read_app_file: apps.readFile,
  list_app_permissions: apps.listPermissions,
  set_app_permission: apps.setPermission,
  send_push_notification: apps.sendPush,
  list_reviews: listDemoReviews,
  get_review: getDemoReview,
  save_review: saveDemoReview,
};

/** Answers one tool call on a device. */
export function callTool(device: ToolDevice, tool: string, args: Record<string, unknown>, now = Date.now()): ToolOutput | Promise<ToolOutput> {
  if (tool.startsWith('network_')) return device.network.call(tool, args);
  return Object.hasOwn(HANDLERS, tool)
    ? HANDLERS[tool](device, args, now)
    : refused(`"${tool}" is not one of the tools a browser may call.`);
}

/** Answers a tool that acts on no one device, or returns null for a device's tool. */
export function callHostTool(tether: simulators.TetherSettings, tool: string, args: Record<string, unknown>): ToolOutput | null {
  switch (tool) {
    case 'list_simulator_models':
      return simulators.simulatorModels();
    case 'create_simulator':
      return simulators.createSimulator();
    case 'get_tether_settings':
      return simulators.getTetherSettings(tether);
    case 'set_tether_setting':
      return simulators.setTetherSetting(tether, args);
    default:
      return null;
  }
}

/** Whether the demo offers a tool. */
export function offers(tool: string): boolean {
  return TOOLS.some((entry) => entry.name === tool);
}
