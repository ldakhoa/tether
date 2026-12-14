import type { ElementTree, Rect, TreeElement } from '../types.ts';

type Expected = ({ id: string; text?: never; ignore_numbers?: never } | { text: string; id?: never; ignore_numbers?: boolean }) & {
  role?: string;
  checked?: boolean;
  selected?: boolean;
};
export type Change = { list: 'appear' | 'gone'; item: Expected };
export type Expectation = { appear?: Expected[]; gone?: Expected[] };

export function changes(expect?: Expectation): Change[] {
  return (['appear', 'gone'] as const).flatMap(list => (expect?.[list] ?? []).map(item => ({ list, item })));
}

export function expectation(rows: Change[]): Expectation | undefined {
  if (!rows.length) return undefined;
  const result: Expectation = {};
  for (const { list, item } of rows) (result[list] ??= []).push(item);
  return result;
}

function roleKey(role?: string) {
  return role?.replace(/[ _-]/g, '').toLowerCase().replace(/^(xcuielementtype|ax)/, '')
    .replace(/^pushbutton$/, 'button').replace(/^statictext$/, 'text');
}

export function changeKey({ list, item }: Change) {
  return JSON.stringify([list, item.id, item.ignore_numbers ? numberShape(item.text) : item.text,
    roleKey(item.role), item.checked, item.selected, Boolean(item.ignore_numbers)]);
}

function numberShape(text: string) {
  return text.replace(/\p{N}+/gu, '0');
}

export function toggleNumbers({ list, item }: Change): Change | undefined {
  if (!item.text || !/\p{N}/u.test(item.text)) return;
  const { ignore_numbers, ...exact } = item;
  return { list, item: ignore_numbers ? exact : { ...exact, ignore_numbers: true } };
}

function covers(first: Expected, second: Expected) {
  return first.id === second.id && (first.ignore_numbers
    ? second.text !== undefined && numberShape(first.text) === numberShape(second.text)
    : !second.ignore_numbers && first.text === second.text)
    && (first.role === undefined || roleKey(first.role) === roleKey(second.role))
    && (first.checked === undefined || first.checked === second.checked)
    && (first.selected === undefined || first.selected === second.selected);
}

export function changeError(rows: Change[], { list, item }: Change): string | null {
  const name = item.id ?? item.text;
  if (!name.trim() || (item.role !== undefined && !roleKey(item.role)?.trim())) return 'Enter a nonempty name and omit unused fields.';
  if (name.includes('${') || item.role?.includes('${')) return 'Variable references are not supported here.';
  if (item.ignore_numbers && !/\p{N}/u.test(item.text)) return 'Ignoring numbers requires a label containing a number.';
  if (rows.length >= 64) return 'A touch can have up to 64 checks.';
  for (const row of rows) {
    if (list === row.list) {
      if (covers(row.item, item) && covers(item, row.item)) return 'This check is already included.';
    } else if (list === 'gone' ? covers(item, row.item) : covers(row.item, item)) {
      return 'This would require and exclude the same element.';
    }
  }
  return null;
}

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
  let hasInput = false;
  function visit(element: TreeElement, clip: Rect) {
    const { frame, identifier, role, label, traits, checked } = element;
    if (inputControl(element)) {
      hasInput = true;
      return;
    }
    if (element !== tree.root && frame && frame.width > 0 && frame.height > 0) {
      const horizontal = frame.x + frame.width / 2;
      const vertical = frame.y + frame.height / 2;
      if (horizontal >= clip.x && horizontal < clip.x + clip.width && vertical >= clip.y && vertical < clip.y + clip.height) {
        const id = safeIdentifier(identifier) && !/\d{4}/.test(identifier) ? identifier : undefined;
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
  return { width, height, candidates, counts, hasInput };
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
  wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms)), onFirst?: (tree: ElementTree) => void): Promise<Change[] | null> {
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
  return suggestChanges(before, after, later);
}

export async function observeChanges(...args: Parameters<typeof readChanges>): Promise<Change[]> {
  return await readChanges(...args) ?? [];
}
