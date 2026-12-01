import { loadEmbeddedRuntimeBuild, validateRuntimeBuildIdentity } from "./runtime-build-verifier.js";
import { parseAuthoringDiagnostic } from "./authoring-diagnostic.js";

export const AUTHORING_CHANNEL = "noon.authoring";
export const AUTHORING_PROTOCOL_VERSION = 8;
export const MAX_EXECUTION_DIAGNOSTICS = 128;
export const MAX_PREPARATION_TIMING_DIAGNOSTICS = 1024;
let nextInterpreterGeneration = 0;

export class PythonAuthoringClient {
  #worker;
  #nextRequestId = 0;
  #pending = new Map();
  #continuations = new Map();
  #readyPromise;
  #resolveReady;
  #rejectReady;
  #ready = false;
  #terminated = false;
  #staleResponses = 0;
  #interpreterGeneration = nextInterpreterGeneration++;
  #libraryTrust = "unknown";
  #executionDiagnostics = null;
  #executionPreparationTimingDiagnostics = null;

  constructor(worker = undefined) {
    const sharedBuild = worker === undefined ? loadEmbeddedRuntimeBuild() : null;
    worker ??= createAuthoringWorker(sharedBuild !== null);
    this.#worker = worker;
    this.#readyPromise = new Promise((resolve, reject) => {
      this.#resolveReady = resolve;
      this.#rejectReady = reject;
    });
    worker.addEventListener("message", (event) => this.#handleMessage(event.data));
    worker.addEventListener("error", (event) => {
      const details = [
        event.message,
        event.error?.stack,
        event.filename && `${event.filename}:${event.lineno ?? 0}:${event.colno ?? 0}`,
      ].filter(Boolean);
      this.#fail(new Error(details.join("\n") || "Python authoring worker crashed"));
    });
    if (sharedBuild !== null) {
      void sharedBuild.then(build => {
        if (this.#terminated) return;
        try {
          worker.postMessage(envelope("embedded_runtime", { build }));
        } catch (error) {
          if (error.name !== "DataCloneError") throw error;
          worker.postMessage(envelope("embedded_runtime", { build: null }));
        }
      }).catch(error => this.#fail(error));
    }
  }

  get terminated() {
    return this.#terminated;
  }

  get interpreterGeneration() { return this.#interpreterGeneration; }
  get libraryTrust() { return this.#libraryTrust; }
  get executionDiagnostics() {
    return this.#executionDiagnostics === null ? null : structuredClone({
      ...this.#executionDiagnostics, libraryTrust: this.#libraryTrust,
    });
  }

  get executionPreparationTimingDiagnostics() {
    return this.#executionPreparationTimingDiagnostics === null ? null : structuredClone({
      ...this.#executionPreparationTimingDiagnostics, libraryTrust: this.#libraryTrust,
    });
  }

  get diagnostics() {
    return Object.freeze({
      nextRequestId: this.#nextRequestId,
      pendingRequests: this.#pending.size,
      staleResponses: this.#staleResponses,
      terminated: this.#terminated,
      interpreterGeneration: this.#interpreterGeneration,
      libraryTrust: this.#libraryTrust,
    });
  }

  ready() {
    return this.#readyPromise;
  }

  async sendRuntimeModule(port) {
    // A module worker can yield during startup before its message handler exists.
    await this.ready();
    const requestId = this.#beginRequest();
    this.#worker.postMessage(envelope("runtime_module", { requestId, port }), [port]);
    return this.#resultFor(requestId);
  }

  async selectNarrationRecording(file) {
    if (!(file instanceof Blob)) throw new TypeError("Narration recording must be a Blob");
    await this.ready();
    const requestId = this.#beginRequest();
    const result = this.#resultFor(requestId);
    this.#worker.postMessage(envelope("select_narration_recording", { requestId, file }));
    return result;
  }

  async run(
    source,
    context = {},
    { onSemanticContinuation = null, preparedPlayback = false, preparationLookaheadSeconds = 1,
      diagnosticPreparationTiming = false, loopPlayback = true, videoFile = null, historyExportOptions = null, narration = null } = {},
  ) {
    if (typeof source !== "string" || source.trim() === "") {
      throw new TypeError("Python authoring source must be a non-empty string");
    }
    if (!isRecord(context)) {
      throw new TypeError("Python authoring context must be an object");
    }
    if (onSemanticContinuation !== null && typeof onSemanticContinuation !== "function") {
      throw new TypeError("onSemanticContinuation must be a function");
    }
    if (typeof preparedPlayback !== "boolean") throw new TypeError("preparedPlayback must be a boolean");
    if (typeof loopPlayback !== "boolean") throw new TypeError("loopPlayback must be a boolean");
    if (typeof diagnosticPreparationTiming !== "boolean") {
      throw new TypeError("diagnosticPreparationTiming must be a boolean");
    }
    if (diagnosticPreparationTiming && !preparedPlayback) {
      throw new Error("preparation timing diagnostics require prepared playback");
    }
    if (preparationLookaheadSeconds !== null &&
        (!Number.isFinite(preparationLookaheadSeconds) || preparationLookaheadSeconds <= 0)) {
      throw new TypeError("preparationLookaheadSeconds must be null or positive and finite");
    }
    if (preparedPlayback && onSemanticContinuation === null) {
      throw new Error("prepared playback requires a semantic continuation consumer");
    }
    if (historyExportOptions !== null && (!preparedPlayback || preparationLookaheadSeconds !== null ||
        loopPlayback || !isRecord(historyExportOptions))) {
      throw new Error("history export requires complete nonlooping source preparation");
    }
    if (videoFile !== null && !(videoFile instanceof Blob)) throw new TypeError("videoFile must be a Blob");
    if (narration !== null && !isRecord(narration)) throw new TypeError("Narration input must be a cue sheet");
    await this.ready();
    const requestId = this.#beginRequest();
    const playground = context.playground ?? {};
    const diagnosticContext = { exampleId: playground.example_id ?? null,
      selectionGeneration: playground.selection_generation ?? null,
      runGeneration: playground.run_generation ?? null };
    this.#executionDiagnostics = {
      schemaVersion: 1, interpreterGeneration: this.#interpreterGeneration, runRequestId: requestId,
      context: diagnosticContext,
      requestedProfile: preparedPlayback ? "incremental" : "observed",
      events: [], droppedEvents: 0,
    };
    this.#executionPreparationTimingDiagnostics = diagnosticPreparationTiming ? {
      schemaVersion: 1, interpreterGeneration: this.#interpreterGeneration, runRequestId: requestId,
      context: diagnosticContext, events: [], droppedEvents: 0,
    } : null;
    const result = this.#resultFor(requestId, { onSemanticContinuation, preparedPlayback });
    this.#worker.postMessage(
      envelope("run", {
        requestId,
        source,
        context,
        ...(videoFile === null ? {} : { videoFile }),
        ...(narration === null ? {} : { narration }),
        ...(preparedPlayback ? { preparedPlayback, preparationLookaheadSeconds } : {}),
        ...(preparedPlayback && !loopPlayback ? { loopPlayback } : {}),
        ...(historyExportOptions === null ? {} : { historyExportOptions }),
        ...(diagnosticPreparationTiming ? { diagnosticPreparationTiming } : {}),
      }),
    );
    return result;
  }

  async attachSemanticExecution(
    contextId,
    controlPort,
    renderPort,
    {
      transportMode,
      sharedSlotCapacity,
      loopDurationSeconds,
      session,
      callbackSessionId = null,
      continuationGeneration = null,
      initiallyPaused = false,
      pacing = "realtime",
      replaceExistingEndpoint = false,
      sourceHandoff = false,
      initialPointerView = undefined,
    },
  ) {
    validateSemanticExecutionContextId(contextId);
    if (typeof replaceExistingEndpoint !== "boolean") throw new TypeError("replaceExistingEndpoint must be a boolean");
    if (typeof sourceHandoff !== "boolean") throw new TypeError("sourceHandoff must be a boolean");
    if (!(controlPort instanceof MessagePort) || !(renderPort instanceof MessagePort)) {
      throw new TypeError("semantic execution attachment requires control and render MessagePorts");
    }
    if (transportMode !== "shared" && transportMode !== "transferable") {
      throw new TypeError(`unsupported semantic execution transport mode ${transportMode}`);
    }
    if (!Number.isSafeInteger(sharedSlotCapacity) || sharedSlotCapacity <= 0) {
      throw new TypeError("semantic execution shared slot capacity must be a positive safe integer");
    }
    if (!Number.isFinite(loopDurationSeconds) || loopDurationSeconds <= 0) {
      throw new TypeError("semantic execution loop duration must be positive and finite");
    }
    if (!Number.isSafeInteger(session) || session < 0) {
      throw new TypeError("semantic execution session must be a non-negative safe integer");
    }
    if (callbackSessionId !== null &&
        (!Number.isSafeInteger(callbackSessionId) || callbackSessionId < 0)) {
      throw new TypeError("semantic callback session must be a non-negative safe integer");
    }
    if (continuationGeneration !== null &&
        (!Number.isSafeInteger(continuationGeneration) || continuationGeneration <= 0)) {
      throw new TypeError("semantic continuation generation must be a positive safe integer");
    }
    if (typeof initiallyPaused !== "boolean") {
      throw new TypeError("initiallyPaused must be a boolean");
    }
    if (pacing !== "realtime" && pacing !== "external_samples") {
      throw new TypeError(`unsupported semantic execution pacing ${pacing}`);
    }
    if (pacing === "external_samples" && continuationGeneration === null) {
      throw new Error("external sample pacing requires a source-owned semantic continuation");
    }
    const continuation = continuationGeneration === null
      ? null
      : this.#matchingContinuation(contextId, continuationGeneration);
    const preparedPlayback = continuation?.preparedPlayback === true;
    if (preparedPlayback && replaceExistingEndpoint) {
      throw new Error("prepared receiver replacement cannot restart source continuation attachment");
    }
    if (this.#continuations.get(contextId)?.preparedPlayback &&
        continuation === null && !replaceExistingEndpoint) {
      throw new Error("prepared playback cannot reattach or replace its endpoint");
    }
    if (preparedPlayback && pacing !== "realtime") {
      throw new Error("prepared playback requires realtime pacing");
    }
    await this.ready();
    const requestId = this.#beginRequest();
    const result = this.#resultFor(requestId);
    const payload = {
      requestId,
      contextId,
      controlPort,
      renderPort,
      transportMode,
      sharedSlotCapacity,
      loopDurationSeconds,
      session,
      initiallyPaused,
      pacing,
      replaceExistingEndpoint,
      ...(sourceHandoff ? { sourceHandoff: true } : {}),
    };
    if (initialPointerView !== undefined) payload.initialPointerView = initialPointerView;
    if (callbackSessionId !== null) payload.callbackSessionId = callbackSessionId;
    if (continuationGeneration !== null) {
      payload.continuationGeneration = continuationGeneration;
      payload.continuationRunRequestId = continuation.runRequestId;
    }
    this.#worker.postMessage(
      envelope("attach_semantic_execution", payload),
      [controlPort, renderPort],
    );
    return result;
  }

  // Until an execution-client transition commits, the context token remains owned
  // by the authoring result, including when attachment or renderer preflight fails.
  // The owner may retry it without reconstructing semantic state, or retire it with
  // this explicit release. A successful transition transfers that duty to the
  // execution client.
  async releaseSemanticExecution(contextId, { cancelActiveSource = false } = {}) {
    validateSemanticExecutionContextId(contextId);
    if (typeof cancelActiveSource !== "boolean") throw new TypeError("cancelActiveSource must be a boolean");
    const continuation = this.#continuations.get(contextId);
    if (cancelActiveSource && continuation && this.#pending.has(continuation.runRequestId)) {
      try {
        await this.cancelSemanticContinuation(contextId, continuation.generation, "execution owner retired");
      } catch (error) {
        // A source result can beat cancellation on the same ordered worker port.
        // Only its terminal result permits falling through to ordinary release.
        if (this.#pending.has(continuation.runRequestId)) throw error;
      }
    }
    await this.ready();
    const requestId = this.#beginRequest();
    const result = this.#resultFor(requestId);
    this.#worker.postMessage(
      envelope("release_semantic_execution", { requestId, contextId }),
    );
    const response = await result;
    this.#continuations.delete(contextId);
    return response;
  }

  async cancelSemanticContinuation(contextId, continuationGeneration, reason) {
    validateSemanticExecutionContextId(contextId);
    if (!Number.isSafeInteger(continuationGeneration) || continuationGeneration <= 0) {
      throw new TypeError("semantic continuation generation must be a positive safe integer");
    }
    if (typeof reason !== "string" || reason.trim() === "") {
      throw new TypeError("semantic continuation cancellation requires a reason");
    }
    const continuation = this.#matchingContinuation(contextId, continuationGeneration);
    await this.ready();
    const requestId = this.#beginRequest();
    const result = this.#resultFor(requestId);
    this.#worker.postMessage(envelope("cancel_semantic_continuation", {
      requestId,
      contextId,
      continuationGeneration,
      continuationRunRequestId: continuation.runRequestId,
      reason,
    }));
    const response = await result;
    this.#continuations.delete(contextId);
    return response;
  }

  terminate() {
    if (this.#terminated) {
      return;
    }
    this.#terminated = true;
    this.#worker.terminate();
    this.#fail(new Error("Python authoring client was terminated"));
  }

  #beginRequest() {
    if (this.#terminated) {
      throw new Error("Python authoring client has been terminated");
    }
    const requestId = this.#nextRequestId;
    this.#nextRequestId += 1;
    return requestId;
  }

  #resultFor(requestId, metadata = {}) {
    return new Promise((resolve, reject) => {
      this.#pending.set(requestId, { resolve, reject, ...metadata });
    });
  }

  #handleMessage(message) {
    try {
      validateEnvelope(message);
      if (message.type === "ready") {
        if (!this.#ready && !this.#terminated) void this.#acceptReady(message);
        return;
      }

      if (message.type === "runtime_module_sent") {
        this.#settle(message.requestId, ({ resolve }) => resolve());
        return;
      }

      if (message.type === "execution_diagnostic") {
        // A completed run can still publish terminal/loop observations. Only
        // this client's latest run owns the bounded diagnostic record.
        if (!Number.isSafeInteger(message.requestId) || message.requestId < 0 || message.requestId >= this.#nextRequestId) {
          throw new Error("execution diagnostic has an unissued run identity");
        }
        // Trust belongs to the interpreter, even if a newer submitted run owns
        // the trace. An older opaque run still taints this same worker.
        if (!this.#terminated && message.libraryTrust === "tainted") this.#observeLibraryTrust("tainted");
        if (this.#terminated || message.requestId !== this.#executionDiagnostics?.runRequestId) {
          this.#staleResponses += 1;
          return;
        }
        const { event, libraryTrust } = message;
        if (!isRecord(event) || typeof event.stage !== "string" || event.stage.length > 64 ||
            JSON.stringify(event, (_, value) => typeof value === "bigint" ? String(value) : value).length > 4096) {
          throw new Error("invalid execution diagnostic event");
        }
        if (libraryTrust !== undefined) this.#observeLibraryTrust(libraryTrust);
        if (event.stage === "preparation-timing") {
          const timings = this.#executionPreparationTimingDiagnostics;
          if (timings?.runRequestId !== message.requestId) {
            this.#staleResponses += 1;
            return;
          }
          if (timings.events.length >= MAX_PREPARATION_TIMING_DIAGNOSTICS) timings.droppedEvents += 1;
          else timings.events.push({ ...structuredClone(event), sequence: timings.events.length });
          return;
        }
        const trace = this.#executionDiagnostics;
        if (trace.events.length >= MAX_EXECUTION_DIAGNOSTICS) trace.droppedEvents += 1;
        else trace.events.push({ ...structuredClone(event), sequence: trace.events.length });
        return;
      }

      if (message.type === "error") {
        const details = [
          message.message,
          message.diagnostic?.stack,
        ].filter(Boolean);
        const error = new Error(String(details.join("\n") || "Python authoring failed"));
        const diagnostic = parseAuthoringDiagnostic(message.authoringDiagnostic);
        if (diagnostic !== null) error.authoringDiagnostic = diagnostic;
        if (message.requestId === null) {
          this.#fail(error);
          return;
        }
        const pending = this.#pendingFor(message.requestId);
        if (pending === null) return;
        const registrationCompletion = pending.preparedPlayback
          ? pending.continuationRegistrationCompletion : undefined;
        if (registrationCompletion === undefined) {
          this.#settle(message.requestId, ({ reject }) => reject(error));
        } else {
          // Finish adopting the independent reader before reporting a failed
          // producer. Late startup UI must not overwrite its failure state.
          void registrationCompletion.then(() => {
            if (this.#pending.get(message.requestId) === pending) {
              this.#settle(message.requestId, ({ reject }) => reject(error));
            }
          }, () => {}); // The registration failure path owns its own rejection.
        }
        return;
      }

      if (message.type === "narration_recording_selected") {
        this.#settle(message.requestId, ({ resolve }) => resolve(message.summary));
        return;
      }

      if (message.type === "result") {
        const pending = this.#pendingFor(message.requestId);
        if (pending === null) return;
        const result = parseAuthoringResult(message.resultJson);
        const registered = pending.continuationDescriptor;
        const matchingPreparedSource = registered === undefined
          ? result.semanticExecution.continuationGeneration == null &&
            (result.semanticExecution.preparedPlayback === false ||
              (result.semanticExecution.preparedPlayback === true && result.duration === 0))
          : result.semanticExecution.preparedPlayback === true &&
            result.semanticExecution.contextId === registered.contextId &&
            result.semanticExecution.continuationGeneration === registered.continuationGeneration;
        if (pending.preparedPlayback && !matchingPreparedSource) {
          throw new Error("prepared source result does not match its registered continuation");
        }
        if (message.workerRunTiming !== undefined && message.workerRunTiming !== null) {
          result.workerRunTiming = validateWorkerRunTiming(message.workerRunTiming);
        }
        const registrationCompletion = pending.continuationRegistrationCompletion;
        if (registrationCompletion === undefined) {
          this.#settle(message.requestId, ({ resolve }) => resolve(result));
        } else {
          void registrationCompletion.then(
            () => {
              if (this.#pending.get(message.requestId) === pending) {
                this.#settle(message.requestId, ({ resolve }) => resolve(result));
              }
            },
            () => {},
          );
        }
        return;
      }

      if (message.type === "semantic_continuation_registered") {
        this.#handleSemanticContinuation(message);
        return;
      }

      if (message.type === "semantic_execution_attached") {
        this.#settle(message.requestId, ({ resolve }) => resolve(message));
        return;
      }

      if (message.type === "semantic_execution_released") {
        this.#settle(message.requestId, ({ resolve }) => resolve(message));
        return;
      }
      if (message.type === "semantic_continuation_cancelled") {
        this.#settle(message.requestId, ({ resolve }) => resolve(message));
        return;
      }

      throw new Error(`Unknown Python authoring message type: ${message.type}`);
    } catch (error) {
      this.#fail(error);
    }
  }

  #handleSemanticContinuation(message) {
    if (!Number.isSafeInteger(message.requestId) || message.requestId < 0 ||
        !Number.isSafeInteger(message.generation) || message.generation <= 0) {
      throw new Error("Python semantic continuation registration is invalid");
    }
    const pending = this.#pending.get(message.requestId);
    if (!pending || typeof pending.onSemanticContinuation !== "function") {
      throw new Error("Python source suspended without a semantic continuation consumer");
    }
    if (pending.continuationRegistered) {
      throw new Error("Python source registered more than one semantic continuation");
    }
    const semanticExecution = validateSemanticExecutionDescriptor(message.semanticExecution);
    if (semanticExecution?.continuationGeneration !== message.generation) {
      throw new Error("Python semantic continuation registration generation does not match");
    }
    if ((semanticExecution.preparedPlayback === true) !== pending.preparedPlayback) {
      throw new Error("Python semantic continuation preparation mode does not match its source run");
    }
    const registration = Object.freeze({
      semanticExecution,
      generation: message.generation,
      duration: validateSceneDuration(message.duration),
    });
    if (this.#continuations.has(semanticExecution.contextId)) {
      throw new Error("Python semantic continuation context is already registered");
    }
    pending.continuationRegistered = true;
    pending.continuationDescriptor = semanticExecution;
    this.#continuations.set(semanticExecution.contextId, {
      generation: message.generation,
      runRequestId: message.requestId,
      preparedPlayback: semanticExecution.preparedPlayback === true,
    });
    const registrationCompletion = Promise.resolve()
      .then(() => pending.onSemanticContinuation(registration));
    pending.continuationRegistrationCompletion = registrationCompletion;
    void registrationCompletion.catch((error) => {
      const failure = error instanceof Error ? error : new Error(String(error));
      if (this.#pending.get(message.requestId) === pending) {
        this.#settle(message.requestId, ({ reject }) => reject(failure));
      }
      void this.cancelSemanticContinuation(
        semanticExecution.contextId,
        message.generation,
        failure.message,
      )
        .catch((cancelError) => {
          this.#fail(cancelError instanceof Error ? cancelError : new Error(String(cancelError)));
        });
    });
  }

  #matchingContinuation(contextId, generation) {
    const continuation = this.#continuations.get(contextId);
    if (continuation?.generation !== generation) {
      throw new Error("stale semantic continuation context or generation");
    }
    return continuation;
  }

  #settle(requestId, settle) {
    const pending = this.#pendingFor(requestId);
    if (pending === null) return false;
    settle(pending);
    this.#pending.delete(requestId);
    return true;
  }

  #pendingFor(requestId) {
    if (!Number.isSafeInteger(requestId) || requestId < 0) {
      throw new Error("Python authoring response has an invalid request ID");
    }
    const pending = this.#pending.get(requestId);
    if (!pending) {
      if (requestId < this.#nextRequestId) {
        this.#staleResponses += 1;
        return null;
      }
      throw new Error(`Python authoring response has unissued request ID ${requestId}`);
    }
    return pending;
  }

  async #acceptReady(message) {
    try {
      // Structured cloning removes the worker's frozen metadata. Reuse the
      // canonical verifier to validate and freeze the received observation.
      const identity = await validateRuntimeBuildIdentity(message.buildIdentity);
      if (this.#terminated || this.#ready) return;
      if (message.libraryTrust !== undefined) this.#observeLibraryTrust(message.libraryTrust);
      this.#ready = true;
      this.#resolveReady(identity);
    } catch (error) {
      this.#fail(error);
    }
  }

  #observeLibraryTrust(trust) {
    if (!["pristine", "tainted"].includes(trust) ||
        (this.#libraryTrust === "tainted" && trust !== "tainted")) {
      throw new Error("interpreter trust cannot be restored within a worker generation");
    }
    this.#libraryTrust = trust;
  }

  #fail(error) {
    if (!this.#terminated) {
      this.#terminated = true;
      this.#worker.terminate();
    }
    if (!this.#ready) {
      this.#rejectReady(error);
    }
    for (const { reject } of this.#pending.values()) {
      reject(error);
    }
    this.#pending.clear();
    this.#continuations.clear();
  }
}

