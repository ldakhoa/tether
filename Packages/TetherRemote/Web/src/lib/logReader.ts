import { errorMessage, type CallTool } from '../types.ts';
import { LiveStore } from './liveStore.ts';
import { LOG_LIMIT, LOG_POLL_MS, parseLogs, type LogEntry } from './tools.ts';

interface LogState {
  lines: LogEntry[];
  status: string;
  busy: boolean;
}

export class LogReader extends LiveStore<LogState> {
  #call: CallTool;
  #level: string;
  #seconds: number;
  #process: string | null;
  #generation = 0;
  #active = false;

  constructor(call: CallTool, level: string, seconds: number, process: string | null) {
    super({ lines: [], status: '', busy: false });
    this.#call = call;
    this.#level = level;
    this.#seconds = seconds;
    this.#process = process;
  }

  watch(page: Pick<Document, 'visibilityState' | 'addEventListener' | 'removeEventListener'>, follow: boolean) {
    let timer: ReturnType<typeof setInterval> | undefined;
    const pause = () => {
      clearInterval(timer);
      this.#active = false;
      this.#generation++;
      const state = this.getSnapshot();
      if (state.busy) this.set({ ...state, busy: false });
    };
    const sync = () => {
      pause();
      if (page.visibilityState !== 'visible') return;
      this.#active = true;
      const { lines, status } = this.getSnapshot();
      if (follow || (!lines.length && !status)) void this.refresh();
      if (follow) timer = setInterval(() => void this.refresh(), LOG_POLL_MS);
    };
    sync();
    page.addEventListener('visibilitychange', sync);
    return () => {
      page.removeEventListener('visibilitychange', sync);
      pause();
    };
  }

  async refresh(): Promise<void> {
    const state = this.getSnapshot();
    if (state.busy || !this.#active) return;
    const generation = this.#generation;
    this.set({ ...state, busy: true });
    try {
      const reply = await this.#call('read_logs', {
        level: this.#level, last_seconds: this.#seconds, limit: LOG_LIMIT,
        ...(this.#process ? { process: this.#process } : {}),
      });
      if (generation !== this.#generation) return;
      const parsed = parseLogs(reply);
      const lines = this.#process ? parsed.filter((line) => line.process === this.#process
        || (line.note && /^… (?:Showing the newest|\d+ older lines left out)/.test(line.text))) : parsed;
      const status = lines.length ? '' : `No log lines in the last ${Math.round(this.#seconds / 60)} min.`;
      this.set({ lines, status, busy: false });
    } catch (error) {
      if (generation === this.#generation) this.set({ lines: [], status: errorMessage(error), busy: false });
    }
  }
}
