import assert from "node:assert/strict";
import test from "node:test";
import { cueSheet, readCueSheet } from "./narration-cue-sheet.js";
import { NarrationRecording } from "./narration-recording.js";

const manual = (name, start, end) => ({ name, start, end, provenance: "manual" });

test("a saved sheet is tied to the original WAV and reloads sorted manual cues", () => {
  const id = "ab".repeat(32);
  const cues = [manual("late", 1, 2), manual("early", 0.25, 1)];
  const saved = JSON.parse(JSON.stringify(cueSheet(id, cues)));
  assert.deepEqual(readCueSheet(saved, id, 2), [cues[1], cues[0]]);
  assert.throws(() => readCueSheet(saved, "00".repeat(32), 2), /different WAV/);
  assert.throws(() => readCueSheet(cueSheet(id, [manual("x", 1, 3)]), id, 2), /start and end/);
  assert.throws(() => readCueSheet(cueSheet(id, [cues[0], cues[0]]), id, 2), /unique/);
});

test("cue revisions share a prepared recording and replacing the file releases it", async () => {
  const owners = [];
  const recorder = new NarrationRecording(() => {
    const owner = {
      duration: 3,
      waveform: () => new Float32Array([-0.5, 0.75]),
      withCues: (names, starts, ends) => ({ owner, names, starts, ends }),
      free() { this.freed = true; },
    };
    owners.push(owner);
    return owner;
  });
  const file = new Blob(["original WAV"]);
  const selected = await recorder.select(file);
  const before = recorder.prepareRun(cueSheet(selected.recording, [manual("reveal", 0.25, 0.5)]));
  const after = recorder.prepareRun(cueSheet(selected.recording, [manual("reveal", 1, 1.5)]));
  assert.equal(before.owner, after.owner);
  assert.deepEqual([...before.starts], [0.25]);
  assert.deepEqual([...after.starts], [1]);
  assert.equal(owners.length, 1);
  assert.equal(await recorder.select(new Blob(["original WAV"])), selected);
  assert.equal(owners.length, 1);
  const replacement = await recorder.select(new Blob(["replacement WAV"]));
  assert.notEqual(replacement.recording, selected.recording);
  assert.equal(owners[0].freed, true);
  assert.throws(() => recorder.prepareRun(cueSheet(selected.recording, [])), /different WAV/);
});