function validateWorkerRunTiming(timing) {
  if (timing === undefined || timing === null) return null;
  if (typeof timing !== "object" ||
      !Number.isFinite(timing.performanceTimeOriginMs) ||
      !Number.isFinite(timing.startedAtMs) ||
      !Number.isFinite(timing.completedAtMs) ||
      timing.startedAtMs > timing.completedAtMs) {
    throw new Error("Python authoring worker returned invalid run timing");
  }
  return Object.freeze({
    performanceTimeOriginMs: timing.performanceTimeOriginMs,
    startedAtMs: timing.startedAtMs,
    completedAtMs: timing.completedAtMs,
  });
}

export function parseAuthoringResult(resultJson) {
  if (typeof resultJson !== "string") {
    throw new Error("Python authoring result must be encoded JSON");
  }
  let result;
  try {
    result = JSON.parse(resultJson);
  } catch (error) {
    throw new Error(`Python authoring returned invalid JSON: ${error.message}`);
  }
  if (!isRecord(result)) {
    throw new Error("Python authoring result must be an object");
  }
  if (result.kind !== "semantic_scene") {
    throw new Error(`Unknown Python authoring result kind: ${result.kind}`);
  }
  const semanticExecution = validateSemanticExecutionDescriptor(result.semantic_execution);
  if (semanticExecution === null) throw new Error("Python Scene result requires a semantic execution descriptor");
  return { kind: result.kind, semanticExecution, duration: validateSceneDuration(result.duration) };
}

