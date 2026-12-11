// The browser's view inspector without the DOM: reading the `lookin_` tools' JSON (or, for an
// app without LookinServer, the screen's accessibility elements), the outline, the planes the
// exploded canvas stacks the views on, the camera that projects them, and which views' images
// to ask for. It follows the Mac's View Inspector (Packages/TetherViewInspector): ViewSnapshot,
// ViewLevels, CanvasProjection and LookinAttributeFormatter. Checked under Node by
// Tests/Web/web-view-inspector.test.ts; drawn by components/ViewInspector.tsx.

import type { ElementTree, Point, Rect, RemoteResult, Size, TreeElement } from '../types.ts';

// MARK: The tools' JSON

/** The tools that read an app's views; `describe_ui` stands in without them. */
export const VIEW_TOOLS = ['lookin_status', 'lookin_hierarchy'] as const;

/** Whether the page can inspect anything: an app's views, or the screen's accessibility elements. */
export function canInspectViews(tools: ReadonlySet<string>): boolean {
  return VIEW_TOOLS.every((name) => tools.has(name)) || tools.has('describe_ui');
}

/** One app `lookin_status` lists. */
export interface LookinStatusApp {
  name: string | null;
  bundleId: string | null;
  displayName: string;
  serverVersion: string | null;
  protocolVersion: number;
  supported: boolean;
  inBackground: boolean;
  foreground: boolean;
  screen: Size | null;
}

export interface LookinStatus {
  device: string;
  foreground: string | null;
  apps: LookinStatusApp[];
  /** What an app needs before it can be inspected. */
  setup: string;
}

/** One view as `lookin_hierarchy` with `format: "json"` writes it. */
export interface LookinView {
  id: number;
  layer?: number;
  parent: number | null;
  class: string;
  classChain: string[];
  frame: Rect;
  bounds: Rect;
  screen: Rect;
  depth: number;
  hidden: boolean;
  alpha: number;
  effectivelyHidden: boolean;
  keyWindow?: boolean;
  viewController?: string;
  title?: string;
  secure?: boolean;
  text?: string;
  placeholder?: string;
  identifier?: string;
  label?: string;
  ivars?: string[];
  role?: string;
  backgroundAlpha?: number;
  canDraw: boolean;
}

export interface LookinHierarchy {
  app: { name: string | null; bundleId: string | null };
  device: string;
  screen: Size;
  views: LookinView[];
  total: number;
  omitted: number;
  hiddenLeftOut: number;
}

export type LookinValue =
  | { type: 'none' }
  | { type: 'secure' }
  | { type: 'bool'; value: boolean }
  | { type: 'integer'; value: number }
  | { type: 'number'; value: number }
  | { type: 'text'; value: string }
  | { type: 'color'; red: number; green: number; blue: number; alpha: number; hex: string }
  | { type: 'rect'; x: number; y: number; width: number; height: number }
  | { type: 'point'; x: number; y: number }
  | { type: 'size'; width: number; height: number }
  | { type: 'insets'; top: number; left: number; bottom: number; right: number }
  | { type: 'description'; value: string; full?: string };

export interface LookinAttributeJSON {
  id: string;
  title?: string;
  name?: string;
  type: number;
  value: LookinValue;
  display: string;
}

export interface LookinAttributesJSON {
  view: LookinView;
  groups: Array<{ id: string; title: string; attributes: LookinAttributeJSON[] }>;
  settable: string[];
}

/** The JSON at the start of a tool's text: the host adds a line after it when it cuts a reply. */
export function toolJSON<T>(result: RemoteResult | null | undefined, what: string): T {
  if (!result || result.type !== 'tool') throw new Error(`Tether sent no ${what}.`);
  if (result.isError) throw new Error(result.text.trim() || `No ${what}.`);
  const first = result.text.split('\n', 1)[0];
  try {
    return JSON.parse(first) as T;
  } catch {
    throw new Error(result.truncated
      ? `The ${what} is larger than the page can show.`
      : `Tether sent ${what} the page cannot read.`);
  }
}

export function parseLookinStatus(result: RemoteResult): LookinStatus {
  const status = toolJSON<Partial<LookinStatus>>(result, 'list of apps to inspect');
  if (!status || !Array.isArray(status.apps)) throw new Error('Tether sent a list of apps the page cannot read.');
  return {
    device: String(status.device ?? ''),
    foreground: status.foreground ?? null,
    apps: status.apps,
    setup: String(status.setup ?? ''),
  };
}

/** The apps worth offering, the one in front first, then by name. */
export function inspectableApps(status: LookinStatus): LookinStatusApp[] {
  return status.apps
    .filter((app) => app.supported)
    .sort((a, b) => (Number(b.foreground) - Number(a.foreground))
      || (Number(a.inBackground) - Number(b.inBackground))
      || appTitle(a).localeCompare(appTitle(b)));
}

export function appTitle(app: Pick<LookinStatusApp, 'name' | 'bundleId'>): string {
  return app.name || app.bundleId || 'App';
}

/** The app to inspect: `wanted` if it is still there, else the one in front, else the only one. */
export function chooseApp(apps: LookinStatusApp[], wanted: string | null): LookinStatusApp | null {
  const usable = apps.filter((app) => app.supported);
  return usable.find((app) => app.bundleId === wanted && wanted !== null)
    ?? usable.find((app) => app.foreground)
    ?? (usable.length === 1 ? usable[0] : null)
    ?? usable.find((app) => !app.inBackground)
    ?? null;
}

// MARK: Snapshots

export type NodeKind =
  | 'window' | 'view' | 'controllerView' | 'label' | 'button' | 'image' | 'textField' | 'textView'
  | 'scrollView' | 'collection' | 'stack' | 'control' | 'toggle' | 'navigationBar' | 'tabBar'
  | 'visualEffect' | 'layer';

/** One view (or element) of a snapshot, placed on the screen and in the stack. */
export interface InspectorNode {
  /** `#42` for a view, an index path such as `0.1.2` for an element. */
  id: string;
  /** The id the `lookin_` tools take; null for an element. */
  viewId: number | null;
  parentId: string | null;
  childIds: string[];
  className: string;
  /** The outline's second line: a title, text, view controller, ivar or role. */
  subtitle: string | null;
  kind: NodeKind;
  /** On the screen, in points. */
  frame: Rect;
  /** The part the screen shows; the frame when it has no area. */
  visibleFrame: Rect;
  depth: number;
  drawOrder: number;
  /** The plane of the exploded stack (see `assignLevels`). */
  level: number;
  /** Its own hidden flag. */
  ownHidden: boolean;
  alpha: number;
  /** Not drawn by the app: hidden, transparent, inside such a view, or off the screen. */
  hidden: boolean;
  /** Has an area but lies wholly off the screen. */
  clipped: boolean;
  /** Likely draws something itself rather than only holding other nodes. */
  drawsContent: boolean;
  /** LookinServer can render an image of it. */
  canDraw: boolean;
  viewController: string | null;
  /** For an element: the part of the screenshot it shows, `whole` for all of it, else null. */
  crop: Rect | 'whole' | null;
  view?: LookinView;
  element?: TreeElement;
}

export interface InspectorSnapshot {
  /** `views` from LookinServer, `elements` from the accessibility tree. */
  content: 'views' | 'elements';
  appName: string;
  bundleId: string | null;
  deviceName: string;
  screen: Size;
  /** In draw order: parents before children, back to front. */
  nodes: InspectorNode[];
  byId: Map<string, InspectorNode>;
  rootIds: string[];
  maxLevel: number;
  omitted: number;
}

