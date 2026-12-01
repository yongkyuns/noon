import { PythonAuthoringClient } from "./authoring-client.js";
import { AuthoringExecutionClient } from "./authoring-execution-client.js";
import { PlaygroundPlaybackControls } from "./playground-playback-controls.js";
import { cueSheet, readCueSheet, MAX_CUES, MAX_CUE_SHEET_BYTES } from "./narration-cue-sheet.js";

const element = id => document.getElementById(id);
const recordingInput = element("recording-file");
const cueInput = element("cue-file");
const source = element("scene-source");
const fieldset = element("cue-inputs");
const cueRows = element("cues");
const add = element("add-cue");
const save = element("save-cues");
const build = element("build-preview");
const status = element("editor-status");
const waveform = element("waveform");
const paint = waveform.getContext("2d");
const colors = getComputedStyle(waveform);
let authoring;
let recording;
let cues = [];
let active = null;
let drag = null;
let preview = null;
let busy = false;

function message(text, error = false) {
  status.textContent = text;
  status.dataset.error = String(error);
}

function client() {
  if (!authoring || authoring.terminated) authoring = new PythonAuthoringClient();
  return authoring;
}

function controlsChanged() {
  fieldset.disabled = busy;
  source.disabled = busy;
  add.disabled = !recording || cues.length >= MAX_CUES;
  save.disabled = !recording;
  cueInput.disabled = !recording;
  build.disabled = busy || !recording || source.value.trim() === "";
}

function draftChanged() {
  controlsChanged();
  message(preview ? "Changes are ready to preview." : "Ready to build the preview.");
}

async function perform(label, action) {
  if (busy) return;
  busy = true;
  controlsChanged();
  message(label);
  try {
    await action();
  } catch (error) {
    message(error?.message ?? String(error), true);
  } finally {
    busy = false;
    controlsChanged();
  }
}

function defaultCues(duration) {
  return ["first", "second", "third"].map((name, i) => ({
    name, start: duration * (0.1 + i * 0.25), end: duration * (0.2 + i * 0.25), provenance: "manual",
  }));
}

function updateSelection(cue) {
  active = cue;
  for (const row of cueRows.children) row.toggleAttribute("data-selected", row.cue === cue);
  element("cue-help").hidden = cue === null;
  waveform.toggleAttribute("data-cue", cue !== null);
  drawWaveform();
}

function cueField(row, labelText, key, cue) {
  const label = document.createElement("label");
  label.textContent = labelText;
  const input = document.createElement("input");
  input.value = cue[key];
  if (key === "name") {
    input.maxLength = 128;
    input.autocomplete = "off";
  } else {
    input.type = "number";
    input.min = "0";
    input.max = String(recording.duration);
    input.step = "any";
  }
  input.addEventListener("focus", () => updateSelection(cue));
  input.addEventListener("input", () => {
    cue[key] = key === "name" ? input.value : input.valueAsNumber;
    draftChanged();
    drawWaveform();
  });
  label.append(input);
  row.append(label);
}

function renderCues() {
  cueRows.replaceChildren();
  for (const cue of cues) {
    const row = document.createElement("div");
    row.className = "cue-row";
    row.cue = cue;
    cueField(row, "Name", "name", cue);
    cueField(row, "Start (s)", "start", cue);
    cueField(row, "End (s)", "end", cue);
    const remove = document.createElement("button");
    remove.type = "button";
    remove.textContent = "Remove";
    remove.addEventListener("focus", () => updateSelection(cue));
    remove.addEventListener("click", () => {
      cues = cues.filter(candidate => candidate !== cue);
      if (active === cue) active = cues[0] ?? null;
      renderCues();
      draftChanged();
    });
    row.append(remove);
    cueRows.append(row);
  }
  updateSelection(active);
  controlsChanged();
}

function drawWaveform() {
  const { width, height } = waveform;
  paint.clearRect(0, 0, width, height);
  paint.fillStyle = colors.getPropertyValue("--border");
  paint.fillRect(0, height / 2, width, 1);
  if (!recording) return;
  const { duration, peaks } = recording;
  const x = seconds => Math.max(0, Math.min(width - 2, seconds / duration * width));
  if (active && active.start < active.end) {
    paint.fillStyle = colors.getPropertyValue("--cue-fill");
    paint.fillRect(x(active.start), 0, x(active.end) - x(active.start), height);
  }
  paint.fillStyle = colors.getPropertyValue("--wave");
  const binWidth = width * 2 / peaks.length;
  const y = value => height / 2 - Math.max(-1, Math.min(1, value)) * height * 0.46;
  for (let i = 0; i < peaks.length; i += 2) {
    const top = y(peaks[i + 1]);
    paint.fillRect(i / 2 * binWidth, top, Math.max(1, binWidth - 0.25), Math.max(1, y(peaks[i]) - top));
  }
  paint.fillStyle = colors.getPropertyValue("--cue-edge");
  for (const cue of cues) {
    if (cue !== active) paint.fillRect(x(cue.start), 0, 2, 10);
  }
  if (active) {
    paint.fillRect(x(active.start), 0, 2, height);
    paint.fillRect(x(active.end), 0, 2, height);
  }
}

function waveformTime(event) {
  const rect = waveform.getBoundingClientRect();
  return Math.max(0, Math.min(recording.duration, (event.clientX - rect.left) / rect.width * recording.duration));
}

