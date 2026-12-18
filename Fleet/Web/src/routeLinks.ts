/**
 * The dashboard's own links to one build or run carry the id in the query (`/?build=12#builds`,
 * `/?run=<id>#runs`). People also write the path form by hand (`/#builds/12`, `/#runs/<id>`), which
 * would open the Devices list without a word. Map it to the real link, so the build or run page
 * answers, or says that the build or run is no longer available.
 */
export function pathLink(hash: string): string | null {
  const match = /^#(builds|runs)\/([^/?#\s]+)\/?$/.exec(hash);
  if (!match) return null;
  const [, page, id] = match;
  let value: string;
  try { value = decodeURIComponent(id); } catch { return null; }
  const query = new URLSearchParams({ [page === 'builds' ? 'build' : 'run']: value });
  return `/?${query}#${page}`;
}