const UIKIT_KINDS: Array<[string, NodeKind]> = [
  ['UIWindow', 'window'], ['UILabel', 'label'], ['UIButton', 'button'], ['UIImageView', 'image'],
  ['UITextField', 'textField'], ['UITextView', 'textView'], ['UISwitch', 'toggle'],
  ['UINavigationBar', 'navigationBar'], ['UITabBar', 'tabBar'], ['UIToolbar', 'tabBar'],
  ['UICollectionView', 'collection'], ['UITableView', 'collection'], ['UIScrollView', 'scrollView'],
  ['UIStackView', 'stack'], ['UIVisualEffectView', 'visualEffect'], ['UIControl', 'control'],
];

/** The kind of a UIKit class from its class chain (nearest first), as the Mac names it. */
export function kindOf(classChain: readonly string[], viewController?: string | null): NodeKind {
  let kind: NodeKind | null = null;
  for (const name of classChain) {
    const found = UIKIT_KINDS.find(([className]) => className === name);
    if (found) {
      kind = found[1];
      break;
    }
  }
  if (!kind) {
    if (classChain.includes('UIView')) kind = 'view';
    else if (classChain[0]?.endsWith('Layer')) kind = 'layer';
    else kind = 'view';
  }
  return kind === 'view' && viewController ? 'controllerView' : kind;
}

/**
 * Whether a node draws something itself: a background, text, or any kind other than a plain
 * container. A container that draws without a background is taken for one that does not, which
 * only keeps it on the level of what is under it.
 */
export function likelyDrawsContent(kind: NodeKind, className: string, backgroundAlpha: number | null | undefined, hasText: boolean): boolean {
  if (backgroundAlpha != null && backgroundAlpha > 0.01) return true;
  if (hasText) return true;
  switch (kind) {
    case 'view': case 'controllerView': case 'window': case 'stack': case 'scrollView': case 'collection':
      return false;
    case 'layer':
      return !['CALayer', 'CATransformLayer', '_UIMultiLayer'].includes(className);
    default:
      return true;
  }
}

/** The outline's second line: what the app titled it, its text, its view controller, or how its owner holds it. */
export function subtitleOf(view: LookinView): string | null {
  if (view.title) return view.title;
  if (view.text) return view.text.replace(/\n/g, ' ');
  if (view.viewController) return view.viewController;
  const ivar = view.ivars?.[0];
  if (ivar) return ivar.split('.').pop() || ivar;
  return view.role ?? null;
}

export interface LevelItem {
  /** The parent's index; null for a root. */
  parent: number | null;
  frame: Rect;
  isVisible: boolean;
  drawsContent: boolean;
}

/** Whether two rectangles share some area; touching edges do not. */
export function overlaps(a: Rect, b: Rect): boolean {
  return a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;
}

/**
 * Each item's plane, for items in draw order (the Mac's ViewLevels). A node starts at its
 * parent's level, one above when the parent draws something; a drawing node then goes above
 * every earlier visible drawing node it overlaps. Containers that draw nothing cost no level.
 */
export function assignLevels(items: readonly LevelItem[]): number[] {
  const levels = new Array<number>(items.length).fill(0);
  const placed: Array<{ frame: Rect; level: number }> = [];
  items.forEach((item, index) => {
    let level = 0;
    if (item.parent !== null && item.parent < index) {
      level = levels[item.parent] + (items[item.parent].drawsContent ? 1 : 0);
    }
    if (item.drawsContent) {
      for (const earlier of placed) {
        if (earlier.level >= level && overlaps(earlier.frame, item.frame)) level = earlier.level + 1;
      }
      if (item.isVisible) placed.push({ frame: item.frame, level });
    }
    levels[index] = level;
  });
  return levels;
}

function intersection(a: Rect, b: Rect): Rect | null {
  const x = Math.max(a.x, b.x);
  const y = Math.max(a.y, b.y);
  const right = Math.min(a.x + a.width, b.x + b.width);
  const bottom = Math.min(a.y + a.height, b.y + b.height);
  if (right <= x || bottom <= y) return null;
  return { x, y, width: right - x, height: bottom - y };
}

/** Clips, levels and indexes nodes given in draw order with their screen frames. */
function finish(nodes: InspectorNode[], screen: Size): { byId: Map<string, InspectorNode>; rootIds: string[]; maxLevel: number } {
  const byId = new Map<string, InspectorNode>();
  const screenRect = { x: 0, y: 0, width: screen.width, height: screen.height };
  const rootIds: string[] = [];
  nodes.forEach((node, index) => {
    node.drawOrder = index;
    byId.set(node.id, node);
    const hasArea = node.frame.width > 0 && node.frame.height > 0;
    const visible = intersection(node.frame, screenRect);
    if (!node.clipped) node.clipped = hasArea && !visible;
    node.visibleFrame = hasArea ? (visible ?? { x: node.frame.x, y: node.frame.y, width: 0, height: 0 }) : node.frame;
  });
  for (const node of nodes) {
    const parent = node.parentId ? byId.get(node.parentId) : undefined;
    if (parent) {
      parent.childIds.push(node.id);
      node.depth = parent.depth + 1;
      if (parent.hidden) node.hidden = true;
    } else {
      node.parentId = null;
      node.depth = 0;
      rootIds.push(node.id);
    }
  }
  const indexOf = new Map(nodes.map((node, index) => [node.id, index]));
  const levels = assignLevels(nodes.map((node) => ({
    parent: node.parentId ? indexOf.get(node.parentId) ?? null : null,
    frame: node.visibleFrame,
    isVisible: !node.hidden && !node.clipped,
    drawsContent: node.drawsContent,
  })));
  let maxLevel = 0;
  nodes.forEach((node, index) => {
    node.level = levels[index];
    maxLevel = Math.max(maxLevel, node.level);
  });
  return { byId, rootIds, maxLevel };
}

/** `lookin_hierarchy` with `format: "json"`, as a snapshot. */
export function parseHierarchy(result: RemoteResult): InspectorSnapshot {
  const data = toolJSON<LookinHierarchy>(result, 'view hierarchy');
  if (!data || !Array.isArray(data.views) || !data.screen) throw new Error('Tether sent a view hierarchy the page cannot read.');
  return snapshotFromHierarchy(data);
}

export function snapshotFromHierarchy(data: LookinHierarchy): InspectorSnapshot {
  const screen = data.screen.width > 0 && data.screen.height > 0 ? data.screen : { width: 390, height: 844 };
  const nodes = data.views.map((view): InspectorNode => {
    const kind = kindOf(view.classChain ?? [view.class], view.viewController);
    const hasText = Boolean(view.text);
    return {
      id: `#${view.id}`,
      viewId: view.id,
      parentId: view.parent == null ? null : `#${view.parent}`,
      childIds: [],
      className: view.class,
      subtitle: subtitleOf(view),
      kind,
      frame: view.screen,
      visibleFrame: view.screen,
      depth: 0,
      drawOrder: 0,
      level: 0,
      ownHidden: view.hidden,
      alpha: view.alpha,
      hidden: view.hidden || view.alpha <= 0.01 || view.effectivelyHidden,
      clipped: false,
      drawsContent: likelyDrawsContent(kind, view.class, view.backgroundAlpha, hasText),
      canDraw: view.canDraw !== false,
      viewController: view.viewController ?? null,
      crop: null,
      view,
    };
  });
  const { byId, rootIds, maxLevel } = finish(nodes, screen);
  return {
    content: 'views',
    appName: data.app?.name || data.app?.bundleId || 'App',
    bundleId: data.app?.bundleId ?? null,
    deviceName: data.device ?? '',
    screen,
    nodes,
    byId,
    rootIds,
    maxLevel,
    omitted: Number(data.omitted) || 0,
  };
}

