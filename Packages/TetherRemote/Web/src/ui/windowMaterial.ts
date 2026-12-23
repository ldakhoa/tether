// The window scene decorates the existing toolbars. Settings controls use
// the library's React components and their own local tracks as a backdrop.
import {
  createGlassScene, createHighlightMachine, createLensMachine,
  highlightShapes, lensShapes,
  type GlassScene, type GlassSurfaceHandle, type LensMachine, type Rect,
} from '@moerat/liquid-glass';
import './windowMaterial.css';

const surfaces = '.capsule, .glass-button, .mac-filter-field, #mcp-pill';

function localRect(element: HTMLElement, origin: DOMRect): Rect {
  const box = element.getBoundingClientRect();
  return { x: box.left - origin.left, y: box.top - origin.top, width: box.width, height: box.height };
}

// Inspector tabs already implement roving focus, scrolling and selection.
// The lens only follows their actual selected state.
function inspectorLens(scene: GlassScene, surface: GlassSurfaceHandle) {
  const bar = surface.element;
  const controller = new AbortController();
  const options = { signal: controller.signal };
  let lens: LensMachine | undefined;
  let bounds: DOMRect;
  let tabs: HTMLElement[] = [];
  let dirty = true;
  const refresh = () => { dirty = true; scene.requestFrame(); };
  const measure = () => {
    dirty = false;
    bounds = bar.getBoundingClientRect();
    tabs = Array.from(bar.querySelectorAll<HTMLElement>('[role="tab"]'));
    const selected = tabs.findIndex(tab => tab.getAttribute('aria-selected') === 'true');
    if (!bounds.width || selected < 0) {
      lens = undefined;
      surface.setShapes([]);
      return;
    }
    const layout = {
      bar: { x: 0, y: 0, width: bounds.width, height: bounds.height },
      segments: tabs.map(tab => localRect(tab, bounds)),
      disabled: tabs.map(tab => tab.matches(':disabled')),
      dpr: window.devicePixelRatio,
    };
    if (!lens) {
      lens = createLensMachine(layout, selected, { profile: 'segmented', reducedMotion: () => scene.reducedMotion });
    } else {
      lens.layout(layout);
      if (lens.selected !== selected) lens.select(selected);
    }
  };
  const observer = new MutationObserver(refresh);
  observer.observe(bar, { subtree: true, childList: true, attributes: true, attributeFilter: ['aria-selected', 'disabled'] });
  const sizing = new ResizeObserver(refresh);
  sizing.observe(bar);
  bar.addEventListener('scroll', refresh, options);
  const index = (event: Event) => tabs.findIndex(tab => tab.contains(event.target as Node));
  let pointerId: number | undefined;
  bar.addEventListener('pointerover', event => {
    if (event.pointerType === 'touch') return;
    const i = index(event);
    lens?.hover(i < 0 ? null : i);
    scene.requestFrame();
  }, options);
  bar.addEventListener('pointerleave', () => { lens?.hover(null); scene.requestFrame(); }, options);
  bar.addEventListener('pointerdown', event => {
    if (!event.isPrimary || event.button !== 0 || lens?.touching) return;
    measure();
    const i = index(event);
    if (i < 0 || !lens || tabs[i].matches(':disabled')) return;
    pointerId = event.pointerId;
    lens.press(i, { x: event.clientX - bounds.left, y: event.clientY - bounds.top });
    scene.requestFrame();
  }, options);
  bar.addEventListener('pointermove', event => {
    if (event.pointerId !== pointerId || !lens?.touching) return;
    lens.move({ x: event.clientX - bounds.left, y: event.clientY - bounds.top });
    scene.requestFrame();
  }, options);
  const release = (event: Event) => {
    if (event instanceof PointerEvent && event.pointerId !== pointerId) return;
    pointerId = undefined;
    if (!lens?.touching) return;
    lens.release(false);
    refresh();
  };
  window.addEventListener('pointerup', release, options);
  window.addEventListener('pointercancel', release, options);
  window.addEventListener('blur', release, options);
  const stop = scene.animate((now, dt) => {
    if (dirty) measure();
    if (!lens || !bounds.width) return false;
    const frame = lens.advance(dt, now);
    surface.setShapes(lensShapes(frame, {
      bar: 'capsule', segment: 'capsule',
      restBar: { x: 0, y: 0, width: bounds.width, height: bounds.height },
    }));
    return frame.moving;
  }, { movesLayout: false });
  return () => { stop(); controller.abort(); observer.disconnect(); sizing.disconnect(); };
}

