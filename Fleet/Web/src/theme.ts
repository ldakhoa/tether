import { LiveStore } from '../../../Packages/TetherWebShared/liveStore.ts';

export type Theme = 'system' | 'light' | 'dark';
const key = 'tether.fleet.theme';
export const theme = new LiveStore<Theme>('system');

function apply(value: string | null) {
  const next = value === 'light' || value === 'dark' ? value : 'system';
  if (next === 'system') delete document.documentElement.dataset.fleetTheme;
  else document.documentElement.dataset.fleetTheme = next;
  theme.set(next);
}

export function initializeTheme() {
  function refresh() {
    try { apply(localStorage.getItem(key)); } catch { /* Keep the current page preference. */ }
  }
  refresh();
  window.addEventListener('storage', event => {
    if (event.key === key || event.key === null) refresh();
  });
  window.addEventListener('pageshow', event => { if (event.persisted) refresh(); });
}

export function setTheme(next: Theme) {
  apply(next);
  try {
    if (next === 'system') localStorage.removeItem(key);
    else localStorage.setItem(key, next);
    return true;
  } catch {
    return false;
  }
}
