export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export interface DeviceRow {
  preview?: { host: string; device: string };
  browserDisabled?: boolean;
  key: string;
  name: string;
  host: string;
  platform?: string;
  factor?: string;
  model?: string;
  state?: string;
  detail: string;
  status: { tone: string; text: string };
  waiting: string;
  favorite: boolean;
  hidden?: boolean;
  open: () => Promise<void>;
  toggleFavorite: (() => Promise<void>) | null;
  remove: (() => Promise<void>) | null;
  edit: (() => void) | null;
}

export interface ActiveSession {
  key: string;
  name: string;
  detail: string;
  resume: (() => Promise<void>) | null;
  end: ((control: HTMLButtonElement) => Promise<void>) | null;
  href: string | null;
  build: { id: number; href: string; label: string; bundle: string } | null;
  state: (time: number) => string;
  expires: number | null;
  mine: boolean;
  waiting: boolean;
  holder: string;
  started: string;
  review: (() => Promise<void>) | null;
  transfer: (() => Promise<void>) | null;
}

const exactSession = /^#sessions\/[^/?#\s]+\/[^/?#\s]+\/id-[^/?#\s]+$/;

export const sessionFilters = [
  { value: '', label: 'All' }, { value: 'mine', label: 'Mine' },
  { value: 'waiting', label: 'Disconnected' }, { value: 'held', label: 'Connected' },
];

export function sessionSearch(hash: string) {
  const params = new URLSearchParams(hash.startsWith('#sessions?') ? hash.slice(10) : '');
  const filter = sessionFilters.find(option => option.value === params.get('state'))?.value ?? '';
  const query = params.get('q') ?? '';
  return { filter, words: query.length <= 500 && !/[\0\r\n]/.test(query) ? query : '' };
}

export function sessionSearchLink({ words, filter }: ReturnType<typeof sessionSearch>) {
  const params = new URLSearchParams();
  if (words) params.set('q', words);
  if (filter) params.set('state', filter);
  return params.size ? `#sessions?${params}` : '#sessions';
}

export function filterSessions(rows: ActiveSession[], { words, filter }: ReturnType<typeof sessionSearch>) {
  const terms = words.trim().toLowerCase().split(/\s+/);
  return rows.filter(row => {
    if (filter === 'mine' && !row.mine || filter === 'waiting' && !row.waiting || filter === 'held' && row.waiting) return false;
    const text = [row.name, row.detail, row.holder, row.build?.label, row.build?.bundle].join(' ').toLowerCase();
    return terms.every(term => text.includes(term));
  });
}

export function waitingForYou(rows: ActiveSession[], now: number) {
  return rows.filter(row => row.mine && row.waiting && (row.expires === null || row.expires > now));
}

// Navigate the live result set by session identity. A new hold on the same device
// must never silently replace a session that has ended.
export function sessionNeighbors(rows: ActiveSession[], selected: string, now: number) {
  const links = rows.flatMap(row => row.href && exactSession.test(row.href) &&
    (row.expires === null || row.expires > now) ? [row.href] : []);
  const index = links.indexOf(selected);
  if (index < 0 || links.length < 2) return null;
  return { position: index + 1, total: links.length, previous: index ? links[index - 1] : null, next: links.at(index + 1) ?? null };
}

export function shareSessionURL(href: string | null, current: string): string | null {
  if (!href || !exactSession.test(href)) return null;
  return new URL(`/${href}`, new URL(current).origin).href;
}

export interface MacRow {
  browserDisabled?: boolean;
  create?: (() => Promise<void>) | null;
  rescan?: { pending: boolean; wait: number; request: (() => Promise<void>) | null } | null;
  inventory?: { label: string; available: string[]; missing: string[] } | null;
  id: string;
  name: string;
  /** The same for every connection of one computer that has several. */
  computer?: string;
  connected: boolean;
  state: string;
  level: string;
  levelText: string;
  cpu: string;
  memory: string;
  free: string;
  note: string;
  over: boolean;
  open: () => Promise<void>;
}

/** The Macs in their order, with the connections of one computer together. */
export function byComputer<Mac extends Pick<MacRow, 'id' | 'computer'>>(macs: Mac[]): Mac[][] {
  const groups = new Map<string, Mac[]>();
  for (const mac of macs) {
    const key = mac.computer ?? mac.id;
    groups.set(key, [...groups.get(key) ?? [], mac]);
  }
  return [...groups.values()];
}

