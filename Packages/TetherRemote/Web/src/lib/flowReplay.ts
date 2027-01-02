import type { Connection } from './connection.ts';
import { STEP_LIMIT, isPress, matchTargets, pressTarget, rotations, viewport } from './flowCapture.ts';
import type { CaptureScreen, FlowCapture, ListScroll, Press, ReplayStep } from './flowCapture.ts';
import type { ObservedChecks } from './flowChecks.ts';
import { changes, effectSample, readChanges, transition } from './flowEffects.ts';
import type { Change } from './flowEffects.ts';
import { canTakePicture, skipPicture, takePicture } from './flowPictures.ts';
import type { FrameSource, Mismatch } from './flowPictures.ts';
import { repairIds } from './flowRepairs.ts';
import { scrollCandidate } from './flowTaps.ts';
import type { OfflineMonitor } from './offline.ts';
import { holdStream, restartOver } from './streamHold.ts';
import { callToolMessage, parseJSON, parseTree } from './tools.ts';
import type { ElementTree } from '../types.ts';

export type Pass = 'match' | 'verify';

// Fresh devices are booked by the Fleet runner. Never send a reset to the screen being viewed.
export function freshDeviceCommand(file: { name: string; secrets: readonly string[] },
  build: number | null | undefined, platform: 'ios' | 'android' | undefined, clear: boolean) {
  if (!/^[a-z0-9][a-z0-9-]*\.yaml$/.test(file.name)
    || file.secrets.some(key => !/^[A-Za-z_][A-Za-z0-9_]*$/.test(key))) return null;
  if (build !== undefined && (!build || !Number.isSafeInteger(build) || build < 1)) return null;
  if (!build && platform !== 'ios' && platform !== 'android') return null;
  const target = build ? '--build ' + build : '--platform ' + platform;
  return ['tether-fleet flow run', file.name, '--hub "$TETHER_HUB_URL"', target, '--parallel 1 --reset device',
    ...(clear ? ['--allow-clear-state'] : []), ...file.secrets.map(key => '--secret ' + key)].join(' ');
}
export type { ReplayStep } from './flowCapture.ts';
type Transport = Pick<Connection, 'request'>;

export interface StepResult {
  status: 'passed' | 'failed';
  elapsed_ms: number;
  evidence: {
    reach?: 'delivered' | 'verified' | 'unchecked'; effect?: 'confirmed' | 'failed';
    state_change?: 'already_satisfied' | 'changed' | 'refused' | 'uncertain' | 'failed';
  };
  message?: string;
  unmetIndices?: number[];
  id?: string;
  at?: [number, number];
  checked?: boolean;
  listScroll?: ListScroll;
  repairs?: string[];
  observed?: Change[] | null;
}

export interface Progress {
  index: number;
  phase: 'checking' | 'network' | 'keyboard' | 'comparing' | 'running' | 'rotating' | 'observing' | 'finished';
  result?: StepResult;
}

export interface ReplayNetwork {
  kind: 'emulator' | 'simulator';
  monitor?: OfflineMonitor;
}

export interface Verification {
  additions: ObservedChecks;
  count: number;
  verifyOnly: number;
}

function matchesDraft(steps: readonly ReplayStep[], { steps: draft, rotation }: ReturnType<FlowCapture['selection']>) {
  const prefix = steps.slice(0, Math.max(0, steps.length - draft.length));
  if (prefix.length > 3 || !draft.every((step, index) => steps[index + prefix.length] === step)) return false;
  if (prefix.some(step => typeof step !== 'object' || Object.keys(step).length !== 1)) return false;
  if (rotation) {
    const turn = prefix.pop();
    if (typeof turn !== 'object' || !('rotate' in turn) || turn.rotate !== rotation) return false;
  }
  if (!prefix.length) return true;
  const launch = prefix.pop();
  if (typeof launch !== 'object' || !('launch' in launch)) return false;
  return !prefix.length || (prefix.length === 1 && typeof prefix[0] === 'object' && 'clear_state' in prefix[0] && prefix[0].clear_state === launch.launch);
}

