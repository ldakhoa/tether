import type { Timeline } from './WatchActivity.tsx';

const labels = {
  run_in_guest: 'Run device command', network: 'Change network',
  turn_on: 'Turn on', turn_off: 'Turn off',
  boot: 'Start device', shutdown: 'Shut down device', install: 'Install build', screenshot: 'Take screenshot',
  query: 'Read UI tree', tap: 'Tap', double_tap: 'Double tap', long_press: 'Long press', pinch: 'Pinch',
  swipe: 'Swipe', scroll: 'Scroll', key: 'Press key', button: 'Press button', launch: 'Launch app',
  terminate: 'Terminate app', open_url: 'Open URL', rotate: 'Rotate', fold: 'Change posture', back: 'Go back',
  visible: 'Check visible', absent: 'Check absent', settle: 'Wait for idle', wait_for: 'Wait for element',
  type: 'Type', clear_state: 'Clear app data', ime_action: 'Press keyboard action', field_value: 'Check field value',
};
const outcomes = { running: 'Running', passed: 'Passed', failed: 'Failed' };
type Point = [number, number];
export type Step = {
  flow: number; step: number; label: string; status: keyof typeof outcomes; direct: boolean; point?: Point; end?: Point;
};
export type Feed = {
  owner?: string; remaining?: number;
  id: string; host: string; device: string; platform: string; elapsed: number; latest: Step | null; age: number | null;
};

function point(value: unknown): value is Point {
  return Array.isArray(value) && value.length === 2 && value.every(n => Number.isFinite(n) && n >= 0 && n <= 1);
}
function number(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
}
function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

export function activity(value: unknown): Step | null {
  if (!record(value)) return null;
  const { flow, step, action, status, direct, point: start, end } = value;
  if (!number(flow) || !flow || !number(step) || !step
    || typeof action !== 'string' || !Object.hasOwn(labels, action)
    || typeof status !== 'string' || !Object.hasOwn(outcomes, status)
    || ((action === 'turn_on' || action === 'turn_off') && value.characters !== undefined)
    || (start !== undefined && !point(start))
    || (end !== undefined && (!point(end) || !start || !['swipe', 'scroll'].includes(action)))) return null;
  return { flow, step, label: labels[action as keyof typeof labels], status: status as keyof typeof outcomes,
    direct: direct === true, point: start, end };
}

export function directory(data: unknown): Feed[] {
  const ids = new Set<string>();
  if (!record(data) || !Array.isArray(data.items) || data.items.length > 32) throw Error();
  return data.items.map((item: unknown) => {
    if (!record(item)) throw Error();
    const { id, host, device, platform, elapsed, age } = item;
    if (typeof id !== 'string' || !/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/.test(id) || ids.has(id)
      || typeof host !== 'string' || typeof device !== 'string' || typeof platform !== 'string' || !number(elapsed)) throw Error();
    ids.add(id);
    return { id, host, device, platform, elapsed,
      ...(typeof item.owner === 'string' && { owner: item.owner }),
      ...(number(item.ends_in_seconds) && { remaining: item.ends_in_seconds }),
      latest: activity(item.latest), age: number(age) ? age : null };
  }).sort((a, b) => a.host.localeCompare(b.host) || a.device.localeCompare(b.device) || a.id.localeCompare(b.id));
}

export function matching(feed: Feed, words: string, platform: string, state: string) {
  const text = [feed.device, feed.host, feed.owner].join(' ').toLowerCase();
  return (!platform || feed.platform === platform) && (!state || state === (feed.latest?.status ?? 'waiting'))
    && words.trim().toLowerCase().split(/\s+/).every(word => text.includes(word));
}

export function visibleFeeds(ids: string[], visible: Set<string>, inspected: string | null) {
  return ids.filter(id => visible.has(id) && (!inspected || id === inspected)).slice(0, 4);
}

type Attempt = { number: number; firstFinished: boolean };
type TimelineStep = Step & { attempt?: Attempt };

// Keep attempt identity on the retained rows so it survives eviction of
// step 1 but disappears when the last row leaves the grid.
function flowAttempt(items: Map<string, TimelineStep>, event: Step) {
  let attempt: Attempt | undefined;
  for (const row of items.values()) {
    if (!row.direct && row.flow === event.flow) attempt = row.attempt;
  }
  if (!attempt || (event.step === 1 && event.status === 'running' && attempt.firstFinished)) {
    attempt = { number: (attempt?.number ?? 0) + 1, firstFinished: false };
  }
  // A viewer can join after step 1 finished and see only a later step.
  if (event.step > 1 || event.status !== 'running') attempt.firstFinished = true;
  return attempt;
}

// Keep at most Watch's 100 most recent steps. A result updates a running
// step in place. The private link's capture details stay outside this model.
export function timeline(items: Map<string, TimelineStep>, event: Step, received = 0): Timeline {
  const groupId = (row: TimelineStep) => (row.direct ? 'device-' : 'flow-') + row.flow
    + (row.attempt && row.attempt.number > 1 ? '-attempt-' + row.attempt.number : '');
  const current = event.direct ? event : { ...event, attempt: flowAttempt(items, event) };
  const key = groupId(current) + '-' + event.step;
  if (!items.has(key)) received++;
  items.set(key, current);
  if (items.size > 100) items.delete(items.keys().next().value!);
  const groups: Timeline['groups'] = [];
  const targets: NonNullable<Timeline['targets']> = [];
  for (const row of items.values()) {
    const id = groupId(row);
    let group = groups.find(item => item.id === id);
    if (!group) {
      const suffix = row.attempt && row.attempt.number > 1 ? ' · Attempt ' + row.attempt.number : '';
      group = { id, title: row.direct ? 'Device actions' : 'Flow ' + row.flow + suffix, rows: [] };
      groups.push(group);
    }
    if (row.status === 'failed') targets.push({ id, step: row.step });
    group.rows.push({ step: row.step, label: row.label, status: row.status, outcome: outcomes[row.status] });
  }
  return { note: 'Latest 100 steps received while watching.', received, groups, targets };
}
