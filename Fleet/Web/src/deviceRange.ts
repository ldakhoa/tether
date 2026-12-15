// The dashboard may regroup or filter rows between clicks. Anchor by device identity.
export function deviceRange(visible: string[], anchor: string, target: string) {
  const start = visible.indexOf(anchor);
  const end = visible.indexOf(target);
  if (start < 0 || end < 0) return [target];
  return visible.slice(Math.min(start, end), Math.max(start, end) + 1);
}
