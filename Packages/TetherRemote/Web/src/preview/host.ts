// In-page peer for Tether's ordinary browser client. Only the installed app is
// remote, via the loopback screen endpoint. There is no Mac or device socket.
import type { ClientMessage, DemoHostLike, HostSession } from '../demo/client.ts';
import { POSTURE_ANGLES } from '../demo/hinge.ts';
import { HOST_ID, HOST_PUBLIC_KEY } from '../demo/identity.ts';
import { usageForCode } from '../lib/hid.ts';
import type { Posture } from '../types.ts';
import { PreviewDevice, Stream } from './device.ts';
import { listen } from './agent.ts';
import { prepareNotes } from './claudeNotes.ts';
import { editEvent, editNews, onEditNews } from './edits.ts';
import { persist, simulators, source } from './live.ts';
import { closePictures } from './previews.ts';
import { review } from './reviews.ts';
import { pointer, watchTab, written } from './screen.ts';
import { models, sidebarDevice, simulator, type Simulator } from './simulators.ts';
import { call, capturePreview, openLook, tools } from './tools.ts';
import { hostName } from './transport.ts';

const keys = ['Backspace', 'Enter', 'Escape', 'Tab', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
  'Home', 'End', 'PageUp', 'PageDown', 'Delete', 'Space'];

