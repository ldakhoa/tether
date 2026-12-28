import { errorMessage, type Size, type TouchIndicator } from '../types.ts';
import { fleetRequest } from './fleetBuild.ts';
import { currentFrameColors, drawFramedScreenshot, framedPicture, type FrameColors } from './framedScreenshot.ts';
import type { InputController } from './input.ts';
import { TouchStore } from './liveStore.ts';
import type { Mirror } from './mirror.ts';
import { captureName, saveBlob } from './saving.ts';

const FPS = 30;
const AVC_LEVEL_51_MACROBLOCKS_PER_SECOND = 983_040;
export const DEFAULT_RECORDING_BYTES = 512 * 1024 * 1024;
const PREPARATION_TIMEOUT_MS = 10_000;
const FORMATS = [
  'video/mp4;codecs=avc1',
  'video/webm;codecs=vp8', 'video/webm;codecs=vp9', 'video/webm',
];

type Frame = NonNullable<ReturnType<Mirror['recordingFrame']>>;

function picture({ frame, image }: Frame) {
  return frame && framedPicture(frame, image.width, image.height);
}

function macroblocks({ width, height }: Size) {
  return Math.ceil(width / 16) * Math.ceil(height / 16);
}

export function recordingSize({ width, height }: Size, fullSize = false): Size {
  if (![width, height].every(value => Number.isSafeInteger(value) && value > 0)) {
    throw new Error('Wait for a live picture before recording.');
  }
  const longest = Math.max(width, height);
  const fit = (limit: number) => {
    const scale = Math.min(1, limit / longest);
    const even = (value: number) => Math.max(2, Math.round(value * scale / 2) * 2);
    return { width: even(width), height: even(height) };
  };
  let limit = fullSize ? 4096 : 1920;
  let size = fit(limit);
  while (macroblocks(size) * FPS > AVC_LEVEL_51_MACROBLOCKS_PER_SECOND) {
    limit = Math.floor((Math.max(size.width, size.height) - 1) / 16) * 16;
    size = fit(limit);
  }
  return size;
}

export function paintRecording(
  context: CanvasRenderingContext2D, source: Frame, touches: readonly TouchIndicator[], colors: FrameColors,
) {
  const { image, bounds } = source;
  const framed = picture(source);
  const { width, height } = framed ?? image;
  const canvas = context.canvas;
  const padded = [canvas.width - width, canvas.height - height].every(extra => extra === 0 || extra === 1);
  const scale = padded ? 1 : Math.min(canvas.width / width, canvas.height / height);
  const screen = framed?.layout.screen ?? { x: 0, y: 0, width, height };
  const align = (offset: number, origin: number) => scale === 1 ? Math.round(offset + origin) - origin : offset;
  context.fillStyle = '#000';
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.save();
  context.translate(align((canvas.width - width * scale) / 2, screen.x), align((canvas.height - height * scale) / 2, screen.y));
  context.scale(scale, scale);
  if (framed) drawFramedScreenshot(context, image, framed, colors);
  else context.drawImage(image, 0, 0);
  const radius = Math.max(6, Math.min(screen.width, screen.height) * 0.027);
  for (const touch of touches) {
    if (touch.hover) continue;
    const horizontal = (touch.x - bounds.x) / bounds.width;
    const vertical = (touch.y - bounds.y) / bounds.height;
    if (horizontal < 0 || horizontal > 1 || vertical < 0 || vertical > 1) continue;
    context.beginPath();
    context.arc(screen.x + horizontal * screen.width, screen.y + vertical * screen.height, radius, 0, Math.PI * 2);
    context.fillStyle = touch.lifted ? 'rgb(255 255 255 / 0.45)' : 'rgb(255 255 255 / 0.85)';
    context.fill();
    context.strokeStyle = 'rgb(0 0 0 / 0.35)';
    context.lineWidth = radius / 10;
    context.stroke();
  }
  context.restore();
}

export interface SessionCapture {
  stop(): void;
  discard(): void;
}

interface CaptureOptions {
  maxBytes?: number;
  name: string;
  input: Pick<InputController, 'recordingTouches'>;
  frame: () => Frame | null;
  saving: () => void;
  finished: (file: File, reachedLimit: boolean) => void;
  failed: (reason: string) => void;
}

interface SessionOptions extends CaptureOptions {
  mirror: Pick<Mirror, 'prepareRecording'>;
  started: () => void;
  cancelled: () => void;
}

export function startSessionRecording(options: SessionOptions): SessionCapture {
  const controller = new AbortController();
  const { signal } = controller;
  let capture: SessionCapture | null = null;
  const timeout = setTimeout(() => fail('Timed out waiting for the recording picture. Try again.'), PREPARATION_TIMEOUT_MS);
  document.addEventListener('visibilitychange', visibility);

  function endPreparation() {
    clearTimeout(timeout);
    document.removeEventListener('visibilitychange', visibility);
  }

  function discard() {
    endPreparation();
    controller.abort();
    capture?.discard();
  }

  function fail(reason: string) {
    discard();
    options.failed(reason);
  }

  function stop() {
    if (capture) return capture.stop();
    if (signal.aborted) return;
    discard();
    options.cancelled();
  }

  function visibility() {
    if (document.hidden) stop();
  }

  async function start() {
    try {
      const fullSize = await options.mirror.prepareRecording(signal);
      if (signal.aborted) return;
      if (document.hidden) return stop();
      endPreparation();
      capture = recordSession({
        ...options,
        saving() {
          controller.abort();
          options.saving();
        },
        failed: fail,
      }, fullSize);
      options.started();
    } catch (error) {
      if (!signal.aborted) fail(errorMessage(error));
    }
  }

  void start();
  return { stop, discard };
}