/** The kind for an accessibility role. */
export function kindOfRole(role: string): NodeKind {
  const name = role.startsWith('AX') ? role.slice(2) : role;
  switch (name) {
    case 'Application': case 'Window': case 'Sheet': case 'Dialog': return 'window';
    case 'Button': case 'Link': case 'PopUpButton': case 'MenuButton': case 'MenuItem': case 'Key': return 'button';
    case 'StaticText': case 'Heading': case 'Text': return 'label';
    case 'Image': case 'Icon': return 'image';
    case 'TextField': case 'SecureTextField': case 'SearchField': case 'ComboBox': return 'textField';
    case 'TextArea': case 'TextView': case 'WebArea': case 'WebView': return 'textView';
    case 'ScrollArea': case 'ScrollView': case 'ScrollBar': return 'scrollView';
    case 'Table': case 'List': case 'Outline': case 'Grid': case 'CollectionView': case 'Cell': case 'Row': return 'collection';
    case 'CheckBox': case 'Switch': case 'Toggle': case 'RadioButton': return 'toggle';
    case 'Slider': case 'ProgressIndicator': case 'Stepper': case 'Incrementor': case 'ValueIndicator':
    case 'PageIndicator': case 'SegmentedControl':
      return 'control';
    case 'TabGroup': case 'TabBar': case 'Toolbar': return 'tabBar';
    case 'NavigationBar': return 'navigationBar';
    default: return 'view';
  }
}

function nonEmpty(text: string | null | undefined): string | null {
  const trimmed = text?.trim();
  return trimmed ? trimmed : null;
}

/**
 * The screen's accessibility elements as a snapshot, for an app LookinServer cannot read: the
 * application element carries the whole screenshot and each element without children the
 * screenshot cut to its frame; containers are outlines. Elements off the screen are hidden.
 */
export function elementsSnapshot(tree: ElementTree, deviceName: string, appName: string | null): InspectorSnapshot {
  const screen = tree.screen.width >= 1 && tree.screen.height >= 1 ? tree.screen : { width: 390, height: 844 };
  const screenRect = { x: 0, y: 0, width: screen.width, height: screen.height };
  const nodes: InspectorNode[] = [];
  const visit = (element: TreeElement, id: string, parentId: string | null): void => {
    const frame = element.frame ?? { x: 0, y: 0, width: 0, height: 0 };
    const hasArea = frame.width >= 1 && frame.height >= 1;
    const visible = intersection(frame, screenRect);
    const offScreen = hasArea
      ? !visible || visible.width < 1 || visible.height < 1
      : !(frame.x >= 0 && frame.y >= 0 && frame.x <= screen.width && frame.y <= screen.height);
    const whollyOnScreen = hasArea && frame.x >= -0.5 && frame.y >= -0.5
      && frame.x + frame.width <= screen.width + 0.5 && frame.y + frame.height <= screen.height + 0.5;
    const isRoot = parentId === null;
    const children = element.children ?? [];
    let crop: InspectorNode['crop'] = null;
    if (whollyOnScreen) {
      if (isRoot && Math.abs(frame.width - screen.width) < 1 && Math.abs(frame.height - screen.height) < 1) crop = 'whole';
      else if (isRoot || children.length === 0) crop = frame;
    }
    const role = element.role || 'Element';
    nodes.push({
      id,
      viewId: null,
      parentId,
      childIds: [],
      className: role,
      subtitle: (nonEmpty(element.label) ?? nonEmpty(element.value))?.replace(/\n/g, ' ') ?? null,
      kind: kindOfRole(role),
      frame,
      visibleFrame: frame,
      depth: 0,
      drawOrder: 0,
      level: 0,
      ownHidden: offScreen,
      alpha: 1,
      hidden: offScreen,
      clipped: false,
      drawsContent: true,
      canDraw: crop !== null,
      viewController: null,
      crop,
      element,
    });
    children.forEach((child, index) => visit(child, `${id}.${index}`, id));
  };
  visit(tree.root, '0', null);
  const { byId, rootIds, maxLevel } = finish(nodes, screen);
  return {
    content: 'elements',
    appName: appName || nonEmpty(tree.root.label) || 'Screen',
    bundleId: null,
    deviceName,
    screen,
    nodes,
    byId,
    rootIds,
    maxLevel,
    omitted: tree.omitted,
  };
}

// MARK: The outline

export interface OutlineRow {
  node: InspectorNode;
  depth: number;
  hasChildren: boolean;
  expanded: boolean;
  /** With a filter: whether this node matched (its ancestors are shown too, dimmed). */
  matches: boolean;
}

/** The nodes the outline opens at first, as the Mac does: containers, not controls or private wrappers. */
export function initialExpansion(snapshot: InspectorSnapshot): Set<string> {
  const open = new Set<string>();
  for (const node of snapshot.nodes) {
    if (node.childIds.length === 0 || node.hidden || node.clipped) continue;
    if (['button', 'textField', 'textView', 'toggle', 'control', 'navigationBar', 'tabBar'].includes(node.kind)) continue;
    if (node.childIds.length > 1 && node.className.startsWith('_')) continue;
    open.add(node.id);
  }
  return open;
}

