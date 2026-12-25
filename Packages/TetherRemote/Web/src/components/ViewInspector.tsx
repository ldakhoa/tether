// The View Inspector, after the Mac's View Inspector window: an app's UIKit views read through
// LookinServer (`lookin_status`, `lookin_hierarchy`, `lookin_view_attributes`,
// `lookin_view_image`), or the screen's accessibility elements cut from a screenshot when no app
// can be read. A toolbar (app, Reload, 2D/3D, zoom, Display Options, Inspector), the outline on
// the left, the canvas in the middle (flat, or exploded in 3D with CSS transforms), and the
// selected view's attributes on the right. The canvas follows the outline: a view closed there
// is one picture of everything inside it, and opening it takes it apart. Holding Option measures
// from the selected view to the one under the pointer, and a secondary click on a view (on the
// canvas or in the outline) focuses, opens, hides or copies it. It covers the window while open;
// the mirror keeps streaming under it. The logic it draws with is in lib/viewInspector.ts.

import { Popover } from '@base-ui/react/popover';
import {
  AppWindow,
  Check,
  ChevronLeft,
  ChevronRight,
  Droplet,
  Eye,
  EyeOff,
  FileText,
  Image as ImageIcon,
  Info,
  Layers,
  LoaderCircle,
  Minus,
  MoonStar,
  PanelBottom,
  PanelRight,
  PanelTop,
  RectangleHorizontal,
  RefreshCw,
  Rows3,
  ScrollText,
  SlidersHorizontal,
  Smartphone,
  Square,
  SquareDashed,
  StretchVertical,
  TextCursorInput,
  ToggleRight,
  TriangleAlert,
  Type,
  X,
} from 'lucide-react';
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type {
  CSSProperties,
  KeyboardEvent as ReactKeyboardEvent,
  PointerEvent as ReactPointerEvent,
  ReactNode,
  RefObject,
} from 'react';
import type { Connection } from '../lib/connection.ts';
import { callToolMessage, parseTree } from '../lib/tools.ts';
import * as vi from '../lib/viewInspector.ts';
import type { Device, Rect, RemoteResult, Size } from '../types.ts';
import { errorMessage } from '../types.ts';
import { MacFilterField, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacCollapsibleCard } from '../ui/MacCollapsible.tsx';
import { MacContextMenu, MacMenu, MacMenuItem, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { MacStepper } from '../ui/MacStepper.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';

interface ViewInspectorProps {
  device: Device | null;
  connection: Connection | null;
  tools: ReadonlySet<string>;
  onClose: () => void;
}

type Mode = '2D' | '3D';

type LoadState =
  | { phase: 'loading' }
  | { phase: 'loaded' }
  | { phase: 'noTarget'; message: string }
  | { phase: 'background'; name: string; message: string }
  | { phase: 'failed'; message: string }
  | { phase: 'notRunning' }
  | { phase: 'unavailable' }
  | { phase: 'disconnected' };

interface Note {
  text: string;
  detail?: string;
}

interface Loaded {
  snapshot: vi.InspectorSnapshot;
  /** The screenshot accessibility elements are cut from. */
  screenshotUrl: string | null;
  note: Note | null;
  capturedAt: Date;
}

const ELEMENTS_PREFIX = 'Showing accessibility elements cut from a screenshot, not the app’s views.';
const HIERARCHY_LIMIT = 2000;
const SMALLER_HIERARCHY_LIMIT = 600;
const FIT_MARGIN = 32;
const ZOOM_STEP = 1.25;

const KIND_ICONS: Record<vi.NodeKind, typeof Square> = {
  window: AppWindow,
  view: Square,
  controllerView: SquareDashed,
  label: Type,
  button: RectangleHorizontal,
  image: ImageIcon,
  textField: TextCursorInput,
  textView: FileText,
  scrollView: ScrollText,
  collection: Rows3,
  stack: StretchVertical,
  control: SlidersHorizontal,
  toggle: ToggleRight,
  navigationBar: PanelTop,
  tabBar: PanelBottom,
  visualEffect: Droplet,
  layer: Layers,
};

/** The colour family a kind's symbol takes in the outline: text, pictures, controls, bars or plain containers. */
const KIND_TINTS: Record<vi.NodeKind, 'plain' | 'text' | 'image' | 'control' | 'bar' | 'scroll'> = {
  window: 'bar', view: 'plain', controllerView: 'plain', label: 'text', button: 'control', image: 'image',
  textField: 'text', textView: 'text', scrollView: 'scroll', collection: 'scroll', stack: 'plain',
  control: 'control', toggle: 'control', navigationBar: 'bar', tabBar: 'bar', visualEffect: 'image', layer: 'plain',
};

function isLookinPlatform(device: Device | null): boolean {
  return device?.platform === 'ios' || device?.platform === 'ipadOs';
}

/** Why a node is marked in the outline, or null when it is drawn. */
function hiddenReason(node: vi.InspectorNode): string | null {
  if (node.ownHidden) return 'Hidden';
  if (node.alpha <= 0.01) return 'Transparent';
  if (node.clipped) return 'Off the screen';
  if (node.hidden) return node.element ? 'Off the screen' : 'Inside a hidden view';
  return null;
}

function formatTime(date: Date): string {
  return date.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}

export function ViewInspector({ device, connection, tools, onClose }: ViewInspectorProps) {
  const lookinOffered = vi.VIEW_TOOLS.every((name) => tools.has(name));
  const imagesOffered = tools.has('lookin_view_image');
  const attributesOffered = tools.has('lookin_view_attributes');
  const elementsOffered = tools.has('describe_ui');
  const deviceId = device?.id ?? null;
  const deviceName = device?.name ?? 'the device';
  const running = device?.state === 'booted';

  const [state, setState] = useState<LoadState>({ phase: 'loading' });
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [reloading, setReloading] = useState(false);
  const [apps, setApps] = useState<vi.LookinStatusApp[]>([]);
  const [appId, setAppId] = useState<string | null>(null);
  const [mode, setMode] = useState<Mode>('3D');
  const [showHidden, setShowHidden] = useState(false);
  const [showClipped, setShowClipped] = useState(false);
  const [levelRange, setLevelRange] = useState<vi.LevelRange>(null);
  const [wireframes, setWireframes] = useState(false);
  const [focusedId, setFocusedId] = useState<string | null>(null);
  const [hiddenIds, setHiddenIds] = useState<Set<string>>(() => new Set());
  const [menuId, setMenuId] = useState<string | null>(null);
  const [inspectorShown, setInspectorShown] = useState(true);
  const [noteDismissed, setNoteDismissed] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const [outlineFilter, setOutlineFilter] = useState('');
  const [cameraInfo, setCameraInfo] = useState({ zoom: 1, spacing: vi.EXPLODED.spacing });
  const [images, setImages] = useState<Map<string, string>>(() => new Map());
  const imagesRef = useRef(images);
  imagesRef.current = images;
  const [loadingImages, setLoadingImages] = useState(false);
  const canvasApi = useRef<CanvasApi | null>(null);
  const loadGeneration = useRef(0);
  const loadedRef = useRef<Loaded | null>(null);
  loadedRef.current = loaded;

  const call = useCallback(async (tool: string, args: Record<string, unknown>): Promise<RemoteResult> => {
    if (!connection || !deviceId) throw new Error('The page is not connected to Tether.');
    return connection.request((requestId) => callToolMessage(requestId, deviceId, tool, args));
  }, [connection, deviceId]);

  const readHierarchy = useCallback(async (bundleId: string | null): Promise<vi.InspectorSnapshot> => {
    const ask = (limit: number) => call('lookin_hierarchy', {
      ...(bundleId ? { bundle_id: bundleId } : {}), include_hidden: true, limit, format: 'json',
    });
    const result = await ask(HIERARCHY_LIMIT);
    // A hierarchy past the host's reply limit arrives cut short: ask for fewer views.
    if (result.type === 'tool' && result.truncated && !result.isError) {
      try {
        return vi.parseHierarchy(result);
      } catch {
        return vi.parseHierarchy(await ask(SMALLER_HIERARCHY_LIMIT));
      }
    }
    return vi.parseHierarchy(result);
  }, [call]);

  const readElements = useCallback(async (appName: string | null): Promise<{ snapshot: vi.InspectorSnapshot; screenshotUrl: string }> => {
    if (!connection || !deviceId) throw new Error('The page is not connected to Tether.');
    const [tree, picture] = await Promise.all([
      call('describe_ui', { format: 'json' }).then(parseTree),
      connection.request((requestId) => ({ type: 'screenshot', requestId, deviceId })),
    ]);
    if (picture.type !== 'screenshot') throw new Error('Tether sent no picture of the screen.');
    const screenshotUrl = URL.createObjectURL(new Blob([picture.png], { type: 'image/png' }));
    return { snapshot: vi.elementsSnapshot(tree, deviceName, appName), screenshotUrl };
  }, [call, connection, deviceId, deviceName]);

  const show = useCallback((next: Loaded) => {
    const previous = loadedRef.current;
    if (previous?.screenshotUrl && previous.screenshotUrl !== next.screenshotUrl) URL.revokeObjectURL(previous.screenshotUrl);
    const sameContent = previous?.snapshot.content === next.snapshot.content && previous.snapshot.bundleId === next.snapshot.bundleId;
    setLoaded(next);
    setNoteDismissed(false);
    setExpanded((open) => {
      const initial = vi.initialExpansion(next.snapshot);
      if (!sameContent) return initial;
      // Keep what the person opened or closed in the outline across a reload.
      for (const id of open) if (next.snapshot.byId.has(id)) initial.add(id);
      return initial;
    });
    setSelectedId((id) => (id && sameContent && next.snapshot.byId.has(id) ? id : null));
    setFocusedId((id) => (id && sameContent && next.snapshot.byId.has(id) ? id : null));
    setHiddenIds((ids) => (sameContent && ids.size > 0 ? new Set([...ids].filter((id) => next.snapshot.byId.has(id))) : ids.size > 0 ? new Set() : ids));
    setMenuId(null);
    if (!sameContent) setLevelRange(null);
    setState({ phase: 'loaded' });
  }, []);

  const load = useCallback(async (wanted: string | null) => {
    const generation = ++loadGeneration.current;
    const current = () => generation === loadGeneration.current;
    if (!lookinOffered && !elementsOffered) {
      // With no tools at all the page has lost the host; it reads again when the list returns.
      setState({ phase: tools.size === 0 ? 'disconnected' : 'unavailable' });
      return;
    }
    if (!device || !running) {
      setState({ phase: 'notRunning' });
      return;
    }
    // A reload keeps the views on screen; Try Again after a failure shows that it is reading.
    setReloading(loadedRef.current !== null);
    setState((now) => (now.phase === 'loaded' && loadedRef.current ? now : { phase: 'loading' }));
    try {
      let note: Note = { text: ELEMENTS_PREFIX };
      let noAppMessage = `No app on ${deviceName} can be inspected.`;
      let frontName: string | null = null;
      if (lookinOffered && isLookinPlatform(device)) {
        let status: vi.LookinStatus | null = null;
        try {
          status = vi.parseLookinStatus(await call('lookin_status', { format: 'json' }));
        } catch (error) {
          noAppMessage = errorMessage(error);
        }
        if (!current()) return;
        if (status) {
          const usable = vi.inspectableApps(status);
          setApps(usable);
          const app = vi.chooseApp(usable, wanted);
          noAppMessage = `No app on ${deviceName} is ready to be inspected. ${status.setup}`;
          if (app) {
            setAppId(app.bundleId);
            if (app.inBackground && !app.foreground) {
              setState({
                phase: 'background',
                name: vi.appTitle(app),
                message: `LookinServer reads an app’s views only while it is in front. Bring ${vi.appTitle(app)} to the front on ${deviceName}, then try again.`,
              });
              return;
            }
            const snapshot = await readHierarchy(app.bundleId);
            if (!current()) return;
            show({ snapshot, screenshotUrl: null, note: null, capturedAt: new Date() });
            return;
          }
          frontName = status.apps.find((app) => app.foreground)?.name ?? null;
          note = {
            text: `${ELEMENTS_PREFIX} No app on ${deviceName} is ready to have its views read.`,
            detail: status.setup,
          };
        } else {
          note = { text: `${ELEMENTS_PREFIX} ${noAppMessage}` };
        }
      } else if (isLookinPlatform(device)) {
        note = { text: `${ELEMENTS_PREFIX} Tether on the Mac doesn’t offer the tools that read an app’s views to this page.` };
      }
      if (!elementsOffered) {
        setState({ phase: 'noTarget', message: noAppMessage });
        return;
      }
      const { snapshot, screenshotUrl } = await readElements(frontName);
      if (!current()) {
        URL.revokeObjectURL(screenshotUrl);
        return;
      }
      setApps([]);
      show({ snapshot, screenshotUrl, note, capturedAt: new Date() });
    } catch (error) {
      if (!current()) return;
      setState({ phase: 'failed', message: errorMessage(error) });
    } finally {
      if (current()) setReloading(false);
    }
  }, [call, device, deviceName, elementsOffered, lookinOffered, readElements, readHierarchy, running, show, tools]);

  // Read the hierarchy on opening, and again when the device starts or stops.
  useEffect(() => {
    void load(appId);
  }, [deviceId, running, lookinOffered, elementsOffered]);

  useEffect(() => () => {
    loadGeneration.current += 1;
    if (loadedRef.current?.screenshotUrl) URL.revokeObjectURL(loadedRef.current.screenshotUrl);
  }, []);

  const reload = useCallback(() => void load(appId), [appId, load]);

  const snapshot = state.phase === 'loaded' ? loaded?.snapshot ?? null : null;

  // MARK: Canvas contents

  const scene = useMemo(
    () => (snapshot ? vi.canvasScene(snapshot, { showHidden, showClipped, expanded, focusedId, hiddenIds }) : null),
    [expanded, focusedId, hiddenIds, showClipped, showHidden, snapshot],
  );
  const maxLevel = scene?.maxLevel ?? 0;
  const [lowest, highest] = vi.drawnLevels(levelRange, maxLevel);

  // MARK: Images

  // Ask LookinServer for the picture of each view the canvas draws (a closed group's with its
  // subviews), a few calls at a time, in draw order; the canvas shows outlines until they come.
  const askedImages = useRef<{ snapshot: vi.InspectorSnapshot | null; keys: Set<string> }>({ snapshot: null, keys: new Set() });
  useEffect(() => {
    const viewsSnapshot = snapshot?.content === 'views' ? snapshot : null;
    if (askedImages.current.snapshot !== viewsSnapshot) {
      askedImages.current = { snapshot: viewsSnapshot, keys: new Set() };
      for (const url of imagesRef.current.values()) URL.revokeObjectURL(url);
      setImages(new Map());
    }
    if (!viewsSnapshot || !scene || !imagesOffered) return undefined;
    const asked = askedImages.current.keys;
    const requests = vi.imageRequests(viewsSnapshot, scene, asked);
    if (requests.length === 0) return undefined;
    for (const request of requests) asked.add(request.key);
    const queue = vi.imageBatches(requests);
    const inFlight = new Set<vi.ImageBatch>();
    let cancelled = false;
    setLoadingImages(true);
    const bundleId = viewsSnapshot.bundleId;
    const worker = async () => {
      for (let batch = queue.shift(); batch && !cancelled; batch = queue.shift()) {
        inFlight.add(batch);
        const { keys, withSubviews } = batch;
        try {
          const result = await call('lookin_view_image', {
            ...(bundleId ? { bundle_id: bundleId } : {}),
            ids: batch.ids.map((id) => `#${id}`),
            include_subviews: withSubviews,
            format: 'json',
          });
          if (cancelled) return;
          const reply = vi.parseImageReply(result);
          const attached = result.type === 'tool' ? result.images ?? [] : [];
          if (reply.remaining.length > 0) queue.unshift({ ids: reply.remaining, withSubviews, keys });
          if (reply.images.size === 0) continue;
          setImages((old) => {
            const next = new Map(old);
            for (const [viewId, index] of reply.images) {
              const image = attached[index];
              const key = keys.get(viewId);
              if (!image || !key) continue;
              const before = next.get(key);
              if (before) URL.revokeObjectURL(before);
              next.set(key, URL.createObjectURL(new Blob([image.data], { type: image.mimeType || 'image/png' })));
            }
            return next;
          });
        } catch {
          // Views LookinServer could not draw stay outlines.
        } finally {
          inFlight.delete(batch);
        }
      }
    };
    void Promise.all(Array.from({ length: vi.IMAGE_CALLS_AT_ONCE }, worker)).finally(() => {
      if (!cancelled) setLoadingImages(false);
    });
    return () => {
      cancelled = true;
      // Ask again for what was not drawn yet when the effect runs next.
      for (const batch of [...queue, ...inFlight]) for (const id of batch.ids) asked.delete(batch.keys.get(id) as string);
      setLoadingImages(false);
    };
  }, [call, imagesOffered, scene, snapshot]);

  useEffect(() => () => {
    for (const url of imagesRef.current.values()) URL.revokeObjectURL(url);
  }, []);

  // MARK: Outline

  const rows = useMemo(
    () => (snapshot ? vi.outlineRows(snapshot, expanded, outlineFilter, showHidden) : []),
    [expanded, outlineFilter, showHidden, snapshot],
  );
  const visibleCount = useMemo(
    () => (snapshot ? snapshot.nodes.filter((node) => showHidden || !node.hidden).length : 0),
    [showHidden, snapshot],
  );

  const select = useCallback((id: string | null) => {
    setSelectedId(id);
    if (!id || !snapshot) return;
    // Open the outline down to it.
    const ancestors = vi.ancestorsOf(snapshot, id);
    if (ancestors.length === 0) return;
    setExpanded((open) => {
      if (ancestors.every((node) => open.has(node.id))) return open;
      const next = new Set(open);
      for (const node of ancestors) next.add(node.id);
      return next;
    });
    if (!showHidden && snapshot.byId.get(id)?.hidden) setShowHidden(true);
    // A selection outside the narrowed canvas widens it again.
    setFocusedId((focused) => (vi.focusHolds(snapshot, focused, id) ? focused : null));
  }, [showHidden, snapshot]);

  const toggleExpanded = useCallback((id: string, open?: boolean) => {
    setExpanded((current) => {
      const next = new Set(current);
      if (open ?? !next.has(id)) next.add(id);
      else next.delete(id);
      return next;
    });
  }, []);

  const expandAll = useCallback((id: string, open: boolean) => {
    if (snapshot) setExpanded((current) => vi.expandedRecursively(snapshot, current, id, open));
  }, [snapshot]);

  /** Narrows the canvas to a view and what is inside it, and selects it; null shows everything again. */
  const focus = useCallback((id: string | null) => {
    if (id) select(id);
    setFocusedId(id);
    setLevelRange(null);
  }, [select]);

  /** A double-click on the canvas: open a closed group, or narrow the canvas to an open view. */
  const openOnCanvas = useCallback((id: string) => {
    if (!snapshot) return;
    const move = vi.openCanvasItem(snapshot, expanded, focusedId, id);
    if (!move) return;
    if ('expand' in move) toggleExpanded(move.expand, true);
    else focus(move.focus);
  }, [expanded, focus, focusedId, snapshot, toggleExpanded]);

  const setHiddenFromCanvas = useCallback((id: string, hidden: boolean) => {
    setHiddenIds((current) => {
      const next = new Set(current);
      if (hidden) next.add(id);
      else next.delete(id);
      return next;
    });
  }, []);

  // The canvas draws a node closed inside a group as that group.
  const itemOf = scene?.itemOf;
  const canvasSelectedId = selectedId ? itemOf?.get(selectedId) ?? null : null;
  const canvasHoveredId = hoveredId ? itemOf?.get(hoveredId) ?? null : null;

  const menuNode = snapshot && menuId ? snapshot.byId.get(menuId) ?? null : null;
  const showAllOnCanvas = useCallback(() => setHiddenIds(new Set()), []);
  const fitCanvas = useCallback(() => canvasApi.current?.fit(true), []);
  // The outline is memoized and takes this as a prop: kept, so that hovering and camera frames
  // don't draw the outline again.
  const nodeMenu = useMemo(() => (
    <NodeMenu
      node={menuNode}
      content={snapshot?.content ?? 'views'}
      expanded={menuNode ? expanded.has(menuNode.id) : false}
      focused={focusedId !== null && focusedId === menuNode?.id}
      anyFocus={focusedId !== null}
      hiddenFromCanvas={menuNode ? hiddenIds.has(menuNode.id) : false}
      anyHidden={hiddenIds.size > 0}
      onFocus={focus}
      onExpand={toggleExpanded}
      onExpandAll={expandAll}
      onHide={setHiddenFromCanvas}
      onShowAll={showAllOnCanvas}
      onFit={fitCanvas}
    />
  ), [
    expanded, expandAll, fitCanvas, focus, focusedId, hiddenIds, menuNode, setHiddenFromCanvas,
    showAllOnCanvas, snapshot, toggleExpanded,
  ]);

  const outlineKey = useCallback((event: ReactKeyboardEvent<HTMLDivElement>) => {
    const move = vi.outlineKey(rows, selectedId, event.key);
    if (!move) return;
    event.preventDefault();
    if (move.select) select(move.select);
    if (move.expand) toggleExpanded(move.expand, true);
    if (move.collapse) toggleExpanded(move.collapse, false);
  }, [rows, select, selectedId, toggleExpanded]);

  // MARK: Attributes

  const selectedNode = snapshot && selectedId ? snapshot.byId.get(selectedId) ?? null : null;
  const [attributes, setAttributes] = useState<{ id: string; sections?: vi.DetailSection[]; error?: string } | null>(null);
  const attributeCache = useRef(new Map<string, vi.DetailSection[]>());
  useEffect(() => {
    attributeCache.current = new Map();
  }, [snapshot]);
  useEffect(() => {
    if (!snapshot || !selectedNode || snapshot.content !== 'views' || !attributesOffered || selectedNode.viewId === null) {
      setAttributes(null);
      return undefined;
    }
    const id = selectedNode.id;
    const cached = attributeCache.current.get(id);
    if (cached) {
      setAttributes({ id, sections: cached });
      return undefined;
    }
    let cancelled = false;
    setAttributes({ id });
    call('lookin_view_attributes', {
      ...(snapshot.bundleId ? { bundle_id: snapshot.bundleId } : {}),
      id: `#${selectedNode.viewId}`,
      format: 'json',
    })
      .then((result) => {
        const sections = vi.parseAttributes(result);
        attributeCache.current.set(id, sections);
        if (!cancelled) setAttributes({ id, sections });
      })
      .catch((error) => {
        if (!cancelled) setAttributes({ id, error: errorMessage(error) });
      });
    return () => {
      cancelled = true;
    };
  }, [attributesOffered, call, selectedNode, snapshot]);

  // MARK: Keys

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest('input, textarea, [role="menu"], [role="listbox"], [role="dialog"]:not(.view-inspector)')) return;
      if (selectedId) setSelectedId(null);
      else onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose, selectedId]);

  // MARK: Layout

  const title = loaded && state.phase === 'loaded' ? loaded.snapshot.appName : 'View Inspector';
  const subtitle = loaded && state.phase === 'loaded'
    ? [deviceName, loaded.snapshot.content === 'views' ? 'Views' : 'Accessibility Elements', formatTime(loaded.capturedAt)].join(' · ')
    : deviceName;
  const appOptions = useMemo(() => apps.map((app) => ({
    value: app.bundleId ?? app.displayName,
    label: app.inBackground && !app.foreground ? `${vi.appTitle(app)} (Background)` : vi.appTitle(app),
  })), [apps]);
  const note: Note | null = loaded && state.phase === 'loaded' && !noteDismissed
    ? loaded.note ?? (loaded.snapshot.omitted > 0
      ? { text: `Showing the first ${loaded.snapshot.nodes.length} views; ${loaded.snapshot.omitted} more were left out.` }
      : null)
    : null;
  const ready = Boolean(snapshot);

  return (
    <div className="view-inspector" role="dialog" aria-modal="true" aria-label="View Inspector">
      <header className="vi-toolbar">
        <div className="min-w-0 flex flex-col justify-center">
          <h2 className="text-[13px] font-semibold leading-tight text-primary truncate">{title}</h2>
          <p className="text-[11px] leading-tight text-secondary truncate mt-0.5">{subtitle}</p>
        </div>
        {appOptions.length > 1 && (
          <MacSelect
            ariaLabel="App"
            variant="inline"
            align="start"
            value={appId}
            options={appOptions}
            className="max-w-[200px]"
            onValueChange={(value) => {
              setAppId(value);
              void load(value);
            }}
          />
        )}

        <div className="flex flex-none items-center gap-2 ml-auto">
          <MacTooltip label="Reload">
            <button
              type="button"
              className="glass-button"
              aria-label="Reload"
              disabled={!running || state.phase === 'loading' || reloading}
              onClick={reload}
            >
              <RefreshCw className={`w-4 h-4 ${reloading ? 'animate-spin' : ''}`} strokeWidth={1.8} aria-hidden />
            </button>
          </MacTooltip>

          <div className="w-[92px]" hidden={!ready}>
            <MacSegmentedControl<Mode>
              ariaLabel="Canvas"
              value={mode}
              options={[{ value: '2D', label: '2D' }, { value: '3D', label: '3D' }]}
              onChange={setMode}
            />
          </div>

          <div className="capsule titlebar-capsule vi-zoom" role="group" aria-label="Zoom" hidden={!ready}>
            <MacTooltip label="Zoom Out">
              <button type="button" className="capsule-button" aria-label="Zoom Out" onClick={() => canvasApi.current?.zoomBy(1 / ZOOM_STEP)}>
                <MinusGlyph />
              </button>
            </MacTooltip>
            <MacSlider
              ariaLabel="Zoom"
              ariaValueText={`${Math.round(cameraInfo.zoom * 100)}%`}
              className="w-[72px] mx-1"
              value={Math.log2(cameraInfo.zoom)}
              min={Math.log2(vi.ZOOM_RANGE[0])}
              max={Math.log2(vi.ZOOM_RANGE[1])}
              step={0.01}
              onValueChange={(value) => canvasApi.current?.zoomTo(2 ** value)}
            />
            <MacTooltip label="Zoom In">
              <button type="button" className="capsule-button" aria-label="Zoom In" onClick={() => canvasApi.current?.zoomBy(ZOOM_STEP)}>
                <PlusGlyph />
              </button>
            </MacTooltip>
            <MacMenu
              trigger={(
                <button type="button" className="capsule-button vi-zoom-menu" aria-label="Zoom Options" title="Zoom Options">
                  <span className="text-[11px] tabular-nums">{Math.round(cameraInfo.zoom * 100)}%</span>
                </button>
              )}
            >
              <MacMenuItem label="Actual Size" onClick={() => canvasApi.current?.zoomTo(1)} />
              <MacMenuItem label="Zoom to Fit" onClick={() => canvasApi.current?.fit(true)} />
              <MacMenuSeparator />
              <MacMenuItem label="Reset View" onClick={() => canvasApi.current?.reset()} />
            </MacMenu>
          </div>

          <div className="capsule titlebar-capsule" hidden={!ready}>
            <DisplayOptions
              mode={mode}
              spacing={cameraInfo.spacing}
              onSpacing={(value) => canvasApi.current?.setSpacing(value)}
              levels={[lowest, highest]}
              maxLevel={maxLevel}
              onLevel={(end, value) => setLevelRange(vi.withLevel(levelRange, end, value, maxLevel))}
              onAllLevels={() => setLevelRange(null)}
              showHidden={showHidden}
              onShowHidden={setShowHidden}
              showClipped={showClipped}
              onShowClipped={setShowClipped}
              wireframes={wireframes}
              onWireframes={setWireframes}
              hiddenCount={hiddenIds.size}
              onShowAllLayers={() => setHiddenIds(new Set())}
            />
          </div>

          <MacTooltip label={inspectorShown ? 'Hide Inspector' : 'Show Inspector'}>
            <button
              type="button"
              className="glass-button"
              aria-label={inspectorShown ? 'Hide Inspector' : 'Show Inspector'}
              aria-pressed={inspectorShown}
              hidden={!ready}
              onClick={() => setInspectorShown((shown) => !shown)}
            >
              <PanelRight className="w-4 h-4" strokeWidth={1.8} aria-hidden />
            </button>
          </MacTooltip>

          <button type="button" className="push-button primary" onClick={onClose}>Done</button>
        </div>
      </header>

      {snapshot && scene && loaded ? (
        <div className={`vi-body ${inspectorShown ? '' : 'vi-no-inspector'}`}>
          <aside className="vi-outline" aria-label="Views">
            <div className="flex items-center gap-2 p-2 border-b border-separator">
              <MacFilterField
                value={outlineFilter}
                placeholder="Filter by class, text or address"
                ariaLabel="Filter the views"
                onChange={setOutlineFilter}
              />
            </div>
            <Outline
              rows={rows}
              selectedId={selectedId}
              onSelect={select}
              onToggle={toggleExpanded}
              onToggleAll={expandAll}
              hiddenIds={hiddenIds}
              onHide={setHiddenFromCanvas}
              onMenu={setMenuId}
              menu={nodeMenu}
              onHover={setHoveredId}
              onKeyDown={outlineKey}
              label={snapshot.content === 'views' ? 'Views' : 'Accessibility elements'}
            />
            <p className="vi-outline-footer">
              {snapshot.content === 'views' ? `${visibleCount} views` : `${visibleCount} elements`}
              {outlineFilter && ` · ${rows.filter((row) => row.matches).length} match`}
            </p>
          </aside>

          <section className="vi-center" aria-label="Canvas">
            <PathBar
              snapshot={snapshot}
              selectedId={selectedId}
              focusedId={focusedId}
              onSelect={select}
              onShowAll={() => focus(null)}
            />
            {note && (
              <div className="vi-note">
                <Info className="w-3.5 h-3.5 flex-none mt-px" strokeWidth={1.8} aria-hidden />
                <div className="min-w-0 flex-1">
                  <p>{note.text}</p>
                  {note.detail && <p className="text-tertiary mt-0.5">{note.detail}</p>}
                </div>
                <button type="button" className="vi-note-close" aria-label="Hide Note" onClick={() => setNoteDismissed(true)}>
                  <X className="w-3 h-3" strokeWidth={2.2} aria-hidden />
                </button>
              </div>
            )}
            <InspectorCanvas
              snapshot={snapshot}
              items={scene.items}
              lowestLevel={lowest}
              highestLevel={highest}
              screenshotUrl={loaded.screenshotUrl}
              images={images}
              mode={mode}
              wireframes={wireframes || (snapshot.content === 'views' && !imagesOffered)}
              loadingImages={loadingImages}
              selectedId={canvasSelectedId}
              hoveredId={canvasHoveredId}
              onSelect={select}
              onOpen={openOnCanvas}
              onMenu={setMenuId}
              menu={nodeMenu}
              onCamera={setCameraInfo}
              apiRef={canvasApi}
            />
            {(reloading || loadingImages) && (
              <span className="vi-busy" title={reloading ? 'Reloading' : 'Loading the views’ images'}>
                <LoaderCircle className="w-4 h-4 animate-spin" strokeWidth={2} aria-hidden />
                <span className="visually-hidden">{reloading ? 'Reloading' : 'Loading the views’ images'}</span>
              </span>
            )}
          </section>

          {inspectorShown && (
            <aside className="vi-inspector" aria-label="Inspector">
              {selectedNode ? (
                <NodeDetails
                  key={selectedNode.id}
                  snapshot={snapshot}
                  node={selectedNode}
                  level={scene.levels.get(selectedNode.id)}
                  attributes={attributes?.id === selectedNode.id ? attributes : null}
                  attributesOffered={attributesOffered}
                  onSelect={select}
                />
              ) : (
                <Unavailable
                  title="No Selection"
                  message={`Click ${snapshot.content === 'views' ? 'a view' : 'an element'} on the canvas or in the list.`}
                />
              )}
            </aside>
          )}
        </div>
      ) : (
        <div className="vi-empty">
          <EmptyState state={state} deviceName={deviceName} onRetry={reload} />
        </div>
      )}
    </div>
  );
}

