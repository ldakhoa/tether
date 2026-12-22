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

interface DemoContext {
  includeScreenshot: boolean;
  includeCrops: boolean;
  includeElements: boolean;
  includeNetwork: boolean;
  includeLogs: boolean;
}

interface DemoPoint { x: number; y: number }
interface DemoRect extends DemoPoint { width: number; height: number }

type DemoShape =
  | { kind: 'rect'; frame: DemoRect; color: string }
  | { kind: 'arrow'; from: DemoPoint; to: DemoPoint; color: string }
  | { kind: 'freehand'; points: DemoPoint[]; color: string }
  | { kind: 'text'; at: DemoPoint; text: string; color: string };

interface DemoElement {
  reference?: string;
  role: string;
  label?: string;
  value?: string;
  identifier?: string;
  enabled: boolean;
  frame: DemoRect;
}

interface DemoNote {
  number: number;
  screenIndex: number;
  kind: string;
  text: string;
  status: 'open' | 'accepted';
  shapes: DemoShape[];
  elements: DemoElement[];
  linkedNotes: number[];
}

interface DemoSavedReview {
  id: string;
  createdAt: string;
  updatedAt: string;
  editToken: string;
  deviceId: string;
  deviceName: string;
  deviceKind: string;
  prompt: string | null;
  outcome: string;
  /** What the review shares: an edit can narrow it and never widen it, as on a Mac. */
  context: DemoContext;
  screen: { title: string; bundleId: string; size: { width: number; height: number }; scale: number; elements: DemoElement[] };
  notes: DemoNote[];
}

const DEFAULT_CONTEXT: DemoContext = {
  includeScreenshot: true, includeCrops: true, includeElements: true, includeNetwork: false, includeLogs: false,
};
const DEFAULT_SHAPE_COLOR = '#ff3b30';
const MAX_NOTES_PER_REVIEW = 50;

const demoReviews = new WeakMap<ToolDevice, DemoSavedReview[]>();
let demoReviewTokenSeq = 0;

function nextDemoEditToken(device: ToolDevice): string {
  demoReviewTokenSeq += 1;
  return `demo-${device.spec.id}-v${demoReviewTokenSeq}`;
}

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

/** A review tool's refusal, in the host's words. */
class ReviewFailure extends Error {}

const invalid = (tool: string, key: string, expected: string) =>
  new ReviewFailure(`${tool}: "${key}" must be ${expected}.`);

/** The arguments a browser may pass, as on a Mac (`tools/remote.rs`). */
const REVIEW_ARGUMENTS: Record<string, readonly string[]> = {
  list_reviews: ['open_only', 'limit', 'format'],
  get_review: ['id', 'include_images', 'raw_screens', 'screens_only', 'format'],
  save_review: ['review_id', 'edit_token', 'remove', 'note_status', 'request_id', 'outcome', 'prompt', 'title', 'notes', 'context', 'format'],
};

function onlyKnownArguments(tool: string, args: Record<string, unknown>): void {
  const unknown = Object.keys(args).find((key) => !REVIEW_ARGUMENTS[tool].includes(key));
  if (unknown !== undefined) throw new ReviewFailure(`${tool}: a browser cannot pass "${unknown.slice(0, 64)}".`);
}

function stringArg(tool: string, args: Record<string, unknown>, key: string): string | undefined {
  const value = args[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value !== 'string') throw invalid(tool, key, 'a string');
  return value;
}

function nonEmptyArg(tool: string, args: Record<string, unknown>, key: string): string | undefined {
  return stringArg(tool, args, key) || undefined;
}

function boolArg(tool: string, args: Record<string, unknown>, key: string): boolean | undefined {
  const value = args[key];
  if (value === undefined || value === null) return undefined;
  if (typeof value === 'boolean') return value;
  if (typeof value === 'string' && /^(true|false)$/i.test(value)) return value.toLowerCase() === 'true';
  throw invalid(tool, key, 'true or false');
}

function intArg(tool: string, args: Record<string, unknown>, key: string, min: number, max: number): number | undefined {
  const value = args[key];
  if (value === undefined || value === null) return undefined;
  const number = typeof value === 'number' ? value : typeof value === 'string' && value.trim() ? Number(value) : Number.NaN;
  if (!Number.isFinite(number) || number !== Math.round(number) || number < min || number > max) {
    throw invalid(tool, key, `a whole number from ${min} to ${max}`);
  }
  return number;
}

