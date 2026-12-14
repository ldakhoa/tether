// How the demo behaves inside another page's frame, so that it never traps the visitor of the
// page around it. Installed by the demo's entry before the page loads.
//
// - Wheel and trackpad scrolling is never taken by the page's own handlers (which turn a scroll
//   over a device into a swipe, and pan the canvas): it scrolls what really scrolls in the demo,
//   and past its ends, or where nothing scrolls, the page around the frame.
// - Touch screens: a vertical swipe on a device's screen scrolls the page around the frame
//   (`touch-action: pan-y pinch-zoom` instead of `none`), while a tap still taps; Safari's own
//   pinch gestures are left to the browser.
// - Keys reach the demo only while focus is in the frame, as always. Of those, Space, the arrows,
//   Page Up and Down, Home, End and Tab go to the device only while one of its text fields is
//   being edited; otherwise the browser does with them what it does on any page.

/** Whether a demo device wants every key now (Lakeside's sign-in form is being edited). */
let wantsKeys: () => boolean = () => false;

export function setKeyWanter(wanter: () => boolean): void {
  wantsKeys = wanter;
}

const NAVIGATION_KEYS = new Set([
  ' ', 'Spacebar', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'PageUp', 'PageDown', 'Home', 'End', 'Tab',
]);

/** A key pressed on the page itself or on a device's screen, not in one of the page's controls. */
function onPageOrStage(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return true;
  if (target === document.body || target === document.documentElement) return true;
  return target.closest('.stage') !== null;
}

const STYLE = `
.stage, .canvas-surface { touch-action: pan-y pinch-zoom !important; }
html, body { overscroll-behavior: auto; }
`;

export function installEmbedGuards(): void {
  // Capture on the window runs before any of the page's handlers; stopping the event there keeps
  // them from calling preventDefault, and the browser scrolls as it would without them.
  window.addEventListener('wheel', (event) => event.stopPropagation(), { capture: true, passive: true });
  for (const type of ['gesturestart', 'gesturechange', 'gestureend']) {
    window.addEventListener(type, (event) => event.stopPropagation(), { capture: true, passive: true });
  }
  window.addEventListener('keydown', (event) => {
    if (!NAVIGATION_KEYS.has(event.key) || event.metaKey || event.ctrlKey || event.altKey) return;
    if (!onPageOrStage(event.target) || wantsKeys()) return;
    event.stopPropagation();
  }, { capture: true });
  const style = document.createElement('style');
  style.textContent = STYLE;
  document.head.append(style);
}
