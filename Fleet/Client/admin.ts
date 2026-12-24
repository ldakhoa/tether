// What an administrator does without the fleet page, for Node programs: a client for the routes
// under /api/v1/admin with an administrator token. No packages, no retries of anything that
// changes something. The hub takes such a token only while its setting `admin-tokens` is on, and
// only over HTTPS or on its own computer.
import {
  check, count, fields, FleetError, hubLink, LARGEST_RUN, listQuery, names, object,
  type ClientOptions, type Heard, type HistoryEvent, type HistoryQuery,
} from './fleet.ts';

/** A Mac of the fleet, without its devices. */
export interface AdminHost {
  id: string;
  name: string;
  connected: boolean;
  /** Whether it is paused for agents. */
  agent_draining: boolean;
  agent_slots: number | null;
  tether_version: string | null;
  last_seen: number | null;
  level: string;
  free: number | null;
  total: number | null;
  /** Whether the hub may update Tether there. An older hub leaves this and all that follows out. */
  takes_updates?: boolean | null;
  newest_version?: string | null;
  updating?: HostUpdate | null;
  update_failed?: FailedHostUpdate | null;
  /** The same for all workers of one supervisor: they are updated together. */
  update_machine?: string | null;
  /** When it leaves the list unless it comes back. */
  retires_at?: number | null;
  /** Why it is still listed after being away for that long. */
  kept_because?: string | null;
}

/** An update that runs on a Mac now. */
export interface HostUpdate {
  version: string;
  stage: string;
}

export interface FailedHostUpdate {
  version: string;
  stage: string;
  at: number | null;
  /** Whether nothing could be started again. */
  down: boolean;
  reason: string;
  message: string;
}

export interface Drained {
  host: string;
  host_name: string;
  draining: boolean;
}

/** Someone who holds a device, or a request that waits for one. */
export interface Hold {
  id: string;
  kind: 'booking' | 'token' | 'flow' | 'person';
  state: 'held' | 'waiting' | 'ending';
  host: string | null;
  host_name: string | null;
  device: string | null;
  device_name: string | null;
  holder: string | null;
  token: string | null;
  person: string | null;
  run: string | null;
  booking: string | null;
  /** What the booking is for, and the name its agent gave itself. An older hub leaves both out. */
  label?: string | null;
  agent_label?: string | null;
  since: number;
  until: number | null;
}

/** Which holds to end, in exactly one way: `holds`, `token`, `run`, `host` or `all`. */
export interface ReleaseRequest {
  holds?: string[];
  token?: string;
  run?: string;
  host?: string;
  all?: true;
  /** Needed to end more than one. Without it the hub answers with a {@link Confirmation}. */
  yes?: boolean;
  /** Why, for the holders and the events, up to 200 characters. */
  reason?: string;
}

export interface ReleasedHold extends Hold {
  result: 'released' | 'cleaning' | 'unreachable' | 'refused';
  message: string | null;
}

export interface Release {
  id: string;
  /** Whether every `result` is final. */
  settled: boolean;
  items: ReleasedHold[];
}

/** More than one matches, so the hub did nothing: ask, and send the same again with `yes`. */
export interface Confirmation {
  confirmationNeeded: true;
  /** The hub's sentence, which says how many match. */
  error: string;
  /** A line for each of the first 20. */
  matches: string[];
  more: number;
}

export interface AdminToken {
  id: string;
  label: string;
  /** `administrator`, `mac`, `operations`, `devices`, `builds` or `read`. */
  kind: string;
  person: string;
  person_name: string;
  host: string | null;
  created: number | null;
  last_used: number | null;
  expires: number | null;
}

/** Which tokens to revoke, in exactly one way: `tokens`, `unused_for` or `person`. */
export interface RevokeRequest {
  tokens?: string[];
  /** Every token without a use for this long, such as `90d`. */
  unused_for?: string;
  person?: string;
  yes?: boolean;
}

export interface Revoked {
  revoked: Omit<AdminToken, 'created' | 'last_used' | 'expires'>[];
}