/** Whether a node matches the outline's filter: class, text or address, ignoring case. */
export function matchesFilter(node: InspectorNode, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  const address = node.viewId === null ? node.id : String(node.viewId);
  return node.className.toLowerCase().includes(needle)
    || (node.subtitle?.toLowerCase().includes(needle) ?? false)
    || node.id.toLowerCase() === needle
    || address === needle.replace(/^#/, '')
    || (node.viewController?.toLowerCase().includes(needle) ?? false);
}

/** The outline's rows: the tree as expanded, or with a filter, the matching nodes and their ancestors, all open. */
export function outlineRows(snapshot: InspectorSnapshot, expanded: ReadonlySet<string>, filter = '', showHidden = true): OutlineRow[] {
  const rows: OutlineRow[] = [];
  const query = filter.trim();
  if (query) {
    const keep = new Set<string>();
    const matched = new Set<string>();
    for (const node of snapshot.nodes) {
      if (!showHidden && node.hidden) continue;
      if (!matchesFilter(node, query)) continue;
      matched.add(node.id);
      let current: InspectorNode | undefined = node;
      while (current && !keep.has(current.id)) {
        keep.add(current.id);
        current = current.parentId ? snapshot.byId.get(current.parentId) : undefined;
      }
    }
    for (const node of snapshot.nodes) {
      if (!keep.has(node.id)) continue;
      const hasChildren = node.childIds.some((id) => keep.has(id));
      rows.push({ node, depth: node.depth, hasChildren, expanded: hasChildren, matches: matched.has(node.id) });
    }
    return rows;
  }
  const visit = (id: string): void => {
    const node = snapshot.byId.get(id);
    if (!node || (!showHidden && node.hidden)) return;
    const children = showHidden ? node.childIds : node.childIds.filter((child) => !snapshot.byId.get(child)?.hidden);
    const open = expanded.has(id) && children.length > 0;
    rows.push({ node, depth: node.depth, hasChildren: children.length > 0, expanded: open, matches: true });
    if (open) children.forEach(visit);
  };
  snapshot.rootIds.forEach(visit);
  return rows;
}

/**
 * How far an outline row at `depth` is indented, in points, as the Mac indents: 12 for each of
 * the first three levels, 8 for each of the next three and 4 for each one deeper, so that UIKit's
 * deep chains of wrappers keep their names readable.
 */
export function outlineIndent(depth: number): number {
  let remaining = Math.max(depth, 0);
  let total = 0;
  for (const [levels, width] of [[3, 12], [3, 8], [Infinity, 4]] as const) {
    const taken = Math.min(remaining, levels);
    total += taken * width;
    remaining -= taken;
    if (remaining <= 0) break;
  }
  return total;
}

/** The node's ancestors, nearest first. */
export function ancestorsOf(snapshot: InspectorSnapshot, id: string): InspectorNode[] {
  const result: InspectorNode[] = [];
  let current = snapshot.byId.get(id)?.parentId;
  while (current) {
    const parent = snapshot.byId.get(current);
    if (!parent) break;
    result.push(parent);
    current = parent.parentId;
  }
  return result;
}

/** What an arrow key (or Home or End) does in the outline. */
export type OutlineMove = { select?: string; expand?: string; collapse?: string };

export function outlineKey(rows: readonly OutlineRow[], selected: string | null, key: string): OutlineMove | null {
  if (rows.length === 0) return null;
  const index = selected ? rows.findIndex((row) => row.node.id === selected) : -1;
  const row = index >= 0 ? rows[index] : null;
  switch (key) {
    case 'ArrowDown':
      return { select: rows[Math.min(index + 1, rows.length - 1)].node.id };
    case 'ArrowUp':
      return { select: rows[index <= 0 ? 0 : index - 1].node.id };
    case 'Home':
      return { select: rows[0].node.id };
    case 'End':
      return { select: rows[rows.length - 1].node.id };
    case 'ArrowRight':
      if (!row) return { select: rows[0].node.id };
      if (row.hasChildren && !row.expanded) return { expand: row.node.id };
      if (row.hasChildren && rows[index + 1]) return { select: rows[index + 1].node.id };
      return null;
    case 'ArrowLeft':
      if (!row) return null;
      if (row.hasChildren && row.expanded) return { collapse: row.node.id };
      return row.node.parentId ? { select: row.node.parentId } : null;
    default:
      return null;
  }
}

// MARK: The inspector column

export interface DetailRow {
  id: string;
  title: string;
  value: string;
  color?: { red: number; green: number; blue: number; alpha: number };
  rect?: Rect;
  flag?: boolean;
  /** A node the value names, such as the parent. */
  linkedId?: string;
}

export interface DetailSection {
  id: string;
  title: string;
  rows: DetailRow[];
}

/** LookinServer's groups as the inspector names them. */
export const GROUP_TITLES: Record<string, string> = {
  l: 'Layout', vl: 'View', lb: 'Label', tf: 'Text Field', te: 'Text View', ct: 'Control', sv: 'Scroll View', usv: 'Stack View',
};

/** LookinServer's attributes the inspector knows by name. */
export const ATTRIBUTE_TITLES: Record<string, string> = {
  l_f_f: 'Frame', l_b_b: 'Bounds', l_p_p: 'Position',
  vl_v_h: 'Hidden', vl_v_o: 'Opacity', vl_i_i: 'User Interaction Enabled', vl_i_m: 'Clips to Bounds',
  vl_c_r: 'Corner Radius', vl_b_b: 'Background', vl_b_c: 'Border Color', vl_b_w: 'Border Width',
  vl_s_c: 'Shadow Color', vl_s_o: 'Shadow Opacity', vl_s_r: 'Shadow Radius', vl_t_c: 'Tint', vl_t_t: 'Tag',
  lb_t_t: 'Text', lb_t_c: 'Text Color', lb_f_s: 'Font Size', lb_n_n: 'Lines',
  tf_t_t: 'Text', tf_p_p: 'Placeholder', te_t_t: 'Text',
  ct_e_e: 'Enabled', ct_e_s: 'Selected', sv_o_o: 'Content Offset', usv_spa_spa: 'Spacing',
};

/** A number with at most two decimals. */
export function formatNumber(value: number): string {
  if (!Number.isFinite(value)) return String(value);
  const rounded = Math.round(value * 100) / 100;
  if (Number.isInteger(rounded)) return String(rounded === 0 ? 0 : rounded);
  return String(rounded);
}

export function formatPoint(point: Point): string {
  return `(${formatNumber(point.x)}, ${formatNumber(point.y)})`;
}

export function formatSize(size: Size): string {
  return `${formatNumber(size.width)} × ${formatNumber(size.height)}`;
}

/** `(16, 100) 200 × 21`: origin, then size. */
export function formatRect(rect: Rect): string {
  return `${formatPoint(rect)} ${formatSize(rect)}`;
}

/** A value as the inspector shows it. */
export function formatValue(value: LookinValue, display = ''): string {
  switch (value.type) {
    case 'none': return 'None';
    case 'secure': return 'Secure';
    case 'bool': return value.value ? 'Yes' : 'No';
    case 'integer': return String(value.value);
    case 'number': return formatNumber(value.value);
    case 'text': return value.value === '' ? 'Empty' : value.value;
    case 'color': return value.hex;
    case 'rect': return formatRect(value);
    case 'point': return formatPoint(value);
    case 'size': return formatSize(value);
    case 'insets': return [value.top, value.left, value.bottom, value.right].map(formatNumber).join(', ');
    case 'description': return value.value;
    default: return display;
  }
}

/** `lookin_view_attributes` with `format: "json"`, as the inspector's sections. */
export function parseAttributes(result: RemoteResult): DetailSection[] {
  const data = toolJSON<LookinAttributesJSON>(result, 'attributes');
  if (!data || !Array.isArray(data.groups)) throw new Error('Tether sent attributes the page cannot read.');
  return attributeSections(data);
}

export function attributeSections(data: LookinAttributesJSON): DetailSection[] {
  const used = new Map<string, number>();
  const sections: DetailSection[] = [];
  for (const group of data.groups) {
    const rows = (group.attributes ?? []).map((attribute): DetailRow => {
      const row: DetailRow = {
        id: attribute.id,
        title: attribute.title || ATTRIBUTE_TITLES[attribute.id] || attribute.id,
        value: formatValue(attribute.value, attribute.display),
      };
      const value = attribute.value;
      if (value.type === 'color') row.color = { red: value.red, green: value.green, blue: value.blue, alpha: value.alpha };
      if (value.type === 'rect') row.rect = { x: value.x, y: value.y, width: value.width, height: value.height };
      if (value.type === 'bool') row.flag = value.value;
      return row;
    });
    if (rows.length === 0) continue;
    const count = used.get(group.id) ?? 0;
    used.set(group.id, count + 1);
    sections.push({
      id: count === 0 ? group.id : `${group.id}-${count + 1}`,
      title: GROUP_TITLES[group.id] ?? group.title ?? group.id,
      rows,
    });
  }
  return sections;
}

/** What the outline's second line is called in the inspector. */
function subtitleTitle(kind: NodeKind): string {
  return ['label', 'button', 'textField', 'textView'].includes(kind) ? 'Text' : 'Description';
}

/**
 * The Identity section (Hierarchy for an element): class, text, address, parent and level. The
 * level is the canvas's plane when the canvas has the node.
 */
export function identitySection(snapshot: InspectorSnapshot, node: InspectorNode, level = node.level): DetailSection {
  const rows: DetailRow[] = [];
  const isElement = snapshot.content === 'elements';
  if (!isElement) {
    rows.push({ id: 'class', title: 'Class', value: node.className });
    if (node.subtitle) rows.push({ id: 'description', title: subtitleTitle(node.kind), value: node.subtitle });
    if (node.viewId !== null) rows.push({ id: 'object', title: 'Object ID', value: String(node.viewId) });
    if (node.viewController) rows.push({ id: 'controller', title: 'View Controller', value: node.viewController });
  }
  const parent = node.parentId ? snapshot.byId.get(node.parentId) : undefined;
  if (parent) rows.push({ id: 'parent', title: 'Parent', value: parent.className, linkedId: parent.id });
  rows.push({ id: 'level', title: 'Level', value: String(level) });
  return { id: 'node-identity', title: isElement ? 'Hierarchy' : 'Identity', rows };
}

/** The sections of an element, from what the accessibility tree says of it. */
export function elementSections(node: InspectorNode): DetailSection[] {
  const element = node.element;
  if (!element) return [];
  const identity: DetailRow[] = [{ id: 'role', title: 'Role', value: element.role ?? 'Element' }];
  const optional: Array<[string, string, string | null | undefined]> = [
    ['label', 'Label', element.label], ['value', 'Value', element.value], ['identifier', 'Identifier', element.identifier],
    ['hint', 'Hint', element.hint], ['traits', 'Traits', element.traits?.length ? element.traits.join(', ') : null],
  ];
  for (const [id, title, value] of optional) {
    const text = nonEmpty(value);
    if (text) identity.push({ id, title, value: text });
  }
  const enabled = element.enabled !== false;
  identity.push({ id: 'enabled', title: 'Enabled', value: enabled ? 'Yes' : 'No', flag: enabled });
  const layout: DetailRow[] = [{ id: 'frame', title: 'Frame', value: formatRect(node.frame), rect: node.frame }];
  if (node.hidden) layout.push({ id: 'onScreen', title: 'On Screen', value: 'No', flag: false });
  layout.push({ id: 'children', title: 'Children', value: String(element.children?.length ?? 0) });
  return [
    { id: 'identity', title: 'Identity', rows: identity },
    { id: 'layout', title: 'Layout', rows: layout },
  ];
}

/** The sections narrowed to the rows whose title or value contains `query`. */
export function filterSections(sections: readonly DetailSection[], query: string): DetailSection[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...sections];
  return sections
    .map((section) => ({
      ...section,
      rows: section.title.toLowerCase().includes(needle)
        ? section.rows
        : section.rows.filter((row) => row.title.toLowerCase().includes(needle) || row.value.toLowerCase().includes(needle)),
    }))
    .filter((section) => section.rows.length > 0);
}

