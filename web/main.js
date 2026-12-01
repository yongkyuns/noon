import { AuthoringExecutionClient } from "./authoring-execution-client.js";
import { PythonAuthoringClient } from "./authoring-client.js";
import { AuthoringWorkerGeneration } from "./authoring-worker-generation.js";
import { createPlaygroundPreview } from "./playground-preview.js";
import { createPlaygroundDiagnostics } from "./playground-diagnostics.js";
import { authoringSourceDocument } from "./authoring-diagnostic-runtime.js";
import { PlaygroundGeneration } from "./playground-generation.js";
import { PresentationRate } from "./frame-metrics.js";
import { PlaygroundPlaybackControls } from "./playground-playback-controls.js";
import { createRunRequestRouter } from "./playground-run-request-router.js";
import { installPreviewFullscreen } from "./playground-fullscreen.js";
import { installPlaygroundFeedback } from "./playground-feedback.js";
import { installSceneInspection } from "./playground-scene-inspection.js";
import { appendSourceFeedback } from "./playground-feedback-capture.js";
import {
  exampleUrl,
  filterGalleryExamples,
  galleryCategories,
  loadGalleryManifest,
  parityLabel,
  requestedExampleId,
} from "./example-gallery.js";

let canvas = document.querySelector("#scene");
const previousPreview = createPlaygroundPreview(canvas.parentElement);
const status = document.querySelector("#status");
const statusText = document.querySelector("#status-text");
const draftStatus = document.querySelector("#draft-status");
const sceneButton = document.querySelector("#replace-scene");
const autoRunCheckbox = document.querySelector("#auto-run");
const videoFileInput = document.querySelector("#video-file");
const chooseVideoFile = document.querySelector("#choose-video-file");
chooseVideoFile?.addEventListener("click", () => videoFileInput.click());
videoFileInput?.addEventListener("change", () => {
  const file = videoFileInput.files[0];
  chooseVideoFile.textContent = file ? "Video selected" : "Video file";
  chooseVideoFile.title = file?.name ?? "";
});
const patchButton = document.querySelector("#apply-patch");
const patchStatus = document.querySelector("#patch-status");
const resetViewButton = document.querySelector("#preview-reset-view");
let inspectionPlayer = null;
function updateSpatialInspection(nextPlayer, spatial) {
  if (inspectionPlayer !== nextPlayer) inspectionPlayer?.setSpatialInspection(false);
  inspectionPlayer = nextPlayer;
  inspectionPlayer?.setSpatialInspection(spatial);
  resetViewButton.hidden = inspectionPlayer === null;
}
const recoverButton = document.querySelector("#preview-recover");
const sceneSourceEditor = document.querySelector("#python-scene-source");
const diagnosticPanel = createPlaygroundDiagnostics({
  editor: sceneSourceEditor,
  details: document.querySelector("#python-diagnostics"),
  traceback: document.querySelector("#python-traceback"),
});
const sourceEditor = document.querySelector("#python-source");
const sceneTab = document.querySelector("#scene-tab");
const patchTab = document.querySelector("#patch-tab");
const patchPanel = document.querySelector("#patch-editor-panel");
const metricObjects = document.querySelector("#metric-objects");
const metricDraws = document.querySelector("#metric-draws");
const metricUpload = document.querySelector("#metric-upload");
const metricTime = document.querySelector("#metric-time");
const metricFps = document.querySelector("#metric-fps");
const metricFrameGap = document.querySelector("#metric-frame-gap");
const presentationRate = new PresentationRate();
const workspace = document.querySelector(".workspace");
const toolbarActions = document.querySelector(".actions");
const disposeFullscreen = installPreviewFullscreen(
  document.querySelector(".preview-pane"), document.querySelector("#preview-fullscreen"),
);

// The public demo is a source-compatible Python authoring surface. Noon-native patch
// templates and implementation fixtures remain repository assets, not user-facing examples.
patchButton.hidden = true;
patchTab.hidden = true;
patchPanel.hidden = true;
sourceEditor.hidden = true;
sceneTab.hidden = true;
sceneButton.textContent = "Run";

let pythonEditorLoadPromise = null;
function loadEnhancedPythonEditor() {
  pythonEditorLoadPromise ??= import("./python-editor.js").catch((error) => {
    console.warn("Optional Python editor unavailable; using textarea fallback", error);
  });
  return pythonEditorLoadPromise;
}

const GALLERY_PAGE_SIZE = 18;
const METRICS_POLL_MS = 500;
const PLAYBACK_POLL_MS = 100;

const galleryStyle = document.createElement("style");
galleryStyle.textContent = `
  .example-gallery {
    margin-bottom: 1rem;
    border: 1px solid var(--border);
    border-radius: 1rem;
    background: rgb(7 10 16 / 78%);
    overflow: hidden;
  }
  .gallery-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    padding: 0.9rem 1rem;
    border-bottom: 1px solid var(--border);
  }
  .gallery-title { min-width: 0; }
  .gallery-title strong {
    display: block;
    color: #e4e8f2;
    font-size: 0.86rem;
  }
  .gallery-title span {
    display: block;
    margin-top: 0.18rem;
    color: var(--muted-2);
    font-size: 0.68rem;
  }
  .gallery-controls {
    display: flex;
    align-items: center;
    gap: 0.45rem;
  }
  .gallery-controls input,
  .gallery-controls select {
    min-width: 0;
    border: 1px solid #303d58;
    border-radius: 0.58rem;
    background: #111722;
    color: #dbe2ef;
    padding: 0.48rem 0.62rem;
    font: 0.72rem ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .gallery-controls input { width: min(15rem, 30vw); }
  .gallery-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(12.5rem, 1fr));
    gap: 0.72rem;
    padding: 0.85rem;
  }
  .gallery-empty {
    padding: 1.4rem;
    color: var(--muted);
    font-size: 0.76rem;
  }
  .gallery-pager {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.7rem;
    min-height: 3rem;
    padding: 0.55rem 0.85rem;
    border-top: 1px solid var(--border);
    background: rgb(9 13 21 / 72%);
  }
  .gallery-pager[hidden] { display: none; }
  .gallery-pager-status {
    color: var(--muted-2);
    font: 0.68rem ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .gallery-pager-actions {
    display: flex;
    gap: 0.4rem;
  }
  .gallery-page-button {
    border: 1px solid #303d58;
    border-radius: 0.55rem;
    padding: 0.38rem 0.58rem;
    background: #111722;
    color: #dbe2ef;
    cursor: pointer;
    font-size: 0.7rem;
    font-weight: 700;
  }
  .gallery-page-button:disabled {
    cursor: default;
    opacity: 0.42;
  }
  .example-card {
    min-width: 0;
    padding: 0;
    overflow: hidden;
    border: 1px solid #27334b;
    border-radius: 0.78rem;
    background: #0c111b;
    color: inherit;
    cursor: pointer;
    text-align: left;
    content-visibility: auto;
    contain-intrinsic-size: auto 12rem;
  }
  .example-card:hover { border-color: #4a5e87; }
  .example-card[aria-selected="true"] {
    border-color: #8e7cff;
    box-shadow: 0 0 0 1px rgb(142 124 255 / 45%);
  }
  .example-card:focus-visible {
    outline: 2px solid var(--accent-strong);
    outline-offset: 2px;
  }
  .example-thumb {
    display: block;
    width: 100%;
    aspect-ratio: 16 / 9;
    object-fit: contain;
    background: #1c1c1c;
    border-bottom: 1px solid #222d41;
  }
  .example-card-copy { padding: 0.66rem 0.7rem 0.72rem; }
  .example-card-title {
    display: block;
    overflow: hidden;
    color: #e0e5f0;
    font-size: 0.74rem;
    font-weight: 750;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .example-card-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.45rem;
    margin-top: 0.42rem;
  }
  .example-category,
  .example-parity {
    overflow: hidden;
    font-size: 0.61rem;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .example-category { color: #8390a8; }
  .example-parity { color: #b4a8ff; }
  .selected-example {
    display: flex;
    align-items: flex-start;
    gap: 0.8rem;
    min-height: 3.8rem;
    margin-bottom: 1rem;
    padding: 0.75rem 0.85rem;
    border: 1px solid var(--border);
    border-radius: 0.9rem;
    background: rgba(11, 15, 24, 0.92);
  }
  .selected-copy { min-width: 0; flex: 1; }
  .selected-title {
    display: block;
    color: #e3e7f1;
    font-size: 0.78rem;
    font-weight: 750;
  }
  .selected-summary {
    display: block;
    margin-top: 0.18rem;
    color: #8592aa;
    font-size: 0.68rem;
  }
  .selected-credits {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem 0.55rem;
    margin-top: 0.35rem;
    color: #aab5ca;
    font-size: 0.68rem;
  }
  .selected-credits:empty { display: none; }
  .selected-credits a { color: #b1c9fa; }
  .selected-tags {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 0.35rem;
    max-width: 48%;
  }
  .selected-tag {
    padding: 0.22rem 0.4rem;
    border: 1px solid #313d56;
    border-radius: 999px;
    color: #aab5ca;
    font: 0.61rem ui-monospace, SFMono-Regular, Menlo, monospace;
  }
  .selected-tag.parity { color: #c2b8ff; border-color: #514691; }
  .reset-example { white-space: nowrap; }
  @media (max-width: 68rem) {
    .gallery-head { align-items: stretch; flex-direction: column; }
    .gallery-controls { display: grid; grid-template-columns: 1fr 1fr 1fr; }
    .gallery-controls input { width: 100%; }
  }
  @media (max-width: 44rem) {
    .gallery-controls { grid-template-columns: 1fr; }
    .gallery-grid { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 0.55rem; padding: 0.6rem; }
    .gallery-pager { align-items: stretch; flex-direction: column; }
    .gallery-pager-actions { width: 100%; }
    .gallery-page-button { flex: 1; }
    .selected-example { flex-direction: column; }
    .selected-tags { justify-content: flex-start; max-width: none; }
  }
  @media (max-width: 28rem) {
    .gallery-grid { grid-template-columns: 1fr; }
  }
`;
document.head.append(galleryStyle);

