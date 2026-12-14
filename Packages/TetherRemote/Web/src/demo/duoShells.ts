// The demo's 3D iPhone Duo: plays shells a real host rendered (`shellPack.ts`) as a host animates
// its own (`Foldable3DAnimator` in TetherRemoteHost), and sends them to the page as the host's
// `foldableModelFrame` messages, so the page's 3D drawing runs as it does against a real host.
//
// Like the host, it moves the hinge with a spring toward the angle a fold asks for, from the
// moment the fold begins, and turns the body from one display to the other when the fold asks
// for the other display. At rest and while the hinge moves on one display, the shell is the
// recorded shell at rest nearest the hinge's angle (the tables, a few degrees apart). A turn plays
// the recorded shells of the nearest recorded turn, by time, and the hinge goes on from where the
// turn left it. The shells were recorded for one stage size; for another, their places move and
// scale as the host's framing would place them (`placement`).

import type { FoldableButtonRegion, FoldableScreenMesh } from '../lib/foldable3d.ts';
import type { Display, ShellFrame, ShellPack, ShellTurn } from './shellPack.ts';

/** The recorded shells and their pictures as PNG, as the host sends them. */
export interface ShellLibrary {
  pack: ShellPack;
  png(frame: number): Uint8Array<ArrayBuffer>;
}

export interface ShellAnimatorOptions {
  streamId: number;
  library: ShellLibrary;
  view: { width: number; height: number };
  /** Where the Duo is as the model starts. */
  display: Display;
  hingeAngle: number;
  /** Whether folds move (not with reduced motion): without, each shows its end at once. */
  animate: boolean;
  send: (event: Record<string, unknown>) => void;
  /** Microseconds, on the clock the page measures `presentationUs` with. */
  nowUs: () => number;
  /** Whether frames may go out now (the demo stops while hidden or when the landing page asks). */
  running: () => boolean;
}

/** One step of the host's animation clock. */
const STEP_US = 1_000_000 / 60;
/** How far ahead of its time a shell goes out, so the page has it decoded when it is due. */
const LEAD_US = 2 * STEP_US;
/** The most shells on the way to the page and not acknowledged, as the host allows. */
const MAX_IN_FLIGHT = 6;
/** When acknowledgements stop for this long, the motion goes on without them, as the host's. */
const ACK_STALL_US = 300_000;
/** The hinge angles where the Duo uses its inner display (from) and its cover display (to). */
const INNER_FROM = 40;
const COVER_FROM = 20;

/** Which display the Duo uses at an angle, coming from one: as `DevicePosture.showsInnerDisplay`. */
export function displayFor(angle: number, from: Display): Display {
  return angle >= INNER_FROM ? 'inner' : angle <= COVER_FROM ? 'cover' : from;
}

/** The host's hinge spring (`Foldable3DSpring.hinge`): critically damped, stepped at 60 Hz. */
export class HingeSpring {
  value: number;
  target: number;
  velocity = 0;

  constructor(value: number) {
    this.value = value;
    this.target = value;
  }

  get settled(): boolean {
    return this.value === this.target && this.velocity === 0;
  }

  step(dt = 1 / 60): void {
    const smoothTime = 0.25;
    const epsilon = 0.05;
    const settleVelocity = 0.5;
    if (Math.abs(this.value - this.target) < epsilon && this.velocity === 0) {
      this.value = this.target;
      return;
    }
    const omega = 2 / smoothTime;
    const x = omega * dt;
    const e = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x);
    const change = this.value - this.target;
    const temp = (this.velocity + omega * change) * dt;
    this.velocity = (this.velocity - omega * temp) * e;
    let next = this.target + (change + temp) * e;
    if ((this.target > this.value) === (next > this.target)) {
      next = this.target;
      this.velocity = 0;
    }
    if (Math.abs(next - this.target) < epsilon && Math.abs(this.velocity) < settleVelocity) {
      next = this.target;
      this.velocity = 0;
    }
    this.value = next;
  }
}

/**
 * The host's framing of a display in a stage (`compute2DMetrics`): the scale of points in the
 * stage to points of the body, and the stage point the display's centre is at.
 */
