// A link to the page with one device chosen, for a row's Open in New Window: the page's own
// address with `?device=<id>`. The new window opens with that device selected and, when it is
// running, mirrored, as a Mac window opened from the sidebar does. The parameter is read once and
// taken out of the address, so a reload goes back to the device the window last showed and
// selecting another device leaves no stale link behind. Pairing is untouched: it uses the hash
// (`#pair=`), which a device link never carries, and the new window is already paired because
// it is the same page on the same origin.

/** The query parameter that names the device to select. */
export const DEVICE_PARAMETER = 'device';

export function fleetRoute(pathname: string): boolean {
  return /^\/h\/[^/]+\/$/.test(pathname);
}

export type SessionTarget = { deviceId: string; sessionId: string };

export type ManagementTarget = { kind: 'create' } | { kind: 'delete'; id: string } | { kind: 'invalid' };

export function linkedManagement({ pathname, search }: Pick<Location, 'pathname' | 'search'>): ManagementTarget | null {
  const params = new URLSearchParams(search);
  if (!fleetRoute(pathname) || !params.has('manage')) return null;
  if (params.get('manage') === 'create' && params.size === 1) return { kind: 'create' };
  const id = params.get('target');
  if (params.get('manage') === 'delete' && params.size === 2 && id && id.trim() === id && id.length <= MAX_DEVICE_ID) {
    return { kind: 'delete', id };
  }
  return { kind: 'invalid' };
}

export function linkedSession({ pathname, search }: Pick<Location, 'pathname' | 'search'>): SessionTarget | 'invalid' | null {
  const params = new URLSearchParams(search);
  if (!fleetRoute(pathname) || !params.has('session')) return null;
  const deviceId = linkedDevice(search);
  const sessions = params.getAll('session');
  if (!deviceId || params.getAll(DEVICE_PARAMETER).length !== 1 || deviceId !== params.get(DEVICE_PARAMETER)
    || sessions.length !== 1 || !/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i.test(sessions[0])) return 'invalid';
  return { deviceId, sessionId: sessions[0] };
}

export function sessionWindowURL(pageAddress: string, target: SessionTarget | null): string | null {
  const url = new URL(pageAddress);
  if (!fleetRoute(url.pathname) || url.hash) return null;
  if (!target) return url.searchParams.has('session') ? withoutDeviceLink(pageAddress) : null;
  if (linkedDevice(url.search) !== target.deviceId) url.searchParams.delete('build');
  url.searchParams.set(DEVICE_PARAMETER, target.deviceId);
  url.searchParams.set('session', target.sessionId);
  return url.href === pageAddress || linkedSession(url) === 'invalid' ? null : url.href;
}

export function linkedBuild({ pathname, search }: Pick<Location, 'pathname' | 'search'>): number | null {
  const params = new URLSearchParams(search);
  if (!fleetRoute(pathname) || params.getAll(DEVICE_PARAMETER).length !== 1 || !linkedDevice(search)) return null;
  const builds = params.getAll('build');
  if (builds.length !== 1 || !/^[1-9]\d*$/.test(builds[0])) return null;
  const id = Number(builds[0]);
  return Number.isSafeInteger(id) ? id : null;
}

/** The longest device id a link carries; the host refuses longer ones too. */
const MAX_DEVICE_ID = 256;

/** The page's address with `deviceId` chosen, keeping its other parameters (such as `codec`) but
 *  never a hash, which may hold a pairing code. */
export function deviceWindowURL(pageAddress: string, deviceId: string): string {
  const url = new URL(pageAddress);
  url.hash = '';
  if (fleetRoute(url.pathname)) url.searchParams.delete('session');
  if (fleetRoute(url.pathname)) url.searchParams.delete('build');
  url.searchParams.set(DEVICE_PARAMETER, deviceId);
  return url.toString();
}

/** The device a link names in `search`, or null when it names none or one no host would send. */
export function linkedDevice(search: string): string | null {
  const id = new URLSearchParams(search).get(DEVICE_PARAMETER)?.trim() ?? '';
  return id && id.length <= MAX_DEVICE_ID ? id : null;
}

/** The address with the device parameter taken out, or null when it has none. */
export function withoutDeviceLink(pageAddress: string): string | null {
  const url = new URL(pageAddress);
  if (!url.searchParams.has(DEVICE_PARAMETER)) return null;
  url.searchParams.delete(DEVICE_PARAMETER);
  if (fleetRoute(url.pathname)) url.searchParams.delete('session');
  if (fleetRoute(url.pathname)) url.searchParams.delete('build');
  return url.toString();
}

export function reviewWindowURL(pageAddress: string, deviceId: string, buildId: number | null): string | null {
  const url = new URL(pageAddress);
  if (!fleetRoute(url.pathname) || url.hash) return null;
  if (buildId === null) return withoutDeviceLink(pageAddress);
  url.searchParams.set(DEVICE_PARAMETER, deviceId);
  url.searchParams.set('build', String(buildId));
  if (linkedBuild(url) !== buildId || linkedDevice(url.search) !== deviceId) return null;
  return url.href === pageAddress ? null : url.href;
}

/** Reads the device this window was opened for and takes it out of the address bar. */
export function takeLinkedDevice(): string | null {
  if (typeof location !== 'object') return null;
  const id = linkedDevice(location.search);
  if (linkedSession(location)) return id;
  const cleaned = withoutDeviceLink(location.href);
  if (cleaned !== null) {
    try {
      history.replaceState(history.state, '', cleaned);
    } catch {
      // The address keeps the parameter; the selection is the same either way.
    }
  }
  return id;
}

/** The size of the new window: the size of this one, so the device shows as it does here. */
export function windowFeatures(width: number, height: number): string {
  const clamp = (value: number, fallback: number) =>
    (Number.isFinite(value) && value >= 320 ? Math.round(value) : fallback);
  return `noopener,width=${clamp(width, 1200)},height=${clamp(height, 800)}`;
}