function choiceArg<T extends string>(tool: string, args: Record<string, unknown>, key: string, choices: readonly T[]): T | undefined {
  const value = stringArg(tool, args, key);
  if (value === undefined) return undefined;
  const found = choices.find((choice) => choice.toLowerCase() === value.toLowerCase());
  if (!found) throw invalid(tool, key, `one of ${choices.map((choice) => `"${choice}"`).join(', ')}`);
  return found;
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  Boolean(value) && typeof value === 'object' && !Array.isArray(value);
const finite = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value);
const positiveInt = (value: unknown): number | null =>
  typeof value === 'number' && Number.isInteger(value) && value >= 1 ? value : null;
const optionalText = (value: unknown): string | undefined =>
  typeof value === 'string' && value ? value : undefined;

function parsePoint(value: unknown): DemoPoint | null {
  return isObject(value) && finite(value.x) && finite(value.y) ? { x: value.x, y: value.y } : null;
}

function parseRect(value: unknown): DemoRect | null {
  return isObject(value) && finite(value.x) && finite(value.y) && finite(value.width) && finite(value.height)
    ? { x: value.x, y: value.y, width: value.width, height: value.height }
    : null;
}

function parseShapes(value: unknown): DemoShape[] {
  if (!Array.isArray(value)) return [];
  const shapes: DemoShape[] = [];
  for (const item of value) {
    if (!isObject(item)) continue;
    const color = optionalText(item.color) ?? DEFAULT_SHAPE_COLOR;
    const kind = typeof item.kind === 'string' ? item.kind : 'rect';
    if (kind === 'rect') {
      const frame = parseRect(item.frame);
      if (frame) shapes.push({ kind, frame, color });
    } else if (kind === 'arrow') {
      const from = parsePoint(item.from);
      const to = parsePoint(item.to);
      if (from && to) shapes.push({ kind, from, to, color });
    } else if (kind === 'freehand') {
      const points = (Array.isArray(item.points) ? item.points : []).map(parsePoint).filter((p): p is DemoPoint => p !== null);
      if (points.length) shapes.push({ kind, points, color });
    } else if (kind === 'text') {
      const at = parsePoint(item.at);
      if (at) shapes.push({ kind, at, text: typeof item.text === 'string' ? item.text : '', color });
    } else {
      throw new ReviewFailure(`save_review: unknown shape kind "${kind}".`);
    }
  }
  return shapes;
}

function parseElements(value: unknown): DemoElement[] {
  if (!Array.isArray(value)) return [];
  const elements: DemoElement[] = [];
  for (const item of value) {
    if (!isObject(item)) continue;
    const frame = parseRect(item.frame);
    if (!frame) continue;
    const element: DemoElement = {
      role: typeof item.role === 'string' ? item.role : 'Element',
      enabled: typeof item.enabled === 'boolean' ? item.enabled : true,
      frame,
    };
    const reference = optionalText(item.reference) ?? optionalText(item.ref);
    if (reference) element.reference = reference;
    for (const key of ['label', 'value', 'identifier'] as const) {
      const text = optionalText(item[key]);
      if (text) element[key] = text;
    }
    elements.push(element);
  }
  return elements;
}

function parseNotes(args: Record<string, unknown>): DemoNote[] {
  const items = args.notes;
  if (items === undefined || items === null) return [];
  if (!Array.isArray(items) || items.some((item) => !isObject(item))) throw invalid('save_review', 'notes', 'an array of objects');
  if (items.length > MAX_NOTES_PER_REVIEW) throw invalid('save_review', 'notes', `at most ${MAX_NOTES_PER_REVIEW} notes`);
  return items.map((item: Record<string, unknown>, index) => {
    const kind = typeof item.kind === 'string' ? item.kind.trim().toLowerCase() : '';
    const linked = item.linkedNotes ?? item.linked_notes;
    return {
      number: positiveInt(item.number) ?? index + 1,
      screenIndex: positiveInt(item.screenIndex) ?? positiveInt(item.screen_index) ?? 1,
      kind: ['bug', 'change', 'question'].includes(kind) ? kind : 'change',
      text: typeof item.text === 'string' ? item.text.trim() : '',
      status: 'open',
      shapes: parseShapes(item.shapes),
      elements: parseElements(item.elements),
      linkedNotes: Array.isArray(linked) ? linked.map(positiveInt).filter((n): n is number => n !== null) : [],
    };
  });
}

