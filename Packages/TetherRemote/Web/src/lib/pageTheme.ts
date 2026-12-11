// The page's colour themes: the default (the page's own colours in style.css, which follow the
// Mac's system look) and the Mac app's built-in themes, generated from the same catalogue
// (`themes.generated.ts`). A theme is chosen in Settings ▸ Appearance and kept in this browser.
//
// A built-in theme sets each token as a CSS variable on the root element (`--window-background`
// and so on); style.css derives the rest of the page's colours from those under
// `:root[data-palette]`. `data-theme` always names the appearance shown while a built-in theme is
// on, so the light and dark rules (shadows, `color-scheme`, the 3D device's lighting) follow it.
//
// As on the Mac, System/Light/Dark chooses the appearance of a theme that has both; a theme with
// only one shows it whatever that choice.

import { BUILT_IN_THEMES } from './themes.generated.ts';
import { THEME_TOKENS } from './themeTypes.ts';
import type { ThemeScheme, ThemeToken, ThemeVariant } from './themeTypes.ts';

export type { ThemeScheme, ThemeToken, ThemeVariant } from './themeTypes.ts';

/** What the person chose: follow the system, or always light or dark. */
export type ThemeMode = 'system' | 'light' | 'dark';

/** The default theme: the page's own colours, in both appearances. */
export const DEFAULT_THEME_ID = 'system';

/** Where the choices are kept, beside the page's other settings. */
export const THEME_MODE_KEY = 'tether.remote.themeMode';
export const THEME_ID_KEY = 'tether.remote.theme';

/** A theme as the Settings window lists it. The default has no variants: style.css holds them. */
export interface PageTheme {
  id: string;
  name: string;
  isDefault: boolean;
  light?: ThemeVariant;
  dark?: ThemeVariant;
}

/** Every theme, the default first and then the rest by name, as on the Mac. */
export const PAGE_THEMES: readonly PageTheme[] = [
  { id: DEFAULT_THEME_ID, name: 'System', isDefault: true },
  ...BUILT_IN_THEMES.map((theme) => ({ ...theme, isDefault: false })),
];

const DEFAULT_THEME = PAGE_THEMES[0]!;

/** The theme with this id, or the default when there is none (a theme removed since). */
export function themeById(id: string | null | undefined): PageTheme {
  return PAGE_THEMES.find((theme) => theme.id === id) ?? DEFAULT_THEME;
}

/** The appearances a theme has, light first. */
export function themeSchemes(theme: PageTheme): ThemeScheme[] {
  if (theme.isDefault) return ['light', 'dark'];
  return (['light', 'dark'] as const).filter((scheme) => theme[scheme] !== undefined);
}

/** The only appearance of a theme that has one, else `null`. */
export function onlyScheme(theme: PageTheme): ThemeScheme | null {
  const schemes = themeSchemes(theme);
  return schemes.length === 1 ? schemes[0]! : null;
}

/** A theme in the appearance it shows. */
export interface ResolvedPageTheme {
  theme: PageTheme;
  scheme: ThemeScheme;
  /** The tokens to set; `null` for the default theme, whose colours are style.css's own. */
  variant: ThemeVariant | null;
}

/** The theme `id` in the appearance `mode` asks for (`system` meaning `systemScheme`), or in its
 * only appearance when it has one. */
export function resolvePageTheme(id: string | null | undefined, mode: ThemeMode, systemScheme: ThemeScheme): ResolvedPageTheme {
  const theme = themeById(id);
  const requested = mode === 'system' ? systemScheme : mode;
  if (theme.isDefault) return { theme, scheme: requested, variant: null };
  const scheme = theme[requested] ? requested : onlyScheme(theme) ?? requested;
  return { theme, scheme, variant: theme[scheme] ?? null };
}

/** The display name of a theme in an appearance, such as "Rosé Pine Dawn". */
export function variantDisplayName(theme: PageTheme, scheme: ThemeScheme): string {
  const variantName = theme[scheme]?.variantName;
  if (!variantName || theme.name.toLowerCase().includes(variantName.toLowerCase())) return theme.name;
  return `${theme.name} ${variantName}`;
}