function MinusGlyph() {
  return <svg className="icon w-3.5 h-3.5" viewBox="0 0 16 16" aria-hidden><path d="M3.5 8h9" /></svg>;
}

function PlusGlyph() {
  return <svg className="icon w-3.5 h-3.5" viewBox="0 0 16 16" aria-hidden><path d="M3.5 8h9M8 3.5v9" /></svg>;
}

function EmptyState({ state, deviceName, onRetry }: { state: LoadState; deviceName: string; onRetry: () => void }) {
  switch (state.phase) {
    case 'loading':
    case 'loaded':
      return (
        <div className="vi-unavailable" role="status">
          <LoaderCircle className="w-7 h-7 animate-spin text-secondary" strokeWidth={1.8} aria-hidden />
          <p className="text-[13px] text-secondary">Reading the view hierarchy…</p>
        </div>
      );
    case 'noTarget':
      return <Unavailable icon={<SquareDashed />} title="No App to Inspect" message={state.message} onRetry={onRetry} />;
    case 'background':
      return <Unavailable icon={<MoonStar />} title={`${state.name} Is in the Background`} message={state.message} onRetry={onRetry} />;
    case 'failed':
      return <Unavailable icon={<TriangleAlert />} title="The Views Could Not Be Read" message={state.message} onRetry={onRetry} />;
    case 'notRunning':
      return <Unavailable icon={<Smartphone />} title="Device Not Running" message={`Start ${deviceName} to inspect its views.`} />;
    case 'disconnected':
      return (
        <Unavailable
          icon={<Layers />}
          title="Not Connected to Tether"
          message="The views are read again when the page reconnects."
          onRetry={onRetry}
        />
      );
    case 'unavailable':
      return (
        <Unavailable
          icon={<Layers />}
          title="View Inspection Is Off"
          message="Tether on the Mac doesn’t offer this page the tools that read views or accessibility elements."
        />
      );
  }
}

