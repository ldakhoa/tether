// The shape of the built-in themes the page shares with the Mac app (`themes.generated.ts`), kept
// apart so the generated file needs nothing else.

/** The colour tokens of Packages/TetherTheme (`ThemeToken`); each is a CSS variable of the same
 * name in kebab case (`windowBackground` is `--window-background`). */
export const THEME_TOKENS = [
  'windowBackground',
  'sidebarBackground',
  'elevatedBackground',
  'canvasBackground',
  'primaryText',
  'secondaryText',
  'tertiaryText',
  'separator',
  'strongSeparator',
  'accent',
  'accentText',
  'onAccent',
  'selection',
  'controlFill',
  'hoverFill',
  'pressedFill',
  'success',
  'warning',
  'error',
] as const;

export type ThemeToken = typeof THEME_TOKENS[number];

/** An appearance a theme can have. */
export type ThemeScheme = 'light' | 'dark';

/** One appearance of a theme, every token resolved to `#rrggbb` or `#rrggbbaa`. */
export interface ThemeVariant {
  /** A name for this appearance when it differs from the theme's, such as "Dawn". */
  variantName?: string;
  /** The Mac paints the sidebar solid instead of tinting its translucent material. The page's
   * sidebar is always solid, so it does not use this. */
  opaqueSidebar: boolean;
  tokens: Readonly<Record<ThemeToken, string>>;
}

/** A built-in theme: at least one of `light` and `dark`. */
export interface BuiltInTheme {
  id: string;
  name: string;
  light?: ThemeVariant;
  dark?: ThemeVariant;
}