/**
 * What a computer's connections share: its load from one of them, and what is installed when those
 * that say so agree. One that is away says nothing, so nothing moves when it goes.
 */
export function sharedReading(macs: MacRow[]) {
  const reading = macs.find(mac => mac.over) ?? macs.find(mac => mac.level !== 'unknown') ?? macs[0];
  const [first = null, ...others] = macs.map(mac => mac.inventory).filter(inventory => !!inventory);
  const same = others.every(other => JSON.stringify(other) === JSON.stringify(first));
  return { reading, inventory: same ? first : null };
}

export type BuildPicker = {
  id: number;
  title: string;
  close: () => void;
  select: (hostId: string | null) => void;
} & ({
  hosts: Array<Omit<MacRow, 'open'> & { blocked: boolean; available?: number; compatible?: number }>;
  browse?: () => void;
} | {
  host: string | null;
  words: string;
  version: string;
  versions: SelectOption[];
  find: (words: string, version: string) => void;
  groups: Array<{ key: string; label: string; entries: Array<DeviceRow & { available: boolean }> }>;
});

export interface DeviceFilters {
  words: string;
  version: string;
  factor?: string;
  favorites?: boolean;
  group?: string;
  availability?: string;
}

export function hasDeviceFilters(filters: DeviceFilters) {
  return !!(filters.words || filters.version || filters.availability || filters.factor || filters.favorites);
}

export function toggleFavoritesOnly({ finding, find, hidden }: FleetView) {
  find({ ...finding, favorites: finding.favorites ? undefined : true }, hidden);
}

export interface DeviceViews {
  setHidden?: (keys: string[], hidden: boolean) => Promise<string | null>;
  setFavorites: (keys: string[], enabled: boolean) => Promise<string | null>;
  items: Array<{ id: string; name: string; filters: DeviceFilters; active: boolean; open: () => void }>;
  link: string;
  change: (edit: { action: 'save_device_view'; name: string; filters: DeviceFilters; replace?: string }
    | { action: 'delete_device_view'; id: string }) => Promise<string | null>;
}

export interface FleetView {
  view: 'macs' | 'builds' | 'runs' | 'resources' | 'sessions' | 'search';
  openList?: (href: string) => boolean;
  sessions: { rows: ActiveSession[]; selected: string | null; grace: string };
  runs: RunResults | null;
  library: BuildLibrary | null;
  picker?: BuildPicker | null;
  title: string;
  logo?: string | null;
  member: string;
  memberId: string;
  role?: string;
  accounts: boolean;
  canOpen: boolean;
  finding: DeviceFilters;
  deviceViews?: DeviceViews;
  groupings?: SelectOption[];
  factors?: SelectOption[];
  availability?: SelectOption[];
  found: string;
  allHidden?: boolean;
  total: number;
  hidden: boolean;
  versions: SelectOption[];
  find: (next: FleetView['finding'], hidden: boolean) => void;
  searchCatalog?: (path: string, method: 'GET', body: undefined, signal: AbortSignal) => Promise<unknown>;
  searchDevices?: (words: string) => { key: string; name: string; detail: string; open: () => void }[];
  groups: { key: string; label: string; entries: DeviceRow[] }[];
  waiting: ActiveSession[];
  hosts: MacRow[];
  range: string;
  ranges: SelectOption[];
  setRange: (next: string) => void;
  refresh: () => Promise<void>;
  leave: () => void;
}

export interface BuildRow {
  deviceOnly?: boolean;
  unavailable: string | null;
  id: number;
  title: string;
  version: string;
  detail: string;
  status: string;
  original: string | null;
  deletion: string | null;
  open: () => void;
  edit: (() => void) | null;
  test: (() => void) | null;
  schedule: (() => void) | null;
  previewDeletion?: (() => void) | null;
  remove?: (() => void) | null;
}

export interface BuildPreview extends Pick<BuildRow, 'title' | 'status' | 'detail' | 'deletion' | 'original'> {
  name: string;
  bundle: string | null;
  recordings: number;
  total: number;
  comments: { id: number; author: string; authorPicture?: string; posted: string; body: string; image: boolean; truncated: boolean }[];
}

