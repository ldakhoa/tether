import { medianAndP95, Ring } from './bench.ts';

const MAX_FRAMES = 3600;
const LIVE_FRAMES = 300;

interface Arrival {
  receivedMs: number;
  capturedMs?: number;
  decodedMs?: number;
}

interface Timing extends Arrival {
  drawnMs: number;
}

export class StreamLatency {
  #stream: number | null = null;
  #pending = new Map<number, Arrival>();
  #samples = new Ring<Timing>(MAX_FRAMES);

  tracks(stream: number): boolean {
    return stream === this.#stream;
  }

  select(stream: number | null): void {
    this.#stream = stream;
    this.#pending.clear();
    this.#samples.clear();
  }

  received(stream: number, captureUs: number, receivedMs: number, capturedMs?: number): void {
    if (stream !== this.#stream) return;
    this.#pending.set(captureUs, { receivedMs, capturedMs });
    if (this.#pending.size > 64) this.#pending.delete(this.#pending.keys().next().value!);
  }

  decoded(stream: number, captureUs: number, decodedMs: number): void {
    if (stream !== this.#stream) return;
    const arrival = this.#pending.get(captureUs);
    if (arrival && decodedMs >= arrival.receivedMs && Number.isFinite(decodedMs)) arrival.decodedMs ??= decodedMs;
  }

  drawn(stream: number, captureUs: number, drawnMs: number): void {
    if (stream !== this.#stream) return;
    const arrival = this.#pending.get(captureUs);
    if (!arrival) return;
    this.#pending.delete(captureUs);
    const browserMs = drawnMs - arrival.receivedMs;
    if (!Number.isFinite(browserMs) || browserMs < 0) return;
    const { capturedMs, receivedMs, decodedMs } = arrival;
    this.#samples.push({
      receivedMs, drawnMs,
      capturedMs: capturedMs !== undefined && capturedMs <= receivedMs && Number.isFinite(drawnMs - capturedMs)
        ? capturedMs : undefined,
      decodedMs: decodedMs !== undefined && decodedMs <= drawnMs ? decodedMs : undefined,
    });
  }

  summary(window: 'live' | 'session') {
    const samples = this.#samples.toArray().slice(window === 'live' ? -LIVE_FRAMES : -MAX_FRAMES);
    const synced = samples.filter((sample): sample is Timing & { capturedMs: number } => sample.capturedMs !== undefined);
    const decoded = samples.filter((sample): sample is Timing & { decodedMs: number } => sample.decodedMs !== undefined);
    return {
      frames: samples.length,
      synchronizedFrames: synced.length,
      captureToReceiveMs: medianAndP95(synced.map(sample => sample.receivedMs - sample.capturedMs)),
      receiveToDecodeMs: medianAndP95(decoded.map(sample => sample.decodedMs - sample.receivedMs)),
      decodeToDrawMs: medianAndP95(decoded.map(sample => sample.drawnMs - sample.decodedMs)),
      receiveToDrawMs: medianAndP95(samples.map(sample => sample.drawnMs - sample.receivedMs)),
      captureToDrawMs: medianAndP95(synced.map(sample => sample.drawnMs - sample.capturedMs)),
    };
  }
}

export const streamLatency = import.meta.env?.DEV ? new StreamLatency() : null;
