import type { Connection } from './connection.ts';
import { rotations, upright, viewport, type CaptureScreen, type FlowInput } from './flowCapture.ts';
import { callToolMessage, parseJSON } from './tools.ts';
import type { Rect } from '../types.ts';

interface Layout {
  keyboard: Rect | null;
  action: Rect | null;
}

export type KeyboardStatus = 'checking' | 'unavailable' | 'ready' | 'visible' | 'confirming';

function rectangle(values: unknown, area: Rect | null): Rect | null {
  if (values === null) return null;
  if (!area || !Array.isArray(values) || values.length !== 4 || !values.every(Number.isFinite)) throw new Error();
  const [left, top, width, height] = values;
  if (width <= 0 || height <= 0 || left < area.x || top < area.y || left + width > area.x + area.width
    || top + height > area.y + area.height || (width === area.width && height === area.height)) throw new Error();
  return { x: left, y: top, width, height };
}

export async function readKeyboard(connection: Pick<Connection, 'request'>, screen: CaptureScreen): Promise<Layout> {
  const result = await connection.request(requestId => callToolMessage(requestId, screen.deviceId, 'describe_ui', {
    keyboard_only: true, format: 'json',
  }));
  if (result.type !== 'tool' || result.isError || result.truncated || result.text.length > 512) throw new Error();
  const report = parseJSON<Record<string, unknown>>(result, 'keyboard bounds');
  if (!report || Object.keys(report).length !== 4 || report.orientation !== rotations[screen.orientation]
    || !Array.isArray(report.screen) || report.screen.length !== 2
    || !report.screen.every(value => Number.isFinite(value) && value > 0 && value <= 32768)) throw new Error();
  const [width, height] = report.screen;
  const [shownWidth, shownHeight] = viewport(screen);
  if (!(shownWidth > 0 && shownHeight > 0 && Math.abs(width / height * shownHeight / shownWidth - 1) < 0.01)) throw new Error();
  const keyboard = rectangle(report.keyboard, { x: 0, y: 0, width, height });
  const action = rectangle(report.action, keyboard);
  const scale = (bounds: Rect | null) => bounds && ({
    x: bounds.x / width, y: bounds.y / height, width: bounds.width / width, height: bounds.height / height,
  });
  return { keyboard: scale(keyboard), action: scale(action) };
}

function inside(bounds: Rect | null, [horizontal, vertical]: readonly number[]) {
  return bounds && horizontal >= bounds.x && horizontal < bounds.x + bounds.width
    && vertical >= bounds.y && vertical < bounds.y + bounds.height;
}

export class FlowKeyboard {
  #layout?: Layout;
  #gesture?: 'pass' | 'key' | 'submit' | 'skip';
  #started = 0;
  #finger = -1;
  #timer?: ReturnType<typeof setTimeout>;
  #revision = 0;
  #stopped = false;
  #reading = false;
  #confirming = false;
  #queued?: () => void;
  #screen: CaptureScreen;
  #read: () => Promise<Layout>;
  #status: (state: KeyboardStatus) => void;
  #finish: (confirmed: boolean) => void;

  constructor(screen: CaptureScreen, read: () => Promise<Layout>, status: (state: KeyboardStatus) => void,
              finish: (confirmed: boolean) => void) {
    this.#screen = screen;
    this.#read = read;
    this.#status = status;
    this.#finish = finish;
    this.#check(0);
  }

  #cancel() {
    clearTimeout(this.#timer);
    this.#queued = undefined;
    this.#revision++;
  }

  stop() {
    this.#stopped = true;
    this.#layout = undefined;
    this.#cancel();
  }

  retry() {
    if (!this.#stopped && !this.#gesture && !this.#reading) this.#check(0);
  }

  #check(delay: number, confirm = false, keepKeys = false) {
    this.#cancel();
    this.#confirming = confirm;
    const revision = this.#revision;
    if (!keepKeys) {
      this.#layout = undefined;
      this.#status(confirm ? 'confirming' : 'checking');
    }
    const run = async () => {
      this.#reading = true;
      try {
        const layout = await this.#read();
        if (revision !== this.#revision) return;
        this.#confirming = false;
        this.#layout = layout;
        this.#timer = setTimeout(() => this.#check(0), 8000);
        this.#status(layout.keyboard ? 'visible' : 'ready');
        if (confirm) this.#finish(!layout.keyboard);
      } catch {
        if (revision !== this.#revision) return;
        this.#confirming = false;
        this.#layout = undefined;
        this.#status('unavailable');
        if (confirm) this.#finish(false);
      } finally {
        this.#reading = false;
        const queued = this.#queued;
        this.#queued = undefined;
        queued?.();
      }
    };
    this.#timer = setTimeout(() => {
      if (this.#reading) this.#queued = run;
      else void run();
    }, delay);
  }

  filter(input: FlowInput, now: number): FlowInput | null {
    const screen = this.#screen;
    if (this.#stopped || ('deviceId' in input ? input.deviceId !== screen.deviceId
      : input.streamId !== screen.streamId || input.displayRevision !== screen.displayRevision)) return null;
    if (this.#confirming && ('action' in input || input.touches.some(contact => contact.phase === 'began'))) {
      this.#confirming = false;
      this.#cancel();
      this.#finish(false);
    }
    if ('action' in input) {
      this.#gesture = undefined;
      const typing = input.action === 'private';
      this.#check(typing ? 750 : 300, false, typing && !!this.#layout?.keyboard);
      return input;
    }
    const touch = input.touches[0];
    if (!touch) return null;
    const point = upright(touch, screen.orientation);
    const layout = this.#layout;
    const onKeyboard = layout && input.touches.some(contact => inside(layout.keyboard, upright(contact, screen.orientation)));
    if (input.touches.some(contact => contact.phase === 'began')) {
      this.#cancel();
      this.#started = now;
      this.#finger = touch.finger;
      if (!layout || this.#gesture || input.touches.some(contact => contact.phase !== 'began')) this.#gesture = 'skip';
      else if (input.touches.length === 1 && inside(layout.action, point)) this.#gesture = 'submit';
      else if (onKeyboard) this.#gesture = input.touches.length === 1 ? 'key' : 'skip';
      else this.#gesture = 'pass';
    }
    if (this.#gesture === 'pass' && onKeyboard) this.#gesture = 'skip';
    if ((this.#gesture === 'key' || this.#gesture === 'submit') && (touch.finger !== this.#finger
      || input.touches.length !== 1 || touch.phase === 'cancelled')) this.#gesture = 'skip';
    if (this.#gesture === 'submit' && (!inside(layout?.action ?? null, point)
      || now < this.#started || now - this.#started >= 500)) this.#gesture = 'skip';
    const gesture = this.#gesture;
    if (gesture && input.touches.some(contact => contact.phase === 'ended' || contact.phase === 'cancelled')) {
      this.#gesture = undefined;
      const submit = gesture === 'submit';
      this.#check(gesture === 'key' ? 750 : submit ? 450 : 300, submit, gesture === 'key');
      if (gesture === 'skip') return { deviceId: screen.deviceId, action: 'unclassified' };
      if (gesture === 'key') return { deviceId: screen.deviceId, action: 'private' };
    }
    return gesture === 'pass' ? input : null;
  }
}
