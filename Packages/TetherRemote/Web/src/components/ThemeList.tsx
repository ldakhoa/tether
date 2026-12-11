// The theme list in Settings ▸ Appearance: every theme with a small swatch of its colours, the
// default first, as the Mac's Appearance pane lists them. Choosing one applies it at once; the
// arrow keys move the choice, as in a radio group.

import { Moon, Sun } from 'lucide-react';
import { useRef } from 'react';
import type { CSSProperties, KeyboardEvent } from 'react';
import {
  PAGE_THEMES,
  currentSystemScheme,
  resolvePageTheme,
  themeSchemes,
  themeSwatch,
} from '../lib/pageTheme.ts';
import type { PageTheme, ThemeMode } from '../lib/pageTheme.ts';

function schemesLabel(theme: PageTheme): string {
  const schemes = themeSchemes(theme);
  if (schemes.length === 2) return 'Light and dark';
  return schemes[0] === 'light' ? 'Light only' : 'Dark only';
}

export function ThemeList({ themeId, themeMode, onChange }: {
  themeId: string;
  themeMode: ThemeMode;
  onChange: (id: string) => void;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  // Swatches show the appearance the page shows, as the Mac's cards do.
  const scheme = resolvePageTheme(themeId, themeMode, currentSystemScheme()).scheme;
  const selectedIndex = Math.max(0, PAGE_THEMES.findIndex((theme) => theme.id === themeId));

  function handleKey(event: KeyboardEvent<HTMLDivElement>) {
    // Two columns when the list is wide enough: up and down move by a row of the grid.
    const columns = listRef.current && getComputedStyle(listRef.current).gridTemplateColumns.split(' ').length || 1;
    let next = selectedIndex;
    if (event.key === 'ArrowRight') next += 1;
    else if (event.key === 'ArrowLeft') next -= 1;
    else if (event.key === 'ArrowDown') next += columns;
    else if (event.key === 'ArrowUp') next -= columns;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = PAGE_THEMES.length - 1;
    else return;
    event.preventDefault();
    const target = PAGE_THEMES[Math.min(PAGE_THEMES.length - 1, Math.max(0, next))];
    if (!target) return;
    onChange(target.id);
    listRef.current?.querySelector<HTMLElement>(`[data-theme-id="${target.id}"]`)?.focus();
  }

  return (
    <div ref={listRef} className="theme-list" role="radiogroup" aria-label="Theme" onKeyDown={handleKey}>
      {PAGE_THEMES.map((theme, index) => {
        const selected = index === selectedIndex;
        const swatch = themeSwatch(theme, scheme);
        // Custom properties through React's style object, which writes them with the CSSOM.
        const colours = {
          '--swatch-background': swatch.background,
          '--swatch-sidebar': swatch.sidebar,
          '--swatch-text': swatch.text,
          '--swatch-accent': swatch.accent,
        } as CSSProperties;
        return (
          <button
            key={theme.id}
            type="button"
            role="radio"
            className="theme-row"
            data-theme-id={theme.id}
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(theme.id)}
          >
            <span className="theme-swatch" style={colours} aria-hidden>
              <span className="theme-swatch-sidebar" />
              <span className="theme-swatch-lines">
                <span className="theme-swatch-text" />
                <span className="theme-swatch-accent" />
              </span>
            </span>
            <span className="truncate min-w-0 flex-1">
              {theme.name}
              <span className="sr-only">, {schemesLabel(theme)}</span>
            </span>
            <span className="theme-schemes" aria-hidden>
              {themeSchemes(theme).map((each) => (each === 'light'
                ? <Sun key={each} className="w-3 h-3" strokeWidth={1.8} />
                : <Moon key={each} className="w-3 h-3" strokeWidth={1.8} />))}
            </span>
          </button>
        );
      })}
    </div>
  );
}