waveform.addEventListener("pointerdown", event => {
  if (!active || busy || drag || event.button !== 0 || !Number.isFinite(active.start) ||
      active.start < 0 || !Number.isFinite(active.end) || active.end <= active.start ||
      active.end > recording.duration) return;
  const time = waveformTime(event);
  const key = Math.abs(time - active.start) <= Math.abs(time - active.end) ? "start" : "end";
  const hitWindow = recording.duration * 20 / waveform.clientWidth;
  if (Math.abs(time - active[key]) > hitWindow) return;
  drag = { pointerId: event.pointerId, cue: active, key };
  waveform.setPointerCapture(event.pointerId);
});
waveform.addEventListener("pointermove", event => {
  if (drag?.pointerId !== event.pointerId || busy) return;
  const { cue, key } = drag;
  const duration = recording.duration;
  const gap = Math.min(0.001, duration / 100, (cue.end - cue.start) / 2);
  const time = Math.round(waveformTime(event) / gap) * gap;
  cue[key] = key === "start"
    ? Math.max(0, Math.min(time, cue.end - gap))
    : Math.min(duration, Math.max(time, cue.start + gap));
  const row = Array.from(cueRows.children).find(row => row.cue === cue);
  row.querySelectorAll("input")[key === "start" ? 1 : 2].value = cue[key];
  draftChanged();
  drawWaveform();
});
waveform.addEventListener("lostpointercapture", () => { drag = null; });

recordingInput.addEventListener("change", () => {
  const file = recordingInput.files[0];
  recordingInput.value = "";
  if (!file) return;
  void perform("Preparing waveform…", async () => {
    const summary = await client().selectNarrationRecording(file);
    if (summary.recording !== recording?.recording) {
      cues = defaultCues(summary.duration);
      active = cues[0];
    }
    recording = summary;
    element("recording-details").textContent = file.name;
    element("recording-duration").textContent = `${summary.duration.toFixed(2)} s`;
    renderCues();
    draftChanged();
  });
});

cueInput.addEventListener("change", () => {
  const file = cueInput.files[0];
  cueInput.value = "";
  if (!file || !recording) return;
  void perform("Opening cue sheet…", async () => {
    if (file.size > MAX_CUE_SHEET_BYTES) throw new Error("Cue sheet exceeds 1 MiB");
    cues = readCueSheet(JSON.parse(await file.text()), recording.recording, recording.duration);
    active = cues[0] ?? null;
    renderCues();
    draftChanged();
  });
});

add.addEventListener("click", () => {
  let number = cues.length + 1;
  while (cues.some(cue => cue.name === `cue_${number}`)) number++;
  active = {
    name: `cue_${number}`, start: 0, end: Math.min(1, recording.duration), provenance: "manual",
  };
  cues.push(active);
  renderCues();
  cueRows.lastElementChild.querySelector("input").focus();
  draftChanged();
});

function draftSheet() {
  const sheet = cueSheet(recording.recording, cues);
  return cueSheet(recording.recording, readCueSheet(sheet, recording.recording, recording.duration));
}

save.addEventListener("click", () => {
  try {
    const json = JSON.stringify(draftSheet(), null, 2) + "\n";
    const url = URL.createObjectURL(new Blob([json], { type: "application/json" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = "narration-cues.json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
    message("Cue sheet saved.");
  } catch (error) {
    message(error.message, true);
  }
});

function retirePreview() {
  if (!preview) return;
  clearTimeout(preview.timer);
  preview.controls?.destroy();
  preview.execution.terminate();
  preview = null;
}

async function refreshPreview(entry) {
  if (entry !== preview) return;
  try {
    const state = await entry.execution.state();
    if (entry !== preview) return;
    entry.controls.observe(state);
    entry.timer = setTimeout(() => void refreshPreview(entry), 125);
  } catch (error) {
    if (entry === preview) {
      retirePreview();
      message(error.message, true);
    }
  }
}

build.addEventListener("click", () => {
  void perform("Building scene preview…", async () => {
    const sheet = draftSheet();
    const authored = await client().run(source.value, {}, {
      narration: sheet,
      preparedPlayback: true,
      loopPlayback: false,
      onSemanticContinuation() {
        throw new Error("Use finite scene declarations such as declare_wait and declare_value in this preview.");
      },
    });
    if (authored.duration <= 0) {
      await authoring.releaseSemanticExecution(authored.semanticExecution.contextId);
      throw new Error("The scene has no authored playback time.");
    }
    retirePreview();
    const execution = new AuthoringExecutionClient(element("scene"), {
      onError: error => message(error.message, true),
    });
    try {
      await execution.startSemanticExecution(authored.semanticExecution, {
        authoringClient: authoring, initiallyPaused: true, loopDurationSeconds: authored.duration,
      });
      const controls = new PlaygroundPlaybackControls(execution, element("preview"), {
        durationSeconds: authored.duration,
        audioLabel: "Narration",
        onError: error => message(error.message, true),
      });
      const entry = { execution, controls, timer: null };
      preview = entry;
      await refreshPreview(entry);
      if (entry === preview) message("Preview ready.");
    } catch (error) {
      execution.terminate();
      throw error;
    }
  });
});

source.addEventListener("input", draftChanged);
void fetch("./python/examples/narration_cue_preview.py").then(response => {
  if (!response.ok) throw new Error("Unable to load the starter scene");
  return response.text();
}).then(text => {
  if (source.value === "") source.value = text;
  controlsChanged();
}).catch(error => message(error.message, true));

window.addEventListener("pagehide", event => {
  if (event.persisted) return;
  retirePreview();
  authoring?.terminate();
});
drawWaveform();
