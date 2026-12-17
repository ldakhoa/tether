import { privateControl, safeIdentifier, sensitiveIdentifier } from './flowEffects.ts';
import type { Action, ReplayStep } from './flowCapture.ts';
import type { ElementTree, TreeElement } from '../types.ts';

type Typing = Extract<Action, { type: unknown }>;
type Saved = { value: string; plain: boolean };

function typing(step?: ReplayStep): step is Typing {
  return typeof step === 'object' && 'type' in step;
}

export function validFieldTree(tree: ElementTree) {
  const { width, height } = tree.screen;
  function valid(element: TreeElement): boolean {
    const { role, label, hint, identifier, value, traits = [], secure, frame } = element;
    return [role, identifier, label, hint, value].every(item => item === undefined || typeof item === 'string')
      && Array.isArray(traits) && traits.every(trait => typeof trait === 'string')
      && (secure === undefined || typeof secure === 'boolean')
      && (!frame || [frame.x, frame.y, frame.width, frame.height].every(Number.isFinite))
      && element.children.every(valid);
  }
  return tree.omitted === 0 && Number.isFinite(width) && Number.isFinite(height) && width > 0 && height > 0 && valid(tree.root);
}

export function protectedField(element: TreeElement) {
  const { traits = [], identifier, value, role } = element;
  return privateControl(traits.includes('nonSecure') ? { ...element, traits: traits.filter(trait => trait !== 'nonSecure') } : element)
    || /web(view|area)|flutter|sheet|dialog|alert/i.test(role ?? '')
    || [identifier, element.label, element.hint].some(name => sensitiveIdentifier(name)
      || /passphrase|credential|credit.?card|card.?number|cvv|one.?time|verification.?code/i.test(name ?? ''))
    || Boolean(role === 'TextField' && value && (/[•●]|\*{3}|^\*+$/.test(value) || identifier?.toLowerCase().includes(value.toLowerCase())));
}

function focusedValue(tree: ElementTree, id: string) {
  const { width, height } = tree.screen;
  if (!validFieldTree(tree)) return;
  let matches = 0, focused = 0;
  let result: string | undefined;
  function visit(element: TreeElement, inherited: boolean) {
    const { role, identifier, traits = [], value, frame } = element;
    const hasFocus = traits.includes('focused');
    if (hasFocus) focused++;
    if (identifier === id) matches++;
    const blocked = inherited || protectedField(element);
    if (!blocked && hasFocus && identifier === id && role === 'TextField' && traits.includes('nonSecure')
      && element.enabled === true && frame && frame.width > 0 && frame.height > 0 && frame.x >= 0 && frame.y >= 0
      && frame.x + frame.width <= width && frame.y + frame.height <= height
      && typeof value === 'string' && value && value !== element.hint && value !== element.label && !value.includes('\0')
      && Array.from(value).length < 500) result = value;
    for (const child of element.children) visit(child, blocked);
  }
  visit(tree.root, false);
  return matches === 1 && focused === 1 ? result : undefined;
}

export class FieldInputs {
  #saved = new WeakMap<Typing, Saved>();
  #pending?: { step: Typing; id: string };
  #reading = false;

  begin(step: Typing, previous?: Action) {
    const id = typeof previous === 'object' && 'tap' in previous && 'id' in previous.tap ? previous.tap.id : undefined;
    this.#pending = safeIdentifier(id) && !sensitiveIdentifier(id) ? { step, id } : undefined;
  }

  invalidate() {
    this.#pending = undefined;
  }

  edited() {
    if (!this.#pending) return;
    this.#saved.delete(this.#pending.step);
    this.#pending = { ...this.#pending };
  }

  source(steps: readonly Action[], index: number) {
    const previous = steps[index - 1];
    if (this.#pending && index === steps.length - 1 && steps[index] === this.#pending.step
      && typeof previous === 'object' && 'tap' in previous && 'id' in previous.tap && previous.tap.id === this.#pending.id) {
      return this.#pending.id;
    }
  }

  async readStable(steps: readonly Action[], read: () => Promise<ElementTree>, active: () => boolean,
    wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms))) {
    const pending = this.#pending;
    const index = steps.length - 1;
    const id = this.source(steps, index);
    if (!pending || !id || this.#saved.has(pending.step)) return false;
    const current = () => pending === this.#pending && active();
    await wait(550);
    if (!current() || this.#reading) return false;
    this.#reading = true;
    try {
      const first = focusedValue(await read(), id);
      if (!first || !current()) return false;
      await wait(220);
      if (!current()) return false;
      const second = await read();
      return current() && this.read(steps, index, second, first);
    } catch {
      return false;
    } finally {
      this.#reading = false;
    }
  }

  read(steps: readonly Action[], index: number, tree: ElementTree, expected?: string) {
    const id = this.source(steps, index);
    const step = steps[index];
    if (!id || !typing(step) || !step.type.clear || this.#saved.has(step)) return false;
    const value = focusedValue(tree, id);
    if (!value || (expected !== undefined && value !== expected)) return false;
    for (const other of steps) {
      const saved = typing(other) && this.#saved.get(other);
      if (saved && saved.value.includes(value)) saved.plain = false;
    }
    this.#saved.set(step, { value, plain: false });
    return true;
  }

  transfer(previous: Typing, next: Typing) {
    const saved = this.#saved.get(previous);
    if (saved) {
      this.#saved.delete(previous);
      this.#saved.set(next, saved);
    }
    if (previous === this.#pending?.step) this.#pending.step = next;
  }

  mode(step: Typing) {
    const saved = this.#saved.get(step);
    return saved ? saved.plain ? 'text' : 'secret' : undefined;
  }

  equal(first: Action, second: Typing) {
    const saved = typing(first) && this.#saved.get(first);
    const other = this.#saved.get(second);
    return Boolean(saved && !saved.plain && other && !other.plain && saved.value === other.value);
  }

  change(steps: readonly Action[], step: Typing, mode: 'secret' | 'text' | 'forget') {
    const saved = this.#saved.get(step);
    if (!saved || !steps.includes(step)) return false;
    if (mode === 'text' && saved.value.includes('${')) return false;
    for (const other of steps) {
      if (other === step || !typing(other)) continue;
      if (step.type.secret === other.type.secret) return false;
      const record = this.#saved.get(other);
      if (!record) continue;
      if (mode === 'text' && !record.plain && saved.value.includes(record.value)) return false;
      if (mode === 'secret' && record.value.includes(saved.value)) record.plain = false;
    }
    if (mode === 'forget') this.#saved.delete(step);
    else saved.plain = mode === 'text';
    return true;
  }

  forReplay(steps: readonly ReplayStep[]) {
    const inputs = new Map<string, string>();
    for (const step of steps) {
      if (!typing(step)) continue;
      const saved = this.#saved.get(step);
      if (saved) inputs.set(step.type.secret, saved.value);
    }
    return inputs;
  }

  forFile(step: ReplayStep) {
    if (!typing(step)) return step;
    const saved = this.#saved.get(step);
    return saved?.plain ? { type: { text: saved.value, clear: step.type.clear } } : step;
  }
}
