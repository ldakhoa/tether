import { intersect, safeLabel, scrollControl } from './flowEffects.ts';
import { canTakePicture } from './flowPictures.ts';
import type { Picture } from './flowPictures.ts';
import type { ElementTree, Rect, TreeElement } from '../types.ts';

export interface PickLabel {
  label: string;
  frame: Rect;
}

export type LabelCheck = { visible: { label: string; exact: true } };

export interface TapResult {
  picture?: Picture;
  labels: readonly (PickLabel & { previous?: boolean })[];
  checks: readonly LabelCheck[];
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
  const available = new Set(allowNew ? result.labels.map(item => item.label) : result.checks.map(check => check.visible.label));
  if (selected.length > available.size || new Set(selected.map(labelKey)).size !== selected.length
    || selected.some(label => !available.has(label) || !safeLabel(label))) return null;
  return selected.map(label => ({ visible: { label, exact: true } }));
}
