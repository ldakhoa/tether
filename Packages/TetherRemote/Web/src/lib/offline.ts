// Take Offline and Bring Online, without the DOM: who the button can act on and why not, what it
// says, and how one change is followed until the device has answered.
//
import type { Device } from '../types.ts';

export const SETTINGS_READ_TOOL = 'get_device_settings';
export const SETTINGS_SET_TOOL = 'set_device_setting';
export const AIRPLANE_SETTING = 'airplane_mode';
export const SIMULATOR_NETWORK_TOOL = 'simulator_network';

/** How long a change may go unanswered before the page says it cannot tell that anything changed. */
export const OFFLINE_LATE_MS = 8_000;

export const SIMULATOR_REASON =
  'This Mac does not offer network control for this simulator. iPhone and iPad simulators require the Tether Network filter.';
export const REAL_APPLE_REASON =
  'Tether cannot switch a real iPhone’s or iPad’s network. Use Airplane Mode in Control Center on the device.';
const NOT_REPORTED_REASON = 'This host does not report the device’s airplane mode.';

/** What a device said about its network. */
export interface NetworkState {
  /** Airplane mode; null when the device did not say. */
  airplane: boolean | null;
  /** A simulator restriction is active. It may cover just the app under test. */
  filtered?: boolean | null;
  appOnly?: 'confirmed' | 'unconfirmed';
  fleetEmulator?: boolean;
  /** Wi-Fi is on although airplane mode is, so the device is still on the network. */
  wifiOn: boolean;
  /** Why airplane mode cannot be changed; null when it can. */
  reason: string | null;
  retry?: boolean;
}

/** The network part of a `get_device_settings` answer in JSON. */
export function networkFrom(text: string): NetworkState {
  const unreadable = { airplane: null, wifiOn: false, reason: NOT_REPORTED_REASON };
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return unreadable;
  }
  if (!data || typeof data !== 'object') return unreadable;
  const { settings, wifiOnInAirplaneMode, readError } = data as {
    settings?: Record<string, { value?: unknown; supported?: unknown; reason?: unknown } | undefined>;
    wifiOnInAirplaneMode?: unknown;
    readError?: unknown;
  };
  const entry = settings?.[AIRPLANE_SETTING];
  if (!entry) return unreadable;
  if (typeof entry.value !== 'boolean' && typeof readError === 'string' && readError && !entry.reason) {
    return { airplane: null, wifiOn: false, reason: readError, retry: true };
  }
  const reason = entry.supported === true
    ? null
    : typeof entry.reason === 'string' && entry.reason ? entry.reason
    : typeof readError === 'string' && readError ? readError : NOT_REPORTED_REASON;
  return {
    airplane: typeof entry.value === 'boolean' ? entry.value : null,
    wifiOn: wifiOnInAirplaneMode === true,
    reason,
  };
}

export function simulatorNetworkFrom(text: string): NetworkState {
  const { offline, scope, appTold } = JSON.parse(text) ?? {};
  // Earlier hosts only reported the simulator filter, without a scope.
  if (typeof offline !== 'boolean' || (scope !== undefined && scope !== 'device' && scope !== 'app')) {
    throw new Error('The Mac could not confirm the simulator’s network state.');
  }
  const state: NetworkState = { filtered: offline, airplane: null, wifiOn: false, reason: null };
  if (offline && scope === 'app') state.appOnly = appTold === true ? 'confirmed' : 'unconfirmed';
  return state;
}

function appRestriction(status: NonNullable<NetworkState['appOnly']>): string {
  const scope = 'This restriction applies to the selected app only.';
  return status === 'confirmed' ? scope : `${scope} The Mac cannot confirm the app received it.`;
}

export function usesSimulatorFilter(device: Device | null, tools: ReadonlySet<string>): boolean {
  return device?.kind === 'simulator' && (device.platform === 'ios' || device.platform === 'ipadOs')
    && tools.has(SIMULATOR_NETWORK_TOOL);
}

function mode(state: NetworkState): boolean | null {
  return state.filtered === undefined ? state.airplane : state.filtered;
}

export function readsNetwork(device: Device, tools: ReadonlySet<string>): boolean {
  return (device.platform === 'android' || usesSimulatorFilter(device, tools)) && device.state === 'booted'
    && tools.has(SETTINGS_READ_TOOL) && tools.has(SETTINGS_SET_TOOL);
}

export interface OfflineControl {
  label: 'Take Offline' | 'Bring Online' | 'Retry Network Check';
  retry?: boolean;
  /** What a click asks for: true takes the device offline. */
  take: boolean;
  /** Airplane mode is on. */
  pressed: boolean;
  /** A change is on its way. */
  waiting: boolean;
  /** Why a click changes nothing; null when it does. */
  unavailable: string | null;
  tooltip: string;
}

/** The button for the selected device: none without a device, or on a host that cannot change
 *  settings. `state` is undefined while the device has not been asked yet. */
