// A separate entry point. This page never pairs, opens a device socket or loads a native tool.
import '../themeBoot.ts';
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { CSPProvider } from '@base-ui/react/csp-provider';
import { LOG_LIMIT, type LogEntry } from '../lib/tools.ts';
import { usePanelWidth } from '../ui/usePanelWidth.ts';
import { DEFAULT_DESIGN_TOOLS, DesignSurface, MeasureLayer } from '../components/DesignSurface.tsx';
import { DesignToolsContent, DesignToolsPopover } from '../components/DesignToolsPopover.tsx';
import { Icon } from '../components/Icon.tsx';
import { ZoomButtons } from '../components/ZoomButtons.tsx';
import { zoomInScale, zoomOutScale } from '../lib/frame.ts';
import { isEditableTarget } from '../lib/shortcuts.ts';
import { MacTooltip, MacTooltipProvider } from '../ui/MacTooltip.tsx';
import type { DesignToolsState, Rect, Size } from '../types.ts';
import { ReviewNotes, usePreviewReview } from './PreviewReview.tsx';
import { PreviewInspector, PreviewSettings } from './PreviewInspector.tsx';
import { previewEvent, type LogLevel } from './diagnostics.ts';
import { displaySearch, layoutFor, reloadSearch, type DeviceSize, type Sheet, type Source } from './preview.ts';
import icon from '../favicon.png';
import './preview.css';

function Tool({ label, onClick, children, pressed, disabled }: {
  label: string; onClick: () => void; children: ReactNode; pressed?: boolean; disabled?: boolean;
}) {
  return (
    <MacTooltip label={label}>
      <button type="button" className="capsule-button" aria-label={label} aria-pressed={pressed}
        disabled={disabled} onClick={onClick}>{children}</button>
    </MacTooltip>
  );
}

function box({ x, y, width, height }: Rect) {
  return { left: x, top: y, width, height };
}

async function readSource(): Promise<Source> {
  const response = await fetch('/preview.json', { cache: 'no-store' });
  if (!response.ok) throw new Error();
  return response.json();
}