function framing(display: Display, width: number, height: number): { scale: number; x: number; y: number } {
  // The cover display (466 × 678 points, upright) sits in its body off centre; the inner one
  // (951 × 669 points as it is shown, on its side) in the middle of its body.
  const body = display === 'cover'
    ? { width: 26 + 466 + 22, height: 14 + 678 + 14, offsetX: (26 + 233) - (26 + 466 + 22) / 2 }
    : { width: 17 + 951 + 17, height: 17 + 669 + 17, offsetX: 0 };
  const room = Math.min(16, Math.min(width, height) / 8);
  const scale = Math.max(0, Math.min((width - 2 * room) / body.width, (height - 2 * room) / body.height));
  return { scale, x: width / 2 + body.offsetX * scale, y: height / 2 };
}

/** Moves a point of the recorded stage to the stage asked for. */
type Placement = { ratio: number; fromX: number; fromY: number; toX: number; toY: number };

/**
 * How a shell recorded for one stage is placed in another: about the display's centre, scaled
 * as the host's camera scales it. During a turn the host's camera goes from one display's
 * framing to the other's (`zoom` from 0 to 1), and so does the placement.
 */
export function placement(
  recorded: { width: number; height: number },
  view: { width: number; height: number },
  display: Display,
  from: Display = display,
  zoom = 1,
): Placement {
  const mix = (a: number, b: number) => a + (b - a) * zoom;
  const recordedFrom = framing(from, recorded.width, recorded.height);
  const recordedTo = framing(display, recorded.width, recorded.height);
  const viewFrom = framing(from, view.width, view.height);
  const viewTo = framing(display, view.width, view.height);
  const recordedScale = mix(recordedFrom.scale, recordedTo.scale);
  return {
    ratio: recordedScale > 0 ? mix(viewFrom.scale, viewTo.scale) / recordedScale : 1,
    fromX: mix(recordedFrom.x, recordedTo.x),
    fromY: mix(recordedFrom.y, recordedTo.y),
    toX: mix(viewFrom.x, viewTo.x),
    toY: mix(viewFrom.y, viewTo.y),
  };
}

function placePoints(points: readonly number[], at: Placement): number[] {
  const placed = new Array<number>(points.length);
  for (let index = 0; index < points.length; index += 2) {
    placed[index] = at.toX + (points[index] - at.fromX) * at.ratio;
    placed[index + 1] = at.toY + (points[index + 1] - at.fromY) * at.ratio;
  }
  return placed;
}

function placeMesh(mesh: FoldableScreenMesh | null, at: Placement): FoldableScreenMesh | null {
  return mesh && { ...mesh, points: placePoints(mesh.points, at) };
}

function placeButtons(buttons: readonly FoldableButtonRegion[], at: Placement): FoldableButtonRegion[] {
  return buttons.map((button) => ({
    ...button,
    outline: placePoints(button.outline, at),
    centreX: at.toX + (button.centreX - at.fromX) * at.ratio,
    centreY: at.toY + (button.centreY - at.fromY) * at.ratio,
  }));
}

/** What a step shows: a recorded shell, and how its framing goes during a turn. */
interface Pick {
  frame: number;
  from: Display;
  zoom: number;
}

/** A turn under way: its recorded shells, and the step its fold began at. */
interface Turning {
  turn: ShellTurn;
  startStep: number;
}

export class DuoShellAnimator {
  #streamId: number;
  #library: ShellLibrary;
  #options: ShellAnimatorOptions;
  #view: { width: number; height: number };
  /** The display the body shows, or turns to. */
  #display: Display;
  #hinge: HingeSpring;
  #turning: Turning | null = null;
  /** The motion's clock: when its step 0 was due, and the next step to send. */
  #origin = 0;
  #step = 0;
  #moving = false;
  #sequence = 0;
  #acked = 0;
  #ackWaitSince: number | null = null;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #last: { frame: number; key: string } | null = null;
  #stopped = false;

  constructor(options: ShellAnimatorOptions) {
    this.#streamId = options.streamId;
    this.#library = options.library;
    this.#options = options;
    this.#view = options.view;
    this.#display = options.display;
    this.#hinge = new HingeSpring(Math.min(180, Math.max(0, options.hingeAngle)));
    this.#sendRest();
  }

