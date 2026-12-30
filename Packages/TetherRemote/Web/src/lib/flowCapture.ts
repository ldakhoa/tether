import { roleKey } from '../../../../TetherWebShared/flowChecks.ts';
import { LiveStore } from './liveStore.ts';
import { expectation, inputControl, intersect, privateControl, safeIdentifier, scrollControl, stableLabel } from './flowEffects.ts';
import { FieldInputs, protectedField, validFieldTree } from './flowFields.ts';
import type { Change, Expectation, Transition } from './flowEffects.ts';
import { ReplayChecks, withChecks } from './flowChecks.ts';
import type { ObservedChecks } from './flowChecks.ts';
import { PICTURE_BUDGET, PICTURE_WINDOW, PictureChecks } from './flowPictures.ts';
import type { Picture, StepPicture } from './flowPictures.ts';
import { TapHistory } from './flowTaps.ts';
import { checkLabel, labelChecks, labelKey, missingLabels, pickLabels } from './flowLabels.ts';
import type { PickLabel, TapResult } from './flowLabels.ts';
import { elementRect } from './tools.ts';
import type { ElementTree, HardwareButton, Orientation, Posture, Rect, TreeElement } from '../types.ts';

type Position = [number, number];
export type Target = Position | Selector;
type Selector = { id: string } | { label: string; exact: true };
export type ListScroll = { scroll: { direction: 'up' | 'down'; until: { id: string; within: 10 } } };
type Touch = { finger: number; phase: 'began' | 'moved' | 'ended' | 'cancelled'; x: number; y: number };
export type Press = ({ tap: Position | (Selector & { at?: Position }) } | { long_press: { target: Target; duration_ms: number; at?: Position } })
  & { viewport?: Position; expect?: Expectation };
export type Action = 'back' | 'settle' | 'ime_action' | { button: string } | { rotate: string } | { fold: string }
  | { turn_on: Selector } | { turn_off: Selector }
  | { type: { secret: string; clear?: true } } | Press | ListScroll
  | { swipe: { from: Position; to: Position; duration_ms: number }; viewport: Position }
  | { pinch: { target: Target; scale: number }; viewport?: Position } | { visible: Selector & { checked?: boolean } } | { absent: Selector };

export type ReplayStep = Action | { turnOn: Selector } | { turnOff: Selector } | { launch: string } | { clear_state: string };

export function isPress(action?: ReplayStep): action is Press {
  return typeof action === 'object' && ('tap' in action || 'long_press' in action);
}

export type FlowInput =
  | { deviceId: string; action: Action | 'private' | 'unsupported' | 'unclassified' }
  | { deviceId: string; touches: Touch[] }
  | { streamId: number; displayRevision: number; touches: Touch[] };

export interface CaptureScreen {
  deviceId: string;
  streamId: number;
  displayRevision?: number;
  orientation: Orientation;
  pointWidth: number;
  pointHeight: number;
}

export function viewport(screen: CaptureScreen): Position {
  const turned = screen.orientation === 'landscapeLeft' || screen.orientation === 'landscapeRight';
  return turned ? [screen.pointHeight, screen.pointWidth] : [screen.pointWidth, screen.pointHeight];
}

const buttons: Record<HardwareButton, string> = {
  home: 'home', lock: 'lock', volumeUp: 'volume_up', volumeDown: 'volume_down', siri: 'siri', appSwitcher: 'app_switcher',
};
export const rotations = {
  portrait: 'portrait', landscapeLeft: 'landscape_left', landscapeRight: 'landscape_right', portraitUpsideDown: 'portrait_upside_down',
} as const satisfies Record<Orientation, string>;
type StartRotation = typeof rotations.landscapeLeft | typeof rotations.landscapeRight;
const folds: Record<Posture, string> = { closed: 'closed', halfOpen: 'half_open', open: 'open' };

export function flowInput(message: unknown): FlowInput | null {
  if (!message || typeof message !== 'object') return null;
  const input = message as {
    type: string; deviceId: string; streamId: number; displayRevision: number; touches: Touch[];
    tool: string; button: HardwareButton; orientation: Orientation; target?: { type: string; posture: Posture };
  };
  const { deviceId, type } = input;
  if (type === 'touches' || type === 'foldableTouches') {
    const touches = input.touches.map(({ finger, phase, x: horizontal, y: vertical }) => ({ finger, phase, x: horizontal, y: vertical }));
    return type === 'touches' ? { deviceId, touches } : { streamId: input.streamId, displayRevision: input.displayRevision, touches };
  }
  if (!deviceId) return null;
  if (type === 'key' || type === 'text') return { deviceId, action: 'private' };
  if (type === 'button' && Object.hasOwn(buttons, input.button)) return { deviceId, action: { button: buttons[input.button] } };
  if (type === 'setOrientation' && Object.hasOwn(rotations, input.orientation)) {
    return { deviceId, action: { rotate: rotations[input.orientation] } };
  }
  if (type === 'setPosture') {
    return { deviceId, action: input.target?.type === 'posture' && Object.hasOwn(folds, input.target.posture)
      ? { fold: folds[input.target.posture] } : 'unsupported' };
  }
  if (type !== 'callTool') return null;
  switch (input.tool) {
    case 'type_text': return { deviceId, action: 'private' };
    case 'go_back': return { deviceId, action: 'back' };
    case 'open_url': case 'hide_keyboard': case 'system_action': case 'set_device_setting':
    case 'press_button': case 'launch_app': case 'terminate_app': case 'rotate_crown':
      return { deviceId, action: 'unsupported' };
    // Unlocking is no step of a flow, and nothing of `passcode_keypad` may be kept in one.
    default: return null;
  }
}

