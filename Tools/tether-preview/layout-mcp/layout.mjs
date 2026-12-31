import { z } from 'zod';
import data from '../codex-plugin/skills/preview/scripts/profiles.json' with { type: 'json' };

const { profiles, revision, postures, coverMax, innerMin } = data;
const display = z.enum(['inner', 'cover']);
const angle = z.int().min(0).max(180);
const names = Object.keys(profiles);
const name = z.enum(names);
const viewport = z.strictObject({
  id: name,
  width: z.int(),
  height: z.int(),
  orientation: z.enum(['portrait', 'landscapeRight']),
});
const profile = (id) => ({ id, ...profiles[id] });

export const viewInput = z.strictObject({
  device: z.enum(['iphone-duo', 'iphone', 'ipad']),
  startDisplay: display
    .optional()
    .describe('Duo only. Previous display before the first angle. Defaults to inner.'),
  angles: z
    .array(angle)
    .min(1)
    .max(24)
    .optional()
    .describe('Duo only. Hinge angles in degrees, in order. Zero is closed.'),
});
export const viewOutput = z.strictObject({
  revision: z.string(),
  viewports: z.array(viewport),
  postures: z.strictObject({ open: angle, halfOpen: angle, closed: angle }).optional(),
  steps: z.array(z.strictObject({ angle, display, changed: z.boolean() })).optional(),
});

export function viewports(input) {
  const { device, startDisplay, angles } = viewInput.parse(input);
  if (device !== 'iphone-duo') {
    if (startDisplay !== undefined || angles !== undefined)
      throw new RangeError('Only iPhone Duo has a hinge. Omit angles and startDisplay for iPhone or iPad.');
    return { revision, viewports: [profile(device + '-portrait'), profile(device + '-landscape')] };
  }
  let current = startDisplay ?? 'inner';
  const steps = (angles ?? [postures.open, postures.halfOpen, postures.closed, postures.open]).map(
    (angle) => {
      const before = current;
      if (angle >= innerMin) current = 'inner';
      if (angle <= coverMax) current = 'cover';
      return { angle, display: current, changed: before !== current };
    },
  );
  return { revision, viewports: [profile('duo-inner'), profile('duo-cover')], postures, steps };
}

const coordinate = z.number().min(-16384).max(16384);
const length = z.number().min(0.001).max(16384);
const box = z.strictObject({ x: coordinate, y: coordinate, width: length, height: length });
const boxes = z.array(box).min(1).max(16);
export const layoutInput = z.strictObject({
  viewport: z.enum([...names, 'duo-both']).describe('Use duo-both to compare open and closed layouts.'),
  rects: boxes.describe(
    'Control bounds in upright Tether app units with a top-left origin. Use inner bounds for duo-both. No labels or screenshots.',
  ),
  coverRects: boxes
    .optional()
    .describe(
      'For duo-both, matching cover bounds in the same order. Omit to test a fixed layout on both screens.',
    ),
  minTarget: z
    .number()
    .positive()
    .max(512)
    .optional()
    .describe('Optional caller-selected minimum control width and height, in app units.'),
});
const index = z.int().min(1).max(16);
const sides = z.strictObject({ left: z.number(), right: z.number(), top: z.number(), bottom: z.number() });
const detail = z.strictObject({
  index,
  overflow: sides,
  visiblePercent: z.number(),
  fitOffset: z.strictObject({ dx: z.number(), dy: z.number() }).nullable(),
});
const result = z.strictObject({
  viewport,
  clipped: z.array(detail),
  undersized: z.array(index),
  overlapCount: z.int(),
  overlaps: z.array(z.strictObject({ first: index, second: index, width: z.number(), height: z.number() })),
});
export const layoutOutput = z.strictObject({
  revision: z.string(),
  mode: z.enum(['single', 'fixed', 'adaptive']),
  count: z.int(),
  minTarget: z.number().optional(),
  reports: z.array(result),
  newlyClipped: z.array(index).optional(),
  noLongerClipped: z.array(index).optional(),
});

// Tether layout values are logical coordinates. Treat sub-microunit float
// noise at the boundaries as zero. A positive hit never depends on display zoom.
const round = (n) => Math.round(n * 1e6) / 1e6;
const pos = (n) => Math.max(0, round(n));
function inspect(id, rects, minTarget) {
  const { width: w, height: h } = profiles[id];
  const clipped = [],
    undersized = [],
    overlaps = [];
  let overlapCount = 0;
  const visible = rects.map(({ x, y, width, height }, i) => {
    const index = i + 1;
    const left = pos(-x),
      right = pos(x + width - w),
      top = pos(-y),
      bottom = pos(y + height - h);
    const box = {
      x1: Math.max(0, x),
      x2: Math.min(w, x + width),
      y1: Math.max(0, y),
      y2: Math.min(h, y + height),
    };
    if (left || right || top || bottom) {
      const area = Math.max(0, box.x2 - box.x1) * Math.max(0, box.y2 - box.y1);
      clipped.push({
        index,
        overflow: { left, right, top, bottom },
        visiblePercent: Math.min(100, round((100 * area) / (width * height))),
        fitOffset: width > w || height > h ? null : { dx: round(left - right), dy: round(top - bottom) },
      });
    }
    if (minTarget !== undefined && (width < minTarget || height < minTarget)) undersized.push(index);
    return box;
  });
  for (let i = 0; i < visible.length; i++)
    for (let j = i + 1; j < visible.length; j++) {
      const a = visible[i],
        b = visible[j];
      const width = pos(Math.min(a.x2, b.x2) - Math.max(a.x1, b.x1));
      const height = pos(Math.min(a.y2, b.y2) - Math.max(a.y1, b.y1));
      if (!width || !height) continue;
      if (++overlapCount <= 16) overlaps.push({ first: i + 1, second: j + 1, width, height });
    }
  return { viewport: profile(id), clipped, undersized, overlapCount, overlaps };
}

export function layout(input) {
  const { viewport, rects, coverRects, minTarget } = layoutInput.parse(input);
  const pair = viewport === 'duo-both';
  if (coverRects && (!pair || coverRects.length !== rects.length))
    throw new RangeError(
      'Use coverRects only with duo-both and match the number and order of inner rectangles.',
    );
  const base = { revision, count: rects.length, ...(minTarget === undefined ? {} : { minTarget }) };
  if (!pair) return { ...base, mode: 'single', reports: [inspect(viewport, rects, minTarget)] };
  const inner = inspect('duo-inner', rects, minTarget);
  const cover = inspect('duo-cover', coverRects ?? rects, minTarget);
  const delta = (a, b) =>
    a.clipped.filter((x) => !b.clipped.some((y) => x.index === y.index)).map((x) => x.index);
  return {
    ...base,
    mode: coverRects ? 'adaptive' : 'fixed',
    reports: [inner, cover],
    newlyClipped: delta(cover, inner),
    noLongerClipped: delta(inner, cover),
  };
}
