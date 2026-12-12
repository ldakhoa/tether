// A link to the page with one device chosen, for a row's Open in New Window: the page's own
// address with `?device=<id>`. The new window opens with that device selected and, when it is
// running, mirrored, as a Mac window opened from the sidebar does. The parameter is read once and
// taken out of the address, so a reload goes back to the device the window last showed and
// selecting another device leaves no stale link behind. Pairing is untouched: it uses the hash
// (`#pair=`), which a device link never carries, and the new window is already paired because
// it is the same page on the same origin.

/** The query parameter that names the device to select. */
export const DEVICE_PARAMETER = 'device';

/** The longest device id a link carries; the host refuses longer ones too. */
const MAX_DEVICE_ID = 256;

/** The page's address with `deviceId` chosen, keeping its other parameters (such as `codec`) but
 *  never a hash, which may hold a pairing code. */
export function deviceWindowURL(pageAddress: string, deviceId: string): string {
  const url = new URL(pageAddress);
  url.hash = '';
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
  return url.toString();
}

/** Reads the device this window was opened for and takes it out of the address bar. */
export function takeLinkedDevice(): string | null {
  if (typeof location !== 'object') return null;
  const id = linkedDevice(location.search);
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