/** The line under the appearance choice, as the Mac's Settings words it. */
export function appearanceNote(theme: PageTheme): string {
  const only = onlyScheme(theme);
  if (only && !theme.isDefault) {
    return `${theme.name} has only a ${only} appearance, so the page stays ${only} while it is selected.`;
  }
  const light = theme.light?.variantName;
  const dark = theme.dark?.variantName;
  if (light && dark) return `${theme.name} uses ${light} in light mode and ${dark} in dark mode.`;
  return 'Themes with both appearances follow this setting.';
}

/** The CSS variable of a token: `windowBackground` is `--window-background`. */
export function cssVariable(token: ThemeToken): string {
  return `--${token.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`)}`;
}

/** The tokens a theme's card in Settings ▸ Appearance draws its miniature window with, as the
 * Mac's `ThemePreview` uses them. */
export const PREVIEW_TOKENS = [
  'windowBackground',
  'sidebarBackground',
  'canvasBackground',
  'elevatedBackground',
  'primaryText',
  'secondaryText',
  'tertiaryText',
  'separator',
  'accent',
  'onAccent',
  'selection',
  'success',
  'warning',
  'error',
] as const satisfies readonly ThemeToken[];

export type PreviewToken = typeof PREVIEW_TOKENS[number];

/** The colours of a theme's miniature, by token. */
export type ThemePreviewColours = Readonly<Record<PreviewToken, string>>;

/** The default theme's miniature: style.css's own colours for the same tokens. */
const DEFAULT_PREVIEW_COLOURS: Readonly<Record<ThemeScheme, ThemePreviewColours>> = {
  light: {
    windowBackground: '#f5f5f7',
    sidebarBackground: '#f3f3f5',
    canvasBackground: '#ffffff',
    elevatedBackground: '#ffffff',
    primaryText: 'rgb(0 0 0 / 0.88)',
    secondaryText: 'rgb(0 0 0 / 0.52)',
    tertiaryText: 'rgb(0 0 0 / 0.28)',
    separator: 'rgb(0 0 0 / 0.085)',
    accent: '#007aff',
    onAccent: '#ffffff',
    selection: 'rgb(0 0 0 / 0.065)',
    success: '#28cd41',
    warning: '#ff9500',
    error: '#ff3b30',
  },
  dark: {
    windowBackground: '#222224',
    sidebarBackground: '#222224',
    canvasBackground: '#1a1a1c',
    elevatedBackground: '#2c2c2f',
    primaryText: 'rgb(255 255 255 / 0.92)',
    secondaryText: 'rgb(255 255 255 / 0.56)',
    tertiaryText: 'rgb(255 255 255 / 0.28)',
    separator: 'rgb(255 255 255 / 0.08)',
    accent: '#0a84ff',
    onAccent: '#ffffff',
    selection: 'rgb(255 255 255 / 0.09)',
    success: '#30d158',
    warning: '#ff9f0a',
    error: '#ff453a',
  },
};

/** A theme's miniature colours in the appearance `scheme`, or in its only one. */
export function themePreviewColours(theme: PageTheme, scheme: ThemeScheme): ThemePreviewColours {
  const variant = theme[scheme] ?? theme[onlyScheme(theme) ?? scheme];
  if (!variant) return DEFAULT_PREVIEW_COLOURS[scheme];
  const colours = {} as Record<PreviewToken, string>;
  for (const token of PREVIEW_TOKENS) colours[token] = variant.tokens[token];
  return colours;
}

/** Text folded for matching: lower case, without accents, so "rose" finds "Rosé Pine". */
function folded(text: string): string {
  return text.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();
}

/** The themes whose name or id contains `query`, ignoring case and accents, in their order; all of
 * them when the query is blank. */
export function filterThemes(themes: readonly PageTheme[], query: string): readonly PageTheme[] {
  const needle = folded(query.trim());
  if (!needle) return themes;
  return themes.filter((theme) => folded(theme.name).includes(needle) || folded(theme.id).includes(needle));
}

/** Where a key moves the choice in a grid of `count` cards laid out in `columns` columns: the
 * arrows move by one card or one row, Home and End to the first and last. Returns `null` for
 * other keys. With nothing chosen (`index` −1, the chosen theme is filtered out), any of these
 * keys chooses the first card. A move past the edge stays where it is. */
export function themeGridMove(index: number, key: string, columns: number, count: number): number | null {
  const steps: Record<string, number> = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: columns, ArrowUp: -columns };
  if (count === 0) return null;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  const step = steps[key];
  if (step === undefined) return null;
  if (index < 0) return 0;
  const next = index + step;
  return next >= 0 && next < count ? next : index;
}

// MARK: Storage

/** Something like `localStorage`; reading or writing it may throw. */
interface KeyValueStore {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function storage(): KeyValueStore | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** The kept choices: an appearance and a theme id that exists, else the defaults. */
export function readThemeSettings(store: KeyValueStore | null = storage()): { themeId: string; mode: ThemeMode } {
  let mode: ThemeMode = 'system';
  let themeId = DEFAULT_THEME_ID;
  try {
    const rawMode = store?.getItem(THEME_MODE_KEY);
    if (rawMode === 'light' || rawMode === 'dark' || rawMode === 'system') mode = rawMode;
    themeId = themeById(store?.getItem(THEME_ID_KEY)).id;
  } catch {
    // Storage unavailable: the defaults.
  }
  return { themeId, mode };
}

function writeThemeSettings(themeId: string, mode: ThemeMode, store: KeyValueStore | null = storage()) {
  try {
    store?.setItem(THEME_ID_KEY, themeId);
    store?.setItem(THEME_MODE_KEY, mode);
  } catch {
    // The choice lasts for this page only.
  }
}

// MARK: Applying

/** Shows `resolved` on `root`: the token variables of a built-in theme, or none for the default.
 * Writes through the CSSOM, which the page's style policy allows (it forbids only inline `style`
 * attributes in markup). */
export function applyResolvedTheme(root: HTMLElement, resolved: ResolvedPageTheme, mode: ThemeMode) {
  const { variant } = resolved;
  if (!variant) {
    if (mode === 'system') delete root.dataset.theme;
    else root.dataset.theme = mode;
    delete root.dataset.palette;
    for (const token of THEME_TOKENS) root.style.removeProperty(cssVariable(token));
    return;
  }
  for (const token of THEME_TOKENS) root.style.setProperty(cssVariable(token), variant.tokens[token]);
  root.dataset.theme = resolved.scheme;
  root.dataset.palette = resolved.theme.id;
}

/** The appearance the system asks for. */
export function currentSystemScheme(): ThemeScheme {
  if (typeof globalThis.matchMedia !== 'function') return 'dark';
  return globalThis.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
}

let current: { themeId: string; mode: ThemeMode } | null = null;

function applyCurrent() {
  const root = globalThis.document?.documentElement;
  if (!root || !current) return;
  applyResolvedTheme(root, resolvePageTheme(current.themeId, current.mode, currentSystemScheme()), current.mode);
}

/** Applies the kept theme before the page's first paint, and again when the system's appearance
 * changes. Called once, by `themeBoot.ts`. */
export function startPageTheme() {
  if (current) return;
  current = readThemeSettings();
  applyCurrent();
  if (typeof globalThis.matchMedia === 'function') {
    globalThis.matchMedia('(prefers-color-scheme: light)').addEventListener('change', applyCurrent);
  }
}

/** Shows and keeps a new choice. */
export function setPageTheme(themeId: string, mode: ThemeMode) {
  current = { themeId: themeById(themeId).id, mode };
  writeThemeSettings(current.themeId, mode);
  applyCurrent();
}
