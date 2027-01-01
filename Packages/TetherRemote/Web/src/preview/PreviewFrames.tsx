import type { CSSProperties, ReactNode, Ref } from 'react';
import { DevicePlaceholder } from '../components/DevicePlaceholder.tsx';
import type { FrameLayout } from '../lib/frame.ts';
import type { Rect, Size } from '../types.ts';
import { appPath, sidebarDevice, type Simulator } from './simulators.ts';
import { layoutFor, runnerControls, type Source } from './preview.ts';

const corners = (values: number[], inset = 0) => values.map(n => Math.max(0, n - inset) + 'px').join(' ');

export function screenRadius(layout: FrameLayout | null) {
  return layout ? corners(layout.screenCorners ?? [layout.screenRadius]) : '0px';
}

function box({ x, y, width, height }: Rect) {
  return { left: x, top: y, width, height };
}

interface FramesProps {
  items: Simulator[];
  active: Simulator;
  source: Source;
  space: Size;
  viewport: Size;
  layout: FrameLayout;
  viewer: Ref<HTMLIFrameElement>;
  interacting: boolean;
  busy: boolean;
  onLaunch: () => void;
  onLoad: () => void;
  children: ReactNode;
}

export function PreviewFrames({
  items, active, source, space, layout, viewport, viewer, interacting, busy, onLaunch, onLoad, children,
}: FramesProps) {
  const runnerFrame = runnerControls(source);
  const running = active.phase === 'running';
  const screen = layout.screen;
  const body = layout.bodyCorners ?? [layout.bodyRadius];

  return (
    <div className="relative" style={{
      width: running ? Math.max(space.width, layout.body.x * 2 + layout.body.width) : space.width,
      height: running ? Math.max(space.height, layout.body.y * 2 + layout.body.height) : space.height,
    }}>
      {running && !runnerFrame && active.frame && (
        <div className="device-body" aria-hidden style={{
          ...box(layout.body), '--band': layout.band + 'px',
          '--body-radius': corners(body), '--glass-radius': corners(body, layout.band),
        } as CSSProperties} />
      )}
      {/* Keep mounted siblings in a stable order. A moved iframe would restart its Wasm app. */}
      {items.map(sim => {
        const path = appPath(sim, source);
        if (!path) return null;
        const selected = sim.id === active.id;
        const size = selected ? viewport : layoutFor(space, runnerFrame ? null : sim.model, sim.landscape, sim.frame,
          null, null, sim.folded).viewport;
        return (
          <div key={sim.id} className="absolute overflow-clip" data-simulator={sim.id} hidden={!selected}
            style={{ ...box(screen), borderRadius: screenRadius(layout) }}>
            <iframe key={sim.generation} ref={selected ? viewer : undefined}
              title={source.name + ' preview on ' + sim.name} sandbox="allow-scripts"
              referrerPolicy="no-referrer" src={path} inert={!selected || !interacting}
              style={{ width: size.width, height: size.height, transform: 'scale(' + layout.scale + ')' }}
              onLoad={event => {
                if (!selected) return;
                onLoad();
                if (document.activeElement === document.body) event.currentTarget.focus({ preventScroll: true });
              }} />
          </div>
        );
      })}
      {running ? (
        <>
          {layout.hinge && <div className="device-hinge" aria-hidden data-kind={layout.hingeKind} style={box(layout.hinge)} />}
          {layout.cutout && <div className="device-cutout" aria-hidden data-kind={layout.cutoutKind}
            style={{ ...box(layout.cutout), transform: 'rotate(' + layout.turns * 90 + 'deg)' }} />}
          {children}
        </>
      ) : (
        <DevicePlaceholder device={sidebarDevice(active)} showsFrame={active.frame}>
          <div className="placeholder-message pointer-events-auto text-center">
            <h2 className="text-[13px] font-semibold text-primary break-words max-w-full">{active.name}</h2>
            <p className="text-[12px] text-secondary">
              {active.installed ? source.name + ' is installed.' : 'Start to install and launch ' + source.name + ' in this browser.'}
            </p>
            <button type="button" className="push-button primary" disabled={busy} onClick={onLaunch}>
              {active.phase === 'shutdown' ? 'Start' : 'Launch ' + source.name}
            </button>
          </div>
        </DevicePlaceholder>
      )}
    </div>
  );
}
