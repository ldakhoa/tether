import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  DEFAULT_THEME_ID,
  PAGE_THEMES,
  THEME_ID_KEY,
  THEME_MODE_KEY,
  appearanceNote,
  applyResolvedTheme,
  cssVariable,
  onlyScheme,
  readThemeSettings,
  resolvePageTheme,
  themeById,
  filterThemes,
  themeGridMove,
  themePreviewColours,
  PREVIEW_TOKENS,
  variantDisplayName,
} from '../../Web/src/lib/pageTheme.ts';
import { THEME_TOKENS } from '../../Web/src/lib/themeTypes.ts';

const HEX = /^#[0-9a-f]{6}([0-9a-f]{2})?$/;

function memoryStore(values: Record<string, string>) {
  return {
    getItem: (key: string) => values[key] ?? null,
    setItem: (key: string, value: string) => { values[key] = value; },
  };
}

test('the default theme comes first, then the Mac’s built-in themes, each once', () => {
  assert.equal(PAGE_THEMES[0]?.id, DEFAULT_THEME_ID);
  assert.equal(PAGE_THEMES[0]?.isDefault, true);
  const ids = PAGE_THEMES.map((theme) => theme.id);
  assert.equal(new Set(ids).size, ids.length);
  // 27 catalogue palettes and the two Rosé Pine themes, as on the Mac.
  assert.equal(PAGE_THEMES.length, 30);
  for (const id of ['dracula', 'nord', 'proof', 'rose-pine', 'rose-pine-moon', 'solarized', 'tokyo-night']) {
    assert.ok(ids.includes(id), id);
  }
});

test('every built-in theme defines every token in each appearance it has', () => {
  for (const theme of PAGE_THEMES.filter((each) => !each.isDefault)) {
    assert.ok(theme.light || theme.dark, `${theme.id} has no appearance`);
    for (const variant of [theme.light, theme.dark]) {
      if (!variant) continue;
      assert.deepEqual(Object.keys(variant.tokens).sort(), [...THEME_TOKENS].sort(), theme.id);
      for (const token of THEME_TOKENS) assert.match(variant.tokens[token], HEX, `${theme.id} ${token}`);
    }
  }
});

test('every token is a variable style.css declares for the default theme', () => {
  const css = readFileSync(new URL('../../Web/src/style.css', import.meta.url), 'utf8');
  for (const token of THEME_TOKENS) {
    assert.ok(css.includes(`${cssVariable(token)}:`), `${cssVariable(token)} is not declared`);
  }
  assert.equal(cssVariable('windowBackground'), '--window-background');
  assert.equal(cssVariable('onAccent'), '--on-accent');
});

test('a theme with both appearances follows the appearance choice and the system', () => {
  assert.equal(resolvePageTheme('solarized', 'system', 'light').scheme, 'light');
  const dark = resolvePageTheme('rose-pine', 'system', 'dark');
  assert.equal(dark.scheme, 'dark');
  assert.equal(dark.variant, themeById('rose-pine').dark);
  assert.equal(resolvePageTheme('rose-pine', 'light', 'dark').variant, themeById('rose-pine').light);
  assert.equal(variantDisplayName(themeById('rose-pine'), 'light'), 'Rosé Pine Dawn');
  assert.equal(variantDisplayName(themeById('rose-pine-moon'), 'dark'), 'Rosé Pine Moon');
  assert.equal(appearanceNote(themeById('rose-pine')), 'Rosé Pine uses Dawn in light mode and Main in dark mode.');
});

test('a theme with one appearance shows it whatever the choice, as on the Mac', () => {
  const dracula = themeById('dracula');
  assert.equal(onlyScheme(dracula), 'dark');
  for (const mode of ['system', 'light', 'dark'] as const) {
    assert.equal(resolvePageTheme('dracula', mode, 'light').scheme, 'dark');
    assert.equal(resolvePageTheme('proof', mode, 'dark').scheme, 'light');
  }
  assert.match(appearanceNote(dracula), /only a dark appearance/);
  assert.equal(themePreviewColours(dracula, 'light').windowBackground, dracula.dark?.tokens.windowBackground);
});

test('the default theme keeps the page’s own colours in either appearance', () => {
  const resolved = resolvePageTheme(DEFAULT_THEME_ID, 'dark', 'light');
  assert.equal(resolved.scheme, 'dark');
  assert.equal(resolved.variant, null);
  assert.equal(onlyScheme(themeById(DEFAULT_THEME_ID)), null);
});

