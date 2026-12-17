import { errorMessage, RemoteRequestError, type CallTool, type RemoteResult } from '../types.ts';
import { LiveStore } from './liveStore.ts';
import { LOG_LIMIT, LOG_POLL_MS, parseJSON, parseLogs, type LogEntry } from './tools.ts';

function structuredLogs(reply: RemoteResult, lifecycle = false) {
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
    if (lifecycle && record.event !== undefined) {
      const event = record.event;
      if ((event !== 'running' && event !== 'started' && event !== 'exited') || !pid || pid < 1 || !Number.isFinite(Date.parse(time))) throw invalid;
      const title = `App ${event}`;
      lines.push({ time, level, process, pid, event, subsystem: undefined, message: title, text: `${time} ${title} · ${process} · PID ${pid}` });
      continue;
    }
    const label = [subsystem, category].filter(Boolean).join('/');
    const text = `${time} ${level} ${process}${pid === null ? '' : `[${pid}]`}${label ? ` (${label})` : ''} ${message}`;
    lines.push({ time, level, process, pid: pid ?? undefined, source: { subsystem, category }, subsystem: label || undefined, message, text });
  }
  return { lines, ended: result.ended, hostTime: Number.isSafeInteger(result.host_ms) ? result.host_ms : undefined };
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
  return boundedWindow([...earlier, ...current], notes);
}

function boundedWindow(lines: LogEntry[], notes: LogEntry[]) {
  const entries = lines.filter(line => !line.note);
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

function mergeStream(previous: LogEntry[], incoming: LogEntry[], seconds: number, overlap: boolean, now: number) {
  const retained = previous.filter(line => {
    if (line.note) return false;
    const age = now - Date.parse(line.time);
    return age >= 0 && age <= seconds * 1000;
  });
  const counts = new Map<string, number>();
  if (overlap) for (const line of retained) counts.set(line.text, (counts.get(line.text) ?? 0) + 1);
  for (const line of incoming) {
    if (line.note) continue;
    const count = counts.get(line.text) ?? 0;
    if (count) counts.set(line.text, count - 1);
    else retained.push(line);
  }
  const note = incoming.find(line => line.note) ?? previous.find(line => line.note);
  return boundedWindow(retained, note && retained.length ? [note] : []);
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
  #live: boolean;
  #bundleID: string | null;
  #clockOffset = 0;
  #retryHistory?: ReturnType<typeof setTimeout>;
  #interruptStream?: () => void;
  #restart?: () => void;

  constructor(call: CallTool, level: string, seconds: number, process: string | null, structured: boolean | 'session' | 'live' = false,
    bundleID: string | null = null) {
    super({ lines: [], status: '', busy: false });
    this.#call = call;
    this.#level = level;
    this.#seconds = seconds;
    this.#process = process;
    this.#structured = Boolean(structured);
    this.#session = typeof structured === 'string' && Boolean(process);
    this.#live = this.#session && structured === 'live';
    this.#bundleID = bundleID && /^[a-zA-Z0-9._-]{1,255}$/.test(bundleID) ? bundleID : null;
  }

  watch(page: Pick<Document, 'visibilityState' | 'addEventListener' | 'removeEventListener'>, follow: boolean) {
    let timer: ReturnType<typeof setInterval> | undefined;
    let retryStream: ReturnType<typeof setTimeout> | undefined;
    let stopStream: (() => void) | undefined;
    const pause = () => {
      clearInterval(timer);
      clearTimeout(retryStream);
      retryStream = undefined;
      clearTimeout(this.#retryHistory);
      this.#interruptStream = undefined;
      this.#restart = undefined;
      this.#active = false;
      this.#generation++;
      stopStream?.();
      stopStream = undefined;
      const state = this.getSnapshot();
      if (state.busy) this.set({ ...state, busy: false });
    };
    const sync = () => {
      pause();
      if (page.visibilityState !== 'visible') return;
      this.#active = true;
      const { lines, status } = this.getSnapshot();
      if (follow || (!lines.length && !status)) void this.refresh();
      if (!follow) return;
      const poll = () => { timer = setInterval(() => void this.refresh(), LOG_POLL_MS); };
      if (!this.#live || !globalThis.crypto?.randomUUID) return poll();
      const args = { process: this.#process, level: this.#level, seconds: this.#seconds, watch: crypto.randomUUID(),
        ...(this.#bundleID ? { bundleID: this.#bundleID } : {}) };
      const generation = this.#generation;
      this.#interruptStream = () => {
        pause();
        this.#restart = sync;
      };
      stopStream = () => { void this.#call('watch_app_logs', { ...args, stop: true }).catch(() => {}); };
      let initial = true;
      const stream = async () => {
        while (this.#generation === generation) {
          const reply = await this.#call('watch_app_logs', args);
          if (this.#generation !== generation) return;
          const batch = structuredLogs(reply, Boolean(this.#bundleID));
          if (typeof batch.ended !== 'boolean') throw new Error('Invalid app log stream.');
          const incoming = batch.lines.filter(line => line.note || line.process === this.#process);
          const state = this.getSnapshot();
          if (batch.hostTime !== undefined) this.#clockOffset = batch.hostTime - Date.now();
          const lines = mergeStream(state.lines, incoming, this.#seconds, initial, Date.now() + this.#clockOffset);
          if (incoming.length || lines.length !== state.lines.length || retryStream !== undefined) {
            retryStream = undefined;
            this.set({ ...state, lines, status: lines.length ? '' : 'Waiting for app logs…' });
          }
          if (batch.ended) {
            this.#interruptStream = undefined;
            clearTimeout(this.#retryHistory);
            poll();
            return;
          }
          initial = false;
        }
      };
      const followStream = () => void stream().catch(error => {
        if (generation !== this.#generation) return;
        if (error instanceof RemoteRequestError && error.code === 'busy') {
          this.set({ ...this.getSnapshot(), status: 'Mac busy. Retrying live logs…' });
          retryStream = setTimeout(followStream, LOG_POLL_MS);
          return;
        }
        this.#interruptStream?.();
        this.set({ lines: [], status: errorMessage(error), busy: false });
      });
      followStream();
    };
    sync();
    page.addEventListener('visibilitychange', sync);
    return () => {
      page.removeEventListener('visibilitychange', sync);
      pause();
    };
  }

  async refresh(): Promise<void> {
    if (this.#restart) return this.#restart();
    const state = this.getSnapshot();
    if (state.busy || !this.#active) return;
    clearTimeout(this.#retryHistory);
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
        ? structuredLogs(reply).lines : parseLogs(reply);
      const matches = this.#process ? parsed.filter((line) => line.process === this.#process
        || (line.note && /^… (?:Showing the newest|\d+ older lines left out)/.test(line.text))) : parsed;
      const lines = this.#live ? mergeStream(this.getSnapshot().lines, matches, this.#seconds, true, Date.now() + this.#clockOffset)
        : this.#session && this.#structured ? buildLogWindow(state.lines, matches, this.#seconds) : matches;
      const status = lines.length ? '' : `No log lines in the last ${Math.round(this.#seconds / 60)} min.`;
      this.set({ lines, status, busy: false });
    } catch (error) {
      if (generation !== this.#generation) return;
      if (this.#session && error instanceof RemoteRequestError && error.code === 'busy') {
        if (this.#interruptStream) this.#retryHistory = setTimeout(() => void this.refresh(), LOG_POLL_MS);
        this.set({ ...this.getSnapshot(), status: errorMessage(error), busy: false });
        return;
      }
      this.#interruptStream?.();
      this.set({ lines: [], status: errorMessage(error), busy: false });
    }
  }
}
