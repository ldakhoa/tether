class MicrophoneProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.packet = new DataView(new ArrayBuffer(1920));
    this.offset = 0;
    this.pending = 0;
    this.previous = 0;
    this.phase = 0;
    this.port.onmessage = () => { this.pending = Math.max(0, this.pending - 1); };
  }

  process(inputs) {
    const mono = inputs[0]?.[0];
    if (!mono) return true;
    for (const sample of mono) {
      this.phase += 48000;
      while (this.phase >= sampleRate) {
        this.phase -= sampleRate;
        const value = sample + (this.previous - sample) * this.phase / 48000;
        this.packet.setInt16(this.offset, Math.max(-32768, Math.min(32767, Math.round(value * 32768))), true);
        this.offset += 2;
        if (this.offset === 1920) {
          if (this.pending < 3) {
            const data = this.packet.buffer;
            this.port.postMessage({ data, time: currentTime }, [data]);
            this.pending++;
            this.packet = new DataView(new ArrayBuffer(1920));
          }
          this.offset = 0;
        }
      }
      this.previous = sample;
    }
    return true;
  }
}

registerProcessor('tether-microphone', MicrophoneProcessor);
