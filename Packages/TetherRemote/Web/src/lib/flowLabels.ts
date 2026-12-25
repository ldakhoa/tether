import { intersect, safeLabel, scrollControl } from './flowEffects.ts';
import { canTakePicture } from './flowPictures.ts';
import type { Picture } from './flowPictures.ts';
import type { ElementTree, Rect, TreeElement } from '../types.ts';

export interface PickLabel {
  label: string;
  frame: Rect;
}

type Exact = { label: string; exact: true };
export type LabelCheck = { visible: Exact } | { absent: Exact };

export function checkLabel(check: LabelCheck) {
  return 'visible' in check ? check.visible.label : check.absent.label;
}

export interface TapResult {
  picture?: Picture;
  labels: readonly (PickLabel & { previous?: boolean })[];
  checks: readonly LabelCheck[];
  missing?: readonly PickLabel[];
}

export function labelKey(label: string) {
  return label.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

export function timeOrDate(label: string) {
  return /\p{N}[:/\-年月日시분월일]\s*\p{N}|\p{N}{1,2}\.\p{N}{1,2}\.\p{N}{2}|\p{N}\s*(?:am|pm|seconds?|minutes?|hours?|days?)\b/iu.test(label)
    || /\b(today|tomorrow|yesterday|tonight)\b/i.test(label)
    || (/\p{N}/u.test(label) && /\b(ago|jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\w*\b/i.test(label));
}

export function pickLabels(tree: ElementTree, size: [number, number], picture: Picture): PickLabel[] | null {
  if (!canTakePicture(tree, size)) return null;
  const [width, height] = size;
  const bounds = { x: 0, y: picture.status, width: picture.width, height: picture.height - picture.status };
  const choices: PickLabel[] = [];
  function visit(element: TreeElement, clip: Rect) {
    if (choices.length >= 128) return;
    const { frame, label } = element;
    if (frame && [frame.x, frame.y, frame.width, frame.height].every(Number.isFinite) && frame.width > 0 && frame.height > 0) {
      const rect = { x: frame.x * picture.width / width, y: frame.y * picture.height / height,
        width: frame.width * picture.width / width, height: frame.height * picture.height / height };
      const visible = intersect(rect, clip);
      const horizontal = rect.x + rect.width / 2;
      const vertical = rect.y + rect.height / 2;
      if (element !== tree.root && safeLabel(label) && visible.width >= 1 && visible.height >= 1
        && horizontal >= clip.x && horizontal < clip.x + clip.width && vertical >= clip.y && vertical < clip.y + clip.height) {
        choices.push({ label, frame: visible });
      }
      if (scrollControl(element)) clip = visible;
    }
    for (const child of element.children) visit(child, clip);
  }
  visit(tree.root, bounds);
  return choices.sort((first, second) => first.frame.y - second.frame.y || first.frame.x - second.frame.x);
}

// An absent selector checks the whole tree, including titles behind the status strip,
// clipped descendants and labels beyond the picture picker's limit.
export function missingLabels(before: readonly PickLabel[], tree: ElementTree) {
  const missing = new Set(before.map(item => labelKey(item.label)));
  function visit({ label, children }: TreeElement) {
    if (label) missing.delete(labelKey(label));
    if (missing.size) children.forEach(visit);
  }
  visit(tree.root);
  return before.filter(item => missing.has(labelKey(item.label)));
}

export function labelAt(labels: readonly PickLabel[], horizontal: number, vertical: number) {
  let best = -1, area = Infinity;
  labels.forEach(({ frame }, index) => {
    if (horizontal >= frame.x && horizontal < frame.x + frame.width && vertical >= frame.y && vertical < frame.y + frame.height
      && frame.width * frame.height <= area) {
      best = index;
      area = frame.width * frame.height;
    }
  });
  return best;
}

export function picturePoint(picture: Picture, bounds: Rect, horizontal: number, vertical: number): [number, number] {
  const scale = Math.min(bounds.width / picture.width, bounds.height / picture.height);
  return [(horizontal - bounds.x - bounds.width / 2) / scale + picture.width / 2,
    (vertical - bounds.y - bounds.height / 2) / scale + picture.height / 2];
}

export function labelChecks(result: TapResult, selected: readonly string[], allowNew: boolean): LabelCheck[] | null {
  const missing = new Set(allowNew ? result.missing?.map(item => item.label)
    : result.checks.flatMap(check => 'absent' in check ? [check.absent.label] : []));
  const available = new Set(allowNew ? [...result.labels.map(item => item.label), ...missing] : result.checks.map(checkLabel));
  if (selected.length > available.size || new Set(selected.map(labelKey)).size !== selected.length
    || selected.some(label => !available.has(label) || !safeLabel(label))) return null;
  return selected.map((label): LabelCheck => missing.has(label)
    ? { absent: { label, exact: true } } : { visible: { label, exact: true } });
}

/** Draw the selection outside a checked label so it never covers the check. */
export function labelOutlines(expected: readonly Rect[], selected?: Rect) {
  const rings = expected.map(frame => ({ frame, color: '#30b65d', width: 1.5 }));
  if (selected) {
    const frame = { x: selected.x - 2, y: selected.y - 2, width: selected.width + 4, height: selected.height + 4 };
    rings.push({ frame, color: '#fff', width: 2 }, { frame, color: '#007aff', width: 1 });
  }
  return rings;
}