// Zoom, posture, capture and review share the same gliding highlight.
function toolbarLight(scene: GlassScene, surface: GlassSurfaceHandle) {
  const bar = surface.element;
  const light = createHighlightMachine({ reducedMotion: () => scene.reducedMotion });
  const target = (event: PointerEvent) => {
    const button = event.type === 'pointerleave' ? null : (event.target as Element).closest('button');
    const show = button && !button.matches(':disabled, [aria-disabled="true"], [aria-pressed="true"]')
      && !button.hasAttribute('data-offline');
    light.target(show ? localRect(button, bar.getBoundingClientRect()) : null, button);
    scene.requestFrame();
  };
  bar.addEventListener('pointerover', target);
  bar.addEventListener('pointerleave', target);
  const stop = scene.animate((_, dt) => {
    const frame = light.advance(dt);
    surface.setShapes(highlightShapes(frame, 'capsule'));
    return frame.moving;
  }, { movesLayout: false });
  return () => {
    stop();
    bar.removeEventListener('pointerover', target);
    bar.removeEventListener('pointerleave', target);
  };
}

export function decorateWindow(background: HTMLElement, failed: () => void) {
  const page = document.documentElement;
  const system = matchMedia('(prefers-color-scheme: dark)');
  const motion = matchMedia('(prefers-reduced-motion: reduce)');
  const appearance = (): 'dark' | 'light' =>
    page.dataset.theme === 'dark' || (!page.dataset.theme && system.matches) ? 'dark' : 'light';
  const material = () => ({
    appearance: appearance(), specular: !motion.matches,
    backdrop: getComputedStyle(background).backgroundColor,
    adaptive: false, tintAmount: .42,
  });
  page.dataset.windowMaterial = 'glass';
  let scene: GlassScene;
  try {
    scene = createGlassScene({ root: background, ...material() });
  } catch (error) {
    delete page.dataset.windowMaterial;
    throw error;
  }
  const configure = () => {
    scene.configure(material());
    scene.invalidate();
  };
  const theme = new MutationObserver(configure);
  theme.observe(page, { attributes: true, attributeFilter: ['data-theme', 'data-palette'] });
  system.addEventListener('change', configure);
  motion.addEventListener('change', configure);

  const registered = new Map<HTMLElement, () => void>();
  function attach(element: HTMLElement) {
    if (registered.has(element) || element.closest('[data-lg-scene]')) return;
    const tabs = element.matches('[role="tablist"]');
    const tint = element.id === 'mcp-pill' ? 'var(--glass-action)' : null;
    const surface = scene.addSurface(element, {
      radius: 'capsule', tint, bleed: tabs ? 13 : 9,
    });
    const stop = tabs ? inspectorLens(scene, surface)
      : element.matches('.capsule:not(button)') ? toolbarLight(scene, surface) : null;
    registered.set(element, () => { stop?.(); surface.remove(); });
  }
  // Review replaces the normal bars. Leave menus on their native backdrop
  // so text stays legible over a bright device even while the GPU starts.
  // Base UI portals place Settings and popover controls outside #window.
  // Observe their mounting too. Only the empty background is captured.
  const host = document.body;
  function add(node: Element) {
    if (node instanceof HTMLElement && node.matches(surfaces)) attach(node);
    node.querySelectorAll<HTMLElement>(surfaces).forEach(attach);
  }
  add(host);
  const observer = new MutationObserver(records => {
    if (scene.error) {
      failed();
      return;
    }
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node instanceof HTMLElement && !node.hasAttribute('data-lg-ignore')) add(node);
      }
    }
    for (const [element, remove] of registered) {
      if (element.isConnected) continue;
      registered.delete(element);
      remove();
    }
  });
  observer.observe(host, { subtree: true, childList: true, attributeFilter: ['data-lg-fallback'] });
  return () => {
    observer.disconnect();
    theme.disconnect();
    system.removeEventListener('change', configure);
    motion.removeEventListener('change', configure);
    for (const remove of registered.values()) remove();
    scene.destroy();
    delete page.dataset.windowMaterial;
  };
}
