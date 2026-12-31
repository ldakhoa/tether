import { installMemoryStorage, requestedTab, requestedTheme } from '../demo/storage.ts';
import { initialSimulators, models, simulator, simulatorKey, type Simulators } from './simulators.ts';
import type { Source } from './preview.ts';
import { hostName } from './transport.ts';

let tab: Storage | undefined;
export let source: Source;
export let simulators: Simulators;
export let selection: string | null = null;
export let held = true;

export function select(id: string | null, inputHeld: boolean) {
  selection = id;
  held = inputHeld;
  if (id && simulators.items.some(sim => sim.id === id)) {
    simulators.selected = id;
    persist();
  }
}

export function prepare(app: Source) {
  source = app;
  let saved = null;
  try {
    tab = window.sessionStorage;
    saved = tab.getItem(simulatorKey(app) + '.live');
  } catch { /* A browser can disallow storage. */ }
  simulators = initialSimulators(app, '', saved, true);
  if (!saved) {
    for (const model of ['phone', 'duo', 'tablet'] as const) {
      if (model !== app.device) simulators.items.push(simulator('sim-' + crypto.randomUUID(), model, models[model], app.kind));
    }
  }
  installMemoryStorage({
    deviceId: simulators.selected, hostName, theme: requestedTheme(), tab: requestedTab(),
  });
}

export function persist() {
  try { tab?.setItem(simulatorKey(source) + '.live', JSON.stringify(simulators)); }
  catch { /* The list still works for the life of the page. */ }
}

export const frozen = new Map<string, string>();

export function rememberReview(deviceId: string, image: string) {
  frozen.set(deviceId, image);
}
