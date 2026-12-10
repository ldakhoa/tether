// Pure helpers for the debugging panel beside the mirror: the element tree, the apps and recent
// logs and reports of the device shown, read with the tools Tether offers a paired browser
// (`listTools`, `callTool`). Checked under Node without a browser; rendered by ToolsPanel.tsx.

import type {
  AccessibilityAuditElement,
  AccessibilityAuditIssue,
  AccessibilityAuditReport,
  AccessibilitySeverity,
  ElementTree,
  Point,
  Rect,
  RemoteResult,
  RemoteTool,
  Size,
  TreeElement,
} from '../types.ts';

/** The first protocol version that carries tool calls. */
export const TOOLS_PROTOCOL_VERSION = 2;
/** How often the inspector asks for logs while Follow is on. */
export const LOG_POLL_MS = 3000;
/** How far back the Logs tab reads, and how many lines it keeps. */
export const LOG_SECONDS = 300;
export const LOG_LIMIT = 500;

export interface InspectorTab {
  id: string;
  title: string;
  icon: string;
  tool: string;
}

/** The tabs, each with its Mac-style icon and the tool it needs. */
export const TABS: readonly InspectorTab[] = [
  { id: 'settings', title: 'Device Settings', icon: 'sliders', tool: 'get_device_settings' },
  { id: 'elements', title: 'Elements', icon: 'scope', tool: 'describe_ui' },
  { id: 'apps', title: 'Apps', icon: 'apps', tool: 'list_apps' },
  { id: 'logs', title: 'Reports', icon: 'document', tool: 'read_logs' },
  { id: 'actions', title: 'App Actions', icon: 'bolt', tool: 'send_push_notification' },
  { id: 'webviews', title: 'Web Views', icon: 'globe', tool: 'list_webviews' },
  { id: 'accessibility', title: 'Accessibility', icon: 'accessibility', tool: 'accessibility_audit' },
  { id: 'network', title: 'Network', icon: 'network', tool: 'network_requests' },
];

export interface DiagnosticReportSummary {
  id: string;
  name: string;
  kind?: string;
  process?: string;
  bundleId?: string;
  modified?: string;
}

export interface DiagnosticReportBody {
  summary: string;
  original: string | null;
  originalTruncated: boolean;
}

export interface InstalledAppEntry {
  name: string;
  bundleId: string;
  version?: string;
  system?: boolean;
  developer?: boolean;
  removable?: boolean;
  running: boolean;
}

export type LogEntry =
  | { note: true; text: string; time?: undefined; level?: undefined; process?: undefined; pid?: undefined; subsystem?: undefined; message?: undefined }
  | { note?: undefined; time: string; level: string; process: string; pid: number | undefined; subsystem: string | undefined; message: string; text: string };

export function canReadReports(names: ReadonlySet<string>): boolean {
  return names.has('list_crash_reports') && names.has('read_crash_report');
}

export function canRunAppActions(names: ReadonlySet<string>): boolean {
  return names.has('send_push_notification') || names.has('set_app_permission') || names.has('list_app_permissions');
}

export interface PushPayloadFields {
  title?: string;
  body?: string;
  badge?: string | number;
  sound?: string;
}

/** Builds a simulator APNs payload object from quick-form fields. */
export function buildPushPayload({ title = '', body = '', badge = '', sound = '' }: PushPayloadFields = {}): Record<string, unknown> {
  const aps: Record<string, unknown> = {};
  const trimmedTitle = String(title).trim();
  const trimmedBody = String(body).trim();
  if (trimmedTitle || trimmedBody) {
    const alert: Record<string, string> = {};
    if (trimmedTitle) alert.title = trimmedTitle;
    if (trimmedBody) alert.body = trimmedBody;
    aps.alert = alert;
  }
  const trimmedBadge = String(badge).trim();
  if (trimmedBadge !== '') {
    const count = Number(trimmedBadge);
    if (!Number.isInteger(count) || count < 0) {
      throw new Error('Badge must be a non-negative whole number.');
    }
    aps.badge = count;
  }
  const trimmedSound = String(sound).trim();
  if (trimmedSound) aps.sound = trimmedSound;
  if (Object.keys(aps).length === 0) {
    throw new Error('Enter a title, body, badge or sound for the notification.');
  }
  return { aps };
}