export function finishPass(capture: FlowCapture, mode: Pass, steps: readonly ReplayStep[], results: ReadonlyMap<number, StepResult>): Verification | undefined {
  if (!steps.length || !matchesDraft(steps, capture.selection()) || steps.some((_, index) => results.get(index)?.status !== 'passed')) return;
  const additions = new Map<Press, Change[]>();
  let count = 0;
  let verifyOnly = 0;
  if (capture.canObserve && !inputNames(steps).length) {
    steps.forEach((step, index) => {
      if (!isPress(step)) return;
      const rows = results.get(index)?.observed;
      if (rows === undefined) return;
      if (mode === 'match') return capture.observeMatch(step, rows);
      const extra = capture.confirmChanges(step, rows);
      if (!extra.length) return;
      additions.set(step, extra);
      count += extra.length;
      if (capture.candidates(step)?.verifyOnly) verifyOnly += extra.length;
    });
  }
  if (mode === 'verify') return { additions, count, verifyOnly };
}

export function inputNames(steps: readonly ReplayStep[]) {
  return [...new Set(steps.flatMap(step => typeof step === 'object' && 'type' in step ? [step.type.secret] : []))];
}

export async function readTree(connection: Transport, deviceId: string) {
  const result = await connection.request(requestId => callToolMessage(requestId, deviceId, 'describe_ui', { format: 'json' }));
  if (result.type === 'tool' && result.truncated) throw new Error('Incomplete accessibility tree');
  return parseTree(result, { requireCount: true });
}

async function timedTree(connection: Transport, deviceId: string, signal: AbortSignal, remaining: number) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let cancel: () => void;
  const interrupted = new Promise<null>(resolve => {
    cancel = () => resolve(null);
    timer = setTimeout(cancel, remaining);
    signal.addEventListener('abort', cancel, { once: true });
  });
  try {
    return await Promise.race([readTree(connection, deviceId), interrupted]);
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', cancel!);
  }
}

export function matchPress(press: Press, tree: ElementTree, screen: CaptureScreen): string | undefined {
  return matchedTarget(press, tree, screen)?.id;
}

function matchedTarget(press: Press, tree: ElementTree, screen: CaptureScreen) {
  const point = 'tap' in press ? press.tap : press.long_press.target;
  if (!Array.isArray(point) || !press.viewport) return;
  const [width, height] = viewport(screen);
  if (width !== press.viewport[0] || height !== press.viewport[1]
    || tree.screen.width !== width || tree.screen.height !== height || tree.omitted) return;
  const match = pressTarget(matchTargets(tree, screen), point, [width, height]);
  if (!match) return;
  const { hit, at } = match;
  if (!hit.id || hit.frame.width * hit.frame.height > 0.5) return;
  return { id: hit.id, ...(at && { at }) };
}

function resultOf(value: StepResult, step: ReplayStep): StepResult {
  if (!value || !['passed', 'failed'].includes(value.status) || !Number.isSafeInteger(value.elapsed_ms) || value.elapsed_ms < 0
    || !value.evidence || typeof value.evidence !== 'object' || Array.isArray(value.evidence)) throw new Error('Invalid step result');
  const { reach, effect, state_change } = value.evidence;
  const intent = typeof step === 'object' && ('turn_on' in step || 'turn_off' in step || 'turnOn' in step || 'turnOff' in step);
  if (intent) {
    const valid = value.status === 'passed'
      ? (state_change === 'already_satisfied' && reach === undefined && effect === undefined)
        || (state_change === 'changed' && reach === 'verified' && effect === 'confirmed')
      : (state_change === 'refused' && reach === undefined && effect === undefined)
        || (state_change === 'failed' && reach === 'verified' && effect === 'failed')
        || (state_change === 'uncertain' && (reach === undefined || reach === 'verified') && effect === undefined);
    if (!valid) throw new Error('Could not verify the switch result');
  } else if (state_change !== undefined) throw new Error('Unexpected switch result');
  if (value.status === 'passed' && typeof step === 'object') {
    if ((isPress(step) || 'pinch' in step || 'swipe' in step) && !reach) throw new Error('Missing touch receipt');
    if (isPress(step) && step.expect && effect !== 'confirmed') throw new Error('Missing change result');
  }
  if ((reach !== undefined && !['delivered', 'verified', 'unchecked'].includes(reach))
    || (effect !== undefined && !['confirmed', 'failed'].includes(effect)) || (effect === 'failed' && value.status === 'passed')) {
    throw new Error('Invalid step evidence');
  }
  return { status: value.status, elapsed_ms: value.elapsed_ms, evidence: { reach, effect, ...(state_change && { state_change }) },
    message: value.status === 'failed' && typeof value.message === 'string' ? value.message.slice(0, 250) : undefined };
}