export function offlineControl(
  device: Device | null | undefined,
  tools: ReadonlySet<string>,
  state: NetworkState | undefined,
  waiting: boolean,
  held: string | null = null,
): OfflineControl | null {
  if (!device || !tools.has(SETTINGS_READ_TOOL) || !tools.has(SETTINGS_SET_TOOL)) return null;
  const simulator = usesSimulatorFilter(device, tools);
  const pressed = !held && (simulator ? state?.filtered === true : device.platform === 'android' && state?.airplane === true);
  const label = pressed ? 'Bring Online' : 'Take Offline';
  const control = (unavailable: string | null, tooltip = unavailable ?? label): OfflineControl =>
    ({ label, take: !pressed, pressed, waiting, unavailable, tooltip });

  if (held) return control(held);
  if (!simulator && device.platform !== 'android') {
    return control(device.kind === 'physical' ? REAL_APPLE_REASON : SIMULATOR_REASON);
  }
  if (device.state !== 'booted') return control('The device is not running.');
  if (waiting) return control('Waiting for the device to answer.');
  if (!state) return control('Reading the device’s network state…');
  const confirmed = simulator ? state.filtered : state.airplane;
  if (typeof confirmed !== 'boolean' && (state.retry || !state.reason)) {
    const reason = state.reason || 'The device has not said whether it is offline.';
    return { ...control(reason, `${reason} Click to check again.`), retry: true, label: 'Retry Network Check' };
  }
  if (state.reason) return control(state.reason);
  if (simulator && state.appOnly) return control(null, `${appRestriction(state.appOnly)} Click to release it.`);
  if (simulator) return control(null, pressed
    ? 'Bring Online: allow new connections again. The filter also releases this simulator before replay or when the session ends.'
    : 'Take Offline: block new external connections from this simulator. Open connections, local servers and UDP DNS still work.');
  if (!pressed) return control(null, 'Take Offline: turns on the device’s airplane mode.');
  if (state.fleetEmulator && !state.wifiOn) {
    return control(null, 'Bring Online: turn off airplane mode. Fleet also checks it before replay and when a browser starts or restarts this emulator.');
  }
  return control(null, state.wifiOn
    ? 'Airplane mode is on but Wi-Fi is too, so the device is still on the network. Click to turn airplane mode off.'
    : 'Bring Online: the device is in airplane mode, and stays so through a restart until turned off.');
}

/** What to say once the device has answered a change: from what it reports now, or, when that
 *  could not be read, from the error the change ended in. */
export function outcome(name: string, take: boolean, state: NetworkState | null, error: string | null): string {
  if (typeof state?.filtered === 'boolean') {
    if (state.filtered !== take) return `The Mac did not confirm the change on “${name}”. ${error ?? 'Try again.'}`;
    if (state.appOnly) return appRestriction(state.appOnly);
    return take ? `“${name}” blocks new external connections. Test with a new connection since open connections can still work.`
      : `The network restriction on “${name}” was released.`;
  }
  const airplane = state?.airplane ?? null;
  if (airplane === take) {
    if (!take) return `“${name}” is back online.`;
    if (state?.fleetEmulator && !state.wifiOn) {
      return `“${name}” is offline. Leaving the session keeps airplane mode on. Fleet can turn it off at start, restart or flow replay.`;
    }
    return state?.wifiOn
      ? `“${name}” has airplane mode on, but its Wi-Fi is on too, so it is still on the network.`
      : `“${name}” is offline. It stays offline, through a restart too, until you bring it back online.`;
  }
  const why = error ? ` ${error}` : '';
  if (airplane !== null) {
    return `“${name}” did not ${take ? 'go offline' : 'come back online'}: it still says airplane mode is ${airplane ? 'on' : 'off'}.${why}`;
  }
  return `Tether cannot tell whether “${name}” ${take ? 'went offline' : 'came back online'}.${why}`;
}

/** What is said when a change has not been answered in `OFFLINE_LATE_MS`. */
export function lateNotice(name: string): string {
  return `“${name}” has not answered. Its network state is unchanged as far as Tether can tell.`;
}

export interface NetworkChange {
  name: string;
  take: boolean;
  /** Asks the device to change. */
  set: () => Promise<unknown>;
  /** Reads what the device says now; null when that fails. */
  read: () => Promise<NetworkState | null>;
  /** Shows a line of news. */
  say: (message: string) => void;
  lateMs?: number;
  signal?: AbortSignal;
}

/** One change, to its end: says so if the device has not answered in time, and says what the
 *  device reports whenever the answer comes. Returns that report. */
