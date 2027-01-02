import { DuoHinge } from '../demo/hinge.ts';
import { nowUs } from '../demo/localProtocol.ts';
import { loadDuoShells } from '../demo/shellLibrary.ts';
import { displayFor, type DuoShellAnimator } from '../demo/duoShells.ts';
import type { Orientation, Size } from '../types.ts';
import { requestedAppearance } from '../demo/storage.ts';
import { LOG_LIMIT, type LogEntry } from '../lib/tools.ts';
import type { Snapshot } from './elements.ts';
import { ScreenNetwork } from './network.ts';
import { previewEvent, type LogLevel } from './diagnostics.ts';
import { persist, source } from './live.ts';
import { display, nativeFrame, pictureDensity, picturesInPage, Screen, type Frame } from './screen.ts';
import type { Simulator } from './simulators.ts';
import type { AppInput, AppPreview, Preferences } from './appScreen.ts';
import { deviceChanged } from './changes.ts';

type Deliver = (event: object) => void;
let shells: ReturnType<typeof loadDuoShells> | undefined;
const animate = () => !matchMedia('(prefers-reduced-motion: reduce)').matches;

export class PreviewDevice {
  readonly sim: Simulator;
  readonly hinge: DuoHinge;
  readonly streams = new Set<Stream>();
  readonly network = new ScreenNetwork();
  readonly logs: LogEntry[] = [];
  preferences: Preferences = {
    appearance: requestedAppearance() ?? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light'),
    reduceMotion: !animate(), contrast: matchMedia('(prefers-contrast: more)').matches, textSize: '', language: '',
  };
  orientation: Orientation;
  screen: Screen | null = null;
  snapshot?: Snapshot;
  /** The preview that is shown in the app's place. */
  preview = '';
  /** Whether it stands on its side for that preview alone. */
  #turned = false;
  animator?: DuoShellAnimator;
  model?: Stream;
  #parked?: ReturnType<typeof setTimeout>;

  constructor(sim: Simulator) {
    this.sim = sim;
    this.orientation = sim.landscape ? 'landscapeRight' : 'portrait';
    this.hinge = new DuoHinge({
      transitions: animate,
      modelComing: angle => this.#beforeFold(angle),
      modelPlays: () => Boolean(this.animator),
      started: (angle, fromRest) => {
        if (!fromRest) this.#cancelFrame();
        this.animator?.fold(angle);
      },
      changed: switched => {
        const first = switched ? this.screen?.takeFrame(this.display.size) : undefined;
        if (switched) {
          this.sim.folded = !this.hinge.inner;
          persist();
          deviceChanged();
        }
        for (const stream of this.streams) {
          // A bitmap can be shown once, so other streams of this device ask for their own.
          if (switched) stream.format(first instanceof Uint8Array || stream === [...this.streams][0] ? first : undefined);
          stream.posture();
        }
      },
    }, !sim.folded, sim.folded ? 0 : 180);
    if (sim.phase === 'running') this.launch();
  }

  get duo() { return this.sim.model === 'duo'; }
  get display() { return display(this.sim.model, this.hinge.inner, this.orientation); }