export function upright(touch: Touch, orientation: Orientation): Position {
  const { x: horizontal, y: vertical } = touch;
  switch (orientation) {
    case 'portrait': return [horizontal, vertical];
    case 'portraitUpsideDown': return [1 - horizontal, 1 - vertical];
    case 'landscapeLeft': return [vertical, 1 - horizontal];
    case 'landscapeRight': return [1 - vertical, horizontal];
  }
}

function round(value: number): number {
  return Math.round(value * 10000) / 10000;
}

function center(points: Position[]): Position {
  return [round(points.reduce((sum, point) => sum + point[0], 0) / points.length),
    round(points.reduce((sum, point) => sum + point[1], 0) / points.length)];
}

function distance(first: Position, second: Position): number {
  return Math.hypot(first[0] - second[0], first[1] - second[1]);
}

interface Candidate {
  frame: Rect;
  // Keep the original point geometry as well. Dividing a frame and its
  // clipping edge separately can put an edge press on the wrong side.
  bounds?: Rect;
  clip?: Rect;
  id: string | null;
  label?: string;
  focused?: true;
  // An ambiguous action may use an opted-in point, never a nearby control’s selector.
  positionOnly?: true;
}

const owners = new WeakMap<Candidate, Candidate>();
const switches = new WeakSet<Candidate>();

function boundsOf({ bounds, frame }: Candidate, [width, height]: Position): Rect {
  return bounds ?? { x: frame.x * width, y: frame.y * height, width: frame.width * width, height: frame.height * height };
}

function containsPoint(frame: Rect, [x, y]: Position) {
  return x >= frame.x && x < frame.x + frame.width && y >= frame.y && y < frame.y + frame.height;
}

/** Only ancestry explains why two controls contain the same point. */
function pressHit(candidates: Candidate[], point: Position, size: Position): Candidate | undefined {
  const hits = candidates.filter(candidate => containsPoint(boundsOf(candidate, size), point)
    && (!candidate.positionOnly || !candidate.clip || containsPoint(candidate.clip, point)));
  const hit = hits.shift();
  if (!hit) return;
  // The host publishes a reference only while its center is visible.
  const frame = boundsOf(hit, size);
  const screen = { x: 0, y: 0, width: size[0], height: size[1] };
  const clip = hit.clip ? intersect(screen, hit.clip) : screen;
  if (!containsPoint(clip, point) || !containsPoint(clip, [frame.x + frame.width / 2, frame.y + frame.height / 2])) return;
  const ancestors = new Set<Candidate>();
  for (let parent = owners.get(hit); parent; parent = owners.get(parent)) ancestors.add(parent);
  if (hits.every(other => ancestors.has(other))) return hit;
}

// Capture and Match must agree on the control at the replayed point. The host
// measures offsets in the full frame and keeps the last half point inside it.
export function pressTarget(candidates: Candidate[], point: Position, size: Position) {
  const position: Position = [point[0] * size[0], point[1] * size[1]];
  const hit = pressHit(candidates, position, size);
  if (!hit) return;
  const frame = boundsOf(hit, size);
  const at: Position = [round((position[0] - frame.x) / frame.width), round((position[1] - frame.y) / frame.height)];
  const along = (start: number, length: number, fraction: number) =>
    Math.min(start + length * fraction, start + length - Math.min(length / 2, 0.5));
  const landed: Position = [along(frame.x, frame.width, at[0]), along(frame.y, frame.height, at[1])];
  if (pressHit(candidates, landed, size) !== hit) return;
  if (at[0] !== 0.5 || at[1] !== 0.5) return { hit, at };
  // A rounded offset must never turn a near miss into a checked command.
  if (distance(landed, position) <= Number.EPSILON * Math.max(...size) * 4) return { hit };
}

export function pressPlace(press: Press): Position | undefined {
  return 'tap' in press ? Array.isArray(press.tap) ? undefined : press.tap.at : press.long_press.at;
}

