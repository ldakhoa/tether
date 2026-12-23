import { createSoftwareVideoWorker } from './protocol.ts';
import { pictureColorSpace, type DecodedPicture } from './streamCodec.ts';

export interface SoftwareSample {
  data: Uint8Array<ArrayBuffer>;
  description?: Uint8Array<ArrayBuffer>;
  /** With a description: the colour space the decoded pixels are in. */
  colorSpace?: PredefinedColorSpace;
}

export type SoftwareReply = { bitmap: ImageBitmap; colorSpace: PredefinedColorSpace } | { error: string; unsupported: boolean };

interface QueuedSample {
  timestamp: number;
  sample: SoftwareSample;
  discarded: boolean;
}

interface Callbacks {
  output: (timestamp: number, picture: DecodedPicture) => void;
  error: (error: Error) => void;
}

export class SoftwareVideoDecoder {
  #worker: Worker;
  #callbacks: Callbacks;
  #state: CodecState = 'unconfigured';
  #description?: Uint8Array<ArrayBuffer>;
  #colorSpace: PredefinedColorSpace = 'srgb';
  #queue: QueuedSample[] = [];
  #decoding: QueuedSample | null = null;
  #timer?: ReturnType<typeof setTimeout>;

  constructor(callbacks: Callbacks) {
    this.#callbacks = callbacks;
    this.#worker = createSoftwareVideoWorker();
    this.#worker.onmessage = ({ data }: MessageEvent<SoftwareReply>) => this.#receive(data);
    this.#worker.onerror = this.#worker.onmessageerror = () => this.#fail('Could not start the software decoder.', true);
  }

  get state(): CodecState { return this.#state; }
  get decodeQueueSize(): number { return this.#queue.length + (this.#decoding && !this.#decoding.discarded ? 1 : 0); }

  configure(config: VideoDecoderConfig): void {
    if (this.#state === 'closed' || !config.codec.startsWith('avc1.') || !(config.description instanceof Uint8Array)) {
      throw new Error('Invalid software decoder configuration.');
    }
    this.reset();
    this.#description = config.description.slice();
    // The decoder turns Y'CbCr into R'G'B' with the stream's matrix and leaves the primaries as
    // they are, so its pixels are in the colour space the stream says.
    this.#colorSpace = pictureColorSpace(config.colorSpace?.primaries);
    this.#state = 'configured';
  }

  decode(data: Uint8Array<ArrayBuffer>, timestamp: number): void {
    if (this.#state !== 'configured') throw new Error('The software decoder is not configured.');
    const sample: SoftwareSample = this.#description
      ? { data, description: this.#description, colorSpace: this.#colorSpace }
      : { data };
    this.#queue.push({ timestamp, sample, discarded: false });
    this.#description = undefined;
    this.#next();
  }

  reset(): void {
    if (this.#state === 'closed') return;
    this.#state = 'unconfigured';
    this.#description = undefined;
    this.#queue.length = 0;
    if (this.#decoding) this.#decoding.discarded = true;
  }

  close(): void {
    if (this.#state === 'closed') return;
    this.reset();
    this.#state = 'closed';
    clearTimeout(this.#timer);
    this.#decoding = null;
    this.#worker.terminate();
  }

  #next(): void {
    if (this.#decoding || !this.#queue.length) return;
    const next = this.#decoding = this.#queue.shift()!;
    this.#timer = setTimeout(() => this.#fail('The software decoder stopped responding.', true), 8000);
    try {
      this.#worker.postMessage(next.sample);
    } catch {
      queueMicrotask(() => this.#fail('Could not send video to the software decoder.', true));
    }
  }

  #receive(reply: SoftwareReply): void {
    clearTimeout(this.#timer);
    const current = this.#decoding;
    this.#decoding = null;
    if (!current || current.discarded) {
      if ('bitmap' in reply) reply.bitmap.close();
    } else if ('error' in reply) {
      this.#fail(reply.error, reply.unsupported);
      return;
    } else {
      const { bitmap } = reply;
      this.#callbacks.output(current.timestamp, {
        source: bitmap, width: bitmap.width, height: bitmap.height, colorSpace: reply.colorSpace,
        close: () => bitmap.close(),
      });
    }
    this.#next();
  }

  #fail(message: string, unsupported: boolean): void {
    if (this.#state === 'closed') return;
    this.close();
    const error = new Error(message);
    if (unsupported) error.name = 'NotSupportedError';
    this.#callbacks.error(error);
  }
}
