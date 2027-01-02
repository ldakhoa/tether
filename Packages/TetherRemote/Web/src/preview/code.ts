// Which code made what is on the screen. The app finds it (swiftui/hot/HotCode.swift).
import { shapeBounds, type ReviewShape } from '../lib/review.ts';
import type { Point, Rect } from '../types.ts';
import type { CodeView } from './appScreen.ts';
import type { PreviewDevice } from './device.ts';
import { editNews } from './edits.ts';

/** The view that was selected last in the Code tab, as one of those at the same point of this version of the app. */
export interface Picked { deviceId: string; point: Point; version: number; views: CodeView[]; index: number }

export let picked: Picked | null = null;
export function pick(next: Picked | null) { picked = next; }

/** The same view among those at the point after an edit, which can have put another one there. */
export function afterEdit(before: Picked, views: CodeView[], version: number): Picked | null {
  const { name, file, mark } = before.views[before.index];
  const index = views.findIndex(view => view.name === name && view.file === file && view.mark === mark);
  return index < 0 ? null : { ...before, version, views, index };
}

/**
 * The views at a point of the display, from the innermost to the outermost. Without a point it is the
 * view that is selected in the Code tab, so that an agent knows what "make this larger" is about.
 */
export async function viewCode(
  device: Pick<PreviewDevice, 'sim' | 'screen' | 'display'>, { x, y }: { x?: unknown; y?: unknown },
): Promise<{ selected?: true; views: CodeView[] }> {
  const { sim, screen, display: { size } } = device;
  if (x === undefined && y === undefined) {
    const { version } = editNews();
    if (picked?.deviceId === sim.id && picked.version !== version) {
      picked = afterEdit(picked, (await viewCode(device, picked.point)).views, version);
      if (!picked) throw new Error('After an edit, the selected view is not in its place any more. Give a point, or ask the person to select it again.');
    }
    if (picked?.deviceId === sim.id) return { selected: true, views: picked.views.slice(picked.index) };
    throw new Error('No view is selected. Give a point, or ask the person to choose Select View in the Code tab.');
  }
  if (!screen) throw new Error('Launch an app before inspecting it.');
  if (typeof x !== 'number' || typeof y !== 'number' || !(x >= 0 && x < size.width && y >= 0 && y < size.height)) {
    throw new Error('Choose a point on the screen.');
  }
  const answer = await screen.request(size, { action: 'code', x: x / size.width, y: y / size.height });
  return { views: JSON.parse(await answer.text()) };
}

/** Of the views at a point, the one that a mark is about: a loosely drawn box is for what fills it best. */
export function markedView(views: CodeView[], mark: Rect): CodeView | undefined {
  const area = ({ width, height }: Rect) => width * height;
  const fit = ({ frame }: CodeView) => {
    const width = Math.min(frame.x + frame.width, mark.x + mark.width) - Math.max(frame.x, mark.x);
    const height = Math.min(frame.y + frame.height, mark.y + mark.height) - Math.max(frame.y, mark.y);
    const shared = Math.max(0, width) * Math.max(0, height);
    return shared / (area(frame) + area(mark) - shared);
  };
  return views.reduce<CodeView | undefined>((best, view) => best && fit(best) >= fit(view) ? best : view, undefined);
}

/** The view that a note's first mark is about and its place, or nothing if the app does not know it. */
export async function codeOfMark(device: Parameters<typeof viewCode>[0], [shape]: ReviewShape[]): Promise<string | undefined> {
  const isPoint = shape?.kind === 'arrow' || shape?.kind === 'text';
  const mark = shape && shapeBounds(shape);
  if (!mark) return undefined;
  const at = shape.kind === 'arrow' ? shape.to : { x: mark.x + mark.width / 2, y: mark.y + mark.height / 2 };
  try {
    const { views } = await viewCode(device, { ...at });
    const view = isPoint ? views[0] : markedView(views, mark);
    return view && `${view.name} in ${view.file}:${view.line}`;
  } catch {
    return undefined;
  }
}
