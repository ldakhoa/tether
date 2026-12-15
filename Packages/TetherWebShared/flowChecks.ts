export type Expected = ({ id: string; text?: never; ignore_numbers?: never } | { text: string; id?: never; ignore_numbers?: boolean }) & {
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

export function roleKey(role?: string) {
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
