import { isAlias, isMap, isNode, isScalar, isSeq, parseDocument, visit } from 'yaml';
import type { SelectorSuggestion } from './dashboard.ts';

export type Review = { error: string } | { before: string; after: string; copy: string; line: number };
type Selector = Record<string, unknown>;

const unsupported = { error: 'Use a single YAML flow without duplicate keys, tags, anchors or aliases.' };
const mismatch = { error: 'This step does not match the patch. Choose the original flow revision.' };
const sizeLimit = 1_048_576;
const tooLarge = { error: 'The flow and its copy must each fit in 1 MiB.' };

function parse(source: string) {
  const doc = parseDocument(source, { prettyErrors: false, uniqueKeys: false, logLevel: 'error' });
  if (doc.errors.length || doc.warnings.length || !isMap(doc.contents)) return null;
  visit(doc, (_, node, parents) => {
    if (parents.length > 80 || isAlias(node) || (isNode(node) && (node.anchor || node.tag))) throw new Error();
    if (isMap(node)) {
      const keys = new Set<string>();
      for (const { key } of node.items) {
        if (!isScalar(key) || typeof key.value !== 'string' || keys.has(key.value) || key.value === '<<') throw new Error();
        keys.add(key.value);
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
  return name === 'launchApp' ? 'launch' : name === 'clearState' ? 'clear_state' : name;
}

function validSelector(value: Selector, replacement: boolean) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  if (replacement && !((value.id !== undefined && value.label === undefined && value.exact === undefined) ||
      (value.label !== undefined && value.id === undefined && value.exact === true))) return false;
  return (value.id ?? value.label ?? value.role) !== undefined && Object.entries(value).every(([key, field]) => {
    switch (key) {
      case 'id': case 'label': case 'role':
        return typeof field === 'string' && field.trim() !== '' && !/[\p{Cc}\u2028\u2029\ufffe\uffff]/u.test(field)
          && (!replacement || (!field.includes('${') && new TextEncoder().encode(field).length <= 128));
      case 'exact': return typeof field === 'boolean' && value.label !== undefined;
      case 'index': return !replacement && Number.isSafeInteger(field) && Number(field) >= 0;
      case 'within': return typeof field === 'number' && Math.round(field * 1000) >= 1 && Math.round(field * 1000) <= 600000;
      default: return false;
    }
  });
}

export function reviewSelector(bytes: ArrayBuffer, patch: SelectorSuggestion['patch'], actions: readonly string[]): Review {
  const index = actions.length - 1;
  const action = actions[index];
  if (bytes.byteLength > sizeLimit) return tooLarge;
  if (!Array.isArray(patch) || patch.length !== 1 || index < 0 || index >= 10000 ||
      !['tap', 'double_tap', 'long_press', 'pinch'].includes(action)) return mismatch;
  const [edit] = patch;
  const direct = `/steps/${index}/${action}`;
  const nested = edit?.path === `${direct}/target`;
  if (edit?.op !== 'replace' || (!nested && (edit.path !== direct || action === 'pinch')) || !validSelector(edit.value, true)) return mismatch;
  try {
    const source = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes);
    const doc = parse(source);
    if (!doc) return unsupported;
    const steps = doc.get('steps', true);
    if (!isSeq(steps) || actions.some((name, position) => actionName(steps.items[position]) !== name)) return mismatch;
    const path = ['steps', index, action, ...(nested ? ['target'] : [])];
    const target = doc.getIn(path, true);
    if ((!isScalar(target) && !isMap(target)) || !target.range) return mismatch;
    const original = target.toJSON() as Selector | string;
    if (typeof original === 'string' ? !original.trim() : !validSelector(original, false)) return mismatch;
    if ((typeof original === 'string' ? undefined : original.within) !== edit.value.within) {
      return { error: 'The wait time differs. Check the original flow and its variables.' };
    }
    if (typeof original !== 'string' && Object.keys(original).length === Object.keys(edit.value).length &&
        Object.entries(original).every(([key, field]) => edit.value[key] === field)) {
      return { error: 'This step already uses the suggested selector.' };
    }
    const [start, end] = target.range;
    if (end - start > 8192) return { error: 'This selector is too large to preview. Check the patch with the CLI.' };
    const before = source.slice(start, end).trimEnd();
    const after = JSON.stringify(edit.value);
    const copy = source.slice(0, start) + after + source.slice(start + before.length);
    if (new TextEncoder().encode(copy).length > sizeLimit) return tooLarge;
    const checked = parse(copy);
    doc.setIn(path, edit.value);
    if (!checked || JSON.stringify(doc.toJS()) !== JSON.stringify(checked.toJS())) return unsupported;
    return { before, after, copy, line: source.slice(0, start).split(/\r\n?|\n/).length };
  } catch {
    return unsupported;
  }
}