/** One entry of the hub's event history, with the place to go on after it. */
export interface AdminEvent {
  /** Pass it as `after` to go on behind this event. */
  cursor: string;
  entry: HistoryEvent;
}

const text = (value: unknown): value is string => typeof value === 'string';
const orNull = (value: unknown, is: (one: unknown) => boolean) => value === null || is(value);
const list = <T>(value: unknown, is: (one: unknown) => one is T): value is T[] => Array.isArray(value) && value.every(is);

function host(value: unknown): value is AdminHost {
  return object(value) && text(value.id) && text(value.name) && typeof value.connected === 'boolean'
    && typeof value.agent_draining === 'boolean';
}

function hold(value: unknown): value is Hold {
  return object(value) && text(value.id) && ['booking', 'token', 'flow', 'person'].includes(value.kind as string)
    && ['held', 'waiting', 'ending'].includes(value.state as string) && count(value.since) && orNull(value.until, count)
    && orNull(value.host, text) && orNull(value.device, text);
}

function released(value: unknown): value is ReleasedHold {
  return hold(value) && ['released', 'cleaning', 'unreachable', 'refused'].includes((value as ReleasedHold).result);
}

function token(value: unknown): value is AdminToken {
  return object(value) && text(value.id) && text(value.label) && text(value.kind) && text(value.person);
}

function release(data: Record<string, unknown>): Release {
  if (!text(data.id) || typeof data.settled !== 'boolean' || !list(data.items, released)) throw new FleetError();
  return { id: data.id, settled: data.settled, items: data.items };
}

/** A cursor of the history, as the hub writes it. */
const CURSOR = /^[\x21-\x7e]{1,128}$/;

function happened(block: string): Heard<AdminEvent> | undefined {
  const { id, data } = fields(block);
  // A line that keeps the connection open may move the place on past events the query left out.
  if (id === undefined && data === undefined) return undefined;
  if (!CURSOR.test(id ?? '')) throw new FleetError();
  if (data === undefined) return { last: id };
  let entry: unknown;
  try { entry = JSON.parse(data); } catch { throw new FleetError(); }
  if (!object(entry) || !count(entry.sequence) || !count(entry.at) || !text(entry.event)) throw new FleetError();
  return { last: id, item: { cursor: id, entry: entry as unknown as HistoryEvent } };
}

/**
 * The body of a request that names what it is about in exactly one of `ways`. A way that is there
 * but undefined, such as a variable of the environment that is not set, is refused and not
 * overlooked: the rest of the request could mean more than was meant.
 */
function named(ask: object, ways: string[], rest: string[]): object {
  const given = Object.entries(ask);
  check(given.every(([key, value]) => rest.includes(key) || (ways.includes(key) && value !== undefined)));
  check(given.filter(([key]) => ways.includes(key)).length === 1);
  for (const [key, value] of given) {
    if (value === undefined) continue;
    if (key === 'yes') check(typeof value === 'boolean');
    else if (key === 'all') check(value === true);
    else if (key === 'holds' || key === 'tokens') check(names(value) && value.length > 0 && value.length <= 500 && value.every(Boolean));
    else check(text(value) && value.length > 0 && value.length <= 512);
  }
  return ask;
}