test('kept choices are read back, and a theme that no longer exists falls back to the default', () => {
  assert.deepEqual(
    readThemeSettings(memoryStore({ [THEME_ID_KEY]: 'nord', [THEME_MODE_KEY]: 'dark' })),
    { themeId: 'nord', mode: 'dark' },
  );
  assert.deepEqual(
    readThemeSettings(memoryStore({ [THEME_ID_KEY]: 'a-theme-since-removed', [THEME_MODE_KEY]: 'sepia' })),
    { themeId: DEFAULT_THEME_ID, mode: 'system' },
  );
  assert.deepEqual(readThemeSettings(memoryStore({})), { themeId: DEFAULT_THEME_ID, mode: 'system' });
  const broken = { getItem: () => { throw new Error('denied'); }, setItem: () => {} };
  assert.deepEqual(readThemeSettings(broken), { themeId: DEFAULT_THEME_ID, mode: 'system' });
  // An unknown id resolves to the default rather than failing.
  assert.equal(resolvePageTheme('missing', 'light', 'light').theme.id, DEFAULT_THEME_ID);
});

function fakeRoot() {
  const properties = new Map<string, string>();
  return {
    dataset: {} as Record<string, string | undefined>,
    style: {
      setProperty: (name: string, value: string) => { properties.set(name, value); },
      removeProperty: (name: string) => { properties.delete(name); return ''; },
    },
    properties,
  };
}

test('a built-in theme sets every token and names its appearance; the default clears them', () => {
  const root = fakeRoot();
  const element = root as unknown as HTMLElement;
  applyResolvedTheme(element, resolvePageTheme('dracula', 'system', 'light'), 'system');
  assert.equal(root.dataset.theme, 'dark');
  assert.equal(root.dataset.palette, 'dracula');
  assert.equal(root.properties.size, THEME_TOKENS.length);
  assert.equal(root.properties.get('--accent'), themeById('dracula').dark?.tokens.accent);

  applyResolvedTheme(element, resolvePageTheme(DEFAULT_THEME_ID, 'system', 'light'), 'system');
  assert.equal(root.dataset.theme, undefined);
  assert.equal(root.dataset.palette, undefined);
  assert.equal(root.properties.size, 0);

  applyResolvedTheme(element, resolvePageTheme(DEFAULT_THEME_ID, 'light', 'dark'), 'light');
  assert.equal(root.dataset.theme, 'light');
});

test('a card’s miniature takes every colour it draws from the theme, or from the page for the default', () => {
  const nord = themeById('nord');
  const colours = themePreviewColours(nord, 'dark');
  for (const token of PREVIEW_TOKENS) assert.equal(colours[token], nord.dark?.tokens[token], token);
  for (const scheme of ['light', 'dark'] as const) {
    const fallback = themePreviewColours(themeById(DEFAULT_THEME_ID), scheme);
    assert.deepEqual(Object.keys(fallback).sort(), [...PREVIEW_TOKENS].sort());
  }
  assert.notEqual(
    themePreviewColours(themeById(DEFAULT_THEME_ID), 'light').windowBackground,
    themePreviewColours(themeById(DEFAULT_THEME_ID), 'dark').windowBackground,
  );
});

test('the theme search matches names and ids, ignoring case and accents', () => {
  assert.equal(filterThemes(PAGE_THEMES, ''), PAGE_THEMES);
  assert.equal(filterThemes(PAGE_THEMES, '   '), PAGE_THEMES);
  assert.deepEqual(filterThemes(PAGE_THEMES, 'DRAC').map((theme) => theme.id), ['dracula']);
  const rose = filterThemes(PAGE_THEMES, 'rose').map((theme) => theme.id);
  assert.ok(rose.includes('rose-pine') && rose.includes('rose-pine-moon'));
  assert.deepEqual(filterThemes(PAGE_THEMES, 'no such theme'), []);
});

test('the arrow keys move through the grid by a card or a row, and stop at its edges', () => {
  // Ten cards in three columns.
  assert.equal(themeGridMove(4, 'ArrowRight', 3, 10), 5);
  assert.equal(themeGridMove(4, 'ArrowLeft', 3, 10), 3);
  assert.equal(themeGridMove(4, 'ArrowDown', 3, 10), 7);
  assert.equal(themeGridMove(4, 'ArrowUp', 3, 10), 1);
  assert.equal(themeGridMove(8, 'ArrowDown', 3, 10), 8);
  assert.equal(themeGridMove(0, 'ArrowLeft', 3, 10), 0);
  assert.equal(themeGridMove(4, 'Home', 3, 10), 0);
  assert.equal(themeGridMove(4, 'End', 3, 10), 9);
  assert.equal(themeGridMove(-1, 'ArrowDown', 3, 10), 0);
  assert.equal(themeGridMove(4, 'Enter', 3, 10), null);
  assert.equal(themeGridMove(0, 'ArrowRight', 3, 0), null);
});
