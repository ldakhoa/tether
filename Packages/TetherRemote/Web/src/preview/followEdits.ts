// Keeps the apps in this page's frames current while their source is followed (build.py watch). The
// server has the parts of the app, and says when there are others. In Live mode the apps run on the
// server instead, and nothing of this is used.
import type { AppMessage, AppPart, PageMessage } from './appScreen.ts';
import { readEditNews, setEditNews, type EditNews } from './edits.ts';

const RETRY_MS = 3000;

/** What the server says about the app: its parts by address, and how often it had to open again. */
export interface EditsAnswer extends EditNews {
  /** Another one counts versions and parts from the start again. A shared page has none. */
  server?: string;
  starts: number;
  parts: { path: string; kind: AppPart['kind']; forget: string[] }[];
}

/** One app's frame. `open` loads its page again, `send` hands it parts. */
export interface AppFrame { open(): void; send(parts: AppPart[]): void }

/** Which frame has what. */
export class EditedApps<Frame extends AppFrame> {
  private starts: number | null = null;
  private server: string | undefined;
  private parts = new Map<string, AppPart>();
  private frames = new Map<Frame, { has: Set<string>; failed: boolean }>();

  /** The parts that still have to be read before `update`. */
  missing(answer: EditsAnswer) {
    return answer.parts.filter(({ path }) => answer.server !== this.server || !this.parts.has(path));
  }

  update(answer: EditsAnswer, read: Map<string, string>) {
    const another = answer.server !== this.server;
    const opened = another || answer.starts !== this.starts;
    if (another) this.parts.clear();
    this.server = answer.server;
    this.starts = answer.starts;
    this.parts = new Map(answer.parts.map(({ path, kind, forget }) =>
      [path, this.parts.get(path) ?? { kind, forget, code: read.get(path)! }]));
    for (const [frame, state] of this.frames) {
      const behind = [...this.parts.keys()].some(path => !state.has.has(path));
      if (state.has.size && (opened || (state.failed && behind))) {
        this.frames.delete(frame);
        frame.open();
      } else {
        this.send(frame);
      }
    }
  }

  /** A frame has loaded its page, which has no app yet. */
  waiting(frame: Frame) {
    this.frames.set(frame, { has: new Set(), failed: false });
    this.send(frame);
  }

  failed(frame: Frame) {
    const state = this.frames.get(frame);
    if (state) state.failed = true;
  }

  /** A frame that is not on the page any more. */
  forget(isGone: (frame: Frame) => boolean) {
    for (const frame of this.frames.keys()) if (isGone(frame)) this.frames.delete(frame);
  }

  private send(frame: Frame) {
    const state = this.frames.get(frame)!;
    const parts = [...this.parts].filter(([path]) => !state.has.has(path));
    if (!parts.length) return;
    for (const [path] of parts) state.has.add(path);
    frame.send(parts.map(([, part]) => part));
  }
}

class Frame implements AppFrame {
  readonly element: HTMLIFrameElement;
  constructor(element: HTMLIFrameElement) { this.element = element; }
  open() {
    // Nobody asks the app that was there for what the edit has changed (swiftui/hosted.js).
    this.element.dispatchEvent(new Event('reopen'));
    this.element.src = this.element.src;
  }
  send(parts: AppPart[]) {
    this.element.contentWindow?.postMessage({ type: 'tether:load', parts } satisfies PageMessage, '*');
  }
}

function readAnswer(value: unknown): EditsAnswer | null {
  const answer = value as EditsAnswer;
  return readEditNews(value) && typeof answer.starts === 'number' && Array.isArray(answer.parts) ? answer : null;
}

/** Follows the edits for as long as the page is open. `log` hears of each one after the first. */
export function followEdits(log: (news: EditNews) => void) {
  const apps = new EditedApps<Frame>();
  const frames = new WeakMap<HTMLIFrameElement, Frame>();
  const stop = new AbortController();

  function frameOf(sender: MessageEventSource | null) {
    const element = [...document.querySelectorAll('iframe')].find(item => item.contentWindow === sender);
    if (!element) return null;
    if (!frames.has(element)) frames.set(element, new Frame(element));
    return frames.get(element)!;
  }

  window.addEventListener('message', ({ source, data }: MessageEvent<AppMessage>) => {
    const frame = data?.type === 'tether:waiting' || (data?.type === 'tether:app' && data.failed) ? frameOf(source) : null;
    if (!frame) return;
    apps.forget(item => !item.element.isConnected);
    if (data.type === 'tether:waiting') apps.waiting(frame);
    else apps.failed(frame);
  }, { signal: stop.signal });

  async function get(path: string) {
    const response = await fetch(path, { cache: 'no-store', signal: stop.signal });
    if (!response.ok) throw new Error('HTTP ' + response.status);
    return response;
  }

  async function run() {
    let version = 0, server: string | undefined;
    while (!stop.signal.aborted) {
      try {
        const known = version + (server ? '&server=' + server : '');
        const answer = readAnswer(await (await get('/edits?after=' + known)).json());
        if (!answer) throw new Error('Unexpected answer.');
        if (answer.version === version && answer.server === server) continue;
        const read = new Map<string, string>();
        await Promise.all(apps.missing(answer).map(async ({ path }) => { read.set(path, await (await get(path)).text()); }));
        apps.update(answer, read);
        setEditNews(answer);
        if (version) log(answer);
        ({ version, server } = answer);
      } catch {
        if (stop.signal.aborted) return;
        // The server may be gone, or a newer edit has already replaced this one.
        await new Promise(done => setTimeout(done, RETRY_MS));
      }
    }
  }

  void run();
  return () => stop.abort();
}