export type BuildLibrary = { review: BuildRow; back: () => void; panel?: boolean; linkedComment?: number | null } | {
  apps: { id: number; name: string }[];
  selected: number | null;
  selectApp: (id: number) => void;
  /** Opens the upload dialog, for someone who may add builds. */
  upload?: (() => void) | null;
  /** The library is being read again: what is listed is from before, and an empty list is not yet an answer. */
  loading?: boolean;
} & ({ items: null } | {
  items: BuildRow[];
  preview?: (id: number, signal: AbortSignal) => Promise<BuildPreview>;
  empty: string;
  page: number;
  pages: number;
  previous: (() => void) | null;
  next: (() => void) | null;
});

interface Outcome {
  status: string;
  failureKind?: string | null;
  flaky?: boolean;
}

interface Device {
  deviceId?: string;
  deviceName?: string;
  platform?: string;
}

export interface RunSummary extends Outcome {
  id: string;
  createdAt: number;
  finishedAt: number | null;
  createdBy: string;
  isCi: boolean;
  serviceTier?: { name: 'stock' | 'lean' | 'slim'; keep: string[] } | null;
  ci?: { provider?: string; branch?: string; commit?: string; jobUrl?: string } | null;
  build?: { id: number; appName: string; versionName?: string; buildNumber?: string } | null;
  errorMessage?: string;
  total: number;
  passed: number;
  failed: number;
  flakyCount?: number;
  selectorPatchTarget?: { flow: number; step: number };
  failureGroups?: Partial<Record<'product' | 'environment' | 'flaky' | 'unknown', { count: number; first: number }>>;
  skipped: number;
}

export interface SelectorSuggestion {
  yaml: string;
  patch?: [{ op: 'replace'; path: string; sourceSha256?: string; value: Record<string, string | boolean | number | readonly [number, number]> }];
}

export interface FailedExpectation {
  group: 'appear' | 'gone';
  entry: number;
  before: boolean;
  numeric: boolean;
  expected?: { id?: string; text?: string; role?: string };
}

function validName(field: unknown, shared: boolean) {
  return typeof field === 'string' && field.trim() !== '' &&
    !/[\p{Cc}\p{Cs}\u2028\u2029\ufffe\uffff]/u.test(field) &&
    (!shared || (!field.includes('${') && new TextEncoder().encode(field).length <= 128));
}

export function validFailedExpectation(check: FailedExpectation) {
  if (!check || !Number.isSafeInteger(check.entry) || check.entry < 1 || check.entry > 64 ||
      (check.group !== 'appear' && check.group !== 'gone') ||
      typeof check.before !== 'boolean' || typeof check.numeric !== 'boolean') return false;
  // The hub omits expected when it cannot share any names. A partial set
  // (even just a role) still identifies fields the reviewer can check.
  if (!Object.hasOwn(check, 'expected')) return true;
  const { expected } = check;
  if (!expected || typeof expected !== 'object' || Array.isArray(expected) ||
      (Object.hasOwn(expected, 'id') && (Object.hasOwn(expected, 'text') || check.numeric))) return false;
  const fields = Object.entries(expected);
  return fields.length > 0 && fields.every(([key, field]) =>
    (key === 'id' || key === 'text' || key === 'role') && validName(field, true));
}

export function expectationEdit(step: number, check: FailedExpectation, edit: 'remove' | 'ignore-numbers') {
  if (!Number.isSafeInteger(step) || step < 1 || step > 10000 || !validFailedExpectation(check) ||
      (edit !== 'remove' && (edit !== 'ignore-numbers' || check.numeric !== true))) return null;
  return `tether-fleet flow check original.yaml --edit-expect ${step}:${check.group}:${check.entry}:${edit} --write-copy review.yaml`;
}

export interface RunFlow extends Outcome {
  attempts?: Array<{ outcome: 'passed' | 'environment' | 'product'; durationMs: number; steps: number }>;
  idx: number;
  name: string;
  file?: string;
  device?: Device;
  durationMs?: number;
  skipReason?: string;
  failureMessage?: string;
  preview?: { src: string; label: string } | { note: string } | null;
  suiteRecording?: boolean;
  movie?: { note?: string; play?: (target?: { attempt: number; step: number }, shortcuts?: boolean) => void } | null;
  steps?: Array<Outcome & {
    name: string; durationMs: number; evidence?: string; reachNote?: string;
    message?: string; suggestions?: SelectorSuggestion[]; expectations?: FailedExpectation[]; checkNotes?: string[];
  }>;
}

export interface RunDetails extends RunSummary {
  live?: Array<{ href: string; name: string; platform?: string; flow: string | null }>;
  deviceReset?: { devices: Array<Device & { cold: boolean; runReset: { done: string[]; failed: string[] } }> };
  flows: RunFlow[];
}

