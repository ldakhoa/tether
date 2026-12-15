// The agent at work in the demo: a script that books Lakeside on the iPhone over and over, through
// the same taps a visitor makes, and reports each call the way Tether's MCP server reports an
// agent's calls (the real tool names and the summaries Tether's core writes for them).
//
// One round, about 18 seconds: read the screen, tap Reserve, wait for the booking, take a
// screenshot, open the trip, look at it, tap Done, rest. From any other screen it first finds its
// way back to the listing (Back from House rules and Check in, the stay row on Stays, Try again on
// the offline screen, the test account on the sign-in form). Input from the visitor pauses it (the
// host calls `pause`), and it stops while the demo is not running (hidden, or stopped by the
// landing page).

import type { ActivityOutcome, AgentActivity } from '../lib/agents.ts';
import type { DemoDevice, DemoHost } from './host.ts';
import { TEST_EMAIL, TEST_PASSWORD, placeOf } from './lakeside.ts';
import { FLOW, TEXTS, type PlaceName, type ScreenName } from './screens.ts';

export type Activity = AgentActivity;

/** How long the agent waits before its first call, so the first picture is the still listing. */
export const FIRST_CALL_MS = 2_500;
/** How long `wait_for` waits before giving up, as an agent would ask. */
const WAIT_LIMIT_MS = 10_000;

/** Thrown inside a round when the agent is paused or stopped. */
class Stopped extends Error {}