export function recordSession({
  name, input, frame, saving, finished, failed, maxBytes = DEFAULT_RECORDING_BYTES,
}: CaptureOptions, fullSize = false): SessionCapture {
  const canvas = document.createElement('canvas');
  const unsupported = 'This browser can’t record the device screen.';
  if (typeof MediaRecorder === 'undefined' || !canvas.captureStream) throw new Error(unsupported);
  const first = frame();
  if (!first || document.hidden) throw new Error('Wait for a live picture before recording.');
  const size = recordingSize(picture(first) ?? first.image, fullSize);
  canvas.width = size.width;
  canvas.height = size.height;
  const context = canvas.getContext('2d', { alpha: false });
  if (!context) throw new Error(unsupported);
  const colors = currentFrameColors();
  const touches = new TouchStore(true);
  const chunks: Blob[] = [];
  let bytes = 0;
  let reachedLimit = false;
  const stream = canvas.captureStream(FPS);
  let recorder: MediaRecorder;
  let timer: ReturnType<typeof setInterval>;
  let stopping = false;
  let closed = false;
  let released = false;

  function release() {
    if (released) return;
    released = true;
    clearInterval(timer);
    if (input.recordingTouches === touches) input.recordingTouches = null;
    document.removeEventListener('visibilitychange', visibility);
    for (const track of stream.getTracks()) track.stop();
  }

  function discard() {
    if (closed) return;
    closed = true;
    chunks.length = 0;
    try {
      if (!stopping && recorder?.state === 'recording') recorder.stop();
    } finally {
      release();
    }
  }

  function fail(message: string) {
    if (closed) return;
    discard();
    failed(message);
  }

  function stop() {
    if (closed || stopping) return;
    stopping = true;
    try {
      saving();
      recorder.stop();
      release();
    } catch (error) {
      fail(errorMessage(error));
    }
  }

  function visibility() {
    if (document.hidden) stop();
  }

  function draw() {
    try {
      const source = frame();
      if (source) paintRecording(context!, source, touches.getSnapshot(), colors);
    } catch (error) {
      fail(errorMessage(error));
    }
  }

  try {
    const large = Math.max(size.width, size.height) > 2048 || macroblocks(size) > 8192;
    const profile = large ? 'video/mp4;codecs=avc1.42E033' : 'video/mp4;codecs=avc1.42E028';
    for (const mimeType of [profile, ...FORMATS]) {
      if (!MediaRecorder.isTypeSupported(mimeType)) continue;
      try {
        recorder = new MediaRecorder(stream, large
          ? { mimeType, videoBitsPerSecond: Math.min(24_000_000, size.width * size.height * 3) }
          : { mimeType });
        recorder.start(1000);
      } catch {
        continue;
      }
      recorder.ondataavailable = ({ data }) => {
        if (closed || !data.size) return;
        chunks.push(data);
        bytes += data.size;
        if (!stopping && bytes >= maxBytes) {
          reachedLimit = true;
          stop();
        }
      };
      recorder.onerror = () => fail('The browser could not finish recording.');
      recorder.onstop = () => {
        if (closed) return;
        if (!stopping || !chunks.length) return fail('The browser returned no complete recording.');
        const type = mimeType.split(';')[0];
        let file: File;
        try {
          file = new File(chunks, `${captureName(name)}.${type.split('/')[1]}`, { type });
        } catch (error) {
          return fail(errorMessage(error));
        }
        discard();
        finished(file, reachedLimit);
      };
      input.recordingTouches = touches;
      document.addEventListener('visibilitychange', visibility);
      paintRecording(context, first, [], colors);
      timer = setInterval(draw, 1000 / FPS);
      return { stop, discard };
    }
    throw new Error(unsupported);
  } catch (error) {
    discard();
    throw error;
  }
}

export async function saveRecording(file: File, buildId: number | null, signal: AbortSignal) {
  const messages: string[] = [];
  let error = false;
  let uploaded = false;
  let downloadStarted = false;
  try {
    saveBlob(file, file.name);
    downloadStarted = true;
    messages.push('Downloading the recording.');
  } catch {
    error = true;
    messages.push('Couldn’t start the download.');
  }
  if (buildId !== null) {
    try {
      const form = new FormData();
      form.append('file', file, file.type === 'video/mp4' ? 'recording.mp4' : 'recording.webm');
      await fleetRequest(`recordings/upload?buildId=${buildId}`, signal, form);
      uploaded = true;
      messages.push('Saved to the build.');
    } catch (failure) {
      error = true;
      messages.push(signal.aborted ? 'Upload cancelled.' : `Couldn’t save to the build. ${errorMessage(failure)}`);
    }
  }
  return { text: messages.join(' '), error, uploaded, unsaved: !downloadStarted && !uploaded };
}