/** An administrator's client. `origin`, `secret` (the token) and `options` are those of `fleetClient`. */
export function adminClient(origin: string, secret: string, options: ClientOptions = {}) {
  const { send, listen } = hubLink(origin, secret, options);

  /** Asks for a change that the hub may want confirmed. Nothing is ever sent twice. */
  async function change<T>(path: string, body: object, read: (data: Record<string, unknown>) => T, signal?: AbortSignal): Promise<T | Confirmation> {
    let data: Record<string, unknown>;
    try {
      data = await send(path, body, signal);
    } catch (error) {
      if (error instanceof FleetError && error.code === 'confirmation_needed' && error.matches && error.more !== undefined) {
        return { confirmationNeeded: true, error: error.sentence ?? '', matches: error.matches, more: error.more };
      }
      throw error;
    }
    return read(data);
  }

  async function pause(name: string, word: 'drain' | 'resume', signal?: AbortSignal): Promise<Drained> {
    // A dot alone would name another path.
    check(text(name) && name.length > 0 && name.length <= 512 && !/^\.{1,2}$/.test(name));
    const done = await send('admin/hosts/' + encodeURIComponent(name) + '/' + word, {}, signal);
    if (!text(done.host) || !text(done.host_name) || done.draining !== (word === 'drain')) throw new FleetError();
    return { host: done.host, host_name: done.host_name, draining: done.draining };
  }

  return {
    /** What `tether hub status --json` prints, without the path of the database. */
    async status(signal?: AbortSignal): Promise<Record<string, unknown>> {
      const status = await send('admin/status', undefined, signal, 30_000, LARGEST_RUN);
      if (!object(status.hub) || !Array.isArray(status.hosts)) throw new FleetError();
      return status;
    },
    async hosts(signal?: AbortSignal): Promise<AdminHost[]> {
      const { hosts } = await send('admin/hosts', undefined, signal);
      if (!list(hosts, host)) throw new FleetError();
      return hosts;
    },
    /** Pauses a Mac for agents, by its id or name: what runs there goes on to its end. */
    drain: (name: string, signal?: AbortSignal) => pause(name, 'drain', signal),
    /** Lets agents use the Mac again. */
    resume: (name: string, signal?: AbortSignal) => pause(name, 'resume', signal),
    /** Who holds a device and who waits for one, oldest first. */
    async holds(signal?: AbortSignal): Promise<Hold[]> {
      const { holds } = await send('admin/holds', undefined, signal, 30_000, LARGEST_RUN);
      if (!list(holds, hold)) throw new FleetError();
      return holds;
    },
    /**
     * Ends holds and waiting requests. It resolves at once: read how each device came out with
     * `releaseStatus`. When more than one matches and `yes` is missing, nothing was released and
     * the answer is a {@link Confirmation}.
     */
    async release(ask: ReleaseRequest, signal?: AbortSignal): Promise<Release | Confirmation> {
      return change('admin/holds/release', named(ask, ['holds', 'token', 'run', 'host', 'all'], ['yes', 'reason']), release, signal);
    },
    /** How far a release is. The hub forgets it after ten minutes and when it restarts. */
    async releaseStatus(id: string, signal?: AbortSignal): Promise<Release> {
      check(text(id) && /^[A-Za-z0-9_-]{1,64}$/.test(id));
      const found = release(await send('admin/releases/' + id, undefined, signal));
      if (found.id !== id) throw new FleetError();
      return found;
    },
    /** Every token of the workspace. A token itself is never shown. */
    async tokens(signal?: AbortSignal): Promise<AdminToken[]> {
      const { tokens } = await send('admin/tokens', undefined, signal, 30_000, LARGEST_RUN);
      if (!list(tokens, token)) throw new FleetError();
      return tokens;
    },
    /** Revokes tokens and ends what they hold; confirmed like `release`. */
    async revoke(ask: RevokeRequest, signal?: AbortSignal): Promise<Revoked | Confirmation> {
      return change('admin/tokens/revoke', named(ask, ['tokens', 'unused_for', 'person'], ['yes']), data => {
        if (!list(data.revoked, token)) throw new FleetError();
        return { revoked: data.revoked };
      }, signal);
    },
    /**
     * The hub's events: first what the query finds, then every new one as it happens, until you
     * leave the loop or `signal` aborts, which throws. A lost connection is made again and goes on
     * after the last event. A cursor whose events have expired throws with the status 410.
     */
    events(query: HistoryQuery = {}, signal?: AbortSignal): AsyncGenerator<AdminEvent, void> {
      check(query.since === undefined || query.after === undefined);
      return listen('/api/v1/admin/events/stream' + listQuery(query, ['lines', 'since', 'after', 'event', 'host']), undefined, happened, signal);
    },
  };
}
