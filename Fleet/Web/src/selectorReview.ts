import { isAlias, isMap, isNode, isPair, isScalar, isSeq, parseDocument, visit } from 'yaml';
import { changeError, changes, toggleNumbers, type Change, type Expectation, type Expected } from '../../../Packages/TetherWebShared/flowChecks.ts';
import { nativeAction, selectorPath, validFailedExpectation, validPlace, validSelector, type FailedExpectation, type SelectorSuggestion } from './dashboard.ts';

export type Review = { error: string } | { before: string; after: string; copy: string; line: number };
type Selector = Record<string, unknown>;

const unsupported = { error: 'Use a single YAML flow without duplicate keys, tags, anchors or aliases.' };
const mismatch = { error: 'This step does not match the patch. Choose the original flow revision.' };
const sizeLimit = 1_048_576;
const tooLarge = { error: 'The flow and its copy must each fit in 1 MiB.' };
const integerFields = new Set(['version', 'index', 'duration_ms', 'durationMs']);
const unsignedInteger = /^(?:\+?(?:0|[1-9][0-9]*)|0o[0-7]+|0x[0-9a-fA-F]+)$/;
const invalidInteger = new Error('Use unquoted integers for the flow version, selector indexes and gesture durations.');

function parse(source: string) {
  const doc = parseDocument(source, {
    prettyErrors: false, uniqueKeys: false, logLevel: 'error',
    // Removing the last check rewrites the whole touch. Use the runner's scalar
    // rules even with a YAML 1.1 directive, so labels like Yes stay strings.
    schema: 'core',
    customTags: tags => [{
      // Plain 007, +007 and -007 are strings. Resolve them before the integer rule.
      tag: 'tag:yaml.org,2002:str', default: true, test: /^[+-]?0[0-9]+$/, resolve: (text: string) => text,
    }, {
      // Binary and signed octal or hex coordinates must stay numbers.
      tag: 'tag:yaml.org,2002:int', default: true, test: /^(?:[+-]?0b[01]+|[+-]0o[0-7]+|[+-]0x[0-9a-fA-F]+)$/,
      resolve: (text: string) => (text.startsWith('-') ? -1 : 1) * Number(text.replace(/^[+-]/, '')),
    }, ...tags],
  });
  if (doc.errors.length || doc.warnings.length || !isMap(doc.contents)) return null;
  visit(doc, (_, node, parents) => {
    if (parents.length > 80 || isAlias(node) || (isNode(node) && (node.anchor || node.tag))) throw new Error();
    if (isScalar(node) && typeof node.value === 'number' &&
        (!Number.isFinite(node.value) || Math.abs(node.value) > Number.MAX_SAFE_INTEGER)) throw new Error();
    if (isMap(node)) {
      const keys = new Set<string>();
      // Variable names and launch options are supplied by the app.
      const appValues = parents.some(parent => isPair(parent) && isScalar(parent.key) && typeof parent.key.value === 'string' &&
        ['variables', 'arguments', 'environment', 'env'].includes(parent.key.value));
      for (const { key, value } of node.items) {
        if (!isScalar(key) || typeof key.value !== 'string' || keys.has(key.value) || key.value === '<<') throw new Error();
        keys.add(key.value);
        // The runner distinguishes 875 from 875.0 and 8.75e2. Check the
        // spelling before toJSON() can lose that distinction in either edit.
        if (!appValues && integerFields.has(key.value) &&
            (!isScalar(value) || typeof value.value !== 'number' || !unsignedInteger.test(value.source ?? ''))) throw invalidInteger;
      }
    }
  });
  const steps = doc.get('steps', true);
  const allowed = ['version', 'name', 'app_id', 'appId', 'variables', 'tags', 'viewport', 'steps'];
  if (doc.contents.items.some(({ key }) => !isScalar(key) || !allowed.includes(String(key.value))) ||
      (doc.has('version') && doc.get('version') !== 1) || (doc.has('app_id') && doc.has('appId'))) return null;
  return isSeq(steps) && steps.items.length <= 10000 ? doc : null;
}

function actionName(step: unknown) {
  const fields = isMap(step) ? step.items.map(({ key }) => isScalar(key) ? key.value : null)
    .filter(key => key !== 'expect' && key !== 'viewport') : [];
  const name = isScalar(step) ? step.value : fields.length === 1 ? fields[0] : null;
  if (typeof name !== 'string') return null;
  const action = nativeAction(name);
  if (action === 'button' && isMap(step)) {
    const args: unknown = step.get(name, true);
    const button = isScalar(args) ? args.value : isMap(args) && args.items.length === 1 ? args.get('button') : null;
    if (typeof button === 'string' && button.toLowerCase() === 'back') return 'back';
  }
  return action;
}