export function validateSemanticExecutionDescriptor(descriptor) {
  if (descriptor === null || descriptor === undefined) {
    return null;
  }
  if (!isRecord(descriptor)) {
    throw new Error("Python semantic execution descriptor must be an object");
  }
  validateSemanticExecutionContextId(descriptor.context_id);
  const callbackSessionId = descriptor.callback_session_id;
  const continuationGeneration = descriptor.continuation_generation;
  const preparedPlayback = descriptor.prepared_playback;
  if (
    callbackSessionId !== null &&
    callbackSessionId !== undefined &&
    (!Number.isSafeInteger(callbackSessionId) || callbackSessionId < 0)
  ) {
    throw new TypeError("semantic callback session ID must be a non-negative safe integer");
  }
  if (continuationGeneration !== null && continuationGeneration !== undefined &&
      (!Number.isSafeInteger(continuationGeneration) || continuationGeneration <= 0)) {
    throw new TypeError("semantic continuation generation must be a positive safe integer");
  }
  if (preparedPlayback !== undefined && typeof preparedPlayback !== "boolean") {
    throw new TypeError("semantic prepared playback mode must be a boolean");
  }
  return Object.freeze({
    contextId: descriptor.context_id,
    ...(callbackSessionId == null ? {} : { callbackSessionId }),
    ...(continuationGeneration == null ? {} : { continuationGeneration }),
    ...(preparedPlayback === undefined ? {} : { preparedPlayback }),
  });
}