export async function changeNetwork({ name, take, set, read, say, lateMs = OFFLINE_LATE_MS, signal }: NetworkChange): Promise<NetworkState | null> {
  if (signal?.aborted) return null;
  const late = setTimeout(() => say(lateNotice(name)), lateMs);
  const cancel = () => clearTimeout(late);
  signal?.addEventListener('abort', cancel, { once: true });
  let error: string | null = null;
  let state: NetworkState | null = null;
  try {
    try {
      await set();
    } catch (failure) {
      error = failure instanceof Error ? failure.message : String(failure);
    }
    if (signal?.aborted) return null;
    try {
      state = await read();
    } catch (failure) {
      error ??= failure instanceof Error ? failure.message : String(failure);
    }
    if (signal?.aborted) return null;
    say(outcome(name, take, state, error ?? state?.reason ?? null));
    return state;
  } finally {
    cancel();
    signal?.removeEventListener('abort', cancel);
  }
}

export class OfflineMonitor {
  readonly #lifetime = new AbortController();
  readonly #read: () => Promise<NetworkState>;
  readonly #report: (state: NetworkState, waiting: boolean) => void;
  readonly #say: (message: string) => void;
  readonly #name: string;
  #current?: NetworkState;
  #offline = false;
  #changing = false;
  #reading?: Promise<NetworkState>;
  #turn = 0;

  constructor(name: string, read: () => Promise<NetworkState>, report: (state: NetworkState, waiting: boolean) => void,
    say: (message: string) => void) {
    this.#name = name;
    this.#read = read;
    this.#report = report;
    this.#say = say;
  }

  stop(): void {
    this.#lifetime.abort();
  }

  async #sample(): Promise<NetworkState> {
    try {
      return await this.#read();
    } catch (failure) {
      const reason = failure instanceof Error ? failure.message : String(failure);
      return { airplane: null, wifiOn: false, reason, retry: true };
    }
  }

  #accept(state: NetworkState, warn: boolean): void {
    if (warn && this.#current?.filtered && mode(state) === null) {
      this.#say(`The Mac can no longer confirm the network restriction on “${this.#name}”. Recheck tests that relied on it.`);
    } else if (warn && this.#current?.filtered && state.appOnly && state.appOnly !== this.#current.appOnly
      && (!this.#current.appOnly || state.appOnly === 'unconfirmed')) {
      this.#say(`${appRestriction(state.appOnly)} Recheck tests that relied on the previous setting.`);
    }
    this.#current = state;
    const reported = mode(state);
    if (reported !== null) {
      const offline = reported && !state.wifiOn;
      if (warn && this.#offline && !offline) {
        this.#say(state.filtered === false
          ? `The network restriction on “${this.#name}” ended. Recheck tests that relied on it.`
          : `“${this.#name}” is back online. Recheck any tests that relied on it being offline.`);
      }
      this.#offline = offline;
    }
    this.#report(state, false);
  }

  async refresh(retry = false): Promise<void> {
    if (this.#changing || this.#lifetime.signal.aborted) return;
    if (this.#reading) {
      await this.#reading;
      return;
    }
    const turn = ++this.#turn;
    const reading = this.#sample();
    this.#reading = reading;
    const state = await reading;
    if (this.#reading === reading) this.#reading = undefined;
    if (this.#turn !== turn || this.#lifetime.signal.aborted) return;
    if (retry && mode(state) === null) this.#say(state.reason || 'The device did not report its network state.');
    this.#accept(state, true);
  }

  async prepareReplay(kind: 'emulator' | 'simulator', prepare: () => Promise<void>): Promise<void> {
    if (this.#reading) await this.#reading;
    if (this.#changing || this.#lifetime.signal.aborted) throw new Error('Network control unavailable');
    this.#changing = true;
    ++this.#turn;
    if (this.#current) this.#report(this.#current, true);
    try {
      await prepare();
      if (this.#lifetime.signal.aborted) throw new Error('Network session ended');
      this.#accept(kind === 'emulator'
        ? { airplane: false, fleetEmulator: true, wifiOn: false, reason: null }
        : { airplane: null, filtered: false, wifiOn: false, reason: null }, false);
    } catch (error) {
      if (!this.#lifetime.signal.aborted) {
        this.#accept({ airplane: null, wifiOn: false, reason: 'Check the device network before replay.', retry: true }, false);
      }
      throw error;
    } finally {
      this.#changing = false;
    }
  }

  async change(take: boolean, set: () => Promise<unknown>): Promise<void> {
    if (this.#current?.filtered !== undefined && this.#reading) await this.#reading;
    const current = this.#current;
    if (!current || current.reason || mode(current) === null || mode(current) === take
      || this.#changing || this.#lifetime.signal.aborted) return;
    this.#changing = true;
    this.#reading = undefined;
    if (!take) this.#offline = false;
    ++this.#turn;
    this.#report(current, true);
    const state = await changeNetwork({
      name: this.#name, take, set, read: () => this.#sample(), say: this.#say, signal: this.#lifetime.signal,
    });
    this.#changing = false;
    if (state && !this.#lifetime.signal.aborted) this.#accept(state, false);
  }
}