export interface RunList {
  items: RunSummary[];
  filtering?: boolean;
  live?: boolean;
  toggle?: (enabled: boolean) => void;
  updates?: (() => void) | null;
  open?: (href: string) => boolean;
  restore?: string | null;
  newer: string | null;
  older: string | null;
  preview?: (id: string, signal: AbortSignal) => Promise<RunDetails>;
}

export type RunResults = { run: RunDetails; returning?: boolean } | RunList | { loading: true };

export const runID = /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i;

export function runSearchLink(context: string) {
  return `/?${new URLSearchParams({ context })}#runs`;
}

const failureLabels = { product: 'Product', flaky: 'Flaky', environment: 'Environment', unknown: 'Unclassified' };
const failureOrder = ['product', 'flaky', 'environment', 'unknown'] as const;

export function runFailureLinks(run: Pick<RunSummary, 'id' | 'failed' | 'total' | 'failureGroups'>) {
  const links = failureOrder.flatMap(cause => {
    const group = run.failureGroups?.[cause];
    if (!group || !Number.isSafeInteger(group.count) || group.count < 1 || group.first >= run.total) return [];
    const href = runLink(run.id, group.first);
    return href ? [{ cause, label: failureLabels[cause], count: group.count, href }] : [];
  });
  return run.failed <= run.total && links.reduce((total, item) => total + item.count, 0) === run.failed ? links : [];
}

export function selectorPatchLink({ id, total, selectorPatchTarget: target }: Pick<RunSummary, 'id' | 'total' | 'selectorPatchTarget'>) {
  if (!target || !Number.isSafeInteger(target.step) || target.flow >= total) return null;
  return runLink(id, target.flow, target.step);
}

export function runLink(id: string, flow: number, step?: number) {
  if (!runID.test(id) || !Number.isSafeInteger(flow) || flow < 0 || flow >= 500
    || (step !== undefined && (!Number.isSafeInteger(step) || step < 0 || step >= 10000))) return null;
  return `/?run=${id}&case=${flow + 1}${step === undefined ? '' : `&step=${step + 1}`}#runs`;
}

export function linkedRunTarget(run: Pick<RunDetails, 'id' | 'flows'>, search: string) {
  const params = new URLSearchParams(search);
  if (!runID.test(run.id) || params.get('run') !== run.id || params.getAll('run').length !== 1
    || params.getAll('case').length !== 1 || params.getAll('step').length > 1) return null;
  const number = params.get('case')!;
  const step = params.get('step');
  if (!/^[1-9]\d{0,2}$/.test(number) || Number(number) > 500
    || (step !== null && (!/^[1-9]\d{0,4}$/.test(step) || Number(step) > 10000))) return null;
  const flow = run.flows.find(item => item.idx === Number(number) - 1);
  if (!flow) return null;
  const target = `flow-${flow.idx}`;
  return step && flow.steps?.[Number(step) - 1] ? `${target}-step-${Number(step) - 1}` : target;
}

export function requestedServices(tier: RunSummary['serviceTier'], expanded: boolean) {
  if (!tier) return null;
  const keep = expanded && tier.keep.length ? ` · Keep: ${tier.keep.join(', ')}` : '';
  return `Requested services: ${tier.name}${keep}`;
}

export function failureCause({ status, failureKind, flaky }: Outcome) {
  if (status !== 'failed' && status !== 'aborted') return null;
  if (status === 'failed' && failureKind === 'product' && flaky) return 'flaky';
  return failureKind === 'environment' || failureKind === 'product' ? failureKind : null;
}

export function firstFailedStep(flow: RunFlow) {
  const index = flow.steps?.findIndex(step => step.status === 'failed' || failureCause(step) !== null);
  return index === -1 ? undefined : index;
}

/** Open the same step the preview calls out, including a live step when nothing has failed. */
export function previewStep(flow: RunFlow) {
  const failure = firstFailedStep(flow);
  if (failure !== undefined || flow.status !== 'running') return failure;
  const active = flow.steps?.findIndex(step => step.status === 'running');
  return active === -1 ? undefined : active;
}