function Unavailable({ icon, title, message, onRetry }: { icon?: ReactNode; title: string; message: string; onRetry?: () => void }) {
  return (
    <div className="vi-unavailable">
      {icon && <span className="vi-unavailable-icon" aria-hidden>{icon}</span>}
      <h3 className="text-[15px] font-semibold text-primary">{title}</h3>
      <p className="text-[12px] text-secondary max-w-[380px] text-center">{message}</p>
      {onRetry && <button type="button" className="push-button mt-1" onClick={onRetry}>Try Again</button>}
    </div>
  );
}

function DisplayOptions({
  mode,
  spacing,
  onSpacing,
  levels,
  maxLevel,
  onLevel,
  onAllLevels,
  showHidden,
  onShowHidden,
  showClipped,
  onShowClipped,
  wireframes,
  onWireframes,
  hiddenCount,
  onShowAllLayers,
}: {
  mode: Mode;
  spacing: number;
  onSpacing: (value: number) => void;
  /** The farthest and nearest level drawn, of 0 to `maxLevel`. */
  levels: readonly [number, number];
  maxLevel: number;
  onLevel: (end: 'farthest' | 'nearest', value: number) => void;
  onAllLevels: () => void;
  showHidden: boolean;
  onShowHidden: (value: boolean) => void;
  showClipped: boolean;
  onShowClipped: (value: boolean) => void;
  wireframes: boolean;
  onWireframes: (value: boolean) => void;
  /** How many views the person hid from the canvas. */
  hiddenCount: number;
  onShowAllLayers: () => void;
}) {
  return (
    <Popover.Root modal={false}>
      <Popover.Trigger type="button" className="capsule-button" aria-label="Display Options" title="Display Options">
        <SlidersHorizontal className="w-4 h-4" strokeWidth={1.8} aria-hidden />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner align="end" sideOffset={8} className="z-50 outline-none">
          <Popover.Popup className="mac-popover w-[260px] p-3 flex flex-col gap-2 outline-none">
            <div className="mac-card px-2.5 divide-y divide-separator">
              <label className="flex flex-col gap-1.5 py-2">
                <span className="flex justify-between text-[12px] text-primary">
                  Layer Spacing
                  <span className="text-secondary tabular-nums">{Math.round(spacing)} pt</span>
                </span>
                <MacSlider
                  ariaLabel="Layer Spacing"
                  value={spacing}
                  min={vi.SPACING_RANGE[0]}
                  max={vi.SPACING_RANGE[1]}
                  step={1}
                  disabled={mode === '2D'}
                  onValueChange={onSpacing}
                />
              </label>
              <MacStepper
                label="Farthest Level"
                value={levels[0]}
                min={0}
                max={maxLevel}
                disabled={maxLevel === 0}
                onValueChange={(value) => onLevel('farthest', value)}
              />
              <MacStepper
                label="Nearest Level"
                value={levels[1]}
                min={0}
                max={maxLevel}
                disabled={maxLevel === 0}
                onValueChange={(value) => onLevel('nearest', value)}
              />
              <div className="py-2">
                <button
                  type="button"
                  className="push-button w-full"
                  disabled={levels[0] === 0 && levels[1] === maxLevel}
                  onClick={onAllLevels}
                >
                  Show All Levels
                </button>
              </div>
            </div>
            <div className="mac-card px-2.5 divide-y divide-separator">
              <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                <span className="text-[12px] text-primary">Show Hidden Views</span>
                <MacSwitch ariaLabel="Show Hidden Views" checked={showHidden} onCheckedChange={onShowHidden} />
              </div>
              <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                <span className="text-[12px] text-primary">Show Clipped Content</span>
                <MacSwitch ariaLabel="Show Clipped Content" checked={showClipped} onCheckedChange={onShowClipped} />
              </div>
              <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
                <span className="text-[12px] text-primary">Wireframes</span>
                <MacSwitch ariaLabel="Wireframes" checked={wireframes} onCheckedChange={onWireframes} />
              </div>
            </div>
            {hiddenCount > 0 && (
              <button type="button" className="push-button w-full" onClick={onShowAllLayers}>
                {hiddenCount === 1 ? 'Show 1 View Hidden From the Canvas' : `Show ${hiddenCount} Views Hidden From the Canvas`}
              </button>
            )}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

// MARK: Outline

/** One view in the outline. It takes the row's values one by one, not the row, because the rows
 * are made anew whenever one opens or closes: only a row that changed is drawn again. */
const OutlineRowView = memo(function OutlineRowView({
  node,
  depth,
  hasChildren,
  expanded,
  matches,
  selected,
  offCanvas,
  onSelect,
  onToggle,
  onToggleAll,
  onHide,
  onHover,
}: vi.OutlineRow & {
  selected: boolean;
  /** Hidden from the canvas. */
  offCanvas: boolean;
  onSelect: (id: string) => void;
  onToggle: (id: string) => void;
  onToggleAll: (id: string, open: boolean) => void;
  onHide: (id: string, hidden: boolean) => void;
  onHover: (id: string | null) => void;
}) {
  const KindIcon = KIND_ICONS[node.kind];
  const reason = hiddenReason(node);
  return (
    <div
      id={`vi-row-${node.id}`}
      data-id={node.id}
      role="treeitem"
      aria-level={depth + 1}
      aria-selected={selected}
      aria-expanded={hasChildren ? expanded : undefined}
      className={`vi-row ${matches ? '' : 'vi-row-context'} ${reason ? 'vi-row-hidden' : ''} ${offCanvas ? 'vi-row-off-canvas' : ''}`}
      style={{ '--indent': `${vi.outlineIndent(depth)}px` } as CSSProperties}
      onClick={() => onSelect(node.id)}
      onPointerEnter={() => onHover(node.id)}
    >
      <button
        type="button"
        tabIndex={-1}
        className={`vi-disclosure ${hasChildren ? '' : 'vi-disclosure-none'}`}
        aria-label={expanded ? 'Collapse' : 'Expand'}
        aria-hidden={!hasChildren || undefined}
        disabled={!hasChildren}
        onClick={(event) => {
          event.stopPropagation();
          if (event.altKey) onToggleAll(node.id, !expanded);
          else onToggle(node.id);
        }}
      >
        <ChevronRight className={`w-3 h-3 transition-transform ${expanded ? 'rotate-90' : ''}`} strokeWidth={2.2} aria-hidden />
      </button>
      <KindIcon className={`vi-kind vi-kind-${KIND_TINTS[node.kind]}`} strokeWidth={1.8} aria-hidden />
      <span className="vi-row-text">
        <span className="vi-row-class">{node.className}</span>
        {node.subtitle && <span className="vi-row-subtitle">{node.subtitle}</span>}
      </span>
      {reason && (
        <span className="vi-row-mark" title={reason}>
          <EyeOff className="w-3 h-3" strokeWidth={1.9} aria-hidden />
          <span className="visually-hidden">{reason}</span>
        </span>
      )}
      <button
        type="button"
        tabIndex={-1}
        className="vi-row-eye"
        aria-label={offCanvas ? 'Show on Canvas' : 'Hide From Canvas'}
        title={offCanvas ? 'Show on Canvas' : 'Hide From Canvas'}
        aria-pressed={offCanvas}
        onClick={(event) => {
          event.stopPropagation();
          onHide(node.id, !offCanvas);
        }}
      >
        {offCanvas
          ? <EyeOff className="w-3 h-3" strokeWidth={1.9} aria-hidden />
          : <Eye className="w-3 h-3" strokeWidth={1.9} aria-hidden />}
      </button>
    </div>
  );
});

const Outline = memo(function Outline({
  rows,
  selectedId,
  onSelect,
  onToggle,
  onToggleAll,
  hiddenIds,
  onHide,
  onMenu,
  menu,
  onHover,
  onKeyDown,
  label,
}: {
  rows: vi.OutlineRow[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onToggle: (id: string) => void;
  /** Option-click on a disclosure: the node and everything inside it. */
  onToggleAll: (id: string, open: boolean) => void;
  /** The views hidden from the canvas. */
  hiddenIds: ReadonlySet<string>;
  onHide: (id: string, hidden: boolean) => void;
  /** The row a secondary click is on, for `menu`. */
  onMenu: (id: string | null) => void;
  menu: ReactNode;
  onHover: (id: string | null) => void;
  onKeyDown: (event: ReactKeyboardEvent<HTMLDivElement>) => void;
  label: string;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!selectedId) return;
    const row = listRef.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(selectedId)}"]`);
    row?.scrollIntoView({ block: 'nearest' });
  }, [selectedId, rows]);

  const list = (
    <div
      ref={listRef}
      className="vi-outline-list thin-scroll"
      role="tree"
      aria-label={label}
      tabIndex={0}
      aria-activedescendant={selectedId ? `vi-row-${selectedId}` : undefined}
      onKeyDown={onKeyDown}
      onPointerLeave={() => onHover(null)}
      onContextMenu={(event) => {
        onMenu((event.target as HTMLElement).closest<HTMLElement>('[data-id]')?.dataset.id ?? null);
      }}
    >
      {rows.map((row) => (
        <OutlineRowView
          key={row.node.id}
          node={row.node}
          depth={row.depth}
          hasChildren={row.hasChildren}
          expanded={row.expanded}
          matches={row.matches}
          selected={row.node.id === selectedId}
          offCanvas={hiddenIds.has(row.node.id)}
          onSelect={onSelect}
          onToggle={onToggle}
          onToggleAll={onToggleAll}
          onHide={onHide}
          onHover={onHover}
        />
      ))}
    </div>
  );
  return <MacContextMenu trigger={list}>{menu}</MacContextMenu>;
});

