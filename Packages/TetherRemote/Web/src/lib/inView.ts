// Whether a device is in the part of the canvas or the Grid that shows, so that one left out of
// sight can give its stream back (`Mirror.setInView`).

/**
 * How far past the edges a device still counts as in view, as a part of the area's size: those next
 * to the edge keep their streams, and one that comes back starts again before it is seen.
 */
const NEAR = '50%';

/** Tells `changed` whether `stage` shows in `area`, or is near it: at first, and after each change. */
export function watchInView(stage: Element, area: Element | null, changed: (inView: boolean) => void): () => void {
  if (typeof IntersectionObserver !== 'function') return () => {};
  const observer = new IntersectionObserver((entries) => {
    const latest = entries.at(-1);
    if (latest) changed(latest.isIntersecting);
  }, { root: area, rootMargin: NEAR });
  observer.observe(stage);
  return () => observer.disconnect();
}