// Runs report the native action name. A JSON Pointer uses the spelling in the file.
const actionAliases = new Map([
  ['tapOn', 'tap'], ['doubleTapOn', 'double_tap'], ['longPressOn', 'long_press'],
  ['turnOn', 'turn_on'], ['turnOff', 'turn_off'], ['assertVisible', 'visible'], ['assertNotVisible', 'absent'],
  ['inputText', 'type'], ['pressKey', 'key'], ['imeAction', 'ime_action'], ['pressButton', 'button'],
  ['openUrl', 'open_url'], ['setOrientation', 'rotate'], ['setPosture', 'fold'],
  ['clearState', 'clear_state'], ['launchApp', 'launch'],
]);

export function nativeAction(name: string) {
  return actionAliases.get(name) ?? name;
}

export function validPlace(at: unknown) {
  return Array.isArray(at) && at.length === 2 &&
    [at[0], at[1]].every(axis => typeof axis === 'number' && axis >= 0 && axis <= 1);
}

export function validSelector(value: Record<string, unknown>, replacement: boolean, action: string) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
  if (value.label !== undefined && value.text !== undefined || value.within !== undefined && value.timeout !== undefined) return false;
  if (replacement && !((value.id !== undefined && value.label === undefined && value.exact === undefined) ||
      (value.label !== undefined && value.id === undefined && value.exact === true))) return false;
  return (value.id ?? value.label ?? value.text ?? value.role) !== undefined && Object.entries(value).every(([key, field]) => {
    switch (key) {
      case 'id': case 'label': case 'role': case 'text':
        return (!replacement || key !== 'text') && validName(field, replacement);
      case 'exact': return typeof field === 'boolean' && (value.label !== undefined || value.text !== undefined);
      case 'index': return !replacement && Number.isSafeInteger(field) && Number(field) >= 0;
      case 'within': case 'timeout': return typeof field === 'number' && Math.round(field * 1000) >= 1 && Math.round(field * 1000) <= 600000;
      case 'at': return action !== 'pinch' && validPlace(field);
      default: return false;
    }
  });
}

export function selectorPath(index: number, action: string, edit: NonNullable<SelectorSuggestion['patch']>[0]) {
  if (!Number.isSafeInteger(index) || index < 0 || index >= 10000 || edit?.op !== 'replace' ||
      typeof edit.path !== 'string' || !['tap', 'double_tap', 'long_press', 'pinch'].includes(action)) return;
  if (!validSelector(edit.value, true, action) ||
      Object.keys(edit).some(key => !['op', 'path', 'value', 'sourceSha256'].includes(key))) return;
  const prefix = '/steps/' + index + '/';
  if (!edit.path.startsWith(prefix) || edit.path.length > 40) return;
  const keys = edit.path.slice(prefix.length).split('/');
  const [name, target] = keys;
  if (nativeAction(name) !== action || keys.length > 2 ||
      (keys.length === 2 ? target !== 'target' && target !== 'on' : action === 'pinch')) return;
  if (Object.hasOwn(edit, 'sourceSha256')) {
    if (typeof edit.sourceSha256 !== 'string' || !/^[a-f0-9]{64}$/.test(edit.sourceSha256)) return;
  } else if (name !== action || target === 'on' || edit.value.at !== undefined || edit.value.timeout !== undefined) return;
  return ['steps', index, ...keys];
}

// Older runs can contain JSON that was decoded before duplicate keys were refused.
// A selector has no nested objects. Every colon outside a string names one field.
function matchesSuggestion(yaml: string, value: NonNullable<SelectorSuggestion['patch']>[0]['value']) {
  try {
    const shown: Record<string, unknown> | null = JSON.parse(yaml);
    const fields = Object.keys(value);
    return shown !== null && typeof shown === 'object' && !Array.isArray(shown) &&
      yaml.replace(/"(?:[^"\\]|\\.)*"/g, '').split(':').length === fields.length + 1 &&
      fields.every(key => Object.hasOwn(shown, key) && JSON.stringify(shown[key]) === JSON.stringify(value[key]));
  } catch {
    return false;
  }
}

// A selector patch refers to the original step position, even in a filtered preview.
export function selectorReviews(steps: NonNullable<RunFlow['steps']>, index: number) {
  const step = steps[index];
  if (step?.status !== 'failed' || !Array.isArray(step.suggestions)) return [];
  return step.suggestions.filter(item => typeof item?.yaml === 'string').map(({ yaml, patch }) => {
    if (index !== steps.length - 1 || !Array.isArray(patch) || patch.length !== 1 ||
        !selectorPath(index, step.name, patch[0]) || !matchesSuggestion(yaml, patch[0].value)) return { yaml };
    return { yaml, patch };
  });
}

