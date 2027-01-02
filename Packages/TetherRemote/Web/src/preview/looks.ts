// How one screen looks: on each display, in light and dark, with large text and in another language.
import { TEXT_SIZES } from '../demo/settings.ts';
import type { AppPreviews, Preferences } from './appScreen.ts';
import type { PreviewDevice } from './device.ts';
import type { DeviceSize } from './preview.ts';

export const DISPLAYS = {
  iphone: { title: 'iPhone', model: 'phone', inner: false },
  ipad: { title: 'iPad', model: 'tablet', inner: false },
  duo_cover: { title: 'iPhone Duo, Closed', model: 'duo', inner: false },
  duo_inner: { title: 'iPhone Duo, Open', model: 'duo', inner: true },
} as const satisfies Record<string, { title: string; model: DeviceSize; inner: boolean }>;
export type DisplayName = keyof typeof DISPLAYS;

/** A look as the tools name it. What is left out stays as it is on the device. */
export interface LookArgs { display?: DisplayName; appearance?: 'light' | 'dark'; text_size?: string; language?: string }

export const LARGE_TEXT = 'accessibility-large';

/** What else a picture takes from the device. */
interface PictureSettings { reduce_motion: boolean; increase_contrast: boolean }

/** The app's previews with the look that the device has now. */
export type PreviewList = AppPreviews & { now: Required<LookArgs>; settings: PictureSettings };

/** The text size and the language are empty until someone chooses them. */
export function lookNow({ sim, hinge, preferences }: PreviewDevice): Required<LookArgs> {
  const display = (Object.keys(DISPLAYS) as DisplayName[]).find(name =>
    DISPLAYS[name].model === sim.model && (sim.model !== 'duo' || DISPLAYS[name].inner === hinge.inner))!;
  return { display, appearance: preferences.appearance, text_size: preferences.textSize, language: preferences.language };
}

/** Each picture of a screen that the Looks list has for a display. */
export function looks(language: string): { title: string; look: Required<Omit<LookArgs, 'display'>> }[] {
  const plain = { appearance: 'light', text_size: '', language: '' } as const;
  return [
    { title: 'Light', look: plain },
    { title: 'Dark', look: { ...plain, appearance: 'dark' } },
    { title: 'Large Text', look: { ...plain, text_size: LARGE_TEXT } },
    ...(language ? [{ title: languageName(language), look: { ...plain, language } }] : []),
  ];
}

const base = (language: string) => language.split('-')[0];

/** What the app is translated to, besides the language that it has without a choice. */
export function otherLanguages(languages: readonly string[], own: string): string[] {
  const shown = languages.find(language => base(language) === base(own)) ?? languages[0];
  return languages.filter(language => language !== shown && language !== 'Base');
}

export function languageName(language: string): string {
  try { return new Intl.DisplayNames(['en'], { type: 'language' }).of(language) ?? language; } catch { return language; }
}

/** Without a tag it is the browser's own. */
export function localeOf(tag: string) {
  const { language, script, region } = new Intl.Locale(tag || navigator.language);
  return { language: [language, script].filter(Boolean).join('-'), region: region ?? null };
}

/** What Language & Region asks for. A region alone keeps the language. */
export function languageFor(before: string, { language, region }: { language?: unknown; region?: unknown }): string {
  return [language || localeOf(before).language, region].filter(Boolean).join('-');
}

/** The device's preferences with what `args` change. */
export function preferencesFor(before: Preferences, args: Record<string, unknown>): Preferences {
  const next = { ...before };
  const { appearance, text_size: textSize, language } = args;
  if (appearance !== undefined) {
    if (appearance !== 'light' && appearance !== 'dark') throw new Error('Choose light or dark.');
    next.appearance = appearance;
  }
  if (textSize !== undefined) {
    if (textSize !== '' && !TEXT_SIZES.includes(String(textSize))) throw new Error('Choose one of these text sizes: ' + TEXT_SIZES.join(', ') + '.');
    next.textSize = String(textSize);
  }
  if (language !== undefined) {
    if (language !== '' && !/^[a-z]{2,3}(-[a-z0-9]{2,8})*$/i.test(String(language))) throw new Error('A language is a code such as fr or zh-Hans.');
    next.language = String(language);
  }
  return next;
}

export function displayOf(name: unknown) {
  if (typeof name !== 'string' || !Object.hasOwn(DISPLAYS, name)) throw new Error('Choose one of these displays: ' + Object.keys(DISPLAYS).join(', ') + '.');
  return DISPLAYS[name as DisplayName];
}