/** What a secondary click on a view offers, on the canvas and in the outline. */
function NodeMenu({
  node,
  content,
  expanded,
  focused,
  anyFocus,
  hiddenFromCanvas,
  anyHidden,
  onFocus,
  onExpand,
  onExpandAll,
  onHide,
  onShowAll,
  onFit,
}: {
  /** The view clicked, or null for the canvas's background. */
  node: vi.InspectorNode | null;
  content: vi.InspectorSnapshot['content'];
  expanded: boolean;
  focused: boolean;
  anyFocus: boolean;
  hiddenFromCanvas: boolean;
  anyHidden: boolean;
  onFocus: (id: string | null) => void;
  onExpand: (id: string, open: boolean) => void;
  onExpandAll: (id: string, open: boolean) => void;
  onHide: (id: string, hidden: boolean) => void;
  onShowAll: () => void;
  onFit: () => void;
}) {
  const copy = (text: string) => {
    // The clipboard needs a secure page; without one the item does nothing.
    void navigator.clipboard?.writeText(text).catch(() => undefined);
  };
  const everything = content === 'views' ? 'Show All Views' : 'Show All Elements';
  if (!node) {
    return (
      <>
        <MacMenuItem label="Zoom to Fit" onClick={onFit} />
        <MacMenuItem label={everything} disabled={!anyFocus} onClick={() => onFocus(null)} />
        <MacMenuItem label="Show Everything Hidden From the Canvas" disabled={!anyHidden} onClick={onShowAll} />
      </>
    );
  }
  const hasChildren = node.childIds.length > 0;
  return (
    <>
      {focused
        ? <MacMenuItem label={everything} onClick={() => onFocus(null)} />
        : <MacMenuItem label={content === 'views' ? 'Focus on This View' : 'Focus on This Element'} onClick={() => onFocus(node.id)} />}
      {anyFocus && !focused && <MacMenuItem label={everything} onClick={() => onFocus(null)} />}
      <MacMenuSeparator />
      <MacMenuItem label={expanded ? 'Collapse' : 'Expand'} disabled={!hasChildren} onClick={() => onExpand(node.id, !expanded)} />
      <MacMenuItem label="Expand Everything Inside" disabled={!hasChildren} onClick={() => onExpandAll(node.id, true)} />
      <MacMenuItem label="Collapse Everything Inside" disabled={!hasChildren} onClick={() => onExpandAll(node.id, false)} />
      <MacMenuSeparator />
      <MacMenuItem
        label={hiddenFromCanvas ? 'Show on Canvas' : 'Hide From Canvas'}
        onClick={() => onHide(node.id, !hiddenFromCanvas)}
      />
      <MacMenuItem label="Show Everything Hidden From the Canvas" disabled={!anyHidden} onClick={onShowAll} />
      <MacMenuSeparator />
      <MacMenuItem label={content === 'views' ? 'Copy Class Name' : 'Copy Role'} onClick={() => copy(node.className)} />
      <MacMenuItem label="Copy Text" disabled={!node.subtitle} onClick={() => copy(node.subtitle ?? '')} />
    </>
  );
}

