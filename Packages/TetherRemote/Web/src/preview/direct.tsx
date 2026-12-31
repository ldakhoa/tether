// A separate entry point. This page never pairs, opens a device socket or loads a native tool.
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { usePanelWidth } from '../ui/usePanelWidth.ts';
import { DEFAULT_DESIGN_TOOLS, DesignSurface, MeasureLayer } from '../components/DesignSurface.tsx';
import { DesignToolsContent, DesignToolsPopover } from '../components/DesignToolsPopover.tsx';
import { Icon } from '../components/Icon.tsx';
import { ZoomButtons } from '../components/ZoomButtons.tsx';
import { zoomInScale, zoomOutScale } from '../lib/frame.ts';
import { isEditableTarget } from '../lib/shortcuts.ts';
import { MacTooltip, MacTooltipProvider } from '../ui/MacTooltip.tsx';
import type { DesignToolsState, Size } from '../types.ts';
import { ReviewNotes, usePreviewReview } from './PreviewReview.tsx';
import { PreviewInspector, PreviewSettings } from './PreviewInspector.tsx';
import { PreviewFrames, screenRadius } from './PreviewFrames.tsx';
import { PreviewSidebar } from './PreviewSidebar.tsx';
import { models, swiftDisplay } from './simulators.ts';
import { useSimulators } from './useSimulators.ts';
import { editEvent } from './edits.ts';
import { followEdits } from './followEdits.ts';
import { layoutFor, runnerControls, viewerChange, type Sheet, type Source } from './preview.ts';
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