  #cancelFrame() {
    if (this.screen?.preparing) {
      this.screen.takeFrame();
      this.wake();
    }
  }

  #beforeFold(angle: number) {
    const loading = this.model?.loading ?? null;
    const inner = displayFor(angle, this.hinge.inner ? 'inner' : 'cover') === 'inner';
    if (inner === this.hinge.inner || !this.screen || !this.streams.size) {
      this.#cancelFrame();
      return loading;
    }
    const frame = this.screen.prepare(display(this.sim.model, inner, this.orientation));
    return Promise.all([loading, frame]).then(() => {}, error => {
      this.wake();
      throw error;
    });
  }

  log(message: string, level?: LogLevel) {
    this.logs.push(previewEvent(message, level));
    if (this.logs.length > LOG_LIMIT) this.logs.shift();
  }

  launch() {
    this.snapshot = undefined;
    this.screen?.close();
    this.screen = new Screen(source, this.network);
    this.preview = '';
    this.sim.installed = source.build;
    this.sim.phase = 'running';
    this.log('Launched ' + source.name + ' · ' + source.build.slice(0, 12));
    persist();
    void this.input({ action: 'settings', ...this.preferences });
    this.wake();
    deviceChanged();
  }

  stop(shutdown: boolean) {
    this.snapshot = undefined;
    this.screen?.close();
    this.screen = null;
    this.sim.phase = shutdown ? 'shutdown' : 'idle';
    this.log(shutdown ? 'Shut down simulator.' : 'Quit ' + source.name + '.');
    persist();
    this.wake();
  }

  async input(command: AppInput) {
    const screen = this.screen;
    if (!screen) return;
    try {
      await screen.request(this.display.size, command);
      this.wake();
    } catch {
      if (screen === this.screen) this.log('Could not send input to the app.');
    }
  }

  async prefer(preferences: Preferences) {
    await this.screen?.request(this.display.size, { action: 'settings', ...preferences });
    this.preferences = preferences;
    this.wake();
    deviceChanged();
  }

  /** Shows one of the app's previews, or the app again. Returns its name. */
  async show(preview?: AppPreview) {
    const { id, line, isLandscape } = preview ?? { id: '', line: 0, isLandscape: false };
    const name = preview ? preview.name ?? preview.file + ':' + line : source.name;
    if (!this.screen) this.launch();
    this.snapshot = undefined;
    const turned = this.orientation.startsWith('landscape');
    if (!this.duo && turned !== isLandscape && (isLandscape || this.#turned)) {
      this.rotate(isLandscape ? 'landscapeRight' : 'portrait');
      this.#turned = isLandscape;
    }
    this.preview = id;
    try {
      await this.screen!.request(this.display.size, { action: 'preview', id, line });
      this.log('Opened ' + name + '.');
      return name;
    } catch {
      throw new Error(name + ' stopped as it opened.');
    } finally {
      this.wake();
      deviceChanged();
    }
  }

  wake() {
    for (const stream of this.streams) stream.wake();
  }

  rotate(orientation: Orientation) {
    this.orientation = orientation;
    this.#turned = false;
    this.sim.landscape = orientation.startsWith('landscape');
    persist();
    for (const stream of this.streams) {
      stream.send({ type: 'orientationChanged', streamId: stream.id, orientation });
      stream.wake();
    }
  }

  // Live can replace the stream when its layout changes mid-fold. The same
  // animator must finish the turn on the replacement stream.
  async configure(stream: Stream, view: Size | null) {
    if (!this.duo) return;
    if (!view) {
      if (this.model === stream) this.endModel();
      return;
    }
    clearTimeout(this.#parked);
    if (this.animator) {
      if (this.model === stream) this.animator.resize(view);
      else this.animator.moveTo(stream.id, view);
      this.model = stream;
      return;
    }
    this.model = stream;
    stream.view = view;
    if (stream.loading) return stream.loading;
    stream.loading = (shells ??= loadDuoShells()).then(library => {
      if (this.model !== stream || !this.streams.has(stream)) return;
      this.animator = library.animate({
        streamId: stream.id, view: stream.view!, display: this.hinge.inner ? 'inner' : 'cover',
        hingeAngle: this.hinge.hingeAngle, animate: animate(), nowUs,
        send: event => this.model?.send(event),
        running: () => Boolean(this.animator || this.model),
      });
    }).catch(() => {
      if (this.model === stream) stream.send({ type: 'foldableModelUnavailable', streamId: stream.id });
      this.log('The 3D frame is unavailable in this browser.');
    }).finally(() => { stream.loading = undefined; });
    await stream.loading;
  }

  endModel() {
    clearTimeout(this.#parked);
    this.model = undefined;
    this.animator?.stop();
    this.animator = undefined;
  }

  detach(stream: Stream) {
    this.streams.delete(stream);
    if (this.model !== stream) return;
    this.model = undefined;
    this.#parked = setTimeout(() => this.endModel(), 1500);
  }
}

export class Stream {
  readonly device: PreviewDevice;
  readonly id: number;
  readonly send: Deliver;
  readonly #maxLongSide: number;
  view?: Size;
  loading?: Promise<void>;
  #pending = false;
  #again = false;
  #sequence = 0;
  #next?: ReturnType<typeof setTimeout>;
  #shown?: { screen: Screen; what: string; at: number };
  #activeUntil = 0;
  #failures = 0;

  constructor(id: number, device: PreviewDevice, send: Deliver, maxLongSide = 0) {
    this.id = id;
    this.device = device;
    this.send = send;
    this.#maxLongSide = maxLongSide;
    this.device.streams.add(this);
  }

  get #density() {
    return picturesInPage() ? pictureDensity(this.device.display.native, this.#maxLongSide, devicePixelRatio) : 1;
  }

  info() {
    const { native, orientation } = this.device.display;
    const density = this.#density;
    return {
      streamId: this.id, deviceId: this.device.sim.id, codec: 'mjpeg', direct: picturesInPage(),
      width: Math.round(native.width * density), height: Math.round(native.height * density),
      pointWidth: native.width, pointHeight: native.height, orientation,
      capabilities: { touch: true, multiTouch: false, keyboard: true, buttons: false, rotation: !this.device.duo },
    };
  }

  format(first?: Frame) {
    this.send({ type: 'streamFormat', info: this.info() });
    this.#shown = undefined;
    if (first) this.#present(first instanceof Uint8Array ? first.slice() : first, nowUs());
    this.wake();
  }

  #present(frame: Frame, captureTimeUs: number) {
    const picture = frame instanceof Uint8Array ? undefined : frame;
    this.send({
      type: 'videoFrame', streamId: this.id, sequence: ++this.#sequence, captureTimeUs,
      keyframe: true, parameterSets: [], data: picture ? new Uint8Array() : frame, picture,
    });
    if (this.#sequence === 1) this.posture();
  }

  posture() {
    if (this.device.duo && this.#sequence) this.send(this.device.hinge.postureEvent(this.id));
  }

  stop() {
    clearTimeout(this.#next);
    this.device.detach(this);
  }

  wake() {
    clearTimeout(this.#next);
    this.#activeUntil = performance.now() + 900;
    if (this.#pending) this.#again = true;
    else void this.#frame();
  }

  async #frame() {
    const { device } = this;
    const { screen, display } = device;
    const revision = device.hinge.displayRevision;
    if (!device.streams.has(this) || screen?.preparing) return;
    this.#pending = true;
    this.#again = false;
    try {
      const captureTimeUs = nowUs();
      const next = screen ? await screen.frame(display, this.#known(screen), this.#density)
        : { frame: await nativeFrame(await idleFrame(display.size), display), shown: undefined };
      if (!device.streams.has(this) || screen !== device.screen || revision !== device.hinge.displayRevision
        || display.orientation !== device.display.orientation) return;
      this.#failures = 0;
      if (!next) return;
      this.#shown = screen && next.shown ? { screen, what: next.shown, at: performance.now() } : undefined;
      this.#present(next.frame, captureTimeUs);
    } catch {
      if (++this.#failures >= 3) {
        const reason = 'Could not render this build. Check the Tether Preview server and restart the simulator.';
        device.log(reason);
        this.send({ type: 'streamEnded', streamId: this.id, reason });
        this.stop();
      }
    } finally {
      this.#pending = false;
      if (device.streams.has(this) && (this.#again || device.screen)) {
        const rest = this.#failures || document.hidden ? 1000 : 0;
        // An app in this page answers once it has drawn, so it is asked again at once. A server takes
        // a screenshot for every frame, so it is asked less often while nobody touches the app.
        if (!rest && device.screen && picturesInPage()) void this.#frame();
        else {
          this.#next = setTimeout(() => void this.#frame(),
            this.#again ? 0 : rest || (performance.now() < this.#activeUntil ? 25 : 200));
        }
      }
    }
  }

  // What this stream already shows of the app. Once a second it asks again regardless, in case the
  // page dropped the last picture, as it does in the middle of a fold.
  #known(screen: Screen) {
    return this.#shown?.screen === screen && performance.now() - this.#shown.at < 1000 ? this.#shown.what : '';
  }
}

function idleFrame({ width, height }: Size) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d')!;
  ctx.fillStyle = '#19191b';
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = 'white';
  ctx.textAlign = 'center';
  ctx.font = '16px system-ui';
  ctx.fillText('Launch ' + source.name + ' from Apps', width / 2, height / 2, width - 48);
  return new Promise<Blob>((resolve, reject) => canvas.toBlob(b => b ? resolve(b) : reject(), 'image/jpeg'));
}
