// What agents do through the host's MCP server, as the Agent tab and the MCP pill show it.
//
// The host pushes it (protocol version 6): once the page asks with `subscribeAgents`, it sends the
// recent calls with `replaces: true`, then one `agents` message per change. A browser sees what the
// Mac's own Activity list shows (tool, summary, device, times, outcome) and never the arguments.

/** The first protocol version whose host sends agent activity. */
export const AGENTS_PROTOCOL_VERSION = 6;
/** As many calls as the host keeps and sends. */
export const AGENT_ACTIVITY_LIMIT = 100;
/** How many of a device's calls the MCP pill's popover lists, as on the Mac. */
export const POPOVER_LIMIT = 5;

const CLEARED_KEY = 'tether.remote.agentActivityClearedAt';

export type AgentServerStatus = 'stopped' | 'running' | 'failed';

export interface AgentServerInfo {
  status: AgentServerStatus;
  /** Agents connected now; 0 unless running. */
  agents: number;
  /** Why it failed. */
  message?: string;
  /** The socket agents connect to, with the home folder as "~". */
  address?: string;
}

export type ActivityOutcome = 'running' | 'succeeded' | 'failed' | 'denied';

export interface AgentActivity {
  id: string;
  tool: string;
  summary: string;
  deviceId?: string;
  /** Milliseconds since the Unix epoch, on the host's clock. */
  startedAtMs: number;
  finishedAtMs?: number;
  outcome: ActivityOutcome;
  /** Why it failed. */
  message?: string;
  /** Made by this browser (its debugging tools), not by an agent. */
  byThisClient: boolean;
}

export interface AgentSetupEntry {
  /** The kind of agent, as the Mac names it ("Claude Code"). */
  client: string;
  /** The command or configuration to paste. */
  snippet: string;
  /** Where it goes, as one sentence. */
  hint: string;
}

export interface AgentsEvent {
  type: 'agents';
  server: AgentServerInfo;
  driving: string[];
  replaces: boolean;
  activity: AgentActivity[];
  setup: AgentSetupEntry[];
}

export interface AgentsState {
  /** The host sends agent activity; false for an older host, or before it has. */
  available: boolean;
  server: AgentServerInfo;
  /** Devices an agent is acting on now or did a moment ago. */
  driving: string[];
  /** Every call the host sent, newest first. */
  entries: AgentActivity[];
  setup: AgentSetupEntry[];
  /** Calls that started at or before this time (host clock) were cleared from this browser. */
  clearedAt: number;
}

export const NO_AGENTS: AgentsState = {
  available: false,
  server: { status: 'stopped', agents: 0 },
  driving: [],
  entries: [],
  setup: [],
  clearedAt: 0,
};

/** The state after one `agents` message. */
export function applyAgents(state: AgentsState, event: AgentsEvent): AgentsState {
  let entries: AgentActivity[];
  if (event.replaces) {
    entries = [...event.activity];
  } else {
    entries = [...state.entries];
    // Oldest first, so several new calls in one message end up newest first.
    for (const activity of [...event.activity].reverse()) {
      const index = entries.findIndex((entry) => entry.id === activity.id);
      if (index >= 0) entries[index] = activity;
      else entries.unshift(activity);
    }
  }
  entries.sort((a, b) => b.startedAtMs - a.startedAtMs);
  return {
    available: true,
    server: event.server,
    driving: event.driving,
    entries: entries.slice(0, AGENT_ACTIVITY_LIMIT),
    setup: event.replaces ? event.setup : state.setup,
    clearedAt: state.clearedAt,
  };
}

/** The calls this browser shows: the ones it did not clear. */
export function visibleEntries(state: AgentsState): AgentActivity[] {
  return state.entries.filter((entry) => entry.startedAtMs > state.clearedAt);
}

/** A device's latest calls, for the MCP pill's popover. */
export function entriesFor(state: AgentsState, deviceId: string, limit = POPOVER_LIMIT): AgentActivity[] {
  return visibleEntries(state).filter((entry) => entry.deviceId === deviceId).slice(0, limit);
}

/**
 * The time to clear up to: the newest call's start, on the host's clock, so a browser whose clock
 * is off still hides exactly the calls it showed. Null when there is nothing to clear.
 */
export function clearPoint(state: AgentsState): number | null {
  const shown = visibleEntries(state);
  if (!shown.length) return null;
  return Math.max(...shown.map((entry) => entry.startedAtMs));
}

/** Whether the MCP pill is shown: while the server is on, as on the Mac. */
export function serverIsOn(state: AgentsState): boolean {
  return state.available && state.server.status !== 'stopped';
}

