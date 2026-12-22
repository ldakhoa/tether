// What a page shows can change while its window only moves to another display: how many device
// pixels a CSS pixel is, and whether the display shows more than sRGB. No resize has to come with it.

/** Matches on a display that shows more than sRGB. */
export const WIDE_GAMUT = '(color-gamut: p3)';

/** Calls `changed` each time `devicePixelRatio` changes. Returns a function that stops. */
export function onPixelRatioChange(changed: () => void): () => void {
  if (typeof globalThis.matchMedia !== 'function') return () => {};
  let query: MediaQueryList;
  const listen = () => {
    // A query is for one ratio, so each change needs a new one.
    query = matchMedia(`(resolution: ${devicePixelRatio}dppx)`);
    query.addEventListener('change', onChange);
  };
  const onChange = () => {
    query.removeEventListener('change', onChange);
    listen();
    changed();
  };
  listen();
  return () => query.removeEventListener('change', onChange);
}

/** Calls `changed` when the display begins or ceases to show more than sRGB. Returns a function that stops. */
export function onGamutChange(changed: () => void): () => void {
  if (typeof globalThis.matchMedia !== 'function') return () => {};
  const query = matchMedia(WIDE_GAMUT);
  query.addEventListener('change', changed);
  return () => query.removeEventListener('change', changed);
}