/** The summary Tether's core writes for an element query by label: `"Reserve"`. */
function quoted(text: string, limit = 40): string {
  const flat = text.replace(/\n/g, ' ').replace(/"/g, '\\"');
  return flat.length > limit ? `"${flat.slice(0, limit)}…"` : `"${flat}"`;
}

export class AgentLoop {
  readonly enabled: boolean;
  #host: DemoHost;
  #publish: (activity: Activity | null) => void;
  #generation = 0;
  #running = true;
  #pausedUntil = 0;
  #resumeTimer: ReturnType<typeof setTimeout> | undefined;
  #active = false;
  #nextId = 1;
  #current: Activity | null = null;
  #wakers = new Set<() => void>();

  constructor(host: DemoHost, publish: (activity: Activity | null) => void, enabled: boolean) {
    this.#host = host;
    this.#publish = publish;
    this.enabled = enabled;
    if (enabled) this.#schedule(FIRST_CALL_MS);
  }

  /** Whether the agent is acting on the iPhone now, for the MCP pill. */
  get driving(): boolean {
    return this.#active;
  }

  /** The visitor took over: the agent stops what it is doing and keeps away for `ms`. */
  pause(ms: number): void {
    if (!this.enabled) return;
    this.#pausedUntil = Math.max(this.#pausedUntil, Date.now() + ms);
    this.#stop();
    this.#schedule(this.#pausedUntil - Date.now());
  }

  /** The visitor explicitly selected the agent chapter after using the devices. */
  resume(): void {
    if (!this.enabled || this.#active) return;
    this.#pausedUntil = 0;
    if (this.#running) this.#schedule(400);
  }

  /** Whether the agent is waiting for the visitor to leave the device alone. */
  get paused(): boolean {
    return Date.now() < this.#pausedUntil;
  }

  setRunning(running: boolean): void {
    if (running === this.#running) return;
    this.#running = running;
    if (!this.enabled) return;
    if (running) this.#schedule(Math.max(1_000, this.#pausedUntil - Date.now()));
    else this.#stop();
  }

  /** A device changed screens: a `wait_for` may be over. */
  screenChanged(_device: DemoDevice): void {
    for (const wake of [...this.#wakers]) wake();
  }

  /** Stops for good, as when the page goes away. */
  dispose(): void {
    this.#running = false;
    this.#stop();
  }

  #schedule(ms: number): void {
    clearTimeout(this.#resumeTimer);
    this.#resumeTimer = setTimeout(() => this.#start(), Math.max(0, ms));
  }

  #start(): void {
    if (!this.#running || this.paused || this.#active) return;
    const generation = ++this.#generation;
    this.#active = true;
    this.#publish(null);
    void this.#loop(generation);
  }

  #stop(): void {
    clearTimeout(this.#resumeTimer);
    this.#generation += 1;
    for (const wake of [...this.#wakers]) wake();
    const current = this.#current;
    if (current) {
      // A call in flight ends as it would for an agent that gave up on it.
      this.#finish(current, current.tool === 'wait_for' ? 'failed' : 'succeeded',
        current.tool === 'wait_for' ? 'The agent stopped waiting.' : undefined);
    }
    if (this.#active) {
      this.#active = false;
      this.#publish(null);
    }
  }

  async #loop(generation: number): Promise<void> {
    try {
      for (;;) await this.#round(generation);
    } catch (error) {
      if (!(error instanceof Stopped)) console.warn(error);
    }
  }

  #check(generation: number): void {
    if (generation !== this.#generation) throw new Stopped();
  }

  #sleep(generation: number, ms: number): Promise<void> {
    return new Promise((resolve, reject) => {
      const done = () => {
        clearTimeout(timer);
        this.#wakers.delete(stop);
        if (generation === this.#generation) resolve();
        else reject(new Stopped());
      };
      const stop = () => { if (generation !== this.#generation) done(); };
      const timer = setTimeout(done, ms);
      this.#wakers.add(stop);
    });
  }

  get #device(): DemoDevice {
    return this.#host.iphone;
  }

  /** The iPhone's screen now (a method, so that each read sees the latest). */
  #screen(): ScreenName {
    return this.#device.app.state.screen;
  }

  #begin(tool: string, summary: string): Activity {
    const activity: Activity = {
      id: `demo-${this.#nextId++}`,
      tool,
      summary,
      deviceId: this.#device.spec.id,
      startedAtMs: Date.now(),
      outcome: 'running',
      byThisClient: false,
    };
    this.#current = activity;
    this.#publish(activity);
    return activity;
  }

  #finish(activity: Activity, outcome: ActivityOutcome, message?: string): void {
    if (this.#current?.id === activity.id) this.#current = null;
    const finished: Activity = { ...activity, outcome, finishedAtMs: Date.now() };
    if (message) finished.message = message;
    this.#publish(finished);
  }

  /** A call that takes `ms` and does `act` halfway through. */
  async #call(generation: number, tool: string, summary: string, ms: number, act?: () => void): Promise<void> {
    this.#check(generation);
    const activity = this.#begin(tool, summary);
    await this.#sleep(generation, ms / 2);
    act?.();
    await this.#sleep(generation, ms / 2);
    this.#finish(activity, 'succeeded');
  }

  /** Taps the middle of a control of the current screen, through the device's own tap path. */
  async #tap(generation: number, place: PlaceName): Promise<void> {
    const screen = this.#screen();
    const control = FLOW[screen].controls.find((entry) => entry.place === place);
    const device = this.#device;
    const box = control && placeOf(device.layout(), device.app.state, place);
    if (!control || !box) throw new Stopped();
    await this.#call(generation, 'tap', `Tap ${quoted(control.label)}`, 300, () => {
      if (this.#screen() === screen) device.tapAt(box[0] + box[2] / 2, box[1] + box[3] / 2);
    });
  }

  /** Waits for a screen, as `wait_for` waits for an element with that label. */
  async #waitFor(generation: number, label: string, screens: readonly ScreenName[]): Promise<boolean> {
    this.#check(generation);
    const activity = this.#begin('wait_for', `Wait for ${quoted(label)}`);
    const started = Date.now();
    await this.#sleep(generation, 150);
    while (!screens.includes(this.#screen())) {
      if (Date.now() - started > WAIT_LIMIT_MS) {
        this.#finish(activity, 'failed', `Nothing labelled ${quoted(label, 120)} appeared within 10 seconds.`);
        return false;
      }
      await this.#sleep(generation, 250);
    }
    this.#finish(activity, 'succeeded');
    return true;
  }

  /** `type_text` into the focused field, clearing it first when asked. */
  async #type(generation: number, text: string, clear: boolean): Promise<void> {
    const count = text.length;
    const summary = `${clear ? 'Clear and type' : 'Type'} ${count} character${count === 1 ? '' : 's'}`;
    await this.#call(generation, 'type_text', summary, 500, () => {
      const app = this.#device.app;
      // Command-Delete empties the field, as select-all and delete would.
      if (clear) app.key(0x2a, 8);
      app.type(text);
    });
  }

  async #round(generation: number): Promise<void> {
    await this.#call(generation, 'describe_ui', 'Read UI tree', 400);
    await this.#sleep(generation, 1_200);
    switch (this.#screen()) {
      case 'listing':
        await this.#tap(generation, 'reserve');
        if (!await this.#waitFor(generation, TEXTS.outcomeTitle.label, ['booked', 'offline'])) return;
        await this.#sleep(generation, 900);
        if (this.#screen() !== 'booked') return;
        await this.#call(generation, 'screenshot', 'Take screenshot', 350);
        await this.#sleep(generation, 1_500);
        await this.#tap(generation, 'viewTrip');
        await this.#waitFor(generation, TEXTS.tripTitle.label, ['trip']);
        await this.#sleep(generation, 3_000);
        if (this.#screen() === 'trip') await this.#tap(generation, 'done');
        await this.#sleep(generation, 5_000);
        return;
      case 'reserving':
        await this.#waitFor(generation, TEXTS.outcomeTitle.label, ['booked', 'offline']);
        return;
      case 'booked':
        await this.#tap(generation, 'viewTrip');
        await this.#sleep(generation, 2_000);
        return;
      case 'trip':
        await this.#tap(generation, 'done');
        await this.#sleep(generation, 2_000);
        return;
      case 'offline':
        await this.#sleep(generation, 1_500);
        await this.#tap(generation, 'tryAgain');
        return;
      case 'rules':
      case 'checkin':
        await this.#tap(generation, 'back');
        await this.#sleep(generation, 1_500);
        return;
      case 'stays':
        await this.#tap(generation, 'stay');
        await this.#sleep(generation, 1_500);
        return;
      case 'signin': {
        const app = this.#device.app;
        if (app.state.email !== TEST_EMAIL) {
          await this.#tap(generation, 'email');
          await this.#type(generation, TEST_EMAIL, app.state.email !== '');
        }
        if (app.state.password !== TEST_PASSWORD) {
          await this.#tap(generation, 'password');
          await this.#type(generation, TEST_PASSWORD, app.state.password !== '');
        }
        await this.#sleep(generation, 600);
        await this.#tap(generation, 'signIn');
        await this.#waitFor(generation, TEXTS.listingTitle.label, ['listing']);
        return;
      }
      case 'signing-in':
        await this.#waitFor(generation, TEXTS.listingTitle.label, ['listing']);
        return;
    }
  }
}
