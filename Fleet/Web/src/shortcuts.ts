import type { Destination } from './dashboard.ts';

const pageKeys = new Map([
  ['#macs', 'd'], ['#sessions', 's'], ['/#builds', 'b'], ['/#runs', 'r'], ['#resources', 'u'], ['/account', ','],
  ['/', 'f'], ['#profile', 'p'], ['#team', 't'], ['#defaults', 'a'], ['#tokens', 'k'], ['#hooks', 'w'],
]);

export function navigationKeys(links: Destination[]) {
  return links.flatMap(link => {
    const key = pageKeys.get(link.href);
    return key ? [{ ...link, key }] : [];
  });
}

export function pageKey(href: string) {
  return pageKeys.get(href)?.toUpperCase();
}

export function characterShortcut(event: Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'altKey' | 'metaKey' | 'shiftKey' | 'repeat' | 'isComposing' | 'defaultPrevented'>,
  pending: boolean, links: Destination[]) {
  if (event.ctrlKey || event.altKey || event.metaKey || event.isComposing || event.defaultPrevented || event.repeat) return null;
  if (event.key === '?') return 'help';
  if (event.shiftKey) return null;
  const key = event.key.toLowerCase();
  if (key === 'g') return 'prefix';
  if (!pending) return null;
  return navigationKeys(links).find(link => link.key === key)?.href ?? null;
}