export function matchTargets(tree: ElementTree, screen: CaptureScreen, allowLabels = false): Candidate[] {
  if (!validFieldTree(tree)) return [];
  const [width, height] = viewport(screen);
  const turns = screen.orientation === 'landscapeLeft' ? 3 : screen.orientation === 'landscapeRight' ? 1 : 0;
  const counts = new Map<string, number>();
  const labels = new Map<string, number>();
  function count({ identifier, label, children }: TreeElement) {
    if (identifier) counts.set(identifier, (counts.get(identifier) ?? 0) + 1);
    if (allowLabels && label) {
      const key = labelKey(label);
      labels.set(key, (labels.get(key) ?? 0) + 1);
    }
    children.forEach(count);
  }
  count(tree.root);
  const candidates: Candidate[] = [];
  let focusedCount = 0;
  let focused: Candidate | undefined;
  const boundsOfFrame = (frame: Rect) => elementRect(frame, tree.screen, { x: 0, y: 0, width, height }, turns);
  const visit = (element: TreeElement, sensitive: boolean, protectedParent: boolean, owner?: Candidate, clip?: Rect) => {
    const { frame, identifier, traits = [] } = element;
    const hasFocus = traits.includes('focused');
    if (hasFocus) focusedCount++;
    const field = hasFocus && element.role === 'TextField' && traits.includes('nonSecure');
    const protectedContext = protectedParent || protectedField(element);
    const blocked = sensitive || (field ? protectedContext : privateControl(element));
    let candidate: Candidate | undefined;
    if (frame && frame.width > 0 && frame.height > 0) {
      const enabled = !blocked && element.enabled !== false;
      const id = enabled && safeIdentifier(identifier) && counts.get(identifier) === 1 ? identifier : null;
      const action = [element.role, ...traits].some(kind =>
        /^(button|link|switch|toggle|checkbox|radiobutton|togglebutton|clickable)$/.test(roleKey(kind) ?? ''));
      // A caption is part of the identified control. A button inside it is a separate action.
      const caption = (owner?.id || owner?.positionOnly) && !action
        && /^(text|label)$/.test(roleKey(element.role) ?? '');
      const label = allowLabels && !id && enabled && !caption && !protectedContext && !inputControl(element)
        && element !== tree.root && stableLabel(element.label) && labels.get(labelKey(element.label)) === 1
        ? element.label : undefined;
      // An unnamed sibling can cover a named control just as a child action can cover its row.
      const positionOnly = !blocked && !id && !label && !caption
        && (owner ? action || !!identifier || (allowLabels && !!element.label) : enabled && action);
      if (blocked || id || label || positionOnly) {
        const bounds = boundsOfFrame(frame);
        candidate = { id, ...(label && { label }), ...(positionOnly && { positionOnly: true }), bounds, frame: {
          x: bounds.x / width, y: bounds.y / height, width: bounds.width / width, height: bounds.height / height,
        } };
        if (clip) candidate.clip = clip;
        if (owner) owners.set(candidate, owner);
        if (/^(switch|toggle|checkbox)$/.test(roleKey(element.role) ?? '')) switches.add(candidate);
        if (field && id && element.enabled === true && frame.x >= 0 && frame.y >= 0
          && frame.x + frame.width <= tree.screen.width && frame.y + frame.height <= tree.screen.height) focused = candidate;
      }
    }
    const parent = element === tree.root ? undefined : candidate ?? owner;
    if (frame && scrollControl(element)) {
      const bounds = boundsOfFrame(frame);
      clip = clip ? intersect(clip, bounds) : bounds;
    }
    for (const child of element.children) visit(child, blocked, protectedContext, parent, clip);
    // A nested action wins when it has exactly the same frame as its parent.
    if (candidate) candidates.push(candidate);
  };
  visit(tree.root, false, false);
  if (focused && focusedCount === 1) focused.focused = true;
  // Without a selector to disambiguate, keep only the private regions that prohibit saving a point.
  if (!candidates.some(candidate => candidate.id || candidate.label)) return candidates.filter(candidate => !candidate.positionOnly);
  return candidates.sort((first, second) => first.frame.width * first.frame.height - second.frame.width * second.frame.height);
}

interface Gesture {
  picture?: Picture;
  moving?: Rect;
  start: number;
  fingers: number[];
  points: Position[];
  moved: boolean;
  screen: string;
}

export const STEP_LIMIT = 1000;
export const HISTORY_LIMIT = 20_000;

export function inputNameError(steps: readonly Action[], index: number, name: string, fields?: FieldInputs): string | null {
  if (!/^[a-zA-Z_][a-zA-Z_0-9]*$/.test(name)) return 'Use letters, digits and underscores. Don’t start with a digit.';
  if (name === 'TETHER_HUB_API_TOKEN') return 'This name is reserved for hub reporting.';
  if (steps.some((step, position) => position !== index && typeof step === 'object' && 'type' in step && step.type.secret === name
    && !fields?.equal(steps[index], step))) {
    return 'Only private inputs with the same confirmed field value can share a name.';
  }
  return null;
}

interface CaptureState {
  steps: readonly Action[];
  dropped: number;
  grouping: boolean;
  omitted: number;
  refused: boolean;
  matching: boolean;
  paused: boolean;
}

export class FlowCapture extends LiveStore<CaptureState> {
  readonly checks = new PictureChecks();
  #taps = new TapHistory();
  #swipes = new WeakMap<ListScroll, Extract<Action, { swipe: unknown }>>();
  #gesture: Gesture | null = null;
  #targets: Candidate[] = [];
  #coordinates: boolean;
  #typing = false;
  #matchedAt?: number;
  #inputs = 0;
  readonly fields = new FieldInputs();
  #suggestions = new WeakMap<Press, Change[]>();
  #review = new WeakSet<Press>();
  #centeredSwitches = new WeakSet<Press>();
  #transitions = new WeakMap<Press, Transition>();
  #matchedSwitches = new WeakMap<Press, boolean>();
  #observations = new ReplayChecks();
  #privateInput = false;
  #orientations: (Orientation | undefined)[] = [];
  #pictures = new Map<number, StepPicture>();
  #after = new Map<number, TapResult>();
  #prepared?: { picture: Picture; labels: PickLabel[] };
  #pendingTap?: { press: Press; time: number; before?: PickLabel[] };
  #pictureBytes = 0;
  #oldestPicture = 0;

  constructor(coordinates: boolean) {
    super({ steps: [], grouping: false, omitted: 0, dropped: 0, refused: false, matching: false, paused: false });
    this.#coordinates = coordinates;
  }