export interface StatusBarFields {
  clean?: boolean;
  time?: string;
  dataNetwork?: string;
  wifiBars?: string | number;
  cellularBars?: string | number;
  operatorName?: string;
  batteryLevel?: string | number;
  batteryState?: string;
}

/** Builds a `set_status_bar` argument object from non-empty form fields. */
export function buildStatusBarArgs({
  clean = false,
  time = '',
  dataNetwork = '',
  wifiBars = '',
  cellularBars = '',
  operatorName = '',
  batteryLevel = '',
  batteryState = '',
}: StatusBarFields = {}): Record<string, unknown> {
  const args: Record<string, unknown> = {};
  if (clean) args.clean = true;
  const trimmedTime = String(time).trim();
  if (trimmedTime) args.time = trimmedTime;
  if (dataNetwork) args.data_network = dataNetwork;
  if (wifiBars !== '') args.wifi_bars = Number(wifiBars);
  if (cellularBars !== '') args.cellular_bars = Number(cellularBars);
  const trimmedOperator = String(operatorName).trim();
  if (trimmedOperator) args.operator_name = trimmedOperator;
  if (batteryLevel !== '') args.battery_level = Number(batteryLevel);
  if (batteryState) args.battery_state = batteryState;
  return args;
}

/** Formats an elapsed recording duration in seconds as `MM:SS`. */
export function formatDuration(totalSeconds: number): string {
  const safe = Math.max(0, Math.floor(Number(totalSeconds) || 0));
  const minutes = Math.floor(safe / 60);
  const seconds = safe % 60;
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

/** The tabs a host that offers `tools` can fill. */
export function availableTabs(tools: readonly Pick<RemoteTool, 'name'>[] | undefined): string[] {
  const names = new Set((tools ?? []).map((tool) => tool.name));
  return TABS.filter((tab) => (
    names.has(tab.tool)
    || (tab.id === 'logs' && canReadReports(names))
    || (tab.id === 'actions' && canRunAppActions(names))
    // Also shown by a Tether host that leaves network capture out (turned off on the Mac, or a
    // host without a capture proxy), so the tab can say why.
    || (tab.id === 'network' && names.has('describe_ui'))
  )).map((tab) => tab.id);
}

/** The `callTool` message for a call, with its arguments as a JSON object. */
export function callToolMessage(
  requestId: number,
  deviceId: string,
  tool: string,
  args: Record<string, unknown> = {},
): { type: 'callTool'; requestId: number; deviceId: string; tool: string; argumentsJson: string } {
  return { type: 'callTool', requestId, deviceId, tool, argumentsJson: JSON.stringify(args) };
}

/** The text of a tool reply, or an Error with what the tool or Tether said. */
export function replyText(result: RemoteResult | null | undefined, what: string): string {
  if (!result || result.type !== 'tool') throw new Error(`Tether sent no ${what}.`);
  if (result.isError) throw new Error(result.text.trim() || `No ${what}.`);
  return result.text;
}

/** Reads a tool's JSON, saying plainly when it was cut short or is not JSON. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function parseJSON<T = any>(result: RemoteResult | null | undefined, what: string): T {
  const text = replyText(result, what);
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new Error(result?.type === 'tool' && result.truncated
      ? `The ${what} is larger than the page can show.`
      : `Tether sent ${what} the page cannot read.`);
  }
}

/** Reads `accessibility_audit` with `format: "json"`. */
export function parseAuditReport(result: RemoteResult): AccessibilityAuditReport {
  const data = parseJSON<Record<string, unknown>>(result, 'accessibility audit');
  if (!data || typeof data !== 'object' || !Array.isArray(data.issues)) {
    throw new Error('Tether sent an accessibility audit the page cannot read.');
  }
  const parseFrame = (raw: unknown): Rect => {
    const obj = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
    return {
      x: Number(obj.x) || 0,
      y: Number(obj.y) || 0,
      width: Number(obj.width) || 0,
      height: Number(obj.height) || 0,
    };
  };
  const issues: AccessibilityAuditIssue[] = [];
  for (const item of data.issues) {
    if (!item || typeof item !== 'object') continue;
    const raw = item as Record<string, unknown>;
    const severity: AccessibilitySeverity =
      raw.severity === 'error' || raw.severity === 'warning' || raw.severity === 'notice'
        ? raw.severity
        : 'notice';
    const elements: AccessibilityAuditElement[] = Array.isArray(raw.elements)
      ? raw.elements
        .filter((el): el is Record<string, unknown> => Boolean(el && typeof el === 'object'))
        .map((el) => ({
          role: typeof el.role === 'string' ? el.role : 'Element',
          label: typeof el.label === 'string' ? el.label : null,
          identifier: typeof el.identifier === 'string' ? el.identifier : null,
          frame: parseFrame(el.frame),
        }))
      : [];
    issues.push({
      id: typeof raw.id === 'string' ? raw.id : `issue-${issues.length + 1}`,
      check: typeof raw.check === 'string' ? raw.check : 'check',
      severity,
      title: typeof raw.title === 'string' ? raw.title : '',
      why: typeof raw.why === 'string' ? raw.why : '',
      fix: typeof raw.fix === 'string' ? raw.fix : '',
      detail: typeof raw.detail === 'string' ? raw.detail : null,
      estimated: raw.estimated === true,
      elements,
    });
  }
  const rawScreen = data.screen && typeof data.screen === 'object'
    ? data.screen as Record<string, unknown>
    : null;
  const screen: Size | null = rawScreen && Number(rawScreen.width) > 0 && Number(rawScreen.height) > 0
    ? { width: Number(rawScreen.width), height: Number(rawScreen.height) }
    : null;
  const notes = Array.isArray(data.notes)
    ? data.notes.filter((note): note is string => typeof note === 'string')
    : [];
  return {
    screen,
    elementsChecked: Number(data.elementsChecked) || 0,
    contrastChecked: Number(data.contrastChecked) || 0,
    issues,
    notes,
    text: typeof data.text === 'string' ? data.text : '',
  };
}

/** Reads a list of reports, whose IDs are used as returned by the device. */
export function parseReports(result: RemoteResult): DiagnosticReportSummary[] {
  const data = parseJSON<{ reports?: unknown }>(result, 'report list');
  if (!Array.isArray(data?.reports)) throw new Error('Tether sent a report list the page cannot read.');
  return data.reports.filter((report): report is DiagnosticReportSummary =>
    Boolean(report && typeof report === 'object' && typeof (report as DiagnosticReportSummary).id === 'string'
      && (report as DiagnosticReportSummary).id && typeof (report as DiagnosticReportSummary).name === 'string'));
}

export function parseReport(result: RemoteResult): DiagnosticReportBody {
  const data = parseJSON<Record<string, unknown>>(result, 'report');
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    throw new Error('Tether sent a report the page cannot read.');
  }
  return {
    summary: typeof data.summary === 'string' ? data.summary : '',
    original: typeof data.original === 'string' ? data.original : null,
    originalTruncated: data.originalTruncated === true,
  };
}