function validContainer(args: Selector, key: string, action: string, target: Selector | string) {
  if (args.duration_ms !== undefined && args.durationMs !== undefined) return false;
  if (action === 'pinch' && args.scale === undefined) return false;
  return Object.entries(args).every(([name, value]) => {
    if (name === key) return true;
    if (name === 'at') return action !== 'pinch' && validPlace(value) && (typeof target === 'string' || target.at === undefined);
    if (name === 'scale') return action === 'pinch' && typeof value === 'number' && value >= 0.1 && value <= 10 && value !== 1;
    return (name === 'duration_ms' || name === 'durationMs') && (action === 'long_press' || action === 'pinch') &&
      typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 60000;
  });
}

function selection(patch: SelectorSuggestion['patch'], actions: readonly string[]) {
  const index = actions.length - 1;
  const action = actions[index];
  if (!Array.isArray(patch) || patch.length !== 1) return;
  const [edit] = patch;
  const path = selectorPath(index, action, edit);
  if (!path) return;
  return { path, action, edit };
}

export async function reviewSelector(bytes: ArrayBuffer, patch: SelectorSuggestion['patch'], actions: readonly string[]): Promise<Review> {
  if (bytes.byteLength > sizeLimit) return tooLarge;
  const selected = selection(patch, actions);
  if (!selected) return mismatch;
  const { path, action, edit } = selected;
  if (Object.hasOwn(edit, 'sourceSha256')) {
    const expected = edit.sourceSha256;
    try {
      // The run, selected alternative or file may change during the digest.
      const file = bytes.slice(0);
      const snapshot = JSON.stringify([patch, actions]);
      const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', file));
      const current = new Uint8Array(bytes);
      if (current.length !== file.byteLength || !new Uint8Array(file).every((byte, i) => current[i] === byte) ||
          selection(patch, actions)?.edit !== edit || snapshot !== JSON.stringify([patch, actions])) return mismatch;
      const actual = Array.from(hash, byte => byte.toString(16).padStart(2, '0')).join('');
      if (actual !== expected) return { error: 'This file revision differs from the run. Choose the original flow.' };
      bytes = file;
    } catch {
      return { error: 'Cannot check this file revision here. Check the patch with the CLI.' };
    }
  }
  return reviewEdit(bytes, actions, doc => {
    // A step viewport is valid only for point gestures, never for a selector.
    if (doc.hasIn(['steps', path[1], 'viewport'])) return mismatch;
    const target = doc.getIn(path, true);
    if ((!isScalar(target) && !isMap(target)) || !target.range) return mismatch;
    const original = target.toJSON() as Selector | string;
    if (typeof original === 'string' ? !original.trim() : !validSelector(original, false, action)) return mismatch;
    if (path.length === 4) {
      const args = doc.getIn(path.slice(0, -1), true);
      if (!isMap(args) || !validContainer(args.toJSON(), String(path[3]), action, original)) return mismatch;
    }
    const options: Selector = typeof original === 'string' ? {} : original;
    if (options.within !== edit.value.within || options.timeout !== edit.value.timeout) {
      return { error: 'The wait time differs. Check the original flow and its variables.' };
    }
    if (JSON.stringify(options.at) !== JSON.stringify(edit.value.at)) {
      return { error: 'The touch position differs. Check the original flow.' };
    }
    if (typeof original !== 'string' && Object.keys(original).length === Object.keys(edit.value).length &&
        Object.entries(original).every(([key, field]) => JSON.stringify(edit.value[key]) === JSON.stringify(field))) {
      return { error: 'This step already uses the suggested selector.' };
    }
    return { path, value: edit.value };
  });
}

// Compare checks using the runner's names without rewriting the source entries.
function asCheck(source: Expected): Expected | undefined {
  if (!source || typeof source !== 'object' || ('text' in source) === ('id' in source)) return;
  if (!('ignoreNumbers' in source)) return source;
  const { ignoreNumbers, ...fields } = source;
  if ('ignore_numbers' in fields || typeof ignoreNumbers !== 'boolean') return;
  if (!ignoreNumbers) return fields;
  return fields.text ? { ...fields, ignore_numbers: true } : undefined;
}

