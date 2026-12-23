// SPDX-License-Identifier: MPL-2.0

// The microphone's first channel, handed to the page a block at a time as
// it's heard, for dictation (src/Dictation.tsx). It makes no sound.
class Hear extends AudioWorkletProcessor {
  process(inputs) {
    const channel = inputs[0]?.[0];
    if (channel) this.port.postMessage(channel.slice(0));
    return true;
  }
}
registerProcessor("hear", Hear);