export function filterReports(reports: DiagnosticReportSummary[], query: string): DiagnosticReportSummary[] {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return reports;
  return reports.filter(({ name, process, bundleId }) => {
    const row = [name, process, bundleId].join(' ').toLowerCase();
    return words.every((word) => row.includes(word));
  });
}

/**
 * `describe_ui` with `format: "json"`: `{ screen: { width, height }, root, omitted }`.
 */
export function parseTree(result: RemoteResult): ElementTree {
  const tree = parseJSON<{ screen?: Size; root?: TreeElement; omitted?: number }>(result, 'element tree');
  if (!tree || typeof tree !== 'object' || !tree.root || !tree.screen) {
    throw new Error('Tether sent an element tree the page cannot read.');
  }
  const mark = (element: TreeElement, path: string): void => {
    element.path = path;
    element.children = Array.isArray(element.children) ? element.children : [];
    element.children.forEach((child, index) => mark(child, `${path}.${index}`));
  };
  mark(tree.root, '0');
  return { screen: tree.screen, root: tree.root, omitted: Number(tree.omitted) || 0 };
}

/** The tree in reading order, each element with its depth, for the outline. */
export function flattenTree(root: TreeElement | null | undefined): Array<{ element: TreeElement; depth: number }> {
  const rows: Array<{ element: TreeElement; depth: number }> = [];
  const visit = (element: TreeElement, depth: number): void => {
    rows.push({ element, depth });
    for (const child of element.children ?? []) visit(child, depth + 1);
  };
  if (root) visit(root, 0);
  return rows;
}