function PathBar({
  snapshot,
  selectedId,
  focusedId,
  onSelect,
  onShowAll,
}: {
  snapshot: vi.InspectorSnapshot;
  selectedId: string | null;
  /** The view the canvas is narrowed to. */
  focusedId: string | null;
  onSelect: (id: string) => void;
  onShowAll: () => void;
}) {
  const node = selectedId ? snapshot.byId.get(selectedId) : undefined;
  const path = node ? [...vi.ancestorsOf(snapshot, node.id).reverse(), node] : [];
  const barRef = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const bar = barRef.current;
    if (bar) bar.scrollLeft = bar.scrollWidth;
  }, [selectedId]);
  return (
    <div className="vi-path-bar">
      {focusedId && (
        <button type="button" className="vi-path-back" onClick={onShowAll}>
          <ChevronLeft className="w-3 h-3" strokeWidth={2.2} aria-hidden />
          {snapshot.content === 'views' ? 'All Views' : 'All Elements'}
        </button>
      )}
    <nav ref={barRef} className="vi-path no-scrollbar" aria-label="Path">
      {path.length === 0 && <span className="text-tertiary">No Selection</span>}
      {path.map((item, index) => {
        const KindIcon = KIND_ICONS[item.kind];
        return (
          <span key={item.id} className="flex items-center gap-1 flex-none">
            {index > 0 && <ChevronRight className="w-3 h-3 text-tertiary" strokeWidth={2} aria-hidden />}
            <button
              type="button"
              className={`vi-path-item ${item.id === selectedId ? 'text-primary' : ''}`}
              aria-current={item.id === selectedId ? 'true' : undefined}
              onClick={() => onSelect(item.id)}
            >
              <KindIcon className="w-3 h-3 flex-none" strokeWidth={1.9} aria-hidden />
              {item.className}
            </button>
          </span>
        );
      })}
    </nav>
    </div>
  );
}

