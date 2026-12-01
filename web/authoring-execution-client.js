import { attachSpatialInspectionInput } from "./spatial-inspection-input.js";
import { ExecutionWorkerClient, ExecutionTransitionCancelled } from "./execution-worker-client.js";
import { attachBrowserPointerInput, MAX_BROWSER_POINTER_SAMPLES } from "./browser-pointer-input.js";
import { DEFAULT_SHARED_SLOT_CAPACITY } from "./execution-transport.js";

export const AUTHORING_EXECUTION_SEMANTIC = "semantic";
export const SEMANTIC_PACING_REALTIME = "realtime";
export const SEMANTIC_PACING_EXTERNAL_SAMPLES = "external_samples";

const DEFAULT_LOOP_DURATION_SECONDS = 4;
const LIFECYCLE_CANCELLED_MESSAGE =
  "AuthoringExecutionClient was terminated during an asynchronous operation";
const EMPTY_HOST_METRICS = Object.freeze({
  enabled: false,
  missedDeadlines: 0,
  droppedLateResults: 0,
});

// Browser lifecycle owner for shared Python-authored execution sessions.
// Rust owns semantic and execution state; this client owns attachment, canvas
// lifecycle, controls and recovery across the real worker boundary.
export class AuthoringExecutionClient {
  #canvas;
  #player = null;
  #preparedPlayer = null;
  #mode = null;
  #preparedPlayback = false;
  #rendererBackend = "";
  #loopDurationSeconds = DEFAULT_LOOP_DURATION_SECONDS;
  #transportMode = null;
  #sharedSlotCapacity = DEFAULT_SHARED_SLOT_CAPACITY;
  #onError;
  #onRecoverableError;
  #resizeObserver = null;
  #pointerAbortController = null;
  #pointerViewRevision = 0;
  #pointerSourceSequence = 0;
  #pointerCollector = null;
  #inspectionZoom = false;
  #viewerInspection = false;
  #viewerPointerMotion = true;
  #spatialInspection = false;
  #spatialInput = null;
  #pointerViewport = null;
  #transition = null;
  #lifecycleGeneration = 0;

  constructor(canvas, { onError = null, onRecoverableError = null, inspectionZoom = false } = {}) {
    if (!(canvas instanceof HTMLCanvasElement)) {
      throw new TypeError("AuthoringExecutionClient requires an HTMLCanvasElement");
    }
    if (onError !== null && typeof onError !== "function") {
      throw new TypeError("AuthoringExecutionClient onError must be a function");
    }
    if (onRecoverableError !== null && typeof onRecoverableError !== "function") {
      throw new TypeError("AuthoringExecutionClient onRecoverableError must be a function");
    }
    if (typeof inspectionZoom !== "boolean") {
      throw new TypeError("inspectionZoom must be a boolean");
    }
    this.#inspectionZoom = inspectionZoom;
    this.#canvas = canvas;
    this.#onError = onError;
    this.#onRecoverableError = onRecoverableError;
    this.#observeCanvas();
  }

  get canvas() {
    return this.#canvas;
  }

  get mode() {
    return this.#mode;
  }

  get rendererBackend() {
    return this.#rendererBackend;
  }

  get transportMode() {
    return this.#transportMode;
  }