// MARK: The camera

export interface Camera {
  /** Turn about the vertical axis, in radians; positive moves front layers to the right. */
  yaw: number;
  /** Tilt about the horizontal axis, in radians; positive moves front layers up. */
  pitch: number;
  /** Points between one level and the next. */
  spacing: number;
  /** Canvas points per screen point. */
  zoom: number;
  /** How far the stack's centre is moved from the canvas's centre. */
  panX: number;
  panY: number;
  /** How much the camera foreshortens distance; the flat view uses zero. */
  perspective: number;
}

export const PITCH_LIMIT = 1.2;
export const ZOOM_RANGE: readonly [number, number] = [0.05, 16];
export const SPACING_RANGE: readonly [number, number] = [0, 120];
/** The stack turned about the vertical axis by about 30°, tilted up slightly. */
export const EXPLODED: Camera = { yaw: -0.52, pitch: 0.05, spacing: 26, zoom: 1, panX: 0, panY: 0, perspective: 1 };
/** Straight on and flat: the screen as the app draws it. */
export const FLAT: Camera = { yaw: 0, pitch: 0, spacing: 0, zoom: 1, panX: 0, panY: 0, perspective: 0 };
/** Radians per canvas point of dragging. */
export const ORBIT_PER_POINT = 0.01;

const clamp = (value: number, low: number, high: number): number => Math.min(Math.max(value, low), high);

export function clampCamera(camera: Camera): Camera {
  let yaw = camera.yaw;
  if (Math.abs(yaw) > Math.PI) yaw -= 2 * Math.PI * Math.round(yaw / (2 * Math.PI));
  return {
    ...camera,
    yaw,
    pitch: clamp(camera.pitch, -PITCH_LIMIT, PITCH_LIMIT),
    zoom: clamp(camera.zoom, ZOOM_RANGE[0], ZOOM_RANGE[1]),
    spacing: clamp(camera.spacing, SPACING_RANGE[0], SPACING_RANGE[1]),
    perspective: clamp(camera.perspective, 0, 1),
  };
}

/** Partway from `a` to `b`, for animating between them. */
export function interpolateCamera(a: Camera, b: Camera, t: number): Camera {
  const mix = (x: number, y: number): number => x + (y - x) * t;
  return {
    yaw: mix(a.yaw, b.yaw), pitch: mix(a.pitch, b.pitch), spacing: mix(a.spacing, b.spacing), zoom: mix(a.zoom, b.zoom),
    panX: mix(a.panX, b.panX), panY: mix(a.panY, b.panY), perspective: mix(a.perspective, b.perspective),
  };
}

/** The camera after dragging by (dx, dy) canvas points: orbiting, or with `pan` moving. */
export function dragCamera(camera: Camera, dx: number, dy: number, pan: boolean): Camera {
  if (pan) return { ...camera, panX: camera.panX + dx, panY: camera.panY + dy };
  return clampCamera({ ...camera, yaw: camera.yaw + dx * ORBIT_PER_POINT, pitch: camera.pitch - dy * ORBIT_PER_POINT });
}

/** One node as the canvas stacks it. */
export interface CanvasItem {
  id: string;
  /** What the canvas draws, in screen points. */
  frame: Rect;
  level: number;
  drawOrder: number;
}

type Vector = [number, number, number];

/** A projective map from a plane of the stack to the canvas; the third row is the divisor. */
export interface PlaneTransform {
  horizontal: Vector;
  vertical: Vector;
  weight: Vector;
}

export interface Projection {
  camera: Camera;
  /** The device's screen, in points. */
  content: Size;
  /** The canvas, in CSS pixels. */
  view: Size;
  /** The levels drawn, lowest and highest. */
  levels: readonly [number, number];
  /** A box around everything drawn, including views outside the screen; null for none. */
  scene: Rect | null;
}

const dot = (a: Vector, b: Vector): number => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];

function centeredLevel(projection: Projection, level: number): number {
  return level - (projection.levels[0] + projection.levels[1]) / 2;
}

/** Keeps the camera outside a sphere around the visible layers, so nothing passes the near plane. */
export function inverseDistance(projection: Projection): number {
  const { camera, content, scene } = projection;
  if (camera.perspective <= 0) return 0;
  let minX = 0;
  let minY = 0;
  let maxX = content.width;
  let maxY = content.height;
  if (scene) {
    minX = Math.min(minX, scene.x);
    minY = Math.min(minY, scene.y);
    maxX = Math.max(maxX, scene.x + scene.width);
    maxY = Math.max(maxY, scene.y + scene.height);
  }
  const cx = content.width / 2;
  const cy = content.height / 2;
  const x = Math.max(Math.abs(minX - cx), Math.abs(maxX - cx));
  const y = Math.max(Math.abs(minY - cy), Math.abs(maxY - cy));
  const z = Math.abs(centeredLevel(projection, projection.levels[1])) * camera.spacing;
  const radius = Math.hypot(Math.hypot(x, y), z);
  const distance = Math.max(1, Math.max(content.width, content.height) * 1.05, radius * 1.4);
  return Math.min(1, camera.perspective) / distance;
}

/** The map for the plane at `level`, with (0, 0) at `origin` on the screen. */
export function planeTransform(projection: Projection, level: number, origin: Point = { x: 0, y: 0 }): PlaneTransform {
  const { camera, content, view } = projection;
  const z = centeredLevel(projection, level) * camera.spacing;
  const sinYaw = Math.sin(camera.yaw);
  const cosYaw = Math.cos(camera.yaw);
  const sinPitch = Math.sin(camera.pitch);
  const cosPitch = Math.cos(camera.pitch);
  const x = origin.x - content.width / 2;
  const y = origin.y - content.height / 2;
  const horizontal: Vector = [cosYaw, 0, cosYaw * x + sinYaw * z];
  const vertical: Vector = [sinPitch * sinYaw, cosPitch, sinPitch * sinYaw * x + cosPitch * y - sinPitch * cosYaw * z];
  const depth: Vector = [-cosPitch * sinYaw, sinPitch, -cosPitch * sinYaw * x + sinPitch * y + cosPitch * cosYaw * z];
  const inverse = inverseDistance(projection);
  const weight: Vector = [-depth[0] * inverse, -depth[1] * inverse, 1 - depth[2] * inverse];
  const viewX = view.width / 2 + camera.panX;
  const viewY = view.height / 2 + camera.panY;
  return {
    horizontal: [0, 1, 2].map((i) => horizontal[i] * camera.zoom + weight[i] * viewX) as Vector,
    vertical: [0, 1, 2].map((i) => vertical[i] * camera.zoom + weight[i] * viewY) as Vector,
    weight,
  };
}