// MARK: Inspector

function NodeDetails({
  snapshot,
  node,
  level,
  attributes,
  attributesOffered,
  onSelect,
}: {
  snapshot: vi.InspectorSnapshot;
  node: vi.InspectorNode;
  /** The canvas's plane for the node, when it draws it. */
  level: number | undefined;
  attributes: { sections?: vi.DetailSection[]; error?: string } | null;
  attributesOffered: boolean;
  onSelect: (id: string) => void;
}) {
  const [filter, setFilter] = useState('');
  const KindIcon = KIND_ICONS[node.kind];
  const sections = useMemo(() => {
    const all = [vi.identitySection(snapshot, node, level)];
    if (snapshot.content === 'elements') all.push(...vi.elementSections(node));
    else if (attributes?.sections) all.push(...attributes.sections);
    return vi.filterSections(all, filter);
  }, [attributes, filter, level, node, snapshot]);
  const loading = snapshot.content === 'views' && attributesOffered && !attributes?.sections && !attributes?.error;

  return (
    <div className="flex flex-col min-h-0 h-full">
      <div className="flex items-start gap-2 px-3 pt-3 pb-2">
        <span className="vi-inspector-icon"><KindIcon className="w-4 h-4" strokeWidth={1.8} aria-hidden /></span>
        <div className="min-w-0">
          <h3 className="text-[13px] font-semibold text-primary truncate">{node.className}</h3>
          <p className="text-[11px] text-secondary truncate">{node.subtitle ?? (node.viewId !== null ? `#${node.viewId}` : node.id)}</p>
        </div>
      </div>
      <div className="px-3 pb-2">
        <MacFilterField value={filter} placeholder="Filter Properties" ariaLabel="Filter Properties" onChange={setFilter} />
      </div>
      <div className="flex-1 min-h-0 overflow-y-auto thin-scroll px-3 pb-3 flex flex-col gap-2">
        {sections.map((section) => (
          <MacCollapsibleCard key={section.id} title={section.title} defaultOpen>
            <dl className="vi-detail-grid">
              {section.rows.map((row) => (
                <DetailRowView key={row.id} row={row} onSelect={onSelect} />
              ))}
            </dl>
          </MacCollapsibleCard>
        ))}
        {loading && (
          <p className="flex items-center gap-1.5 text-[11px] text-secondary px-1">
            <LoaderCircle className="w-3.5 h-3.5 animate-spin" strokeWidth={2} aria-hidden />
            Reading the attributes…
          </p>
        )}
        {attributes?.error && (
          <p className="flex items-start gap-1.5 text-[11px] text-secondary px-1">
            <TriangleAlert className="w-3.5 h-3.5 flex-none text-warning" strokeWidth={2} aria-hidden />
            {attributes.error}
          </p>
        )}
        {filter && sections.length === 0 && <p className="text-[11px] text-secondary px-1">No properties match.</p>}
      </div>
    </div>
  );
}

function DetailRowView({ row, onSelect }: { row: vi.DetailRow; onSelect: (id: string) => void }) {
  const color = row.color;
  if (row.rect) {
    const { x, y, width, height } = row.rect;
    return (
      <>
        <dt>{row.title}</dt>
        <dd className="vi-rect" aria-label={row.value}>
          {([['X', x], ['Y', y], ['W', width], ['H', height]] as const).map(([letter, value]) => (
            <span key={letter} className="vi-rect-field">
              <span className="vi-rect-letter" aria-hidden>{letter}</span>
              <span>{vi.formatNumber(value)}</span>
            </span>
          ))}
        </dd>
      </>
    );
  }
  if (row.flag !== undefined) {
    return (
      <>
        <dt>{row.title}</dt>
        <dd className="vi-flag">
          {row.flag
            ? <Check className="w-3.5 h-3.5 text-accent-text" strokeWidth={2.4} aria-hidden />
            : <Minus className="w-3.5 h-3.5 text-tertiary" strokeWidth={2.2} aria-hidden />}
          <span className="visually-hidden">{row.value}</span>
        </dd>
      </>
    );
  }
  return (
    <>
      <dt>{row.title}</dt>
      <dd>
        {color && (
          <span
            className="vi-swatch"
            style={{ backgroundColor: `rgb(${color.red * 255} ${color.green * 255} ${color.blue * 255} / ${color.alpha})` }}
            aria-hidden
          />
        )}
        {row.linkedId ? (
          <button type="button" className="vi-link" onClick={() => onSelect(row.linkedId as string)}>{row.value}</button>
        ) : (
          <span>{row.value}</span>
        )}
      </dd>
    </>
  );
}

// MARK: Canvas

interface CanvasApi {
  zoomBy: (factor: number) => void;
  zoomTo: (zoom: number) => void;
  fit: (animated: boolean) => void;
  reset: () => void;
  setSpacing: (spacing: number) => void;
}

interface InspectorCanvasProps {
  snapshot: vi.InspectorSnapshot;
  items: vi.SceneItem[];
  lowestLevel: number;
  highestLevel: number;
  screenshotUrl: string | null;
  images: Map<string, string>;
  mode: Mode;
  wireframes: boolean;
  /** Views without a picture yet are outlined while theirs is on its way. */
  loadingImages: boolean;
  selectedId: string | null;
  hoveredId: string | null;
  onSelect: (id: string | null) => void;
  /** A double-click on an item. */
  onOpen: (id: string) => void;
  /** The item a secondary click is on (null: the background), for `menu`. */
  onMenu: (id: string | null) => void;
  menu: ReactNode;
  onCamera: (info: { zoom: number; spacing: number }) => void;
  apiRef: RefObject<CanvasApi | null>;
}

function union(rects: Rect[]): Rect | null {
  if (rects.length === 0) return null;
  let left = Infinity;
  let top = Infinity;
  let right = -Infinity;
  let bottom = -Infinity;
  for (const rect of rects) {
    left = Math.min(left, rect.x);
    top = Math.min(top, rect.y);
    right = Math.max(right, rect.x + rect.width);
    bottom = Math.max(bottom, rect.y + rect.height);
  }
  return { x: left, y: top, width: right - left, height: bottom - top };
}