export function reviewFailures(flows: RunFlow[]) {
  return flows.flatMap(flow => {
    const cause = failureCause(flow);
    if (flow.status !== 'failed' && !cause) return [];
    const index = firstFailedStep(flow);
    const step = index === undefined ? undefined : flow.steps?.[index];
    return [{
      flow: flow.idx,
      cause: cause ?? (step && failureCause(step)) ?? 'unknown',
      target: index === undefined ? `flow-${flow.idx}` : `flow-${flow.idx}-step-${index}`,
      label: [flow.name, step?.name].filter(Boolean).join(' · '),
    }];
  });
}

export function failureReview(flows: RunFlow[], filter: string | null) {
  const all = reviewFailures(flows);
  const causes = failureOrder.flatMap(value => {
    const matches = all.filter(item => item.cause === value);
    if (!matches.length) return [];
    const label = failureLabels[value];
    return [{ value, label, count: matches.length, first: matches[0] }];
  });
  const cause = causes.find(item => item.value === filter)?.value ?? '';
  const failures = cause ? all.filter(item => item.cause === cause) : all;
  const positions = new Map(failures.map((failure, index) => [failure.flow, index]));
  const visible = filter !== null && failures.length ? flows.filter(flow => positions.has(flow.idx)) : flows;
  const suite = flows.find(flow => flow.suiteRecording === true && flow.movie && !flow.steps?.length);
  return { causes, cause, failures, positions, visible, suite };
}

export function previewGroups(flows: RunFlow[]) {
  const { causes, failures } = failureReview(flows, null);
  const byFlow = new Map(failures.map(item => [item.flow, item.cause]));
  const groups = causes.map(({ value, label }) => ({
    value, label, flows: flows.filter(flow => byFlow.get(flow.idx) === value),
  }));
  const remaining = flows.filter(flow => !byFlow.has(flow.idx));
  return { groups, remaining };
}

export function adjacentFailure(failures: { flow: number; target: string }[], current: number | null, key: string) {
  if (key === 'j') return failures.find(item => current === null || item.flow > current)?.target;
  if (key === 'k') {
    for (let index = failures.length - 1; index >= 0; index--) {
      if (current === null || failures[index].flow < current) return failures[index].target;
    }
  }
  return undefined;
}

export function outcomeLabel(result: Outcome): string {
  const cause = failureCause(result);
  if (cause === 'environment') return 'Environment problem';
  if (cause === 'flaky') return 'Flaky';
  if (cause === 'product') return 'Product failure';
  const { status } = result;
  if (status === 'not-run') return 'Not run';
  if (status === 'aborted') return 'Cancelled';
  return status.charAt(0).toUpperCase() + status.slice(1);
}

/** Zero is a placeholder until execution starts, but a measured result for a fast step. */
export function runDuration({ status, durationMs }: Pick<RunFlow, 'status' | 'durationMs'>) {
  if (durationMs == null || status === 'pending' || status === 'not-run' || status === 'skipped'
    || (status === 'running' && durationMs === 0)) return '';
  return elapsed(durationMs);
}

