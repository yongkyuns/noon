import { readCueSheet } from "./narration-cue-sheet.js";

// Match the shared PCM16 importer budget. Check before reading Blob bytes.
const MAX_WAV_BYTES = 33 * 1024 * 1024;

export class NarrationRecording {
  #prepare;
  #current = null;

  constructor(prepare) {
    this.#prepare = prepare;
  }

  // The authoring worker serializes these file operations and scene Runs.
  async select(file) {
    if (!(file instanceof Blob) || file.size === 0 || file.size > MAX_WAV_BYTES) {
      throw new Error("Choose a PCM16 WAV recording up to 33 MiB");
    }
    const bytes = await file.arrayBuffer();
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
    const recording = Array.from(digest, byte => byte.toString(16).padStart(2, "0")).join("");
    if (recording === this.#current?.summary.recording) return this.#current.summary;
    const prepared = this.#prepare(new Uint8Array(bytes));
    try {
      const summary = { recording, duration: prepared.duration, peaks: prepared.waveform() };
      this.#current?.prepared.free();
      this.#current = { prepared, summary };
      return summary;
    } catch (error) {
      prepared.free();
      throw error;
    }
  }

  prepareRun(sheet) {
    if (this.#current === null) throw new Error("Choose the narration WAV before rebuilding the preview");
    const { prepared, summary } = this.#current;
    const cues = readCueSheet(sheet, summary.recording, summary.duration);
    return prepared.withCues(
      cues.map(cue => cue.name),
      Float64Array.from(cues, cue => cue.start),
      Float64Array.from(cues, cue => cue.end),
    );
  }
}
