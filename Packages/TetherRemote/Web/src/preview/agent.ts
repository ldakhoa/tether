// Agent calls travel from the private Unix socket to one visible preview tab.
// Recheck selection after async lookups. Never search another device for a hit.
import type { AgentActivity } from '../lib/agents.ts';
import { bytesToDataUrl } from '../lib/review.ts';
import type { Source } from './preview.ts';
import type { PreviewDevice } from './device.ts';
import { inspect, type Snapshot } from './elements.ts';
import { held, selection, source } from './live.ts';
import { review } from './reviews.ts';
import { sidebarDevice } from './simulators.ts';
import { call, capturePreview } from './tools.ts';

interface Request { id: string; tool: string; args: Record<string, unknown> }
type Item = { type: 'text'; text: string } | { type: 'image'; mimeType: string; data: string };
const text = (value: string): Item => ({ type: 'text', text: value });
const image = (data: Uint8Array): Item => ({ type: 'image', data: bytesToDataUrl(data).split(',')[1], mimeType: 'image/png' });
const mutates = (tool: string) => ['tap', 'set_device_setting', 'set_device_language', 'open_preview'].includes(tool);

export function selectedDevice<T extends Pick<PreviewDevice, 'sim'>>(
  devices: Map<string, T>, selected: string | null, name?: unknown,
) {
  const device = selected && devices.get(selected);
  const matches = [...devices.values()].filter(({ sim }) => name === undefined ? sim.phase !== 'shutdown'
    : name === sim.id || name === sim.name);
  if (!device || matches.length !== 1 || matches[0] !== device || device.sim.phase !== 'running') {
    throw new Error('Choose the visible running simulator by exact ID. No other device can be controlled.');
  }
  return device;
}

export function target(snapshot: Snapshot, previous: Snapshot | undefined, args: Record<string, unknown>) {
  const { screen: { width, height }, elements } = snapshot;
  const { x, y, label, ref, role } = args;
  if (x !== undefined || y !== undefined) {
    if (label !== undefined || ref !== undefined || role !== undefined || typeof x !== 'number' || typeof y !== 'number'
      || !(x >= 0 && x < width && y >= 0 && y < height)) throw new Error('Choose an on-screen point or a single element.');
    return { x: x / width, y: y / height };
  }
  let matches = elements;
  if (typeof ref === 'string' && /^@e[1-9][0-9]*$/.test(ref) && label === undefined && role === undefined) {
    const index = Number(ref.slice(2)) - 1;
    if (!previous?.elements[index] || JSON.stringify(previous) !== JSON.stringify(snapshot)) {
      throw new Error('That reference expired. Read describe_ui with refs again.');
    }
    matches = elements.slice(index, index + 1);
  } else if (typeof label === 'string' && label.trim() && ref === undefined) {
    matches = elements.filter(el => el.label === label && (!role || el.role === role));
  } else throw new Error('Choose a visible label, recent ref or an x and y position.');
  if (matches.length !== 1 || !matches[0].enabled) throw new Error('Expected one enabled match on this screen.');
  const frame = matches[0].frame;
  return { x: (frame.x + frame.width / 2) / width, y: (frame.y + frame.height / 2) / height };
}

const newClient = () => crypto.randomUUID().replaceAll('-', '');
let initial: { client: string; agents: number } | undefined;

async function exchange(client: string, body: Record<string, unknown>, signal?: AbortSignal) {
  const response = await fetch('/agent', {
    method: 'POST', signal, redirect: 'error', keepalive: body.action === 'leave',
    headers: { 'X-Tether-Screen': source.screenToken!, 'Content-Type': 'application/json' },
    body: JSON.stringify({ client, ...body }),
  });
  if (!response.ok) throw new Error('The preview agent connection ended.');
  return response.json();
}

// While App loads, ask who owns the channel. A new client can receive status
// but never another tab's queued call. Only show the pill on the owning tab.
export async function prepareAgent() {
  if (document.hidden) return;
  const client = newClient();
  try {
    const reply = await exchange(client, { action: 'poll' }, AbortSignal.timeout(1000));
    if (reply.available) initial = { client, agents: reply.agents };
  } catch { /* The optional agent can reconnect after the app opens. */ }
}