/** The element at `path`, or null. */
export function elementAt(root: TreeElement | null | undefined, path: string | null | undefined): TreeElement | null {
  if (!root || !path) return null;
  const steps = path.split('.').map(Number);
  if (steps.shift() !== 0) return null;
  let element: TreeElement | undefined = root;
  for (const step of steps) {
    element = element.children?.[step];
    if (!element) return null;
  }
  return element;
}

function contains(frame: Rect | undefined, x: number, y: number): boolean {
  return Boolean(frame && frame.width > 0 && frame.height > 0
    && x >= frame.x && y >= frame.y && x < frame.x + frame.width && y < frame.y + frame.height);
}

/**
 * The deepest element whose frame holds the point (screen points), preferring a later sibling.
 * A blank sheet over the whole screen, such as the keyboard adds, gives way to what is under it.
 */
export function deepestAt(root: TreeElement | null | undefined, x: number, y: number): TreeElement | null {
  if (!root || !contains(root.frame, x, y)) return null;
  let found: TreeElement = root;
  const visit = (element: TreeElement): void => {
    const children = element.children ?? [];
    let sheet: TreeElement | null = null;
    for (let index = children.length - 1; index >= 0; index -= 1) {
      const child = children[index];
      if (contains(child.frame, x, y)) {
        if (!child.children?.length && !child.label && !child.identifier
          && child.frame!.width >= root.frame!.width && child.frame!.height >= root.frame!.height) {
          sheet ??= child;
          continue;
        }
        found = child;
        visit(child);
        return;
      }
      if (!((child.frame?.width ?? 0) > 0 && (child.frame?.height ?? 0) > 0) && child.children?.length) {
        const before = found;
        visit(child);
        if (found !== before) return;
      }
    }
    if (sheet) found = sheet;
  };
  visit(root);
  return found;
}

// MARK: Geometry

/** Turns a rectangle in a `width` × `height` box a quarter turn clockwise, `turns` times. */
export function turnRect(rect: Rect, width: number, height: number, turns: number): { rect: Rect; width: number; height: number } {
  let { x, y, width: w, height: h } = rect;
  let boxWidth = width;
  let boxHeight = height;
  for (let turn = 0; turn < turns; turn += 1) {
    [x, y, w, h] = [boxHeight - y - h, x, h, w];
    [boxWidth, boxHeight] = [boxHeight, boxWidth];
  }
  return { rect: { x, y, width: w, height: h }, width: boxWidth, height: boxHeight };
}

/** The quarter turns that take the tree's space to the picture's: 0, or the picture's `turns`. */
export function treeTurns(treeScreen: Size, picture: Size, turns = 0): number {
  const quarter = ((turns % 4) + 4) % 4;
  if (quarter % 2 === 0) return 0;
  const treeWide = treeScreen.width > treeScreen.height;
  const pictureWide = picture.width > picture.height;
  return treeWide === pictureWide ? 0 : quarter;
}

/**
 * Where an element's `frame` (tree points) is drawn in the stage: `{ x, y, width, height }` in
 * CSS pixels, over the picture at `picture` (`mirror.frame`).
 */
export function elementRect(frame: Rect, treeScreen: Size, picture: Rect, turns = 0): Rect {
  const turn = treeTurns(treeScreen, picture, turns);
  const turned = turnRect(frame, treeScreen.width, treeScreen.height, turn);
  const sx = picture.width / turned.width;
  const sy = picture.height / turned.height;
  return {
    x: picture.x + turned.rect.x * sx,
    y: picture.y + turned.rect.y * sy,
    width: turned.rect.width * sx,
    height: turned.rect.height * sy,
  };
}

