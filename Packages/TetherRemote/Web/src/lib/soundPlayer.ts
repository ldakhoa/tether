// Plays the device's sound: decodes Opus packets with WebCodecs' `AudioDecoder` and schedules each
// on a Web Audio context as `SoundSchedule` says. The context is made, or resumed, only from a
// click, since browsers start no sound before one. While the tab is hidden nothing is decoded or
// played.

import { SoundSchedule } from './sound.ts';
import type { ScheduleCounts, SoundPacketMessage } from './sound.ts';

const SAMPLE_RATE = 48_000;
const CHANNELS = 2;

/** Whether the browser can decode Opus: WebCodecs' audio decoder, which secure pages get. */
export function hasOpusDecoder(): boolean {
  return typeof globalThis.AudioDecoder === 'function'
    && typeof globalThis.EncodedAudioChunk === 'function'
    && typeof globalThis.AudioContext === 'function';
}

/**
 * What a page under test may read of the sound it decoded, set as `globalThis.__tetherSoundProbe`
 * before the page loads: the first channel's samples of each packet, how long ago the host captured
 * it and how much sound waited when it was scheduled. Nothing reads it in normal use.
 */
export interface SoundProbe {
  (piece: {
    samples: Float32Array;
    sampleRate: number;
    captureTimeUs: number;
    ageMs: number | undefined;
    leadMs: number;
    counts: ScheduleCounts;
  }): void;
}

export class SoundPlayer {
  #context: AudioContext | null = null;
  #decoder: AudioDecoder | null = null;
  #schedule = new SoundSchedule();
  #sources = new Set<AudioBufferSourceNode>();
  /** How long ago each packet still being decoded was captured, by its timestamp. */
  #ages = new Map<number, { ageMs: number | undefined; pageMs: number }>();
  #hidden = false;
  #onUnlocked: () => void;

  constructor(onUnlocked: () => void) {
    this.#onUnlocked = onUnlocked;
  }

  /** The browser lets the page play: its context runs. */
  get unlocked(): boolean {
    return this.#context?.state === 'running';
  }

  /** Makes or resumes the audio context; call it only while handling a click or a key press. */
  unlock(): void {
    if (!hasOpusDecoder()) return;
    if (!this.#context) {
      this.#context = new AudioContext({ sampleRate: SAMPLE_RATE, latencyHint: 'interactive' });
      this.#context.addEventListener('statechange', () => this.#onUnlocked());
    }
    if (this.#context.state !== 'running') {
      void this.#context.resume().then(() => this.#onUnlocked(), () => {});
    }
    this.#onUnlocked();
  }

  setHidden(hidden: boolean): void {
    if (hidden === this.#hidden) return;
    this.#hidden = hidden;
    if (hidden) this.stop();
  }

  /** Decodes and schedules one packet of the device being heard. */
  play(packet: SoundPacketMessage, ageMs: number | undefined): void {
    const context = this.#context;
    if (this.#hidden || !context || context.state !== 'running') return;
    const decoder = this.#ensureDecoder();
    if (!decoder) return;
    this.#ages.set(packet.captureTimeUs, { ageMs, pageMs: performance.now() });
    if (this.#ages.size > 64) this.#ages.delete(this.#ages.keys().next().value as number);
    try {
      decoder.decode(new EncodedAudioChunk({
        type: 'key',
        timestamp: packet.captureTimeUs,
        duration: Math.round(packet.frames / SAMPLE_RATE * 1e6),
        data: packet.data,
      }));
    } catch {
      this.#resetDecoder();
    }
  }

  /** Stops what plays and forgets what was scheduled. */
  stop(): void {
    for (const source of this.#sources) {
      try { source.stop(); } catch { /* already ended */ }
    }
    this.#sources.clear();
    this.#schedule.reset();
    this.#ages.clear();
    this.#resetDecoder();
  }

  close(): void {
    this.stop();
    void this.#context?.close().catch(() => {});
    this.#context = null;
  }

  #ensureDecoder(): AudioDecoder | null {
    if (this.#decoder && this.#decoder.state === 'configured') return this.#decoder;
    try {
      const decoder = new AudioDecoder({
        output: (data) => {
          if (decoder === this.#decoder) this.#output(data);
          else data.close();
        },
        error: () => {
          if (decoder === this.#decoder) this.#resetDecoder();
        },
      });
      decoder.configure({ codec: 'opus', sampleRate: SAMPLE_RATE, numberOfChannels: CHANNELS });
      this.#decoder = decoder;
      return decoder;
    } catch {
      this.#decoder = null;
      return null;
    }
  }

  #resetDecoder(): void {
    const decoder = this.#decoder;
    this.#decoder = null;
    if (decoder && decoder.state !== 'closed') {
      try { decoder.close(); } catch { /* closed by its error */ }
    }
  }

  #output(data: AudioData): void {
    const context = this.#context;
    const age = this.#ages.get(data.timestamp);
    this.#ages.delete(data.timestamp);
    try {
      if (!context || context.state !== 'running' || this.#hidden) return;
      const channels = data.numberOfChannels;
      const buffer = context.createBuffer(channels, data.numberOfFrames, data.sampleRate);
      for (let channel = 0; channel < channels; channel += 1) {
        const samples = new Float32Array(data.numberOfFrames);
        data.copyTo(samples, { planeIndex: channel, format: 'f32-planar' });
        buffer.copyToChannel(samples, channel);
      }
      const now = context.currentTime;
      const at = this.#schedule.place(buffer.duration, now, age?.ageMs, age?.pageMs ?? performance.now());
      const probe = (globalThis as { __tetherSoundProbe?: SoundProbe }).__tetherSoundProbe;
      if (typeof probe === 'function') {
        probe({
          samples: buffer.getChannelData(0).slice(),
          sampleRate: buffer.sampleRate,
          captureTimeUs: data.timestamp,
          ageMs: age?.ageMs,
          leadMs: this.#schedule.leadMs(now),
          counts: { ...this.#schedule.counts },
        });
      }
      if (at === null) return;
      const source = context.createBufferSource();
      source.buffer = buffer;
      source.connect(context.destination);
      source.addEventListener('ended', () => this.#sources.delete(source));
      this.#sources.add(source);
      source.start(at);
    } finally {
      data.close();
    }
  }
}