  async prepare(
    {
      transportMode = undefined,
      sharedSlotCapacity = DEFAULT_SHARED_SLOT_CAPACITY,
      connectRuntimeModule = undefined,
    } = {},
  ) {
    if (this.#player !== null || this.#preparedPlayer !== null || this.#transition !== null) {
      throw new Error("AuthoringExecutionClient is already started or preparing");
    }
    this.#sharedSlotCapacity = validateSharedSlotCapacity(sharedSlotCapacity);
    const options = { sharedSlotCapacity: this.#sharedSlotCapacity, connectRuntimeModule };
    if (transportMode !== undefined) {
      options.transportMode = transportMode;
    }

    const generation = this.#lifecycleGeneration;
    const player = this.#createPlayer();
    this.#preparedPlayer = player;
    try {
      const ready = await player.prepare(options);
      this.#assertLifecycleCurrent(generation);
      if (this.#preparedPlayer !== player && this.#player !== player) {
        throw new Error(LIFECYCLE_CANCELLED_MESSAGE);
      }
      this.#transportMode = ready.transportMode;
      return ready;
    } catch (error) {
      if (this.#preparedPlayer === player) {
        this.#preparedPlayer = null;
      }
      if (generation === this.#lifecycleGeneration) {
        this.#adoptPlayerCanvas(player);
      }
      if (generation !== this.#lifecycleGeneration) {
        throw new Error(LIFECYCLE_CANCELLED_MESSAGE);
      }
      throw error;
    }
  }

  async startSemanticExecution(
    descriptor,
    {
      authoringClient,
      loopDurationSeconds = DEFAULT_LOOP_DURATION_SECONDS,
      transportMode = undefined,
      sharedSlotCapacity = undefined,
      initiallyPaused = false,
      pacing = SEMANTIC_PACING_REALTIME,
    } = {},
  ) {
    if (this.#player !== null || this.#transition !== null) {
      throw new Error("AuthoringExecutionClient is already started");
    }
    const semantic = validateSemanticExecutionDescriptor(descriptor);
    validateSemanticAuthoringClient(authoringClient);
    if (typeof initiallyPaused !== "boolean") {
      throw new TypeError("initiallyPaused must be a boolean");
    }
    validateSemanticPacing(pacing);
    if (pacing === SEMANTIC_PACING_EXTERNAL_SAMPLES && semantic.continuationGeneration === null) {
      throw new Error("external sample pacing requires a source-owned semantic continuation");
    }
    this.#loopDurationSeconds = validateLoopDurationSeconds(loopDurationSeconds);
    this.#sharedSlotCapacity = this.#resolveStartupSharedSlotCapacity(sharedSlotCapacity);
    const options = {
      loopDurationSeconds: this.#loopDurationSeconds,
      sharedSlotCapacity: this.#sharedSlotCapacity,
      initiallyPaused,
      pacing,
    };
    if (transportMode !== undefined) {
      options.transportMode = transportMode;
    }
    const generation = this.#lifecycleGeneration;
    const player = this.#preparedPlayer ?? this.#createPlayer();
    const terminateCandidate = createIdempotentTerminator(player);
    try {
      let initialPointerView;
      let registeredView = null;
      if (typeof this.#canvas.getBoundingClientRect === "function" &&
          typeof globalThis.window?.addEventListener === "function") {
        // View registration can prepare native picking data. Keep that platform
        // startup work before the first snapshot and the source clock epoch.
        this.#advancePointerView();
        const rect = this.#canvas.getBoundingClientRect();
        initialPointerView = { revision: this.#pointerViewRevision, width: rect.width, height: rect.height };
        registeredView = { ...initialPointerView, left: rect.left, top: rect.top, devicePixelRatio: window.devicePixelRatio || 1 };
        this.#pointerViewport = [this.#canvas.clientWidth, this.#canvas.clientHeight, registeredView.devicePixelRatio];
      }
      const ready = await player.startSemanticExecution(semantic.contextId, authoringClient, {
        ...options,
        initialPointerView,
        callbackSessionId: semantic.callbackSessionId,
        continuationGeneration: semantic.continuationGeneration,
        preparedPlayback: semantic.preparedPlayback,
      });
      this.#assertLifecycleCurrent(generation, terminateCandidate);
      if (this.#preparedPlayer === player) {
        this.#preparedPlayer = null;
      }
      this.#player = player;
      this.#preparedPlayback = ready.engine.preparedPlayback === true;
      this.#mode = AUTHORING_EXECUTION_SEMANTIC;
      this.#rendererBackend = ready.render.backend;
      this.#transportMode = ready.transportMode;
      this.#resizeCurrentCanvas();
      await this.#attachPointerInput(registeredView);
      return ready;
    } catch (error) {
      if (this.#preparedPlayer === player) {
        this.#preparedPlayer = null;
      }
      terminateCandidate();
      if (generation === this.#lifecycleGeneration) {
        this.#adoptPlayerCanvas(player);
      }
      if (generation !== this.#lifecycleGeneration) {
        throw new Error(LIFECYCLE_CANCELLED_MESSAGE);
      }
      throw error;
    }
  }

  async reconcileSemanticExecution(
    descriptor,
    { authoringClient, loopDurationSeconds = null } = {},
  ) {
    if (this.#transition !== null) {
      await this.#transition;
    }
    this.#requireStarted();
    if (this.#preparedPlayback) {
      throw new Error("prepared playback retains its historical player after source completion; use a fresh Run to replace it");
    }
    const semantic = validateSemanticExecutionDescriptor(descriptor);
    validateSemanticAuthoringClient(authoringClient);
    const duration = validateOptionalLoopDurationSeconds(loopDurationSeconds);
    if (duration !== null) {
      this.#loopDurationSeconds = duration;
    }
    const result = await this.#runTransition(async () => {
      const ready = await this.#player.switchToSemanticExecution(semantic.contextId, authoringClient, {
        loopDurationSeconds: duration,
        callbackSessionId: semantic.callbackSessionId,
        continuationGeneration: semantic.continuationGeneration,
      });
      this.#mode = AUTHORING_EXECUTION_SEMANTIC;
      this.#preparedPlayback = ready.engine.preparedPlayback === true;
      this.#rendererBackend = ready.render.backend;
      const state = await this.#player.state();
      return {
        type: "result",
        operation: "rebuild_semantic_execution",
        incremental: false,
        rebuilt: true,
        mode: this.#mode,
        ready,
        ...state,
      };
    });
    await this.#withStablePlayer(
      () => this.#attachPointerInput(),
      { retryOnTransition: true },
    );
    return result;
  }

  async state() {
    return this.#withStablePlayer(async player => {
      const state = await player.state();
      if (typeof state.viewerPointerMotion === "boolean") this.#viewerPointerMotion = state.viewerPointerMotion;
      return state;
    });
  }

  get inspectionPresentation() {
    const viewport = this.#pointerViewport;
    if (this.#transition !== null || viewport === null ||
        viewport[0] !== this.#canvas.clientWidth || viewport[1] !== this.#canvas.clientHeight ||
        viewport[2] !== (window.devicePixelRatio || 1)) return null;
    return this.#player?.pointerPresentation ?? null;
  }

  async inspectScenePoint(query) {
    return this.#withStablePlayer(player => player.inspectScenePoint(query));
  }

  async feedbackTargets(query) {
    return this.#withStablePlayer((player) => player.feedbackTargets(query));
  }

  async metrics(options = {}) {
    const report = await this.#withStablePlayer((player) => player.metrics(options));
    return {
      ...report,
      executionMode: this.#mode,
      engineMetrics: {
        ...(report.engineMetrics ?? {}),
        host: report.engineMetrics?.host ?? EMPTY_HOST_METRICS,
      },
    };
  }

  async setLoopDurationSeconds(loopDurationSeconds) {
    const duration = validateLoopDurationSeconds(loopDurationSeconds);
    const result = await this.#withStablePlayer((player) =>
      player.setLoopDurationSeconds(duration),
    );
    this.#loopDurationSeconds = duration;
    return result;
  }

  async pause() {
    return this.#withStablePlayer((player) => player.pause());
  }

  async retireExecutionSource() {
    if (this.#transition !== null) await this.#transition;
    this.#requireStarted();
    await this.#runTransition(() => this.#player.retireExecutionSource());
    this.#preparedPlayback = false;
  }

  preparePlaybackActivation() {
    return this.#withInputPlayer(player => player.preparePlaybackActivation());
  }

  async resume(activation = null) {
    // Device activation belongs to this gesture and owner. A replacement
    // scene must receive its own explicit Play, never a retried unlock.
    return this.#withInputPlayer((player) => player.resume(activation));
  }

  async seek(timeSeconds) {
    return this.#withStablePlayer((player) => player.seek(timeSeconds));
  }

  async advanceTo(timeSeconds, options = {}) {
    return this.#withStablePlayer((player) => player.advanceTo(timeSeconds, options));
  }

  async debugFrame() {
    return this.#withStablePlayer((player) => player.debugFrame());
  }

  // Exact samples are strict by default. stopAtSourceCompletion lets bounded
  // consumers finish at an earlier source endpoint; the response reports its
  // actual time and sourceCompleted without replaying any callback.
  async sampleToAuthoredTime(timeSeconds, options = {}) {
    return this.#withStablePlayer((player) => player.sampleToAuthoredTime(timeSeconds, options));
  }

  async advanceToWithRendererObservation(timeSeconds) {
    return this.#withStablePlayer((player) => player.advanceToWithRendererObservation(timeSeconds));
  }

  async setNativeStateInput(source, value) {
    return this.#withInputPlayer((player) => player.setNativeStateInput(source, value));
  }

  async setPointerFillSelection(maxMovement) {
    return this.#withInputPlayer((player) => player.setPointerFillSelection(maxMovement));
  }

  async enableViewerInspection() {
    this.#viewerInspection = true;
    this.#inspectionZoom = true;
    this.#canvas.toggleAttribute?.("data-viewer-inspection", true);
    const state = await this.#withInputPlayer(player => player.setPointerFillSelection(null, true));
    if (typeof state.viewerPointerMotion === "boolean") this.#viewerPointerMotion = state.viewerPointerMotion;
  }

  setInspectionZoom(enabled) {
    if (typeof enabled !== "boolean") throw new TypeError("inspectionZoom must be a boolean");
    this.#inspectionZoom = enabled;
  }

  setSpatialInspection(enabled) {
    if (this.#spatialInspection === enabled) return;
    this.#spatialInspection = enabled;
    this.#canvas.toggleAttribute?.("data-spatial-inspection", enabled);
    if (!enabled) this.#spatialInput?.cancel();
  }

  resetSpatialInspection() {
    this.#spatialInput?.reset();
  }

  async emitNativeEvent(source) {
    return this.#withInputPlayer((player) => player.emitNativeEvent(source));
  }

  async restartPlayback() {
    return this.#withStablePlayer((player) => player.restartPlayback());
  }

  async seekSection(previous = false) {
    return this.#withStablePlayer((player) => player.seekSection(previous));
  }

  setAudioVolume(volume) {
    return this.#withInputPlayer((player) => player.setAudioVolume(volume));
  }

  setAudioMuted(muted) {
    return this.#withInputPlayer((player) => player.setAudioMuted(muted));
  }

  beginFiniteExport(frameOptions) {
    return this.#withInputPlayer(player => player.beginFiniteExport(frameOptions));
  }

  sampleFiniteExport() {
    return this.#withInputPlayer(player => player.sampleFiniteExport());
  }

  acknowledgeFiniteExport(observation) {
    return this.#withInputPlayer(player => player.acknowledgeFiniteExport(observation));
  }

  finiteExportAudioBlock(firstFrame, frameCount) {
    return this.#withInputPlayer(player => player.finiteExportAudioBlock(firstFrame, frameCount));
  }

  cancelFiniteExport() {
    return this.#withInputPlayer(player => player.cancelFiniteExport());
  }

  async undoTranslationDrag() {
    return this.#withStablePlayer((player) => player.undoTranslationDrag());
  }

  async restart() {
    if (this.#transition !== null) await this.#transition;
    this.#requireStarted();
    this.#retirePointerInput();
    const ready = await this.#runTransition(async () => {
      const player = this.#player;
      const mode = this.#mode;
      const generation = this.#lifecycleGeneration;
      // A replacement canvas can queue ResizeObserver delivery while its
      // renderer is still being prepared. Resume observation only when ready.
      this.#resizeObserver?.disconnect();
      try {
        const ready = await player.restart();
        this.#assertLifecycleCurrent(generation);
        this.#canvas = player.canvas;
        this.#mode = mode;
        this.#rendererBackend = ready.render.backend;
        this.#transportMode = ready.transportMode;
        this.#observeCanvas();
        return { ...ready, mode };
      } catch (error) {
        if (generation !== this.#lifecycleGeneration) {
          throw new Error(LIFECYCLE_CANCELLED_MESSAGE);
        }
        this.#canvas = player.canvas;
        throw error;
      }
    });
    await this.#withStablePlayer(
      () => this.#attachPointerInput(),
      { retryOnTransition: true },
    );
    return ready;
  }

  resize(width, height, devicePixelRatio = 1) {
    if (this.#transition !== null) return;
    this.#requireStarted();
    this.#resizeViewport(width, height, devicePixelRatio);
  }

  #resizeViewport(width, height, devicePixelRatio) {
    this.#player.resize(width, height, devicePixelRatio);
    const viewport = [width, height, devicePixelRatio];
    if (this.#pointerViewport === null || viewport.some((value, i) => value !== this.#pointerViewport[i])) {
      this.#advancePointerView();
      this.#pointerViewport = viewport;
      this.#pointerCollector?.invalidateView();
    }
  }

  terminate() {
    this.#lifecycleGeneration += 1;
    this.#resizeObserver?.disconnect();
    this.#resizeObserver = null;
    this.#retirePointerInput();
    this.#pointerViewport = null;
    const preparedPlayer = this.#preparedPlayer;
    const activePlayer = this.#player;
    preparedPlayer?.terminate();
    if (preparedPlayer !== null && this.#canvas !== preparedPlayer.canvas) {
      this.#canvas = preparedPlayer.canvas;
    }
    this.#preparedPlayer = null;
    activePlayer?.terminate();
    if (activePlayer !== null && this.#canvas !== activePlayer.canvas) {
      this.#canvas = activePlayer.canvas;
    }
    this.#player = null;
    this.#preparedPlayback = false;
    this.#mode = null;
    this.#rendererBackend = "";
    this.#transportMode = null;
  }

  #createPlayer() {
    return new ExecutionWorkerClient(this.#canvas, {
      onError: this.#onError,
      onRecoverableError: this.#onRecoverableError,
      onSourceHandoff: generation => this.#handoffPreparedSource(generation),
    });
  }

  async #handoffPreparedSource(generation) {
    const active = this.#player;
    this.#retirePointerInput();
    await this.#runTransition(async () => {
      if (this.#player !== active) throw new Error("source handoff belongs to a retired player");
      const ready = await active.handoffPreparedSource(generation);
      this.#preparedPlayback = false;
      this.#rendererBackend = ready.render.backend;
    });
    await this.#withStablePlayer(() => this.#attachPointerInput(), { retryOnTransition: true });
  }

  #resolveStartupSharedSlotCapacity(sharedSlotCapacity) {
    if (sharedSlotCapacity !== undefined) {
      return validateSharedSlotCapacity(sharedSlotCapacity);
    }
    return this.#preparedPlayer === null
      ? DEFAULT_SHARED_SLOT_CAPACITY
      : this.#sharedSlotCapacity;
  }

  async #runTransition(rebuild) {
    if (this.#transition !== null) {
      await this.#transition;
    }
    const transition = rebuild();
    this.#transition = transition;
    let completed = false;
    try {
      const result = await transition;
      completed = true;
      return result;
    } finally {
      if (this.#transition === transition) {
        if (completed) this.#retirePointerInput();
        this.#transition = null;
        // ResizeObserver may have delivered while the transition was awaiting
        // its final state query. Apply the latest layout before fresh input is
        // attached; no later resize event is guaranteed for that same size.
        if (completed) this.#resizeCurrentCanvas();
      }
    }
  }

  // Queries may retry after recovery; input must remain bound to one endpoint.
  #withInputPlayer(operation) {
    if (this.#transition !== null) {
      throw new Error("native input is unavailable during an execution transition");
    }
    this.#requireStarted();
    return operation(this.#player);
  }

  // Registration may repeat after a same-player transition. A completed playback
  // command must not be reissued into its successor source's execution ownership.
  async #withStablePlayer(operation, { retryOnTransition = false } = {}) {
    for (;;) {
      if (this.#transition !== null) {
        await this.#transition;
        continue;
      }
      this.#requireStarted();
      const player = this.#player;
      const mode = this.#mode;
      try {
        const result = await operation(player, mode);
        if (this.#player !== player || (retryOnTransition && this.#transition !== null)) {
          continue;
        }
        return result;
      } catch (error) {
        const transition = this.#transition;
        if (transition !== null) {
          await transition;
          continue;
        }
        if (this.#player !== null && this.#player !== player) {
          continue;
        }
        throw error;
      }
    }
  }

  #adoptPlayerCanvas(player) {
    if (this.#canvas === player.canvas) {
      return;
    }
    this.#canvas = player.canvas;
    this.#observeCanvas();
  }

  #observeCanvas() {
    this.#resizeObserver?.disconnect();
    if (typeof ResizeObserver !== "function") {
      this.#resizeObserver = null;
      return;
    }
    this.#resizeObserver = new ResizeObserver(() => {
      if (this.#player !== null && this.#transition === null) {
        this.#resizeCurrentCanvas();
      }
    });
    this.#resizeObserver.observe(this.#canvas);
  }

  #resizeCurrentCanvas() {
    if (this.#player === null) {
      return;
    }
    const scale = window.devicePixelRatio || 1;
    this.#resizeViewport(this.#canvas.clientWidth, this.#canvas.clientHeight, scale);
  }

  #advancePointerView() {
    if (this.#pointerViewRevision >= Number.MAX_SAFE_INTEGER) {
      throw new Error("browser pointer view revision exhausted");
    }
    this.#pointerViewRevision += 1;
  }

  #retirePointerInput() {
    this.#pointerAbortController?.abort();
    this.#pointerAbortController = null;
    this.#pointerCollector = null;
    this.#spatialInput = null;
  }

  #attachPointerInput(registeredView = null) {
    this.#retirePointerInput();
    // Headless contract tests intentionally use a minimal canvas double. Pointer
    // collection is a DOM capability, not a startup requirement.
    if (typeof this.#canvas.addEventListener !== "function" ||
        typeof this.#canvas.getBoundingClientRect !== "function" ||
        typeof globalThis.window?.addEventListener !== "function") {
      return;
    }
    const controller = new AbortController();
    this.#pointerAbortController = controller;
    const { signal } = controller;
    const canvas = this.#canvas;
    const player = this.#player;
    const generation = this.#lifecycleGeneration;
    let previousDelivery = Promise.resolve();
    let initialViewDelivery = previousDelivery;
    const report = (error) => {
      if (this.#onRecoverableError !== null) this.#onRecoverableError(error);
      else console.warn("[Noon input] pointer collection stopped; restart execution to resume input", error);
    };
    let lastInput = null;
    let inspectionInFlight = false;
    const fault = async (error, preceding = previousDelivery) => {
      if (signal.aborted) return;
      controller.abort();
      // A successful owner replacement intentionally rejects pending input.
      // Keep genuine failures visible, including a failed candidate attachment
      // that leaves the previous owner and its collector usable.
      if (error instanceof ExecutionTransitionCancelled) return;
      report(error);
      await preceding.catch(() => {});
      if (lastInput === null || this.#pointerAbortController !== controller || this.#player !== player ||
          this.#lifecycleGeneration !== generation || this.#transition !== null) return;
      try {
        await player.submitBrowserPointerInput({
          kind: "cancel", source_id: lastInput.source_id, pointer_id: lastInput.pointer_id,
          view_revision: lastInput.view_revision, surface_x: null, surface_y: null,
        });
      } catch (cancellationError) {
        if (!(cancellationError instanceof ExecutionTransitionCancelled)) report(cancellationError);
      }
    };
    const submit = input => {
      if (signal.aborted || this.#player !== player || this.#transition !== null) return;
      const lastOccurrence = Array.isArray(input) ? input.at(-1) : input;
      lastInput = lastOccurrence;
      const preceding = previousDelivery;
      const delivery = player.submitBrowserPointerInput(input);
      previousDelivery = delivery;
      void delivery.then(result => {
        if (result.pointerInputAccepted === false && this.#pointerAbortController === controller) {
          this.#pointerCollector?.retireSource(lastOccurrence.source_id);
        }
      }).catch(error => fault(error, preceding));
    };
    const current = () => this.#player === player && this.#lifecycleGeneration === generation &&
      this.#transition === null;
    canvas.toggleAttribute?.("data-spatial-inspection", this.#spatialInspection);
    canvas.toggleAttribute?.("data-viewer-inspection", this.#viewerInspection);
    this.#spatialInput = attachSpatialInspectionInput(canvas, {
      signal,
      enabled: () => current() && (this.#spatialInspection || this.#viewerInspection),
      spatial: () => this.#spatialInspection,
      beginPlanarGesture: () => this.#pointerCollector?.cancel(),
      viewRevision: () => this.#pointerViewRevision,
      presentation: () => player.pointerPresentation,
      send: input => current() && player.moveSpatialInspection(input),
      onError: error => {
        if (current() && !(error instanceof ExecutionTransitionCancelled)) report(error);
      },
    });
    this.#pointerCollector = attachBrowserPointerInput(canvas, {
      signal,
      registeredView: registeredView?.revision === this.#pointerViewRevision ? registeredView : null,
      isCurrent: current,
      collectHover: () => !this.#viewerInspection || this.#viewerPointerMotion,
      send: submit,
      sendMotionBatch: submit,
      allocateSource: () => {
        if (this.#pointerSourceSequence >= Number.MAX_SAFE_INTEGER) {
          throw new Error("browser pointer source sequence exhausted");
        }
        return ++this.#pointerSourceSequence;
      },
      viewRevision: () => this.#pointerViewRevision,
      advanceView: () => this.#advancePointerView(),
      onError: error => { void fault(error); },
      maxSamples: MAX_BROWSER_POINTER_SAMPLES,
      asynchronousWheel: true,
      onWheel: input => {
        // A DOM wheel has no associated pointer identity. Retain its own cursor
        // and the last successful render receipt, not a cached mouse position.
        // One pending request is sufficient: never queue or relabel a burst.
        if (!this.#inspectionZoom || inspectionInFlight || player.pointerPresentation === null || input.delta_pixels === 0) return;
        inspectionInFlight = true;
        const delivery = player.scrollInspectionView(input);
        previousDelivery = delivery;
        return delivery.then(result => {
          const value = result.inspectionScrollChanged;
          if (value !== null && typeof value !== "boolean") {
            throw new TypeError("invalid worker inspection acknowledgement");
          }
          return value ?? undefined;
        }).finally(() => { inspectionInFlight = false; });
      },
      onView: (revision, width, height) => {
        const preceding = previousDelivery;
        const delivery = player.setBrowserPointerView(revision, width, height);
        previousDelivery = delivery;
        initialViewDelivery = delivery;
        void delivery.catch(error => fault(error, preceding));
      },
    });
    return initialViewDelivery;
  }

  #assertLifecycleCurrent(generation, terminateCandidate = null) {
    if (generation === this.#lifecycleGeneration) {
      return;
    }
    terminateCandidate?.();
    throw new Error(LIFECYCLE_CANCELLED_MESSAGE);
  }

  #requireStarted() {
    if (this.#player === null) {
      throw new Error("AuthoringExecutionClient has not been started");
    }
  }
}

