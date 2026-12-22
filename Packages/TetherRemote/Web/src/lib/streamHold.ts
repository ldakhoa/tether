// What goes on with a device's stream and would be cut off by a new one: a flow being recorded or
// replayed. The page asks for a stream again on its own once nothing has moved for a while, only
// to draw it sharper (mirror.ts); these keep it from doing so.

const holds = new Map<string, number>();
const restarts = new Map<string, Promise<unknown>>();

/** Keeps the device's stream as it is until the function returned is called. */
export function holdStream(deviceId: string): () => void {
  holds.set(deviceId, (holds.get(deviceId) ?? 0) + 1);
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    const left = (holds.get(deviceId) ?? 1) - 1;
    if (left > 0) holds.set(deviceId, left);
    else holds.delete(deviceId);
  };
}

export function isStreamHeld(deviceId: string | null): boolean {
  return deviceId !== null && holds.has(deviceId);
}

/** Notes that the device's stream is being asked for again, until `restart` is over. */
export function noteRestart(deviceId: string, restart: Promise<unknown>): void {
  const over = restart.catch(() => {}).finally(() => {
    if (restarts.get(deviceId) === over) restarts.delete(deviceId);
  });
  restarts.set(deviceId, over);
}

/**
 * Waits for a new stream of the device that was already asked for when the stream was held, which
 * the host answers in a moment. The host ends a step of a flow when a stream of its device stops.
 */
export async function restartOver(deviceId: string, signal: AbortSignal): Promise<void> {
  const restart = restarts.get(deviceId);
  if (!restart || signal.aborted) return;
  await new Promise<void>((resolve) => {
    const done = () => {
      signal.removeEventListener('abort', done);
      resolve();
    };
    signal.addEventListener('abort', done, { once: true });
    void restart.then(done);
  });
}