export function project(transform: PlaneTransform, point: Point): Point | null {
  const input: Vector = [point.x, point.y, 1];
  const divisor = dot(transform.weight, input);
  if (divisor <= 1e-9) return null;
  return { x: dot(transform.horizontal, input) / divisor, y: dot(transform.vertical, input) / divisor };
}

/** The point on the plane that a canvas point looks through. */
export function unproject(transform: PlaneTransform, point: Point): Point | null {
  const { horizontal: h, vertical: v, weight: w } = transform;
  const x: Vector = [h[0] - w[0] * point.x, h[1] - w[1] * point.x, h[2] - w[2] * point.x];
  const y: Vector = [v[0] - w[0] * point.y, v[1] - w[1] * point.y, v[2] - w[2] * point.y];
  const determinant = x[0] * y[1] - x[1] * y[0];
  if (Math.abs(determinant) <= 1e-9) return null;
  const screen = { x: (x[1] * y[2] - y[1] * x[2]) / determinant, y: (y[0] * x[2] - x[0] * y[2]) / determinant };
  if (dot(w, [screen.x, screen.y, 1]) <= 1e-9) return null;
  return screen;
}

/**
 * The CSS `matrix3d` that draws an element of the frame's size (positioned at the canvas's
 * top-left, `transform-origin: 0 0`) on its plane: CSS lists a matrix by columns, which is the
 * order Core Animation lists its rows.
 */
export function cssMatrix(transform: PlaneTransform): string {
  const { horizontal: h, vertical: v, weight: w } = transform;
  const values = [h[0], v[0], 0, w[0], h[1], v[1], 0, w[1], 0, 0, 1, 0, h[2], v[2], 0, w[2]];
  return `matrix3d(${values.map((value) => (Math.abs(value) < 1e-12 ? 0 : Number(value.toPrecision(9)))).join(',')})`;
}

/** The frame's corners on the canvas: top-left, top-right, bottom-right, bottom-left. */
export function quad(projection: Projection, item: CanvasItem): Point[] {
  const transform = planeTransform(projection, item.level);
  const { x, y, width, height } = item.frame;
  return [
    { x, y }, { x: x + width, y }, { x: x + width, y: y + height }, { x, y: y + height },
  ].map((point) => project(transform, point)).filter((point): point is Point => point !== null);
}

/** The items to draw, back to front: those on visible levels, farthest plane first, then in draw order. */
export function paintersOrder<T extends CanvasItem>(projection: Projection, items: readonly T[]): T[] {
  const { camera } = projection;
  const facing = Math.cos(camera.yaw) * Math.cos(camera.pitch);
  const inverse = inverseDistance(projection);
  return items
    .filter((item) => item.level >= projection.levels[0] && item.level <= projection.levels[1])
    .map((item) => {
      const level = centeredLevel(projection, item.level);
      const distance = inverse > 0 ? Math.abs(facing - level * camera.spacing * inverse) : (facing >= 0 ? -level : level);
      return { item, distance };
    })
    .sort((a, b) => (a.distance === b.distance ? a.item.drawOrder - b.item.drawOrder : b.distance - a.distance))
    .map(({ item }) => item);
}

/** The front-most item under a canvas point, among those drawn. */
export function hitTest<T extends CanvasItem>(projection: Projection, point: Point, items: readonly T[]): T | null {
  const ordered = paintersOrder(projection, items);
  for (let index = ordered.length - 1; index >= 0; index -= 1) {
    const item = ordered[index];
    const local = unproject(planeTransform(projection, item.level), point);
    if (!local) continue;
    const { x, y, width, height } = item.frame;
    if (local.x >= x && local.x <= x + width && local.y >= y && local.y <= y + height) return item;
  }
  return null;
}

/** The box around the items as drawn. */
export function projectedBounds(projection: Projection, items: readonly CanvasItem[]): Rect | null {
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const item of items) {
    if (item.level < projection.levels[0] || item.level > projection.levels[1]) continue;
    for (const corner of quad(projection, item)) {
      minX = Math.min(minX, corner.x);
      minY = Math.min(minY, corner.y);
      maxX = Math.max(maxX, corner.x);
      maxY = Math.max(maxY, corner.y);
    }
  }
  return minX === Infinity ? null : { x: minX, y: minY, width: maxX - minX, height: maxY - minY };
}

/**
 * What the canvas draws for a node, or null for nothing: the part of a view the screen shows (as
 * the Mac draws LookinServer views, whose tree says nothing of clipping, so only the screen clips
 * them), or for an element the part of the screenshot it shows. With `showClipped`, the whole
 * view, also one wholly off the screen.
 */
export function drawnFrame(node: InspectorNode, screen: Size, showClipped = false): Rect | null {
  if (node.clipped && !showClipped) return null;
  if (node.crop === 'whole') return { x: 0, y: 0, width: screen.width, height: screen.height };
  if (node.crop) return node.crop;
  const frame = showClipped ? node.frame : node.visibleFrame;
  if (frame.width <= 0 || frame.height <= 0) return null;
  return frame;
}

// MARK: The canvas's views

/** Which views the canvas draws, as the Display Options and the outline say. */
export interface SceneOptions {
  showHidden: boolean;
  /** Also what lies off the screen, and the parts of a view that reach past it. */
  showClipped: boolean;
  /**
   * The nodes open in the outline. A node with children that is not open is drawn as one group:
   * a single picture of the node with everything inside it. Left out, every node is open.
   */
  expanded?: ReadonlySet<string> | null;
  /** Narrows the canvas to this node and what is inside it. */
  focusedId?: string | null;
  /** Nodes the person hid from the canvas, each with everything inside it. */
  hiddenIds?: ReadonlySet<string> | null;
}

/** One node drawn inside a group, where its own picture goes when the group has none. */
export interface SceneFragment {
  node: InspectorNode;
  /** In screen points. */
  frame: Rect;
  /** Hidden in the app while its group is not. */
  dimmed: boolean;
}

export interface SceneItem extends CanvasItem {
  node: InspectorNode;
  /** Stands for the node and everything inside it, because the outline has it closed. */
  grouped: boolean;
  /** A group's drawn members in draw order, the node itself first when it has an area. */
  fragments: SceneFragment[];
  /** A group with a member hidden from the canvas: one picture of the whole would show it. */
  pieced: boolean;
}

export interface CanvasScene {
  items: SceneItem[];
  /** Each included node's plane, also one with no area to draw; a group's members share its plane. */
  levels: Map<string, number>;
  /** The item that draws each node: itself, or the group it is inside. */
  itemOf: Map<string, string>;
  maxLevel: number;
}

function unionRect(a: Rect | null, b: Rect): Rect {
  if (!a) return b;
  const x = Math.min(a.x, b.x);
  const y = Math.min(a.y, b.y);
  return { x, y, width: Math.max(a.x + a.width, b.x + b.width) - x, height: Math.max(a.y + a.height, b.y + b.height) - y };
}

/**
 * The views the canvas draws and the plane of each (the Mac's `rebuildScene`). A node left out
 * passes its place in the stack to its children, so what is not shown costs no level. A node
 * closed in the outline is one item for its whole subtree, so the canvas opens as the outline
 * does.
 */
