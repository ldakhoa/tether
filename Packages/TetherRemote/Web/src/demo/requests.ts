// Made-up requests for the card that says what a device needs its person for, answering
// `device_requests` in the shapes a Mac does. They are there only when the address asks:
// `?request=<state>`.

import { IPHONE_ID, SELECTED_DEVICE_ID } from './identity.ts';
import { refused, said } from './memory.ts';
import { json, type ToolOutput } from './network.ts';

/**
 * `passcode`: the iPhone asks for its passcode; with `saved` one is kept on the Mac, with
 * `not_allowed` this browser may not use it yet, with `touch_id` it is behind Touch ID, with `failure`
 * none is right, and with `agent` an agent waits for it. `unlock`: the iPhone is locked. `turn`: an agent's turn for the person. `other`: the
 * passcode, on a device that is not shown. `several`: the passcode, then the agent's turn.
 */
export const REQUEST_DEMOS = ['passcode', 'saved', 'not_allowed', 'touch_id', 'failure', 'agent', 'unlock', 'turn', 'other', 'several'] as const;
export type RequestDemo = typeof REQUEST_DEMOS[number];

export const REQUESTS_TOOL = { name: 'device_requests', title: 'What devices need you for' };

/** How long a `wait` holds, and how long the device takes to try a passcode. */
const WAIT_MS = 25_000;
const ENTER_MS = 900;

interface Request {
  id: string;
  device: string | null;
  device_name: string | null;
  kind: string;
  title: string;
  message: string;
  asked_by: string | null;
  waiting: boolean;
  passcode: null | { can_remember: boolean; saved: 'none' | 'available' | 'not_allowed' | 'touch_id' };
  working: boolean;
}

export class DemoRequests {
  #requests: Request[] = [];
  #revision = 1;
  #fails: boolean;
  /** Ends the `wait` that holds now. */
  #release: (() => void) | null = null;
  /** Called when the list changes, for the prompt on the iPhone's screen. */
  onChange: () => void = () => {};

  constructor(demo: RequestDemo) {
    this.#fails = demo === 'failure';
    const agent = demo === 'agent';
    const iPhone = { device: IPHONE_ID, device_name: 'iPhone 17', working: false };
    if (demo === 'unlock') {
      this.#requests.push({
        ...iPhone, id: 'unlock', kind: 'unlock', title: 'iPhone is locked', message: 'Unlock it to go on.',
        asked_by: 'Claude Code', waiting: true, passcode: null,
      });
    } else if (demo !== 'turn') {
      this.#requests.push({
        ...iPhone, id: 'passcode', kind: 'passcode', title: 'Passcode needed',
        message: 'The device shows “Enter iPhone Passcode for ‘Lakeside’”.',
        asked_by: agent ? 'Claude Code' : null, waiting: agent,
        passcode: {
          can_remember: demo !== 'touch_id',
          saved: demo === 'saved' ? 'available' : demo === 'not_allowed' || demo === 'touch_id' ? demo : 'none',
        },
      });
    }
    if (demo === 'turn' || demo === 'several') {
      this.#requests.push({
        ...iPhone, id: 'turn', kind: 'turn', title: 'Your turn', message: 'Sign in to Lakeside with your own account.',
        asked_by: 'Claude Code', waiting: true, passcode: null,
      });
    }
  }

  /** Whether the iPhone's screen shows its passcode prompt. */
  get prompts(): boolean { return this.#requests.some((request) => request.kind === 'passcode'); }

  call(args: Record<string, unknown>): ToolOutput | Promise<ToolOutput> {
    if (args.action === 'wait') return args.seen === String(this.#revision) ? this.#hold() : this.#list();
    const request = this.#requests.find((entry) => entry.id === args.id);
    if (!request) return refused('This request is no longer open.');
    switch (args.action) {
      case 'answer':
        this.remove(request.id);
        return this.#list();
      case 'enter':
        if (typeof args.code !== 'string' || args.code.length < 1 || args.code.length > 64) return refused('A passcode has 1 to 64 characters.');
        // Any passcode is the right one, except zeros.
        return this.#enter(request, !this.#fails && !/^0+$/.test(args.code));
      case 'saved':
        return this.#enter(request, true);
      default:
        return refused('There is no such action.');
    }
  }

  remove(id: string): void {
    this.#requests = this.#requests.filter((request) => request.id !== id);
    this.#changed();
  }

  #enter(request: Request, right: boolean): Promise<ToolOutput> {
    request.working = true;
    this.#changed();
    return new Promise((resolve) => {
      setTimeout(() => {
        request.working = false;
        if (right) this.remove(request.id);
        else this.#changed();
        resolve(right ? this.#list('accepted') : refused('The device did not accept that passcode.'));
      }, ENTER_MS);
    });
  }

  #hold(): Promise<ToolOutput> {
    this.#release?.();
    return new Promise((resolve) => {
      const end = () => {
        clearTimeout(timer);
        if (this.#release === end) this.#release = null;
        resolve(this.#list());
      };
      const timer = setTimeout(end, WAIT_MS);
      this.#release = end;
    });
  }

  #changed(): void {
    this.#revision += 1;
    this.#release?.();
    this.onChange();
  }

  #list(result?: string): ToolOutput {
    return said(json({ revision: String(this.#revision), requests: this.#requests, ...(result ? { result } : {}) }));
  }
}

/** The device the demo opens on for a request. */
export function deviceForRequest(demo: RequestDemo): string {
  return demo === 'other' ? SELECTED_DEVICE_ID : IPHONE_ID;
}