function parseContext(args: Record<string, unknown>): DemoContext | null {
  const value = args.context;
  if (value === undefined || value === null) return null;
  if (!isObject(value)) throw invalid('save_review', 'context', 'a JSON object');
  const flag = (key: keyof DemoContext, fallback: boolean) => {
    const snake = key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
    const found = value[key] ?? value[snake];
    return typeof found === 'boolean' ? found : fallback;
  };
  return {
    includeScreenshot: flag('includeScreenshot', true),
    includeCrops: flag('includeCrops', true),
    includeElements: flag('includeElements', true),
    includeNetwork: flag('includeNetwork', false),
    includeLogs: flag('includeLogs', false),
  };
}

function parseNoteStatus(args: Record<string, unknown>): { note: number; status: 'open' | 'accepted'; comment: string } | null {
  const value = args.note_status;
  if (value === undefined || value === null) return null;
  if (!isObject(value)) throw invalid('save_review', 'note_status', 'a JSON object');
  const note = positiveInt(value.note);
  if (note === null) throw invalid('save_review', 'note_status.note', 'a positive note number');
  if (value.status !== 'open' && value.status !== 'accepted') {
    throw invalid('save_review', 'note_status.status', '"open" or "accepted"');
  }
  return { note, status: value.status, comment: typeof value.comment === 'string' ? value.comment.trim() : '' };
}

const sameElement = (a: DemoElement, b: DemoElement) =>
  a.role === b.role && (a.label ?? '') === (b.label ?? '') && (a.identifier ?? '') === (b.identifier ?? '')
  && (a.value ?? '') === (b.value ?? '') && a.frame.x === b.frame.x && a.frame.y === b.frame.y
  && a.frame.width === b.frame.width && a.frame.height === b.frame.height;

/** What a record keeps of a note under its sharing choices, with element refs bound to its screen. */
function sharedNote(note: DemoNote, context: DemoContext, screen: DemoSavedReview['screen']): DemoNote {
  if (!context.includeElements) return { ...note, elements: [] };
  return {
    ...note,
    elements: note.elements.map((element) => {
      const matches = screen.elements.filter((candidate) => sameElement(candidate, element));
      const rebound: DemoElement = { ...element };
      delete rebound.reference;
      if (matches.length === 1 && matches[0].reference) rebound.reference = matches[0].reference;
      return rebound;
    }),
  };
}

/** The record as `get_review` and `save_review` answer it (`review/format.rs`). */
function reviewJson(review: DemoSavedReview): Record<string, unknown> {
  const { context, screen } = review;
  return {
    id: review.id,
    editToken: review.editToken,
    deviceId: review.deviceId,
    deviceName: review.deviceName,
    deviceKind: review.deviceKind,
    requestedBy: null,
    prompt: review.prompt,
    createdAt: review.createdAt,
    updatedAt: review.updatedAt,
    outcome: review.outcome,
    context,
    screens: [{
      index: 1,
      title: screen.title,
      bundleId: screen.bundleId,
      size: screen.size,
      scale: screen.scale,
      capturedAt: review.createdAt,
      imageFile: context.includeScreenshot ? 'screen-1.png' : null,
      markedImageFile: context.includeScreenshot ? 'screen-1-marked.png' : null,
      elements: context.includeElements ? screen.elements : [],
    }],
    notes: review.notes.map((note) => ({
      ...note,
      elements: context.includeElements ? note.elements : [],
      network: [],
      cropRect: null,
      cropFile: null,
      resolution: null,
    })),
    networkSummary: null,
    logsSummary: null,
  };
}