export function canvasScene(snapshot: InspectorSnapshot, options: SceneOptions): CanvasScene {
  const { showHidden, showClipped } = options;
  const expanded = options.expanded ?? null;
  const focusedId = options.focusedId && snapshot.byId.has(options.focusedId) ? options.focusedId : null;
  const hiddenIds = options.hiddenIds ?? null;
  const isIncluded = (node: InspectorNode): boolean =>
    node.id === focusedId || ((showHidden || !node.hidden) && (showClipped || !node.clipped));
  // A focused node that is clipped away is drawn whole.
  const frameOf = (node: InspectorNode): Rect | null =>
    drawnFrame(node, snapshot.screen, showClipped || (node.id === focusedId && node.clipped));

  interface Draft { node: InspectorNode; frame: Rect | null; grouped: boolean; fragments: SceneFragment[]; pieced: boolean; members: string[] }
  const drafts: Draft[] = [];
  const inputs: LevelItem[] = [];

  const collect = (draft: Draft, id: string, hiddenGroup: boolean): boolean => {
    const member = snapshot.byId.get(id);
    if (!member) return false;
    if (hiddenIds?.has(id) && id !== draft.node.id) {
      draft.pieced = true;
      return false;
    }
    let draws = false;
    if (isIncluded(member)) {
      draft.members.push(id);
      const frame = frameOf(member);
      if (frame) {
        draft.frame = unionRect(draft.frame, frame);
        draft.fragments.push({ node: member, frame, dimmed: member.hidden && !hiddenGroup });
        draws = member.drawsContent;
      }
    }
    for (const child of member.childIds) draws = collect(draft, child, hiddenGroup) || draws;
    return draws;
  };

  const visit = (id: string, parent: number | null): void => {
    const node = snapshot.byId.get(id);
    if (!node || hiddenIds?.has(id)) return;
    if (!isIncluded(node)) {
      // A node left out can still have children to draw.
      for (const child of node.childIds) visit(child, parent);
      return;
    }
    const grouped = expanded !== null && node.childIds.length > 0 && !expanded.has(id) && id !== focusedId;
    const draft: Draft = { node, frame: frameOf(node), grouped, fragments: [], pieced: false, members: [id] };
    let drawsContent = node.drawsContent;
    if (grouped) {
      draft.frame = null;
      draft.members = [];
      drawsContent = collect(draft, id, node.hidden) || drawsContent;
    }
    const index = drafts.length;
    drafts.push(draft);
    inputs.push({
      parent,
      frame: draft.frame ?? (showClipped ? node.frame : node.visibleFrame),
      isVisible: !node.hidden,
      drawsContent,
    });
    if (!grouped) for (const child of node.childIds) visit(child, index);
  };
  for (const id of focusedId ? [focusedId] : snapshot.rootIds) visit(id, null);

  const assigned = assignLevels(inputs);
  const items: SceneItem[] = [];
  const levels = new Map<string, number>();
  const itemOf = new Map<string, string>();
  let maxLevel = 0;
  drafts.forEach((draft, index) => {
    const level = assigned[index];
    levels.set(draft.node.id, level);
    for (const member of draft.members) levels.set(member, level);
    if (!draft.frame) return;
    maxLevel = Math.max(maxLevel, level);
    itemOf.set(draft.node.id, draft.node.id);
    for (const member of draft.members) itemOf.set(member, draft.node.id);
    items.push({
      id: draft.node.id, frame: draft.frame, level, drawOrder: draft.node.drawOrder, node: draft.node,
      grouped: draft.grouped, fragments: draft.fragments, pieced: draft.pieced,
    });
  });
  return { items, levels, itemOf, maxLevel };
}

/** The ids of a node and everything inside it, in draw order. */
export function subtreeIds(snapshot: InspectorSnapshot, id: string): string[] {
  const result: string[] = [];
  const visit = (current: string): void => {
    const node = snapshot.byId.get(current);
    if (!node) return;
    result.push(current);
    node.childIds.forEach(visit);
  };
  visit(id);
  return result;
}

/** The outline's open nodes with `id` and every node inside it opened or closed (Option-click). */
export function expandedRecursively(snapshot: InspectorSnapshot, expanded: ReadonlySet<string>, id: string, open: boolean): Set<string> {
  const next = new Set(expanded);
  for (const member of subtreeIds(snapshot, id)) {
    if ((snapshot.byId.get(member)?.childIds.length ?? 0) === 0) continue;
    if (open) next.add(member);
    else next.delete(member);
  }
  return next;
}

/**
 * What a double-click on a canvas item does, as on the Mac: a closed group opens in the outline,
 * and a view that is already open (or has nothing inside) becomes the canvas's focus.
 */
export function openCanvasItem(
  snapshot: InspectorSnapshot, expanded: ReadonlySet<string>, focusedId: string | null, id: string,
): { expand: string } | { focus: string } | null {
  const node = snapshot.byId.get(id);
  if (!node) return null;
  if (node.childIds.length > 0 && !expanded.has(id) && focusedId !== id) return { expand: id };
  return { focus: id };
}

/** Whether the canvas, focused on `focusedId`, still holds `id`. */
export function focusHolds(snapshot: InspectorSnapshot, focusedId: string | null, id: string): boolean {
  if (!focusedId || focusedId === id) return true;
  return ancestorsOf(snapshot, id).some((node) => node.id === focusedId);
}

/** The deepest a stack opens by default, as a part of the screen's longer side. */
export const DEPTH_FRACTION = 0.6;
export const MINIMUM_SPACING = 6;

/**
 * The spread a stack of `levelCount` levels opens with (the Mac's `defaultSpacing`): the exploded
 * camera's, narrowed so the whole stack is at most `DEPTH_FRACTION` of the screen's longer side
 * deep, and never below `MINIMUM_SPACING`. A real app's dozens of levels then stay behind its
 * screen instead of trailing off to one side; the slider still spreads them further.
 */
export function defaultSpacing(levelCount: number, screen: Size): number {
  const gaps = Math.max(levelCount - 1, 1);
  const fitting = DEPTH_FRACTION * Math.max(screen.width, screen.height) / gaps;
  return Math.min(EXPLODED.spacing, Math.max(MINIMUM_SPACING, fitting));
}

// MARK: Measuring

/** One distance between two views: a line on the screen, in points, and its length. */
export interface MeasureLine {
  axis: 'horizontal' | 'vertical';
  from: Point;
  to: Point;
  distance: number;
}

function measureAxis(a0: number, a1: number, b0: number, b1: number): Array<[number, number]> {
  if (b0 >= a1) return [[a1, b0]];
  if (b1 <= a0) return [[b1, a0]];
  // Overlapping or one inside the other: each side's edges against each other.
  return [[Math.min(a0, b0), Math.max(a0, b0)], [Math.min(a1, b1), Math.max(a1, b1)]];
}

function crossPosition(a0: number, a1: number, b0: number, b1: number): number {
  const low = Math.max(a0, b0);
  const high = Math.min(a1, b1);
  return low < high ? (low + high) / 2 : (a0 + a1) / 2;
}

/**
 * The distances between the selected view and another (held Option on the canvas): apart on an
 * axis, the gap between their nearest edges; overlapping or nested, the distance between their
 * edges on each side. A line runs where the two share the other axis, else through the selected
 * view's middle. Distances of zero are left out.
 */
export function measureDistances(selected: Rect, other: Rect): MeasureLine[] {
  const lines: MeasureLine[] = [];
  const y = crossPosition(selected.y, selected.y + selected.height, other.y, other.y + other.height);
  for (const [from, to] of measureAxis(selected.x, selected.x + selected.width, other.x, other.x + other.width)) {
    if (to - from > 1e-6) lines.push({ axis: 'horizontal', from: { x: from, y }, to: { x: to, y }, distance: to - from });
  }
  const x = crossPosition(selected.x, selected.x + selected.width, other.x, other.x + other.width);
  for (const [from, to] of measureAxis(selected.y, selected.y + selected.height, other.y, other.y + other.height)) {
    if (to - from > 1e-6) lines.push({ axis: 'vertical', from: { x, y: from }, to: { x, y: to }, distance: to - from });
  }
  return lines;
}

/**
 * The lowest and highest level drawn. Null stands for all of them, so that a stack that grows
 * or shrinks stays drawn whole.
 */
export type LevelRange = readonly [number, number] | null;