/** A point in the stage (CSS pixels) as tree points, or null beside the picture. */
export function treePoint(x: number, y: number, treeScreen: Size, picture: Rect | null | undefined, turns = 0): Point | null {
  if (!picture?.width || !picture?.height) return null;
  const px = (x - picture.x) / picture.width;
  const py = (y - picture.y) / picture.height;
  if (px < 0 || py < 0 || px >= 1 || py >= 1) return null;
  const turn = treeTurns(treeScreen, picture, turns);
  const turned = turnRect({ x: 0, y: 0, width: 0, height: 0 }, treeScreen.width, treeScreen.height, turn);
  const point: Rect = { x: px * turned.width, y: py * turned.height, width: 0, height: 0 };
  const back = turnRect(point, turned.width, turned.height, (4 - turn) % 4);
  return { x: back.rect.x, y: back.rect.y };
}

/** One outline row's text: the role, then the label or identifier, e.g. `Button “Sign In”`. */
export function elementTitle(element: TreeElement): string {
  const name = element.label || element.identifier || element.value;
  return name ? `${element.role ?? ''} “${clip(name, 60)}”` : (element.role ?? '');
}

/** The selected element's rows for the details list, only those it has. */
export function elementDetails(element: TreeElement): Array<[string, string]> {
  const round = (value: number) => Math.round(Number(value) * 10) / 10;
  const rows: Array<[string, string]> = [['Type', element.role ?? '']];
  if (element.label) rows.push(['Label', element.label]);
  if (element.identifier) rows.push(['Identifier', element.identifier]);
  if (element.value) rows.push(['Value', element.value]);
  if (element.hint) rows.push(['Hint', element.hint]);
  const f = element.frame;
  if (f) rows.push(['Frame', `${round(f.x)}, ${round(f.y)}, ${round(f.width)} × ${round(f.height)}`]);
  if (element.enabled === false) rows.push(['Enabled', 'No']);
  if (element.traits?.length) rows.push(['Traits', element.traits.join(', ')]);
  return rows;
}

/** `list_apps` with `format: "json"`, user apps first, then by name. */
export function parseApps(result: RemoteResult): InstalledAppEntry[] {
  const parsed = parseJSON<{ apps?: unknown }>(result, 'app list');
  if (!Array.isArray(parsed?.apps)) throw new Error('Tether sent an app list the page cannot read.');
  return parsed.apps
    .filter((app): app is InstalledAppEntry => Boolean(app && typeof app === 'object' && typeof (app as InstalledAppEntry).bundleId === 'string'))
    .sort((a, b) => Number(Boolean(a.system)) - Number(Boolean(b.system))
      || String(a.name).localeCompare(String(b.name)));
}

const LOG_LINE = /^(\d{4}-\d\d-\d\dT[\d:.]+Z?) (\w+) (\S+?)(?:\[(\d+)\])?(?: \(([^)]*)\))? (.*)$/s;

/**
 * One line of `read_logs`.
 */
export function parseLogLine(text: string): LogEntry {
  const match = LOG_LINE.exec(text);
  if (!match) return { note: true, text };
  const [, time, level, process, pid, subsystem, message] = match;
  return { time, level, process, pid: pid ? Number(pid) : undefined, subsystem, message, text };
}

/** The lines of a `read_logs` reply. */
export function parseLogs(result: RemoteResult): LogEntry[] {
  const text = replyText(result, 'log');
  if (/^No log lines match/.test(text.trim())) return [];
  return text.split('\n').filter((line) => line.trim()).map(parseLogLine);
}

/** The lines containing every word of `query`. */
export function filterLogs(lines: LogEntry[], query: string): LogEntry[] {
  const words = String(query ?? '').toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return lines;
  return lines.filter((line) => {
    const text = line.text.toLowerCase();
    return words.every((word) => text.includes(word));
  });
}

/** "10:42:07.123" from a log time, in the page's time zone. */
export function shortTime(time: string): string {
  const date = new Date(time);
  if (Number.isNaN(date.getTime())) return time;
  const pad = (value: number, size = 2) => String(value).padStart(size, '0');
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.`
    + pad(date.getMilliseconds(), 3);
}

function clip(text: string, length: number): string {
  const value = String(text);
  return value.length > length ? `${value.slice(0, length - 1)}…` : value;
}