function reviewSummary(review: DemoSavedReview): Record<string, unknown> {
  const count = (status: string) => review.notes.filter((note) => note.status === status).length;
  return {
    id: review.id,
    createdAt: review.createdAt,
    updatedAt: review.updatedAt,
    editToken: review.editToken,
    deviceId: review.deviceId,
    deviceName: review.deviceName,
    deviceKind: review.deviceKind,
    requestedBy: null,
    prompt: review.prompt,
    outcome: review.outcome,
    screenCount: 1,
    noteCount: review.notes.length,
    openNotes: count('open'),
    resolvedNotes: 0,
    acceptedNotes: count('accepted'),
    needsUserNotes: 0,
    previewText: review.notes.find((note) => note.text.trim())?.text.trim() ?? null,
  };
}

function guarded(run: () => ToolOutput): ToolOutput {
  try {
    return run();
  } catch (error) {
    if (error instanceof ReviewFailure) return refused(error.message);
    throw error;
  }
}

function listDemoReviews(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  return guarded(() => {
    onlyKnownArguments('list_reviews', args);
    const openOnly = boolArg('list_reviews', args, 'open_only') ?? false;
    const limit = intArg('list_reviews', args, 'limit', 1, 100) ?? 20;
    choiceArg('list_reviews', args, 'format', ['text', 'json']);
    const reviews = reviewsOf(device)
      .filter((review) => !openOnly || review.notes.some((note) => note.status === 'open'))
      .slice(0, limit)
      .map(reviewSummary);
    return said(json({ reviews, pending: [] }));
  });
}

function getDemoReview(device: ToolDevice, args: Record<string, unknown>): ToolOutput {
  return guarded(() => {
    onlyKnownArguments('get_review', args);
    const id = nonEmptyArg('get_review', args, 'id');
    if (!id) throw new ReviewFailure('get_review: "id" is required.');
    boolArg('get_review', args, 'include_images');
    boolArg('get_review', args, 'raw_screens');
    boolArg('get_review', args, 'screens_only');
    choiceArg('get_review', args, 'format', ['text', 'json']);
    const list = reviewsOf(device);
    const latest = id.toLowerCase() === 'latest';
    const found = latest ? list[0] : list.find((review) => review.id === id);
    if (!found) throw new ReviewFailure(latest ? 'No saved reviews found.' : `Review "${id}" was not found.`);
    return said(json(reviewJson(found)));
  });
}

const validReviewId = (id: string) => id.length > 0 && id.length <= 64 && /^[A-Za-z0-9_-]+$/.test(id);

/** The live ids are unique: the next one is after the highest live number, as the Mac's store does. */
function nextReviewId(list: readonly DemoSavedReview[]): string {
  const highest = list.reduce((max, review) => {
    const match = /^r(\d+)$/.exec(review.id);
    return match ? Math.max(max, Number(match[1])) : max;
  }, 0);
  return `r${highest + 1}`;
}