function InspectorCanvas({
  snapshot,
  items,
  lowestLevel,
  highestLevel,
  screenshotUrl,
  images,
  mode,
  wireframes,
  loadingImages,
  selectedId,
  hoveredId,
  onSelect,
  onOpen,
  onMenu,
  menu,
  onCamera,
  apiRef,
}: InspectorCanvasProps) {
  const hostRef = useRef<HTMLDivElement>(null);
  const layerEls = useRef(new Map<string, HTMLDivElement>());
  const viewSize = useRef<Size>({ width: 0, height: 0 });
  const camera = useRef<vi.Camera>(vi.EXPLODED);
  const spacing3D = useRef(vi.EXPLODED.spacing);
  const frame = useRef(0);
  const animation = useRef(0);
  const orderKey = useRef('');
  const hoverEl = useRef<HTMLDivElement | null>(null);
  const fittedOnce = useRef<vi.InspectorSnapshot | null>(null);
  const modeRef = useRef(mode);
  // Whether the camera is still where fitting put it, so a change of what is drawn fits again.
  const isFitted = useRef(true);
  const onCameraRef = useRef(onCamera);
  onCameraRef.current = onCamera;

  const itemsRef = useRef(items);
  itemsRef.current = items;
  // The level each item is drawn on now: its own, or on the way there after the outline opened
  // or closed a view.
  const shownLevels = useRef(new Map<string, number>());
  const levelAnimation = useRef(0);
  const drawnItems = useRef<{ snapshot: vi.InspectorSnapshot; items: vi.SceneItem[] } | null>(null);
  // Whether the person set the spread; until then it follows the number of levels.
  const spacingSet = useRef(false);
  const measureRef = useRef<SVGSVGElement>(null);
  const measuring = useRef(false);
  const hoverId = useRef<string | null>(null);
  const selectedRef = useRef(selectedId);
  selectedRef.current = selectedId;

  const levels = useMemo<readonly [number, number]>(() => [lowestLevel, highestLevel], [highestLevel, lowestLevel]);
  const levelsRef = useRef(levels);
  levelsRef.current = levels;
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const scene = useMemo(() => union(items.map((item) => item.frame)), [items]);

  const projectionFor = useCallback((cam: vi.Camera): vi.Projection => ({
    camera: cam, content: snapshot.screen, view: viewSize.current, levels, scene,
  }), [levels, scene, snapshot.screen]);
  const projectionRef = useRef(projectionFor);
  projectionRef.current = projectionFor;

  // Option held: the distances from the selected item to the one under the pointer, drawn on
  // the selected item's plane.
  const drawMeasure = (projection: vi.Projection) => {
    const svg = measureRef.current;
    if (!svg) return;
    const find = (id: string | null) => (id ? itemsRef.current.find((item) => item.id === id) ?? null : null);
    const selected = find(selectedRef.current);
    const other = find(hoverId.current);
    const active = measuring.current && !drag.current?.moved && selected !== null && other !== null && selected !== other;
    hostRef.current?.toggleAttribute('data-measuring', measuring.current && selected !== null);
    if (!active) {
      if (svg.childElementCount > 0) svg.replaceChildren();
      return;
    }
    const plane = vi.planeTransform(projection, shownLevels.current.get(selected.id) ?? selected.level);
    const make = (name: string, attributes: Record<string, string | number>, text?: string) => {
      const el = document.createElementNS('http://www.w3.org/2000/svg', name);
      for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, String(value));
      if (text !== undefined) el.textContent = text;
      return el;
    };
    const drawn: SVGElement[] = [];
    const labels: SVGElement[] = [];
    for (const line of vi.measureDistances(selected.frame, other.frame)) {
      const from = vi.project(plane, line.from);
      const to = vi.project(plane, line.to);
      if (!from || !to) continue;
      drawn.push(make('line', { x1: from.x, y1: from.y, x2: to.x, y2: to.y, class: 'vi-measure-line' }));
      const text = vi.formatNumber(line.distance);
      const width = text.length * 6.6 + 8;
      const x = (from.x + to.x) / 2;
      const y = (from.y + to.y) / 2;
      labels.push(make('rect', { x: x - width / 2, y: y - 8, width, height: 16, rx: 4, class: 'vi-measure-tag' }));
      labels.push(make('text', { x, y: y + 0.5, class: 'vi-measure-text' }, text));
    }
    svg.replaceChildren(...drawn, ...labels);
  };

  const apply = useCallback(() => {
    frame.current = 0;
    const host = hostRef.current;
    if (!host || viewSize.current.width === 0) return;
    const projection = projectionRef.current(camera.current);
    for (const item of itemsRef.current) {
      const el = layerEls.current.get(item.id);
      if (!el) continue;
      const level = shownLevels.current.get(item.id) ?? item.level;
      el.style.transform = vi.cssMatrix(vi.planeTransform(projection, level, { x: item.frame.x, y: item.frame.y }));
      el.style.visibility = item.level >= projection.levels[0] && item.level <= projection.levels[1] ? '' : 'hidden';
    }
    // Painter's order flips when the stack is seen from behind.
    const ordered = vi.paintersOrder(projection, itemsRef.current);
    const key = `${ordered[0]?.id ?? ''}:${ordered.length}:${ordered[ordered.length - 1]?.id ?? ''}`;
    if (key !== orderKey.current) {
      orderKey.current = key;
      ordered.forEach((item, index) => {
        const el = layerEls.current.get(item.id);
        if (el) el.style.zIndex = String(index + 1);
      });
    }
    // Keep outlines one pixel wide at any zoom.
    host.style.setProperty('--vi-line', `${1 / Math.max(camera.current.zoom, 0.05)}px`);
    drawMeasure(projection);
    onCameraRef.current({ zoom: camera.current.zoom, spacing: modeRef.current === '3D' ? camera.current.spacing : spacing3D.current });
  }, []);

  const schedule = useCallback(() => {
    if (!frame.current) frame.current = requestAnimationFrame(apply);
  }, [apply]);

  const setCamera = useCallback((next: vi.Camera) => {
    camera.current = vi.clampCamera(next);
    if (modeRef.current === '3D') spacing3D.current = camera.current.spacing;
    schedule();
  }, [schedule]);

  /** Until the person sets a spread, open the stack as deep as its levels ask. */
  const adaptSpacing = useCallback(() => {
    if (spacingSet.current) return;
    const [low, high] = levelsRef.current;
    const spacing = vi.defaultSpacing(high - low + 1, snapshotRef.current.screen);
    spacing3D.current = spacing;
    if (modeRef.current === '3D') camera.current = { ...camera.current, spacing };
  }, []);

  const stopAnimation = useCallback(() => {
    if (animation.current) cancelAnimationFrame(animation.current);
    animation.current = 0;
  }, []);

  const animateTo = useCallback((target: vi.Camera, duration = 280) => {
    stopAnimation();
    const start = camera.current;
    const began = performance.now();
    const step = (now: number) => {
      const t = Math.min(1, (now - began) / duration);
      const eased = 1 - (1 - t) ** 3;
      camera.current = vi.clampCamera(vi.interpolateCamera(start, target, eased));
      apply();
      animation.current = t < 1 ? requestAnimationFrame(step) : 0;
    };
    animation.current = requestAnimationFrame(step);
  }, [apply, stopAnimation]);

  const targetFor = useCallback((nextMode: Mode): vi.Camera => {
    isFitted.current = true;
    const angles = nextMode === '3D' ? { ...vi.EXPLODED, spacing: spacing3D.current } : vi.FLAT;
    return vi.fitted(projectionRef.current(angles), itemsRef.current, FIT_MARGIN);
  }, []);

  const center = () => ({ x: viewSize.current.width / 2, y: viewSize.current.height / 2 });

  useEffect(() => {
    apiRef.current = {
      zoomBy: (factor) => {
        isFitted.current = false;
        stopAnimation();
        setCamera(vi.zoomed(projectionRef.current(camera.current), camera.current.zoom * factor, center()));
      },
      zoomTo: (zoom) => {
        isFitted.current = false;
        stopAnimation();
        setCamera(vi.zoomed(projectionRef.current(camera.current), zoom, center()));
      },
      fit: (animated) => {
        isFitted.current = true;
        const target = vi.fitted(projectionRef.current(camera.current), itemsRef.current, FIT_MARGIN);
        if (animated) animateTo(target);
        else setCamera(target);
      },
      reset: () => {
        spacingSet.current = false;
        adaptSpacing();
        animateTo(targetFor(modeRef.current));
      },
      setSpacing: (spacing) => {
        if (modeRef.current !== '3D') return;
        spacingSet.current = true;
        stopAnimation();
        setCamera({ ...camera.current, spacing });
      },
    };
    return () => {
      apiRef.current = null;
    };
  }, [adaptSpacing, animateTo, apiRef, setCamera, stopAnimation, targetFor]);

  // Size: fit the first time the canvas has one, and keep the stack centred as it changes.
  useLayoutEffect(() => {
    const host = hostRef.current;
    if (!host) return undefined;
    const measure = () => {
      const rect = host.getBoundingClientRect();
      viewSize.current = { width: rect.width, height: rect.height };
      if (rect.width > 0 && fittedOnce.current !== snapshot) {
        const last = fittedOnce.current;
        fittedOnce.current = snapshot;
        // A reload of the same app keeps the camera; a first snapshot, another app, another
        // source (views or elements) or another screen size is fitted.
        const same = last !== null && last.content === snapshot.content && last.bundleId === snapshot.bundleId
          && last.appName === snapshot.appName && last.screen.width === snapshot.screen.width
          && last.screen.height === snapshot.screen.height;
        if (!same) {
          adaptSpacing();
          camera.current = targetFor(modeRef.current);
        }
      }
      schedule();
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(host);
    return () => observer.disconnect();
  }, [adaptSpacing, schedule, snapshot, targetFor]);

  useLayoutEffect(() => {
    orderKey.current = '';
    schedule();
  }, [levels, schedule]);

  // What is drawn changed (the outline opened or closed a view, a display option, a reload):
  // slide each item from the level it was on, or its group was on, to its own, and fit again
  // when the camera is still where fitting put it.
  useLayoutEffect(() => {
    const last = drawnItems.current;
    drawnItems.current = { snapshot, items };
    if (levelAnimation.current) cancelAnimationFrame(levelAnimation.current);
    levelAnimation.current = 0;
    orderKey.current = '';
    const before = shownLevels.current;
    const target = new Map(items.map((item) => [item.id, item.level]));
    const starts = new Map<string, number>();
    let moving = false;
    if (last && last.snapshot === snapshot && last.items !== items && !matchMedia('(prefers-reduced-motion: reduce)').matches) {
      for (const item of items) {
        let from = before.get(item.id);
        for (let parent = item.node.parentId; from === undefined && parent; parent = snapshot.byId.get(parent)?.parentId ?? null) {
          from = before.get(parent);
        }
        starts.set(item.id, from ?? item.level);
        moving ||= from !== undefined && from !== item.level;
      }
    }
    if (last && last.items !== items && viewSize.current.width > 0) {
      adaptSpacing();
      if (isFitted.current && last.snapshot === snapshot) {
        animateTo(vi.fitted(projectionRef.current(camera.current), items, FIT_MARGIN));
      }
    }
    if (!moving) {
      shownLevels.current = target;
      schedule();
      return;
    }
    shownLevels.current = starts;
    const began = performance.now();
    const step = (now: number) => {
      const t = Math.min(1, (now - began) / 260);
      const eased = 1 - (1 - t) ** 3;
      const shown = new Map<string, number>();
      for (const [id, to] of target) {
        const from = starts.get(id) ?? to;
        shown.set(id, from + (to - from) * eased);
      }
      shownLevels.current = t < 1 ? shown : target;
      apply();
      levelAnimation.current = t < 1 ? requestAnimationFrame(step) : 0;
    };
    levelAnimation.current = requestAnimationFrame(step);
  }, [adaptSpacing, animateTo, apply, items, schedule, snapshot]);

  useEffect(() => {
    if (modeRef.current === mode) return;
    modeRef.current = mode;
    animateTo(targetFor(mode), 320);
  }, [animateTo, mode, targetFor]);

  useEffect(() => () => {
    if (frame.current) cancelAnimationFrame(frame.current);
    if (levelAnimation.current) cancelAnimationFrame(levelAnimation.current);
    stopAnimation();
  }, [stopAnimation]);

  // Hover from the outline or the pointer.
  const setHover = useCallback((id: string | null) => {
    const el = id ? layerEls.current.get(id) ?? null : null;
    hoverId.current = el ? id : null;
    if (hoverEl.current === el) return;
    hoverEl.current?.removeAttribute('data-hover');
    el?.setAttribute('data-hover', '');
    hoverEl.current = el;
    if (measuring.current) schedule();
  }, [schedule]);
  useEffect(() => setHover(hoveredId), [hoveredId, setHover, items]);
  useEffect(() => schedule(), [schedule, selectedId]);

  // Option held anywhere in the window measures on the canvas.
  useEffect(() => {
    const set = (held: boolean) => {
      if (measuring.current === held) return;
      measuring.current = held;
      schedule();
    };
    const onKey = (event: KeyboardEvent) => set(event.altKey);
    const onBlur = () => set(false);
    window.addEventListener('keydown', onKey);
    window.addEventListener('keyup', onKey);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('keyup', onKey);
      window.removeEventListener('blur', onBlur);
    };
  }, [schedule]);

  // Pointer: drag to orbit (Option-drag, or any drag in 2D, pans), click to select.
  const drag = useRef<{ x: number; y: number; camera: vi.Camera; pan: boolean; moved: boolean; id: number } | null>(null);
  const pointAt = (event: { clientX: number; clientY: number }) => {
    const rect = hostRef.current!.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  };
  const hit = (event: { clientX: number; clientY: number }) =>
    vi.hitTest(projectionRef.current(camera.current), pointAt(event), itemsRef.current);

  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) return;
    stopAnimation();
    hostRef.current?.setPointerCapture(event.pointerId);
    drag.current = {
      x: event.clientX, y: event.clientY, camera: camera.current,
      pan: event.altKey || modeRef.current === '2D', moved: false, id: event.pointerId,
    };
  };
  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (current && current.id === event.pointerId) {
      const dx = event.clientX - current.x;
      const dy = event.clientY - current.y;
      if (!current.moved && Math.hypot(dx, dy) < 3) return;
      if (!current.moved) {
        current.moved = true;
        hostRef.current?.setAttribute('data-dragging', '');
        setHover(null);
        isFitted.current = false;
      }
      setCamera(vi.dragCamera(current.camera, dx, dy, current.pan));
      return;
    }
    if (event.pointerType === 'mouse') {
      if (measuring.current !== event.altKey) {
        measuring.current = event.altKey;
        schedule();
      }
      setHover(hit(event)?.id ?? null);
    }
  };
  const onPointerUp = (event: ReactPointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    drag.current = null;
    hostRef.current?.removeAttribute('data-dragging');
    if (hostRef.current?.hasPointerCapture(event.pointerId)) hostRef.current.releasePointerCapture(event.pointerId);
    if (!current.moved) onSelect(hit(event)?.id ?? null);
  };

  // Wheel: pinch (or Control-scroll) zooms about the pointer; scrolling moves the stack.
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return undefined;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      stopAnimation();
      isFitted.current = false;
      const scale = event.deltaMode === 1 ? 16 : 1;
      if (event.ctrlKey || event.metaKey) {
        const factor = Math.exp(-event.deltaY * scale * 0.01);
        setCamera(vi.zoomed(projectionRef.current(camera.current), camera.current.zoom * factor, pointAt(event)));
      } else {
        setCamera({ ...camera.current, panX: camera.current.panX - event.deltaX * scale, panY: camera.current.panY - event.deltaY * scale });
      }
    };
    host.addEventListener('wheel', onWheel, { passive: false });
    return () => host.removeEventListener('wheel', onWheel);
  }, [setCamera, stopAnimation]);

  const register = useCallback((id: string, el: HTMLDivElement | null) => {
    if (el) layerEls.current.set(id, el);
    else layerEls.current.delete(id);
  }, []);

  const host = (
    <div
      ref={hostRef}
      className={`vi-canvas ${wireframes ? 'show-wireframes' : ''} ${loadingImages ? 'is-loading' : ''}`}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onPointerLeave={(event) => {
        if (!drag.current && event.pointerType === 'mouse') setHover(null);
      }}
      onDoubleClick={(event) => {
        const item = hit(event);
        if (item) onOpen(item.id);
      }}
      onContextMenu={(event) => onMenu(hit(event)?.id ?? null)}
    >
      <Layers3D
        items={items}
        images={images}
        screenshotUrl={screenshotUrl}
        screen={snapshot.screen}
        selectedId={selectedId}
        register={register}
      />
      <svg ref={measureRef} className="vi-measure" aria-hidden />
    </div>
  );
  return <MacContextMenu trigger={host}>{menu}</MacContextMenu>;
}

