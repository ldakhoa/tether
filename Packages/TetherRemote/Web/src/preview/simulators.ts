// Each item is a browser simulator in this tab. The immutable app and notices
// stay together on the preview server. Installation stores just the build ID.
import { nameProblem, type SimulatorCatalog } from '../lib/newSimulator.ts';
import type { Device } from '../types.ts';
import { displaySearch, runnerControls, type DeviceSize, type Source } from './preview.ts';

export const models = { duo: 'iPhone Duo', phone: 'iPhone', tablet: 'iPad' } as const;
export const previewCatalog: SimulatorCatalog = {
  models: [
    { id: 'duo', name: models.duo, platform: 'iOS', runtimes: ['web'] },
    { id: 'phone', name: models.phone, platform: 'iOS', runtimes: ['web'] },
    { id: 'tablet', name: models.tablet, platform: 'iPadOS', runtimes: ['web'] },
  ],
  runtimes: [{ id: 'web', name: 'Browser · WebAssembly', platform: 'Web', version: '1' }],
};

export interface Simulator {
  id: string;
  name: string;
  model: DeviceSize;
  folded: boolean;
  landscape: boolean;
  frame: boolean;
  phase: 'shutdown' | 'idle' | 'running';
  installed: string | null;
  generation: number;
  // Changes in the viewer update the next launch and review, never the live src.
  search: string;
  launchSearch: string;
}

export interface Simulators {
  selected: string;
  items: Simulator[];
}

function isModel(model: string): model is DeviceSize {
  return model === 'phone' || model === 'tablet' || model === 'duo';
}

function swiftPreset(model: DeviceSize) {
  if (model === 'duo') return '?device=foldable&orientation=landscapeLeft&fold=open';
  if (model === 'tablet') return '?device=tablet&orientation=portrait';
  return '';
}

export function swiftDisplay(search: string) {
  const params = new URLSearchParams(search);
  switch (params.get('device')) {
    case 'foldable': return 'iPhone Duo · ' + (params.get('fold') === 'folded' ? 'Cover' : 'Inner');
    case 'tablet': return models.tablet;
    case 'window': return 'Full window';
    case 'phone': case null: return models.phone;
    default: return 'SwiftUI viewer';
  }
}

export function simulator(id: string, model: string, name: string, source: Source): Simulator {
  if (!isModel(model) || nameProblem(name)) throw new Error('Choose a device and a valid simulator name.');
  return {
    id, model, name, phase: 'shutdown', installed: null, folded: false, landscape: model === 'duo',
    frame: true, generation: 0, search: runnerControls(source) ? swiftPreset(model) : '', launchSearch: '',
  };
}

export function sidebarDevice(sim: Simulator): Device {
  return {
    id: sim.id, name: sim.name, modelName: models[sim.model], kind: 'simulator',
    platform: sim.model === 'tablet' ? 'ipadOs' : 'ios',
    state: sim.phase === 'shutdown' ? 'shutdown' : 'booted', canBoot: true,
  };
}

export function startSimulator(sim: Simulator, build: string, search: string): Simulator {
  const launchSearch = displaySearch(search);
  return { ...sim, installed: build, phase: 'running', generation: sim.generation + 1, search: launchSearch, launchSearch };
}

export function appPath(sim: Simulator, source?: Source) {
  if (!sim.installed || sim.phase !== 'running') return null;
  if (source?.swiftWindow) return '/builds/' + sim.installed + '/window?device=window';
  return (sim.id === 'quick' ? '/simulator' : '/builds/' + sim.installed + '/simulator') + sim.launchSearch;
}

export function changeSimulator(list: Simulators, id: string, change: Partial<Simulator>): Simulators {
  return { ...list, items: list.items.map(item => item.id === id ? { ...item, ...change } : item) };
}

export function simulatorKey(source: Source) {
  return 'tether.preview.devices.' + source.kind + '.' + source.build + '.' + (source.device ?? 'quick')
    + (source.swiftWindow ? '.window' : '');
}

export function initialSimulators(source: Source, search: string, saved: string | null, live = false): Simulators {
  const model = source.device ?? 'phone';
  const first = simulator(source.device ? 'initial' : 'quick', model, source.device ? models[model] : 'Quick Preview', source);
  const initial = startSimulator(first, source.build, runnerControls(source) && !source.device ? search : first.search);
  const fallback = { selected: initial.id, items: [initial] };
  if (!saved) return fallback;
  try {
    const value = JSON.parse(saved);
    if (!Array.isArray(value?.items) || !value.items.length) return fallback;
    const seen = new Set<string>();
    const items: Simulator[] = [];
    for (const record of value.items) {
      if (typeof record.id !== 'string' || seen.has(record.id)
        || (!items.length && !live && record.id !== first.id)
        || ((items.length || record.id !== first.id) && !/^sim-[a-f0-9-]{36}$/.test(record.id))
        || typeof record.name !== 'string' || !isModel(record.model)) return fallback;
      seen.add(record.id);
      if (record.id === 'initial' && record.model !== model) return fallback;
      const sim = simulator(record.id, record.model, record.name, source);
      sim.landscape = record.landscape === true;
      sim.folded = sim.model === 'duo' && record.folded === true;
      sim.frame = record.frame !== false;
      sim.installed = record.installed === source.build ? source.build : null;
      if (runnerControls(source)) {
        if (sim.id === 'quick' && search) sim.search = displaySearch(search);
        else if (typeof record.search === 'string') sim.search = displaySearch(record.search);
        sim.launchSearch = sim.search;
      }
      // A page refresh cannot recover a Wasm heap. Restart only the selected app.
      if (sim.installed && sim.id === value.selected && record.phase === 'running') sim.phase = 'running';
      else if (sim.installed && record.phase !== 'shutdown') sim.phase = 'idle';
      items.push(sim);
    }
    if (!seen.has(value.selected)) return fallback;
    return { selected: value.selected, items };
  } catch {
    return fallback;
  }
}
