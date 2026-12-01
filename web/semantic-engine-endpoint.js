// Runs an existing semantic session in its authoring worker. Rendering uses the
// same mailbox and delta receiver as other execution producers.
import {
  DEFAULT_SHARED_SLOT_CAPACITY,
  EXECUTION_TRANSPORT_SHARED, EXECUTION_TRANSPORT_TRANSFERABLE,
  SharedExecutionDeltaWriter, TransferableExecutionDeltaSender,
  createSharedExecutionMailbox, executionDeltaMetadata,
  prepareExecutionDeltaMetadataForSend, prepareExecutionDeltaTransportForSend,
} from "./execution-transport.js";
import { MAX_BROWSER_POINTER_SAMPLES } from "./browser-pointer-input.js";

export const MAX_PENDING_SEMANTIC_CONTROLS = 128;
export const MAX_REQUIRED_CALLBACK_PHASES_PER_ADVANCE = 128;
const MAX_IN_FLIGHT_RENDER_PUBLICATIONS = 2;
export const SEMANTIC_PACING_REALTIME = "realtime";
export const SEMANTIC_PACING_EXTERNAL_SAMPLES = "external_samples";
const SOURCE_CONTINUATION_PLAYBACK_CONTROLS = new Set([
  "seek",
  "restart_playback",
  "set_loop_duration",
  "advance_to",
  "seek_section",
  "scene_control",
]);
// A denied replay capability is not a denial of forward execution. Pause and
// advance_to keep the existing callback-aware, non-rewinding Rust path; only
// controls that can restart/loop the historical plan require replay admission.
const REPLAY_DEPENDENT_CONTROLS = new Set([
  "resume", "seek", "restart_playback", "set_loop_duration", "seek_section", "scene_control",
]);
const TRANSPORT_CONTROLS = new Set(["pause", "resume", "seek", "seek_section", "restart_playback"]);
const FINITE_EXPORT_CONTROLS = new Set([
  "begin_finite_export", "sample_finite_export", "acknowledge_finite_export",
  "finite_export_audio", "cancel_finite_export",
]);
const PREPARED_PLAYBACK_CONTROLS = new Set([
  "pause", "resume", "seek", "seek_section", "restart_playback", "set_loop_duration", "browser_pointer_input",
  "browser_pointer_view", "pointer_fill_selection", "inspection_scroll", "spatial_inspection", "undo_translation_drag",
]);

function normalizeReplayUnavailableReason(error) {
  return String(error?.message ?? error).replace(/^replay unavailable:\s*/i, "");
}