export function elapsed(milliseconds: number | null | undefined): string {
  if (milliseconds == null || !Number.isFinite(milliseconds) || milliseconds < 0) return '—';
  if (milliseconds < 1000) return `${milliseconds} ms`;
  if (milliseconds < 60000) return `${(milliseconds / 1000).toFixed(1)} s`;
  const minutes = Math.floor(milliseconds / 60000);
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} h${minutes % 60 ? ` ${minutes % 60} min` : ''}`;
}

export type MemberAction = 'role' | 'remove' | 'reset';

export interface TeamMember {
  picture?: string | null;
  id: string;
  name: string;
  email: string;
  role: string;
  joined: string;
  emailDelivery?: boolean;
  change: ((button: HTMLButtonElement, action: MemberAction, role?: string, emailLink?: boolean,
    onError?: (message: string) => void) => Promise<boolean>) | null;
}

export function memberFocusOrder(visible: TeamMember[], id: string) {
  const ids = visible.filter(member => member.change).map(member => member.id);
  const index = ids.indexOf(id);
  return index < 0 ? [] : [...ids.slice(index), ...ids.slice(0, index).reverse()];
}

export function filterMembers(members: TeamMember[], query: string) {
  const terms = query.trim().toLowerCase().split(/\s+/);
  if (!terms[0]) return members;
  return members.filter(member => {
    const fields = [member.name, member.email, roleName(member.role)].join(' ').toLowerCase();
    return terms.every(term => fields.includes(term));
  });
}

export interface SettingsView {
  view: 'settings';
  leave?: () => void;
  profile?: import('./profileSettings.ts').ProfileSettings | null;
  tokens?: import('./tokenSettings.ts').TokenSettings | null;
  hub?: string | null;
  hubEmail?: string;
  picture?: string | null;
  hooks?: import('./hookSettings.ts').HookSettings | null;
  addressReview?: {
    owner: string;
    items: { id: string; name: string; person: string; from: string; email: string; expires: number }[];
    save: import('./profileSettings.ts').ProfileSettings['save'];
  } | null;
  members?: TeamMember[];
  grace?: { seconds: number; custom: boolean; save: (button: HTMLButtonElement, seconds: number | null) => Promise<boolean> } | null;
  invitations?: { id: string; email: string; reset?: boolean; detail: string; revoke: (control: HTMLButtonElement) => Promise<boolean> }[];
  title: string;
  workspace?: string;
  logo?: string | null;
  member: string;
  role: string;
  tabs: { label: string; href: string; active: boolean }[];
}

export type Dashboard = FleetView | SettingsView | { view: 'welcome'; title: string } | { view: 'access'; title: string };

export interface Destination {
  href: string;
  label: string;
  active?: boolean;
  count?: number;
}

export function destinations(model: Pick<FleetView, 'view' | 'total' | 'accounts'> & Partial<Pick<FleetView, 'sessions'>> | Pick<SettingsView, 'view' | 'tabs'>): Destination[] {
  if (model.view === 'settings') return [{ href: '/', label: 'Fleet' }, ...model.tabs];
  const items: Destination[] = [{ href: '#macs', label: 'Devices', active: model.view === 'macs', count: model.total }];
  if (model.sessions) items.push({ href: '#sessions', label: 'Sessions', active: model.view === 'sessions', count: model.sessions.rows.length });
  if (model.accounts) items.push(
    { href: '/#builds', label: 'Builds', active: model.view === 'builds' },
    { href: '/#runs', label: 'Runs', active: model.view === 'runs' },
  );
  items.push({ href: '#resources', label: 'Resources', active: model.view === 'resources' });
  if (model.accounts) items.push({ href: '/account', label: 'Settings' });
  return items;
}

export interface Command {
  key: string;
  group: string;
  label: string;
  detail?: string;
  icon: string;
  run: () => void;
}

export function commands(model: FleetView | SettingsView, query: string, showShortcuts?: () => void): Command[] {
  const words = query.trim();
  const terms = words.toLowerCase().split(/\s+/);
  const results: Command[] = [];
  function add(item: Command, keywords = '') {
    const text = `${item.label} ${item.detail ?? ''} ${keywords}`.toLowerCase();
    if (terms.every(term => text.includes(term))) results.push(item);
  }
  for (const page of destinations(model)) {
    add({ key: page.href, group: 'Pages', label: page.label, icon: page.href, run: () => location.assign(page.href) });
  }
  if (showShortcuts) add({ key: 'keyboard', group: 'Actions', label: 'Keyboard shortcuts', icon: 'keyboard', run: showShortcuts }, 'help keys ?');
  if (model.view === 'settings') return results;
  add({ key: 'refresh', group: 'Actions', label: 'Refresh fleet', icon: 'refresh', run: model.refresh });
  const { finding } = model;
  if (model.view === 'macs' && hasDeviceFilters(finding)) {
    add({ key: 'clear', group: 'Actions', label: 'Clear device filters', icon: 'clear',
      run: () => model.find({ words: '', version: '', group: finding.group }, model.hidden) });
  }
  for (const row of waitingForYou(model.sessions?.rows ?? [], Date.now())) {
    if (!row.resume || !row.href || !exactSession.test(row.href)) continue;
    add({ key: `resume:${row.href}`, group: 'Waiting for you', label: `Resume ${row.name}`,
      detail: [row.detail, row.build?.label].filter(Boolean).join(' · '), icon: '#sessions', run: row.resume },
      `interrupted disconnected session ${row.build?.bundle ?? ''}`);
  }
  if (!words) return results;
  const sessionQuery = /^sessions\s+(.+)$/i.exec(words)?.[1];
  if (model.sessions && sessionQuery && sessionQuery.length <= 500 && !sessionQuery.includes('\0')) {
    const href = sessionSearchLink({ words: sessionQuery, filter: '' });
    results.unshift({ key: 'search-sessions', group: 'Actions', label: 'Search sessions', detail: sessionQuery,
      icon: '#sessions', run: () => location.assign(href) });
  }
  const context = /^runs\s+(.+)$/i.exec(words)?.[1];
  if (model.accounts && context && context.length <= 500 && !context.includes('\0')) {
    results.unshift({ key: 'search-runs', group: 'Actions', label: 'Search run history', detail: context,
      icon: '/#runs', run: () => location.assign(runSearchLink(context)) });
  }
  if (model.view === 'macs' && (model.accounts || finding.favorites)) {
    add({ key: 'favorites', group: 'Actions', label: finding.favorites ? 'Turn off Favorites only' : 'Show favorite devices only',
      icon: 'star', run: () => toggleFavoritesOnly(model) }, 'starred favorites');
  }
  for (const view of model.deviceViews?.items ?? []) {
    add({ key: `view:${view.id}`, group: 'Device views', label: view.name, icon: '#macs', run: view.open,
      detail: [view.filters.words, view.filters.version, model.factors?.find(option => option.value && option.value === view.filters.factor)?.label,
        view.filters.favorites && 'Favorites'].filter(Boolean).join(' · ') }, 'saved device views');
  }
  if (model.view === 'macs' && model.role === 'admin') {
    for (const host of model.hosts) {
      if (host.rescan?.request) add({ key: `rescan:${host.id}`, group: 'Actions', label: 'Rescan devices and runtimes', detail: host.name,
        icon: 'refresh', run: host.rescan.request }, 'refresh inventory images');
      if (model.canOpen && host.create) add({ key: `create:${host.id}`, group: 'Actions', label: 'New device…', detail: host.name,
        icon: '#macs', run: host.create }, 'add create simulator emulator android ios');
    }
  }
  if (model.accounts && model.view === 'builds' && model.library && 'apps' in model.library) {
    const library = model.library;
    for (const app of library.apps) {
      add({ key: `app:${app.id}`, group: 'Apps', label: app.name, icon: '/#builds', run: () => library.selectApp(app.id) });
    }
    for (const build of library.loading ? [] : library.items ?? []) {
      add({ key: `build:${build.id}`, group: 'Builds', label: build.title, detail: build.version, icon: '/#builds', run: build.open });
    }
  }
  if (model.accounts && model.view === 'runs' && model.runs && 'items' in model.runs) {
    const resultsPage = model.runs;
    for (const run of resultsPage.items) {
      const href = `/?run=${encodeURIComponent(run.id)}#runs`;
      add({ key: `run:${run.id}`, group: 'Runs', label: run.build?.appName || run.id,
        detail: [run.ci?.branch, outcomeLabel(run), run.build && run.id].filter(Boolean).join(' · '),
        icon: '/#runs', run: () => { if (!resultsPage.open?.(href)) location.assign(href); } },
        [run.createdBy, run.ci?.commit].join(' '));
    }
  }
  for (const session of model.sessions?.rows ?? []) {
    const href = session.href;
    if (href) add({ key: href, group: 'Sessions', label: session.name,
      detail: [session.holder, session.detail, session.build?.label].filter(Boolean).join(' · '),
      icon: '#sessions', run: () => location.assign(href) }, session.build?.bundle);
  }
  if (model.canOpen) {
    for (const device of model.searchDevices?.(words) ?? []) {
      results.push({ key: `device:${device.key}`, group: 'Open device', label: device.name, detail: device.detail,
        icon: '#macs', run: device.open });
    }
  }
  return results;
}

/**
 * Phone tabs keep their link text available to screen readers. Only the collapsed sidebar
 * hides that text from everyone, so it needs an explicit name and a tooltip.
 */
export function navigationNames(label: string, compact: boolean): { 'aria-label'?: string; title?: string } {
  return compact ? { 'aria-label': label, title: label } : {};
}

/** What a failure-count link shows ("Product 1") stays whole at the start of its name. */
export function failureLinkLabel({ label, count }: { label: string; count: number }): string {
  return `${label} ${count} ${count === 1 ? 'failure' : 'failures'}. Open first affected flow`;
}

export function roleName(role?: string): string {
  if (!role) return 'Shared invitation';
  return role === 'qa' ? 'QA' : role.charAt(0).toUpperCase() + role.slice(1);
}
