// The GPX route each device is playing, as far as the page knows: the ones it started and has not
// replaced. Kept outside the Settings tab, which is rebuilt each time it is shown.

export interface PlayingRoute {
  name: string;
  points: number;
  /** Kilometres an hour, as entered. */
  speed: number;
}

const playing = new Map<string, PlayingRoute>();

export function playingRoute(deviceId: string): PlayingRoute | null {
  return playing.get(deviceId) ?? null;
}

/** Records what `deviceId` is playing; null once a place is set or cleared. */
export function setPlayingRoute(deviceId: string, route: PlayingRoute | null): void {
  if (route) playing.set(deviceId, route);
  else playing.delete(deviceId);
}

/** Forgets the routes of devices that are no longer running: a route ends with the device. */
export function keepRoutes(running: ReadonlySet<string>): void {
  for (const deviceId of playing.keys()) {
    if (!running.has(deviceId)) playing.delete(deviceId);
  }
}

/** "Playing walk.gpx: 12 points at 10.8 km/h", as the Mac writes it. */
export function routeStatus({ name, points, speed }: PlayingRoute): string {
  return `Playing ${name}: ${points.toLocaleString('en-US')} points at ${Number(speed.toFixed(2))} km/h`;
}
