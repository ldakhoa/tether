import { GlassScene, useHasGlassScene } from '@moerat/liquid-glass/react';
import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react';
import { onlyScheme, themeById, type ThemeMode } from '../lib/pageTheme.ts';

const flatDisplay = '(prefers-reduced-transparency: reduce), (forced-colors: active), (prefers-contrast: more)';

export interface GlassControl {
  enabled: boolean;
  disabled: boolean;
  detail: string;
  onChange: (enabled: boolean) => void;
}

type Appearance = 'light' | 'dark' | 'auto';
export const GlassAppearance = createContext<Appearance | null>(null);

// Only group the controls that supply their own backdrop (track and fill).
// Keep the live mirror and user content outside these small capture roots.
export function GlassControls({ children, className }: { children: ReactNode; className?: string }) {
  const appearance = useContext(GlassAppearance);
  const nested = useHasGlassScene();
  if (!appearance || nested) return className ? <div className={className}>{children}</div> : children;
  return (
    <GlassScene className={className ?? 'w-full min-w-0 overflow-clip'} appearance={appearance} adaptive={false}>
      {children}
    </GlassScene>
  );
}

// This preference is local to the tab. A paired browser always starts with
// its usual controls. The demo opts in so the two versions can be compared.
export function useWindowGlass(theme: { themeId: string; mode: ThemeMode }) {
  const [requested, setRequested] = useState(() =>
    import.meta.env.MODE === 'demo' && new URLSearchParams(location.search).get('glass') !== 'off');
  const [flat] = useState(() => matchMedia(flatDisplay));
  const [reduced, setReduced] = useState(flat.matches);
  const [unavailable, setUnavailable] = useState(() =>
    typeof OffscreenCanvas === 'undefined' || !HTMLCanvasElement.prototype.transferControlToOffscreen);

  useEffect(() => {
    const update = () => setReduced(flat.matches);
    flat.addEventListener('change', update);
    update();
    return () => flat.removeEventListener('change', update);
  }, [flat]);

  const control: GlassControl = {
    enabled: requested && !reduced && !unavailable,
    disabled: reduced || unavailable,
    detail: reduced ? 'Glass is off to match your display settings.'
      : unavailable ? 'Glass is unavailable in this browser.'
      : 'Use glass for the controls in this browser tab.',
    onChange: setRequested,
  };
  const appearance: Appearance = onlyScheme(themeById(theme.themeId)) ?? (theme.mode === 'system' ? 'auto' : theme.mode);
  return {
    control,
    appearance: control.enabled ? appearance : null,
    layer: control.enabled ? <WindowGlass onFailure={setUnavailable} /> : null,
  };
}

// The renderer sees this decorative layer only. Keep the remote stream,
// text fields and logs out of its capture root.
function WindowGlass({ onFailure }: { onFailure: (failed: boolean) => void }) {
  const layer = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const background = layer.current;
    if (!background) return;
    let cleanup: (() => void) | undefined;
    let current = true;
    const failed = () => { if (current) onFailure(true); };
    void import('./windowMaterial.ts').then(({ decorateWindow }) => {
      if (current) cleanup = decorateWindow(background, failed);
    }).catch(failed);
    return () => {
      current = false;
      cleanup?.();
    };
  }, [onFailure]);
  return <div ref={layer} className="window-light" aria-hidden="true" />;
}