function validateSemanticExecutionContextId(contextId) {
  if (typeof contextId !== "string" || contextId.trim() === "") {
    throw new TypeError("semantic execution context ID must be a non-empty string");
  }
  return contextId;
}

export function validateSceneDuration(duration) {
  if (!Number.isFinite(duration) || duration < 0) {
    throw new Error("Python Scene duration must be finite and non-negative");
  }
  return duration;
}

function createAuthoringWorker(sharedRuntime) {
  const url = new URL("./python-worker.js", import.meta.url);
  if (sharedRuntime) url.searchParams.set("runtime", "embedded");
  return new Worker(url, {
    name: "noon-python-authoring",
    type: "module",
  });
}

function envelope(type, payload = {}) {
  return {
    channel: AUTHORING_CHANNEL,
    protocolVersion: AUTHORING_PROTOCOL_VERSION,
    type,
    ...payload,
  };
}

function validateEnvelope(message) {
  if (!isRecord(message) || message.channel !== AUTHORING_CHANNEL) {
    throw new Error("Received a message from an unknown authoring channel");
  }
  if (message.protocolVersion !== AUTHORING_PROTOCOL_VERSION) {
    throw new Error(
      `Unsupported authoring protocol version ${message.protocolVersion}`,
    );
  }
}

function isRecord(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
