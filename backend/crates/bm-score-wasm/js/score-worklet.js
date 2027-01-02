// Web Audio AudioWorkletProcessor backed by bm-score-wasm (WasmStreamer).
// Host page loads the .sco bytes, decodes upcoming POOL segments via
// AudioContext.decodeAudioData, and posts mono Float32Arrays over MessagePort.

class StorycastScoreProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.streamer = null;
    this.port.onmessage = (ev) => {
      const msg = ev.data;
      if (!msg || !msg.type) return;
      if (msg.type === "init" && globalThis.bmScoreWasm) {
        this.streamer = new globalThis.bmScoreWasm.WasmStreamer(msg.scoreBytes);
        this.port.postMessage({
          type: "ready",
          totalSamples: this.streamer.total_samples(),
        });
      } else if (msg.type === "pcm" && this.streamer) {
        this.streamer.register_pcm(msg.poolIndex, msg.samples);
      } else if (msg.type === "evict" && this.streamer) {
        this.streamer.unregister_pcm(msg.poolIndex);
      } else if (msg.type === "controls" && this.streamer) {
        this.streamer.set_controls(
          msg.pauseScale ?? 1.0,
          msg.sfxEnabled ?? true,
          msg.ambienceGainDb ?? 0.0,
          msg.musicGainDb ?? 0.0,
          msg.mutedTracks ?? 0,
        );
      } else if (msg.type === "seek" && this.streamer) {
        this.streamer.seek_ms(msg.targetMs ?? 0);
      }
    };
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    if (!out || out.length === 0) return true;
    const ch0 = out[0];
    if (!this.streamer || this.streamer.is_finished()) {
      ch0.fill(0);
    } else {
      this.streamer.process_block(ch0);
    }
    for (let c = 1; c < out.length; c++) {
      out[c].set(ch0);
    }
    return true;
  }
}

registerProcessor("storycast-score-processor", StorycastScoreProcessor);
