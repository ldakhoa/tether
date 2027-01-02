import { foldTimeline } from '../demo/foldTimeline.ts';
import { nameProblem } from '../lib/newSimulator.ts';
import type { PreviewDevice } from './device.ts';
import { inspect } from './elements.ts';
import { recentEvents } from './diagnostics.ts';
import { source } from './live.ts';
import { pictureOf, previewsOf } from './previews.ts';
import { previewCatalog, type Simulator } from './simulators.ts';
import type { ToolImage } from '../types.ts';

const names = [
  'list_simulator_models', 'create_simulator', 'boot_device', 'shutdown_device', 'rename_simulator',
  'delete_simulator', 'get_device_settings', 'set_device_setting', 'list_apps', 'launch_app',
  'terminate_app', 'read_logs', 'fold_timeline', 'press_key',
  'network_status', 'network_requests', 'network_request', 'network_start', 'network_stop', 'network_clear',
  'list_reviews', 'get_review', 'save_review', 'describe_ui', 'accessibility_audit', 'assert_ui',
];
// Only an app that comes in parts has its previews in a module of its own, where they are found.
const previewTools = ['list_previews', 'open_preview', 'capture_preview'];

export const tools = () => [...names, ...(source.follows ? previewTools : [])].map(name => ({ name, title: name.replaceAll('_', ' ') }));

/** A picture of one of the app's previews on this device, without showing it there. */
export async function capturePreview(device: PreviewDevice, args: Record<string, unknown>): Promise<ToolImage> {
  const preview = await findPreview(device, args.id);
  const { width, height } = device.display.size;
  const turned = preview.isLandscape && !device.duo && width < height;
  try {
    const data = await pictureOf(preview.id, turned ? { width: height, height: width } : { width, height }, device.preferences);
    return { mimeType: 'image/png', data };
  } catch {
    throw new Error('This preview stopped. Open it to see why.');
  }
}

async function findPreview(device: PreviewDevice, id: unknown) {
  const { previews } = await previewsOf(device);
  const found = previews.find(item => item.id === id);
  if (!found) throw new Error('The app has no such preview. Read list_previews again.');
  return found;
}

interface Host {
  add(model: string, name: string): string;
  remove(sim: Simulator): void;
  list(): void;
}

export async function call(tool: string, args: Record<string, unknown>, device: PreviewDevice | undefined, host?: Host) {
  if (tool === 'list_simulator_models') return JSON.stringify(previewCatalog);
  if (host && tool === 'create_simulator') {
    const id = host.add(String(args.model), String(args.name));
    return 'Created simulator, id ' + id + '. Start it to install the build.';
  }
  if (!device) throw new Error('Choose a simulator first.');
  const { sim, preferences } = device;
  const bundleId = 'web.' + source.build;
  const setting = (value: string | boolean | number, choices: string[] = []) => ({ value, choices, supported: true, reason: null });
  if (tool.startsWith('network_')) return device.network.call(tool, args);
  switch (tool) {
    case 'describe_ui':
    case 'accessibility_audit':
    case 'assert_ui': return inspect(device, tool, args);
    case 'fold_timeline': {
      const output = await foldTimeline({
        name: sim.name, foldable: device.duo,
        fold: angle => device.hinge.fold(angle),
      }, args);
      if (output.isError) throw new Error(output.text);
      return output.text;
    }
    case 'press_key': {
      if (!device.screen || !Array.isArray(args.sequence) || !args.sequence.length || args.sequence.length > 200) {
        throw new Error('Choose a running app and enter up to 200 keys.');
      }
      await device.screen.request(device.display.size, { action: 'keys', sequence: args.sequence });
      device.wake();
      return 'Sent the key sequence.';
    }
    case 'boot_device':
      if (sim.phase === 'shutdown') device.launch();
      host?.list();
      return 'Started ' + sim.name + '.';
    case 'shutdown_device':
      device.stop(true);
      host?.list();
      return 'Shut down ' + sim.name + '.';
    case 'rename_simulator': {
      const name = String(args.name).trim();
      if (nameProblem(name)) throw new Error('Choose a valid name.');
      sim.name = name;
      host?.list();
      return 'Renamed simulator.';
    }
    case 'delete_simulator':
      host?.remove(sim);
      return 'Deleted ' + sim.name + '.';
    case 'get_device_settings':
      return JSON.stringify({ settings: {
        appearance: setting(preferences.appearance, ['light', 'dark']),
        reduce_motion: setting(preferences.reduceMotion),
        increase_contrast: setting(preferences.contrast),
        ...(device.duo ? {
          posture: setting(device.hinge.posture === 'halfOpen' ? 'half_open' : device.hinge.posture),
          hinge_angle: setting(device.hinge.hingeAngle),
          display: setting(device.hinge.inner ? 'inner' : 'cover'),
        } : {}),
      } });
    case 'set_device_setting': {
      const { setting, value } = args;
      if (device.duo && (setting === 'posture' || setting === 'hinge_angle')) {
        const presets: Record<string, number> = { closed: 0, half_open: 130, open: 180 };
        const angle = setting === 'posture' ? presets[String(value)] : Number(value);
        if (!(angle >= 0 && angle <= 180)) throw new Error('Choose a valid posture or hinge angle.');
        await device.hinge.fold(angle);
        return 'Hinge ' + angle + '° · ' + (device.hinge.inner ? 'Inner' : 'Cover');
      }
      const next = { ...preferences };
      if (setting === 'appearance' && (value === 'light' || value === 'dark')) next.appearance = value;
      else if (setting === 'reduce_motion' && typeof value === 'boolean') next.reduceMotion = value;
      else if (setting === 'increase_contrast' && typeof value === 'boolean') next.contrast = value;
      else throw new Error('This setting is unavailable.');
      await device.screen?.request(device.display.size, { action: 'settings', ...next });
      device.preferences = next;
      device.wake();
      return 'Updated the app’s browser preferences.';
    }
    case 'list_previews': return JSON.stringify(await previewsOf(device));
    case 'open_preview': {
      if (!args.id) {
        await device.show('', source.name);
        return 'Opened ' + source.name + '.';
      }
      const preview = await findPreview(device, args.id);
      const name = preview.name ?? preview.file + ':' + preview.line;
      await device.show(preview.id, name, preview.isLandscape);
      return 'Opened the preview ' + name + '.';
    }
    case 'list_apps':
      return JSON.stringify({ apps: sim.installed && (!args.running_only || device.screen) ? [{
        name: source.name, bundleId, version: source.build.slice(0, 12),
        system: false, developer: true, removable: false, running: Boolean(device.screen),
      }] : [] });
    case 'launch_app':
    case 'terminate_app':
      if (args.bundle_id !== bundleId || sim.phase === 'shutdown') throw new Error('Select an installed app.');
      if (tool === 'launch_app') device.launch();
      else device.stop(false);
      return (device.screen ? 'Launched ' : 'Quit ') + source.name + '.';
    case 'read_logs': {
      const lines = recentEvents(device.logs, String(args.level ?? 'debug'), Number(args.last_seconds ?? 60), Date.now());
      return lines.map(entry => [entry.time, entry.level, entry.process, entry.message].join(' '))
        .filter(text => text.toLowerCase().includes(String(args.text ?? '').toLowerCase()))
        .slice(-Number(args.limit ?? 200)).join('\n') || 'No log lines match.';
    }
    default: throw new Error('This tool needs a native host.');
  }
}
