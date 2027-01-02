// The app's previews: which ones there are, and pictures of them. The pictures come from a screen of
// their own that nobody sees, so that the app on the device stays as it is.
import type { Size } from '../types.ts';
import type { AppPreviews, ChosenPreview, Preferences } from './appScreen.ts';
import type { PreviewDevice } from './device.ts';
import { source } from './live.ts';
import { ScreenNetwork } from './network.ts';
import { Screen } from './screen.ts';

/** How long a preview has for its first pictures and animations before it is taken. */
const SETTLE_MS = 400;
/** An app that nobody asks for a picture any more gives its memory back. */
const IDLE_MS = 30_000;
/** No preview has this name, so nothing of the app runs. */
const NONE = '-';

const pause = (time: number) => new Promise(done => setTimeout(done, time));

let screen: Screen | undefined;
let last: Promise<unknown> = Promise.resolve();
let idle: ReturnType<typeof setTimeout> | undefined;

export function closePictures() {
  screen?.close();
  screen = undefined;
}

/** One after the other, as they share the screen. */
function onOwnScreen<T>(run: (screen: Screen) => Promise<T>): Promise<T> {
  const result = last.then(() => {
    clearTimeout(idle);
    return run(screen ??= new Screen(source, new ScreenNetwork()));
  }).catch(error => {
    // The next one starts without what stopped this one.
    closePictures();
    throw error;
  }).finally(() => {
    clearTimeout(idle);
    idle = setTimeout(closePictures, IDLE_MS);
  });
  last = result.catch(() => {});
  return result;
}

const read = async (answer: Promise<Blob>): Promise<AppPreviews> => JSON.parse(await (await answer).text());

export async function previewsOf(device: PreviewDevice): Promise<AppPreviews> {
  const { screen: shown, display: { size } } = device;
  const list = (from: Screen) => read(from.request(size, { action: 'previews' }));
  if (shown) {
    try {
      const found = await list(shown);
      // An edit can have given it another name.
      device.preview = found.shown ?? '';
      return found;
    } catch { /* An app that stopped can have previews that do not. */ }
  }
  return onOwnScreen(async from => {
    await from.request(size, { action: 'preview', id: NONE });
    return { ...await list(from), shown: device.preview || undefined };
  });
}

/** Without an identifier it is the app as it opens. */
export function pictureOf({ id, line }: ChosenPreview, size: Size, preferences: Preferences): Promise<Uint8Array<ArrayBuffer>> {
  return onOwnScreen(async from => {
    await from.request(size, { action: 'settings', ...preferences });
    await from.request(size, { action: 'preview', id, line });
    await pause(SETTLE_MS);
    const image = await from.request(size, { action: 'screenshot' });
    return new Uint8Array(await image.arrayBuffer());
  });
}

