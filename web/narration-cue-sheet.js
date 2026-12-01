const SHA256 = /^[a-f0-9]{64}$/;
export const MAX_CUES = 1000;
export const MAX_CUE_SHEET_BYTES = 1024 * 1024;

// The on-disk authoring input describes times against one original WAV file.
export function cueSheet(recording, cues) {
  return { version: 1, recording, cues };
}

export function readCueSheet(value, recording, duration) {
  if (value?.version !== 1 || typeof value.recording !== "string" || !SHA256.test(value.recording) ||
      !Array.isArray(value.cues) || value.cues.length > MAX_CUES) {
    throw new Error("Invalid narration cue sheet");
  }
  if (value.recording !== recording) {
    throw new Error("This cue sheet belongs to a different WAV recording");
  }
  const names = new Set();
  const encoder = new TextEncoder();
  return value.cues.map(cue => {
    if (cue?.provenance !== "manual" || typeof cue.name !== "string" || !cue.name.trim() ||
        cue.name.includes("\0") || encoder.encode(cue.name).length > 128 || names.has(cue.name)) {
      throw new Error("Cue names must be unique and nonblank, up to 128 UTF-8 bytes");
    }
    if (!Number.isFinite(cue.start) || !Number.isFinite(cue.end) ||
        cue.start < 0 || cue.end <= cue.start || cue.end > duration) {
      throw new Error(`Check the start and end of “${cue.name}”`);
    }
    names.add(cue.name);
    return { name: cue.name, start: cue.start, end: cue.end, provenance: "manual" };
  }).sort((a, b) => a.start - b.start);
}
