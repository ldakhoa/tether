// The theme picker in Settings ▸ Appearance, laid out as the Mac's Appearance pane lays it out: a
// "Theme" heading with a search field, then a grid of cards, each a miniature Tether window drawn
// in that theme's colours with the theme's name and appearances under it. Choosing a card applies
// the theme at once; the grid is a radio group, so the arrow keys move the choice by a card or a
// row of the grid as it is laid out.

import { Moon, Sun } from 'lucide-react';
import { useId, useRef, useState } from 'react';
import type { CSSProperties, KeyboardEvent } from 'react';
import {
  PAGE_THEMES,
  PREVIEW_TOKENS,
  cssVariable,
  currentSystemScheme,
  filterThemes,
  resolvePageTheme,
  themeGridMove,
  themePreviewColours,
  themeSchemes,
} from '../lib/pageTheme.ts';
import type { PageTheme, ThemeMode } from '../lib/pageTheme.ts';
import { MacFilterField } from '../ui/MacControls.tsx';

function schemesLabel(theme: PageTheme): string {
  const schemes = themeSchemes(theme);
  if (schemes.length === 2) return 'light and dark';
  return schemes[0] === 'light' ? 'light only' : 'dark only';
}

export function ThemeGrid({ themeId, themeMode, onChange }: {
  themeId: string;
  themeMode: ThemeMode;
  onChange: (id: string) => void;
}) {
  const [query, setQuery] = useState('');
  const gridRef = useRef<HTMLDivElement>(null);
  const headingId = useId();
  const themes = filterThemes(PAGE_THEMES, query);
  // Miniatures show the appearance the page shows, as the Mac's cards do.
  const scheme = resolvePageTheme(themeId, themeMode, currentSystemScheme()).scheme;
  const selectedIndex = themes.findIndex((theme) => theme.id === themeId);
  // The card that takes Tab: the chosen one, or the first when the search hides the chosen one.
  const tabIndexHolder = selectedIndex >= 0 ? selectedIndex : 0;

  function handleKey(event: KeyboardEvent<HTMLDivElement>) {
    // The grid's real column count, which follows the pane's width.
    const grid = gridRef.current;
    const columns = (grid && getComputedStyle(grid).gridTemplateColumns.split(' ').length) || 1;
    const next = themeGridMove(selectedIndex, event.key, columns, themes.length);
    if (next === null) return;
    event.preventDefault();
    const target = themes[next];
    if (!target) return;
    if (target.id !== themeId) onChange(target.id);
    grid?.querySelector<HTMLElement>(`[data-theme-id="${target.id}"]`)?.focus();
  }

  return (
    <section className="theme-section" aria-labelledby={headingId}>
      <div className="theme-section-header">
        <h3 id={headingId} className="settings-heading">Theme</h3>
        <div className="theme-search">
          <MacFilterField
            value={query}
            placeholder="Search Themes"
            ariaLabel="Search Themes"
            onChange={setQuery}
          />
        </div>
      </div>
      {themes.length === 0 ? (
        <p className="theme-empty">No themes match “{query.trim()}”.</p>
      ) : (
        <div
          ref={gridRef}
          className="theme-grid"
          role="radiogroup"
          aria-labelledby={headingId}
          onKeyDown={handleKey}
        >
          {themes.map((theme, index) => (
            <ThemeCard
              key={theme.id}
              theme={theme}
              selected={index === selectedIndex}
              focusable={index === tabIndexHolder}
              colours={themePreviewColours(theme, scheme)}
              onSelect={() => onChange(theme.id)}
            />
          ))}
        </div>
      )}
    </section>
  );
}

function ThemeCard({ theme, selected, focusable, colours, onSelect }: {
  theme: PageTheme;
  selected: boolean;
  focusable: boolean;
  colours: ReturnType<typeof themePreviewColours>;
  onSelect: () => void;
}) {
  // The theme's colours as custom properties (`--preview-window-background` and so on), set
  // through React's style object, which writes them with the CSSOM: the page's style policy
  // forbids inline style attributes in markup.
  const style: Record<string, string> = {};
  for (const token of PREVIEW_TOKENS) style[`--preview-${cssVariable(token).slice(2)}`] = colours[token];
  return (
    <button
      type="button"
      role="radio"
      className="theme-card"
      data-theme-id={theme.id}
      aria-checked={selected}
      tabIndex={focusable ? 0 : -1}
      onClick={onSelect}
    >
      <span className="theme-card-ring">
        <ThemeMiniature style={style as CSSProperties} />
      </span>
      <span className="theme-card-label">
        <span className="theme-card-name">
          {theme.name}
          <span className="sr-only">, {schemesLabel(theme)}</span>
        </span>
        <span className="theme-card-schemes" aria-hidden>
          {themeSchemes(theme).map((each) => (each === 'light'
            ? <Sun key={each} className="w-3 h-3" strokeWidth={1.8} />
            : <Moon key={each} className="w-3 h-3" strokeWidth={1.8} />))}
        </span>
      </span>
    </button>
  );
}

/** A miniature Tether window: the sidebar with a selected row and two more, the canvas with a
 * phone, and the inspector with lines of text, a switch, three status dots and a button. Drawn
 * at 240 × 150 units and scaled with the card (style.css's `--u`), like the Mac's `ThemePreview`.
 * Decorative: the card's label describes the theme. */
function ThemeMiniature({ style }: { style: CSSProperties }) {
  return (
    <span className="theme-preview" style={style} aria-hidden>
      <span className="theme-preview-window">
        <span className="theme-preview-sidebar">
          <span className="theme-preview-title" />
          {[30, 24, 34].map((width, index) => (
            <span key={width} className="theme-preview-row" data-selected={index === 0 || undefined}>
              <span className="theme-preview-dot" />
              <span className="theme-preview-line" data-width={width} />
            </span>
          ))}
        </span>
        <span className="theme-preview-canvas">
          <span className="theme-preview-phone">
            <span className="theme-preview-screen">
              <span className="theme-preview-hero" />
              <span className="theme-preview-bar" />
              <span className="theme-preview-bar" />
              <span className="theme-preview-bar" />
            </span>
            <span className="theme-preview-island" />
          </span>
        </span>
        <span className="theme-preview-inspector">
          <span className="theme-preview-line" data-width={26} />
          <span className="theme-preview-line theme-preview-secondary" data-width={20} />
          <span className="theme-preview-setting">
            <span className="theme-preview-line theme-preview-secondary" data-width={14} />
            <span className="theme-preview-switch" />
          </span>
          <span className="theme-preview-dots">
            <span data-status="success" />
            <span data-status="warning" />
            <span data-status="error" />
          </span>
          <span className="theme-preview-button" />
        </span>
      </span>
    </span>
  );
}