let galleryManifest;
try {
  galleryManifest = await loadGalleryManifest();
  if (galleryManifest.examples.length === 0) {
    throw new Error("No runnable examples are ready for the gallery");
  }
} catch (error) {
  // Manifest admission precedes the initialized gallery and its Run handlers.
  showError(error, "Gallery failed");
  patchStatus.value += " · Reload the page to try again";
  sceneButton.disabled = true;
  throw error;
}
const SCENE_EXAMPLES = galleryManifest.examples;

const gallerySection = document.createElement("section");
gallerySection.className = "example-gallery";
gallerySection.setAttribute("aria-label", "Animation scene examples");
const galleryHead = document.createElement("div");
galleryHead.className = "gallery-head";
const galleryTitle = document.createElement("div");
galleryTitle.className = "gallery-title";
galleryTitle.innerHTML = `<strong>Examples</strong><span>Python-authored animation scenes</span>`;
const galleryControls = document.createElement("div");
galleryControls.className = "gallery-controls";
const gallerySearch = document.createElement("input");
gallerySearch.type = "search";
gallerySearch.placeholder = "Search examples";
gallerySearch.setAttribute("aria-label", "Search examples");
const categorySelect = document.createElement("select");
categorySelect.setAttribute("aria-label", "Filter examples by category");
categorySelect.append(new Option("All categories", "all"));
for (const category of galleryCategories(SCENE_EXAMPLES)) {
  categorySelect.append(new Option(category.replace(/^parity\//, ""), category));
}
const paritySelect = document.createElement("select");
paritySelect.setAttribute("aria-label", "Filter examples by parity status");
paritySelect.append(
  new Option("All parity states", "all"),
  new Option("Parity candidate", "candidate"),
  new Option("Parity qualified", "parity-qualified"),
);
galleryControls.append(gallerySearch, categorySelect, paritySelect);
galleryHead.append(galleryTitle, galleryControls);
const galleryGrid = document.createElement("div");
galleryGrid.className = "gallery-grid";
const galleryPager = document.createElement("div");
galleryPager.className = "gallery-pager";
const galleryPagerStatus = document.createElement("span");
galleryPagerStatus.className = "gallery-pager-status";
galleryPagerStatus.setAttribute("aria-live", "polite");
const galleryPagerActions = document.createElement("div");
galleryPagerActions.className = "gallery-pager-actions";
const previousGalleryPage = document.createElement("button");
previousGalleryPage.type = "button";
previousGalleryPage.className = "gallery-page-button";
previousGalleryPage.textContent = "Previous";
const nextGalleryPage = document.createElement("button");
nextGalleryPage.type = "button";
nextGalleryPage.className = "gallery-page-button";
nextGalleryPage.textContent = "Next";
galleryPagerActions.append(previousGalleryPage, nextGalleryPage);
galleryPager.append(galleryPagerStatus, galleryPagerActions);
gallerySection.append(galleryHead, galleryGrid, galleryPager);
workspace.before(gallerySection);

const selectedExampleStrip = document.createElement("div");
selectedExampleStrip.className = "selected-example";
selectedExampleStrip.setAttribute("aria-label", "Selected example");
const selectedCopy = document.createElement("div");
selectedCopy.className = "selected-copy";
const selectedTitle = document.createElement("span");
selectedTitle.className = "selected-title";
const selectedSummary = document.createElement("span");
selectedSummary.className = "selected-summary";
const selectedCredits = document.createElement("span");
selectedCredits.className = "selected-credits";
selectedCopy.append(selectedTitle, selectedSummary, selectedCredits);
const selectedTags = document.createElement("div");
selectedTags.className = "selected-tags";
selectedExampleStrip.append(selectedCopy, selectedTags);
workspace.before(selectedExampleStrip);
const resetButton = document.createElement("button");
resetButton.type = "button";
resetButton.className = "secondary-button reset-example";
resetButton.textContent = "Reset example";
resetButton.disabled = true;
toolbarActions.prepend(resetButton);

let selectedExampleId = null;
let canonicalSource = "";
const authoringWorkers = new AuthoringWorkerGeneration({
  createClient: () => new PythonAuthoringClient(),
  isCurrentRun: (token) => isCurrentRun(token),
});
const drafts = new Map();
const sourceCache = new Map();
const generations = new PlaygroundGeneration();
let player = null;
// Host identity only: the actual endpoint profile, not a source/runtime mirror.
// #2211 removes the old presentation branch at the qualified default cutover.
let preparedPlaybackPlayer = null;
let playbackControls = null;
let playbackDurationSeconds = 4.0;
let rendererBackend = "";
let sceneRunPromise = null;
let latestRunPhaseMetrics = null;
let activeSourceContinuation = null;
let activeRunRequest = null;
let activeRunIdentity = null;
let runtimeStartPromise = null;
let runtimePreparation = null;
let playerNeedsRestart = false;
let runtimeRecoveryPromise = null;
let runtimeFailureRevision = 0;
let busyDepth = 0;
let galleryPage = 0;
let metricsTimer = null;
let metricsPending = null;
let playbackPending = null;
let metricsNextPollAt = 0;
let metricsEpoch = 0;
let autoRunTimer = null;
let autoRunEpoch = 0;

const inspection = installSceneInspection({
  button: document.querySelector("#preview-inspect"),
  panel: document.querySelector("#scene-inspection"),
  target: document.querySelector("#scene-inspection-target"),
  editor: sceneSourceEditor,
  getContext() {
    const active = player;
    const run = activeRunIdentity;
    const currentCanvas = canvas;
    const isCurrent = () => isPreparedPlayback(active) && player === active && canvas === currentCanvas &&
      activeRunIdentity === run && run?.exampleId === selectedExampleId && isCurrentRun(run.token) &&
      busyDepth === 0 && !playerNeedsRestart && runtimeRecoveryPromise === null;
    if (!run || !isCurrent()) {
      throw new Error("Run a scene with seekable playback to inspect its objects.");
    }
    feedback.close();
    cancelAutoRun();
    return { player: active, source: run.source, canvas: currentCanvas, isCurrent };
  },
  onPaused(state) {
    playbackControls?.sync(state);
    setPlaybackRuntimeStatus(state);
  },
});

const feedback = installPlaygroundFeedback(document.querySelector("#preview-comment"), {
  getContext() {
    const active = player;
    const run = activeRunIdentity;
    const example = currentExample();
    const prepared = isPreparedPlayback(active);
    if (!active || (run?.outcome !== "complete" && run?.outcome !== "running") ||
        !example || run.exampleId !== example.id ||
        (!prepared && run.outcome !== "complete") || !isCurrentRun(run.token) || busyDepth > 0 ||
        playerNeedsRestart || runtimeRecoveryPromise !== null) {
      throw new Error("Run a scene and wait for seekable playback before adding feedback.");
    }
    inspection.close();
    cancelAutoRun();
    const capturedCanvas = canvas;
    const release = beginBusy();
    const isCurrent = () => player === active && canvas === capturedCanvas &&
      selectedExampleId === example.id && activeRunIdentity === run && isCurrentRun(run.token) &&
      !playerNeedsRestart && runtimeRecoveryPromise === null;
    return {
      player: active, canvas: capturedCanvas, source: run.source,
      checkReplay: !prepared,
      isCurrent,
      findTargets(capture, { x, y, width, height }) {
        if (!isCurrent() || !isPreparedPlayback(active) || capture.viewRevision === null) return null;
        return active.feedbackTargets({ ...capture.presentationReceipt, viewRevision: capture.viewRevision,
          region: [x, y, width, height] });
      },
      addToSource(capture, selection, comment, identified) {
        if (!isCurrent()) throw new Error("The displayed Run changed. Reopen Comment on the scene you want to annotate.");
        // Update the existing textarea/CodeMirror source without requesting a Run.
        sceneSourceEditor.value = appendSourceFeedback(sceneSourceEditor.value, capture, selection, comment, identified);
        rememberSceneDraft(example);
        updateDraftStatus(example);
        draftStatus.value = "Feedback added to source · preview paused";
      },
      release,
    };
  },
  onPaused(state) {
    playbackControls?.sync(state);
    setPlaybackRuntimeStatus(state);
  },
});

function currentExample() {
  return SCENE_EXAMPLES.find((example) => example.id === selectedExampleId) ?? null;
}

function updateDraftStatus(example = currentExample()) {
  if (example === null) {
    draftStatus.value = "";
    draftStatus.dataset.state = "empty";
    return;
  }
  const matchesActiveRun = activeRunIdentity?.exampleId === example.id &&
    activeRunIdentity.source === sceneSourceEditor.value;
  draftStatus.dataset.exampleId = example.id;
  draftStatus.dataset.activeExampleId = activeRunIdentity?.exampleId ?? "";
  draftStatus.dataset.activeRunGeneration = activeRunIdentity === null
    ? "" : String(activeRunIdentity.token.runGeneration);
  draftStatus.dataset.state = matchesActiveRun ? "applied" : "unapplied";
  if (matchesActiveRun) {
    const outcome = activeRunIdentity.outcome === "error" ? "failed Run"
      : activeRunIdentity.outcome === "complete" ? "last Run" : "current Run";
    draftStatus.value = `${example.title} draft matches the ${outcome}`;
  } else if (activeRunIdentity !== null) {
    const action = autoRunTimer === null ? "Run to apply" : "Auto-run pending";
    draftStatus.value = `${example.title} draft not applied · ${activeRunIdentity.title} remains active · ${action}`;
  } else {
    const action = autoRunTimer === null ? "Run to preview" : "Auto-run pending";
    draftStatus.value = `${example.title} draft ready · ${action}`;
  }
}

function setRunPatchStatus(runToken, message, state) {
  if (!isCurrentRun(runToken) || activeRunIdentity?.token !== runToken) return;
  if (activeRunIdentity.exampleId !== selectedExampleId ||
      activeRunIdentity.source !== sceneSourceEditor.value) {
    updateDraftStatus();
    return;
  }
  patchStatus.value = message;
  patchStatus.dataset.state = state;
  patchStatus.dataset.exampleId = activeRunIdentity.exampleId;
  patchStatus.dataset.runGeneration = String(runToken.runGeneration);
}

async function applyViewerInteraction(target = player) {
  if (target === null) return;
  await target.enableViewerInspection();
  status.dataset.interaction = "viewer";
}

function setRuntimeStatus(message, state) {
  statusText.textContent = message;
  status.dataset.state = state;
}

function isPreparedPlayback(target = player) {
  return target !== null && target === preparedPlaybackPlayer;
}

function playbackPresentation(playbackState, durationSeconds = playbackDurationSeconds) {
  const time = playbackState?.time;
  const playing = playbackState?.playing === true;
  if (playbackState?.preparedPlayback === true) {
    if (playbackState.preparing === true) return { label: "Preparing animation", state: "running" };
    if (playbackState.completed === true) return { label: "Finished", state: "ready" };
    if (!playing) return { label: "Paused", state: "ready" };
    if (playbackState.buffering) return { label: "Buffering", state: "running" };
    return { label: "Playing", state: "running" };
  }
  if (playbackState?.sourcePlaybackControllable === true) {
    return playing ? { label: "Playing", state: "running" } : { label: "Paused", state: "ready" };
  }
  const atEnd =
    Number.isFinite(time) &&
    Number.isFinite(durationSeconds) &&
    durationSeconds > 0 &&
    time >= Math.max(0, durationSeconds - 1e-3);
  if (playing) return { label: "Playing", state: "running" };
  if (atEnd) return { label: "Finished", state: "ready" };
  return { label: "Paused", state: "ready" };
}

function setPlaybackRuntimeStatus(playbackState, detail = "") {
  inspection.sync(playbackState);
  const sourceOwnsPlayback = sceneRunPromise !== null && activeSourceContinuation !== null &&
    playbackState?.preparedPlayback !== true && playbackState?.sourcePlaybackControllable !== true;
  const failedPreparation = playbackState?.preparedPlayback === true &&
    playbackState.playing === true && playbackState.buffering === true &&
    status.dataset.authoringWarmup === "failed";
  const phase = failedPreparation
    ? { label: "Preparation failed", state: "ready" }
    : sourceOwnsPlayback ? { label: "Playing", state: "running" }
    : playbackPresentation(playbackState);
  status.dataset.playbackPhase = phase.label.toLowerCase();
  status.dataset.playbackPlaying = String(phase.label === "Playing");
  setRuntimeStatus(detail ? `${phase.label} · ${detail}` : phase.label, phase.state);
  return phase;
}

function setBusy(busy) {
  if (busy) inspection.close();
  updatePreviewRecoveryControl();
  // Unchanged warmup joins its current build. Edited source retires that
  // build before starting its replacement.
  const canRequestRun = activeRunRequest !== null && isCurrentRun(activeRunRequest.token);
  sceneButton.disabled = busy && !canRequestRun;
  resetButton.disabled = sceneSourceEditor.value === canonicalSource;
  gallerySearch.disabled = busy;
  categorySelect.disabled = busy;
  paritySelect.disabled = busy;
  previousGalleryPage.disabled = busy || galleryPage === 0;
  if (busy) {
    nextGalleryPage.disabled = true;
  }
  playbackControls?.setBusy(busy);
  for (const card of galleryGrid.querySelectorAll(".example-card")) {
    card.disabled = busy;
  }
  if (!busy) {
    updateGalleryPagerControls();
  }
}

function beginBusy() {
  busyDepth += 1;
  setBusy(true);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    busyDepth = Math.max(0, busyDepth - 1);
    if (busyDepth === 0) setBusy(false);
  };
}

function showError(error, fallbackTitle = "Runtime failed") {
  resetPresentationRate();
  console.error(error, error?.stack);
  const title = diagnosticPanel.show(error, fallbackTitle);
  if (title === null) return;
  setRuntimeStatus(title, "error");
  patchStatus.value = title;
  patchStatus.dataset.state = "error";
}

function showSceneError(error) {
  resetPresentationRate();
  console.error(error, error?.stack);
  const title = diagnosticPanel.show(error, "Scene failed");
  if (title === null) return;
  patchStatus.value = title;
  patchStatus.dataset.state = "error";
}

function showRecoverableSceneError(error) {
  console.warn("Recoverable Python callback error", error);
  const title = diagnosticPanel.show(error, "A callback failed");
  if (title === null) return;
  patchStatus.value = title;
  patchStatus.dataset.state = "error";
}

function showPlaybackError(error) {
  console.error(error, error?.stack);
  const title = diagnosticPanel.show(error, "Playback failed");
  if (title === null) return;
  patchStatus.value = title;
  patchStatus.dataset.state = "error";
}

function recordStale(token, stage) {
  const diagnostics = generations.recordStale(token, stage);
  status.dataset.staleResults = String(diagnostics.staleDrops);
  status.dataset.lastStaleStage = diagnostics.lastStale?.stage ?? "";
  console.debug(
    `[Noon playground] dropped stale ${token?.kind ?? "unknown"} result`,
    diagnostics.lastStale,
  );
  return { stale: true, stage };
}

function formatBytes(bytes) {
  if (bytes === 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

function adoptRuntimeCanvas(candidate) {
  if (canvas !== candidate.canvas) {
    canvas = candidate.canvas;
  }
  canvas.style.visibility = "";
}

function createRuntimeClient() {
  let candidate = null;
  candidate = new AuthoringExecutionClient(canvas, {
    onError(error) {
      if (player !== candidate) return;
      if (runReplacementPromise !== null) return;
      playerNeedsRestart = true;
      runtimeFailureRevision++;
      showError(error);
      updatePreviewRecoveryControl();
    },
    onRecoverableError(error) {
      if (runReplacementPromise !== null) return;
      if (player !== candidate && runtimePreparation?.candidate !== candidate) return;
      showRecoverableSceneError(error);
    },
  });
  return candidate;
}

function updatePlaybackControls({ supported, player: nextPlayer, durationSeconds, playbackState = null }) {
  updateSpatialInspection(nextPlayer, playbackState?.spatialNavigation === true);
  if (playbackState?.preparedPlayback === true) preparedPlaybackPlayer = nextPlayer;
  else if ((playbackState?.sourceExecution === "observed" || playbackState?.preparedPlayback === false) &&
      isPreparedPlayback(nextPlayer)) preparedPlaybackPlayer = null;
  if (playbackState?.hasAudio === true) durationSeconds = playbackState.durationSeconds;
  status.dataset.playbackControls = supported ? "available" : "unavailable";
  if (playbackControls === null) {
    playbackControls = new PlaygroundPlaybackControls(
      nextPlayer,
      document.querySelector(".preview-pane"),
      { durationSeconds, onError: showPlaybackError },
    );
  } else if (playbackState?.preparedPlayback === undefined && playbackState?.sourceExecution !== "observed") {
    playbackControls.setDuration(durationSeconds);
  }
  playbackControls.setControllable(supported);
  playbackControls.setBusy(busyDepth > 0);
  if (playbackState?.preparedPlayback === true) {
    // Readiness comes from the reader, never the source's segment/final duration.
    // A completion observation must not overwrite an in-flight user command.
    playbackControls.observe(playbackState);
  } else if (playbackState !== null) {
    playbackControls.sync({ ...playbackState, durationSeconds,
      hasAudio: playbackState.hasAudio ?? false,
      canUndoTranslationDrag: playbackState.canUndoTranslationDrag ?? false,
    });
  }
}

function ensureRuntimePreparation(authoringClient) {
  if (player !== null) return null;
  if (runtimePreparation?.readyAtMs === null && runtimePreparation.authoringClient !== authoringClient) {
    const stale = runtimePreparation.candidate;
    runtimePreparation = null;
    stale.terminate();
    adoptRuntimeCanvas(stale);
  }
  if (runtimePreparation !== null) return runtimePreparation;

  const candidate = createRuntimeClient();
  const startedAtMs = performance.now();
  const ready = candidate.prepare({ connectRuntimeModule: port => authoringClient.sendRuntimeModule(port) });
  const preparation = { candidate, authoringClient, ready, startedAtMs, readyAtMs: null };
  runtimePreparation = preparation;
  status.dataset.runtimeStartup = "preparing-on-run";
  status.dataset.executionTopology = "preparing-render-owner";

  ready.then(
    () => {
      preparation.readyAtMs = performance.now();
      if (runtimePreparation === preparation) {
        status.dataset.runtimeStartup = "prepared-on-run";
        status.dataset.executionTopology = "prepared-render-owner";
      }
    },
    (error) => {
      if (runtimePreparation !== preparation) return;
      adoptRuntimeCanvas(candidate);
      runtimePreparation = null;
      console.warn("Execution runtime preparation failed", error);
    },
  );
  return preparation;
}

async function ensureRuntimeReady({
  preparation = null,
  semanticExecution,
  authoringClient: client,
  loopDurationSeconds,
  runPhaseMetrics = null,
  runToken = null,
}) {
  if (runtimeStartPromise !== null) return runtimeStartPromise;
  if (player !== null) return null;

  const task = (async () => {
    const prepared = preparation ?? ensureRuntimePreparation(client);
    if (prepared === null) {
      throw new Error("execution runtime preparation is unavailable");
    }
    const nextPlayer = prepared.candidate;
    try {
      await prepared.ready;
      if (runToken !== null && !isCurrentRun(runToken)) {
        throw new Error("runtime preparation belongs to a superseded source run");
      }
      if (runPhaseMetrics !== null) {
        runPhaseMetrics.renderPreparation = {
          startedAtMs: prepared.startedAtMs,
          readyAtMs: prepared.readyAtMs,
        };
      }
      setRuntimeStatus("Preparing animation…", "running");
      patchStatus.value = "Preparing authored animation…";
      patchStatus.dataset.state = "running";

      if (runPhaseMetrics !== null) {
        runPhaseMetrics.initialEngineStartStartedAtMs = performance.now();
      }
      let ready;
      try {
        ready = await nextPlayer.startSemanticExecution(semanticExecution, {
          authoringClient: client,
          loopDurationSeconds,
        });
      } finally {
        if (runPhaseMetrics !== null) {
          runPhaseMetrics.initialEngineStartCompletedAtMs = performance.now();
        }
      }
      const initialState = await nextPlayer.state();
      if (runToken !== null && !isCurrentRun(runToken)) {
        throw new Error("runtime attachment belongs to a superseded source run");
      }
      if ((initialState.preparedPlayback === true && semanticExecution.preparedPlayback !== true) ||
          (semanticExecution.preparedPlayback === true && initialState.preparedPlayback !== true &&
           initialState.sourceExecution !== "observed" &&
           !(initialState.preparedPlayback === false && initialState.replaySupported === true &&
             initialState.sourcePlaybackControllable === false))) {
        throw new Error("runtime playback profile does not match its source registration");
      }

      player = nextPlayer;
      preparedPlaybackPlayer = initialState.preparedPlayback === true ? nextPlayer : null;
      if (runtimePreparation === prepared) {
        runtimePreparation = null;
      }
      playerNeedsRestart = false;
      updatePreviewRecoveryControl();
      rendererBackend = ready.render.backend;
      status.dataset.rendererBackend = rendererBackend;
      status.dataset.executionMode = nextPlayer.mode;
      status.dataset.executionTopology = "python-semantic-engine-render-worker";
      status.dataset.runtimeStartup = "started-on-demand";
      const sourceOwnsExecution = semanticExecution.continuationGeneration != null &&
        initialState.preparedPlayback !== true;
      updatePlaybackControls({
        supported: !sourceOwnsExecution && initialState.replaySupported !== false,
        player: nextPlayer,
        durationSeconds: loopDurationSeconds,
        playbackState: initialState,
      });

      patchStatus.dataset.sequence = String(initialState.nextPatchSequence);
      startMetricsPolling();
      return {
        ...initialState,
        incremental: false,
        rebuilt: true,
        mode: nextPlayer.mode,
      };
    } catch (error) {
      if (runtimePreparation === prepared) {
        runtimePreparation = null;
      }
      nextPlayer.terminate();
      if (runToken === null || isCurrentRun(runToken)) adoptRuntimeCanvas(nextPlayer);
      if (preparedPlaybackPlayer === nextPlayer) preparedPlaybackPlayer = null;
      if (player === nextPlayer) {
        player = null;
        playbackControls?.destroy();
        playbackControls = null;
      }
      throw error;
    }
  })();

  runtimeStartPromise = task;
  try {
    return await task;
  } finally {
    if (runtimeStartPromise === task) {
      runtimeStartPromise = null;
    }
  }
}

async function ensureExecutionReady() {
  if (!playerNeedsRestart) return;
  if (runtimeRecoveryPromise !== null) return runtimeRecoveryPromise;
  const recoveringPlayer = player;
  const failureRevision = runtimeFailureRevision;
  const runGeneration = generations.diagnostics.runGeneration;
  const current = () => player === recoveringPlayer && generations.diagnostics.runGeneration === runGeneration;
  const task = (async () => {
    patchStatus.value = "Recovering preview…";
    patchStatus.dataset.state = "running";
    setRuntimeStatus("Recovering preview…", "running");
    const ready = await recoveringPlayer.restart();
    if (!current()) throw new DOMException("Preview recovery was superseded", "AbortError");
    adoptRuntimeCanvas(recoveringPlayer);
    rendererBackend = ready.render.backend;
    status.dataset.rendererBackend = rendererBackend;
    status.dataset.executionMode = player.mode;
    const playbackState = await recoveringPlayer.state();
    if (!current()) throw new DOMException("Preview recovery was superseded", "AbortError");
    if (runtimeFailureRevision !== failureRevision) throw new Error("Preview receiver failed during recovery");
    playerNeedsRestart = false;
    playbackControls?.sync({
      ...playbackState,
      hasAudio: playbackState.hasAudio ?? false,
      time: playbackState.time,
      playing: playbackState.playing,
      durationSeconds: playbackState.preparedPlayback || playbackState.hasAudio ? playbackState.durationSeconds : playbackDurationSeconds,
      canUndoTranslationDrag: playbackState.canUndoTranslationDrag ?? false,
    });
    diagnosticPanel.clear();
    setPlaybackRuntimeStatus(playbackState);
    patchStatus.value = "Preview recovered";
    patchStatus.dataset.state = "applied";
  })();
  runtimeRecoveryPromise = task;
  updatePreviewRecoveryControl();
  if (current()) playbackControls?.setBusy(true);
  try { return await task; }
  catch (error) {
    if (!current()) throw new DOMException("Preview recovery was superseded", "AbortError");
    adoptRuntimeCanvas(recoveringPlayer);
    throw error;
  }
  finally {
    if (runtimeRecoveryPromise === task) runtimeRecoveryPromise = null;
    updatePreviewRecoveryControl();
    if (current()) playbackControls?.setBusy(busyDepth > 0);
  }
}

function updatePreviewRecoveryControl() {
  recoverButton.hidden = !playerNeedsRestart || !isPreparedPlayback();
  recoverButton.disabled = runtimeRecoveryPromise !== null;
  recoverButton.textContent = runtimeRecoveryPromise === null ? "Recover preview" : "Recovering…";
}

recoverButton.addEventListener("click", () => {
  void ensureExecutionReady().catch(error => {
    if (error?.name !== "AbortError") showError(error, "Preview recovery failed");
  });
});

async function runPlaygroundTestHook(name, payload) {
  const hook = globalThis.__NOON_PLAYGROUND_TEST_HOOKS__?.[name];
  if (typeof hook === "function") {
    return await hook(payload);
  }
}

async function loadDemoAuthoringSource(path) {
  if (sourceCache.has(path)) return sourceCache.get(path);
  const response = await fetch(path);
  if (!response.ok) {
    throw new Error(`Unable to load demo Python: HTTP ${response.status}`);
  }
  const source = await response.text();
  sourceCache.set(path, source);
  return source;
}

function renderSelectedMetadata() {
  const example = currentExample();
  if (!example) return;
  selectedTitle.textContent = example.title;
  selectedSummary.textContent = example.summary;
  selectedCredits.replaceChildren();
  if (example.credits?.length) {
    const label = document.createElement("span");
    label.textContent = "Sources";
    selectedCredits.append(label);
    for (const credit of example.credits) {
      const link = document.createElement("a");
      link.href = credit.url;
      link.textContent = credit.label;
      link.target = "_blank";
      link.rel = "noopener";
      selectedCredits.append(link);
    }
  }
  selectedTags.replaceChildren();
  const parity = document.createElement("span");
  parity.className = "selected-tag parity";
  parity.textContent = parityLabel(example.parityStatus);
  selectedTags.append(parity);
  for (const feature of example.features.slice(0, 6)) {
    const tag = document.createElement("span");
    tag.className = "selected-tag";
    tag.textContent = feature;
    selectedTags.append(tag);
  }
}

function filteredGalleryExamples() {
  return filterGalleryExamples(SCENE_EXAMPLES, {
    query: gallerySearch.value,
    category: categorySelect.value,
    parityStatus: paritySelect.value,
  });
}

function updateGalleryPagerControls(visible = filteredGalleryExamples()) {
  const pageCount = Math.max(1, Math.ceil(visible.length / GALLERY_PAGE_SIZE));
  galleryPage = Math.min(Math.max(0, galleryPage), pageCount - 1);
  const start = visible.length === 0 ? 0 : galleryPage * GALLERY_PAGE_SIZE + 1;
  const end = Math.min((galleryPage + 1) * GALLERY_PAGE_SIZE, visible.length);
  galleryPager.hidden = visible.length <= GALLERY_PAGE_SIZE;
  galleryPagerStatus.textContent = visible.length === 0 ? "0 examples" : `${start}–${end} of ${visible.length}`;
  previousGalleryPage.disabled = busyDepth > 0 || galleryPage === 0;
  nextGalleryPage.disabled = busyDepth > 0 || galleryPage >= pageCount - 1;
}

function renderGallery({ keepSelectedVisible = false } = {}) {
  const visible = filteredGalleryExamples();
  if (keepSelectedVisible && selectedExampleId !== null) {
    const selectedIndex = visible.findIndex((example) => example.id === selectedExampleId);
    if (selectedIndex >= 0) {
      galleryPage = Math.floor(selectedIndex / GALLERY_PAGE_SIZE);
    }
  }

  const pageCount = Math.max(1, Math.ceil(visible.length / GALLERY_PAGE_SIZE));
  galleryPage = Math.min(Math.max(0, galleryPage), pageCount - 1);
  galleryGrid.replaceChildren();
  updateGalleryPagerControls(visible);
  if (visible.length === 0) {
    const empty = document.createElement("div");
    empty.className = "gallery-empty";
    empty.textContent = "No examples match these filters.";
    galleryGrid.append(empty);
    return;
  }

  const start = galleryPage * GALLERY_PAGE_SIZE;
  const pageExamples = visible.slice(start, start + GALLERY_PAGE_SIZE);
  for (const example of pageExamples) {
    const card = document.createElement("button");
    card.type = "button";
    card.className = "example-card";
    card.dataset.exampleId = example.id;
    card.disabled = busyDepth > 0;
    card.setAttribute("aria-selected", String(example.id === selectedExampleId));
    const image = document.createElement("img");
    image.className = "example-thumb";
    image.src = example.thumbnail;
    image.alt = example.thumbnailAlt;
    image.loading = "lazy";
    image.decoding = "async";
    image.fetchPriority = "low";
    const copy = document.createElement("span");
    copy.className = "example-card-copy";
    const title = document.createElement("span");
    title.className = "example-card-title";
    title.textContent = example.title;
    const meta = document.createElement("span");
    meta.className = "example-card-meta";
    const category = document.createElement("span");
    category.className = "example-category";
    category.textContent = example.category.replace(/^parity\//, "");
    const parity = document.createElement("span");
    parity.className = "example-parity";
    parity.textContent = parityLabel(example.parityStatus);
    meta.append(category, parity);
    copy.append(title, meta);
    card.append(image, copy);
    card.addEventListener("click", () => {
      void selectExample(example.id, { run: true, updateUrl: true, scroll: true });
    });
    galleryGrid.append(card);
  }
}

function isCurrentRun(runToken) {
  return generations.isRunCurrent(runToken);
}

async function discardSemanticExecution(authored, client) {
  const contextId = authored?.semanticExecution?.contextId;
  if (typeof contextId === "string") {
    try {
      await client.releaseSemanticExecution(contextId);
    } catch (error) {
      console.warn(`Failed to release discarded semantic context ${contextId}`, error);
    }
  }
}

function discardEarlyContinuationRuntime(attachedPlayer) {
  if (attachedPlayer == null) return;
  attachedPlayer.terminate();
  if (preparedPlaybackPlayer === attachedPlayer) preparedPlaybackPlayer = null;
  if (player !== attachedPlayer) return;
  adoptRuntimeCanvas(attachedPlayer);
  playbackControls?.destroy();
  playbackControls = null;
  player = null;
  playerNeedsRestart = false;
  updatePreviewRecoveryControl();
  stopMetricsPolling();
}

async function supersedeActiveSourceContinuation() {
  const continuation = activeSourceContinuation;
  if (continuation === null) {
    if (sceneRunPromise === null) return false;
    await retireActiveRunForReplacement();
    return true;
  }

  previousPreview.hold(canvas);
  playbackControls?.setControllable(false);
  generations.invalidateRun();
  patchStatus.value = "Replacing the active Run…";
  patchStatus.dataset.state = "running";
  try {
    await continuation.client.cancelSemanticContinuation(
      continuation.registration.semanticExecution.contextId,
      continuation.registration.semanticExecution.continuationGeneration,
      "Superseded by a newer playground source run",
    );
  } catch (error) {
    // Completion may race an explicit Run. Terminate only the continuation's
    // authoring worker; the invalidated generation suppresses its late callbacks.
    if (!continuation.client.terminated) {
      continuation.client.terminate();
    }
    authoringWorkers.retire(continuation.client);
  }

  if (activeSourceContinuation === continuation) {
    activeSourceContinuation = null;
  }
  discardEarlyContinuationRuntime(continuation.attachedPlayer);
  return true;
}

// A new explicit Run replaces the prior source run. Cancel it cooperatively
// when possible; retire its worker after a bounded grace period if it is stuck.
let runReplacementPromise = null;
function retireActiveRunForReplacement() {
  if (runReplacementPromise !== null) return runReplacementPromise;
  previousPreview.hold(canvas);
  playbackControls?.setControllable(false);
  generations.invalidateRun();
  const priorRun = sceneRunPromise;
  const client = authoringWorkers.activeClient;
  const continuation = activeSourceContinuation;
  let cancellation = continuation === null ? null : supersedeActiveSourceContinuation();
  if (continuation === null && priorRun === null && player !== null && !playerNeedsRestart) {
    // A completed source run can keep its renderer, canvas and warm VM. The
    // existing semantic transition replaces the execution endpoint atomically.
    // Active/stuck source continuations still use bounded cancellation below.
    const retainedPlayer = player;
    canvas.style.visibility = "hidden";
    playbackControls?.setBusy(true);
    stopMetricsPolling();
    cancellation = retainedPlayer.pause().catch(() => {
      discardEarlyContinuationRuntime(retainedPlayer);
    });
  } else if (continuation === null) {
    discardEarlyContinuationRuntime(player);
  } else {
    // Suppress old frames immediately, but let cooperative cancellation reach
    // Python before retiring its transport. Stopping the endpoint first races
    // its cancellation acknowledgement and needlessly loses the warm VM.
    canvas.style.visibility = "hidden";
    playbackControls?.setBusy(true);
    stopMetricsPolling();
  }
  const preparation = runtimePreparation;
  runtimePreparation = null;
  if (preparation !== null) {
    preparation.candidate.terminate();
    adoptRuntimeCanvas(preparation.candidate);
  }
  let watchdog = null;
  const retireAuthoring = () => {
    if (client !== null) authoringWorkers.retire(client);
    authoringWorkers.retireCandidate();
  };
  if (priorRun !== null) {
    if (continuation === null) retireAuthoring();
    else watchdog = setTimeout(retireAuthoring, 1000);
  }
  const task = Promise.all([cancellation, priorRun]).finally(() => {
    if (watchdog !== null) clearTimeout(watchdog);
    if (runReplacementPromise === task) runReplacementPromise = null;
  });
  runReplacementPromise = task;
  status.dataset.playbackControls = "unavailable";
  status.dataset.playbackPhase = "stopped";
  status.dataset.playbackPlaying = "false";
  diagnosticPanel.invalidate();
  setRuntimeStatus("Preview stopped · waiting for edited Python…", "ready");
  return task;
}

function sameSemanticContinuation(left, right) {
  return left?.contextId === right?.contextId &&
    left?.continuationGeneration === right?.continuationGeneration;
}

async function runScene(sourceSnapshot, exampleIdSnapshot, selectionGenerationSnapshot) {
  if (sceneRunPromise !== null) return sceneRunPromise;
  const exampleId = exampleIdSnapshot ?? selectedExampleId;
  const example = SCENE_EXAMPLES.find((candidate) => candidate.id === exampleId) ?? null;
  if (!example) return null;

  resetPresentationRate();
  const runToken = generations.beginRun(
    example.id,
    selectionGenerationSnapshot ?? generations.diagnostics?.selectionGeneration ?? 0,
  );
  const runPhaseMetrics = {
    exampleId: example.id,
    selectionGeneration: runToken.selectionGeneration,
    runGeneration: runToken.runGeneration,
    runAcceptedAtMs: performance.now(),
    sourceRunStartedAtMs: null,
    sourceRunCompletedAtMs: null,
    pythonWorkerRunTiming: null,
    renderPreparation: null,
    initialEngineStartStartedAtMs: null,
    initialEngineStartCompletedAtMs: null,
    reconciliations: [],
    semanticContextId: null,
  };
  latestRunPhaseMetrics = runPhaseMetrics;
  const measureReconciliation = async (phase, work) => {
    const startedAtMs = performance.now();
    try {
      return await work();
    } finally {
      runPhaseMetrics.reconciliations.push({
        phase,
        startedAtMs,
        completedAtMs: performance.now(),
      });
    }
  };
  const source = sourceSnapshot ?? sceneSourceEditor.value;
  const videoFile = videoFileInput?.files[0] ?? null;
  const runRequest = { token: runToken, source, exampleId: example.id };
  activeRunRequest = runRequest;
  updateDraftStatus();
  const releaseBusy = beginBusy();
  const task = (async () => {
    let earlyContinuation = null;
    let interactionConfigured = false;
    let authoringFailed = false;
    try {
      diagnosticPanel.beginRun(authoringSourceDocument({ playground: {
        selection_generation: runToken.selectionGeneration,
        run_generation: runToken.runGeneration,
      } }), source);
      // Rust admits incremental playback or preserves the original source path.
      // The hook keeps live/prepared comparisons on this same viewer lifecycle.
      const { preparedPlayback = true, preparationLookaheadSeconds = null, diagnosticPreparationTiming = false } =
        await runPlaygroundTestHook("authoringRunOptions", {
          exampleId: example.id, runGeneration: runToken.runGeneration,
        }) ?? {};
      if (!isCurrentRun(runToken)) return recordStale(runToken, "before-authoring-options");
      if (typeof preparedPlayback !== "boolean" ||
          (preparationLookaheadSeconds !== null &&
           (!Number.isFinite(preparationLookaheadSeconds) || preparationLookaheadSeconds <= 0)) ||
          typeof diagnosticPreparationTiming !== "boolean" || (diagnosticPreparationTiming && !preparedPlayback)) {
        throw new TypeError("invalid prepared source run options");
      }
      previousPreview.hold(canvas, "Building edited source");
      // Explicit Run replaces the source in the same authoring arena. Retire
      // input-owned semantic state before new Python can advance that arena.
      // A failed release retains its exact owner and aborts this authoring run.
      if (player !== null) {
        const retainedPlayer = player;
        canvas.style.visibility = "hidden";
        playbackControls?.setControllable(false);
        stopMetricsPolling();
        await retainedPlayer.retireExecutionSource();
        if (!isCurrentRun(runToken)) return recordStale(runToken, "after-source-retirement");
        if (playerNeedsRestart) discardEarlyContinuationRuntime(retainedPlayer);
        else if (isPreparedPlayback() || preparedPlayback) {
          // The old reader has been released. Keep the renderer and canvas for
          // the next endpoint, but retire controls bound to its old readiness.
          playbackControls?.destroy();
          playbackControls = null;
          preparedPlaybackPlayer = null;
        }
        playerNeedsRestart = false;
        updatePreviewRecoveryControl();
        status.dataset.playbackPlaying = "false";
        status.dataset.playbackPhase = "stopped";
        status.dataset.playbackControls = "unavailable";
      }
      setRuntimeStatus("Building Python scene…", "running");
      setRunPatchStatus(runToken, `Building ${example.title} in the Python worker…`, "running");
      let preparation = null;
      const client = await authoringWorkers.clientForRun(runToken, {
        onClient(candidate) {
          if (player === null) preparation = ensureRuntimePreparation(candidate);
        },
        // Explicit qualification arms may request the original observed path.
        // The product default always starts proof in a pristine interpreter.
        requirePristine: preparedPlayback,
      });
      if (client === null || !isCurrentRun(runToken)) {
        return recordStale(runToken, "before-authoring-worker");
      }
      status.dataset.authoringWarmup = "started";
      let authored;
      try {
        runPhaseMetrics.sourceRunStartedAtMs = performance.now();
        authored = await client.run(source, {
          playground: {
            example_id: example.id,
            selection_generation: runToken.selectionGeneration,
            run_generation: runToken.runGeneration,
          },
        }, {
          preparedPlayback,
          preparationLookaheadSeconds,
          diagnosticPreparationTiming,
          loopPlayback: example.loop !== false,
          videoFile,
          async onSemanticContinuation(registration) {
            if (earlyContinuation !== null) {
              throw new Error("Python source registered more than one semantic continuation");
            }
            if (!isCurrentRun(runToken)) {
              throw new Error("Python semantic continuation belongs to a stale playground run");
            }
            const loopDurationSeconds = registration.duration > 0
              ? registration.duration
              : Math.max(1, playbackDurationSeconds);
            let result;
            if (player === null) {
              result = await ensureRuntimeReady({
                preparation,
                semanticExecution: registration.semanticExecution,
                authoringClient: client,
                loopDurationSeconds,
                runPhaseMetrics,
                runToken,
              });
            } else {
              await ensureExecutionReady();
              result = await measureReconciliation("continuation", () => player.reconcileSemanticExecution(
                registration.semanticExecution,
                {
                  authoringClient: client,
                  loopDurationSeconds: registration.duration > 0
                    ? registration.duration
                    : null,
                },
              ));
            }
            const attachedPlayer = player;
            if (!isCurrentRun(runToken)) {
              discardEarlyContinuationRuntime(attachedPlayer);
              throw new Error("Python semantic continuation was superseded during startup");
            }
            adoptRuntimeCanvas(attachedPlayer);
            activeRunIdentity = {
              token: runToken, source, exampleId: example.id, title: example.title, outcome: "running",
            };
            updateDraftStatus();
            previousPreview.showLive();
            startMetricsPolling();
            updatePlaybackControls({
              supported: result.preparedPlayback === true,
              player: attachedPlayer,
              durationSeconds: loopDurationSeconds,
              playbackState: result,
            });
            earlyContinuation = { registration, attachedPlayer, result, client, runToken };
            activeSourceContinuation = earlyContinuation;
            if (preparedPlayback && client.libraryTrust === "tainted") {
              authoringWorkers.prepareReplacement(client);
            }
            if (result.preparedPlayback === true || result.sourcePlaybackControllable === true) {
              // Only startup owns this busy ticket. Source demand can remain
              // suspended indefinitely while controls and gallery stay usable.
              await applyViewerInteraction(attachedPlayer);
              interactionConfigured = true;
              if (!isCurrentRun(runToken)) {
                throw new Error("prepared source was superseded during interaction setup");
              }
              releaseBusy();
            } else setBusy(true);
            setPlaybackRuntimeStatus(
              result,
              result.preparing === true ? example.title : `${example.title} · Python source continuing`,
            );
            setRunPatchStatus(runToken, `${result.preparing === true ? "Preparing" : "Playing"} ${example.title}`, "running");
          },
        });
        runPhaseMetrics.sourceRunCompletedAtMs = performance.now();
        runPhaseMetrics.semanticContextId = authored.semanticExecution?.contextId ?? null;
        runPhaseMetrics.pythonWorkerRunTiming = authored.workerRunTiming ?? null;
        if (isCurrentRun(runToken)) status.dataset.authoringWarmup = "ready";
      } catch (error) {
        authoringFailed = true;
        if (isCurrentRun(runToken)) status.dataset.authoringWarmup = "failed";
        if (client.terminated) authoringWorkers.retire(client);
        throw error;
      }

      await runPlaygroundTestHook("afterAuthoring", {
        exampleId: example.id,
        selectionGeneration: runToken.selectionGeneration,
        runGeneration: runToken.runGeneration,
      });
      if (!isCurrentRun(runToken)) {
        discardEarlyContinuationRuntime(earlyContinuation?.attachedPlayer);
        await discardSemanticExecution(authored, client);
        return recordStale(runToken, "after-authoring");
      }
      const semanticExecution = authored.semanticExecution;
      if (!semanticExecution) {
        throw new Error("Python scene source must return shared semantic execution");
      }

      const loopDurationSeconds = authored.duration > 0 ? authored.duration : Math.max(1, playbackDurationSeconds);

      await runPlaygroundTestHook("beforeReconcile", {
        exampleId: example.id,
        selectionGeneration: runToken.selectionGeneration,
        runGeneration: runToken.runGeneration,
      });
      if (!isCurrentRun(runToken)) {
        discardEarlyContinuationRuntime(earlyContinuation?.attachedPlayer);
        await discardSemanticExecution(authored, client);
        return recordStale(runToken, "before-reconcile");
      }

      let result;
      if (earlyContinuation !== null) {
        if (!sameSemanticContinuation(
          authored.semanticExecution,
          earlyContinuation.registration.semanticExecution,
        )) {
          discardEarlyContinuationRuntime(earlyContinuation.attachedPlayer);
          throw new Error("final Python result does not match its early semantic continuation");
        }
        if (player !== earlyContinuation.attachedPlayer) {
          throw new Error("semantic continuation runtime changed before final adoption");
        }
        if (semanticExecution.preparedPlayback === true) {
          result = await player.state();
          if (result.preparedPlayback === true && result.durationSeconds !== authored.duration) {
            throw new Error("prepared source completion has no matching adopted terminal history");
          }
          if (result.preparedPlayback !== true &&
              (result.time !== authored.duration ||
               (result.sourceExecution !== "observed" && result.replaySupported !== true))) {
            throw new Error("source completion does not match its original observed endpoint");
          }
          if (result.preparedPlayback === false && result.replaySupported === true && authored.duration > 0) {
            // Replace the bootstrap seek bound with the completed authored range.
            // The existing Rust control validates it on this same retained player.
            result = await player.setLoopDurationSeconds(authored.duration);
          }
          // Preserve the selected reader or original observed endpoint and input.
          // The final source result is not another presentation authority.
        } else {
          const replayExecution = {
            contextId: semanticExecution.contextId,
            callbackSessionId: semanticExecution.callbackSessionId ?? null,
            continuationGeneration: null,
          };
          result = await measureReconciliation("continuation-replay", () => player.reconcileSemanticExecution(replayExecution, {
            authoringClient: client,
            loopDurationSeconds,
          }));
        }
        if (!isCurrentRun(runToken)) {
          return recordStale(runToken, "after-continuation-replay");
        }
        if (activeSourceContinuation === earlyContinuation) {
          activeSourceContinuation = null;
        }
        earlyContinuation = null;
      } else if (player === null) {
        result = await ensureRuntimeReady({
          preparation,
          semanticExecution,
          authoringClient: client,
          loopDurationSeconds,
          runPhaseMetrics,
          runToken,
        });
        if (!isCurrentRun(runToken)) return recordStale(runToken, "after-runtime-start");
      } else {
        await ensureExecutionReady();
        if (!isCurrentRun(runToken)) {
          await discardSemanticExecution(authored, client);
          return recordStale(runToken, "after-restart");
        }
        result = await measureReconciliation("final", () => player.reconcileSemanticExecution(semanticExecution, {
          authoringClient: client,
          loopDurationSeconds: authored.duration > 0 ? authored.duration : null,
        }));
        if (!isCurrentRun(runToken)) return recordStale(runToken, "after-reconcile");
      }

      updatePlaybackControls({
        supported: result.replaySupported !== false,
        player,
        durationSeconds: authored.duration,
        playbackState: result,
      });
      playbackDurationSeconds = authored.duration;

      if (result.replaySupported === false) playbackControls?.setUnavailable(result.replayUnavailable);
      if (!interactionConfigured) await applyViewerInteraction();
      if (!isCurrentRun(runToken)) return recordStale(runToken, "after-interaction-config");
      rendererBackend = player.rendererBackend;
      status.dataset.rendererBackend = rendererBackend;
      status.dataset.executionMode = player.mode;
      const report = await player.metrics();
      if (!isCurrentRun(runToken)) return recordStale(runToken, "after-metrics");
      adoptRuntimeCanvas(player);
      activeRunIdentity = {
        token: runToken, source, exampleId: example.id, title: example.title, outcome: "running",
      };
      startMetricsPolling();

      const operation = result.preparedPlayback === true ? "Prepared history retained"
        : result.incremental ? "Scene updated incrementally" : "Scene rebuilt atomically";
      setPlaybackRuntimeStatus(
        result,
        `${report.metrics.objectCount} objects · ${rendererBackend} ${player.mode} worker`,
      );
      const completionMessage = result.replaySupported === false
        ? `Completed · ${example.title} · replay unavailable: ${result.replayUnavailable}`
        : `Ready · ${example.title} · ${report.metrics.objectCount} objects · timeline ready`;
      activeRunIdentity.outcome = "complete";
      setRunPatchStatus(runToken, completionMessage, "applied");
      if (activeRunIdentity?.token === runToken && example.id === selectedExampleId && source === sceneSourceEditor.value) {
        patchStatus.dataset.parityStatus = example.parityStatus;
        patchStatus.dataset.sequence = String(result.nextPatchSequence);
        patchStatus.dataset.operation = operation;
      }
      updateDraftStatus();
      previousPreview.accept(canvas, { exampleId: example.id, runGeneration: runToken.runGeneration });
      return { stale: false, result };
    } catch (error) {
      if (activeRunIdentity?.token === runToken) activeRunIdentity.outcome = "error";
      if (activeSourceContinuation?.runToken === runToken) {
        activeSourceContinuation = null;
      }
      const retainedPlayer = earlyContinuation?.attachedPlayer;
      if (authoringFailed && isCurrentRun(runToken) && isPreparedPlayback(retainedPlayer) &&
          player === retainedPlayer && !playerNeedsRestart && !earlyContinuation.client.terminated) {
        // A normal source exception leaves adopted history usable. Query the
        // endpoint rather than inferring readiness from the failed source result.
        try {
          const partial = await retainedPlayer.state();
          if (!isCurrentRun(runToken)) {
            discardEarlyContinuationRuntime(retainedPlayer);
            return recordStale(runToken, "after-partial-history");
          }
          if (player === retainedPlayer && partial.preparedPlayback === true &&
              partial.durationSeconds === null) {
            updatePlaybackControls({ supported: true, player: retainedPlayer,
              durationSeconds: playbackDurationSeconds, playbackState: partial });
            previousPreview.showLive();
            startMetricsPolling();
            setPlaybackRuntimeStatus(partial, "Partial history retained · source failed");
            showSceneError(error);
            updateDraftStatus();
            return { stale: false, error, retainedPreparedHistory: true };
          }
        } catch (observationError) {
          console.warn("Prepared history is no longer available", observationError);
        }
      }
      discardEarlyContinuationRuntime(retainedPlayer);
      if (!isCurrentRun(runToken)) {
        return recordStale(runToken, "error");
      }
      previousPreview.hold(canvas, "Edited source failed");
      updateDraftStatus();
      playbackControls?.setControllable(false);
      if (authoringFailed) {
        setRuntimeStatus("Scene error · see details below", "ready");
        showSceneError(error);
      } else if (player === null || playerNeedsRestart) {
        showError(error);
      } else {
        showSceneError(error);
      }
      return { stale: false, error };
    }
  })();

  sceneRunPromise = task;
  try {
    return await task;
  } finally {
    if (activeRunRequest === runRequest) {
      activeRunRequest = null;
    }
    if (activeSourceContinuation?.runToken === runToken) {
      activeSourceContinuation = null;
    }
    if (sceneRunPromise === task) {
      sceneRunPromise = null;
    }
    releaseBusy();
  }
}

const runRequestRouter = createRunRequestRouter({
  currentSource: () => sceneSourceEditor.value,
  currentSelection: () => selectedExampleId,
  currentSelectionGeneration: () => generations.diagnostics.selectionGeneration,
  currentRun: () => sceneRunPromise,
  activeSourceContinuation: () => activeSourceContinuation,
  activeRunRequest: () => activeRunRequest,
  isActiveRunCurrent: (token) => token !== undefined && isCurrentRun(token),
  run: (source, exampleId, selectionGeneration) => runScene(source, exampleId, selectionGeneration),
  supersede: supersedeActiveSourceContinuation,
  onQueued() {
    patchStatus.value = "Run queued until the current Python build reaches an execution boundary…";
    patchStatus.dataset.state = "running";
  },
});

function requestSceneRun() {
  cancelAutoRun();
  return runRequestRouter.request();
}

async function selectExample(
  id,
  { run = false, updateUrl = false, scroll = false } = {},
) {
  const example = SCENE_EXAMPLES.find((candidate) => candidate.id === id);
  if (!example) {
    throw new Error(`Unknown example ${id}`);
  }

  cancelAutoRun();
  const requestToken = generations.beginSelectionRequest(id);
  const releaseBusy = beginBusy();
  let selectionToken = null;
  try {
    const source = await loadDemoAuthoringSource(example.path);
    if (!generations.isSelectionRequestCurrent(requestToken)) {
      return recordStale(requestToken, "after-source-load");
    }

    selectionToken = generations.commitSelection(requestToken);
    if (selectionToken === null) {
      return recordStale(requestToken, "before-selection-commit");
    }

    if (
      !generations.isSelectionRequestCurrent(requestToken) ||
      !generations.isSelectionCurrent(selectionToken)
    ) {
      return recordStale(selectionToken, "after-prior-run");
    }

    cancelAutoRun();
    feedback?.close();
    if (selectedExampleId && selectedExampleId !== id && sceneSourceEditor.value !== canonicalSource) {
      drafts.set(selectedExampleId, sceneSourceEditor.value);
    }
    selectedExampleId = id;
    canonicalSource = source;
    sceneSourceEditor.value = drafts.get(id) ?? source;
    resetButton.disabled = sceneSourceEditor.value === canonicalSource;
    renderSelectedMetadata();
    renderGallery({ keepSelectedVisible: true });
    updateDraftStatus(example);
    if (updateUrl) {
      history.pushState({ example: id }, "", exampleUrl(id));
    }
  } catch (error) {
    if (generations.isSelectionRequestCurrent(requestToken)) {
      showSceneError(error);
    } else {
      recordStale(requestToken, "selection-error");
    }
    return { stale: false, error };
  } finally {
    releaseBusy();
  }

  if (
    selectionToken === null ||
    !generations.isSelectionRequestCurrent(requestToken) ||
    !generations.isSelectionCurrent(selectionToken)
  ) {
    return recordStale(selectionToken ?? requestToken, "before-selection-run");
  }
  if (scroll) {
    selectedExampleStrip.scrollIntoView({ behavior: "smooth", block: "start" });
  }
  if (run) return requestSceneRun();
  return { stale: false };
}

function refreshGalleryFilters() {
  galleryPage = 0;
  renderGallery();
}

function moveGalleryPage(delta) {
  const visible = filteredGalleryExamples();
  const pageCount = Math.max(1, Math.ceil(visible.length / GALLERY_PAGE_SIZE));
  galleryPage = Math.min(Math.max(0, galleryPage + delta), pageCount - 1);
  renderGallery();
  gallerySection.scrollIntoView({ block: "start" });
}

gallerySearch.addEventListener("input", refreshGalleryFilters);
categorySelect.addEventListener("change", refreshGalleryFilters);
paritySelect.addEventListener("change", refreshGalleryFilters);
previousGalleryPage.addEventListener("click", () => moveGalleryPage(-1));
nextGalleryPage.addEventListener("click", () => moveGalleryPage(1));
resetViewButton.addEventListener("click", () => inspectionPlayer?.resetSpatialInspection());
sceneButton.addEventListener("click", requestSceneRun);
resetButton.addEventListener("click", () => {
  const example = currentExample();
  if (!example) return;
  feedback?.close();
  drafts.delete(example.id);
  sceneSourceEditor.value = canonicalSource;
  resetButton.disabled = true;
  scheduleAutoRun();
  updateDraftStatus(example);
});
sceneSourceEditor.addEventListener(
  "focus",
  () => {
    void loadEnhancedPythonEditor();
  },
  { once: true },
);
let sourceComposing = false;
function cancelAutoRun() {
  autoRunEpoch += 1;
  if (autoRunTimer !== null) clearTimeout(autoRunTimer);
  autoRunTimer = null;
}

function scheduleAutoRun() {
  cancelAutoRun();
  if (!autoRunCheckbox.checked || sourceComposing || currentExample() === null) return;
  const epoch = autoRunEpoch;
  autoRunTimer = setTimeout(() => {
    autoRunTimer = null;
    // The router can wait for an older run to retire before starting this one.
    void runRequestRouter.request(() => epoch === autoRunEpoch);
  }, 500);
}

autoRunCheckbox.addEventListener("change", () => {
  if (autoRunCheckbox.checked && draftStatus.dataset.state === "unapplied") scheduleAutoRun();
  else cancelAutoRun();
  updateDraftStatus();
});
sceneSourceEditor.addEventListener("compositionstart", () => {
  sourceComposing = true;
  cancelAutoRun();
  updateDraftStatus();
});
sceneSourceEditor.addEventListener("compositionend", () => {
  sourceComposing = false;
  scheduleAutoRun();
  updateDraftStatus();
});
function rememberSceneDraft(example) {
  if (example) drafts.set(example.id, sceneSourceEditor.value);
  resetButton.disabled = sceneSourceEditor.value === canonicalSource;
}

sceneSourceEditor.addEventListener("input", (event) => {
  const example = currentExample();
  feedback?.close();
  rememberSceneDraft(example);
  if (example) {
    if (event.isComposing) cancelAutoRun();
    else scheduleAutoRun();
    updateDraftStatus(example);
  }
});
window.addEventListener("popstate", () => {
  const id = requestedExampleId();
  if (id && id !== selectedExampleId) {
    feedback?.close();
    void selectExample(id, { run: true, updateUrl: false });
  }
});
document.addEventListener("keydown", (event) => {
  if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
    event.preventDefault();
    feedback?.close();
    void requestSceneRun();
  }
});

async function updateWorkerMetrics() {
  if (
    player === null ||
    document.visibilityState === "hidden" ||
    (busyDepth > 0 && activeSourceContinuation === null) ||
    playerNeedsRestart ||
    isCurrentMetricsObservation(playbackPending)
  ) {
    return;
  }
  const activePlayer = player;
  const observation = {
    player: activePlayer,
    runGeneration: generations.diagnostics.runGeneration,
    epoch: metricsEpoch,
  };
  playbackPending = observation;
  // Renderer telemetry can be slow during GPU preparation. It must neither
  // delay a ready Rust clock observation nor block the next playback poll.
  void updateRendererMetrics(observation);
  try {
    const playbackState = await activePlayer.state();
    if (!isCurrentMetricsObservation(observation)) return;
    if (isPreparedPlayback(activePlayer) && playbackState.sourceExecution === "observed") {
      preparedPlaybackPlayer = null;
      status.dataset.playbackControls = "unavailable";
    }
    updateSpatialInspection(activePlayer, playbackState.spatialNavigation === true);
    rendererBackend = activePlayer.rendererBackend;
    status.dataset.rendererBackend = rendererBackend;
    status.dataset.executionMode = activePlayer.mode;
    setPlaybackRuntimeStatus(
      playbackState,
      `${metricObjects.value} objects · ${rendererBackend} ${activePlayer.mode} worker`,
    );
    metricTime.value = `${playbackState.time.toFixed(2)} s`;
    playbackControls?.observe(playbackState);
    if (status.dataset.playbackPlaying !== "true") resetPresentationRate();
  } catch (error) {
    if (isCurrentMetricsObservation(observation)) showError(error);
  } finally {
    if (playbackPending === observation) {
      playbackPending = null;
    }
  }
}

function isCurrentMetricsObservation(observation) {
  return observation !== null && player === observation.player && !playerNeedsRestart &&
    generations.diagnostics.runGeneration === observation.runGeneration &&
    metricsEpoch === observation.epoch;
}

async function updateRendererMetrics(observation) {
  if (isCurrentMetricsObservation(metricsPending) || performance.now() < metricsNextPollAt) return;
  metricsPending = observation;
  metricsNextPollAt = performance.now() + METRICS_POLL_MS;
  try {
    const report = await observation.player.metrics();
    if (!isCurrentMetricsObservation(observation)) return;
    const metrics = report.metrics;
    const host = report.engineMetrics.host;
    metricObjects.value = String(metrics.objectCount);
    metricDraws.value = String(metrics.drawCalls);
    metricUpload.value = formatBytes(metrics.bytesUploaded);
    status.dataset.instances = String(metrics.instancesDrawn);
    status.dataset.uploadBytes = String(metrics.bytesUploaded);
    status.dataset.geometryCacheMisses = String(metrics.geometryCacheMisses);
    status.dataset.hostMissedDeadlines = String(host.missedDeadlines);
    status.dataset.hostDroppedLateResults = String(host.droppedLateResults);
    status.dataset.presentedFrames = String(metrics.presentedFrames);
    if (metrics.ready && status.dataset.playbackPlaying === "true" &&
        patchStatus.dataset.state !== "error") {
      const frameGap = metrics.presentationIntervalMs;
      const frameGapText = frameGap === null || frameGap === undefined
        ? "—"
        : `${frameGap.p95.toFixed(1)} / ${frameGap.max.toFixed(1)} ms`;
      if (metricFrameGap.value !== frameGapText) {
        metricFrameGap.value = frameGapText;
      }
      const session = `${observation.runGeneration}:${metrics.mode}:${metrics.rendererRebuilds}:${metrics.gpuGeneration}`;
      const fps = presentationRate.observe(metrics, session);
      const text = fps === null ? "—" : fps.toFixed(1);
      if (metricFps.value !== text) {
        metricFps.value = text;
      }
    } else {
      resetPresentationRate();
    }
  } catch (error) {
    if (isCurrentMetricsObservation(observation)) showError(error);
  } finally {
    if (metricsPending === observation) metricsPending = null;
  }
}

function resetPresentationRate() {
  presentationRate.reset();
  if (metricFps.value !== "—") metricFps.value = "—";
  if (metricFrameGap.value !== "—") metricFrameGap.value = "—";
}

function stopMetricsPolling() {
  resetPresentationRate();
  metricsEpoch += 1;
  metricsNextPollAt = 0;
  if (metricsTimer !== null) {
    clearTimeout(metricsTimer);
    metricsTimer = null;
  }
}

function startMetricsPolling() {
  if (metricsTimer !== null || player === null || document.visibilityState === "hidden") return;
  const epoch = metricsEpoch;
  const poll = async () => {
    if (epoch !== metricsEpoch) return;
    metricsTimer = null;
    await updateWorkerMetrics();
    if (epoch === metricsEpoch && player !== null && document.visibilityState !== "hidden") {
      const delay = status.dataset.playbackPlaying === "true" ? PLAYBACK_POLL_MS : METRICS_POLL_MS;
      metricsTimer = setTimeout(poll, delay);
    }
  };
  metricsTimer = setTimeout(poll, PLAYBACK_POLL_MS);
}

document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "hidden") {
    stopMetricsPolling();
  } else {
    startMetricsPolling();
  }
});

try {
  const requested = requestedExampleId();
  const initialExample = SCENE_EXAMPLES.some((example) => example.id === requested)
    ? requested
    : SCENE_EXAMPLES[0].id;
  history.replaceState({ example: initialExample }, "", exampleUrl(initialExample));
  renderGallery();
  await selectExample(initialExample, { run: false });
  patchStatus.dataset.sequence = "0";
  status.dataset.runtimeStartup = "deferred";
  status.dataset.executionTopology = "deferred-until-run";
  setRuntimeStatus("Ready · runtime starts when you run an example", "ready");

  window.__noonExampleGallery = {
    get selectedExampleId() {
      return selectedExampleId;
    },
    get exampleCount() {
      return SCENE_EXAMPLES.length;
    },
    get visibleExampleCount() {
      return galleryGrid.querySelectorAll(".example-card").length;
    },
    get executionMode() {
      return player?.mode ?? null;
    },
    get transportMode() {
      return player?.transportMode ?? null;
    },
    get runInFlight() {
      return sceneRunPromise !== null;
    },
    async executionMetrics(options) {
      return player?.metrics(options) ?? null;
    },
    async executionState() {
      return player?.state() ?? null;
    },
    get generationDiagnostics() {
      return generations.diagnostics;
    },
    get runPhaseMetrics() {
      return latestRunPhaseMetrics;
    },
    get executionDiagnostics() {
      return authoringWorkers.activeClient?.executionDiagnostics ?? null;
    },
    get executionPreparationTimingDiagnostics() {
      return authoringWorkers.activeClient?.executionPreparationTimingDiagnostics ?? null;
    },
    async select(id) {
      return selectExample(id, { run: true, updateUrl: true });
    },
    async run() {
      return requestSceneRun();
    },
  };
  performance.mark("noon-playground-source-ready");

  window.addEventListener(
    "pagehide",
    (event) => {
      // Retiring a worker rejects its pending requests. Invalidate their run
      // before teardown so navigation cannot publish a Python failure.
      cancelAutoRun();
      generations.invalidateRun();
      activeSourceContinuation = null;
      diagnosticPanel.invalidate();
      previousPreview.clear();
      inspection.close();
      feedback?.close();
      if (!event.persisted) {
        diagnosticPanel.dispose();
        previousPreview.dispose();
        feedback?.dispose();
        disposeFullscreen();
      }
      stopMetricsPolling();
      updateSpatialInspection(null, false);
      playbackControls?.destroy();
      playbackControls = null;
      const activeAuthoringClient = authoringWorkers.activeClient;
      if (activeAuthoringClient !== null) authoringWorkers.retire(activeAuthoringClient);
      if (event.persisted) authoringWorkers.retireCandidate();
      else authoringWorkers.dispose();
      const preparation = runtimePreparation;
      runtimePreparation = null;
      if (preparation !== null) {
        preparation.candidate.terminate();
        adoptRuntimeCanvas(preparation.candidate);
      }
      discardEarlyContinuationRuntime(player);
    },
  );
  window.addEventListener("pageshow", (event) => {
    if (!event.persisted) return;
    status.dataset.runtimeStartup = "deferred";
    status.dataset.executionTopology = "deferred-until-run";
    status.dataset.playbackPlaying = "false";
    status.dataset.playbackControls = "unavailable";
    setRuntimeStatus("Ready · runtime starts when you run an example", "ready");
    patchStatus.value = "Preview stopped after navigation · Run to restart";
    patchStatus.dataset.state = "ready";
  });
} catch (error) {
  showError(error);
}