function Workspace({ source }: { source: Source }) {
  const swift = source.kind === 'swift';
  const stage = useRef<HTMLDivElement>(null);
  const viewer = useRef<HTMLIFrameElement>(null);
  const [space, setSpace] = useState<Size>({ width: 0, height: 0 });
  const [device, setDevice] = useState<DeviceSize>('phone');
  const [landscape, setLandscape] = useState(false);
  const [frame, setFrame] = useState(true);
  const [inspector, showInspector] = useState(() => matchMedia('(min-width: 700px)').matches);
  const [activeTab, showTab] = useState('settings');
  const [inspectorWidth, resizeInspector] = usePanelWidth('inspector', 'tether.preview.inspectorWidth');
  const [running, setRunning] = useState(true);
  const [loading, setLoading] = useState(false);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [compact, setCompact] = useState(() => matchMedia('(max-width: 560px)').matches);
  const [zoom, setZoom] = useState<number | null>(null);
  const [locked, lockSize] = useState<Size | null>(null);
  const [tools, setTools] = useState(DEFAULT_DESIGN_TOOLS);
  const [reviewing, setReviewing] = useState(false);
  const [sheets, setSheets] = useState<Record<string, Sheet>>({});
  const [search, setSearch] = useState(() => swift ? displaySearch(location.search) : '');
  const [generation, restart] = useState(0);
  const [error, setError] = useState('');

  useEffect(() => {
    const media = matchMedia('(max-width: 560px)');
    const update = () => setCompact(media.matches);
    media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, []);

  useLayoutEffect(() => {
    const element = stage.current!;
    const measure = () => {
      const { clientWidth: width, clientHeight: height } = element;
      if (width && height) setSpace({ width, height });
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    const url = tools.comparisonUrl;
    return () => { if (url) URL.revokeObjectURL(url); };
  }, [tools.comparisonUrl]);

  const { viewport, layout } = layoutFor(space, swift ? null : device, landscape, frame, zoom, locked);
  const scale = layout?.scale ?? 1;
  const radius = (layout?.screenRadius ?? 0) + 'px';
  const screen = layout?.screen;
  const dimensions = viewport.width + ' × ' + viewport.height;
  const label = swift ? 'SwiftUI viewer' : device === 'phone' ? 'iPhone' : 'iPad';
  const sheetKey = [generation, label, dimensions].join('/');
  const sheet = sheets[sheetKey] ?? { layout: swift ? label + search : label, viewport, notes: [] };
  const busy = reviewing || tools.measuring || loading;
  const interacting = running && !busy;

  function log(message: string, level?: LogLevel) {
    const entry = previewEvent(message, level);
    setLogs(previous => [...previous.slice(1 - LOG_LIMIT), entry]);
  }

  function rotate() {
    setLandscape(!landscape);
    resize(null);
    log(landscape ? 'Rotated to portrait.' : 'Rotated to landscape.');
  }

  function quit() {
    setRunning(false);
    setError('');
    log('Quit preview.', 'notice');
  }

  function changeTools(patch: Partial<DesignToolsState>) {
    setTools(prev => ({ ...prev, ...patch }));
  }

  function resize(next: number | null) {
    if (swift) lockSize(next === null ? null : viewport);
    setZoom(next);
  }

  function markUp() {
    changeTools({ measuring: false });
    if (swift) lockSize(viewport);
    setZoom(null);
    stage.current?.scrollTo(0, 0);
    showTab('review');
    setReviewing(true);
    showInspector(matchMedia('(min-width: 700px)').matches);
    log('Started markup.');
  }

  function finishReview() {
    setReviewing(false);
    if (sheet.notes.length) { showTab('review'); showInspector(true); }
    else if (swift) lockSize(null);
  }

  const review = usePreviewReview({
    sheet, reviewing, onStart: markUp, onDone: finishReview,
    onChange: notes => setSheets(prev => ({ ...prev, [sheetKey]: { ...sheet, notes } })),
  });

  async function reload(next: string) {
    if (busy) return;
    setLoading(true);
    try {
      const current = await readSource();
      if (current.build !== source.build || current.kind !== source.kind) {
        log('Reload stopped because the build changed.', 'error');
        setError('A different build is available. Save your notes, then refresh this page.');
        return;
      }
      setError('');
      setSearch(next);
      log(running ? 'Reloaded preview.' : 'Launched preview.', 'notice');
      setRunning(true);
      restart(n => n + 1);
      if (!zoom) lockSize(null);
    } catch {
      log('Could not reach Tether.', 'error');
      setError(running ? 'Could not reach Tether. The current preview is still open.' : 'Could not reach Tether.');
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    if (!swift || !interacting) return;
    const receive = (event: MessageEvent) => {
      const next = reloadSearch(event, viewer.current?.contentWindow ?? null, navigator.userActivation?.isActive);
      if (next !== null) void reload(next);
    };
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  });

  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (event.defaultPrevented || isEditableTarget(event.target)) return;
      if (event.code === 'KeyI' && event.altKey && (event.metaKey || event.ctrlKey)) {
        event.preventDefault();
        showInspector(!inspector);
        return;
      }
      if (busy) return;
      if (event.key === 'Escape' && inspector) { showInspector(false); return; }
      if (!running || (!event.metaKey && !event.ctrlKey)) return;
      switch (event.key) {
        case '0': resize(null); break;
        case '1': resize(1); break;
        case '-': resize(zoomOutScale(scale) ?? scale); break;
        case '+': case '=': resize(zoomInScale(scale) ?? scale); break;
        default: return;
      }
      event.preventDefault();
    }
    window.addEventListener('keydown', shortcut);
    return () => window.removeEventListener('keydown', shortcut);
  });

  const design = {
    viewport: true, state: tools, onChange: changeTools,
    onPickComparison: (file: File) => changeTools({
      comparisonUrl: URL.createObjectURL(file), comparisonName: file.name, comparisonVisible: true,
    }),
    onClearComparison: () => changeTools({ comparisonUrl: null, comparisonName: '' }),
  };

  const zoomButtons = (
    <div className="capsule titlebar-capsule" aria-label="Zoom" role="group">
      <ZoomButtons canZoom={interacting}
        zoom={{ mode: zoom ?? 'fit', canZoomIn: !!zoomInScale(scale), canZoomOut: !!zoomOutScale(scale) }}
        onZoomOut={() => resize(zoomOutScale(scale))} onZoomFit={() => resize(null)}
        onZoomActual={() => resize(1)} onZoomIn={() => resize(zoomInScale(scale))} />
    </div>
  );

  return (
    <MacTooltipProvider>
      <div className="preview-workspace flex flex-col h-full">
        <header className="preview-bar flex items-center gap-2 px-3 py-2 shrink-0">
          <img src={icon} className="size-8 max-[420px]:hidden" alt="" />
          <div className="min-w-0 mr-auto leading-tight">
            <h1 className="font-semibold truncate">{source.name}</h1>
            <p className="text-[11px] text-secondary truncate">Tether Preview</p>
          </div>
          {!compact && zoomButtons}
          <div className="capsule titlebar-capsule">
            {!swift && (
              <Tool label="Rotate" disabled={!interacting} onClick={rotate}>
                <Icon name="rotate" />
              </Tool>
            )}
            <Tool label={running ? 'Reload App' : 'Launch App'} disabled={busy} onClick={() => void reload(search)}>
              <Icon name="refresh" />
            </Tool>
          </div>
          <div className="capsule titlebar-capsule">
            <DesignToolsPopover {...design} disabled={!running || reviewing} />
            <Tool label="Mark Up Preview" pressed={reviewing} disabled={!running || loading}
              onClick={() => reviewing ? finishReview() : review.begin()}>
              <Icon name="review" />
            </Tool>
          </div>
          <MacTooltip label={inspector ? 'Hide Inspector' : 'Show Inspector'}>
            <button className="glass-button" type="button" aria-label="Inspector" id="button-tools" aria-controls="tools"
              aria-expanded={inspector} onClick={() => showInspector(!inspector)}>
              <Icon name="inspector" />
            </button>
          </MacTooltip>
        </header>

        {error && <p role="alert" className="text-center p-2 text-error">{error}</p>}
        <div className="window min-h-0 flex-1" style={{ '--inspector-width': inspectorWidth + 'px' } as CSSProperties}>
          <main className="flex flex-1 min-h-0 min-w-0 flex-col">
            <div ref={stage} className="preview-stage relative flex-1 min-h-0 min-w-0">
              {!running && (
                <div className="grid h-full place-items-center">
                  <button type="button" className="push-button" disabled={busy} onClick={() => void reload(search)}>
                    Launch {source.name}
                  </button>
                </div>
              )}
              {running && layout && screen && (
                <div className="relative" style={{
                  width: Math.max(space.width, layout.body.x * 2 + layout.body.width),
                  height: Math.max(space.height, layout.body.y * 2 + layout.body.height),
                }}>
                  {!swift && frame && (
                    <div className="device-body" aria-hidden style={{
                      ...box(layout.body), '--band': layout.band + 'px',
                      '--body-radius': layout.bodyRadius + 'px',
                      '--glass-radius': layout.bodyRadius - layout.band + 'px',
                    } as CSSProperties} />
                  )}
                  <div className="absolute overflow-clip" style={{ ...box(screen), borderRadius: radius }}>
                    <iframe ref={viewer} key={generation} title={source.name + ' preview'} sandbox="allow-scripts"
                      referrerPolicy="no-referrer" src={'/simulator' + search} inert={!interacting}
                      style={{ width: viewport.width, height: viewport.height, transform: 'scale(' + scale + ')' }}
                      onLoad={event => {
                        log(label + ' viewer loaded · ' + dimensions + ' px.');
                        if (document.activeElement === document.body) event.currentTarget.focus({ preventScroll: true });
                      }} />
                  </div>
                  {layout.cutout && <div className="device-cutout" data-kind={layout.cutoutKind}
                    style={{ ...box(layout.cutout), transform: 'rotate(' + layout.turns * 90 + 'deg)' }} />}
                  <DesignSurface designTools={tools} screenRect={screen} screenRadius={radius} uprightPoints={viewport} />
                  {tools.measuring && (
                    <MeasureLayer key={sheetKey} screenRect={screen} uprightPoints={viewport} unit="px"
                      onStop={() => changeTools({ measuring: false })} />
                  )}
                  {reviewing && review.overlay(screen, radius)}
                </div>
              )}
            </div>
            <footer className="preview-footer flex gap-2 px-3 items-center justify-center shrink-0">
              {tools.measuring ? (
                <><span>Drag to measure in pixels</span>
                  <button type="button" className="push-button small" onClick={() => changeTools({ measuring: false })}>Done</button></>
              ) : (
                <><span>{label}</span><span>{dimensions} px</span><span>{Math.round(100 * scale)}%</span></>
              )}
            </footer>
          </main>

          <PreviewInspector shown={inspector} activeTab={activeTab} showTab={showTab} onResizeStart={resizeInspector}
            source={source} running={running} busy={busy} launch={() => void reload(search)} quit={quit}
            label={label} dimensions={dimensions} scale={scale} logs={logs}
            settings={(
              <PreviewSettings swift={swift} device={device} disabled={!interacting} landscape={landscape}
                rotate={rotate} frame={frame} setFrame={setFrame} dimensions={dimensions} zoomButtons={compact && zoomButtons}
                changeDevice={size => {
                  setDevice(size);
                  resize(null);
                  log(size === 'phone' ? 'Switched to iPhone.' : 'Switched to iPad.');
                }}
                design={running && !reviewing
                  ? <DesignToolsContent {...design} />
                  : <p className="text-[12px] text-secondary">{reviewing ? 'Finish marking up to use design tools.' : 'Launch the app to use design tools.'}</p>} />
            )}
            review={(
              <ReviewNotes source={source} current={sheet} sheets={Object.values(sheets)}
                review={review} reviewing={reviewing} running={running && !loading} log={log} />
            )} />
        </div>
      </div>
    </MacTooltipProvider>
  );
}

const root = createRoot(document.getElementById('root')!);
readSource().then(source => {
  document.title = source.name + ' · Tether Preview';
  root.render(<CSPProvider disableStyleElements><Workspace source={source} /></CSPProvider>);
}).catch(() => root.render(<p role="alert" className="p-4">Could not load this preview. Check the Tether server and refresh.</p>));