export async function attachSemanticEngine(
  context,
  request,
  onStop = () => {},
  runRequiredCallbackPhase = null,
  continuation = null,
  completeRequiredCallbackPhase = null,
  discardRequiredCallbackPhase = null,
  testOnlyTickTimestamp = null,
  prepared = null,
  onExecutionDiagnostic = null,
) {
  const {
    controlPort,
    renderPort,
    transportMode,
    loopDurationSeconds,
    session,
    initiallyPaused = false,
    completedStaticSource = false,
    pacing = SEMANTIC_PACING_REALTIME,
  } = request;
  if (!(controlPort instanceof MessagePort) || !(renderPort instanceof MessagePort)) {
    throw new Error("semantic execution requires control and render ports");
  }
  if (prepared === null && (typeof context?.createExecutionPlayer !== "function" ||
      typeof context.returnExecutionPlayer !== "function" ||
      typeof context.discardExecutionPlayer !== "function" ||
      typeof context.retireExecutionSource !== "function")) {
    throw new Error("semantic execution requires a context player lease API");
  }
  if (prepared !== null && (!prepared.player || typeof prepared.wakeSource !== "function")) {
    throw new TypeError("prepared execution requires its reader and source wake callback");
  }
  if (prepared !== null && (continuation !== null || runRequiredCallbackPhase !== null ||
      completeRequiredCallbackPhase !== null || discardRequiredCallbackPhase !== null ||
      pacing !== SEMANTIC_PACING_REALTIME)) {
    throw new Error("prepared execution does not lease source continuations or admit callbacks/external samples");
  }
  if (typeof initiallyPaused !== "boolean") {
    throw new Error("semantic execution has an invalid initially-paused state");
  }
  if (typeof completedStaticSource !== "boolean" ||
      (completedStaticSource && (prepared !== null || continuation !== null))) {
    throw new TypeError("completed static source requires its observed player lease");
  }
  if (![SEMANTIC_PACING_REALTIME, SEMANTIC_PACING_EXTERNAL_SAMPLES].includes(pacing)) {
    throw new Error(`unsupported semantic execution pacing ${pacing}`);
  }
  if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES && continuation === null) {
    throw new Error("external sample pacing requires a source-owned semantic continuation");
  }
  if (testOnlyTickTimestamp !== null && typeof testOnlyTickTimestamp !== "function") {
    throw new Error("test tick timestamp must be a function");
  }
  if (onExecutionDiagnostic !== null && typeof onExecutionDiagnostic !== "function") {
    throw new TypeError("execution diagnostic observer must be a function");
  }
  let player = null;
  let replayUnavailable = null;
  let hasAudio = false;
  const videoAssets = request.videoAssets ?? [];
  const hasVideo = videoAssets.length > 0;
  let lastAudioAuthorizedUntil = null;
  let lastAudioBuffering = null;
  let sections = [];
  // Live execution leases its existing source player. Prepared execution owns
  // an independent typed reader; the source player stays in its active context.
  // Transport sessions frame selected publications, never source/history state.
  let transport = null;
  let stopped = false;
  let receiverFailed = false;
  let engineTrapped = false;
  let failedPreparedPublication = null;
  let latestTick = null;
  let draining = false;
  let callbackGeneration = 0;
  let pendingPhaseJson = null;
  let callbackFault = null;
  let lastSentPublication = null;
  let lastPresentedPublication = null;
  let lastPresentedDeltaMetadata = null;
  const sentPublicationMetadata = new Map();
  let preparedClockAdmitted = false;
  let pendingPresentation = null;
  let pendingPointerInvalidation = null;
  let pendingPointerPresentation = null;
  let pointerView = null;
  let defaultViewerSelection = false;
  let continuationActive = false;
  let sourceHandoffRequested = false;
  let sourceFinished = completedStaticSource || continuation?.completed === true;
  // Read-only observation of the last completed lease. The authoring context's
  // next segment horizon is future time, not elapsed playback time. Never use it
  // as a clock while Python holds the returned player.
  let returnedPlaybackTime = null;
  let continuationGeneration = continuation?.generation ?? null;
  let executionWakeCadence = null;
  let pendingRendererObservation = null;
  let nextEffectPreparation = 1;
  let pendingEffectPreparation = null;
  let lastExternalSampleTime = null;
  let externalInteractionWallTime = null;
  let externalInteractionTickTime = null;
  let pendingExternalContinuation = null;
  const controls = [];
  const controlEnqueueEpochMs = new WeakMap();
  let diagnosticReady = false, diagnosticTerminal = false, diagnosticDisposition = false, diagnosticStarted = false;
  let diagnosticCapabilities = null;
  let preparedWaiting = null;
  const hostEpochMs = () => performance.timeOrigin + performance.now();
  const samplePreparedWaiting = (includeTimestamp = false) => {
    if (prepared === null || player === null || onExecutionDiagnostic === null) return null;
    const playing = player.preparedPlaying();
    const buffering = player.preparedBuffering();
    return { playing, buffering, waiting: playing && buffering,
      session, ...(includeTimestamp ? { observedAtEpochMs: hostEpochMs() } : {}) };
  };
  const observePreparedWaiting = (boundary, mutationStartedAtEpochMs = null, sample = null) => {
    sample ??= samplePreparedWaiting();
    if (sample === null) return;
    const { playing, buffering, waiting } = sample;
    const firstObservation = preparedWaiting === null;
    if (firstObservation) {
      preparedWaiting = waiting;
      if (!waiting) return;
    } else {
      if (preparedWaiting === waiting) return;
      preparedWaiting = waiting;
    }
    const leftCensored = firstObservation && waiting;
    mutationStartedAtEpochMs ??= hostEpochMs();
    const observedAtEpochMs = sample.observedAtEpochMs ?? hostEpochMs();
    const time = player.preparedTime();
    const preparedFrontier = player.preparedFrontier();
    const end = player.preparedEndTime() ?? null;
    onExecutionDiagnostic({
      stage: "buffering-transition",
      session,
      waiting,
      playing,
      buffering,
      boundary,
      reason: waiting ? "open-history-frontier"
        : boundary === "prefix-delivery" ? end === null ? "prefix-adopted" : "terminal-adopted"
          : boundary,
      ...(leftCensored ? { leftCensored: true } : {}),
      mutationStartedAtEpochMs,
      observedAtEpochMs,
      time,
      preparedFrontier,
      durationSeconds: end,
      publication: lastSentPublication,
    });
  };
  const post = (payload, transfer = []) => {
    controlPort.postMessage({ channel: "noon.engine", protocolVersion: 1, ...payload }, transfer);
    if (payload.type === "ready") diagnosticReady = true;
    if (diagnosticReady && Number.isFinite(payload.time)) {
      const bufferingCapture = payload.type === "ready" ? samplePreparedWaiting(true) : null;
      observeExecution(payload, payload.type === "ready", bufferingCapture);
      if (bufferingCapture !== null) {
        observePreparedWaiting("receiver-attached", bufferingCapture.observedAtEpochMs, bufferingCapture);
      }
    }
  };
  function requestSourceHandoff() {
    if (stopped || receiverFailed || prepared === null || !preparedClockAdmitted || sourceHandoffRequested || !player.sourceExecutionReady()) return;
    sourceHandoffRequested = true;
    // Keep the selected reader alive for its last picture, but retire delivery
    // before another queued command can alter the frontier authorization.
    stopped = true;
    latestTick = null;
    emitExecutionWake("idle", null, true);
    post({ type: "source_handoff_required", generation: prepared.generation });
  }
  function rejectEffectPreparation(error) {
    if (pendingEffectPreparation === null) return;
    pendingEffectPreparation.reject(error);
    pendingEffectPreparation = null;
  }

  function notePreparedTrap(error) {
    if (prepared === null || !(error instanceof WebAssembly.RuntimeError)) return false;
    if (!engineTrapped) {
      engineTrapped = true;
      // WASM cannot unwind outstanding Rust borrows. Use the existing fatal
      // authoring-worker channel before any source or endpoint cleanup runs.
      try { globalThis.noonReportEngineTrap?.(error); }
      catch { /* The original trap still forbids Rust cleanup or reuse. */ }
    }
    return true;
  }
  const fail = (error, requestId = null) => {
    if (engineTrapped) return;
    if (notePreparedTrap(error)) { stop(); return; }
    post({ type: "error", requestId, message: String(error?.message ?? error) });
  };
  const writable = () => typeof transport.canSend === "function"
    ? transport.canSend() : transport.inFlight() < MAX_IN_FLIGHT_RENDER_PUBLICATIONS;
  const send = (json, timing = null, workerCarrier = false, resetMotion = false) => {
    if (json == null) {
      if (resetMotion) renderPort.postMessage({ type: "reset_playback_motion", publication: null });
      return null;
    }
    try {
      const metadataStartedAtMs = timing === null ? 0 : performance.now();
      const carrier = workerCarrier ? prepareExecutionDeltaTransportForSend(json) : null;
      const metadata = carrier?.metadata ?? prepareExecutionDeltaMetadataForSend(json);
      const rustTime = prepared !== null ? player.preparedTime() : player?.time?.();
      const publication = Number.isFinite(rustTime)
        ? Object.freeze({ ...metadata, time: rustTime }) : metadata;
      if (carrier !== null) json = carrier.packet;
      if (timing !== null) timing.deltaMetadataMs += performance.now() - metadataStartedAtMs;
      const transportStartedAtMs = timing === null ? 0 : performance.now();
      // Explicit authored-time captures must agree with seeks regardless of
      // the wall-clock gap between samples.
      if (resetMotion || pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES) {
        renderPort.postMessage({
          type: "reset_playback_motion",
          publication: { session: metadata.session, sequence: metadata.sequence },
        });
      }
      if (!transport.send(json, metadata)) {
        throw new Error("semantic transport became backpressured after admission");
      }
      if (timing !== null) timing.deltaSendMs += performance.now() - transportStartedAtMs;
      lastSentPublication = publication;
      sentPublicationMetadata.set(publication.sequence, publication);
      const retainedSequences = new Set([...sentPublicationMetadata.keys()]
        .sort((left, right) => right - left)
        .slice(0, MAX_IN_FLIGHT_RENDER_PUBLICATIONS));
      if (pendingPresentation !== null) retainedSequences.add(pendingPresentation.publication.sequence);
      for (const sequence of sentPublicationMetadata.keys()) {
        if (!retainedSequences.has(sequence)) sentPublicationMetadata.delete(sequence);
      }
      if (transportMode === EXECUTION_TRANSPORT_SHARED) renderPort.postMessage({ type: "shared_delta" });
      return publication;
    } catch (error) {
      // Once extracted, sequence/resource ownership cannot be reconstructed by
      // retrying a control. A packet-size/encoding failure retires this stream.
      if (prepared !== null) failedPreparedPublication = error;
      throw error;
    }
  };
  const sendRendererObservationPublication = (json) => {
    if (typeof json !== "string") {
      throw new Error("renderer observation publication must be JSON");
    }
    let envelope;
    try {
      envelope = JSON.parse(json);
    } catch (error) {
      throw new Error(`renderer observation publication is invalid JSON: ${error.message}`);
    }
    const deltaJson = JSON.stringify(envelope?.delta);
    const publication = executionDeltaMetadata(deltaJson);
    const requested = envelope?.observation?.publication;
    if (!samePublication(requested, publication)) {
      throw new Error("renderer observation does not match its retained publication");
    }
    if (pendingRendererObservation !== null) {
      throw new Error("semantic endpoint already awaits a renderer observation");
    }
    let resolveObservation;
    let rejectObservation;
    const observation = new Promise((resolve, reject) => {
      resolveObservation = resolve;
      rejectObservation = reject;
    });
    renderPort.postMessage({
      type: "renderer_observation_request",
      session: publication.session,
      sequence: publication.sequence,
      json: JSON.stringify(envelope.observation),
    });
    try {
      const sent = send(deltaJson);
      if (!samePublication(sent, publication)) {
        throw new Error("renderer observation publication changed during transport send");
      }
    } catch (error) {
      renderPort.postMessage({
        type: "renderer_observation_cancel",
        session: publication.session,
        sequence: publication.sequence,
      });
      throw error;
    }
    pendingRendererObservation = {
      publication,
      resolve: resolveObservation,
      reject: rejectObservation,
    };
    return { publication, observation };
  };
  const samePublication = (left, right) =>
    left != null && right != null &&
    left.session === right.session && left.sequence === right.sequence;
  const publicationAlreadyPresented = (publication) =>
    samePublication(lastPresentedPublication, publication);
  const rejectPendingPresentation = (error) => {
    if (pendingPresentation === null) return;
    const { reject } = pendingPresentation;
    pendingPresentation = null;
    reject(error);
  };
  const rejectPendingRendererObservation = (error) => {
    if (pendingRendererObservation === null) return;
    const { reject } = pendingRendererObservation;
    pendingRendererObservation = null;
    reject(error);
  };
  const awaitPresentation = (publication) => {
    // An unchanged coherent frame emits no delta, but the most recently sent
    // publication may still be waiting for the surface. Reuse its transport
    // metadata as the barrier without retaining a scene or frame mirror.
    const requiredPublication = publication ?? lastSentPublication;
    if (requiredPublication === null) {
      return Promise.resolve(null);
    }
    if (publicationAlreadyPresented(requiredPublication)) {
      return Promise.resolve(lastPresentedDeltaMetadata);
    }
    if (pendingPresentation !== null) {
      // Resource preparation and continuation progression may retain the same
      // first frame. Both consume its one acknowledgement, not another barrier.
      if (samePublication(pendingPresentation.publication, requiredPublication)) {
        return pendingPresentation.promise;
      }
      throw new Error("semantic endpoint already awaits a renderer publication");
    }
    const promise = new Promise((resolve, reject) => {
      pendingPresentation = { publication: requiredPublication, resolve, reject };
    });
    pendingPresentation.promise = promise;
    return promise;
  };
  const settlePreparedControlPresentation = async (publication, selectedTime, command = "control") => {
    const noChangeProof = publication === null
      ? JSON.parse(player.takePreparedNoChangePresentationJson() ?? "null") : null;
    const proofMatches = publication !== null || (noChangeProof !== null &&
      noChangeProof.session === lastSentPublication?.session &&
      noChangeProof.sequence === lastSentPublication?.sequence &&
      noChangeProof.time === selectedTime);
    if (!proofMatches) {
      throw new Error(`prepared no-change ${command} lacks a matching Rust presentation proof`);
    }
    const presented = await awaitPresentation(publication);
    if (presented === null || !Number.isFinite(presented.time) ||
        (publication !== null && presented.time !== selectedTime)) {
      throw new Error(`prepared ${command} did not receive a matching displayed-time receipt`);
    }
    return {
      session: presented.session, sequence: presented.sequence, time: selectedTime,
      unchanged: publication === null,
    };
  };
  const captureCommandPresentation = (publication) => {
    if (publication !== null) {
      const identity = { session: publication.session, sequence: publication.sequence,
        time: publication.time ?? null };
      if (!publicationAlreadyPresented(publication)) return { identity, receipt: null, settledEpochMs: null };
      return {
        identity,
        receipt: { ...identity, unchanged: false },
        settledEpochMs: performance.timeOrigin + performance.now(),
      };
    }
    if (typeof player?.takeNoChangePresentationJson !== "function") return null;
    const proof = JSON.parse(player.takeNoChangePresentationJson() ?? "null");
    if (proof === null || !Number.isSafeInteger(proof.session) || !Number.isSafeInteger(proof.sequence) ||
        !Number.isFinite(proof.time) || proof.publicationContext === null ||
        typeof proof.publicationContext !== "object" ||
        proof.session !== lastSentPublication?.session || proof.sequence !== lastSentPublication?.sequence) {
      return null;
    }
    const identity = { session: proof.session, sequence: proof.sequence, time: proof.time };
    if (!publicationAlreadyPresented(identity)) return { identity, receipt: null, settledEpochMs: null };
    return {
      identity,
      receipt: { ...identity, unchanged: true },
      settledEpochMs: performance.timeOrigin + performance.now(),
    };
  };
  const notePresentedPublication = (publication) => {
    if (!publication || !Number.isSafeInteger(publication.session) ||
        publication.session < 0 || !Number.isSafeInteger(publication.sequence) ||
        publication.sequence < 0 ||
        (publication.objectCount !== undefined &&
          (!Number.isSafeInteger(publication.objectCount) || publication.objectCount < 0)) ||
        publication.session !== session ||
        lastSentPublication === null ||
        publication.session !== lastSentPublication.session ||
        publication.sequence > lastSentPublication.sequence) {
      fail(new Error("renderer reported an invalid execution publication"));
      return;
    }
    if (lastPresentedPublication !== null &&
        publication.session === lastPresentedPublication.session &&
        publication.sequence < lastPresentedPublication.sequence) {
      return;
    }
    const samePresentedPublication = lastPresentedPublication !== null &&
      samePublication(lastPresentedPublication, publication);
    const pendingMatch = pendingPresentation !== null &&
      samePublication(pendingPresentation.publication, publication);
    const presentedMetadata = sentPublicationMetadata.get(publication.sequence) ??
      (pendingMatch ? pendingPresentation.publication : null) ??
      (samePresentedPublication ? lastPresentedDeltaMetadata : null);
    if (presentedMetadata === null) {
      // A late receipt may outlive the bounded metadata window. It cannot
      // settle a command or replace the last validated displayed publication.
      return;
    }
    const firstPresentation = lastPresentedPublication === null;
    lastPresentedPublication = publication;
    lastPresentedDeltaMetadata = Object.freeze({
      ...presentedMetadata,
      ...(publication.objectCount === undefined ? {} : { objectCount: publication.objectCount }),
    });
    for (const sequence of sentPublicationMetadata.keys()) {
      if (sequence <= publication.sequence) sentPublicationMetadata.delete(sequence);
    }
    if (publication.pointerReceipt) {
      // The render port is ordered. An invalidation received before this repaint
      // must cancel the old gesture before the repaint can authorize any input.
      if (player === null || pendingPointerInvalidation !== null) {
        pendingPointerPresentation = publication.pointerReceipt;
      } else {
        acknowledgePointerReceipt(publication.pointerReceipt);
      }
    }
    if (pendingPresentation !== null &&
        samePublication(pendingPresentation.publication, publication)) {
      const { resolve } = pendingPresentation;
      pendingPresentation = null;
      resolve(lastPresentedDeltaMetadata);
    }
    const admitsPreparedClock = prepared !== null && !preparedClockAdmitted &&
      samePublication(publication, lastSentPublication);
    if (player !== null && pacing === SEMANTIC_PACING_REALTIME &&
        (admitsPreparedClock || (firstPresentation && (continuationActive || hasVideo)))) {
      try {
        if (admitsPreparedClock) {
          // A cold seek may already have selected a newer frame. An older
          // actual receipt must not start that newly selected frame's clock.
          preparedClockAdmitted = true;
          observeExecutionWake(performance.now(), true);
          prepared.wakeSource();
          requestSourceHandoff();
        } else if (continuationActive) observeContinuationWake(performance.now(), true);
        else observeExecutionWake(performance.now(), true);
      }
      catch (error) { terminateProgression(error); }
    }
  };
  function confirmedPresentationReceipt() {
    if (receiverFailed || !samePublication(lastSentPublication, lastPresentedPublication) ||
        !samePublication(lastPresentedDeltaMetadata, lastPresentedPublication)) return null;
    const viewRevision = lastPresentedPublication?.pointerReceipt?.view_revision;
    return viewRevision === undefined ? lastPresentedDeltaMetadata : { ...lastPresentedDeltaMetadata, viewRevision };
  }
  const state = (type) => {
    if (prepared !== null && player !== null) {
      const observedAt = performance.now();
      const observation = JSON.parse(player.preparedPlaybackStateJson(observedAt));
      const time = type === "state" && preparedClockAdmitted
        ? player.preparedPlaybackTimeAt(observedAt) : observation.time;
      sections = JSON.parse(player.sectionsJson());
      const presentationReceipt = confirmedPresentationReceipt();
      return {
        type, preparedPlayback: true,
        // Cold initialization and command acknowledgements observe only the
        // coherent reader. Rust may project a sleeping wait after first display.
        time,
        sections,
        sectionState: sections.length ? JSON.parse(player.sectionStateJson(time)) : null,
        playing: observation.playing,
        hasAudio,
        preparedFrontier: observation.frontier,
        seekRange: observation.seekRange,
        durationSeconds: observation.end,
        buffering: observation.buffering,
        ...(hasVideo ? { videoReadyUntil: player.videoReadyUntil?.() ?? null } : {}),
        preparing: observation.preparing,
        completed: observation.completed, advancing: observation.advancing,
        loopDuration: observation.loopDuration, loopCount: observation.loopCount,
        loopError: observation.loopError,
        heldPresentation: preparedClockAdmitted ? observation.heldPresentation ?? null : null,
        ...(presentationReceipt === null ? {} : { presentationReceipt }),
        replaySupported: true, replayUnavailable: null,
        ...(player.spatialNavigation === true ? { spatialNavigation: true } : {}),
        ...(typeof player.viewerPointerMotion === "boolean" ? { viewerPointerMotion: player.viewerPointerMotion } : {}),
        canUndoTranslationDrag: player.canUndoTranslationDrag === true, nextPatchSequence: "0",
      };
    }
    if (player === null) {
      if (continuation === null) {
        throw new Error("semantic continuation is idle in its authoring context");
      }
      const time = returnedPlaybackTime;
      if (!Number.isFinite(time) || time < 0) {
        throw new Error("returned semantic continuation has no valid authored time");
      }
      return {
        type, time, playing: !sourceFinished && context.sourcePlaybackPlaying(), nextPatchSequence: "0", durationSeconds: null,
        hasAudio: false,
        sourcePlaybackControllable: pacing === SEMANTIC_PACING_REALTIME && !sourceFinished,
        sourceExecution: "observed", replaySupported: false,
        replayUnavailable: "source execution is not retained for replay",
        canUndoTranslationDrag: false,
      };
    }
    // Cue state and the displayed playhead consume the same Rust clock sample.
    const time = type === "state" && pacing === SEMANTIC_PACING_REALTIME
      ? player.playbackTimeAt(performance.now()) : player.time();
    const playing = player.isPlaying();
    const finiteDuration = player.finitePlaybackDuration?.() ??
      (hasAudio ? player.finiteAudioDuration() : null);
    const presentationReceipt = type === "state" && !playing && hasAudio &&
      continuation === null && !completedStaticSource && replayUnavailable === null
      ? confirmedPresentationReceipt() : null;
    return {
      type, time,
      sectionState: sections.length ? JSON.parse(player.sectionStateJson(time)) : null,
      playing, nextPatchSequence: "0",
      sections,
      hasAudio,
      ...(hasVideo ? { buffering: player.videoWaiting(), videoReadyUntil: player.videoReadyUntil() ?? null } : {}),
      ...(finiteDuration != null ? { durationSeconds: finiteDuration } : {}),
      ...(presentationReceipt === null ? {} : { presentationReceipt }),
      ...(player.spatialNavigation === true ? { spatialNavigation: true } : {}),
      ...(typeof player.viewerPointerMotion === "boolean" ? { viewerPointerMotion: player.viewerPointerMotion } : {}),
      canUndoTranslationDrag: player.canUndoTranslationDrag,
      ...(sourceFinished && continuation !== null
        ? { preparedPlayback: false, sourcePlaybackControllable: false,
          ...(replayUnavailable !== null ? { sourceExecution: "observed" } : {}) }
        : {}),
      // A Python continuation has not authored its complete future timeline.
      ...((continuation === null || sourceFinished) && !completedStaticSource
        ? { replaySupported: replayUnavailable === null, replayUnavailable }
        : { durationSeconds: null, sourceExecution: "observed", replaySupported: false,
          sourcePlaybackControllable: pacing === SEMANTIC_PACING_REALTIME && !sourceFinished,
          replayUnavailable: "source execution is not retained for replay" }),
    };
  };
  const currentPlayerTime = () => prepared !== null ? player.preparedTime() : player.time();
  const currentPlayerPlaying = () => prepared !== null ? player.preparedPlaying() : player.isPlaying();
  // Observe admitted owners and command readiness, never the caller's desired
  // profile. Emit lifecycle changes only; the trace does not retain frames.
  function observeExecution(snapshot, attached = false, bufferingCapture = null) {
    if (onExecutionDiagnostic === null) return;
    const replay = snapshot.replaySupported === true;
    const controllable = replay || snapshot.sourcePlaybackControllable === true;
    const commands = controllable ? ["play", "pause"] : [];
    if (replay) {
      commands.push("seek", "restart");
      if (!hasAudio && snapshot.durationSeconds !== 0) commands.push("loop");
      if (sections.length) commands.push("sections");
    }
    const capabilities = { commands, replay, audio: hasAudio, sections: sections.length > 0 };
    const facts = { time: snapshot.time, preparedFrontier: snapshot.preparedFrontier ?? null,
      preparing: snapshot.preparing === true, seekRange: snapshot.seekRange ?? null,
      durationSeconds: snapshot.durationSeconds ?? null, publication: lastSentPublication, capabilities };
    const signature = JSON.stringify(capabilities);
    if (attached || signature !== diagnosticCapabilities) {
      onExecutionDiagnostic({ stage: attached ? "attached" : "capabilities-changed", ...facts,
        ...(attached && bufferingCapture !== null ? { bufferingCapture } : {}) });
      diagnosticCapabilities = signature;
    }
    const terminal = prepared !== null ? snapshot.durationSeconds !== null
      : continuation === null || sourceFinished;
    if (terminal && !diagnosticTerminal) {
      diagnosticTerminal = true;
      onExecutionDiagnostic({ stage: "terminal-adopted", ...facts });
    }
    if (prepared !== null && snapshot.advancing && snapshot.time > 0 && !diagnosticStarted) {
      diagnosticStarted = true;
      onExecutionDiagnostic({ stage: "playback-started", ...facts });
    }
    if (!terminal || diagnosticDisposition) return;
    const disposition = prepared !== null
      ? snapshot.loopCount > 0 ? "looped" : snapshot.completed ? "finite-complete" : null
      : hasAudio ? !snapshot.playing && Number.isFinite(snapshot.durationSeconds) &&
          snapshot.time >= snapshot.durationSeconds ? "finite-complete" : null
        : sourceFinished ? "observed-complete" : null;
    if (disposition !== null) {
      diagnosticDisposition = true;
      onExecutionDiagnostic({ stage: "disposition", disposition, ...facts,
        ...(prepared !== null ? { loopCount: snapshot.loopCount } : {}) });
    }
  }
  function sendVideoDemands() {
    if (!hasVideo) return;
    const demands = player.takeVideoDemands?.();
    if (demands != null) renderPort.postMessage({ type: "video_demands", demands: JSON.parse(demands) });
  }

  function publishBoundedAudioState(sampledAt = performance.now()) {
    if (!hasAudio || (prepared === null && !hasVideo)) return;
    const epoch = performance.timeOrigin + sampledAt;
    const audioAnchor = JSON.parse(prepared !== null
      ? player.audioAnchorJsonAt(sampledAt, epoch)
      : player.audioAnchorJson(epoch));
    if (typeof audioAnchor.buffering !== "boolean") {
      throw new Error("bounded audio anchor is missing Rust buffering state");
    }
    const authorizationAdvanced = Number.isFinite(audioAnchor.authorizedUntil) &&
      (lastAudioAuthorizedUntil === null || audioAnchor.authorizedUntil > lastAudioAuthorizedUntil);
    const bufferingChanged = audioAnchor.buffering !== lastAudioBuffering;
    if (!authorizationAdvanced && !bufferingChanged) return;
    lastAudioAuthorizedUntil = Number.isFinite(audioAnchor.authorizedUntil)
      ? audioAnchor.authorizedUntil : null;
    lastAudioBuffering = audioAnchor.buffering;
    post({ type: "audio_state", audioAnchor });
  }
  const emitExecutionWake = (cadence, timerAfterMilliseconds, force = false) => {
    if (!force && cadence === "idle" && executionWakeCadence === "idle") return;
    executionWakeCadence = cadence;
    renderPort.postMessage({
      type: "execution_wake",
      cadence,
      timerAfterMilliseconds: timerAfterMilliseconds ?? null,
    });
  };
  const readExecutionWake = (wallTime) => {
    const wake = player.executionWake(wallTime);
    const cadence = wake.cadence;
    const timerAfterMilliseconds = wake.timerAfterMilliseconds;
    wake.free?.();
    if (cadence !== "animation_frame" && cadence !== "timer" && cadence !== "idle") {
      throw new Error(`unknown semantic execution wake cadence ${cadence}`);
    }
    if (cadence === "timer" &&
        (!Number.isFinite(timerAfterMilliseconds) || timerAfterMilliseconds < 0)) {
      throw new Error("semantic execution timer wake has an invalid delay");
    }
    return { cadence, timerAfterMilliseconds };
  };
  const observeExecutionWake = (wallTime, force = false) => {
    if (receiverFailed) return;
    if ((prepared !== null && !preparedClockAdmitted) || (hasVideo && lastPresentedPublication === null)) {
      emitExecutionWake("idle", null, force);
      return;
    }
    const { cadence, timerAfterMilliseconds } = readExecutionWake(wallTime);
    emitExecutionWake(cadence, timerAfterMilliseconds, force);
  };
  const observeExternalInteractionWake = (force = false) => {
    const active = player !== null && player.interactionsActive();
    if (!active) {
      externalInteractionWallTime = null;
      externalInteractionTickTime = null;
    }
    emitExecutionWake(active ? "animation_frame" : "idle", null, force);
  };
  const advanceExternalInteractionClock = (wallTime) => {
    // RAF can be throttled or suspended for seconds. Preserve normal 30–60 FPS
    // wall pacing while bounding catch-up after longer stalls, so a resumed tab
    // cannot fast-forward an interaction in one publication.
    const maxStepMs = 100;
    if (externalInteractionWallTime === null || externalInteractionTickTime === null) {
      externalInteractionWallTime = wallTime;
      externalInteractionTickTime = wallTime;
    } else {
      const elapsed = Math.max(0, wallTime - externalInteractionWallTime);
      externalInteractionWallTime = wallTime;
      externalInteractionTickTime += Math.min(elapsed, maxStepMs);
    }
    return externalInteractionTickTime;
  };
  const observeContinuationWake = (wallTime, force = false, emit = true) => {
    // Cold renderer preparation belongs before the first live clock epoch.
    // The existing presentation receipt admits that epoch exactly once; later
    // source segments and callback barriers retain the Rust wall-time mapping.
    if (pacing === SEMANTIC_PACING_REALTIME && lastPresentedPublication === null) {
      if (emit) emitExecutionWake("idle", null, force);
      return { cadence: "idle", timerAfterMilliseconds: null };
    }
    // A callback/presentation barrier never restarts the source's monotonic
    // epoch. Only the Rust source/session chooses authored time.
    const wake = player.liveSegmentWake(wallTime);
    const cadence = wake.cadence;
    const timerAfterMilliseconds = wake.timerAfterMilliseconds;
    wake.free?.();
    if (cadence !== "animation_frame" && cadence !== "timer" && cadence !== "idle") {
      throw new Error(`unknown semantic continuation wake cadence ${cadence}`);
    }
    if (cadence === "timer" &&
        (!Number.isFinite(timerAfterMilliseconds) || timerAfterMilliseconds < 0)) {
      throw new Error("semantic continuation timer wake has an invalid delay");
    }
    if (emit) emitExecutionWake(cadence, timerAfterMilliseconds, force);
    return { cadence, timerAfterMilliseconds };
  };
  const noteRendererObservation = (message) => {
    const publication = message && {
      session: message.session,
      sequence: message.sequence,
    };
    if (pendingRendererObservation === null ||
        !samePublication(publication, pendingRendererObservation.publication)) {
      fail(new Error("renderer reported an invalid publication observation"));
      return;
    }
    if (typeof message.json !== "string") {
      const error = new Error("renderer observation result must be JSON");
      rejectPendingRendererObservation(error);
      fail(error);
      return;
    }
    let observation;
    try {
      observation = JSON.parse(message.json);
    } catch (error) {
      const invalid = new Error(`renderer observation is invalid JSON: ${error.message}`);
      rejectPendingRendererObservation(invalid);
      fail(invalid);
      return;
    }
    const observedPublication = observation?.publication ?? observation?.requested;
    if (!samePublication(observedPublication, publication)) {
      const error = new Error("renderer observation result does not match its publication");
      rejectPendingRendererObservation(error);
      fail(error);
      return;
    }
    const { resolve } = pendingRendererObservation;
    pendingRendererObservation = null;
    resolve(observation);
  };
  async function publishCallbackPhase(
    phaseJson,
    { initial = false, emitDelta = true, onPhaseToken = null, observeAtTime = null, timing = null } = {},
  ) {
    let phaseToken = null;
    let rendererObservation = null;
    let phase = null;
    while (phaseJson !== null && phaseJson !== undefined) {
      if (runRequiredCallbackPhase === null) {
        try { player.failCallbackPhaseJson(phaseJson); } catch { /* preserve original phase error */ }
        throw new Error("canonical execution requires a Python callback phase handler");
      }
      try {
        phase = JSON.parse(phaseJson);
        phaseToken = JSON.stringify(phase?.token);
        if (phaseToken === undefined) {
          throw new Error("canonical callback phase is missing its token");
        }
        onPhaseToken?.(JSON.stringify({ token: phase.token, region: phase.region ?? 0 }));
      } catch (error) {
        try { player.failCallbackPhaseJson(phaseJson); } catch { /* preserve parse failure */ }
        throw new Error(`canonical callback phase view was not valid JSON: ${error}`);
      }
      const phaseGeneration = callbackGeneration;
      pendingPhaseJson = phaseJson;
      try {
        const callbackStartedAtMs = timing === null ? 0 : performance.now();
        const batchJson = await runRequiredCallbackPhase(phase, player);
        if (timing !== null) timing.callbackRunMs += performance.now() - callbackStartedAtMs;
        if (stopped || phaseGeneration !== callbackGeneration || player === null) {
          try { await discardRequiredCallbackPhase?.(phase); } catch { /* endpoint teardown owns termination */ }
          return { phaseToken, publication: null, interrupted: true };
        }
        const commitStartedAtMs = timing === null ? 0 : performance.now();
        const nextRegionJson = player.commitCallbackPhaseJson(batchJson);
        if (timing !== null) timing.callbackCommitMs += performance.now() - commitStartedAtMs;
        if (nextRegionJson === null || nextRegionJson === undefined) {
          const completeStartedAtMs = timing === null ? 0 : performance.now();
          await completeRequiredCallbackPhase?.(phase);
          if (timing !== null) timing.callbackCompleteMs += performance.now() - completeStartedAtMs;
          pendingPhaseJson = null;
        }
        const completedRegionJson = phaseJson;
        phaseJson = nextRegionJson;
        if ((phaseJson === null || phaseJson === undefined)
          && observeAtTime !== null && Math.abs(phase.time - observeAtTime) <= 1e-9) {
          const target = callbackObservationTarget(phase);
          rendererObservation = sendRendererObservationPublication(
            player.drainRendererObservationPublicationJson(
              completedRegionJson,
              target.slot,
              target.generation,
            ),
          );
        }
      } catch (error) {
        if (!stopped && phaseGeneration === callbackGeneration && player !== null) {
          try { await discardRequiredCallbackPhase?.(phase); } catch { /* Rust phase failure wins */ }
          try { player.failCallbackPhaseJson(phaseJson); } catch { /* preserve callback failure */ }
          pendingPhaseJson = null;
          callbackFault = error instanceof Error ? error : new Error(String(error));
        }
        throw error;
      }
    }
    if (stopped || player === null) {
      return { phaseToken, publication: null, interrupted: true };
    }
    return {
      phaseToken,
      publication: rendererObservation?.publication ?? (emitDelta
        ? (initial ? send(player.initialDeltaJson()) : drainAndSendDelta())
        : null),
      rendererObservation,
      interrupted: false,
    };
  }

  function callbackReadRequestJson(request) {
    if (!request || typeof request !== "object" ||
        !["scalar_signal", "object", "family"].includes(request.kind) ||
        !request.node || typeof request.node !== "object" ||
        !Number.isSafeInteger(request.node.slot) || request.node.slot < 0 || request.node.slot > 0xffffffff ||
        !Number.isSafeInteger(request.node.generation) || request.node.generation < 0 || request.node.generation > 0xffffffff) {
      throw new Error("canonical callback read request is invalid");
    }
    return JSON.stringify({ kind: request.kind, node: request.node });
  }

  function readCallbackPhase(tokenJson, request) {
    if (stopped || player === null || pendingPhaseJson === null || callbackFault !== null) {
      throw new Error("canonical callback read has no pending live phase");
    }
    if (typeof tokenJson !== "string") {
      throw new TypeError("canonical callback read token must be JSON");
    }
    let pendingToken;
    try {
      pendingToken = JSON.stringify(JSON.parse(pendingPhaseJson)?.token);
    } catch (error) {
      throw new Error(`pending canonical callback phase has invalid token: ${error}`);
    }
    if (pendingToken === undefined || pendingToken !== tokenJson) {
      throw new Error("canonical callback read token is stale");
    }
    if (typeof player.requiredCallbackReadJson !== "function") {
      throw new Error("canonical callback sparse reads are unavailable for this player");
    }
    // This is a revision-pinned phase query only. It neither drains a delta nor
    // advances, commits, or presents the pending callback phase.
    return player.requiredCallbackReadJson(tokenJson, callbackReadRequestJson(request));
  }

  async function advanceToAuthoredTime(time, observeRenderer, timing = null) {
    const phaseTokens = new Set();
    let phaseCount = 0;
    let rendererObservation = null;
    while (!stopped && player !== null) {
      if (phaseCount >= MAX_REQUIRED_CALLBACK_PHASES_PER_ADVANCE && player.time() < time) {
        throw new Error(
          "forward authored-time advance reached its callback phase bound before the requested time",
        );
      }
      const driveStartedAtMs = timing === null ? 0 : performance.now();
      const phaseJson = player.advanceForwardToCallbackPhaseJson(time);
      if (timing !== null) timing.rustDriveMs += performance.now() - driveStartedAtMs;
      const hasPhase = phaseJson !== null && phaseJson !== undefined;
      const callbackStartedAtMs = timing === null || !hasPhase ? 0 : performance.now();
      const result = await publishCallbackPhase(
        phaseJson,
        {
          emitDelta: false,
          timing,
          observeAtTime: observeRenderer && rendererObservation === null ? time : null,
          onPhaseToken(token) {
            if (phaseCount >= MAX_REQUIRED_CALLBACK_PHASES_PER_ADVANCE) {
              throw new Error(
                "forward authored-time advance exceeded its callback phase bound",
              );
            }
            if (phaseTokens.has(token)) {
              throw new Error("canonical callback advance repeated a phase token");
            }
            phaseTokens.add(token);
            phaseCount += 1;
          },
        },
      );
      if (timing !== null && hasPhase) timing.callbackPhaseMs += performance.now() - callbackStartedAtMs;
      if (result.interrupted) return null;
      rendererObservation ??= result.rendererObservation;
      if (result.phaseToken !== null) continue;
      if (Math.abs(player.time() - time) > 1e-9) {
        throw new Error(
          `forward authored-time advance stopped at ${player.time()} before requested time ${time}`,
        );
      }
      const publication = drainAndSendDelta(timing);
      return {
        publication: publication ?? rendererObservation?.publication ?? null,
        rendererObservation,
      };
    }
    return null;
  }

  function acknowledgePointerReceipt(receipt) {
    try {
      if (player !== null && player.notePointerPresentationJson(JSON.stringify(receipt))) {
        post({ type: "pointer_presented", receipt });
      }
    } catch (error) { fail(error); }
  }

  function applyPointerInvalidation() {
    if (player === null) return false;
    let changed = false;
    if (pendingPointerInvalidation !== null) {
      const receipt = pendingPointerInvalidation;
      pendingPointerInvalidation = null;
      // A callback/sequence failure is not recovery. Stop rather than acknowledging
      // a replacement image while the old gesture remains live.
      try { changed = player.invalidatePointerPresentationJson(JSON.stringify(receipt)); }
      catch (error) { terminateProgression(error); throw error; }
    }
    const presented = pendingPointerPresentation;
    pendingPointerPresentation = null;
    if (presented !== null) acknowledgePointerReceipt(presented);
    return changed;
  }

  function applyNativeInput(message) {
    applyPointerInvalidation();
    if (message.type === "pointer_fill_selection") {
      if (message.maxMovement !== null &&
          (typeof message.maxMovement !== "number" ||
           !Number.isFinite(message.maxMovement) || message.maxMovement < 0)) {
        throw new TypeError("selection tolerance must be a finite nonnegative number or null");
      }
      if (message.viewerDefault === true) {
        defaultViewerSelection = true;
        player?.enableDefaultViewerSelection();
      } else player.setPointerFillSelection(message.maxMovement);
    } else if (message.type === "native_state_input") {
      player.setNativeStateInputJson(JSON.stringify({
        source: message.source,
        value: message.value,
      }));
    } else if (message.type === "native_event") {
      player.emitNativeEventJson(JSON.stringify({ source: message.source }));
    } else if (message.type === "browser_pointer_view") {
      const view = message.view;
      if (!view || !Number.isSafeInteger(view.revision) || view.revision < 0 ||
          !Number.isFinite(view.width) || !Number.isFinite(view.height) ||
          view.width < 0 || view.height < 0 ||
          (pointerView !== null && (view.revision < pointerView.revision ||
           (view.revision === pointerView.revision &&
            (view.width !== pointerView.width || view.height !== pointerView.height))))) {
        throw new Error("invalid or retired browser pointer view");
      }
      // Platform metadata may arrive while Python owns the returned lease. It
      // authorizes no input and is applied before the next leased publication.
      player?.setBrowserPointerViewJson(JSON.stringify(view));
      pointerView = Object.freeze({ revision: view.revision, width: view.width, height: view.height });
    } else if (message.type === "spatial_inspection") {
      return player.moveSpatialInspectionJson(JSON.stringify(message.input));
    } else if (message.type === "inspection_scroll") {
      return player.scrollInspectionViewJson(JSON.stringify({
        ...message.input, presentation: message.presentation,
      }));
    } else if (message.type === "browser_pointer_input") {
      const {
        channel: _channel,
        protocolVersion: _protocolVersion,
        type: _type,
        requestId: _requestId,
        ...input
      } = message;
      if (Array.isArray(input.input)) {
        const motions = input.input;
        const first = motions[0];
        if (motions.length === 0 || motions.length > MAX_BROWSER_POINTER_SAMPLES) {
          throw new TypeError("invalid browser pointer motion batch size");
        }
        for (const sample of motions) {
          if (sample?.kind !== "move" || sample.button !== null ||
              sample.source_id !== first.source_id || sample.pointer_id !== first.pointer_id ||
              sample.view_revision !== first.view_revision ||
              sample.viewport_width !== first.viewport_width || sample.viewport_height !== first.viewport_height ||
              !Number.isFinite(sample.surface_x) || !Number.isFinite(sample.surface_y)) {
            throw new TypeError("invalid browser pointer motion batch");
          }
        }
        for (const sample of motions) {
          if (!player.submitBrowserPointerInputJson(JSON.stringify({ ...input, input: sample }))) return false;
        }
        return true;
      }
      return player.submitBrowserPointerInputJson(JSON.stringify(input));
    } else {
      throw new Error(`unsupported continuation input ${message.type}`);
    }
  }

  async function settleContinuationPublication(publication, timing = null) {
    while (!stopped && player !== null && continuationActive) {
      const presentationStartedAtMs = timing === null ? 0 : performance.now();
      await awaitPresentation(publication);
      if (timing !== null) {
        timing.presentationWaitMs += performance.now() - presentationStartedAtMs;
      }
      if (stopped || player === null || !continuationActive) return false;
      if (applyPointerInvalidation()) {
        publication = drainAndSendDelta();
        continue;
      }
      if (controls.length === 0) return true;
      // Input admitted while presentation was pending belongs to this lease.
      // Apply its bounded ordered queue at the same authored time, then wait
      // for the resulting coherent publication before completion or return.
      let appliedInput = false;
      while (controls.length > 0 &&
             (controls[0].type === "native_state_input" ||
              controls[0].type === "native_event" ||
              controls[0].type === "browser_pointer_input" ||
              controls[0].type === "inspection_scroll" ||
              controls[0].type === "spatial_inspection" ||
              controls[0].type === "browser_pointer_view" ||
              controls[0].type === "pointer_fill_selection")) {
        const message = controls.shift();
        try {
          const accepted = applyNativeInput(message);
          post({ requestId: message.requestId, ...state(message.type),
            ...(message.type === "browser_pointer_input" ? { pointerInputAccepted: accepted } : {}),
            ...(message.type === "inspection_scroll" ? { inspectionScrollChanged: accepted ?? null } : {}) });
        } catch (error) { fail(error, message.requestId); }
        appliedInput = true;
      }
      if (!appliedInput) return true;
      publication = drainAndSendDelta();
    }
    return false;
  }

  async function driveContinuation(wallTime) {
    if (!continuationActive || player === null) return;
    const { cadence, timerAfterMilliseconds } = observeContinuationWake(wallTime, false, false);
    if (cadence === "idle" || (cadence === "timer" && timerAfterMilliseconds > 0)) {
      emitExecutionWake(cadence, timerAfterMilliseconds);
      return;
    }

    // Rust chooses every barrier and retains the exact phase token. The source
    // stack merely services it, then this loop asks Rust to continue with the
    // same wall timestamp. It is deliberately not a JavaScript time cursor.
    const phaseTokens = new Set();
    let phaseCount = 0;
    while (!stopped && continuationActive && player !== null) {
      const drive = player.driveLiveSegmentFromWallTime(wallTime);
      if (drive === null || typeof drive !== "object") {
        throw new Error("semantic continuation drive returned an invalid result");
      }
      const phaseJson = drive.callbackPhaseJson;
      const reachedEndpoint = drive.reachedEndpoint === true;
      drive.free?.();

      if (phaseJson !== null && phaseJson !== undefined) {
        const result = await publishCallbackPhase(phaseJson, {
          emitDelta: false,
          onPhaseToken(token) {
            if (phaseCount >= MAX_REQUIRED_CALLBACK_PHASES_PER_ADVANCE) {
              throw new Error("semantic continuation exceeded its callback phase bound");
            }
            if (phaseTokens.has(token)) {
              throw new Error("semantic continuation repeated a callback phase token");
            }
            phaseTokens.add(token);
            phaseCount += 1;
          },
        });
        if (result.interrupted) return;
        continue;
      }
      // Ready means the entire ordered phase is coherent. Publish intermediate
      // frames as well as endpoints so realtime continuation remains visible.
      const readyPublication = drainAndSendDelta();
      if (!reachedEndpoint) {
        // Retry callback phases at the original authored sample. Afterwards,
        // observe the actual current wall time without reanchoring: a slow
        // callback must leave its elapsed-time debt for the next wake.
        observeContinuationWake(phaseCount > 0 ? performance.now() : wallTime, true);
        return;
      }

      emitExecutionWake("idle", null, true);
      if (!await settleContinuationPublication(readyPublication)) return;
      player.completeLiveSegment();
      const completionPublication = drainAndSendDelta();
      if (!await settleContinuationPublication(completionPublication)) return;
      const completedPlayer = player;
      returnedPlaybackTime = completedPlayer.time();
      player = null;
      continuationActive = false;
      context.returnExecutionPlayer(completedPlayer);
      emitExecutionWake("idle", null);
      continuation?.onComplete(continuationGeneration);
      return;
    }
  }

  function drainAndSendDelta(timing = null, resetMotion = false) {
    try {
      const drainStartedAtMs = timing === null ? 0 : performance.now();
      const packet = player.drainDeltaTransportJson();
      if (timing !== null) timing.deltaDrainMs += performance.now() - drainStartedAtMs;
      return send(packet, timing, true, resetMotion);
    } catch (error) {
      if (prepared !== null) failedPreparedPublication = error;
      throw error;
    }
  }

  async function sampleContinuationToAuthoredTime(targetTime, stopAtSourceCompletion, timing = null) {
    const phaseTokens = new Set();
    let phaseCount = 0;
    while (!stopped) {
      if (!continuationActive || player === null) {
        throw new Error("external authored-time sample has no active continuation segment");
      }
      while (!stopped && continuationActive && player !== null) {
        const driveStartedAtMs = timing === null ? 0 : performance.now();
        const drive = player.driveLiveSegmentToAuthoredTime(targetTime);
        if (timing !== null) timing.rustDriveMs += performance.now() - driveStartedAtMs;
        if (drive === null || typeof drive !== "object") {
          throw new Error("external semantic continuation drive returned an invalid result");
        }
        const phaseJson = drive.callbackPhaseJson;
        const reachedEndpoint = drive.reachedEndpoint === true;
        drive.free?.();

        if (phaseJson !== null && phaseJson !== undefined) {
          const callbackStartedAtMs = timing === null ? 0 : performance.now();
          const result = await publishCallbackPhase(phaseJson, {
            emitDelta: false,
            timing,
            onPhaseToken(token) {
              if (phaseCount >= MAX_REQUIRED_CALLBACK_PHASES_PER_ADVANCE) {
                throw new Error("external semantic continuation exceeded its callback phase bound");
              }
              if (phaseTokens.has(token)) {
                throw new Error("external semantic continuation repeated a callback phase token");
              }
              phaseTokens.add(token);
              phaseCount += 1;
            },
          });
          if (timing !== null) timing.callbackPhaseMs += performance.now() - callbackStartedAtMs;
          if (result.interrupted) return;
          continue;
        }

        const readyPublication = drainAndSendDelta(timing);
        if (!reachedEndpoint) {
          const presentationStartedAtMs = timing === null ? 0 : performance.now();
          await awaitPresentation(readyPublication);
          if (timing !== null) {
            timing.presentationWaitMs += performance.now() - presentationStartedAtMs;
          }
          return;
        }

        emitExecutionWake("idle", null, true);
        if (!await settleContinuationPublication(readyPublication, timing)) return;
        const handoffStartedAtMs = timing === null ? 0 : performance.now();
        player.completeLiveSegment();
        if (timing !== null) timing.segmentHandoffMs += performance.now() - handoffStartedAtMs;
        const completionPublication = drainAndSendDelta(timing);
        if (!await settleContinuationPublication(completionPublication, timing)) return;
        const completedPlayer = player;
        returnedPlaybackTime = completedPlayer.time();
        player = null;
        continuationActive = false;
        const returnLeaseStartedAtMs = timing === null ? 0 : performance.now();
        context.returnExecutionPlayer(completedPlayer);
        if (timing !== null) timing.segmentHandoffMs += performance.now() - returnLeaseStartedAtMs;

        const boundary = new Promise((resolve, reject) => {
          pendingExternalContinuation = { resolve, reject };
        });
        const boundaryStartedAtMs = timing === null ? 0 : performance.now();
        continuation?.onComplete(continuationGeneration);
        const next = await boundary;
        if (timing !== null) {
          timing.authoringBoundaryWaitMs += performance.now() - boundaryStartedAtMs;
        }
        if (stopped) return;
        if (next === null) {
          const authoredTime = player.time();
          if (!Number.isFinite(authoredTime) || authoredTime < 0) {
            throw new Error("completed semantic continuation has no valid authored time");
          }
          if (authoredTime < targetTime && !stopAtSourceCompletion) {
            throw new Error(
              `semantic source completed at authored time ${authoredTime} before external sample ${targetTime}`,
            );
          }
          return true;
        }
        if (!await settleContinuationPublication(next.publication, timing)) return;
        // The same absolute request continues against the returned player. Rust
        // decides whether this is a same-time barrier, an interior sample, or the
        // next segment endpoint.
      }
    }
  }

  function createSampleTiming(collectTimings) {
    if (collectTimings !== undefined && typeof collectTimings !== "boolean") {
      throw new Error("sample timing collection flag must be a boolean");
    }
    // All durations use this endpoint's clock. Callback run/complete include
    // Python invocation and bridge work; acknowledgement is not GPU/display time.
    return collectTimings === true ? {
      rustDriveMs: 0, callbackPhaseMs: 0,
      callbackRunMs: 0, callbackCommitMs: 0, callbackCompleteMs: 0,
      presentationWaitMs: 0,
      deltaDrainMs: 0, deltaMetadataMs: 0, deltaSendMs: 0,
      segmentHandoffMs: 0, authoringBoundaryWaitMs: 0,
    } : null;
  }

  async function drain() {
    if (stopped || receiverFailed || !transport || draining) return;
    draining = true;
    try {
      if (player !== null && writable() && applyPointerInvalidation()) {
        drainAndSendDelta();
      }
      while (controls.length && writable()) {
      const message = controls.shift();
      const enqueuedEpochMs = controlEnqueueEpochMs.get(message);
      controlEnqueueEpochMs.delete(message);
      const queueTiming = Number.isFinite(enqueuedEpochMs) ? {
        enqueuedEpochMs,
        dequeuedEpochMs: performance.timeOrigin + performance.now(),
      } : null;
      let rendererObservation = null;
      let debugFrame;
      let sourceCompleted;
      let pointerInputAccepted;
      let sampleTiming = null;
      let commandTiming = null;
      let commandPublication = null;
      let audioAnchor;
      let presentationReceipt = null;
      let noTargetSectionQuery = false;
      let finiteExport;
      let audioBlock;
      let sceneControl;
      let sceneControlAction;
      let sceneControlApplied;
      // Authored and host controls share the same Rust operations and picture barrier.
      async function applyPlaybackControl(message) {
        switch (message.type) {
          case "pause": {
            latestTick = null;
            if (sourceFinished && (completedStaticSource || replayUnavailable !== null)) break;
            if (prepared !== null) {
              const mutationStartedAtEpochMs = hostEpochMs();
              if (!preparedClockAdmitted) player.setPreparedPlaying(false);
              else player.pausePreparedAt(performance.now());
              observePreparedWaiting("pause", mutationStartedAtEpochMs);
              const acceptedEpochMs = performance.timeOrigin + performance.now();
              const publication = drainAndSendDelta(null, true);
              presentationReceipt = await settlePreparedControlPresentation(
                publication, player.preparedTime(),
              );
              commandTiming = {
                acceptedEpochMs,
                presentationSettledEpochMs: performance.timeOrigin + performance.now(),
              };
              observeExecutionWake(performance.now(), true);
              break;
            }
            if (player === null) {
              context.setSourcePlaybackPlaying(false);
              emitExecutionWake("idle", null, true);
              break;
            }
            if (pacing === SEMANTIC_PACING_REALTIME) {
              const time = player.playbackTimeAt(performance.now());
              // Commit elapsed static time before freezing, so pause/resume does
              // not jump back to the previous rendered frame's timestamp.
              if (time > player.time()) await advanceToAuthoredTime(time);
            }
            player.pause();
            const acceptedEpochMs = performance.timeOrigin + performance.now();
            const evidence = captureCommandPresentation(drainAndSendDelta(null, true));
            if (evidence !== null) {
              commandPublication = evidence.identity;
              if (evidence.receipt !== null) {
                presentationReceipt = evidence.receipt;
                commandTiming = { acceptedEpochMs, presentationSettledEpochMs: evidence.settledEpochMs };
              } else commandTiming = { acceptedEpochMs };
            } else commandTiming = { acceptedEpochMs };
            if (continuationActive) observeContinuationWake(performance.now(), true);
            else observeExecutionWake(performance.now(), true);
            break;
          }
          case "resume": {
            if (sourceFinished && (completedStaticSource || replayUnavailable !== null)) break;
            if (player === null) {
              context.setSourcePlaybackPlaying(true);
              break;
            }
            const finiteEnd = player.finitePlaybackDuration?.() ?? player.finiteAudioDuration?.();
            if (hasAudio || hasVideo || finiteEnd != null) {
              await awaitPresentation(null);
              if (finiteEnd != null && currentPlayerTime() === finiteEnd) {
                await awaitPresentation(send(player.seekDeltaJson(0)));
              }
            } else if (prepared !== null) {
              const playback = JSON.parse(player.preparedPlaybackStateJson(performance.now()));
              if (playback.completed && playback.end > 0) {
                await awaitPresentation(send(player.seekDeltaJson(0)));
              }
            }
            if (prepared !== null) {
              const mutationStartedAtEpochMs = hostEpochMs();
              player.setPreparedPlaying(true);
              observePreparedWaiting("resume", mutationStartedAtEpochMs);
            }
            else player.resume();
            const acceptedEpochMs = performance.timeOrigin + performance.now();
            if (prepared !== null) {
              const publication = drainAndSendDelta();
              presentationReceipt = await settlePreparedControlPresentation(
                publication, player.preparedTime(),
              );
              commandTiming = {
                acceptedEpochMs,
                presentationSettledEpochMs: performance.timeOrigin + performance.now(),
              };
            } else {
              const evidence = captureCommandPresentation(drainAndSendDelta());
              if (evidence !== null) {
                commandPublication = evidence.identity;
                if (evidence.receipt !== null) {
                  presentationReceipt = evidence.receipt;
                  commandTiming = { acceptedEpochMs, presentationSettledEpochMs: evidence.settledEpochMs };
                } else commandTiming = { acceptedEpochMs };
              } else commandTiming = { acceptedEpochMs };
            }
            if (continuationActive) observeContinuationWake(performance.now(), true);
            else if (!hasAudio) observeExecutionWake(performance.now(), true);
            break;
          }
          case "seek":
          case "seek_section":
          case "restart_playback": {
            latestTick = null;
            // Static waits can advance the Rust clock without a new frame.
            // Select relative cues from that same observed playhead before pause.
            const sectionTime = message.type === "seek_section"
              ? (prepared !== null
                ? player.preparedPlaybackTimeAt(performance.now())
                : pacing === SEMANTIC_PACING_REALTIME
                  ? player.playbackTimeAt(performance.now()) : player.time()) : null;
            if (message.type === "seek_section" && prepared !== null) {
              const navigation = JSON.parse(player.sectionStateJson(sectionTime));
              noTargetSectionQuery = navigation[message.previous ? "previous" : "next"] == null;
            }
            const playing = (hasAudio || hasVideo) && currentPlayerPlaying();
            if (hasAudio || hasVideo) {
              if (prepared !== null) {
                const mutationStartedAtEpochMs = hostEpochMs();
                player.pausePreparedAt(performance.now());
                observePreparedWaiting("pause-before-seek", mutationStartedAtEpochMs);
              }
              else player.pause();
            }
            const seekStartedAtEpochMs = prepared === null ? null : hostEpochMs();
            const delta = message.type === "seek_section"
              ? player.seekSectionDeltaJson(message.previous, sectionTime)
              : player.seekDeltaJson(message.type === "restart_playback" ? 0 : message.time);
            if (prepared !== null) observePreparedWaiting("seek", seekStartedAtEpochMs);
            const acceptedEpochMs = performance.timeOrigin + performance.now();
            sendVideoDemands();
            const publication = send(delta, null, false, true);
            const evidence = prepared === null ? captureCommandPresentation(publication) : null;
            if (evidence !== null) commandPublication = evidence.identity;
            commandTiming = { acceptedEpochMs };
            if (prepared !== null) {
              const selectedTime = player.preparedTime();
              presentationReceipt = await settlePreparedControlPresentation(publication, selectedTime, "seek");
              commandTiming = {
                acceptedEpochMs,
                presentationSettledEpochMs: performance.timeOrigin + performance.now(),
              };
              if (playing) {
                const mutationStartedAtEpochMs = hostEpochMs();
                player.setPreparedPlaying(true);
                observePreparedWaiting("resume-after-seek", mutationStartedAtEpochMs);
              }
            } else if (hasAudio || hasVideo) {
              const presented = await awaitPresentation(publication);
              if (presented !== null && (publication !== null || evidence !== null)) {
                presentationReceipt = publication !== null
                  ? { session: presented.session, sequence: presented.sequence,
                    time: presented.time, unchanged: false }
                  : { ...evidence.identity, unchanged: true };
                commandTiming = {
                  acceptedEpochMs,
                  presentationSettledEpochMs: performance.timeOrigin + performance.now(),
                };
              }
              if (playing) player.resume();
            } else {
              if (evidence !== null && evidence.receipt !== null) {
                presentationReceipt = evidence.receipt;
                commandTiming = { acceptedEpochMs,
                  presentationSettledEpochMs: evidence.settledEpochMs };
              }
              observeExecutionWake(performance.now());
            }
            break;
          }
        }
      }

      async function applySceneControl(action) {
        switch (action) {
          case "toggle_playback":
            return applyPlaybackControl({ type: player.isPlaying() ? "pause" : "resume" });
          case "restart":
            return applyPlaybackControl({ type: "restart_playback" });
          case "previous_section":
          case "next_section":
            return applyPlaybackControl({ type: "seek_section", previous: action === "previous_section" });
          case "toggle_audio_muted":
            // Gain belongs to the viewer's output and is applied on acknowledgement.
            return;
          default:
            throw new Error(`unsupported scene playback action ${action}`);
        }
      }

      try {
        if (player?.finiteExportActive?.() && !FINITE_EXPORT_CONTROLS.has(message.type) && message.type !== "debug_frame") {
          throw new Error("finite export owns paused execution until capture completes");
        }
        switch (message.type) {
          case "begin_finite_export":
            latestTick = null;
            finiteExport = JSON.parse(player.beginFiniteExportJson(JSON.stringify(message.frameOptions)));
            observeExecutionWake(performance.now(), true);
            break;
          case "sample_finite_export": {
            latestTick = null;
            finiteExport = JSON.parse(player.finiteExportStatusJson());
            let publication = null;
            if (finiteExport.kind === "needs_sample") {
              if (prepared !== null) {
                const before = player.preparedTime();
                finiteExport = JSON.parse(player.observeFiniteExportJson());
                if (finiteExport.observation.published_time !== before) {
                  publication = drainAndSendDelta();
                  if (publication === null) throw new Error("history export lost its selected publication");
                }
              } else {
                // A held terminal frame retains the exact completed epoch.
                if (finiteExport.target_time !== player.time()) {
                  await advanceToAuthoredTime(finiteExport.target_time);
                }
                finiteExport = JSON.parse(player.observeFiniteExportJson());
              }
            }
            presentationReceipt = await awaitPresentation(publication);
            if (prepared !== null && finiteExport.kind === "sample" &&
                presentationReceipt?.time !== finiteExport.observation.published_time) {
              throw new Error("history export requires the exact displayed sample");
            }
            break;
          }
          case "acknowledge_finite_export":
            finiteExport = JSON.parse(player.acknowledgeFiniteExportJson(JSON.stringify(message.observation)));
            break;
          case "finite_export_audio":
            audioBlock = player.mixFiniteExportAudioBlock(BigInt(message.firstFrame), message.frameCount);
            break;
          case "cancel_finite_export":
            player.cancelFiniteExport();
            observeExecutionWake(performance.now(), true);
            break;
          case "pause":
          case "resume":
          case "seek":
          case "seek_section":
          case "restart_playback":
            await applyPlaybackControl(message);
            break;
          case "set_loop_duration":
            if (prepared !== null) player.setPreparedLoopDuration(message.loopDurationSeconds);
            else player.setLoopDuration(message.loopDurationSeconds);
            if (prepared !== null) observePreparedWaiting("loop-policy");
            observeExecutionWake(performance.now());
            break;
          case "scene_control": {
            const action = player.takeSceneControl(BigInt(message.sequence));
            sceneControlApplied = action != null && message.cancel !== true;
            if (sceneControlApplied) {
              sceneControlAction = action;
              await applySceneControl(action);
            }
            break;
          }
          case "undo_translation_drag": {
            latestTick = null;
            if (player.undoTranslationDrag()) {
              const publication = drainAndSendDelta();
              await awaitPresentation(publication);
            }
            observeExecutionWake(performance.now());
            break;
          }
          case "advance_to": {
            if (callbackFault !== null) throw callbackFault;
            sampleTiming = createSampleTiming(message.collectTimings);
            if (currentPlayerPlaying()) {
              throw new Error(
                "pause semantic execution before forward authored-time advancement",
              );
            }
            latestTick = null;
            const probe = message.stopAtSourceCompletion === true
              ? JSON.parse(player.finiteSourceProbeJson(message.time)) : null;
            const targetTime = probe === null ? message.time : probe.targetTime;
            if (probe !== null) sourceCompleted = probe.sourceCompleted === true;
            const sampleStartedAtMs = sampleTiming === null ? 0 : performance.now();
            const advanced = await advanceToAuthoredTime(
              targetTime,
              message.observeRenderer === true,
              sampleTiming,
            );
            const observation = advanced?.rendererObservation?.observation ??
              Promise.resolve(null);
            const presentationStartedAtMs = sampleTiming === null ? 0 : performance.now();
            [, rendererObservation] = await Promise.all([
              awaitPresentation(advanced?.publication ?? null),
              observation,
            ]);
            if (sampleTiming !== null) {
              sampleTiming.presentationWaitMs += performance.now() - presentationStartedAtMs;
              sampleTiming.endpointMs = performance.now() - sampleStartedAtMs;
            }
            observeExecutionWake(performance.now());
            break;
          }
          case "debug_frame":
            debugFrame = JSON.parse(player === null
              ? context.liveDebugFrameJson()
              : player.debugFrameJson());
            break;
          case "sample_to_authored_time": {
            if (callbackFault !== null) throw callbackFault;
            sampleTiming = createSampleTiming(message.collectTimings);
            latestTick = null;
            const sampleStartedAtMs = sampleTiming === null ? 0 : performance.now();
            sourceCompleted = await sampleContinuationToAuthoredTime(
              message.time, message.stopAtSourceCompletion === true, sampleTiming,
            ) === true;
            if (sampleTiming !== null) {
              sampleTiming.endpointMs = performance.now() - sampleStartedAtMs;
            }
            break;
          }
          case "native_state_input":
          case "native_event":
          case "browser_pointer_input":
          case "inspection_scroll":
          case "spatial_inspection":
          case "pointer_fill_selection":
          case "browser_pointer_view": {
            const previousSceneControl = message.type === "browser_pointer_input"
              ? player?.pendingSceneControlJson?.() : null;
            pointerInputAccepted = applyNativeInput(message);
            if (player === null) break;
            if (message.type === "browser_pointer_input" && pointerInputAccepted === true) {
              const pending = player.pendingSceneControlJson?.();
              if (pending != null && pending !== previousSceneControl) {
                const request = JSON.parse(pending);
                if (hasAudio && request.action === "toggle_playback" && !player.isPlaying()) {
                  // This is the only action that crosses an asynchronous device
                  // unlock. Rust retains its one sequence/publication receipt.
                  sceneControl = request;
                } else {
                  const action = player.takeSceneControl(BigInt(request.sequence));
                  sceneControlApplied = action != null;
                  if (sceneControlApplied) {
                    sceneControlAction = action;
                    await applySceneControl(action);
                    await awaitPresentation(null);
                  }
                }
              }
            }
            const publication = drainAndSendDelta();
            // Unavailable mappings cannot be presented. Acknowledging their
            // registration authorizes no input and must not block the reveal
            // command behind an impossible surface-presentation barrier.
            if ((message.type === "browser_pointer_view" &&
                 message.view.width > 0 && message.view.height > 0) ||
                (message.type === "pointer_fill_selection" && message.viewerDefault === true)) {
              await awaitPresentation(publication);
            } else if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES &&
                       player.interactionsActive() && publication !== null) {
              await awaitPresentation(publication);
            }
            // Source input retains its segment wake and viewer play intent,
            // including pure-wait deadlines and independent paused interactions.
            if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES) observeExternalInteractionWake();
            else if (continuationActive) observeContinuationWake(performance.now());
            else observeExecutionWake(performance.now());
            break;
          }
          default: throw new Error(`unsupported semantic execution command ${message.type}`);
        }
        if (stopped) break;
        if (prepared !== null && !FINITE_EXPORT_CONTROLS.has(message.type)) prepared.wakeSource();
        if (hasAudio && (TRANSPORT_CONTROLS.has(message.type) ||
            (sceneControlApplied && sceneControlAction !== "toggle_audio_muted"))) {
          // A control changes both outputs at one accepted Rust clock sample.
          // Presentation precedes the new device anchor; no device clock drives
          // the runtime and no frontend cursor is retained.
          await awaitPresentation(null);
          const sampledAt = performance.now();
          if (prepared === null) {
            await publishCallbackPhase(player.tickCallbackPhaseJson(sampledAt));
          }
          observeExecutionWake(sampledAt, true);
          audioAnchor = JSON.parse(prepared !== null && typeof player.audioAnchorJsonAt === "function"
            ? player.audioAnchorJsonAt(sampledAt, performance.timeOrigin + sampledAt)
            : player.audioAnchorJson(performance.timeOrigin + sampledAt));
          lastAudioAuthorizedUntil = Number.isFinite(audioAnchor.authorizedUntil)
            ? audioAnchor.authorizedUntil : null;
          lastAudioBuffering = typeof audioAnchor.buffering === "boolean" ? audioAnchor.buffering : null;
        }
        const observedState = state(message.type);
        if (noTargetSectionQuery && prepared !== null) {
          // This was a logical no-op at the Rust-observed clock time. Keep its
          // unchanged presentation receipt at the reader frame while reporting
          // the current Rust playhead so controls do not jump backward to that
          // older frame for one state update.
          observedState.time = player.preparedPlaybackTimeAt(performance.now());
          observedState.sectionState = JSON.parse(player.sectionStateJson(observedState.time));
        }
        post({
          requestId: message.requestId,
          ...observedState,
          ...(rendererObservation === null ? {} : { rendererObservation }),
          ...(debugFrame === undefined ? {} : { debugFrame }),
          ...(sourceCompleted === undefined ? {} : { sourceCompleted }),
          ...(sampleTiming === null ? {} : { sampleTiming }),
          ...(commandTiming === null ? {} : { commandTiming: {
            ...commandTiming,
            ...(queueTiming === null ? {} : queueTiming),
          } }),
          ...(audioAnchor === undefined ? {} : { audioAnchor }),
          ...(commandPublication === null ? {} : { commandPublication }),
          ...(presentationReceipt === null ? {} : { presentationReceipt }),
          ...(finiteExport === undefined ? {} : { finiteExport }),
          ...(audioBlock === undefined ? {} : { audioBlock }),
          ...(sceneControl === undefined ? {} : { sceneControl }),
          ...(sceneControlApplied === undefined ? {} : { sceneControlApplied }),
          ...(sceneControlAction === undefined ? {} : { sceneControlAction }),
          ...(message.type === "browser_pointer_input" ? { pointerInputAccepted } : {}),
          ...(message.type === "inspection_scroll" ? { inspectionScrollChanged: pointerInputAccepted ?? null } : {}),
        }, audioBlock === undefined ? [] : [audioBlock.buffer]);
      } catch (error) {
        if ((prepared !== null && error === failedPreparedPublication) ||
            (message.type === "sample_to_authored_time" && continuation !== null)) {
          terminateProgression(error, message.requestId);
        } else {
          fail(error, message.requestId);
        }
      }
      }
      if (!controls.length && latestTick !== null && writable()) {
        latestTick = null;
        // An opaque callback failure/interruption is terminal in the retained
        // session. Do not emit repeated errors or retry its externally visible
        // side effects while this player is retained for recovery.
        if (callbackFault === null && !player?.finiteExportActive?.()) {
          try {
            if (prepared !== null) {
              // The render timestamp is a wake opportunity only. The prepared
              // reader maps this producing context's monotonic clock in Rust.
              if (preparedClockAdmitted) {
                const wasBuffering = player.preparedBuffering();
                const wasVideoBuffering = hasVideo && player.videoBuffering();
                const sampledAt = testOnlyTickTimestamp === null ? performance.now() : testOnlyTickTimestamp();
                const mutationStartedAtEpochMs = hostEpochMs();
                const delta = player.tickDeltaTransportJson(sampledAt);
                observePreparedWaiting("tick", mutationStartedAtEpochMs);
                sendVideoDemands();
                const videoReady = wasVideoBuffering && !player.videoBuffering();
                const wake = videoReady ? null : readExecutionWake(performance.now());
                // A held publication may remain visible until a timer or new
                // input wakes the renderer. Publish that picture sharply.
                const resetMotion = wake?.cadence !== "animation_frame" &&
                  (delta != null || executionWakeCadence === "animation_frame");
                const publication = send(delta, null, true, resetMotion);
                if (videoReady) {
                  await awaitPresentation(publication);
                  const presentedAt = performance.now();
                  player.acknowledgeVideoPresentation(presentedAt);
                  publishBoundedAudioState(presentedAt);
                } else if (hasAudio && wasBuffering !== player.preparedBuffering()) {
                  publishBoundedAudioState(sampledAt);
                }
                if (wake === null) observeExecutionWake(performance.now());
                else emitExecutionWake(wake.cadence, wake.timerAfterMilliseconds);
                prepared.wakeSource();
                requestSourceHandoff();
              }
            } else if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES && player !== null) {
              if (player.interactionsActive()) {
                const publication = send(
                  player.advanceInteractionsDeltaJson(advanceExternalInteractionClock(performance.now())),
                );
                if (publication !== null) await awaitPresentation(publication);
              } else {
                externalInteractionWallTime = null;
                externalInteractionTickTime = null;
              }
              observeExternalInteractionWake();
            } else if (continuationActive) {
              // A render-worker timestamp may use a different time origin.
              // Its tick is only a wake opportunity; Rust progression stays
              // anchored to this authoring worker's monotonic clock.
              if (player.isPlaying()) await driveContinuation(performance.now());
              else {
                send(player.advanceInteractionsDeltaJson(performance.now()));
                observeContinuationWake(performance.now());
              }
            } else if (player !== null) {
              // Renderer timestamps may use another worker's time origin. They
              // admit one drive only; the player samples this engine context's
              // monotonic clock for authored-time conversion and wake projection.
              // Qualification may supply deterministic worker tick timestamps
              // without replacing the worker's global clock or its scheduler.
              const wasPlaying = currentPlayerPlaying();
              const sampledAt = testOnlyTickTimestamp === null ? performance.now() : testOnlyTickTimestamp();
              const wasVideoBuffering = hasVideo && player.videoBuffering();
              const phase = player.tickCallbackPhaseJson(sampledAt);
              sendVideoDemands();
              const { publication } = await publishCallbackPhase(phase);
              if (wasVideoBuffering && !player.videoBuffering()) {
                await awaitPresentation(publication);
                const presentedAt = performance.now();
                player.acknowledgeVideoPresentation(presentedAt);
                publishBoundedAudioState(presentedAt);
              } else if (hasVideo && player.videoBuffering()) {
                publishBoundedAudioState(sampledAt);
              }
              if (hasAudio && wasPlaying && !currentPlayerPlaying()) {
                post({ type: "audio_state", audioAnchor: JSON.parse(player.audioAnchorJson(performance.timeOrigin + sampledAt)) });
              }
              observeExecutionWake(performance.now());
            }
          } catch (error) {
            // Session progression errors are terminal for opaque callbacks too:
            // retrying the same tick could repeat externally visible Python work.
            terminateProgression(error);
          }
        }
      }
    } catch (error) {
      if (!stopped && !receiverFailed) terminateProgression(error);
    } finally {
      draining = false;
      if (!stopped && !receiverFailed && ((controls.length && writable()) || (latestTick !== null && writable()) ||
          (pendingPointerInvalidation !== null && player !== null && writable()))) {
        void drain();
      }
    }
  }
  function terminateProgression(error, requestId = null) {
    if (stopped) return;
    if (notePreparedTrap(error)) { stop(); return; }
    if (receiverFailed && prepared !== null) return;
    callbackFault = error instanceof Error ? error : new Error(String(error));
    fail(callbackFault, requestId);
    try {
      continuation?.onError(continuationGeneration, callbackFault);
    } finally {
      stop();
    }
  }
  function stop({ retireSource = false, preservePreparedPlayer = false } = {}) {
    // Halt progression immediately, while retaining a rejected consuming exit
    // for an explicit retry. Final release happens only after ownership settles.
    if (stopped && player === null && transport === null) return;
    stopped = true;
    if (transport !== null) emitExecutionWake("idle", null, true);
    if (prepared === null && player !== null) {
      player.cancelSceneControl?.();
      if (pendingPhaseJson !== null) {
        const interruption = new Error("canonical callback phase interrupted by endpoint stop");
        if (typeof player.interruptCallbackPhaseJson === "function") {
          player.interruptCallbackPhaseJson(pendingPhaseJson);
        } else {
          player.failCallbackPhaseJson(pendingPhaseJson);
        }
        callbackFault = interruption;
        pendingPhaseJson = null;
      }
      try {
        if (continuationActive) {
          // An incomplete source is aborted, never returned as a completed
          // continuation. Its exact owner retires input before dropping it.
          context.discardExecutionPlayer(player);
        } else {
          player.clearTranslationDragUndo();
          context.returnExecutionPlayer(player);
        }
      } catch (error) {
        // Consuming WASM exits preserve a rejected capability on the real Error.
        // Keep it here for retry before releasing ports or the context registry.
        if (typeof error?.takePlayer === "function") player = error.takePlayer();
        throw error;
      }
      player = null;
    }
    // Genuine source replacement must finish its shared semantic cleanup before
    // closing either port. A rejected retirement keeps the returned player in
    // its exact context and this halted endpoint open for an explicit retry.
    // Renderer recovery calls ordinary stop() and preserves that invocation.
    if (retireSource && prepared === null) context.retireExecutionSource();
    if (hasAudio) post({ type: "audio_stopped" });
    continuation?.onCallbackReadAvailable?.(null);
    callbackGeneration += 1;
    rejectEffectPreparation(new Error("semantic execution stopped before resource preparation"));
    rejectPendingPresentation(new Error("semantic execution stopped before renderer publication"));
    rejectPendingRendererObservation(
      new Error("semantic execution stopped before renderer observation"),
    );
    if (pendingExternalContinuation !== null) {
      const { reject } = pendingExternalContinuation;
      pendingExternalContinuation = null;
      reject(new Error("semantic execution stopped before source continuation resumed"));
    }
    controls.length = 0;
    latestTick = null;
    if (prepared !== null) {
      const retiringPlayer = player;
      player = null;
      const retained = preservePreparedPlayer && !engineTrapped ? retiringPlayer : null;
      // Cancellation precedes reader disposal; a trapped WASM context is never re-entered.
      try { onStop(retained); }
      catch (error) { notePreparedTrap(error); throw error; }
      finally {
        try { if (!engineTrapped && retained === null) retiringPlayer?.stopSourcePreparation(); }
        catch (error) { notePreparedTrap(error); throw error; }
        finally {
          try { if (!engineTrapped && retained === null) retiringPlayer?.free(); }
          catch (error) { notePreparedTrap(error); throw error; }
          finally {
            transport?.close?.();
            transport = null;
            renderPort.close();
            controlPort.close();
          }
        }
      }
      return;
    }
    transport?.close?.();
    transport = null;
    renderPort.close();
    controlPort.close();
    onStop();
  }
  try {
    // Prepared ownership crosses this boundary before setup can fail. Teardown
    // notifies the source owner and must then release this same adopted handle.
    if (prepared !== null) player = prepared.player;
    if (!Number.isInteger(session) || session < 0 || session > 0xffffffff) {
      throw new Error("semantic execution session must fit u32");
    }
    if (![EXECUTION_TRANSPORT_SHARED, EXECUTION_TRANSPORT_TRANSFERABLE].includes(transportMode)) {
      throw new Error("unsupported semantic execution transport");
    }
    if (prepared === null) player = context.createExecutionPlayer(loopDurationSeconds, session);
    hasAudio = typeof player.hasAudio === "function" && player.hasAudio();
    sections = JSON.parse(player.sectionsJson());
    if ((continuation === null || sourceFinished) && prepared === null && !completedStaticSource) {
      if (typeof player.sealReplayForViewer !== "function") throw new Error("semantic execution requires viewer replay admission support");
      try { player.sealReplayForViewer(); }
      catch (error) { replayUnavailable = normalizeReplayUnavailableReason(error); }
    }
    if (continuation !== null && !sourceFinished && pacing === SEMANTIC_PACING_REALTIME && !initiallyPaused) player.resume();
    if (initiallyPaused || sourceFinished || hasAudio || replayUnavailable !== null ||
        (continuation !== null && pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES)) {
      if (prepared !== null) player.setPreparedPlaying(false);
      else player.pause();
    }
    continuation?.onCallbackReadAvailable?.(readCallbackPhase);
    if (typeof player.resourceBundleBytes !== "function") {
      throw new Error("semantic execution requires retained resource bundle support");
    }
    controlPort.addEventListener("message", ({ data: message }) => {
      if (stopped && message?.type !== "stop") return;
      try {
        if (message?.channel !== "noon.engine" || message.protocolVersion !== 1) throw new Error("invalid semantic engine protocol");
        if (message.type === "stop") { stop(); return; }
        if (!Number.isSafeInteger(message.requestId) || message.requestId < 0) throw new Error("invalid engine request ID");
        if (message.type === "state") { post({ requestId: message.requestId, ...state("state"), sceneJson: null }); return; }
        if (message.type === "feedback_targets") {
          const query = message.query;
          const displayed = lastPresentedDeltaMetadata;
          const matches = query && displayed && pendingPointerInvalidation === null &&
            samePublication(lastSentPublication, lastPresentedPublication) &&
            query.session === displayed.session && query.sequence === displayed.sequence &&
            Number.isSafeInteger(query.viewRevision) && query.viewRevision === lastPresentedPublication.pointerReceipt?.view_revision;
          const feedbackTargets = prepared !== null && player !== null && !receiverFailed && matches
            ? JSON.parse(player.feedbackTargetsJson(context, JSON.stringify(query))) : null;
          post({ requestId: message.requestId, type: "feedback_targets", feedbackTargets });
          return;
        }
        if (message.type === "metrics") {
          const preparedPlayback = prepared === null || !preparedClockAdmitted ? null : (() => {
            const observedAt = performance.now();
            const observation = JSON.parse(player.preparedPlaybackStateJson(observedAt));
            return { observation, observedTime: player.preparedPlaybackTimeAt(observedAt) };
          })();
          post({ requestId: message.requestId, type: "metrics", metrics: {
            host: { enabled: false, missedDeadlines: 0, droppedLateResults: 0 },
            ...(prepared === null ? {} : {
              ...(preparedPlayback === null ? {} : { preparedPlayback }),
              preparedRetention: JSON.parse(player.preparedRetentionMetricsJson()),
            }),
          } });
          return;
        }
        if (receiverFailed) throw new Error("prepared receiver failed; replace the receiver before further controls");
        if (!FINITE_EXPORT_CONTROLS.has(message.type) && !["pause", "resume", "seek", "seek_section", "restart_playback", "scene_control", "undo_translation_drag", "set_loop_duration", "advance_to",
          "sample_to_authored_time", "debug_frame",
          "native_state_input", "native_event", "browser_pointer_input", "browser_pointer_view", "pointer_fill_selection", "inspection_scroll", "spatial_inspection",
        ].includes(message.type)) {
          throw new Error(`unsupported semantic execution command ${message.type}`);
        }
        if (prepared !== null && !PREPARED_PLAYBACK_CONTROLS.has(message.type) && !FINITE_EXPORT_CONTROLS.has(message.type)) {
          throw new Error(`prepared playback does not support ${message.type}`);
        }
        if (player?.finiteExportActive?.() && !FINITE_EXPORT_CONTROLS.has(message.type) && message.type !== "debug_frame") {
          throw new Error("finite export owns paused execution until capture completes");
        }
        if (prepared === null && ((continuation !== null && !sourceFinished) || completedStaticSource) && FINITE_EXPORT_CONTROLS.has(message.type)) {
          throw new Error("finite export requires a completed immutable Python scene");
        }
        if (message.type === "cancel_finite_export" && player?.finiteExportActive?.()) {
          player.cancelFiniteExport();
          latestTick = null;
          for (let index = controls.length - 1; index >= 0; index -= 1) {
            const queued = controls[index];
            if (!FINITE_EXPORT_CONTROLS.has(queued.type)) continue;
            controls.splice(index, 1);
            fail(new Error("finite export cancelled"), queued.requestId);
          }
          rejectPendingPresentation(new Error("finite export cancelled before presentation"));
          observeExecutionWake(performance.now(), true);
          post({ requestId: message.requestId, ...state(message.type) });
          return;
        }
        if (replayUnavailable !== null && REPLAY_DEPENDENT_CONTROLS.has(message.type)) {
          throw new Error(`Replay unavailable: ${replayUnavailable}`);
        }
        if (((continuation !== null && !sourceFinished) || completedStaticSource) && SOURCE_CONTINUATION_PLAYBACK_CONTROLS.has(message.type)) {
          throw new Error(
            "playback controls are unavailable while a Python source continuation owns execution",
          );
        }
        if (continuation !== null && ["pause", "resume"].includes(message.type) &&
            pacing !== SEMANTIC_PACING_REALTIME) {
          throw new Error("source playback controls require realtime pacing");
        }
        if (message.type === "sample_to_authored_time") {
          if (message.stopAtSourceCompletion !== undefined &&
              typeof message.stopAtSourceCompletion !== "boolean") {
            throw new Error("stopAtSourceCompletion must be a boolean");
          }
          if (pacing !== SEMANTIC_PACING_EXTERNAL_SAMPLES || continuation === null) {
            throw new Error("authored-time sampling requires external sample continuation pacing");
          }
          if (!Number.isFinite(message.time) || message.time < 0) {
            throw new Error("external authored-time sample must be finite and non-negative");
          }
          if (lastExternalSampleTime !== null && message.time < lastExternalSampleTime) {
            throw new Error(
              `external authored-time samples must be monotonic after ${lastExternalSampleTime}`,
            );
          }
        }
        if (player === null &&
            (message.type === "native_state_input" ||
             message.type === "native_event" ||
             message.type === "browser_pointer_input" ||
             message.type === "inspection_scroll" ||
             message.type === "spatial_inspection" ||
             (message.type === "pointer_fill_selection" && message.viewerDefault !== true))) {
          throw new Error("native input requires an active Python source continuation segment");
        }
        if (message.type === "advance_to" && message.observeRenderer !== undefined &&
            typeof message.observeRenderer !== "boolean") {
          throw new Error("renderer observation flag must be boolean");
        }
        if (message.type === "advance_to" && message.stopAtSourceCompletion !== undefined &&
            typeof message.stopAtSourceCompletion !== "boolean") {
          throw new Error("stopAtSourceCompletion must be a boolean");
        }
        if (message.type === "seek_section" && typeof message.previous !== "boolean") {
          throw new Error("section navigation direction must be boolean");
        }
        if (message.type === "scene_control" &&
            (typeof message.sequence !== "string" || !/^(0|[1-9][0-9]*)$/.test(message.sequence) ||
             message.sequence.length > 20 || BigInt(message.sequence) > 0xffffffffffffffffn ||
             (message.cancel !== undefined && typeof message.cancel !== "boolean"))) {
          throw new Error("scene playback completion requires an exact input sequence and boolean cancellation");
        }
        if (controls.length >= MAX_PENDING_SEMANTIC_CONTROLS) {
          throw new Error("semantic control queue is full; wait for pending commands before retrying");
        }
        if (TRANSPORT_CONTROLS.has(message.type) || message.type === "set_loop_duration" ||
            message.type === "begin_finite_export" || message.type === "advance_to") {
          player?.cancelSceneControl?.();
        }
        controlEnqueueEpochMs.set(message, performance.timeOrigin + performance.now());
        controls.push(message);
        if (message.type === "sample_to_authored_time") lastExternalSampleTime = message.time;
        void drain();
      } catch (error) { fail(error, message?.requestId ?? null); }
    });
    renderPort.addEventListener("message", ({ data: message }) => {
      if (stopped) return;
      if (message?.type === "tick") {
        if (!Number.isFinite(message.timestamp)) { fail(new Error("invalid render timestamp")); return; }
        // Replay admission cannot suppress an input effect's Rust-owned wake.
        // A paused authored clock still permits transient interaction animation.
        if (pacing === SEMANTIC_PACING_REALTIME && executionWakeCadence !== "idle") {
          latestTick = message.timestamp;
          void drain();
        } else if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES &&
                   player !== null && executionWakeCadence === "animation_frame" &&
                   player.interactionsActive()) {
          latestTick = message.timestamp;
          void drain();
        }
      } else if (message?.type === "video_window" && hasVideo) {
        try {
          if (!player.setVideoWindow?.(message.clip, message.start, message.end)) return;
          if (player.videoBuffering?.()) {
            latestTick = performance.now();
            void drain();
          } else if ((preparedClockAdmitted || (prepared === null && lastPresentedPublication !== null)) &&
                     currentPlayerPlaying()) {
            publishBoundedAudioState();
          }
        } catch (error) { terminateProgression(error); }
      } else if (message?.type === "transport_writable") {
        if (transportMode === EXECUTION_TRANSPORT_SHARED && transport?.flush() > 0) {
          renderPort.postMessage({ type: "shared_delta" });
        }
        void drain();
      }
      else if (message?.type === "execution_presented") notePresentedPublication(message);
      else if (message?.type === "pointer_presentation_invalidated") {
        if (message.receipt?.session !== session) return;
        // Main retires the observed receipt immediately. Rust cancellation is
        // ordered through the existing drain/callback barrier before more input.
        post({ type: "pointer_presentation_invalidated", receipt: message.receipt });
        if (!Number.isSafeInteger(message.receipt.presentation) || message.receipt.presentation <= 0) {
          fail(new Error("invalid pointer presentation invalidation")); return;
        }
        if (lastPresentedPublication?.pointerReceipt?.presentation === message.receipt.presentation) {
          lastPresentedPublication = { ...lastPresentedPublication, pointerReceipt: null };
        }
        // Until cleanup runs, Rust still owns the first acknowledged receipt.
        // A newer repaint may itself disappear while transport is backpressured;
        // cancel that original contact, not a receipt Rust has never accepted.
        pendingPointerInvalidation ??= message.receipt;
        pendingPointerPresentation = null;
        void drain();
      }
      else if (message?.type === "effect_programs_prepared") {
        const pending = pendingEffectPreparation;
        if (!pending || message.session !== session || message.requestId !== pending.id) return;
        if (message.error != null) pending.reject(new Error(String(message.error)));
        else pending.resolve();
      }
      else if (message?.type === "renderer_observation") noteRendererObservation(message);
      else if (message?.type === "render_error") {
        const error = new Error(message.message);
        rejectPendingRendererObservation(error);
        rejectEffectPreparation(error);
        if (prepared !== null) {
          // A failed renderer cannot consume further publications. Retain the
          // exact reader/source cursor for receiver replacement, never replay C.
          try {
            if (!receiverFailed && preparedClockAdmitted && player.preparedPlaying()) {
              // A sleeping static wait can have observed elapsed time beyond
              // its last evaluated frame. Commit it through Rust before resetting
              // the wake epoch, preserving intent without publishing to a lost GPU.
              const mutationStartedAtEpochMs = hostEpochMs();
              player.pausePreparedAt(performance.now());
              player.setPreparedPlaying(true);
              observePreparedWaiting("recovery", mutationStartedAtEpochMs);
            }
          } catch (error) { terminateProgression(error); return; }
          receiverFailed = true;
          preparedClockAdmitted = false;
          latestTick = null;
          controls.length = 0;
          emitExecutionWake("idle", null, true);
          rejectPendingPresentation(error);
          fail(error);
        } else if (continuation !== null) {
          terminateProgression(error);
        } else {
          rejectPendingPresentation(error);
          fail(error);
        }
      }
    });
    const resources = Uint8Array.from(player.resourceBundleBytes());
    if (resources.byteLength === 0) {
      throw new Error("semantic execution emitted an empty retained resource bundle");
    }
    if (hasVideo) renderPort.postMessage({ type: "video_assets", assets: videoAssets });
    renderPort.postMessage({ type: "retained_resources", bytes: resources }, [resources.buffer]);
    // A shared mailbox may already contain its initial snapshot when setup is
    // received. Install resources before exposing that mailbox to the renderer.
    if (transportMode === EXECUTION_TRANSPORT_SHARED) {
      const mailbox = createSharedExecutionMailbox(request.sharedSlotCapacity ?? DEFAULT_SHARED_SLOT_CAPACITY);
      transport = new SharedExecutionDeltaWriter(mailbox);
      renderPort.postMessage({ type: "transport_setup", mode: transportMode, mailbox });
    } else transport = new TransferableExecutionDeltaSender(renderPort, { maxInFlight: 2, onWritable: drain });
    if (request.initialPointerView !== undefined) {
      applyNativeInput({ type: "browser_pointer_view", view: request.initialPointerView });
    }
    if (prepared !== null || (sourceFinished && !completedStaticSource)) send(player.initialDeltaJson());
    else await publishCallbackPhase(player.initialCallbackPhaseJson(), { initial: true });
    sendVideoDemands();
    controlPort.start();
    renderPort.start();
    continuationActive = continuation !== null && !sourceFinished;
    if (continuationActive) {
      if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES) emitExecutionWake("idle", null, true);
      else observeContinuationWake(performance.now(), true);
    } else {
      observeExecutionWake(performance.now(), true);
    }
    const audioResources = hasAudio ? Uint8Array.from(player.audioResourceBundleBytes()) : null;
    post({ ...state("ready"), transportMode,
      finiteSourceDuration: continuation === null && prepared === null && !completedStaticSource ? player.freshFiniteSourceDuration() ?? null : null,
      ...(audioResources === null ? {} : { audioResources }),
    }, audioResources === null ? [] : [audioResources.buffer]);
  } catch (error) {
    notePreparedTrap(error);
    stop({ preservePreparedPlayer: prepared?.retainOnSetupFailure === true });
    throw error;
  }
  return {
    stop,
    detachPreparedReceiver() {
      if (prepared === null || engineTrapped || player === null || transport === null) {
        throw new Error("prepared receiver has no retained player to detach");
      }
      stop({ preservePreparedPlayer: true });
      return prepared;
    },
    sourceExecutionRequired() {
      // Rust released startup preparation at an actual source requirement. Play
      // its accepted introduction before the existing frontier-bound handoff.
      try {
        if (prepared !== null && preparedClockAdmitted && !stopped && !receiverFailed) {
          observeExecutionWake(performance.now(), true);
        }
        requestSourceHandoff();
      } catch (error) {
        if (notePreparedTrap(error)) stop();
        throw error;
      }
    },
    sourcePrefixDelivered() {
      if (prepared === null) throw new Error("semantic endpoint has no prepared source");
      if (stopped) throw new Error("prepared execution endpoint is stopped");
      if (receiverFailed) return;
      // History adoption alone neither selects another frame nor drains a
      // renderer delta. It may release Rust buffering/demand and wake sleepers.
      try {
        observePreparedWaiting("prefix-delivery");
        if (hasAudio && currentPlayerPlaying() && typeof player.audioAnchorJsonAt === "function") {
          publishBoundedAudioState();
        }
        if (diagnosticReady) observeExecution(state("state"));
        observeExecutionWake(performance.now());
        prepared.wakeSource();
      } catch (error) {
        if (notePreparedTrap(error)) stop();
        throw error;
      }
    },
    async prepareSourceEffects(generation, staged) {
      const preparedSource = () => prepared !== null && player === prepared.player &&
        prepared.generation === generation && !sourceHandoffRequested;
      const observedSource = () => continuation !== null && !continuationActive && player === null &&
        generation === continuation.generation;
      if (stopped || (!preparedSource() && !observedSource()) || pendingEffectPreparation !== null) {
        throw new Error("resource preparation requires the current returned source lease");
      }
      const id = nextEffectPreparation++;
      const startsSegment = staged.startsSegment === true;
      if (!Number.isSafeInteger(id)) throw new Error("effect preparation request IDs exhausted");
      const ready = new Promise((resolve, reject) => {
        pendingEffectPreparation = { id, resolve, reject };
      });
      try {
        const bytes = Uint8Array.from(context.effectPreparationResources(staged));
        renderPort.postMessage({ type: "prepare_effect_programs", session, requestId: id, bytes }, [bytes.buffer]);
        await ready;
        if (stopped || (!preparedSource() && !observedSource())) {
          throw new Error("source changed during effect preparation");
        }
        context.publishPreparedEffects(staged);
        // Prepared interpreter source owns a future semantic suffix. Its GPU
        // work is validated here, while the current reader remains the only
        // presentation authority; PrefixReader adopts the source edit later.
        if (preparedSource()) return;
        const publication = startsSegment
          ? this.startContinuation(generation)
          : send(context.drainReturnedPublicationJson());
        await awaitPresentation(publication);
      } finally {
        // Until retention, the renderer's opaque preparation lease keeps every
        // module resident. Failed/stale CPU publication releases it as well.
        renderPort.postMessage({ type: "release_effect_programs", session, requestId: id });
        if (pendingEffectPreparation?.id === id) pendingEffectPreparation = null;
      }
    },
    async publishContinuationResult(generation) {
      if (stopped || continuation === null || continuationActive || player !== null ||
          generation !== continuation.generation) {
        throw new Error("final publication requires the completed continuation lease");
      }
      // Python has finished its source stack. Publish any final authored edit
      // through the exact returned encoder without another segment or callback.
      const publication = send(context.drainReturnedPublicationJson());
      await awaitPresentation(publication);
      if (stopped) throw new Error("source completed after its endpoint stopped");
      player = context.completeSourcePlayback();
      sourceFinished = true;
      sections = JSON.parse(player.sectionsJson());
      try { player.sealReplayForViewer(); }
      catch (error) { replayUnavailable = normalizeReplayUnavailableReason(error); }
      if (defaultViewerSelection) player.enableDefaultViewerSelection();
      if (pointerView !== null) player.setBrowserPointerViewJson(JSON.stringify(pointerView));
      applyPointerInvalidation();
      if (stopped) throw new Error("source completion lost its pointer presentation");
      // A view change received while Python held the player still needs its
      // ordinary presentation. No runtime, transport or contact is reconstructed.
      const tail = drainAndSendDelta();
      observeExecutionWake(performance.now(), true);
      await awaitPresentation(tail);
      observeExecution(state("state"));
      if (pendingExternalContinuation !== null) {
        const { resolve } = pendingExternalContinuation;
        pendingExternalContinuation = null;
        resolve(null);
      }
    },
    startContinuation(generation) {
      if (continuation === null) {
        throw new Error("semantic endpoint was not attached for continuation execution");
      }
      if (stopped) throw new Error("semantic continuation endpoint is stopped");
      if (continuationActive || player !== null) {
        throw new Error("semantic continuation endpoint already owns an active segment");
      }
      if (!Number.isSafeInteger(generation) || generation !== continuation.generation) {
        throw new Error("stale semantic continuation generation");
      }
      player = context.resumeExecutionPlayer();
      if (defaultViewerSelection) player.enableDefaultViewerSelection();
      if (pointerView !== null) player.setBrowserPointerViewJson(JSON.stringify(pointerView));
      applyPointerInvalidation();
      continuationGeneration = generation;
      continuationActive = true;
      callbackFault = null;
      latestTick = null;
      const publication = drainAndSendDelta();
      if (pendingExternalContinuation !== null) {
        const { resolve } = pendingExternalContinuation;
        pendingExternalContinuation = null;
        resolve({ publication });
      }
      if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES) emitExecutionWake("idle", null, true);
      else observeContinuationWake(performance.now(), true);
      void drain();
      return publication;
    },
  };
}

function callbackObservationTarget(phase) {
  if (!Array.isArray(phase?.invocations) || phase.invocations.length === 0) {
    throw new Error("renderer observation requires a callback target");
  }
  const target = phase.invocations[0]?.target;
  if (!Number.isSafeInteger(target?.slot) || target.slot < 0 ||
      !Number.isSafeInteger(target?.generation) || target.generation < 0) {
    throw new Error("renderer observation callback target is invalid");
  }
  // Observation remains bounded to one target even when the committed phase
  // contains other callback targets. Authoring order makes the first target a
  // deterministic diagnostic selection without copying or exposing the full
  // callback object set to the renderer.
  return target;
}
