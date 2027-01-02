// Counts what becomes of the simulators while the app's source stays as it is, such as another preview
// on one of them. An agent changes them too, and the inspector then reads again what it shows.
let count = 0;
const listeners = new Set<() => void>();

export const deviceChanges = () => count;

export function onDeviceChange(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function deviceChanged() {
  count += 1;
  for (const listener of listeners) listener();
}
