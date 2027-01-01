// The devices whose mirror the person stopped. A mirror keeps a real device's screen on, so a real
// device stays stopped in this browser, also after the page is loaded again, until its mirror is
// started. A simulator or emulator stays stopped only while the page is open.

const STOPPED_MIRRORS_KEY = 'tether.remote.stoppedMirrors';

/** Something like `localStorage`; reading or writing it may throw. */
export type StoppedMirrorStorage = Pick<Storage, 'getItem' | 'setItem'>;

function storage(): StoppedMirrorStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** The real devices that were stopped in this browser and not started since. */
export function readStoppedMirrors(store: StoppedMirrorStorage | null = storage()): ReadonlySet<string> {
  try {
    const saved: unknown = JSON.parse(store?.getItem(STOPPED_MIRRORS_KEY) ?? '[]');
    return new Set(Array.isArray(saved) ? saved.filter((id): id is string => typeof id === 'string') : []);
  } catch {
    return new Set();
  }
}

/** Keeps one device's choice, and leaves what another tab kept for the others. */
function write(id: string, stopped: boolean, store: StoppedMirrorStorage | null): void {
  const saved = new Set(readStoppedMirrors(store));
  if (saved.has(id) === stopped) return;
  if (stopped) saved.add(id); else saved.delete(id);
  try {
    store?.setItem(STOPPED_MIRRORS_KEY, JSON.stringify([...saved]));
  } catch {
    // A browser that keeps nothing mirrors the device again next time.
  }
}

export function rememberStopped(
  device: { id: string; kind: string }, store: StoppedMirrorStorage | null = storage(),
): void {
  if (device.kind === 'physical') write(device.id, true, store);
}

export function forgetStopped(id: string, store: StoppedMirrorStorage | null = storage()): void {
  write(id, false, store);
}
