import type { ElementTree, Rect, TreeElement } from '../types.ts';

import { roleKey, type Change, type Expected } from '../../../../TetherWebShared/flowChecks.ts';
export { changes, expectation, changeKey, toggleNumbers, changeError, type Change, type Expectation } from '../../../../TetherWebShared/flowChecks.ts';

export function safeIdentifier(value?: string): value is string {
  return Boolean(value && !value.includes('://') && /^[A-Za-z_][A-Za-z0-9_:/.-]{0,119}$/.test(value));
}

export function privateControl(element: TreeElement): boolean {
  return element.secure === true || [element.role, ...(element.traits ?? [])].some(kind => /keyboard|secure|password|keycap|^key$/.test(roleKey(kind) ?? ''));
}

export function sensitiveIdentifier(identifier?: string) {
  return /password|secret|token|keycap|passcode|authcode|api[_-]?key|(?:^|[.:/_-])(?:pin|otp)(?:$|[.:/_-])/i.test(identifier ?? '');
}

export function inputControl(element: TreeElement): boolean {
  return privateControl(element) || [element.role, ...(element.traits ?? [])].some(kind => /field|input|edit|textarea|textbox|textview|searchbox/.test(roleKey(kind) ?? ''))
    || sensitiveIdentifier(element.identifier);
}

export function scrollControl(element: TreeElement): boolean {
  return [element.role, ...(element.traits ?? [])].some(kind =>
    /^(scrollarea|scrollable|scrollview|horizontalscrollview|list|listview|table|collectionview|recyclerview|webarea|webview)$/.test(roleKey(kind) ?? ''));
}