export function listen(devices: Map<string, PreviewDevice>, send: (event: object) => void, config: NonNullable<Source['agent']>) {
  const client = initial?.client ?? newClient();
  const controller = new AbortController();
  const previous = new WeakMap<PreviewDevice, Snapshot>();
  let count = initial?.agents ?? -1;
  initial = undefined;
  const event = (activity?: AgentActivity, replaces = false) => send({
    type: 'agents', server: count < 0 ? { status: 'stopped', agents: 0 } : { status: 'running', agents: count },
    activity: activity ? [activity] : [], replaces,
    driving: activity?.deviceId && activity.outcome === 'running' && mutates(activity.tool) ? [activity.deviceId] : [],
    setup: [
      { client: 'MCP', snippet: config.command, hint: 'Use this command for a local stdio client on the preview computer.' },
      { client: 'Tether CLI', snippet: 'tether --no-launch --socket ' + config.address + ' devices',
        hint: 'Use the private socket for each command while the preview is running.' },
    ],
  });

  async function execute({ tool, args }: Request): Promise<Item[]> {
    if (document.hidden) throw new Error('Select the visible simulator tab.');
    if (tool === 'list_devices') {
      const list = [...devices.values()].filter(d => args.state !== 'booted' || d.sim.phase !== 'shutdown')
        .map(({ sim }) => ({ ...sidebarDevice(sim), selected: sim.id === selection }));
      return [text(JSON.stringify({ devices: list }))];
    }
    const device = selectedDevice(devices, selection, args.device);
    if (!device.screen || !device.streams.size) throw new Error('Show the selected app first.');
    const { screen, display, hinge } = device;
    const ensure = () => {
      if (document.hidden || controller.signal.aborted || selection !== device.sim.id || screen !== device.screen
        || !device.streams.size || (mutates(tool) && (held || hinge.folding || document.querySelector('dialog[open]')))) {
        throw new Error('The selected display changed or is busy.');
      }
    };
    ensure();
    const { device: _name, ...options } = args;
    switch (tool) {
      case 'describe_ui': {
        const output = await inspect(device, tool, options);
        ensure();
        if (options.refs && device.snapshot) previous.set(device, device.snapshot);
        else previous.delete(device);
        return [text(output)];
      }
      case 'screenshot': {
        const png = await screen.request(display.size, { action: 'screenshot' });
        ensure();
        return [image(new Uint8Array(await png.arrayBuffer()))];
      }
      case 'tap': {
        await inspect(device, 'describe_ui', { refs: true });
        const point = target(device.snapshot!, previous.get(device), options);
        ensure();
        if (device.display.orientation !== display.orientation) throw new Error('The display moved.');
        await screen.request(display.size, { action: 'tap', ...point });
        device.wake();
        return [text('Tapped the selected app.')];
      }
      case 'list_reviews':
      case 'get_review': {
        const result = await review(device, tool, options);
        if (result.isError) throw new Error(result.text);
        return [text(result.text), ...(result.images ?? []).map(item => image(item.data))];
      }
      case 'capture_preview': return [image((await capturePreview(device, options)).data)];
      case 'view_code':
      case 'list_previews':
      case 'open_preview':
      case 'set_device_language':
      case 'set_device_setting':
      case 'get_device_settings':
      case 'list_apps':
        return [text(await call(tool, options, device))];
      default: throw new Error('This tool is unavailable in a browser simulator.');
    }
  }

  async function run() {
    if (count >= 0) event(undefined, true);
    while (!controller.signal.aborted) {
      try {
        if (document.hidden) {
          await new Promise(resolve => setTimeout(resolve, 750));
          continue;
        }
        const reply = await exchange(client, { action: 'poll' }, controller.signal);
        if (!reply.available) {
          if (count >= 0) {
            count = -1;
            event(undefined, true);
          }
          await new Promise(resolve => setTimeout(resolve, 1500));
          continue;
        }
        if (reply.agents !== count) {
          const first = count === -1;
          count = reply.agents;
          event(undefined, first);
        }
        const request: Request | undefined = reply.call;
        if (!request) continue;
        const entry: AgentActivity = {
          id: request.id, deviceId: selection ?? undefined, tool: request.tool,
          summary: request.tool.replaceAll('_', ' '), startedAtMs: Date.now(), byThisClient: false, outcome: 'running',
        };
        event(entry);
        let content: Item[];
        let message: string | undefined;
        try { content = await execute(request); }
        catch (error) {
          message = error instanceof Error ? error.message : 'Could not finish the request.';
          content = [text(message)];
        }
        event({ ...entry, finishedAtMs: Date.now(), outcome: message ? 'failed' : 'succeeded', message });
        await exchange(client, { action: 'answer', id: request.id, result: { content, isError: Boolean(message) } }, controller.signal);
      } catch {
        if (!controller.signal.aborted) await new Promise(resolve => setTimeout(resolve, 1500));
      }
    }
  }
  function stop() {
    if (controller.signal.aborted) return;
    controller.abort();
    window.removeEventListener('pagehide', leave);
    void exchange(client, { action: 'leave' }).catch(() => { /* A lost tab also expires on the server. */ });
  }
  function leave(event: PageTransitionEvent) {
    if (!event.persisted) stop();
  }
  window.addEventListener('pagehide', leave);
  void run();
  return stop;
}
