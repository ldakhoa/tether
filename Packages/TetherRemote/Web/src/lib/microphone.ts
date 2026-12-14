import type { Connection } from './connection.ts';
import { LiveStore } from './liveStore.ts';

type Link = Pick<Connection, 'on' | 'send' | 'protocolVersion' | 'isConnected' | 'sendMicrophonePacket'>;
type Status = 'off' | 'waiting' | 'live';
type HostState = { microphoneId: number; active: boolean; reason: string };
type Capture = {
  id: number;
  streamId: number;
  context: AudioContext;
  media?: MediaStream;
  source?: MediaStreamAudioSourceNode;
  node?: AudioWorkletNode;
  requested: boolean;
  timeout?: ReturnType<typeof setTimeout>;
};

export class BrowserMicrophone {
  readonly available = new LiveStore<ReadonlySet<number>>(new Set());
  readonly status = new LiveStore<Status>('off');
  #connection: Link | null = null;
  #say: (message: string) => void = () => {};
  #nextId = 1;
  #capture: Capture | null = null;

  attach(connection: Link, say: (message: string) => void): () => void {
    this.#connection = connection;
    this.#say = say;
    const reset = () => {
      this.stop('', false);
      this.available.set(new Set());
    };
    const hide = () => this.stop();
    const visibility = () => { if (document.hidden) hide(); };
    const remove = ({ streamId }: { streamId: number }) => {
      if (this.#capture?.streamId === streamId) this.stop();
      if (!this.available.getSnapshot().has(streamId)) return;
      const streams = new Set(this.available.getSnapshot());
      streams.delete(streamId);
      this.available.set(streams);
    };
    const offs = [
      connection.on('microphoneAvailable', ({ streamId, available }) => {
        if (!available) remove({ streamId });
        else if (connection.protocolVersion >= 12) this.available.set(new Set(this.available.getSnapshot()).add(streamId));
      }),
      connection.on('microphoneState', (state: HostState) => this.#acknowledge(state)),
      connection.on('streamStopped', remove),
      connection.on('streamEnded', remove),
      connection.on('disconnected', reset),
      connection.on('established', reset),
    ];
    document.addEventListener('visibilitychange', visibility);
    window.addEventListener('pagehide', hide);
    return () => {
      for (const off of offs) off();
      document.removeEventListener('visibilitychange', visibility);
      window.removeEventListener('pagehide', hide);
      this.stop();
      this.available.set(new Set());
      this.#connection = null;
    };
  }

  async toggle(streamId: number): Promise<void> {
    if (this.#capture) { this.stop(); return; }
    const connection = this.#connection;
    if (document.hidden || !connection?.isConnected || connection.protocolVersion < 12 || !this.available.getSnapshot().has(streamId)) return;
    if (!globalThis.isSecureContext || !navigator.mediaDevices?.getUserMedia || typeof AudioWorkletNode === 'undefined') {
      this.#say('Microphone sharing requires a supported browser on HTTPS or localhost.');
      return;
    }
    let context: AudioContext;
    try { context = new AudioContext({ latencyHint: 'interactive' }); }
    catch { this.#say('This browser couldn’t start audio.'); return; }
    const capture: Capture = { id: this.#nextId++, context, streamId, requested: false };
    this.#capture = capture;
    this.status.set('waiting');
    const ended = () => { if (this.#capture === capture) this.stop('Microphone sharing stopped.'); };
    capture.timeout = setTimeout(ended, 30_000);
    try {
      await Promise.all([
        context.resume(),
        context.audioWorklet.addModule(new URL('./microphone.worklet.js', import.meta.url)),
        navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true }, video: false }).then((media) => {
          if (this.#capture !== capture) { for (const track of media.getTracks()) track.stop(); return; }
          capture.media = media;
          const track = media.getAudioTracks()[0];
          if (!track || track.readyState !== 'live') throw new Error();
          track.onended = ended;
          track.onmute = ended;
        }),
      ]);
      if (this.#capture !== capture) return;
      if (document.hidden || context.state !== 'running' || !capture.media) { ended(); return; }
      context.onstatechange = () => { if (context.state !== 'running') ended(); };
      capture.source = context.createMediaStreamSource(capture.media);
      const node = new AudioWorkletNode(context, 'tether-microphone', {
        numberOfInputs: 1, numberOfOutputs: 0, channelCount: 1, channelCountMode: 'explicit',
      });
      capture.node = node;
      node.onprocessorerror = ended;
      node.port.onmessage = ({ data: packet }) => {
        if (this.#capture !== capture || this.status.getSnapshot() !== 'live') return;
        if (document.hidden) { this.stop(); return; }
        try {
          node.port.postMessage(null);
          if (context.currentTime - packet.time > 0.1) return;
          if (!connection.sendMicrophonePacket(capture.id, new Uint8Array(packet.data))) ended();
        } catch { ended(); }
      };
      clearTimeout(capture.timeout);
      capture.timeout = setTimeout(ended, 5_000);
      capture.requested = true;
      if (!connection.send({ type: 'microphone', streamId, microphoneId: capture.id, active: true })) ended();
    } catch (error) {
      if (this.#capture !== capture) return;
      this.stop(error instanceof DOMException && error.name === 'NotAllowedError'
        ? 'Microphone access was denied. Allow it in this browser’s site settings to try again.'
        : 'Couldn’t start your microphone. Check the browser and audio input settings.');
    }
  }

  #acknowledge({ microphoneId, active, reason }: HostState): void {
    const capture = this.#capture;
    if (!capture?.requested || capture.id !== microphoneId) return;
    if (!active) { this.stop(reason, false); return; }
    if (this.status.getSnapshot() === 'live') return;
    if (document.hidden || !capture.node || !capture.source) { this.stop(); return; }
    clearTimeout(capture.timeout);
    try {
      capture.source.connect(capture.node);
      this.status.set('live');
    } catch { this.stop('Couldn’t connect your microphone.'); }
  }

  stop(reason = '', notify = true): void {
    const capture = this.#capture;
    if (!capture) return;
    this.#capture = null;
    clearTimeout(capture.timeout);
    for (const track of capture.media?.getTracks() ?? []) {
      track.onended = track.onmute = null;
      track.stop();
    }
    capture.context.onstatechange = null;
    capture.source?.disconnect();
    if (capture.node) {
      capture.node.onprocessorerror = capture.node.port.onmessage = null;
      capture.node.port.close();
      capture.node.disconnect();
    }
    void capture.context.close().catch(() => {});
    this.status.set('off');
    if (reason) this.#say(reason);
    if (notify && capture.requested) {
      try { this.#connection?.send({ type: 'microphone', streamId: capture.streamId, microphoneId: capture.id, active: false }); }
      catch {}
    }
  }
}

export const pageMicrophone = new BrowserMicrophone();