function saveDemoReview(device: ToolDevice, args: Record<string, unknown>, now: number): ToolOutput {
  return guarded(() => {
    const tool = 'save_review';
    onlyKnownArguments(tool, args);
    const list = reviewsOf(device);
    const asked = (key: string) => typeof args[key] === 'string' && (args[key] as string).trim().length > 0;
    // A change to a saved review names the review and its version, as a paired browser must.
    if ((Object.hasOwn(args, 'review_id') || Object.hasOwn(args, 'note_status') || args.remove === true)
      && !(asked('review_id') && asked('edit_token'))) {
      throw new ReviewFailure('save_review: reopen the saved review to supply its review_id and edit_token.');
    }
    const reviewId = nonEmptyArg(tool, args, 'review_id');
    const editToken = stringArg(tool, args, 'edit_token');
    if (editToken !== undefined && (!editToken.trim() || !reviewId)) {
      throw invalid(tool, 'edit_token', 'a nonempty version with review_id');
    }
    const remove = boolArg(tool, args, 'remove') ?? false;
    const noteStatus = parseNoteStatus(args);
    const requestId = nonEmptyArg(tool, args, 'request_id');
    const prompt = nonEmptyArg(tool, args, 'prompt');
    const title = nonEmptyArg(tool, args, 'title');
    const notes = parseNotes(args);
    const requested = choiceArg(tool, args, 'outcome', ['submitted', 'approved', 'declined']);
    const outcome = requested ?? (notes.length === 0 && requestId ? 'approved' : 'submitted');
    const context = parseContext(args);
    choiceArg(tool, args, 'format', ['text', 'json']);
    const iso = new Date(now).toISOString();

    if (!reviewId) {
      if (remove || noteStatus) throw new ReviewFailure('save_review: reopen the saved review to supply its review_id and edit_token.');
      // The demo has no agent waiting on a review, so a request id never matches.
      if (requestId) throw new ReviewFailure('No matching pending review request.');
      const shared = context ?? DEFAULT_CONTEXT;
      const ui = uiRefs(device);
      const screenElements: DemoElement[] = shared.includeElements && outcome !== 'declined'
        ? ui.elements.map((element) => ({
          reference: element.ref,
          role: element.role,
          ...(element.label ? { label: element.label } : {}),
          ...(element.identifier ? { identifier: element.identifier } : {}),
          ...(element.value ? { value: element.value } : {}),
          enabled: element.enabled,
          frame: element.frame,
        }))
        : [];
      const screen = {
        title: title ?? 'Lakeside',
        bundleId: device.spec.bundleId,
        size: ui.screen,
        scale: device.spec.scale,
        elements: screenElements,
      };
      const record: DemoSavedReview = {
        id: nextReviewId(list),
        createdAt: iso,
        updatedAt: iso,
        editToken: nextDemoEditToken(device),
        deviceId: device.spec.id,
        deviceName: device.spec.name,
        deviceKind: device.spec.kind,
        prompt: prompt ?? null,
        outcome,
        context: shared,
        screen,
        notes: notes.map((note) => sharedNote(note, shared, screen)),
      };
      list.unshift(record);
      return said(json(reviewJson(record)));
    }

    if (!validReviewId(reviewId)) throw new ReviewFailure(`Invalid review id "${reviewId}".`);
    const index = list.findIndex((review) => review.id === reviewId);
    if (index < 0) throw new ReviewFailure(`Review "${reviewId}" was not found.`);
    const found = list[index];
    if (found.editToken !== editToken) {
      throw new ReviewFailure(`Review ${reviewId} changed. Open it again before editing it.`);
    }
    if (remove) {
      list.splice(index, 1);
      return said(`Deleted review ${reviewId}.`);
    }
    if (noteStatus) {
      const target = found.notes.find((note) => note.number === noteStatus.note);
      if (!target) throw new ReviewFailure(`Review ${reviewId} has no note #${noteStatus.note}.`);
      target.status = noteStatus.status;
      if (noteStatus.status === 'open' && noteStatus.comment) {
        target.text = target.text ? `${target.text}\nFollow-up: ${noteStatus.comment}` : noteStatus.comment;
      }
      found.updatedAt = iso;
      found.editToken = nextDemoEditToken(device);
      return said(json(reviewJson(found)));
    }

    // An edit can narrow what the review shares and never widen it.
    const wanted = context ?? found.context;
    const narrowed: DemoContext = {
      includeScreenshot: wanted.includeScreenshot && found.context.includeScreenshot,
      includeCrops: wanted.includeCrops && found.context.includeCrops,
      includeElements: wanted.includeElements && found.context.includeElements,
      includeNetwork: wanted.includeNetwork && found.context.includeNetwork,
      includeLogs: wanted.includeLogs && found.context.includeLogs,
    };
    // With only crops shared, moving a mark could reveal more of the private screen.
    if (!found.context.includeScreenshot && narrowed.includeCrops) {
      for (const note of notes) {
        if (!note.shapes.length && !note.elements.length) continue;
        const kept = found.notes.some((saved) => saved.number === note.number
          && saved.screenIndex === note.screenIndex
          && JSON.stringify(saved.shapes) === JSON.stringify(note.shapes)
          && (!narrowed.includeElements
            || JSON.stringify(saved.elements.map((e) => e.frame)) === JSON.stringify(note.elements.map((e) => e.frame))));
        if (!kept) throw new ReviewFailure('To change crop regions on a private screenshot, edit the review on the Mac.');
      }
    }
    list[index] = {
      ...found,
      updatedAt: iso,
      editToken: nextDemoEditToken(device),
      prompt: prompt ?? found.prompt,
      outcome,
      context: narrowed,
      notes: notes.map((note) => sharedNote(note, narrowed, found.screen)),
    };
    return said(json(reviewJson(list[index])));
  });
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
