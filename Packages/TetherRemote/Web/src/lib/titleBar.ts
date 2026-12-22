// What the title bar keeps on itself in the room it has. With every control on it and a device's
// name beside them it needs about 560 points. Below that the zoom buttons and the offline button
// move into More Actions, which leaves room for the name down to a phone 390 points wide.

export const TITLE_BAR_FULL_WIDTH = 560;

/** `width` is the bar's own, which a sidebar or the inspector takes from the window. Zero means it
 *  has not been measured. */
export function titleBarIsCompact(width: number): boolean {
  return width > 0 && width < TITLE_BAR_FULL_WIDTH;
}

/** Leave room for the device name on small phones and beside a landscape inspector. */
export function titleBarLayout(width: number) {
  if (!titleBarIsCompact(width)) return 'full';
  return width < 374 ? 'minimal' : 'compact';
}
