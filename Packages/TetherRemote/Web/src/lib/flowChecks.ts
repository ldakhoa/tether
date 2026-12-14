import type { Press } from './flowCapture.ts';
import { changeError, changeKey, changes, expectation, safeIdentifier, sensitiveIdentifier, stableLabel } from './flowEffects.ts';
import type { Change } from './flowEffects.ts';
import { timeOrDate } from './flowLabels.ts';

export type ObservedChecks = ReadonlyMap<Press, Change[]>;

export function withChecks(press: Press, additions: ObservedChecks): Press {
  const extra = additions.get(press);
  return extra?.length ? { ...press, expect: expectation([...changes(press.expect), ...extra]) } : press;
}

function eligible({ item }: Change) {
  if (item.id) return safeIdentifier(item.id) && !/\d{4}|[A-Za-z0-9]{32}/.test(item.id)
    && !sensitiveIdentifier(item.id);
  return stableLabel(item.text) && !timeOrDate(item.text) && !/\p{N}/u.test(item.text)
    && Boolean(item.role && /^[a-z][a-z0-9 _-]{0,48}$/i.test(item.role));
}

export class ReplayChecks {
  #matched = new WeakMap<Press, { rows: Change[] | null; fallback?: Change[] }>();
  #removed = new WeakMap<Press, Set<string>>();

  resetMatch() {
    this.#matched = new WeakMap();
  }

  record(press: Press, rows: Change[] | null) {
    this.#matched.set(press, { rows });
  }

  transfer(previous: Press, next: Press) {
    const removed = new Set(this.#removed.get(previous));
    const retained = new Set(changes(next.expect).map(changeKey));
    for (const row of changes(previous.expect)) {
      if (!retained.has(changeKey(row))) removed.add(changeKey(row));
    }
    this.#removed.set(next, removed);
    const matched = this.#matched.get(previous);
    if (matched) this.#matched.set(next, matched);
  }

  candidates(press: Press) {
    const sample = this.#matched.get(press);
    if (!sample) return;
    const manual = changes(press.expect);
    const removed = this.#removed.get(press);
    const included: Change[] = [];
    const excluded: Change[] = [];
    for (const row of sample.rows ?? sample.fallback ?? []) {
      if (!eligible(row) || changeError([...manual, ...included], row)) continue;
      if (removed?.has(changeKey(row))) excluded.push(row);
      else included.push(row);
    }
    return { included, excluded, verifyOnly: sample.rows === null };
  }

  remove(press: Press, row?: Change) {
    if (!row) return this.#removed.delete(press);
    if (!this.candidates(press)?.included.includes(row)) return false;
    const removed = this.#removed.get(press) ?? new Set<string>();
    removed.add(changeKey(row));
    this.#removed.set(press, removed);
    return true;
  }

  confirm(press: Press, rows: Change[] | null) {
    const sample = this.#matched.get(press);
    if (!sample) return;
    if (sample.rows === null) sample.fallback = rows ?? [];
    const seen = new Set(rows?.map(changeKey));
    const repeated = (row: Change) => seen.has(changeKey(row));
    const suggestions = (sample.rows ?? []).filter(repeated);
    const extra = this.candidates(press)!.included.filter(repeated);
    return { suggestions, extra };
  }
}