export function startHost(): DemoHostLike {
  watchTab(source);
  prepareNotes();
  const devices = new Map(simulators.items.map(sim => [sim.id, new PreviewDevice(sim)]));
  onEditNews(() => {
    for (const device of devices.values()) {
      if (!device.screen) continue;
      device.log(...editEvent(editNews()));
      device.wake();
    }
  });
  let sequence = 0;
  window.addEventListener('pagehide', event => {
    if (event.persisted) return;
    for (const device of devices.values()) device.screen?.close();
    closePictures();
  });
  return {
    hostId: HOST_ID, hostName, hostPublicKey: HOST_PUBLIC_KEY, version: 7,
    connect(deliver): HostSession {
      const streams = new Map<number, Stream>();
      let closed = false;
      let stopAgent: (() => void) | undefined;
      const send = (event: object) => { if (!closed) deliver(event); };
      const list = () => {
        persist();
        send({ type: 'devices', devices: simulators.items.map(sim => ({
          ...sidebarDevice(sim),
          preview: { name: source.name, build: sim.installed, notices: source.kind === 'swift',
            runtime: source.kind === 'swift' ? 'SwiftUI · WebAssembly' : source.kind === 'demo' ? 'WebAssembly' : 'HTML' },
        })) });
      };
      function add(model: string, name: string) {
        const sim = simulator('sim-' + crypto.randomUUID(), model, name, source);
        simulators.items.push(sim);
        devices.set(sim.id, new PreviewDevice(sim));
        list();
        return sim.id;
      }
      const added = (model: string) => devices.get(add(model, models[model as keyof typeof models]))!;
      function remove(sim: Simulator) {
        if (sim.phase !== 'shutdown') throw new Error('Shut down this simulator first.');
        if (simulators.items.length === 1) throw new Error('Create another simulator before deleting the last one.');
        devices.get(sim.id)?.endModel();
        devices.delete(sim.id);
        simulators.items = simulators.items.filter(item => item !== sim);
        if (simulators.selected === sim.id) simulators.selected = simulators.items[0].id;
        list();
      }
      function close() {
        closed = true;
        stopAgent?.();
        for (const stream of streams.values()) stream.stop();
        streams.clear();
      }

      async function handle(message: ClientMessage) {
        const device = devices.get(message.deviceId);
        const stream = streams.get(message.streamId);
        const reply = (result: object) => send({ type: 'reply', requestId: message.requestId, result });
        const done = () => reply({ type: 'done' });
        try {
          switch (message.type) {
            case 'subscribeDevices': return list();
            case 'subscribeAgents':
              if (source.agent) stopAgent ??= listen(devices, send, source.agent);
              return;
            case 'listTools': return reply({ type: 'tools', tools: tools() });
            case 'startStream': {
              if (!device || device.sim.phase === 'shutdown') throw new Error('Start this simulator first.');
              if (!message.codecs.includes('mjpeg')) throw new Error('This browser needs JPEG support.');
              const next = new Stream(++sequence, device, send, message.maxLongSide);
              streams.set(next.id, next);
              reply({ type: 'streamStarted', info: next.info() });
              next.wake();
              return;
            }
            case 'stopStream':
              stream?.stop();
              streams.delete(message.streamId);
              return;
            case 'requestKeyframe': return stream?.wake();
            case 'configureFoldableModel':
              if (stream) await stream.device.configure(stream, message.enabled === false ? null
                : { width: message.viewWidth, height: message.viewHeight });
              return;
            case 'foldableModelAck':
              if (stream?.device.model === stream) stream?.device.animator?.ack(message.sequence);
              return;
            case 'foldableTouches':
            case 'touches': {
              const target = message.type === 'foldableTouches' ? stream?.device : device;
              if (!target?.screen || target.streams.size === 0) return;
              if (message.type === 'foldableTouches' && message.displayRevision !== target.hinge.displayRevision) return;
              for (const touch of message.touches) {
                void target.input(pointer(touch.phase, touch, target.display.orientation));
              }
              return;
            }
            case 'text':
              if (device?.streams.size) await device.input({ action: 'type', text: message.text });
              return;
            case 'key': {
              if (!device?.streams.size) return;
              const key = keys.find(item => usageForCode(item) === message.usage);
              if (key) await device.input({ action: 'key', key });
              const text = written(message.usage, message.modifiers);
              if (text) await device.input({ action: 'type', text });
              return;
            }
            case 'screenshot': {
              if (!device?.screen) throw new Error('Launch the app before taking a screenshot.');
              const { size, orientation } = device.display;
              const image = await device.screen.request(size, { action: 'screenshot' });
              return reply({ type: 'screenshot', png: new Uint8Array(await image.arrayBuffer()), orientation });
            }
            case 'boot':
            case 'shutdown':
              if (!device) throw new Error('Choose a simulator.');
              if (message.type === 'shutdown') device.stop(true);
              else if (device.sim.phase === 'shutdown') device.launch();
              list();
              return done();
            case 'setOrientation':
              if (!device || device.duo) throw new Error('Use the fold controls on iPhone Duo.');
              device.rotate(message.orientation);
              return done();
            case 'setPosture': {
              const target = message.target;
              const angle = target.type === 'posture' ? POSTURE_ANGLES[target.posture as Posture] : target.degrees;
              if (!device?.duo || !Number.isFinite(angle)) throw new Error('Choose an iPhone Duo posture.');
              await device.hinge.fold(angle);
              return done();
            }
            case 'callTool': {
              const args = JSON.parse(message.argumentsJson || '{}');
              if (device && ['get_review', 'list_reviews', 'save_review'].includes(message.tool)) {
                const result = await review(device, message.tool, args);
                return reply({ type: 'tool', images: [], isError: false, truncated: false, ...result });
              }
              if (device && message.tool === 'capture_preview') {
                const images = [await capturePreview(device, args)];
                return reply({ type: 'tool', text: '', images, isError: false, truncated: false });
              }
              const own = { add, added, remove, list };
              if (device && message.tool === 'open_look') {
                const { sim } = await openLook(device, args, devices.values(), own);
                return reply({ type: 'tool', text: sim.id, images: [], isError: false, truncated: false });
              }
              const text = await call(message.tool, args, device, own);
              return reply({ type: 'tool', text, images: [], isError: false, truncated: false });
            }
            case 'goodbye': return close();
          }
        } catch (error) {
          if (message.requestId != null) reply({ type: 'failed', code: 'failed',
            message: error instanceof Error ? error.message : 'Could not finish the action.' });
        }
      }
      return { handle: message => { if (!closed) void handle(message); }, close };
    },
  };
}