  /** The page's stage changed size: the shell is placed again. */
  resize(view: { width: number; height: number }): void {
    if (view.width === this.#view.width && view.height === this.#view.height) return;
    this.#view = view;
    if (!this.#moving) this.#sendRest();
  }

  get streamId(): number {
    return this.#streamId;
  }

  /**
   * The page took a new stream in place of this one's: the shells go on in the new stream, for its
   * stage, from where they are, a turn under way included. Those sent for the old stream will
   * not be acknowledged (the page drops them), so none is waited for.
   */
  moveTo(streamId: number, view: { width: number; height: number }): void {
    if (this.#stopped) return;
    this.#streamId = streamId;
    this.#view = view;
    this.#acked = this.#sequence;
    this.#ackWaitSince = null;
    if (this.#moving) this.#schedule(0);
    else this.#sendRest(true);
  }

  /** A fold began toward `degrees`: the hinge heads there now, as the host's does. */
  fold(degrees: number): void {
    if (this.#stopped) return;
    const target = Math.min(180, Math.max(0, degrees));
    const wanted = displayFor(target, this.#display);
    if (!this.#options.animate) {
      this.#turning = null;
      this.#display = wanted;
      this.#hinge = new HingeSpring(target);
      this.#moving = false;
      this.#sendRest();
      return;
    }
    if (!this.#moving) this.#begin();
    this.#hinge.target = target;
    if (wanted !== this.#display) {
      if (this.#turning) this.#endTurn();
      const turn = this.#nearestTurn(this.#display, target);
      this.#display = wanted;
      this.#turning = turn ? { turn, startStep: this.#step } : null;
    }
    this.#schedule(0);
  }

  ack(sequence: number): void {
    if (sequence > this.#acked) this.#acked = sequence;
    this.#ackWaitSince = null;
    if (this.#moving) this.#schedule(0);
  }

  /** The demo is running again after a pause: the page gets the shell as it is now. */
  resume(): void {
    if (this.#stopped) return;
    if (this.#moving) this.#schedule(0);
    else this.#sendRest(true);
  }

  stop(): void {
    this.#stopped = true;
    clearTimeout(this.#timer);
  }

  get moving(): boolean {
    return this.#moving;
  }

  #begin(): void {
    this.#moving = true;
    // The motion's first step is due one step from now, as the host's clock starts.
    this.#origin = this.#options.nowUs();
    this.#step = 1;
  }

  #nearestTurn(from: Display, target: number): ShellTurn | null {
    let best: ShellTurn | null = null;
    let bestScore = Number.POSITIVE_INFINITY;
    for (const turn of this.#library.pack.turns) {
      if (turn.from !== from || !turn.frames.length) continue;
      const score = Math.abs(turn.startHinge - this.#hinge.value) + Math.abs(turn.target - target) / 2;
      if (score < bestScore) {
        best = turn;
        bestScore = score;
      }
    }
    return best;
  }

  /** The turn's recorded shells are over: the hinge goes on from where they left it. */
  #endTurn(): void {
    const turning = this.#turning;
    this.#turning = null;
    if (!turning) return;
    const frames = turning.turn.frames;
    const last = frames.at(-1);
    if (!last) return;
    const lastHinge = this.#library.pack.frames[last.frame].hingeAngle;
    const before = frames.at(-2);
    this.#hinge.value = lastHinge;
    if (before && last.atMs > before.atMs) {
      this.#hinge.velocity = (lastHinge - this.#library.pack.frames[before.frame].hingeAngle) / ((last.atMs - before.atMs) / 1000);
    }
  }

  /** The shell for the step now: the turn's, or the table's nearest the hinge. */
  #pick(): Pick {
    const turning = this.#turning;
    if (turning) {
      const elapsedMs = (this.#step - turning.startStep - 1) * (STEP_US / 1000);
      const frames = turning.turn.frames;
      const last = frames.at(-1)!;
      if (elapsedMs <= last.atMs + 1) {
        let chosen = frames[0];
        for (const each of frames) if (each.atMs <= elapsedMs + 1) chosen = each;
        const frame = this.#library.pack.frames[chosen.frame];
        return { frame: chosen.frame, from: frame.display === turning.turn.to ? turning.turn.from : frame.display, zoom: frame.display === turning.turn.to ? chosen.zoom : 1 };
      }
      this.#endTurn();
    }
    return { frame: this.#tableFrame(this.#display, this.#hinge.value), from: this.#display, zoom: 1 };
  }

  #tableFrame(display: Display, angle: number): number {
    const table = this.#library.pack.tables[display];
    let best = table[0];
    for (const entry of table) if (Math.abs(entry.angle - angle) < Math.abs(best.angle - angle)) best = entry;
    return best.frame;
  }

  #schedule(delayMs: number): void {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.#tick(), Math.max(0, delayMs));
  }

  #tick(): void {
    if (this.#stopped || !this.#moving) return;
    const now = this.#options.nowUs();
    if (!this.#options.running()) {
      // Nobody sees it: the motion runs to its end without frames, and `resume` shows the end.
      this.#finish();
      return;
    }
    const next = this.#origin + this.#step * STEP_US;
    if (next > now + LEAD_US) {
      this.#schedule((next - LEAD_US - now) / 1000);
      return;
    }
    if (this.#sequence - this.#acked >= MAX_IN_FLIGHT) {
      this.#ackWaitSince ??= now;
      if (now - this.#ackWaitSince < ACK_STALL_US) {
        this.#schedule(STEP_US / 1000);
        return;
      }
    }
    // A page that fell far behind (a busy tab) skips steps rather than playing them late.
    const latest = Math.floor((now - this.#origin) / STEP_US);
    while (this.#step < latest - 3) {
      this.#advance();
      this.#step += 1;
    }
    this.#advance();
    const pick = this.#pick();
    const due = this.#origin + this.#step * STEP_US;
    const settled = !this.#turning && this.#hinge.settled;
    if (settled) {
      this.#moving = false;
      this.#send(pick, true, due);
      return;
    }
    this.#send(pick, false, due);
    this.#step += 1;
    this.#schedule(0);
  }

  #advance(): void {
    this.#hinge.step();
    if (this.#turning && (this.#step - this.#turning.startStep - 1) * (STEP_US / 1000) > this.#turning.turn.frames.at(-1)!.atMs + 1) {
      this.#endTurn();
    }
  }

  /** Runs the motion to its end at once. */
  #finish(): void {
    this.#turning = null;
    this.#hinge = new HingeSpring(this.#hinge.target);
    this.#moving = false;
    this.#last = null;
  }

  #sendRest(force = false): void {
    if (!this.#options.running()) {
      this.#last = null;
      return;
    }
    const pick = { frame: this.#tableFrame(this.#display, this.#hinge.value), from: this.#display, zoom: 1 };
    if (!force && this.#last?.frame === pick.frame && this.#last.key === this.#viewKey()) return;
    this.#send(pick, true, this.#options.nowUs());
  }

  #viewKey(): string {
    return `${this.#view.width}x${this.#view.height}`;
  }

  #send(pick: Pick, settled: boolean, presentationUs: number): void {
    const frame: ShellFrame = this.#library.pack.frames[pick.frame];
    // A moving shell the same as the one before goes out anyway: the page plays by time.
    const at = placement(this.#library.pack.view, this.#view, frame.display, pick.from, pick.zoom);
    this.#sequence += 1;
    this.#last = { frame: pick.frame, key: this.#viewKey() };
    this.#options.send({
      type: 'foldableModelFrame',
      streamId: this.#streamId,
      sequence: this.#sequence,
      activeDisplay: frame.display,
      previewingOpening: frame.previewingOpening,
      hingeAngle: Math.round(frame.hingeAngle * 10) / 10,
      settled,
      viewWidth: this.#view.width,
      viewHeight: this.#view.height,
      shellPng: this.#library.png(pick.frame),
      shellX: at.toX + (frame.shellX - at.fromX) * at.ratio,
      shellY: at.toY + (frame.shellY - at.fromY) * at.ratio,
      shellWidth: frame.shellWidth * at.ratio,
      shellHeight: frame.shellHeight * at.ratio,
      screen: placeMesh(frame.screen, at),
      outgoing: placeMesh(frame.outgoing, at),
      buttons: placeButtons(frame.buttons, at),
      presentationUs: Math.round(presentationUs),
    });
  }
}