function validChecks(expect: Expectation) {
  if (!expect || typeof expect !== 'object' || Array.isArray(expect) ||
      Object.keys(expect).some(key => key !== 'appear' && key !== 'gone')) return false;
  const seen: Change[] = [];
  for (const list of ['appear', 'gone'] as const) {
    if (!(list in expect)) continue;
    const entries = expect[list];
    if (!Array.isArray(entries) || entries.length > 64) return false;
    for (const source of entries) {
      const item = asCheck(source);
      if (!item) return false;
      for (const [key, field] of Object.entries(item)) {
        if (['text', 'id', 'role'].includes(key) ? typeof field !== 'string'
          : !['selected', 'checked', 'ignore_numbers'].includes(key) || typeof field !== 'boolean') return false;
      }
      if ((item.ignore_numbers && !item.text) || changeError(seen, { list, item })) return false;
      seen.push({ list, item });
    }
  }
  return seen.length > 0;
}

export function reviewExpectation(bytes: ArrayBuffer, check: FailedExpectation, operation: 'remove' | 'ignore-numbers',
                                  actions: readonly string[]): Review {
  const index = actions.length - 1;
  if (bytes.byteLength > sizeLimit) return tooLarge;
  if (index < 0 || index >= 10000 || !['tap', 'double_tap', 'long_press', 'pinch'].includes(actions[index]) ||
      !validFailedExpectation(check)) return mismatch;
  const { group, entry, expected } = check;
  return reviewEdit(bytes, actions, doc => {
    const path = ['steps', index];
    const node = doc.getIn(path, true);
    if (!isMap(node)) return mismatch;
    const step = node.toJSON();
    const expect: Expectation = step.expect;
    if (!validChecks(expect)) return { error: 'Check the original expectations and variables with the CLI.' };
    const entries = expect[group];
    const source = entries?.[entry - 1];
    const item = source && asCheck(source);
    if (!entries || !source || !item) return mismatch;
    if (expected && (['id', 'text', 'role'] as const).some(key => expected[key] !== undefined && expected[key] !== item[key])) {
      return { error: 'This check differs from the run. Choose the original flow revision.' };
    }
    const relaxed = !item.ignore_numbers && toggleNumbers({ list: group, item });
    if (Boolean(relaxed) !== check.numeric) return mismatch;
    if (operation === 'ignore-numbers' && relaxed) {
      if ('ignoreNumbers' in source) source.ignoreNumbers = true;
      else entries[entry - 1] = relaxed.item;
      if (!validChecks(expect)) return { error: 'Ignoring numbers would duplicate or conflict with another check.' };
    } else if (operation === 'remove') {
      entries.splice(entry - 1, 1);
      if (!entries.length) delete expect[group];
      if (!changes(expect).length) {
        delete step.expect;
        return { path, value: step };
      }
    } else return mismatch;
    return { path: [...path, 'expect'], value: expect };
  });
}

type Edit = { path: (string | number)[]; value: object } | { error: string };

function reviewEdit(bytes: ArrayBuffer, actions: readonly string[],
                    prepare: (doc: NonNullable<ReturnType<typeof parse>>) => Edit): Review {
  try {
    const source = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    const doc = parse(source);
    if (!doc) return unsupported;
    const steps = doc.get('steps', true);
    if (!isSeq(steps) || actions.some((name, position) => actionName(steps.items[position]) !== name)) return mismatch;
    const edit = prepare(doc);
    if ('error' in edit) return edit;
    const { path } = edit;
    const target = doc.getIn(path, true);
    if ((!isScalar(target) && !isMap(target)) || !target.range) return mismatch;
    const [start, end] = target.range;
    if (end - start > 8192) return { error: 'This edit is too large to preview. Check the patch with the CLI.' };
    const before = source.slice(start, end).trimEnd();
    const after = JSON.stringify(edit.value);
    const copy = source.slice(0, start) + after + source.slice(start + before.length);
    if (new TextEncoder().encode(copy).length > sizeLimit) return tooLarge;
    const checked = parse(copy);
    doc.setIn(path, edit.value);
    if (!checked || JSON.stringify(doc.toJS()) !== JSON.stringify(checked.toJS())) return unsupported;
    return { before, after, copy, line: source.slice(0, start).split(/\r\n?|\n/).length };
  } catch (error) {
    if (error === invalidInteger) return { error: invalidInteger.message };
    return unsupported;
  }
}
