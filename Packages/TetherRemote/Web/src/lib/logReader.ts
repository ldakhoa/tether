import { errorMessage, type CallTool, type RemoteResult } from '../types.ts';
import { LiveStore } from './liveStore.ts';
import { LOG_LIMIT, LOG_POLL_MS, parseJSON, parseLogs, type LogEntry } from './tools.ts';

function structuredLogs(reply: RemoteResult): LogEntry[] {
  const result = parseJSON(reply, 'log');
  const invalid = new Error('Tether sent log entries the page cannot read.');
  if (!Array.isArray(result?.entries) || !Number.isSafeInteger(result.omitted) || result.omitted < 0
    || typeof result.at_limit !== 'boolean') throw invalid;
  const lines: LogEntry[] = [];
  if (result.omitted) lines.push({ note: true, text: `… ${result.omitted} older lines left out. Narrow the time window to see more.` });
  else if (result.at_limit) lines.push({ note: true, text: `… Showing the newest ${result.entries.length} lines; older ones may exist.` });
  for (const record of result.entries) {
    if (!record || typeof record !== 'object') throw invalid;
    const { time, level, process, pid, subsystem, category, message } = record;
    if (typeof time !== 'string' || typeof level !== 'string' || typeof process !== 'string' || typeof message !== 'string'
      || !(pid === null || Number.isSafeInteger(pid)) || !(subsystem === null || typeof subsystem === 'string')
      || !(category === null || typeof category === 'string')) throw invalid;
    const label = [subsystem, category].filter(Boolean).join('/');
    const text = `${time} ${level} ${process}${pid === null ? '' : `[${pid}]`}${label ? ` (${label})` : ''} ${message}`;
    lines.push({ time, level, process, pid: pid ?? undefined, source: { subsystem, category }, subsystem: label || undefined, message, text });
  }
  return lines;
}

interface LogState {
  lines: LogEntry[];
  status: string;
  busy: boolean;
}

export function logWatchMode(options: {
  hold: number | 'direct' | null; available: boolean; buildProcess: boolean; visible: boolean; follow: boolean;
}) {
  if (!options.available || options.hold === null) return 'off';
  if (typeof options.hold === 'number' && options.buildProcess && options.follow) return 'session';
  return options.visible ? 'panel' : 'off';
}

export function buildLogWindow(previous: LogEntry[], current: LogEntry[], seconds: number, now = Date.now()): LogEntry[] {
  const active = new Set(current.map(line => line.pid));
  const notes = current.filter(line => line.note);
  const cutoff = now - seconds * 1000;
  const earlier = previous.filter((line): line is Extract<LogEntry, { time: string }> => {
    if (line.note || !line.source || !line.pid || active.has(line.pid)) return false;
    const time = Date.parse(line.time);
    return time >= cutoff && time <= now;
  });
  if (!earlier.length) return current;
  const entries = earlier.concat(current.filter(line => !line.note));
  entries.sort((left, right) => Date.parse(left.time) - Date.parse(right.time));
  let remaining = 512 * 1024;
  let start = entries.length;
  while (start > 0 && entries.length - start < LOG_LIMIT) {
    remaining -= entries[start - 1].text.length;
    if (remaining < 0) break;
    start--;
  }
  if (start && !notes.length) notes.push({ note: true, text: '… Older lines left out of this session.' });
  return [...notes, ...entries.slice(start)];
}

export class LogReader extends LiveStore<LogState> {
  #call: CallTool;
  #level: string;
  #seconds: number;
  #process: string | null;
  #generation = 0;
  #active = false;
  #structured: boolean;
  #session: boolean;

  constructor(call: CallTool, level: string, seconds: number, process: string | null, structured: boolean | 'session' = false) {
    super({ lines: [], status: '', busy: false });
    this.#call = call;
    this.#level = level;
    this.#seconds = seconds;
    this.#process = process;
    this.#structured = Boolean(structured);
    this.#session = structured === 'session' && Boolean(process);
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
      const args = {
        level: this.#level, last_seconds: this.#seconds, limit: LOG_LIMIT,
        ...(this.#process ? { process: this.#process } : {}),
      };
      let reply: RemoteResult;
      try {
        reply = await this.#call('read_logs', this.#structured ? { ...args, format: 'json' } : args);
        if (this.#structured && reply.type === 'tool' && reply.isError) throw new Error(reply.text);
      } catch (error) {
        if (generation !== this.#generation) return;
        if (!this.#structured || !(error instanceof Error) || !error.message.includes('read_logs: a browser cannot pass "format".')) throw error;
        this.#structured = false;
        reply = await this.#call('read_logs', args);
      }
      if (generation !== this.#generation) return;
      const parsed = this.#structured && reply.type === 'tool' && reply.text.trimStart().startsWith('{')
        ? structuredLogs(reply) : parseLogs(reply);
      const matches = this.#process ? parsed.filter((line) => line.process === this.#process
        || (line.note && /^… (?:Showing the newest|\d+ older lines left out)/.test(line.text))) : parsed;
      const lines = this.#session && this.#structured ? buildLogWindow(state.lines, matches, this.#seconds) : matches;
      const status = lines.length ? '' : `No log lines in the last ${Math.round(this.#seconds / 60)} min.`;
      this.set({ lines, status, busy: false });
    } catch (error) {
      if (generation === this.#generation) this.set({ lines: [], status: errorMessage(error), busy: false });
    }
  }
}