export function Workspace({ source }: { source: Source }) {
  const runnerFrame = runnerControls(source);
  const stage = useRef<HTMLDivElement>(null);
  const viewer = useRef<HTMLIFrameElement>(null);
  const [space, setSpace] = useState<Size>({ width: 0, height: 0 });
  const [inspector, showInspector] = useState(() => matchMedia('(min-width: 700px)').matches);
  const [activeTab, showTab] = useState('settings');
  const [inspectorWidth, resizeInspector] = usePanelWidth('inspector', 'tether.preview.inspectorWidth');
  const [sidebarWidth, resizeSidebar] = usePanelWidth('sidebar', 'tether.preview.sidebarWidth');
  const [wide, setWide] = useState(() => matchMedia('(min-width: 1100px)').matches);
  const [sidebar, showSidebar] = useState(wide);
  const [compact, setCompact] = useState(() => matchMedia('(max-width: 560px)').matches);
  const [zoom, setZoom] = useState<number | null>(null);
  const [locked, lockSize] = useState<Size | null>(null);
  const [tools, setTools] = useState(DEFAULT_DESIGN_TOOLS);
  const [reviewing, setReviewing] = useState(false);
  const [sheets, setSheets] = useState<Record<string, Sheet>>({});
  const sims = useSimulators(source, resetStage);
  const { active, running, log, loading, error, logs } = sims;
  const { model: device, landscape, folded, frame, search, generation } = active;

  useEffect(() => {
    const media = matchMedia('(min-width: 1100px)');
    const update = () => { setWide(media.matches); showSidebar(media.matches); };
    media.addEventListener('change', update);
    return () => media.removeEventListener('change', update);
  }, []);

  function resetStage() {
    setReviewing(false);
    changeTools({ measuring: false });
    lockSize(null);
    setZoom(null);
    stage.current?.scrollTo(0, 0);
    if (!matchMedia('(min-width: 1100px)').matches) showSidebar(false);
  }

  const logEdit = useRef(log);
  logEdit.current = log;
  useEffect(() => source.follows ? followEdits(news => logEdit.current(...editEvent(news))) : undefined, [source]);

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
      if (width && height) setSpace(prev => prev.width === width && prev.height === height ? prev : { width, height });
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    measure();
    return () => observer.disconnect();
  // Refit before paint when either sidebar changes. A phone tap immediately
  // after closing the bottom inspector should hit the newly visible control.
  }, [inspector, sidebar, wide]);

  useEffect(() => {
    const url = tools.comparisonUrl;
    return () => { if (url) URL.revokeObjectURL(url); };
  }, [tools.comparisonUrl]);

  const { viewport, layout } = layoutFor(space, runnerFrame ? null : device, landscape, frame, zoom, locked, folded);
  const scale = layout?.scale ?? 1;
  const radius = screenRadius(layout);
  const screen = layout?.screen;
  const dimensions = viewport.width + ' × ' + viewport.height;
  const label = runnerFrame ? swiftDisplay(search) : device === 'duo' ? 'iPhone Duo · ' + (folded ? 'Cover' : 'Inner') : models[device];
  const sheetKey = [active.id, generation, label, search, dimensions].join('/');
  const layoutName = (active.id === 'quick' || label.startsWith(active.name + ' · ') || label === active.name
    ? '' : active.name + ' · ') + label + search;
  const sheet = sheets[sheetKey] ?? { layout: layoutName, viewport, notes: [] };
  const simulatorSheets = Object.entries(sheets).filter(([key]) => key.startsWith(active.id + '/'));
  const busy = reviewing || tools.measuring || loading;
  const interacting = running && !busy;

  function fold() {
    sims.update({ folded: !folded, landscape: folded });
    resize(null);
    log(folded ? 'Opened the inner display.' : 'Switched to the cover display.');
  }

  function rotate() {
    sims.update({ landscape: !landscape });
    resize(null);
    log(landscape ? 'Rotated to portrait.' : 'Rotated to landscape.');
  }

  function changeTools(patch: Partial<DesignToolsState>) {
    setTools(prev => ({ ...prev, ...patch }));
  }

  function resize(next: number | null) {
    if (runnerFrame) lockSize(next === null ? null : viewport);
    setZoom(next);
  }

  function markUp() {
    changeTools({ measuring: false });
    if (runnerFrame) lockSize(viewport);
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
    else if (runnerFrame) lockSize(null);
  }

  const review = usePreviewReview({
    sheet, reviewing, onStart: markUp, onDone: finishReview,
    onChange: notes => setSheets(prev => ({ ...prev, [sheetKey]: { ...sheet, notes } })),
  });

  function reload(next = search) {
    if (busy) return;
    if (!zoom) lockSize(null);
    void sims.launch(active, next);
  }

  useEffect(() => {
    if (!runnerFrame || !interacting) return;
    const receive = (event: MessageEvent) => {
      const change = viewerChange(event, viewer.current?.contentWindow ?? null, navigator.userActivation?.isActive);
      if (!change) return;
      if (change.reload) reload(change.search);
      else if (change.search !== search) sims.update({ search: change.search });
    };
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  });

  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (event.defaultPrevented || isEditableTarget(event.target)) return;
      if (document.querySelector('dialog[open]')) return;
      if (event.code === 'KeyS' && event.ctrlKey && event.metaKey) {
        event.preventDefault();
        showSidebar(!sidebar);
        return;
      }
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
          <MacTooltip label={sidebar ? 'Hide Sidebar' : 'Show Sidebar'} shortcut="⌃⌘S">
            <button className="glass-button" type="button" id="button-sidebar" aria-controls="sidebar"
              aria-expanded={sidebar} aria-label={sidebar ? 'Hide Devices' : 'Show Sidebar'} onClick={() => showSidebar(!sidebar)}>
              <Icon name="sidebar" />
            </button>
          </MacTooltip>
          <img src={icon} className="size-8 max-[420px]:hidden" alt="" />
          <div className="min-w-0 mr-auto leading-tight">
            <h1 className="font-semibold truncate">{source.name}</h1>
            <p className="text-[11px] text-secondary truncate">{active.id === 'quick' ? 'Tether Preview' : active.name}</p>
          </div>
          {!compact && zoomButtons}
          <div className="capsule titlebar-capsule">
            {!runnerFrame && device === 'duo' && (
              <Tool label={folded ? 'Unfold' : 'Fold'} disabled={!interacting} onClick={fold}>
                {/* Keep both glyphs loaded so folding never refetches the SVG over the portal. */}
                <Icon name="fold-open" className={folded ? 'icon' : 'hidden'} />
                <Icon name="fold-closed" className={folded ? 'hidden' : 'icon'} />
              </Tool>
            )}
            {!runnerFrame && (
              <Tool label="Rotate" disabled={!interacting} onClick={rotate}>
                <Icon name="rotate" />
              </Tool>
            )}
            <Tool label={running ? 'Reload App' : 'Launch App'} disabled={busy} onClick={() => reload()}>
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
        <div className="window min-h-0 flex-1" data-compact={String(!wide)}
          data-sidebar={sidebar ? (wide ? 'shown' : 'popover') : 'hidden'}
          style={{ '--sidebar-width': sidebarWidth + 'px', '--inspector-width': inspectorWidth + 'px' } as CSSProperties}>
          <PreviewSidebar list={sims.list} active={active} busy={busy} shown={sidebar} drawer={!wide}
            onHide={() => showSidebar(false)} onResize={resizeSidebar} onSelect={sims.select} onStart={sims.boot}
            onCreate={sims.create} onShutdown={() => sims.stop(true)}
            onRemove={() => {
              setSheets(previous => Object.fromEntries(Object.entries(previous).filter(([key]) => !key.startsWith(active.id + '/'))));
              sims.remove();
            }}
            onSettings={() => { showInspector(true); showTab('settings'); if (!wide) showSidebar(false); }} />
          <main className="flex flex-1 min-h-0 min-w-0 flex-col">
            <div ref={stage} className="preview-stage relative flex-1 min-h-0 min-w-0">
              {layout && screen && (
                <PreviewFrames items={sims.list.items} active={active} source={source} space={space} layout={layout}
                  viewport={viewport} viewer={viewer} interacting={interacting} busy={busy}
                  onLaunch={() => reload()} onLoad={() => log(label + ' viewer loaded · ' + dimensions + ' px.')}>
                  <DesignSurface designTools={tools} screenRect={screen} screenRadius={radius} uprightPoints={viewport} />
                  {tools.measuring && (
                    <MeasureLayer key={sheetKey} screenRect={screen} uprightPoints={viewport} unit="px"
                      onStop={() => changeTools({ measuring: false })} />
                  )}
                  {reviewing && review.overlay(screen, radius)}
                </PreviewFrames>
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
            source={source} target={active} running={running} busy={busy}
            launch={() => reload()} quit={() => sims.stop(false)} shutdown={() => sims.stop(true)}
            label={label} dimensions={dimensions} scale={scale} logs={logs}
            settings={(
              <PreviewSettings runnerFrame={runnerFrame} target={active} onFold={fold} disabled={!interacting} landscape={landscape}
                rotate={rotate} frame={frame} setFrame={frame => sims.update({ frame })} dimensions={dimensions} zoomButtons={compact && zoomButtons}
                changeDevice={size => {
                  sims.update({ model: size, folded: false, landscape: size === 'duo' });
                  resize(null);
                  log('Switched to ' + models[size] + '.');
                }}
                design={running && !reviewing
                  ? <DesignToolsContent {...design} />
                  : <p className="text-[12px] text-secondary">{reviewing ? 'Finish marking up to use design tools.' : 'Launch the app to use design tools.'}</p>} />
            )}
            review={(
              <ReviewNotes key={active.id} source={source} current={sheet} sheets={simulatorSheets.map(([, value]) => value)}
                review={review} reviewing={reviewing} running={running && !loading} log={log} />
            )} />
        </div>
      </div>
    </MacTooltipProvider>
  );
}
