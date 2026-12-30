// A separate entry point. This page never pairs, opens a device socket or loads a native tool.
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import { CSPProvider } from '@base-ui/react/csp-provider';
import { X } from 'lucide-react';
import { DEFAULT_DESIGN_TOOLS, DesignSurface, MeasureLayer } from '../components/DesignSurface.tsx';
import { DesignToolsPopover } from '../components/DesignToolsPopover.tsx';
import { Icon } from '../components/Icon.tsx';
import { ZoomButtons } from '../components/ZoomButtons.tsx';
import { zoomInScale, zoomOutScale } from '../lib/frame.ts';
import { isEditableTarget } from '../lib/shortcuts.ts';
import { MacSection, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';
import { MacTooltip, MacTooltipProvider } from '../ui/MacTooltip.tsx';
import type { DesignToolsState, Rect, Size } from '../types.ts';
import { PreviewReview, ReviewNotes } from './PreviewReview.tsx';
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
  const [inspector, showInspector] = useState(() => matchMedia('(min-width: 940px)').matches);
  const [compact, setCompact] = useState(() => matchMedia('(max-width: 560px)').matches);
  const [zoom, setZoom] = useState<number | null>(null);
  const [locked, lockSize] = useState<Size | null>(null);
  const [tools, setTools] = useState(DEFAULT_DESIGN_TOOLS);
  const [reviewing, setReviewing] = useState(false);
  const [editId, setEditId] = useState<string | null>(null);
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
  const interacting = !reviewing && !tools.measuring;

  function changeTools(patch: Partial<DesignToolsState>) {
    setTools(prev => ({ ...prev, ...patch }));
  }

  function resize(next: number | null) {
    if (swift) lockSize(next === null ? null : viewport);
    setZoom(next);
  }

  function markUp(id: string | null) {
    changeTools({ measuring: false });
    if (swift) lockSize(viewport);
    setZoom(null);
    stage.current?.scrollTo(0, 0);
    setEditId(id);
    setReviewing(true);
    if (!matchMedia('(min-width: 940px)').matches) showInspector(false);
  }

  function finishReview() {
    setReviewing(false);
    if (sheet.notes.length) showInspector(true);
    else if (swift) lockSize(null);
  }

  async function reload(next: string) {
    try {
      const current = await readSource();
      if (current.build !== source.build || current.kind !== source.kind) {
        setError('A different build is available. Save your notes, then refresh this page.');
        return;
      }
      setError('');
      setSearch(next);
      restart(n => n + 1);
      if (!zoom) lockSize(null);
    } catch {
      setError('Could not reach Tether. The current preview is still open.');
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
      if (!interacting || event.defaultPrevented || isEditableTarget(event.target)) return;
      if (event.key === 'Escape' && inspector) { showInspector(false); return; }
      if (!event.metaKey && !event.ctrlKey) return;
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
              <Tool label="Rotate" disabled={!interacting} onClick={() => { setLandscape(!landscape); resize(null); }}>
                <Icon name="rotate" />
              </Tool>
            )}
            <Tool label="Reload App" disabled={!interacting} onClick={() => void reload(search)}>
              <Icon name="refresh" />
            </Tool>
          </div>
          <div className="capsule titlebar-capsule">
            <DesignToolsPopover viewport state={tools} disabled={reviewing} onChange={changeTools}
              onPickComparison={file => changeTools({
                comparisonUrl: URL.createObjectURL(file), comparisonName: file.name, comparisonVisible: true,
              })}
              onClearComparison={() => changeTools({ comparisonUrl: null, comparisonName: '' })} />
            <Tool label="Mark Up Preview" pressed={reviewing}
              onClick={() => reviewing ? finishReview() : markUp(null)}>
              <Icon name="review" />
            </Tool>
          </div>
          <MacTooltip label={inspector ? 'Hide Inspector' : 'Show Inspector'}>
            <button className="glass-button" type="button" aria-label="Inspector" aria-controls="preview-inspector"
              aria-expanded={inspector} onClick={() => showInspector(!inspector)}>
              <Icon name="inspector" />
            </button>
          </MacTooltip>
        </header>

        {error && <p role="alert" className="text-center p-2 text-error">{error}</p>}
        <div className="window min-h-0 flex-1">
          <main className="flex flex-1 min-h-0 min-w-0 flex-col">
            <div ref={stage} className="preview-stage relative flex-1 min-h-0 min-w-0">
              {layout && screen && (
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
                  {reviewing && (
                    <PreviewReview key={sheetKey} sheet={sheet} rect={screen} radius={radius}
                      editId={editId} onDone={finishReview}
                      onChange={notes => setSheets(prev => ({ ...prev, [sheetKey]: { ...sheet, notes } }))} />
                  )}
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

          <aside className="inspector" id="preview-inspector" aria-label="Preview Inspector" hidden={!inspector}>
            <div className="flex items-center justify-between px-4 py-2">
              <h2 className="text-[13px] font-semibold">Inspector</h2>
              <button type="button" className="capsule-button" aria-label="Close Inspector" onClick={() => showInspector(false)}>
                <X size={15} />
              </button>
            </div>
            <div className="flex flex-col px-3 pb-4 gap-4 overflow-y-auto thin-scroll text-[12px]">
              <MacSection title="Display">
                <div className="px-2.5 divide-y divide-separator">
                  {swift ? (
                    <p className="py-2.5 text-secondary">Choose a device and orientation inside the SwiftUI viewer. Measurements include the viewer controls.</p>
                  ) : (
                    <>
                      <div className="py-2">
                        <MacSegmentedControl<DeviceSize> ariaLabel="Device" value={device} disabled={!interacting}
                          options={[{ value: 'phone', label: 'iPhone' }, { value: 'tablet', label: 'iPad' }]}
                          onChange={size => { setDevice(size); resize(null); }} />
                      </div>
                      <div className="preview-row">
                        Device Frame
                        <MacSwitch ariaLabel="Device Frame" checked={frame} onCheckedChange={setFrame} />
                      </div>
                    </>
                  )}
                  <div className="preview-row">Viewport <span>{dimensions} px</span></div>
                  {compact && <div className="preview-row py-2">Zoom {zoomButtons}</div>}
                </div>
              </MacSection>
              <ReviewNotes source={source} current={sheet} sheets={Object.values(sheets)} onEdit={markUp} />
              <MacSection title="App">
                <div className="px-2.5 divide-y divide-separator">
                  <div className="preview-row">Source <span>{swift ? 'SwiftUI · WebAssembly' : source.kind === 'demo' ? 'WebAssembly sample' : 'Local HTML'}</span></div>
                  <div className="preview-row">Build <code title={source.build}>{source.build.slice(0, 12)}</code></div>
                  {swift && <a className="preview-row text-accent-text" target="_blank" rel="noreferrer" href="/licenses.txt">Preview licenses</a>}
                </div>
              </MacSection>
            </div>
          </aside>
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