export function drawnLevels(range: LevelRange, maxLevel: number): [number, number] {
  if (!range) return [0, maxLevel];
  const low = clamp(range[0], 0, maxLevel);
  return [low, clamp(range[1], low, maxLevel)];
}

/** The range with `end` set to `value`, the other end moved when the two would cross. */
export function withLevel(range: LevelRange, end: 'farthest' | 'nearest', value: number, maxLevel: number): LevelRange {
  const [low, high] = drawnLevels(range, maxLevel);
  const level = clamp(value, 0, maxLevel);
  const next: [number, number] = end === 'farthest'
    ? [level, Math.max(high, level)]
    : [Math.min(low, level), level];
  return next[0] === 0 && next[1] === maxLevel ? null : next;
}

/** The camera zoomed and moved so the drawn items fill the canvas with `margin` around them. */
export function fitted(projection: Projection, items: readonly CanvasItem[], margin = 32): Camera {
  const unit: Projection = { ...projection, camera: { ...projection.camera, zoom: 1, panX: 0, panY: 0 } };
  let box = projectedBounds(unit, items);
  if (!box || box.width < 1 || box.height < 1) {
    box = projectedBounds(unit, [{ id: '', frame: { x: 0, y: 0, ...projection.content }, level: projection.levels[0], drawOrder: 0 }]);
  }
  if (!box || box.width <= 0 || box.height <= 0) return projection.camera;
  const availableWidth = Math.max(projection.view.width - 2 * margin, 1);
  const availableHeight = Math.max(projection.view.height - 2 * margin, 1);
  const zoom = clamp(Math.min(availableWidth / box.width, availableHeight / box.height), ZOOM_RANGE[0], ZOOM_RANGE[1]);
  const offsetX = box.x + box.width / 2 - projection.view.width / 2;
  const offsetY = box.y + box.height / 2 - projection.view.height / 2;
  return { ...projection.camera, zoom, panX: -offsetX * zoom, panY: -offsetY * zoom };
}

/** The camera zoomed to `zoom`, keeping the stack point under `anchor` (a canvas point) still. */
export function zoomed(projection: Projection, zoom: number, anchor: Point): Camera {
  const next = clamp(zoom, ZOOM_RANGE[0], ZOOM_RANGE[1]);
  const { camera, view } = projection;
  const centreX = view.width / 2;
  const centreY = view.height / 2;
  const factor = next / camera.zoom;
  return {
    ...camera,
    zoom: next,
    panX: anchor.x - centreX - (anchor.x - centreX - camera.panX) * factor,
    panY: anchor.y - centreY - (anchor.y - centreY - camera.panY) * factor,
  };
}

// MARK: Images

/** At most this many views per `lookin_view_image` call (the tool's own limit). */
export const IMAGE_IDS_PER_CALL = 32;
/** Image calls the inspector keeps running at once; a session may run four calls. */
export const IMAGE_CALLS_AT_ONCE = 2;
/** At most this many views get an image; the rest stay wireframes. */
export const MAX_IMAGES = 600;

/** One image to ask LookinServer for. */
export interface ImageRequest {
  /** Where the canvas keeps the image: the node's id, or `groupImageKey` of it. */
  key: string;
  viewId: number;
  /** Drawn with everything inside it. */
  withSubviews: boolean;
}

/** The key of the picture of a node with everything inside it. */
export function groupImageKey(id: string): string {
  return `group:${id}`;
}

function canAskFor(node: InspectorNode): boolean {
  return node.viewId !== null && node.canDraw && node.frame.width >= 1 && node.frame.height >= 1;
}

/**
 * The images the canvas needs for what it draws now and has not asked for, in draw order: each
 * open view's own picture when it draws something, and one picture of each closed group with
 * its subviews. A group LookinServer cannot draw whole, or with a member hidden from the canvas,
 * is pieced together from its members' pictures.
 */
export function imageRequests(snapshot: InspectorSnapshot, scene: CanvasScene, asked: ReadonlySet<string>): ImageRequest[] {
  if (snapshot.content !== 'views') return [];
  const result: ImageRequest[] = [];
  const add = (key: string, node: InspectorNode, withSubviews: boolean): void => {
    if (asked.has(key) || result.length + asked.size >= MAX_IMAGES) return;
    result.push({ key, viewId: node.viewId as number, withSubviews });
  };
  // LookinServer draws a layer on its own only when it has sublayers, so a node without children
  // is asked for with its subviews, which is the same picture.
  const own = (node: InspectorNode): void => {
    if (node.drawsContent && canAskFor(node)) add(node.id, node, node.childIds.length === 0);
  };
  for (const item of scene.items) {
    if (!item.grouped) own(item.node);
    else if (!item.pieced && canAskFor(item.node)) add(groupImageKey(item.id), item.node, true);
    else for (const fragment of item.fragments) own(fragment.node);
  }
  return result;
}

/** One `lookin_view_image` call: the views, and whether each is drawn with its subviews. */
export interface ImageBatch {
  ids: number[];
  withSubviews: boolean;
  /** Each view's key on the canvas. */
  keys: Map<number, string>;
}

/** The requests in calls of up to `IMAGE_IDS_PER_CALL`, in order; a call draws all its views one way. */
export function imageBatches(requests: readonly ImageRequest[], size = IMAGE_IDS_PER_CALL): ImageBatch[] {
  const batches: ImageBatch[] = [];
  const open: Record<'alone' | 'whole', ImageBatch | null> = { alone: null, whole: null };
  for (const request of requests) {
    const kind = request.withSubviews ? 'whole' : 'alone';
    let batch = open[kind];
    // A view's own picture and its group's never share a call: both would answer to one id.
    if (!batch || batch.keys.has(request.viewId)) {
      batch = { ids: [], withSubviews: request.withSubviews, keys: new Map() };
      open[kind] = batch;
      batches.push(batch);
    }
    batch.ids.push(request.viewId);
    batch.keys.set(request.viewId, request.key);
    if (batch.ids.length >= size) open[kind] = null;
  }
  return batches;
}

/** A PNG's size in pixels from its header, or null when the bytes are not a PNG. */
export function pngSize(bytes: Uint8Array): Size | null {
  if (bytes.length < 24 || bytes[0] !== 0x89 || bytes[1] !== 0x50 || bytes[2] !== 0x4e || bytes[3] !== 0x47) return null;
  const read = (offset: number): number => ((bytes[offset] << 24) | (bytes[offset + 1] << 16) | (bytes[offset + 2] << 8) | bytes[offset + 3]) >>> 0;
  return { width: read(16), height: read(20) };
}

export interface ImageReply {
  /** Each drawn view's image index in the reply. */
  images: Map<number, number>;
  /** Views that could not be drawn (or whose image the host left out of the reply). */
  failed: number[];
  /** Views to ask for again. */
  remaining: number[];
}

/**
 * `lookin_view_image` with `ids` and `format: "json"`. The host leaves images past its reply
 * limit out, which would shift the indices after them, so each image is matched to its entry by
 * its size in pixels.
 */
export function parseImageReply(result: RemoteResult): ImageReply {
  const data = toolJSON<{ images?: Array<{ id: number; image: number; width: number; height: number }>; failed?: Array<{ id: number }>; remaining?: number[] }>(result, 'view images');
  const attached = result.type === 'tool' ? result.images ?? [] : [];
  const sizes = attached.map((image) => pngSize(image.data));
  const images = new Map<number, number>();
  const failed = (data.failed ?? []).map((entry) => entry.id);
  let next = 0;
  for (const entry of data.images ?? []) {
    const size = sizes[next];
    if (next < attached.length && (!size || (size.width === entry.width && size.height === entry.height))) {
      images.set(entry.id, next);
      next += 1;
    } else {
      failed.push(entry.id);
    }
  }
  return { images, failed, remaining: data.remaining ?? [] };
}