export function safeLabel(label?: string): label is string {
  return Boolean(label && label.length <= 160 && label.trim() && !/[\p{C}@]|\$\{|:\/\/|[•●*]{3}/u.test(label)
    && !/\b(password|passcode|secret|bearer|token|pin|otp|api[ _-]?key|verification code|security code)\b/i.test(label)
    && !/\p{N}{6}|(?:\p{N}[ -]?){12}|^\s*\p{N}{4,}\s*$|[a-zA-Z0-9_-]{24,}/u.test(label));
}

export function stableLabel(text?: string): text is string {
  return Boolean(safeLabel(text) && /\p{L}/u.test(text)
    && !/\p{N}{4}|\p{N}[:/.\-]\p{N}/u.test(text)
    && !/\p{N}\s*(?:ms|s|m|h|d|sec(?:onds?)?|min(?:utes?)?|hours?|days?|weeks?|months?|years?|am|pm)\b/iu.test(text)
    && !(/\p{N}/u.test(text) && /\b(?:ago|jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\w*\b/i.test(text)));
}

interface Candidate {
  item: Expected;
  owner?: string;
  top: number;
  checked?: boolean;
  selected?: boolean;
}

interface Sample {
  width: number;
  height: number;
  candidates: Map<string, Candidate | null>;
  counts: Map<string, string>;
  hasInput: boolean;
  controls: Map<string, { identity: string; checked: boolean }>;
  layout: string;
}

export interface Transition {
  id: string;
  identity: string;
  checked: boolean;
}

export function transition(id: string, before: Sample, after: Sample, later: Sample, elapsed: number): Transition | undefined {
  if (!(elapsed >= 0 && elapsed <= 3000) || before.layout !== after.layout || after.layout !== later.layout) return;
  const first = before.controls.get(id);
  if (!first) return;
  for (const sample of [after, later]) {
    const item = sample.controls.get(id);
    if (!item || item.identity !== first.identity || item.checked === first.checked) return;
  }
  return { id, identity: first.identity, checked: !first.checked };
}

export function intersect(first: Rect, second: Rect): Rect {
  const left = Math.max(first.x, second.x);
  const top = Math.max(first.y, second.y);
  return { x: left, y: top, width: Math.min(first.x + first.width, second.x + second.width) - left,
    height: Math.min(first.y + first.height, second.y + second.height) - top };
}

export function effectSample(tree: ElementTree): Sample | null {
  const { width, height } = tree.screen;
  if (tree.omitted || !(width > 0 && height > 0)) return null;
  const candidates = new Map<string, Candidate | null>();
  const counts = new Map<string, string>();
  const controls: Sample['controls'] = new Map();
  const rows: TreeElement[] = [];
  const ids = new Set<string>();
  const repeated = new Set<string>();
  let hasInput = false;
  let blocked = false;
  function visit(element: TreeElement, clip: Rect) {
    const { frame, identifier, role, label, traits, checked } = element;
    const kind = roleKey(role) ?? '';
    if (identifier) {
      if (ids.has(identifier)) repeated.add(identifier);
      ids.add(identifier);
    }
    if (element !== tree.root) rows.push(element);
    if (/^(alert|dialog|sheet|keyboard|tabbar|tabbaritem)$/.test(kind)) blocked = true;
    if (/^(tabbar|tabbaritem)$/.test(kind)) return;
    if (inputControl(element)) {
      hasInput = true;
      return;
    }
    if (element !== tree.root && frame && frame.width > 0 && frame.height > 0) {
      const horizontal = frame.x + frame.width / 2;
      const vertical = frame.y + frame.height / 2;
      if (horizontal >= clip.x && horizontal < clip.x + clip.width && vertical >= clip.y && vertical < clip.y + clip.height) {
        const id = safeIdentifier(identifier) && !/\d{4}/.test(identifier) ? identifier : undefined;
        if (id && /^(switch|toggle|checkbox)$/.test(kind) && typeof checked === 'boolean'
          && element.enabled === true && element.path && (!label || stableLabel(label))
          && frame.x >= clip.x && frame.y >= clip.y && frame.x + frame.width <= clip.x + clip.width
          && frame.y + frame.height <= clip.y + clip.height) {
          controls.set(id, { checked, identity: JSON.stringify([width, height, element.path, role, label,
            frame.x, frame.y, frame.width, frame.height]) });
        }
        const text = stableLabel(label) ? label : undefined;
        if (text && /\p{N}/u.test(text)) {
          const shape = text.replace(/\p{N}+/gu, '#');
          counts.set(shape, counts.has(shape) ? '' : text);
        }
        const add = (item: Expected, owner?: string) => {
          const key = item.id ? `id:${item.id}` : `text:${roleKey(item.role)}:${item.text}`;
          candidates.set(key, candidates.has(key) ? null : { item, owner, top: frame.y,
            checked: typeof checked === 'boolean' ? checked : undefined, selected: traits?.includes('selected') });
          return key;
        };
        const owner = id ? add({ id }) : undefined;
        if (text && role && /^[a-z][a-z0-9 _-]{0,48}$/i.test(role) && roleKey(role)) add({ text, role }, owner);
      }
      if (scrollControl(element)) {
        clip = intersect(clip, frame);
      }
    }
    for (const child of element.children) visit(child, clip);
  }
  visit(tree.root, { x: 0, y: 0, width, height });
  if (hasInput) {
    for (const key of candidates.keys()) if (key.startsWith('text:')) candidates.delete(key);
    counts.clear();
  }
  if (hasInput || blocked || controls.size > 64) controls.clear();
  for (const id of repeated) controls.delete(id);
  // A flat snapshot cannot tell which of two overlapping controls is on top.
  // Keep only geometry and the names of eligible controls between samples.
  for (const item of rows) {
    const id = item.identifier;
    if (!id || !controls.has(id) || !item.frame) continue;
    const frame = item.frame;
    if (rows.some(other => {
      if (other === item || /^(application|window|group|scrollarea|list)$/.test(roleKey(other.role) ?? '')) return false;
      if (!other.frame) return true;
      const overlap = intersect(frame, other.frame);
      return overlap.width > 0 && overlap.height > 0;
    })) controls.delete(id);
  }
  const layout = controls.size ? JSON.stringify(rows.map(({ path, role, frame, enabled, identifier, label }) =>
    [path, role, enabled, safeIdentifier(identifier) && identifier, stableLabel(label) && label,
      frame?.x, frame?.y, frame?.width, frame?.height])) : '';
  return { width, height, candidates, counts, hasInput, controls, layout };
}

export function suggestChanges(before: Sample, after: Sample, later: Sample): Change[] {
  const samples = [before, after, later];
  if (samples.some(sample => sample.width !== before.width || sample.height !== before.height)) return [];
  const allowText = !samples.some(sample => sample.hasInput);
  function collect(list: Change['list'], source: Sample, other: Sample) {
    const picks: Candidate[] = [];
    for (const [key, candidate] of source.candidates) {
      if (!candidate) continue;
      const { item, checked, selected } = candidate;
      if (item.text) {
        const owner = candidate.owner;
        if (!allowText || (owner && !samples.every(sample => sample.candidates.get(owner)))) continue;
        const shape = item.text.replace(/\p{N}+/gu, '#');
        if (samples.some(sample => sample.counts.has(shape) && sample.counts.get(shape) !== item.text)) continue;
      }
      const previous = other.candidates.get(key);
      const final = later.candidates.get(key);
      if (list === 'gone') {
        if (previous === undefined && final === undefined) picks.push(candidate);
      } else if (final && checked === final.checked && selected === final.selected) {
        if (previous === undefined) picks.push(candidate);
        else if (previous && !candidate.owner) {
          const state: Expected = { ...item };
          if (previous.checked !== undefined && checked !== undefined && previous.checked !== checked) state.checked = checked;
          if (previous.selected !== undefined && selected !== undefined && previous.selected !== selected) state.selected = selected;
          if (state.checked !== undefined || state.selected !== undefined) picks.push({ ...candidate, item: state });
        }
      }
    }
    return picks.sort((first, second) => Number(!first.item.id) - Number(!second.item.id) || first.top - second.top)
      .slice(0, 4).map(({ item }) => ({ list, item }));
  }
  return [...collect('appear', after, before), ...collect('gone', before, after)];
}

export async function readChanges(before: Sample, read: () => Promise<ElementTree>, active: () => boolean,
  wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms)), onFirst?: (tree: ElementTree) => void,
  onSettled?: (after: Sample, later: Sample) => void): Promise<Change[] | null> {
  await wait(450);
  if (!active()) return null;
  const tree = await read();
  if (!active()) return null;
  onFirst?.(tree);
  const after = effectSample(tree);
  if (!active() || !after) return null;
  await wait(1500);
  if (!active()) return null;
  const later = effectSample(await read());
  if (!active() || !later || [after, later].some(sample => sample.width !== before.width || sample.height !== before.height)) return null;
  onSettled?.(after, later);
  return suggestChanges(before, after, later);
}

export async function observeChanges(...args: Parameters<typeof readChanges>): Promise<Change[]> {
  return await readChanges(...args) ?? [];
}