function createIdempotentTerminator(player) {
  let terminated = false;
  return () => {
    if (terminated) {
      return;
    }
    terminated = true;
    player.terminate();
  };
}

function validateLoopDurationSeconds(loopDurationSeconds) {
  if (!Number.isFinite(loopDurationSeconds) || loopDurationSeconds <= 0) {
    throw new TypeError("loop duration must be positive and finite");
  }
  return loopDurationSeconds;
}

function validateSemanticPacing(pacing) {
  if (pacing !== SEMANTIC_PACING_REALTIME && pacing !== SEMANTIC_PACING_EXTERNAL_SAMPLES) {
    throw new TypeError(`unsupported semantic execution pacing ${pacing}`);
  }
  return pacing;
}

function validateOptionalLoopDurationSeconds(loopDurationSeconds) {
  if (loopDurationSeconds === null || loopDurationSeconds === undefined) {
    return null;
  }
  return validateLoopDurationSeconds(loopDurationSeconds);
}

function validateSharedSlotCapacity(sharedSlotCapacity) {
  if (!Number.isSafeInteger(sharedSlotCapacity) || sharedSlotCapacity <= 0) {
    throw new TypeError("shared execution slot capacity must be a positive safe integer");
  }
  return sharedSlotCapacity;
}

function validateSemanticExecutionDescriptor(descriptor) {
  if (!descriptor || typeof descriptor !== "object" || Array.isArray(descriptor)) {
    throw new TypeError("semantic execution descriptor must be an object");
  }
  if (typeof descriptor.contextId !== "string" || descriptor.contextId.trim() === "") {
    throw new TypeError("semantic execution context ID must be a non-empty string");
  }
  if (descriptor.callbackSessionId !== null && descriptor.callbackSessionId !== undefined &&
      (!Number.isSafeInteger(descriptor.callbackSessionId) || descriptor.callbackSessionId < 0)) {
    throw new TypeError("semantic callback session ID must be a non-negative safe integer");
  }
  if (descriptor.continuationGeneration !== null &&
      descriptor.continuationGeneration !== undefined &&
      (!Number.isSafeInteger(descriptor.continuationGeneration) ||
       descriptor.continuationGeneration <= 0)) {
    throw new TypeError("semantic continuation generation must be a positive safe integer");
  }
  const preparedPlayback = descriptor.preparedPlayback ?? false;
  if (typeof preparedPlayback !== "boolean") {
    throw new TypeError("preparedPlayback must be a boolean");
  }
  return {
    contextId: descriptor.contextId,
    callbackSessionId: descriptor.callbackSessionId ?? null,
    continuationGeneration: descriptor.continuationGeneration ?? null,
    preparedPlayback,
  };
}

function validateSemanticAuthoringClient(authoringClient) {
  if (!authoringClient || typeof authoringClient.attachSemanticExecution !== "function") {
    throw new TypeError("semantic execution requires a Python authoring client");
  }
}