  groupKeys(grouping: boolean): void {
    const state = this.getSnapshot();
    if (state.paused || state.grouping === grouping) return;
    this.#cancelPicture();
    this.#taps.interrupt();
    this.#gesture = null;
    if (!grouping) {
      this.#typing = false;
      this.#targets = [];
    }
    this.set({ ...state, grouping, matching: false });
  }

  setPaused(paused: boolean): void {
    this.#cancelPicture();
    this.#taps.interrupt();
    this.#typing = false;
    this.#gesture = null;
    this.#targets = [];
    const state = this.getSnapshot();
    this.set({ ...state, paused, matching: false });
  }

  screenChanged(): void {
    this.fields.invalidate();
    this.#cancelPicture();
    this.#taps.interrupt();
    if (!this.getSnapshot().grouping) this.#typing = false;
    this.matchNext([]);
  }

  matchNext(targets: Candidate[], now?: number): void {
    if (this.#gesture) this.#finish(null);
    const state = this.getSnapshot();
    this.#matchedAt = now;
    this.#targets = state.paused || state.grouping ? [] : targets;
    this.set({ ...state, matching: this.#targets.length > 0 });
  }

  refused(): void {
    if (this.#typing) this.fields.edited();
    this.fields.invalidate();
    this.#cancelPicture();
    this.#taps.interrupt();
    this.matchNext([]);
    this.set({ ...this.getSnapshot(), refused: true });
  }

  get canObserve(): boolean {
    const { refused, grouping } = this.getSnapshot();
    return !this.#privateInput && !refused && !grouping;
  }

  get canPhotograph(): boolean {
    return this.canObserve && !this.getSnapshot().paused;
  }

  get pictureCount(): number {
    return this.#pictures.size;
  }

  picture(index: number): StepPicture | undefined {
    return this.#pictures.get(index);
  }

  #cancelPicture() {
    this.#prepared = undefined;
    this.#pendingTap = undefined;
  }

  #reservePicture(index: number, picture?: Picture): boolean {
    const bytes = picture?.pixels.byteLength ?? 0;
    while (this.#oldestPicture < index && (index - this.#oldestPicture >= PICTURE_WINDOW
      || (bytes <= PICTURE_BUDGET && this.#pictureBytes + bytes > PICTURE_BUDGET))) {
      const oldest = this.#oldestPicture++;
      const after = this.#after.get(oldest);
      this.#pictureBytes -= this.#pictures.get(oldest)?.picture.pixels.byteLength ?? 0;
      this.#pictureBytes -= after?.picture?.pixels.byteLength ?? 0;
      this.#pictures.delete(oldest);
      if (after?.checks.length) this.#after.set(oldest, { labels: [], checks: after.checks });
      else this.#after.delete(oldest);
    }
    if (!picture || !bytes || this.#pictureBytes + bytes > PICTURE_BUDGET) return false;
    this.#pictureBytes += bytes;
    return true;
  }

  preparePicture(tree: ElementTree, size: Position, picture: Picture | null, now: number): void {
    const pending = this.#pendingTap;
    this.#cancelPicture();
    if (!picture || !this.canPhotograph) return;
    const labels = pickLabels(tree, size, picture);
    if (!labels) return;
    this.#prepared = { picture, labels };
    if (!pending || !(now >= pending.time && now - pending.time <= 2500)) return;
    const { steps } = this.getSnapshot();
    const index = steps.length - 1;
    if (steps[index] !== pending.press || this.#after.has(index) || !this.#reservePicture(index, picture)) return;
    const earlier = pending.before && new Set(pending.before.map(item => labelKey(item.label)));
    const missing = pending.before && this.#pictures.has(index) ? missingLabels(pending.before, tree) : undefined;
    this.#after.set(index, { picture, checks: [], missing,
      labels: labels.map(item => ({ ...item, previous: earlier?.has(labelKey(item.label)) })) });
    this.set({ ...this.getSnapshot() });
  }

  afterTap(index: number) {
    return this.#after.get(index);
  }

  setLabelChecks(index: number, selected: readonly string[], startup = 0): boolean {
    const { paused, steps } = this.getSnapshot();
    const result = this.#after.get(index);
    const step = steps[index];
    if (!paused || !result || typeof step !== 'object' || !('tap' in step || 'turn_on' in step || 'turn_off' in step)
      || this.tapDecision(index)?.kept === false) return false;
    const checks = labelChecks(result, selected, !!result.picture && this.canObserve);
    if (!checks) return false;
    const added = checks.length - result.checks.length;
    if (added > 0 && this.selection().steps.length + added + startup > STEP_LIMIT) return false;
    if (!added && checks.every((check, position) => checkLabel(result.checks[position]) === checkLabel(check))) return true;
    if (!result.picture && !checks.length) this.#after.delete(index);
    else this.#after.set(index, { ...result, checks });
    this.#update([...steps]);
    return true;
  }

  tapDecision(index: number, start?: number, end?: number) {
    if (this.#after.get(index)?.checks.length) return;
    return this.#taps.decision(this.getSnapshot().steps, index, start, end);
  }

  fragile(index: number) {
    return this.checks.fragile(index) || (this.#taps.quick(index) && this.checks.differed(index));
  }

  chooseTaps(choices: ReadonlyMap<number, boolean>) {
    let changed = false;
    for (const [index, keep] of choices) {
      if (this.tapDecision(index) && this.#taps.keep(index, keep)) changed = true;
    }
    if (!changed) return;
    this.forgetObservations();
    this.#update([...this.getSnapshot().steps]);
  }

  startRotation(start = 0, end = this.getSnapshot().steps.length, choices?: ReadonlyMap<number, boolean>): StartRotation | undefined {
    const { steps } = this.getSnapshot();
    for (let index = start; index < end; index++) {
      const decision = this.tapDecision(index, start, end);
      if (decision && !(choices?.get(index) ?? decision.kept)) continue;
      const step = steps[index];
      if (typeof step === 'object' && 'rotate' in step) return;
      const orientation = this.#orientations[index];
      if (orientation) return orientation === 'landscapeLeft' || orientation === 'landscapeRight' ? rotations[orientation] : undefined;
    }
  }

  selection() {
    const positions: number[] = [];
    const excluded: number[] = [];
    const steps: Action[] = [];
    this.getSnapshot().steps.forEach((step, position) => {
      if (this.tapDecision(position)?.kept === false) {
        excluded.push(position);
        return;
      }
      positions.push(position);
      steps.push(step);
      for (const check of this.#after.get(position)?.checks ?? []) {
        positions.push(position);
        steps.push(check);
      }
    });
    return { steps, positions, excluded, rotation: this.startRotation() };
  }

  forgetObservations(): void {
    this.checks.clear();
    this.#suggestions = new WeakMap();
    this.startMatch();
  }

  startMatch(): void {
    this.#observations.resetMatch();
    this.#matchedSwitches = new WeakMap();
  }

  suggest(press: Press, rows: Change[]): void {
    if (this.canObserve) this.#suggestions.set(press, rows);
  }

  suggestions(press: Press): Change[] {
    return this.#suggestions.get(press) ?? [];
  }

  observeMatch(press: Press, rows: Change[] | null): void {
    if (!this.canObserve) return;
    this.#observations.record(press, rows);
    if (rows?.length) this.#taps.confirmed(this.getSnapshot().steps.indexOf(press));
  }

  candidates(press: Press) {
    return this.canObserve ? this.#observations.candidates(press) : undefined;
  }

  removeCandidate(index: number, row?: Change): void {
    const { steps, paused } = this.getSnapshot();
    const press = steps[index];
    if (!paused || !this.canObserve || !isPress(press)) return;
    if (this.#observations.remove(press, row)) this.#update([...steps]);
  }

  confirmChanges(press: Press, rows: Change[] | null): Change[] {
    if (!this.canObserve) return [];
    const result = this.#observations.confirm(press, rows);
    if (!result) return [];
    this.suggest(press, result.suggestions);
    return result.extra;
  }

  adoptChecks(additions: ObservedChecks): void {
    const { steps, paused } = this.getSnapshot();
    if (!paused || !this.canObserve || !additions.size) return;
    for (const [press, rows] of additions) {
      const available = this.candidates(press)?.included;
      if (!steps.includes(press) || !available || new Set(rows).size !== rows.length || rows.some(row => !available.includes(row))) return;
    }
    const next = steps.map(step => {
      if (!isPress(step)) return step;
      const revised = withChecks(step, additions);
      if (revised !== step) this.#observations.transfer(step, revised);
      return revised;
    });
    this.#update(next);
  }

  reviewPress(press: Press) {
    return this.#review.has(press);
  }

  // A browser touch is observed locally before the host can acknowledge it.
  // Require the same transition on a verified Match before offering an edit.
  observedSwitch(press: Press, change: Transition | undefined, time: number) {
    const { paused, steps } = this.getSnapshot();
    if (!change || paused || !this.canObserve || steps.at(-1) !== press || !this.#centeredSwitches.has(press)
      || this.#matchedAt === undefined || !(time >= this.#matchedAt && time - this.#matchedAt < 3000)
      || !('tap' in press) || !('id' in press.tap) || press.tap.id !== change.id || press.tap.at || press.expect) return;
    this.#transitions.set(press, change);
  }

  matchedSwitch(press: Press, change: Transition | undefined, reach?: string) {
    this.#matchedSwitches.delete(press);
    const original = this.#transitions.get(press);
    if (!change || !original || reach !== 'verified' || !this.canObserve || !this.getSnapshot().paused
      || original.identity !== change.identity || original.id !== change.id || original.checked !== change.checked) return;
    this.#matchedSwitches.set(press, change.checked);
    return change.checked;
  }

  applySwitch(index: number, press: Press, checked: boolean) {
    const { paused, steps } = this.getSnapshot();
    if (!paused || !this.canObserve || steps[index] !== press || !('tap' in press) || !('id' in press.tap)
      || press.tap.at || press.expect || this.#matchedSwitches.get(press) !== checked) return;
    const target = { id: press.tap.id };
    const updated = [...steps];
    updated[index] = checked ? { turn_on: target } : { turn_off: target };
    this.#taps.confirmed(index);
    // Keep the separate label checks and their pictures at this position.
    this.#update(updated);
  }

  editPress(index: number, edit: { id: string; matched?: boolean; at?: Position } | { changes: Change[] }): void {
    const previous = this.getSnapshot().steps[index];
    if (!isPress(previous)) return;
    const press = { ...previous };
    if ('id' in edit) {
      const at = edit.at ?? pressPlace(previous);
      if (at && (at.length !== 2 || !at.every(n => Number.isFinite(n) && n >= 0 && n <= 1))) return;
      delete press.viewport;
      const target = { id: edit.id };
      if ('tap' in press) press.tap = at ? { ...target, at } : target;
      else press.long_press = { ...press.long_press, target, ...(at && { at }) };
    } else {
      const expect = expectation(edit.changes);
      if (expect) press.expect = expect;
      else delete press.expect;
    }
    if ('changes' in edit || edit.matched) this.#observations.transfer(previous, press);
    if (this.reviewPress(previous)) this.#review.add(press);
    this.#suggestions.set(press, this.suggestions(previous));
    this.replace(index, press);
  }

  setListScroll(index: number, replacement?: ListScroll) {
    const { paused, steps } = this.getSnapshot();
    const previous = steps[index];
    if (!paused || typeof previous !== 'object') return;
    const revised = [...steps];
    if (replacement && 'swipe' in previous && this.canObserve && safeIdentifier(replacement.scroll.until.id)) {
      this.#swipes.set(replacement, previous);
      revised[index] = replacement;
    } else if (!replacement && 'scroll' in previous) {
      const original = this.#swipes.get(previous);
      if (!original) return;
      revised[index] = original;
    } else return;
    this.checks.clear();
    this.#update(revised);
  }

  replace(index: number, action: Action): void {
    const steps = [...this.getSnapshot().steps];
    if (!steps[index]) return;
    if (typeof action !== 'object' || !('tap' in action)) {
      this.#taps.splice(index, 1, 1);
      const result = this.#after.get(index);
      if (result?.picture) this.#pictureBytes -= result.picture.pixels.byteLength;
      this.#after.delete(index);
    }
    else if (this.#taps.keep(index, true)) this.checks.clear();
    steps[index] = action;
    this.#update(steps);
  }

  splice(index: number, count: number, ...insert: Action[]): void {
    const steps = [...this.getSnapshot().steps];
    if (!Number.isInteger(index) || !Number.isInteger(count) || index < 0 || count < 0 || index + count > steps.length
      || steps.length - count + insert.length > HISTORY_LIMIT) return;
    steps.splice(index, count, ...insert);
    this.#spliceMetadata(index, count, insert.length);
    this.#update(steps);
  }

  #spliceMetadata(index: number, count: number, added: number, rolling = false) {
    this.#orientations.splice(index, count, ...Array(added).fill(undefined));
    this.#taps.splice(index, count, added, rolling);
    this.checks.clear();
    const reindex = <Frame extends { picture?: Picture }>(frames: Map<number, Frame>) => {
      const retained = new Map<number, Frame>();
      for (const [position, frame] of frames) {
        if (position < index) retained.set(position, frame);
        else if (position >= index + count) retained.set(position - count + added, frame);
        else if (frame.picture) this.#pictureBytes -= frame.picture.pixels.byteLength;
      }
      return retained;
    };
    this.#pictures = reindex(this.#pictures);
    this.#after = reindex(this.#after);
    this.#oldestPicture = Math.max(0, this.#oldestPicture - count);
  }

  edit(steps: readonly Action[]): void {
    if (steps.length > HISTORY_LIMIT) return;
    this.fields.invalidate();
    this.#orientations = Array(steps.length).fill(undefined);
    this.#pictures.clear();
    this.#after.clear();
    this.#taps = new TapHistory();
    this.forgetObservations();
    this.#pictureBytes = 0;
    this.#oldestPicture = 0;
    this.#update(steps);
  }

  #update(steps: readonly Action[]): void {
    this.#cancelPicture();
    this.#taps.interrupt();
    this.#typing = false;
    this.#gesture = null;
    const linked = steps.map((step, index) => {
      if (typeof step !== 'object' || !('scroll' in step)) return step;
      const next = steps[index + 1];
      if (isPress(next) && 'tap' in next && 'id' in next.tap && next.tap.id === step.scroll.until.id
        && this.#taps.decision(steps, index + 1)?.kept !== false) return step;
      return this.#swipes.get(step) ?? step;
    });
    this.set({ ...this.getSnapshot(), steps: linked });
  }

  renameInput(index: number, name: string): void {
    const steps = this.getSnapshot().steps;
    const step = steps[index];
    if (typeof step !== 'object' || !('type' in step) || inputNameError(steps, index, name, this.fields)) return;
    const next = { type: { ...step.type, secret: name } };
    this.fields.transfer(step, next);
    this.replace(index, next);
  }

  replaceContents(index: number, clear: boolean): void {
    const step = this.getSnapshot().steps[index];
    if (typeof step !== 'object' || !('type' in step) || this.fields.mode(step) || Boolean(step.type.clear) === clear) return;
    const { secret } = step.type;
    const next = { type: clear ? { secret, clear: true as const } : { secret } };
    this.fields.transfer(step, next);
    this.replace(index, next);
  }

  readField(draft: readonly Action[], index: number, tree: ElementTree): boolean {
    const { steps, paused, refused } = this.getSnapshot();
    if (!paused || refused || draft !== steps || this.tapDecision(index - 1)?.kept === false || !this.fields.read(steps, index, tree)) return false;
    this.#update([...steps]);
    return true;
  }

  get canReadTyping(): boolean {
    const { steps, paused, refused } = this.getSnapshot();
    return this.#typing && !paused && !refused && !!this.fields.source(steps, steps.length - 1)
      && this.tapDecision(steps.length - 2)?.kept !== false;
  }

  async readTyping(read: () => Promise<ElementTree>, active: () => boolean, wait?: (ms: number) => Promise<void>) {
    if (!this.canReadTyping) return false;
    const state = this.getSnapshot();
    return this.fields.readStable(state.steps, read, () => state === this.getSnapshot() && active(), wait);
  }

  changeField(index: number, mode: 'secret' | 'text' | 'forget'): boolean {
    const { steps, paused } = this.getSnapshot();
    const step = steps[index];
    if (!paused || typeof step !== 'object' || !('type' in step) || !this.fields.change(steps, step, mode)) return false;
    this.#update([...steps]);
    return true;
  }

  #finish(action: Action | null, orientation?: Orientation, picture?: Picture, from?: Position, to?: Position, end?: number): void {
    const snapshot = this.getSnapshot();
    const drop = action && snapshot.steps.length === HISTORY_LIMIT ? 1 : 0;
    const position = snapshot.steps.length - drop;
    if (drop) this.#spliceMetadata(0, drop, 0, true);
    if (action) this.#orientations[position] = orientation;
    if (action && this.#reservePicture(position, this.canPhotograph ? picture : undefined) && picture) {
      this.#pictures.set(position, { picture, from, to });
    }
    this.#typing = false;
    const contact = this.#gesture && end !== undefined && this.canObserve ? {
      screen: this.#gesture.screen, start: this.#gesture.start, end, moving: this.#gesture.moving,
    } : undefined;
    if (action && typeof action === 'object' && 'tap' in action && contact) {
      const before = this.#prepared && picture === this.#prepared.picture ? this.#prepared.labels : undefined;
      this.#pendingTap = { press: action, time: contact.end, before };
    } else this.#cancelPicture();
    this.#gesture = null;
    this.#targets = [];
    const steps = action ? (drop ? snapshot.steps.slice(drop) : snapshot.steps).concat([action]) : snapshot.steps;
    this.#taps.record(steps, action ? contact : undefined, this.#pictures.get(position)?.picture, from);
    this.set({ ...snapshot, steps, matching: false, dropped: snapshot.dropped + drop, omitted: snapshot.omitted + (action ? 0 : 1) });
  }

  receive(input: FlowInput, screen: CaptureScreen, now: number, picture?: Picture, movingList?: Rect): void {
    if ('deviceId' in input ? input.deviceId !== screen.deviceId
      : input.streamId !== screen.streamId || input.displayRevision !== screen.displayRevision) return;
    if (this.getSnapshot().grouping && 'touches' in input) {
      if (!input.touches.some(touch => touch.phase === 'began')) return;
      input = { deviceId: screen.deviceId, action: 'private' };
    }
    this.#pendingTap = undefined;
    const firstPrivate = 'action' in input && (input.action === 'private' || input.action === 'unclassified') && !this.#privateInput;
    if (firstPrivate) {
      this.#privateInput = true;
      this.#cancelPicture();
      if (this.getSnapshot().paused) this.set({ ...this.getSnapshot() });
    }
    if (this.getSnapshot().paused) {
      this.fields.invalidate();
      return;
    }
    const continuing = this.#typing && 'action' in input && input.action === 'private';
    if (continuing || (this.#typing && 'action' in input && input.action === 'unclassified')) this.fields.edited();
    if (!continuing) this.fields.invalidate();
    if ('action' in input) {
      if (input.action === 'private') {
        if (!this.#typing) {
          const { steps } = this.getSnapshot();
          if (firstPrivate && steps.length === 0 && !this.#gesture && !this.getSnapshot().refused
            && this.#matchedAt !== undefined && now >= this.#matchedAt && now - this.#matchedAt < 3000) {
            const id = this.#targets.find(target => target.focused)?.id;
            if (id) this.#finish({ tap: { id } }, screen.orientation);
          }
          let name = `INPUT_${++this.#inputs}`;
          while (inputNameError(steps, -1, name)) name = `INPUT_${++this.#inputs}`;
          const step = { type: { secret: name, clear: true as const } };
          this.fields.begin(step, this.getSnapshot().steps.at(-1));
          this.#finish(step, screen.orientation);
        }
        this.#typing = true;
      } else this.#finish(input.action === 'unsupported' || input.action === 'unclassified' ? null : input.action, screen.orientation, picture);
      return;
    }
    const touches = input.touches;
    const phase = touches[0]?.phase;
    const points = touches.map((touch) => upright(touch, screen.orientation));
    const size = viewport(screen);
    const key = `${screen.streamId}:${screen.orientation}:${screen.displayRevision}:${size}`;
    if (!phase || touches.length > 2 || touches.some((touch) => touch.phase !== phase)
      || points.some((point) => point.some((value) => !(value >= 0 && value <= 1)))) return this.#finish(null);
    if (phase === 'began') {
      if (this.#gesture) return this.#finish(null);
      this.#gesture = { start: now, points, fingers: touches.map((touch) => touch.finger), moved: false, screen: key,
        picture: this.canPhotograph ? picture : undefined, moving: this.canObserve ? movingList : undefined };
      return;
    }
    const gesture = this.#gesture;
    if (!gesture) return;
    if (phase === 'cancelled' || key !== gesture.screen || touches.length !== gesture.fingers.length
      || touches.some((touch, index) => touch.finger !== gesture.fingers[index])) return this.#finish(null);
    const from = center(gesture.points);
    const to = center(points);
    const moved = distance(from, to) > 0.012;
    gesture.moved ||= moved;
    if (phase !== 'ended') return;
    const elapsed = now - gesture.start;
    if (!Number.isFinite(elapsed) || elapsed < 0 || elapsed > 60000) return this.#finish(null);
    const duration = Math.max(1, Math.round(elapsed));
    const inside = (point: Position, frame: Rect) => point[0] >= frame.x && point[0] <= frame.x + frame.width
      && point[1] >= frame.y && point[1] <= frame.y + frame.height;
    const contacts = [from, to, ...gesture.points, ...points];
    if (this.#targets.some(({ frame, id, label, positionOnly }) => !id && !label && !positionOnly
      && contacts.some(point => inside(point, frame)))) return this.#finish(null);
    const allowPoints = this.#coordinates && size.every(value => Number.isFinite(value) && value > 0);
    if (points.length === 1 && gesture.moved) {
      return this.#finish(allowPoints && moved ? { swipe: { from, to, duration_ms: duration }, viewport: size } : null, screen.orientation, gesture.picture, from, to, now);
    }
    const origin = points.length === 1 ? gesture.points[0] : from;
    const matched = points.length === 1 ? pressTarget(this.#targets, origin, size) : undefined;
    const hit = points.length === 1 ? matched?.hit : pressHit(this.#targets, [from[0] * size[0], from[1] * size[1]], size);
    const target: Target | null = hit?.id ? { id: hit.id }
      : hit?.label && this.canObserve ? { label: hit.label, exact: true } : allowPoints ? origin : null;
    if (!target) return this.#finish(null);
    const guard = Array.isArray(target) ? { viewport: size } : {};
    if (points.length === 2) {
      const scale = round(distance(points[0], points[1]) / distance(gesture.points[0], gesture.points[1]));
      return this.#finish(scale >= 0.1 && scale <= 10 && scale !== 1 ? { pinch: { target, scale }, ...guard } : null, screen.orientation, gesture.picture, from);
    }
    const place = Array.isArray(target) ? undefined : matched?.at;
    const at = allowPoints ? place : undefined;
    const press: Press = duration >= 500
      ? { long_press: { target, duration_ms: duration, ...(at && { at }) }, ...guard }
      : { tap: at && !Array.isArray(target) ? { ...target, at } : target, ...guard };
    if (Array.isArray(target) || (hit && switches.has(hit))) this.#review.add(press);
    // Omitted coordinates do not prove the user touched the center.
    if (hit && switches.has(hit) && !place && 'tap' in press && 'id' in press.tap) this.#centeredSwitches.add(press);
    this.#finish(press, screen.orientation, gesture.picture, origin, undefined, now);
  }
}

function exactAppId(text: string) {
  return text.length <= 255 && /^[A-Za-z0-9][A-Za-z0-9_-]*(?:\.[A-Za-z0-9][A-Za-z0-9_-]*)+$/.test(text);
}

export type CaptureBuild = { id?: number | null; bundleId: string | null | undefined };

export function canClearApp(launch: string, build: CaptureBuild | null) {
  const app = launch.trim();
  return exactAppId(app) && (build === null || app === build.bundleId);
}

export function flowSteps(steps: readonly Action[], launch: string, clear = false, rotation?: StartRotation): readonly ReplayStep[] {
  const app = launch.trim();
  if (clear && !exactAppId(app)) throw new Error('Clearing data requires an exact app identifier');
  const startup: ReplayStep[] = [];
  if (clear) startup.push({ clear_state: app });
  if (app) startup.push({ launch: app });
  if (rotation) startup.push({ rotate: rotation });
  return startup.length ? [...startup, ...steps] : steps;
}

function escapeInvisible(text: string) {
  const hidden = /(?<=[\p{L}\p{M}\p{N}\p{Extended_Pictographic}\p{Emoji_Modifier}])([\u200c\u200d])(?=[\p{L}\p{N}\p{Extended_Pictographic}])|[\p{Cf}\p{Co}\u007f-\u009f\u2028\u2029\ufffe\uffff]/gu;
  return text.replace(hidden, (character, joiner) => {
    if (joiner) return joiner;
    const code = character.codePointAt(0)!;
    const hex = code.toString(16).toUpperCase();
    return code > 0xffff ? `\\U${hex.padStart(8, '0')}` : `\\u${hex.padStart(4, '0')}`;
  });
}

export function flowFile(name: string, tags: string, steps: readonly Action[], launch: string, clear = false, rotation?: StartRotation, fields?: FieldInputs) {
  const title = name.trim() || 'Captured flow';
  const slug = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || 'captured-flow';
  const names = [...new Set(tags.split(',').map((tag) => tag.trim()).filter(Boolean))];
  const actions = flowSteps(steps, launch, clear, rotation).map(step => fields?.forFile(step) ?? step);
  const secrets = [...new Set(actions.flatMap(step => typeof step === 'object' && 'type' in step && 'secret' in step.type ? [step.type.secret] : []))];
  const scope = exactAppId(launch.trim()) ? [`app_id: ${JSON.stringify(launch.trim())}`] : [];
  const yaml = escapeInvisible([`version: 1`, `name: ${JSON.stringify(title)}`, `tags: ${JSON.stringify(names)}`, ...scope, 'steps:',
    ...actions.map((action) => `  - ${JSON.stringify(action)}`), ''].join('\n'));
  return { name: `${slug}.yaml`, yaml, secrets, count: actions.length, tooLarge: new TextEncoder().encode(yaml).length > 1_048_576 };
}