/** "Running at ~/… · 1 agent connected", as the Mac's server row says it. */
export function serverStatusText(server: AgentServerInfo): string {
  switch (server.status) {
    case 'stopped':
      return 'Off';
    case 'failed':
      return `Failed: ${server.message ?? 'The server stopped.'}`;
    case 'running': {
      const agents = server.agents === 0
        ? 'no agents connected'
        : server.agents === 1 ? '1 agent connected' : `${server.agents} agents connected`;
      return server.address ? `Running at ${server.address} · ${agents}` : `Running · ${agents}`;
    }
  }
}

/** The popover's Agents row. */
export function agentCountText(server: AgentServerInfo): string {
  if (server.status !== 'running') return 'The server is off.';
  if (server.agents === 0) return 'No agents are connected now.';
  return server.agents === 1 ? '1 agent is connected now.' : `${server.agents} agents are connected now.`;
}

/** What the Activity list says while it is empty, as on the Mac. */
export function emptyActivityText(server: AgentServerInfo): string {
  return server.status === 'stopped'
    ? 'Turn on the MCP server to let agents connect.'
    : 'Calls from connected agents appear here.';
}

/** "5 ms" or "3.5 s"; empty while the call runs. */
export function durationText(entry: AgentActivity): string {
  if (entry.finishedAtMs === undefined) return '';
  const ms = Math.max(0, entry.finishedAtMs - entry.startedAtMs);
  return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`;
}

/** "20:20:42 · 3.5 s", the time in this browser's time zone. */
export function timingText(entry: AgentActivity, timeZone?: string): string {
  const time = new Date(entry.startedAtMs).toLocaleTimeString([], {
    hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false, timeZone,
  });
  const duration = durationText(entry);
  return duration ? `${time} · ${duration}` : time;
}

export function readClearedAt(hostId: string | null | undefined): number {
  if (!hostId) return 0;
  try {
    const value = Number(localStorage.getItem(`${CLEARED_KEY}.${hostId}`));
    return Number.isFinite(value) && value > 0 ? value : 0;
  } catch {
    return 0;
  }
}

function writeClearedAt(hostId: string, value: number): void {
  try {
    localStorage.setItem(`${CLEARED_KEY}.${hostId}`, String(value));
  } catch {
    // Storage full or unavailable: the list stays cleared until the page reloads.
  }
}

/** The part of `Connection` the store uses. */
export interface AgentConnection {
  protocolVersion: number;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  on(type: string, listener: (detail: any) => void): () => void;
  send(message: unknown): boolean;
}

/**
 * Follows the host's agent activity for the page: asks for it once the connection is established
 * with a host that sends it, and keeps the latest state for `useSyncExternalStore`. Also holds
 * whether the Set Up dialog is open, since the Agent tab and the MCP pill both open it.
 */
export class AgentStore {
  #state: AgentsState = NO_AGENTS;
  #setupOpen = false;
  #hostId: string | null = null;
  #listeners = new Set<() => void>();
  #stop: (() => void)[] = [];

  constructor(connection: AgentConnection) {
    this.#stop.push(
      connection.on('established', (event: { hostId?: string; storageKey?: string }) => {
        // Kept per Mac under the key the connection files it by (see `HostConfig.storageKey`).
        this.#hostId = event.storageKey ?? event.hostId ?? null;
        this.#set({ ...NO_AGENTS, clearedAt: readClearedAt(this.#hostId) });
        if (connection.protocolVersion >= AGENTS_PROTOCOL_VERSION) connection.send({ type: 'subscribeAgents' });
      }),
      connection.on('agents', (event: AgentsEvent) => this.#set(applyAgents(this.#state, event))),
      connection.on('state', (state: { name: string }) => {
        // Gone until the host says again: the next connection starts with the full list.
        if (state.name !== 'connected' && this.#state.available) this.#set({ ...this.#state, available: false });
      }),
    );
  }

  dispose(): void {
    for (const stop of this.#stop) stop();
    this.#stop = [];
    this.#listeners.clear();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };

  getSnapshot = (): AgentsState => this.#state;

  getSetupOpen = (): boolean => this.#setupOpen;

  /** Hides the calls shown now from this browser only; the Mac and other browsers keep them. */
  clear(): void {
    const point = clearPoint(this.#state);
    if (point === null) return;
    if (this.#hostId) writeClearedAt(this.#hostId, point);
    this.#set({ ...this.#state, clearedAt: point });
  }

  setSetupOpen(open: boolean): void {
    if (this.#setupOpen === open) return;
    this.#setupOpen = open;
    this.#notify();
  }

  #set(state: AgentsState): void {
    this.#state = state;
    this.#notify();
  }

  #notify(): void {
    for (const listener of [...this.#listeners]) listener();
  }
}