/** A view's picture placed where the view is, inside something drawn at `within` (screen points). */
function Picture({ url, of, within }: { url: string; of: Rect; within: Rect }) {
  return (
    <img
      src={url}
      alt=""
      draggable={false}
      className="vi-crop"
      style={{ left: of.x - within.x, top: of.y - within.y, width: of.width, height: of.height }}
    />
  );
}

const Layers3D = memo(function Layers3D({
  items,
  images,
  screenshotUrl,
  screen,
  selectedId,
  register,
}: {
  items: vi.SceneItem[];
  images: Map<string, string>;
  screenshotUrl: string | null;
  screen: Size;
  selectedId: string | null;
  register: (id: string, el: HTMLDivElement | null) => void;
}) {
  return (
    <>
      {items.map((item) => {
        const { node, frame } = item;
        // A closed group is one picture of everything inside it; until that comes, or when there
        // is none, its members' own pictures in their places.
        const whole = images.get(item.grouped ? vi.groupImageKey(node.id) : node.id);
        const shot = !whole && screenshotUrl && (item.grouped || node.crop) ? screenshotUrl : null;
        const pieces = item.grouped && !whole && !shot ? item.fragments : null;
        const hasImage = Boolean(whole || shot) || (pieces?.some((piece) => images.has(piece.node.id)) ?? false);
        return (
          <div
            key={node.id}
            ref={(el) => register(node.id, el)}
            className={[
              'vi-layer',
              hasImage ? 'has-image' : '',
              item.grouped ? 'is-group' : '',
              node.id === selectedId ? 'is-selected' : '',
              node.hidden ? 'is-hidden' : '',
            ].join(' ')}
            style={{ width: frame.width, height: frame.height }}
          >
            {whole && <Picture url={whole} of={node.frame} within={frame} />}
            {shot && <Picture url={shot} of={{ x: 0, y: 0, width: screen.width, height: screen.height }} within={frame} />}
            {pieces?.map((piece) => {
              const url = images.get(piece.node.id);
              return (
                <div
                  key={piece.node.id}
                  className={`vi-fragment ${piece.dimmed ? 'is-hidden' : ''}`}
                  style={{ left: piece.frame.x - frame.x, top: piece.frame.y - frame.y, width: piece.frame.width, height: piece.frame.height }}
                >
                  {url && <Picture url={url} of={piece.node.frame} within={piece.frame} />}
                </div>
              );
            })}
          </div>
        );
      })}
    </>
  );
});