export async function replayFlow({ connection, screen, steps, mode, inputs, observe, capture, pictures, network, simulatorKeyboard, signal, progress, wait }: {
  connection: Transport;
  screen: () => CaptureScreen;
  steps: readonly ReplayStep[];
  mode: Pass;
  inputs: Map<string, string>;
  observe: boolean;
  capture?: FlowCapture;
  pictures?: { capture: FlowCapture; frame: FrameSource; decide: (mismatch: Mismatch) => Promise<boolean> };
  network?: ReplayNetwork;
  simulatorKeyboard?: boolean;
  signal: AbortSignal;
  progress: (state: Progress) => void;
  wait?: (ms: number) => Promise<void>;
}): Promise<'passed' | 'failed' | 'stopped'> {
  const deviceId = screen().deviceId;
  const source = capture ?? pictures?.capture;
  const draft = source?.getSnapshot().steps;
  const selection = source?.selection();
  const startup = steps.length - (selection?.steps.length ?? 0);
  const active = () => !signal.aborted && screen().deviceId === deviceId && source?.getSnapshot().steps === draft;
  let pending: number | undefined;
  const stop = () => {
    const original = pending;
    if (original !== undefined) {
      void connection.request(requestId => callToolMessage(requestId, deviceId, 'flow_cancel', { requestId: original })).catch(() => {});
    }
  };
  const call = async (args: Record<string, unknown>) => {
    if (!active()) throw new Error('Replay stopped');
    try {
      const result = await connection.request(requestId => {
        pending = requestId;
        return callToolMessage(requestId, deviceId, 'flow_step', args);
      });
      if (!active() || result.type !== 'tool' || result.isError || result.truncated) throw new Error('Step did not finish');
      return parseJSON<(StepResult & { unmet_indices?: unknown; reason?: unknown }) | { status: 'ready' } | { status: 'network-ready' } | { status: 'keyboard-ready' }>(result, 'step result');
    } finally {
      pending = undefined;
    }
  };
  let index = 0;
  let checking = true;
  signal.addEventListener('abort', stop, { once: true });
  const release = holdStream(deviceId);
  try {
    await restartOver(deviceId, signal);
    if (!steps.length || steps.length > STEP_LIMIT) throw new Error('Invalid step count');
    if ((pictures && pictures.capture !== source) || (selection && !matchesDraft(steps, selection))) {
      throw new Error('The capture changed before replay');
    }
    const privateFlow = inputNames(steps).length > 0;
    function payload(step: ReplayStep) {
      if (typeof step !== 'object' || !('type' in step)) return { mode, step };
      const input = inputs.get(step.type.secret);
      if (!input || input.includes('\0')) throw new Error('Missing input');
      return { mode, step, input };
    }
    for (const step of steps) {
      if (!active()) return 'stopped';
      progress({ index, phase: 'checking' });
      if (new TextEncoder().encode(JSON.stringify(payload(step))).length > 65536
        || (await call({ mode: 'check', step })).status !== 'ready') throw new Error('Step not ready');
      index++;
    }
    index = 0;
    if (network) {
      if (!active()) return 'stopped';
      progress({ index, phase: 'network' });
      const prepare = async () => {
        const reply = await call({ mode: 'prepare_network' });
        if (reply.status !== 'network-ready') throw new Error('Network not confirmed');
      };
      try {
        if (network.monitor) await network.monitor.prepareReplay(network.kind, prepare);
        else await prepare();
      } catch {
        return active() ? 'failed' : 'stopped';
      }
    }
    if (simulatorKeyboard && steps.some(step => typeof step === 'object' && 'launch' in step)) {
      if (!active()) return 'stopped';
      progress({ index, phase: 'keyboard' });
      try {
        const reply = await call({ mode: 'prepare_keyboard' });
        if (reply.status !== 'keyboard-ready') return 'failed';
      } catch {
        return active() ? 'failed' : 'stopped';
      }
    }
    checking = false;
    let previousSwipe: ReturnType<typeof scrollCandidate>;
    for (const step of steps) {
      if (!active()) return 'stopped';
      if (mode === 'match' && pictures && selection && draft && index >= startup && !privateFlow && pictures.capture.canObserve) {
        const { capture, frame, decide } = pictures;
        const position = selection.positions[index - startup];
        const recorded = capture.picture(position);
        if (recorded && step === draft[position] && !skipPicture(draft, position) && !capture.checks.fragile(position)) {
          progress({ index, phase: 'comparing' });
          const allowed = () => active() && capture.canObserve;
          const proceed = await capture.checks.check(position, recorded, async remaining => {
            const tree = await timedTree(connection, deviceId, signal, remaining);
            if (!tree || !allowed()) return null;
            const display = screen();
            const size = viewport(display);
            return canTakePicture(tree, size) ? takePicture(frame, display, size) : null;
          }, decide, allowed, wait);
          if (!proceed || !allowed()) return 'stopped';
        }
      }
      progress({ index, phase: 'running' });
      const press = isPress(step) ? step : null;
      const find = mode === 'match' && press?.viewport && !privateFlow;
      const sample = observe && press && !privateFlow;
      let match: ReturnType<typeof matchedTarget>;
      const observingSince = performance.now();
      let listScroll: ListScroll | undefined;
      let before: ReturnType<typeof effectSample> = null;
      if (press && (find || sample)) {
        const tree = await readTree(connection, deviceId);
        if (!active()) return 'stopped';
        if (find) match = matchedTarget(press, tree, screen());
        if (previousSwipe && 'tap' in press) {
          const target = Array.isArray(press.tap) ? match?.id : 'id' in press.tap ? press.tap.id : undefined;
          if (target && matchTargets(tree, screen()).some(candidate => candidate.id === target)) {
            listScroll = previousSwipe(tree, target);
          }
        }
        if (sample) before = effectSample(tree);
      }
      previousSwipe = undefined;
      const next = steps[index + 1];
      const position = index - startup;
      if (mode === 'match' && observe && !privateFlow && typeof step === 'object' && 'swipe' in step
        && isPress(next) && 'tap' in next && (!selection || selection.positions[position + 1] === selection.positions[position] + 1)) {
        const tree = await timedTree(connection, deviceId, signal, 1500).catch(() => null);
        if (!active()) return 'stopped';
        if (tree) previousSwipe = scrollCandidate(step.swipe, step.viewport, tree);
      }
      const response = await call(payload(step));
      if (response.status !== 'passed' && response.status !== 'failed') throw new Error('No step result');
      const result = resultOf(response, step);
      if (result.status === 'passed' && typeof step === 'object' && 'rotate' in step && rotations[screen().orientation] !== step.rotate) {
        progress({ index, phase: 'rotating' });
        const started = performance.now();
        const sleep = wait ?? (async (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms)));
        for (let attempt = 0; attempt < 100 && rotations[screen().orientation] !== step.rotate; attempt++) {
          if (!active()) return 'stopped';
          await sleep(100);
        }
        result.elapsed_ms += Math.round(performance.now() - started);
        if (!active()) return 'stopped';
        if (rotations[screen().orientation] !== step.rotate) {
          result.status = 'failed';
          result.message = 'The mirror didn’t confirm the requested orientation. Check that the app supports it.';
        }
      }
      if (result.status === 'passed') {
        if (match) Object.assign(result, match);
        if (listScroll) result.listScroll = listScroll;
        if (sample && !before) result.observed = null;
        if (before) {
          progress({ index, phase: 'observing' });
          const initial = before;
          result.observed = await readChanges(initial, () => readTree(connection, deviceId), active, wait, undefined,
            (after, later) => {
              if (mode === 'match' && source && press && 'tap' in press && 'id' in press.tap) {
                const change = transition(press.tap.id, initial, after, later, performance.now() - observingSince);
                const checked = source.matchedSwitch(press, change, result.evidence.reach);
                if (checked !== undefined) result.checked = checked;
              }
            }).catch(() => null);
        }
      } else if (privateFlow) {
        result.message = 'The step failed. Check the device and the private input.';
        if (typeof step === 'object' && 'type' in step) {
          if (response.reason === 'typing-replacement-refused') result.message = 'The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.';
          if (response.reason === 'paste-unchanged') result.message = 'The focused field did not change after Paste. Check the field before trying again.';
          if (response.reason === 'typing-unchanged') result.message = 'The focused field did not change after typing. Check the field before trying again.';
          if (response.reason === 'typing-unfocused') result.message = 'No field in the page took the typed text. Tap the field before typing into it.';
          if (response.reason === 'typing-focus') result.message = 'Focus a field in an app enabled for direct typing on this Mac.';
          if (response.reason === 'typing-unsupported') result.message = 'Direct typing requires a native text field or text view.';
          if (response.reason === 'typing-unavailable') result.message = 'Launch the app through Tether and focus an editable field for direct typing.';
          // Older hosts can report either error after clearing the field.
          const checkField = step.type.clear ? ' Check the field before trying again.' : '';
          if (response.reason === 'typing-helper-unavailable') result.message = "Tether could not connect to the app's typing helper. Launch the app through Tether." + checkField;
          if (response.reason === 'typing-sandbox') result.message = 'Direct typing is unavailable in the simulator sandbox. Use keys for US keyboard input.' + checkField;
          if (response.reason === 'typing-unknown') result.message = 'Direct typing was not confirmed. Check the field before trying again.';
        }
      } else if (mode === 'verify' && press?.expect && result.evidence.reach && result.evidence.effect === 'failed') {
        const unmet = response.unmet_indices;
        const count = changes(press.expect).length;
        if (Array.isArray(unmet) && unmet.length > 0 && unmet.length <= count && unmet.every((position, index) =>
          Number.isSafeInteger(position) && position >= 0 && position < count && (!index || position > unmet[index - 1]))) {
          result.unmetIndices = unmet;
        }
      } else if (mode === 'verify' && observe && press && !result.evidence.reach && !result.evidence.effect
        && result.message === 'no visible element matched' && active()) {
        const target = 'tap' in press ? press.tap : press.long_press.target;
        if ('id' in target) {
          const repairs = await timedTree(connection, deviceId, signal, 1500)
            .then(tree => tree && active() ? repairIds(target.id, tree, screen()) : []).catch(() => []);
          if (repairs.length) result.repairs = repairs;
        }
      }
      if (!active()) return 'stopped';
      progress({ index, phase: 'finished', result });
      if (result.status === 'failed') return 'failed';
      index++;
    }
    return 'passed';
  } catch {
    if (!active()) return 'stopped';
    progress({ index, phase: 'finished', result: { status: 'failed', elapsed_ms: 0, evidence: {},
      message: checking ? 'Check the step and its inputs. No actions were sent.' : 'The host could not confirm this step. Check the device before retrying.' } });
    return 'failed';
  } finally {
    release();
    signal.removeEventListener('abort', stop);
    inputs.clear();
  }
}
