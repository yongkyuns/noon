import assert from "node:assert/strict";
import test from "node:test";
import { MessageChannel, MessagePort } from "node:worker_threads";
import { attachSemanticEngine, MAX_PENDING_SEMANTIC_CONTROLS } from "./semantic-engine-endpoint.js";
import { decodeTransferableExecutionDelta, SharedExecutionDeltaReader } from "./execution-transport.js";

globalThis.MessagePort = MessagePort;
const next = (port) => new Promise((resolve) => port.once("message", resolve));
const nextMatching = (port, predicate) => new Promise((resolve) => {
  const receive = (message) => {
    if (!predicate(message)) return;
    port.off("message", receive);
    resolve(message);
  };
  port.on("message", receive);
});
const turn = () => new Promise((resolve) => setImmediate(resolve));
const present = (port, publication) => {
  port.postMessage({ type: "execution_ack", session: publication.session, sequence: publication.sequence });
  port.postMessage({ type: "execution_presented", session: publication.session, sequence: publication.sequence });
};
async function attachPresented(f) {
  const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
  const endpoint = await f.attach();
  const wake = nextMatching(f.render.port2, message =>
    message.type === "execution_wake" && message.cadence !== "idle");
  present(f.render.port2, await initial);
  await wake;
  return endpoint;
}
const request = (port, type, requestId, fields = {}) => {
  const result = next(port);
  port.postMessage({ channel: "noon.engine", protocolVersion: 1, type, requestId, ...fields });
  return result;
};
function fixture(
  transportMode = "transferable",
  runRequiredCallbackPhase = null,
  continuation = null,
  requestOptions = {},
  callbackHooks = {},
) {
  const control = new MessageChannel();
  const render = new MessageChannel();
  let time = 0, playing = true, sequence = 0, returned = 0, returnedPlayer = null, stopped = 0, canUndoDrag = false;
  let created = 0, resumed = 0, discarded = 0, completedSegments = 0, drained = 0, committedPhases = 0, completedSources = 0;
  let leased = false;
  let initialSnapshots = 0, resourceBundles = 0;
  const callbackReads = [];
  const nativeInputs = [];
  const continuationDriveTimes = [];
  const authoredSampleTimes = [];
  const executionWakeTimes = [];
  const json = () => JSON.stringify({ channel: "noon.execution.retained", protocol_version: 28, session: 7, sequence: sequence++, snapshot: sequence === 1, time, objects: [] });
  const player = {
    sectionsJson: () => "[]",
    sealReplayForViewer: () => {},
    freshFiniteSourceDuration: () => null,
    finitePlaybackDuration: () => undefined,
    sectionsJson: () => "[]",
    pendingSceneControlJson: () => undefined,
    takeSceneControl: () => undefined,
    cancelSceneControl: () => {},
    initialDeltaJson: () => { initialSnapshots += 1; return json(); },
    debugFrameJson: () => JSON.stringify({ time, source: "active" }),
    initialCallbackPhaseJson: () => null,
    resourceBundleBytes: () => { resourceBundles += 1; return new Uint8Array([1]); },
    tickCallbackPhaseJson: () => null,
    advanceForwardToCallbackPhaseJson: (value) => {
      if (!Number.isFinite(value) || value < time) throw new Error("invalid forward time");
      time = value;
      return null;
    },
    drainDeltaJson: () => { drained += 1; return null; },
    drainDeltaTransportJson: () => {
      const payload = player.drainDeltaJson();
      if (payload == null) return null;
      const { channel, session, sequence, snapshot, pointer_view } = JSON.parse(payload);
      return `${JSON.stringify({ channel, session, sequence, snapshot, pointer_view })}\n${payload}`;
    },
    commitCallbackPhaseJson: () => { committedPhases += 1; },
    drainRendererObservationPublicationJson: () => {
      throw new Error("fixture did not configure a renderer observation publication");
    },
    requiredCallbackReadJson: (token, request) => {
      callbackReads.push({ token, request });
      return JSON.stringify({ kind: "scalar", value: 3 });
    },
    failCallbackPhaseJson: () => {},
    callbackTerminationJson: () => null,
    tickDeltaJson: () => null,
    interactionsActive: () => false,
    advanceInteractionsDeltaJson: () => null,
    executionWake: (wallTime) => {
      executionWakeTimes.push(wallTime);
      return {
        presentNow: false,
        cadence: playing ? "animation_frame" : "idle",
        timerAfterMilliseconds: undefined,
      };
    },
    seekDeltaJson: (value) => { if (!Number.isFinite(value)) throw new Error("invalid time"); time = value; return json(); },
    setNativeStateInputJson: (value) => { nativeInputs.push({ type: "state", value: JSON.parse(value) }); },
    emitNativeEventJson: (value) => { nativeInputs.push({ type: "event", value: JSON.parse(value) }); },
    submitBrowserPointerInputJson: (value) => {
      nativeInputs.push({ type: "pointer", value: JSON.parse(value) });
    },
    liveSegmentWake: () => ({
      presentNow: true,
      cadence: "animation_frame",
      timerAfterMilliseconds: undefined,
    }),
    driveLiveSegmentFromWallTime: (wallTime) => {
      continuationDriveTimes.push(wallTime);
      time = 1;
      return { callbackPhaseJson: null, reachedEndpoint: true };
    },
    driveLiveSegmentToAuthoredTime: (value) => {
      authoredSampleTimes.push(value);
      if (!Number.isFinite(value) || value < time) throw new Error("invalid external sample");
      time = value;
      return { callbackPhaseJson: null, reachedEndpoint: false };
    },
    completeLiveSegment: () => { completedSegments += 1; },
    setLoopDuration: () => {}, pause: () => { playing = false; }, resume: () => { playing = true; },
    time: () => time, playbackTimeAt: () => time, isPlaying: () => playing,
    get canUndoTranslationDrag() { return canUndoDrag; },
    setCanUndoTranslationDrag: (value) => { canUndoDrag = value; },
    undoTranslationDrag: () => { canUndoDrag = false; return true; },
    clearTranslationDragUndo: () => { canUndoDrag = false; },
  };
  const context = {
    createExecutionPlayer: () => { leased = true; created += 1; return player; },
    resumeExecutionPlayer: () => { leased = true; resumed += 1; return player; },
    returnExecutionPlayer: (value) => { leased = false; returned += 1; returnedPlayer = value; },
    discardExecutionPlayer: (value) => { assert.equal(value, player); leased = false; discarded += 1; },
    retireExecutionSource: () => { assert.equal(leased, false); },
    liveHandoffDuration: () => leased ? undefined : Math.max(time, 1),
    sourcePlaybackPlaying: () => { assert.equal(leased, false); return player.isPlaying(); },
    setSourcePlaybackPlaying: value => { assert.equal(leased, false); if (value) player.resume(); else player.pause(); },
    liveDebugFrameJson: () => JSON.stringify({ time, source: "returned" }),
    drainReturnedPublicationJson: () => player.drainDeltaJson(),
    completeSourcePlayback: () => { assert.equal(leased, false); leased = true; completedSources++; player.pause(); return player; },
  };
  return { control, render, player, context, stats: () => ({
    returned, returnedPlayer, stopped, nativeInputs, created, resumed, discarded, completedSegments, completedSources,
    initialSnapshots, resourceBundles, continuationDriveTimes, executionWakeTimes,
    authoredSampleTimes,
    drained, committedPhases,
    callbackReads,
  }),
    attach: (prepared = callbackHooks.prepared ?? null) => attachSemanticEngine(context, {
      controlPort: control.port1, renderPort: render.port1, session: 7,
      loopDurationSeconds: 2, transportMode, ...requestOptions,
    }, () => { stopped += 1; callbackHooks.onStop?.(); }, runRequiredCallbackPhase, continuation,
    callbackHooks.complete ?? null, callbackHooks.discard ?? null,
    callbackHooks.testOnlyTickTimestamp ?? null, prepared, callbackHooks.onExecutionDiagnostic ?? null),
    close: () => { control.port1.close(); control.port2.close(); render.port1.close(); render.port2.close(); },
  };
}

async function prepareRendererObservationFixture(f, invocations) {
  const ready = next(f.control.port2);
  const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
  const endpoint = await f.attach();
  await ready;
  const initialDelta = await initial;
  f.render.port2.postMessage({
    type: "execution_ack",
    session: initialDelta.session,
    sequence: initialDelta.sequence,
  });
  f.render.port2.postMessage({
    type: "execution_presented",
    session: initialDelta.session,
    sequence: initialDelta.sequence,
  });
  f.player.pause();
  const advanceForward = f.player.advanceForwardToCallbackPhaseJson;
  let phasePending = true;
  const phase = { token: { sequence: "1" }, time: 1, invocations };
  f.player.advanceForwardToCallbackPhaseJson = (time) => {
    advanceForward(time);
    if (!phasePending) return null;
    phasePending = false;
    return JSON.stringify(phase);
  };
  f.player.drainRendererObservationPublicationJson = (phaseJson, slot, generation) => {
    assert.deepEqual(JSON.parse(phaseJson), phase);
    assert.deepEqual({ slot, generation }, invocations[0].target);
    const delta = JSON.parse(f.player.initialDeltaJson());
    return JSON.stringify({
      delta,
      observation: {
        schema_version: 1,
        publication: { session: delta.session, sequence: delta.sequence },
        slot: { slot, generation },
        committed: {},
      },
    });
  };
  return {
    endpoint,
    begin(requestId) {
      const observationRequest = nextMatching(
        f.render.port2,
        (message) => message.type === "renderer_observation_request",
      );
      const publicationMessage = nextMatching(
        f.render.port2,
        (message) => message.type === "execution_delta" &&
          message.sequence !== initialDelta.sequence,
      );
      const advanced = nextMatching(
        f.control.port2,
        (message) => message.requestId === requestId,
      );
      f.control.port2.postMessage({
        channel: "noon.engine",
        protocolVersion: 1,
        type: "advance_to",
        requestId,
        time: 1,
        observeRenderer: true,
      });
      return { observationRequest, publicationMessage, advanced };
    },
  };
}

test("semantic producer installs mixed resources before its retained snapshot and supports controls", async () => {
  const f = fixture();
  try {
    const ready = next(f.control.port2);
    const resources = nextMatching(f.render.port2, (message) => message.type === "retained_resources");
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    const endpoint = await f.attach();
    assert.equal((await ready).type, "ready");
    const resourceBundle = await resources;
    assert.equal(resourceBundle.type, "retained_resources");
    assert.deepEqual([...resourceBundle.bytes], [1]);
    const delta = await initial;
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(delta).json).snapshot, true);
    f.render.port2.postMessage({ type: "execution_ack", session: delta.session, sequence: delta.sequence });
    assert.equal((await request(f.control.port2, "pause", 1)).playing, false);
    assert.equal((await request(f.control.port2, "resume", 2)).playing, true);
    const changed = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta",
    );
    assert.equal((await request(f.control.port2, "seek", 3, { time: 0.5 })).time, 0.5);
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(await changed).json).time, 0.5);
    assert.equal((await request(f.control.port2, "apply_patch", 4)).type, "error");
    endpoint.stop(); endpoint.stop();
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().returnedPlayer, f.player);
    assert.equal(f.stats().stopped, 1);
  } finally { f.close(); }
});

test("initially paused semantic execution presents time zero without automatic advancement", async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  let endpoint;
  try {
    let tickCalls = 0;
    f.player.tickCallbackPhaseJson = (timestamp) => {
      tickCalls += 1;
      if (f.player.isPlaying()) f.player.seekDeltaJson(timestamp / 1_000);
      return null;
    };
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    const initialWake = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_wake",
    );
    endpoint = await f.attach();
    await ready;
    const delta = await initial;
    assert.equal((await initialWake).cadence, "idle");
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(delta).json).time, 0);
    assert.equal(f.player.isPlaying(), false);
    f.render.port2.postMessage({
      type: "execution_presented",
      session: delta.session,
      sequence: delta.sequence,
    });

    f.render.port2.postMessage({ type: "tick", timestamp: 500 });
    await turn();
    await turn();
    assert.equal(f.player.time(), 0, "renderer wakes must not advance an initially paused player");
    assert.equal(tickCalls, 0, "an idle runtime ignores a stale renderer tick");

    const advanced = await request(f.control.port2, "advance_to", 79, { time: 0.25 });
    assert.equal(advanced.time, 0.25);
    assert.equal(advanced.playing, false);

    const resumedWake = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_wake" && message.cadence === "animation_frame",
    );
    assert.equal((await request(f.control.port2, "resume", 80)).playing, true);
    assert.equal((await resumedWake).cadence, "animation_frame");
    const pausedWake = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_wake" && message.cadence === "idle",
    );
    assert.equal((await request(f.control.port2, "pause", 81)).playing, false);
    assert.equal((await pausedWake).cadence, "idle");
  } finally { endpoint?.stop(); f.close(); }
});

test("playing static execution obeys Rust idle cadence instead of polling isPlaying", async () => {
  const f = fixture();
  let endpoint;
  let tickCalls = 0;
  try {
    f.player.executionWake = () => ({
      presentNow: false,
      cadence: "idle",
      timerAfterMilliseconds: undefined,
    });
    f.player.tickCallbackPhaseJson = () => { tickCalls += 1; return null; };
    const ready = next(f.control.port2);
    const wake = nextMatching(f.render.port2, (message) => message.type === "execution_wake");
    endpoint = await f.attach();
    await ready;
    assert.equal(f.player.isPlaying(), true);
    assert.deepEqual(await wake, {
      type: "execution_wake",
      cadence: "idle",
      timerAfterMilliseconds: null,
    });
    await turn();
    assert.equal(tickCalls, 0, "a clean static player receives no synthetic engine tick");
  } finally { endpoint?.stop(); f.close(); }
});

test("renderer timestamps admit generic ticks without becoming the playback clock", async () => {
  const f = fixture();
  let endpoint;
  const driven = [];
  try {
    f.player.tickCallbackPhaseJson = (wallTime) => { driven.push(wallTime); return null; };
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    const foreignRendererTime = 9_000_000_000;
    f.render.port2.postMessage({ type: "tick", timestamp: foreignRendererTime });
    await turn();
    await turn();
    assert.equal(driven.length, 1);
    assert.notEqual(driven[0], foreignRendererTime);
    const wakeTimes = f.stats().executionWakeTimes;
    assert.ok(wakeTimes.length >= 2);
    assert.ok(Math.abs(wakeTimes.at(-1) - driven[0]) < 1_000);
  } finally { endpoint?.stop(); f.close(); }
});

test("test-only worker tick clock forwards explicit interaction timestamps", async () => {
  const timestamps = [1_000, 1_200, 1_400];
  const f = fixture("transferable", null, null, {}, {
    testOnlyTickTimestamp: () => timestamps.shift(),
  });
  let endpoint;
  const driven = [];
  try {
    f.player.tickCallbackPhaseJson = (timestamp) => { driven.push(timestamp); return null; };
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    for (const [index, timestamp] of [8, 16, 24].entries()) {
      f.render.port2.postMessage({ type: "tick", timestamp });
      for (let turnCount = 0; turnCount < 20 && driven.length < index + 1; turnCount++) {
        await turn();
      }
      assert.equal(driven.length, index + 1, "each worker wake must produce exactly one explicit tick");
    }
    assert.deepEqual(driven, [1_000, 1_200, 1_400]);
    assert.deepEqual(timestamps, []);
  } finally { endpoint?.stop(); f.close(); }
});

test("semantic continuation returns one completed player before resuming and retakes it later", async () => {
  const completions = [];
  const failures = [];
  const continuation = {
    generation: 9,
    onComplete: (generation) => { completions.push(generation); },
    onError: (generation, error) => { failures.push({ generation, error }); },
  };
  const f = fixture("transferable", null, continuation);
  let endpoint;
  try {
    const wakes = [];
    f.render.port2.on("message", (message) => {
      if (message.type === "execution_wake") wakes.push(message.cadence);
    });
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    const sought = await request(f.control.port2, "seek", 81, { time: 0.75 });
    assert.equal(sought.type, "error");
    assert.match(sought.message, /Python source continuation owns execution/);
    assert.equal(f.player.isPlaying(), true);
    assert.equal(f.player.time(), 0, "rejected seek must not bypass the live segment barrier");
    const foreignWorkerTimestamp = 9_000_000_000;
    f.render.port2.postMessage({ type: "tick", timestamp: foreignWorkerTimestamp });
    await turn();
    await turn();
    assert.deepEqual(completions, [9]);
    assert.deepEqual(failures, []);
    assert.equal(f.stats().completedSegments, 1);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().returnedPlayer, f.player);
    assert.notEqual(
      f.stats().continuationDriveTimes[0],
      foreignWorkerTimestamp,
      "render ticks must not supply the authoring worker's continuation clock",
    );
    assert.deepEqual(wakes, ["idle", "animation_frame", "idle"]);
    const idleState = await request(f.control.port2, "state", 90);
    assert.equal(idleState.time, 1);
    assert.equal(idleState.playing, true, "the returned player retains source intent");
    const idlePause = await request(f.control.port2, "pause", 91);
    assert.equal(idlePause.type, "pause"); assert.equal(idlePause.playing, false);
    const idleResume = await request(f.control.port2, "resume", 92);
    assert.equal(idleResume.type, "resume"); assert.equal(idleResume.playing, true);

    endpoint.startContinuation(9);
    assert.equal(f.stats().created, 1, "only the first attachment may bootstrap transport");
    assert.equal(f.stats().resumed, 1, "later await must retake the returned player");
    assert.equal(f.stats().resourceBundles, 1);
    assert.equal(f.stats().initialSnapshots, 1);
    await turn();
    assert.equal(wakes.at(-1), "animation_frame");
    f.render.port2.postMessage({ type: "tick", timestamp: 32 });
    await turn();
    await turn();
    assert.deepEqual(completions, [9, 9]);
    assert.equal(f.stats().completedSegments, 2);
    assert.equal(f.stats().returned, 2);
    assert.equal(wakes.at(-1), "idle");
    assert.throws(() => endpoint.startContinuation(8), /stale semantic continuation generation/);
  } finally { endpoint?.stop(); f.close(); }
});

test("callback sparse reads are pinned to the pending phase and never publish it", async () => {
  let resolveCallback;
  let readPhase = null;
  const phase = {
    token: { runtime: 3, publication: { scene: 1, execution: 2, frame: 3 }, sequence: 4 },
    invocations: [{ callback_id: 9 }],
  };
  const f = fixture("transferable", () => new Promise((resolve) => { resolveCallback = resolve; }), {
    generation: 41,
    onComplete: () => {},
    onError: (_generation, error) => { throw error; },
    onCallbackReadAvailable: (read) => { readPhase = read; },
  });
  let endpoint;
  try {
    f.player.initialCallbackPhaseJson = () => JSON.stringify(phase);
    const attaching = f.attach().then((value) => { endpoint = value; return value; });
    await turn();
    assert.equal(typeof readPhase, "function", "read service is available before the initial callback runs");
    const token = JSON.stringify(phase.token);
    const result = readPhase(token, {
      request_id: 11,
      kind: "scalar_signal",
      node: { slot: 8, generation: 2 },
    });
    assert.equal(result, JSON.stringify({ kind: "scalar", value: 3 }));
    assert.deepEqual(f.stats().callbackReads, [{
      token,
      request: JSON.stringify({ kind: "scalar_signal", node: { slot: 8, generation: 2 } }),
    }]);
    assert.equal(f.stats().committedPhases, 0);
    assert.equal(f.stats().drained, 0, "a sparse read cannot drain a renderer delta");
    readPhase(token, { request_id: 12, kind: "family", node: { slot: 9, generation: 2 } });
    assert.equal(f.stats().callbackReads[1].request,
      JSON.stringify({ kind: "family", node: { slot: 9, generation: 2 } }));
    assert.equal(f.stats().committedPhases, 0, "a bulk family read cannot publish the phase");


    assert.throws(
      () => readPhase(JSON.stringify({ ...phase.token, sequence: 5 }), {
        request_id: 12, kind: "scalar_signal", node: { slot: 8, generation: 2 },
      }),
      /token is stale/,
    );
    resolveCallback(JSON.stringify({ token: phase.token, writes: [] }));
    await attaching;
    assert.equal(f.stats().committedPhases, 1);
    assert.throws(
      () => readPhase(token, {
        request_id: 13, kind: "object", node: { slot: 8, generation: 2 },
      }),
      /no pending live phase/,
    );
    endpoint.stop();
  } finally { endpoint?.stop(); f.close(); }
});

test("semantic continuation services Rust callback barriers before endpoint publication", async () => {
  const callbacks = [];
  const completions = [];
  const f = fixture("transferable", async (phase) => {
    callbacks.push(phase);
    return JSON.stringify({ token: phase.token, writes: [] });
  }, {
    generation: 17,
    onComplete: (generation) => completions.push(generation),
    onError: (_generation, error) => { throw error; },
  });
  let endpoint;
  try {
    let step = 0;
    f.player.driveLiveSegmentFromWallTime = (wallTime) => {
      f.stats().continuationDriveTimes.push(wallTime);
      if (step++ === 0) {
        return {
          callbackPhaseJson: JSON.stringify({
            token: { runtime: 3, publication: { scene: 1 }, sequence: 4 },
            invocations: [{ callback_id: 9 }],
          }),
          reachedEndpoint: false,
        };
      }
      return { callbackPhaseJson: null, reachedEndpoint: true };
    };
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    await turn();
    await turn();

    assert.equal(callbacks.length, 1);
    assert.equal(f.stats().committedPhases, 1);
    assert.equal(f.stats().completedSegments, 1);
    assert.deepEqual(completions, [17]);
    assert.equal(f.stats().drained, 2, "only ready endpoint and completion may publish");
    assert.equal(f.stats().continuationDriveTimes.length, 2);
    assert.equal(
      f.stats().continuationDriveTimes[0],
      f.stats().continuationDriveTimes[1],
      "every phase retry preserves the one captured wall timestamp",
    );
  } finally { endpoint?.stop(); f.close(); }
});

test("external sample pacing ignores render ticks and resolves after exact presentation", async () => {
  const f = fixture("transferable", null, {
    generation: 31, onComplete: () => {}, onError: (_generation, error) => { throw error; },
  }, { pacing: "external_samples" });
  let endpoint;
  try {
    f.player.drainDeltaJson = () => f.player.seekDeltaJson(f.player.time());
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack", session: initialDelta.session, sequence: initialDelta.sequence,
    });
    f.render.port2.postMessage({
      type: "execution_presented", session: initialDelta.session, sequence: initialDelta.sequence,
    });

    f.render.port2.postMessage({ type: "tick", timestamp: 100 });
    await turn();
    assert.deepEqual(f.stats().continuationDriveTimes, []);
    assert.deepEqual(f.stats().authoredSampleTimes, []);

    const publication = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== initialDelta.sequence,
    );
    const motionReset = [];
    f.render.port2.on("message", (message) => {
      if (message.type === "reset_playback_motion") motionReset.push(message.publication);
    });
    const sampled = request(f.control.port2, "sample_to_authored_time", 61, { time: 0.5 });
    const delta = await publication;
    assert.deepEqual(motionReset, [{ session: delta.session, sequence: delta.sequence }]);
    let settled = false;
    sampled.then(() => { settled = true; });
    f.render.port2.postMessage({
      type: "execution_ack", session: delta.session, sequence: delta.sequence,
    });
    await turn();
    assert.equal(settled, false);
    f.render.port2.postMessage({
      type: "execution_presented", session: delta.session, sequence: delta.sequence,
    });
    assert.equal((await sampled).time, 0.5);
    assert.deepEqual(f.stats().authoredSampleTimes, [0.5]);
    const beforeDebug = f.stats();
    const debug = await request(f.control.port2, "debug_frame", 63);
    assert.deepEqual(debug.debugFrame, { time: 0.5, source: "active" });
    assert.deepEqual(f.stats(), beforeDebug, "diagnostics must not seek, publish, or replace execution");

    const backward = await request(
      f.control.port2, "sample_to_authored_time", 62, { time: 0.25 },
    );
    assert.equal(backward.type, "error");
    assert.match(backward.message, /must be monotonic/);
    assert.deepEqual(f.stats().authoredSampleTimes, [0.5]);
  } finally { endpoint?.stop(); f.close(); }
});

test("external samples wake only active interactions and serialize presented deltas", { timeout: 5000 }, async () => {
  const f = fixture("transferable", null, {
    generation: 32, onComplete: () => {}, onError: (_generation, error) => { throw error; },
  }, { pacing: "external_samples" });
  let endpoint;
  let interactionsActive = false;
  const interactionTickTimes = [];
  const ownPerformanceNow = Object.getOwnPropertyDescriptor(performance, "now");
  let wallTime = 1_000;
  f.player.drainDeltaJson = () => f.player.seekDeltaJson(f.player.time());
  f.player.interactionsActive = () => interactionsActive;
  f.player.advanceInteractionsDeltaJson = (timestamp) => {
    interactionTickTimes.push(timestamp);
    interactionsActive = interactionTickTimes.length < 3;
    return f.player.seekDeltaJson(f.player.time());
  };
  f.player.submitBrowserPointerInputJson = () => {
    interactionsActive = true;
    return true;
  };
  try {
    Object.defineProperty(performance, "now", { configurable: true, value: () => wallTime });
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({ type: "execution_ack", session: initialDelta.session, sequence: initialDelta.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: initialDelta.session, sequence: initialDelta.sequence });

    const sampledDelta = nextMatching(f.render.port2, message =>
      message.type === "execution_delta" && message.sequence !== initialDelta.sequence);
    const sampled = request(f.control.port2, "sample_to_authored_time", 320, { time: 0.5 });
    const samplePublication = await sampledDelta;
    f.render.port2.postMessage({ type: "execution_ack", session: samplePublication.session, sequence: samplePublication.sequence });
    await turn();
    f.render.port2.postMessage({ type: "execution_presented", session: samplePublication.session, sequence: samplePublication.sequence });
    assert.equal((await sampled).time, 0.5);

    const activeWake = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "animation_frame");
    const inputPromise = request(f.control.port2, "browser_pointer_input", 321, { input: {} });
    const inputPublication = await nextMatching(f.render.port2, message =>
      message.type === "execution_delta" && message.sequence !== samplePublication.sequence);
    f.render.port2.postMessage({ type: "execution_ack", session: inputPublication.session, sequence: inputPublication.sequence });
    await turn();
    f.render.port2.postMessage({ type: "execution_presented", session: inputPublication.session, sequence: inputPublication.sequence });
    const input = await inputPromise;
    assert.equal(input.pointerInputAccepted, true);
    await activeWake;
    const firstTickDelta = nextMatching(f.render.port2, message =>
      message.type === "execution_delta" && message.sequence !== inputPublication.sequence);
    f.render.port2.postMessage({ type: "tick", timestamp: 100 });
    const firstPublication = await firstTickDelta;
    wallTime = 10_000;
    f.render.port2.postMessage({ type: "tick", timestamp: 101 });
    f.render.port2.postMessage({ type: "tick", timestamp: 102 });
    await turn();
    assert.deepEqual(interactionTickTimes.length, 1,
      "a pending renderer presentation coalesces later platform ticks");
    assert.deepEqual(f.stats().authoredSampleTimes, [0.5]);
    assert.equal(f.player.time(), 0.5, "interaction-only ticks preserve the explicit authored sample");

    const secondTickDelta = nextMatching(f.render.port2, message =>
      message.type === "execution_delta" && message.sequence !== firstPublication.sequence &&
      message.sequence !== inputPublication.sequence);
    f.render.port2.postMessage({ type: "execution_ack", session: firstPublication.session, sequence: firstPublication.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: firstPublication.session, sequence: firstPublication.sequence });
    const secondPublication = await secondTickDelta;
    assert.equal(interactionTickTimes.length, 2);
    assert.ok(interactionTickTimes[1] - interactionTickTimes[0] <= 100 + 1e-6,
      "a suspended-tab wall-clock gap is capped to 100ms of interaction progress");
    assert.equal(f.player.time(), 0.5);
    assert.deepEqual(f.stats().authoredSampleTimes, [0.5]);

    const thirdTickDelta = nextMatching(f.render.port2, message =>
      message.type === "execution_delta" && message.sequence !== secondPublication.sequence &&
      message.sequence !== firstPublication.sequence && message.sequence !== inputPublication.sequence);
    const thirdActiveWake = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "animation_frame");
    const idleWake = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "idle");
    f.render.port2.postMessage({ type: "execution_ack", session: secondPublication.session, sequence: secondPublication.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: secondPublication.session, sequence: secondPublication.sequence });
    await thirdActiveWake;
    wallTime += 1_000 / 30;
    f.render.port2.postMessage({ type: "tick", timestamp: 103 });
    const thirdPublication = await thirdTickDelta;
    assert.equal(interactionTickTimes.length, 3);
    assert.ok(Math.abs((interactionTickTimes[2] - interactionTickTimes[1]) - 1_000 / 30) < 1e-6,
      "30 FPS RAF pacing advances the interaction clock at wall-clock speed");

    f.render.port2.postMessage({ type: "execution_ack", session: thirdPublication.session, sequence: thirdPublication.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: thirdPublication.session, sequence: thirdPublication.sequence });
    await idleWake;
    assert.equal(interactionTickTimes.length, 3);
    assert.equal(f.player.time(), 0.5);
    assert.deepEqual(f.stats().authoredSampleTimes, [0.5]);

    f.render.port2.postMessage({ type: "tick", timestamp: 103 });
    await turn();
    assert.equal(interactionTickTimes.length, 3, "settled interactions stop requesting worker ticks");
    assert.equal(f.player.time(), 0.5);
  } finally {
    if (ownPerformanceNow) Object.defineProperty(performance, "now", ownPerformanceNow);
    else delete performance.now;
    endpoint?.stop(); f.close();
  }
});

for (const prepareEffects of [false, true]) {
test(`one external sample crosses continuation segments with the returned player (prepare effects=${prepareEffects})`, async () => {
  let endpoint;
  let stage = 0;
  let preparation;
  const f = fixture("transferable", null, {
    generation: 32,
    onComplete: () => {
      stage += 1;
      setImmediate(() => {
        if (prepareEffects) preparation = endpoint.prepareSourceEffects(32, { startsSegment: true });
        else endpoint.startContinuation(32);
      });
    },
    onError: (_generation, error) => { throw error; },
  }, { pacing: "external_samples" });
  const acknowledge = (publication) => {
    f.render.port2.postMessage({
      type: "execution_ack", session: publication.session, sequence: publication.sequence,
    });
    f.render.port2.postMessage({
      type: "execution_presented", session: publication.session, sequence: publication.sequence,
    });
  };
  const delta = () => nextMatching(f.render.port2, (message) => message.type === "execution_delta");
  f.context.effectPreparationResources = () => new Uint8Array([1]);
  f.context.publishPreparedEffects = () => {};
  try {
    f.player.driveLiveSegmentToAuthoredTime = (target) => {
      f.stats().authoredSampleTimes.push(target);
      if (stage === 0) {
        f.player.seekDeltaJson(1.0);
        return { callbackPhaseJson: null, reachedEndpoint: true };
      }
      f.player.seekDeltaJson(target);
      return { callbackPhaseJson: null, reachedEndpoint: false };
    };
    f.player.drainDeltaJson = () => f.player.seekDeltaJson(f.player.time());
    const ready = next(f.control.port2);
    const initial = delta();
    endpoint = await f.attach();
    await ready;
    acknowledge(await initial);

    const resources = prepareEffects
      ? nextMatching(f.render.port2, m => m.type === "prepare_effect_programs") : null;
    const released = prepareEffects
      ? nextMatching(f.render.port2, m => m.type === "release_effect_programs") : null;
    const sampled = request(f.control.port2, "sample_to_authored_time", 63, { time: 1.5 });
    acknowledge(await delta()); // first segment endpoint
    acknowledge(await delta()); // first segment completion
    if (resources !== null) {
      const resource = await resources;
      f.render.port2.postMessage({ type: "effect_programs_prepared", session: 7, requestId: resource.requestId });
    }
    acknowledge(await delta()); // next segment authored/resume publication
    if (released !== null) { await released; await preparation; }
    acknowledge(await delta()); // requested frame in the next segment
    const sampleResult = await sampled;
    assert.equal(sampleResult.time, 1.5);
    assert.equal(sampleResult.sampleTiming, undefined, "timing stays absent unless explicitly requested");
    assert.deepEqual(f.stats().authoredSampleTimes, [1.5, 1.5]);
    assert.equal(f.stats().created, 1);
    assert.equal(f.stats().resumed, 1);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().resourceBundles, 1);
    assert.equal(f.stats().completedSegments, 1);
  } finally { endpoint?.stop(); f.close(); }
});
}

for (const [time, stopAtSourceCompletion] of [[2, false], [3, true], [3, false]]) {
  test(`external sampling completion: time=${time}, stop=${stopAtSourceCompletion}`, { timeout: 2_000 }, async () => {
    let endpoint;
    let stage = 0;
    const f = fixture("transferable", null, {
      generation: 33,
      onError: () => {},
      onComplete: () => {
        stage += 1;
        if (stage === 1) endpoint.startContinuation(33);
        else void endpoint.publishContinuationResult(33);
      },
    }, { pacing: "external_samples" });
    f.render.port2.on("message", (message) => {
      if (message.type !== "execution_delta") return;
      for (const type of ["execution_ack", "execution_presented"]) {
        f.render.port2.postMessage({ type, session: message.session, sequence: message.sequence });
      }
    });
    f.player.driveLiveSegmentToAuthoredTime = () => {
      f.player.seekDeltaJson(stage + 1);
      return { callbackPhaseJson: null, reachedEndpoint: true };
    };
    // No visual change at the continuation boundary is valid and is not EOF.
    f.player.drainDeltaJson = () => null;
    try {
      const ready = next(f.control.port2);
      endpoint = await f.attach();
      await ready;
      const result = await request(f.control.port2, "sample_to_authored_time", 64, {
        time, stopAtSourceCompletion, collectTimings: true,
      });
      if (time > 2 && !stopAtSourceCompletion) {
        assert.equal(result.type, "error");
        assert.match(result.message, /before external sample/);
        return;
      }
      assert.equal(result.sourceCompleted, true);
      assert.equal(result.type, "sample_to_authored_time");
      assert.deepEqual(Object.keys(result.sampleTiming).sort(), [
        "authoringBoundaryWaitMs", "callbackCommitMs", "callbackCompleteMs", "callbackPhaseMs", "callbackRunMs", "deltaDrainMs",
        "deltaMetadataMs", "deltaSendMs", "endpointMs", "presentationWaitMs",
        "rustDriveMs", "segmentHandoffMs",
      ]);
      assert.ok(Object.values(result.sampleTiming).every((value) => Number.isFinite(value) && value >= 0));
      assert.equal(result.time, 2);
      assert.equal(result.playing, false);
      assert.equal(f.stats().completedSegments, 2);
      assert.equal(f.stats().resumed, 1);
      const beforeDebug = f.stats();
      const debug = await request(f.control.port2, "debug_frame", 65);
      assert.deepEqual(debug.debugFrame, { time: 2, source: "active" });
      assert.deepEqual(f.stats(), beforeDebug, "completed-source diagnostics use the same retained player");
    } finally { endpoint?.stop(); f.close(); }
  });
}

test("continuation sends coherent intermediate publications before its endpoint", async () => {
  const f = fixture("transferable", null, {
    generation: 25, onComplete: () => {}, onError: (_generation, error) => { throw error; },
  });
  let endpoint;
  try {
    f.player.driveLiveSegmentFromWallTime = () => ({ callbackPhaseJson: null, reachedEndpoint: false });
    f.player.drainDeltaJson = () => f.player.seekDeltaJson(0.5);
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    const activeWake = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "animation_frame");
    present(f.render.port2, initialDelta);
    await activeWake;
    const intermediate = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    const publication = await intermediate;
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(publication).json).time, 0.5);
    assert.equal(publication.sequence, initialDelta.sequence + 1);
    assert.equal(f.stats().completedSegments, 0);
    assert.equal(f.stats().returned, 0, "an intermediate frame retains the source continuation lease");
  } finally { endpoint?.stop(); f.close(); }
});

test("startup installs the browser view before callbacks, snapshot and clock admission", async () => {
  const view = { revision: 4, width: 640, height: 360 };
  const calls = [];
  const f = fixture("transferable", null, {
    generation: 126, onComplete() {}, onError(_generation, error) { throw error; },
  }, { initialPointerView: view });
  let endpoint;
  f.player.setBrowserPointerViewJson = json => { assert.deepEqual(JSON.parse(json), view); calls.push("view"); };
  f.player.initialCallbackPhaseJson = () => { calls.push("callbacks"); return null; };
  const snapshot = f.player.initialDeltaJson;
  f.player.initialDeltaJson = () => { calls.push("snapshot"); return snapshot(); };
  f.player.liveSegmentWake = () => { calls.push("clock"); return { cadence: "animation_frame" }; };
  try {
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    const publication = await initial;
    assert.deepEqual(calls, ["view", "callbacks", "snapshot"]);
    const wake = nextMatching(f.render.port2, message => message.type === "execution_wake" && message.cadence === "animation_frame");
    present(f.render.port2, publication);
    await wake;
    assert.deepEqual(calls, ["view", "callbacks", "snapshot", "clock"]);
  } finally { endpoint?.stop(); f.close(); }
});

test("invalid startup browser view fails before emitting a snapshot", async () => {
  const f = fixture("transferable", null, null, {
    initialPointerView: { revision: 1, width: -1, height: 360 },
  });
  try {
    await assert.rejects(f.attach(), /invalid or retired browser pointer view/);
    assert.equal(f.stats().initialSnapshots, 0);
    assert.equal(f.stats().returned, 1, "startup rejection returns the leased player");
  } finally { f.close(); }
});

test("initial continuation waits for presentation before starting its first clock wake", { timeout: 5000 }, async () => {
  const completions = [];
  const f = fixture("transferable", null, {
    generation: 26,
    onComplete: (generation) => completions.push(generation),
    onError: (_generation, error) => { throw error; },
  });
  let endpoint;
  const clockObservations = [];
  f.player.liveSegmentWake = wallTime => {
    clockObservations.push(wallTime);
    return { cadence: "animation_frame" };
  };
  const acknowledge = (publication) => {
    f.render.port2.postMessage({
      type: "execution_ack", session: publication.session, sequence: publication.sequence,
    });
    f.render.port2.postMessage({
      type: "execution_presented", session: publication.session, sequence: publication.sequence,
    });
  };
  try {
    // Cold resource/GPU preparation must not consume a short first animation.
    // A transport acknowledgement alone does not prove that it was presented.
    f.player.drainDeltaJson = () => f.player.seekDeltaJson(f.player.time());
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    const initialWake = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_wake",
    );
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    const wake = await initialWake;
    assert.equal(wake.cadence, "idle");
    f.render.port2.postMessage({ type: "execution_ack", session: initialDelta.session, sequence: initialDelta.sequence });
    f.render.port2.postMessage({ type: "tick", timestamp: 9_000_000 });
    await turn();
    await turn();
    assert.deepEqual(clockObservations, []);
    assert.deepEqual(f.stats().continuationDriveTimes, []);
    const activeWake = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "animation_frame");
    f.render.port2.postMessage({ type: "execution_presented", session: initialDelta.session, sequence: initialDelta.sequence });
    await activeWake;
    assert.equal(clockObservations.length, 1);
    f.render.port2.postMessage({ type: "execution_presented", session: initialDelta.session, sequence: initialDelta.sequence });
    await turn();
    assert.equal(clockObservations.length, 1, "a duplicate receipt must not restart the source epoch");

    const endpointPublication = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== initialDelta.sequence,
    );
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    const atEndpoint = await endpointPublication;
    assert.equal(f.stats().continuationDriveTimes.length, 1);
    assert.ok(Number.isFinite(f.stats().continuationDriveTimes[0]));
    assert.equal(f.stats().completedSegments, 0);
    assert.deepEqual(completions, []);

    const completionPublication = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== atEndpoint.sequence,
    );
    acknowledge(atEndpoint);
    const completed = await completionPublication;
    assert.equal(f.stats().completedSegments, 1);
    assert.deepEqual(completions, []);
    acknowledge(completed);
    await turn();
    await turn();

    assert.deepEqual(completions, [26]);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().returnedPlayer, f.player);
  } finally { endpoint?.stop(); f.close(); }
});

test("continuation presents admitted native input before completing and returning its lease", async () => {
  const completions = [];
  const f = fixture("transferable", null, {
    generation: 23,
    onComplete: (generation) => completions.push(generation),
    onError: (_generation, error) => { throw error; },
  });
  let endpoint;
  const delta = () => nextMatching(f.render.port2, (message) => message.type === "execution_delta");
  const acknowledge = (publication) => {
    f.render.port2.postMessage({ type: "execution_ack", session: publication.session, sequence: publication.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: publication.session, sequence: publication.sequence });
  };
  try {
    // Every effective input changes the coherent frame in this fixture.
    f.player.drainDeltaJson = () => f.player.seekDeltaJson(f.player.time());
    const ready = next(f.control.port2);
    const initial = delta();
    endpoint = await f.attach();
    await ready;
    acknowledge(await initial);
    const endpointDelta = delta();
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    const atEndpoint = await endpointDelta;
    const stateReply = request(f.control.port2, "native_state_input", 51, { source: 2, value: 0.75 });
    await turn();
    await turn();
    assert.equal(f.stats().nativeInputs.length, 0, "input waits for the coherent endpoint");
    assert.equal(f.stats().completedSegments, 0);
    const stateDelta = delta();
    acknowledge(atEndpoint);
    const statePublication = await stateDelta;
    assert.equal((await stateReply).type, "native_state_input");
    assert.equal(f.stats().completedSegments, 0, "completion waits for accepted input presentation");

    const completionDelta = delta();
    acknowledge(statePublication);
    const completed = await completionDelta;
    assert.equal(f.stats().completedSegments, 1);
    assert.equal(f.stats().returned, 0);
    const eventReply = request(f.control.port2, "native_event", 52, { source: 3 });
    await turn();
    await turn();
    const eventDelta = delta();
    acknowledge(completed);
    const eventPublication = await eventDelta;
    assert.equal((await eventReply).type, "native_event");
    assert.equal(f.stats().returned, 0, "input admitted during completion still owns the lease");
    assert.deepEqual(f.stats().nativeInputs, [
      { type: "state", value: { source: 2, value: 0.75 } },
      { type: "event", value: { source: 3 } },
    ]);
    assert.equal(f.player.time(), 1, "input does not advance authored time");
    acknowledge(eventPublication);
    await turn();
    await turn();
    assert.deepEqual(completions, [23]);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().returnedPlayer, f.player);
  } finally { endpoint?.stop(); f.close(); }
});

test("continuation keeps one Rust wake epoch after a slow callback and retries the exact phase time", async (t) => {
  let now = 1_000;
  t.mock.method(performance, "now", () => now);
  const f = fixture("transferable", async (phase) => {
    now = 9_000; // Deliberate 8-second opaque callback stall.
    await turn();
    return JSON.stringify({ token: phase.token, writes: [] });
  }, { generation: 24, onComplete: () => {}, onError: (_generation, error) => { throw error; } });
  let endpoint;
  const drives = [];
  const observations = [];
  try {
    f.player.driveLiveSegmentFromWallTime = (wallTime) => {
      drives.push(wallTime);
      return {
        callbackPhaseJson: drives.length === 1 ? JSON.stringify({ token: { sequence: 1 } }) : null,
        reachedEndpoint: false,
      };
    };
    f.player.liveSegmentWake = (wallTime) => {
      observations.push(wallTime);
      return { cadence: "animation_frame", timerAfterMilliseconds: undefined };
    };
    f.player.reanchorLiveSegmentWake = () => assert.fail("active-source callbacks must not reset elapsed time");
    const ready = next(f.control.port2);
    endpoint = await attachPresented(f);
    await ready;
    const resumedWake = nextMatching(f.render.port2, (message) => message.type === "execution_wake");
    f.render.port2.postMessage({ type: "tick", timestamp: 1_000 });
    await resumedWake;
    await turn();
    await turn();
    assert.equal(drives.length, 2);
    assert.equal(drives[0], drives[1]);
    assert.ok(observations.length > 0, "callback completion still observes its wake");
    assert.ok(observations.includes(9_000), "next wake sees callback wall latency");
    f.render.port2.postMessage({ type: "tick", timestamp: 9_001 });
    await turn();
    await turn();
    assert.equal(drives.length, 3);
    assert.ok(observations.length >= 2, "later wake still observes the retained epoch");
  } finally { endpoint?.stop(); f.close(); }
});

test("semantic continuation drives a pure wait only when its Rust deadline is due", async () => {
  const completions = [];
  const f = fixture("transferable", null, {
    generation: 4,
    onComplete: (generation) => { completions.push(generation); },
    onError: (_generation, error) => { throw error; },
  });
  let endpoint;
  try {
    let wakeCount = 0;
    f.player.liveSegmentWake = () => ({
      presentNow: false,
      cadence: "timer",
      timerAfterMilliseconds: wakeCount++ < 2 ? 1_000 : 0,
    });
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    const initialWake = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_wake",
    );
    endpoint = await f.attach();
    await ready;
    assert.deepEqual(await initialWake, {
      type: "execution_wake",
      cadence: "idle",
      timerAfterMilliseconds: null,
    });
    const initialDelta = await initial;
    const firstTimer = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "timer");
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    assert.equal((await firstTimer).timerAfterMilliseconds, 1_000);

    const rearmedWake = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_wake" && message.cadence === "timer",
    );
    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    await turn();
    assert.deepEqual(completions, []);
    assert.equal(f.stats().completedSegments, 0);
    assert.deepEqual(await rearmedWake, {
      type: "execution_wake",
      cadence: "timer",
      timerAfterMilliseconds: 1_000,
    });

    f.render.port2.postMessage({ type: "tick", timestamp: 1_016 });
    await turn();
    await turn();
    assert.deepEqual(completions, [4]);
    assert.equal(f.stats().completedSegments, 1);
  } finally { endpoint?.stop(); f.close(); }
});

test("stopping an incomplete semantic continuation discards input without returning or completing it", async () => {
  const failures = [];
  const continuation = {
    generation: 12,
    onComplete: () => { throw new Error("incomplete continuation must not complete"); },
    onError: (generation, error) => { failures.push({ generation, error }); },
  };
  const f = fixture("transferable", null, continuation);
  let inputActive = true;
  const discard = f.context.discardExecutionPlayer;
  f.context.discardExecutionPlayer = (player) => { discard(player); inputActive = false; };
  try {
    const ready = next(f.control.port2);
    const endpoint = await f.attach();
    await ready;
    endpoint.stop();
    assert.equal(inputActive, false);
    assert.equal(f.stats().discarded, 1);
    assert.equal(f.stats().returned, 0);
    assert.equal(f.stats().completedSegments, 0);
    assert.equal(f.stats().stopped, 1);
    assert.deepEqual(failures, []);
  } finally { f.close(); }
});

test("failed incomplete-source discard retains its exact player and context for retry", async () => {
  const contexts = new Map();
  const continuation = { generation: 12, onComplete() { throw new Error("must not complete"); } };
  const f = fixture("transferable", null, continuation, {}, {
    onStop() { contexts.delete("source"); },
  });
  contexts.set("source", f.context);
  const discard = f.context.discardExecutionPlayer;
  let attempts = 0, recoveries = 0;
  f.context.discardExecutionPlayer = (player) => {
    assert.equal(player, f.player);
    if (attempts++ === 0) {
      const error = new Error("shared input retirement rejected");
      error.takePlayer = () => { recoveries += 1; return player; };
      throw error;
    }
    discard(player);
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    assert.throws(() => endpoint.stop(), /shared input retirement rejected/);
    assert.equal(recoveries, 1);
    assert.equal(contexts.get("source"), f.context);
    assert.equal(f.stats().returned, 0);
    assert.equal(f.stats().discarded, 0);
    assert.equal(f.stats().completedSegments, 0);
    assert.equal(f.stats().stopped, 0);
    endpoint.stop();
    assert.equal(attempts, 2);
    assert.equal(f.stats().discarded, 1);
    assert.equal(f.stats().stopped, 1);
    assert.equal(contexts.size, 0);
  } finally { endpoint?.stop(); f.close(); }
});

test("source retirement rejection retains returned ownership and open ports for an explicit retry", async () => {
  const contexts = new Map();
  const f = fixture("transferable", null, null, {}, {
    onStop() { contexts.delete("source"); },
  });
  contexts.set("source", f.context);
  let reject = true, attempts = 0, ticks = 0, controlClosed = false, renderClosed = false;
  f.control.port1.on("close", () => { controlClosed = true; });
  f.render.port1.on("close", () => { renderClosed = true; });
  f.player.tickCallbackPhaseJson = () => { ticks += 1; return null; };
  f.context.retireExecutionSource = () => {
    attempts += 1;
    assert.equal(f.stats().returnedPlayer, f.player);
    assert.equal(controlClosed, false);
    assert.equal(renderClosed, false);
    if (reject) throw new Error("canonical source retirement rejected");
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    const idle = nextMatching(f.render.port2, message =>
      message.type === "execution_wake" && message.cadence === "idle");
    assert.throws(() => endpoint.stop({ retireSource: true }), /canonical source retirement rejected/);
    await idle;
    await turn();
    assert.equal(contexts.get("source"), f.context);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().stopped, 0);
    assert.equal(controlClosed, false);
    assert.equal(renderClosed, false);
    f.render.port2.postMessage({ type: "tick", timestamp: 100 });
    await turn();
    assert.equal(ticks, 0, "a rejected release halts progression while preserving retry ownership");
    reject = false;
    endpoint.stop({ retireSource: true });
    await turn();
    assert.equal(attempts, 2);
    assert.equal(f.stats().returned, 1, "retry must use the same returned player");
    assert.equal(f.stats().stopped, 1);
    assert.equal(contexts.size, 0);
  } finally { reject = false; endpoint?.stop({ retireSource: true }); f.close(); }
});

test("renderer recovery returns its player without retiring the source invocation", async () => {
  const f = fixture();
  f.context.retireExecutionSource = () => assert.fail("recovery must retain input ownership");
  try {
    const ready = next(f.control.port2);
    const endpoint = await f.attach();
    await ready;
    endpoint.stop();
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().returnedPlayer, f.player);
    assert.equal(f.stats().stopped, 1);
  } finally { f.close(); }
});

test("undo-drag command publishes its Rust reversal and returns disabled state", async () => {
  const f = fixture();
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const first = await initial;
    f.render.port2.postMessage({ type: "execution_ack", session: first.session, sequence: first.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: first.session, sequence: first.sequence });
    f.player.setCanUndoTranslationDrag(true);
    f.player.drainDeltaJson = () => f.player.seekDeltaJson(0);

    const reply = request(f.control.port2, "undo_translation_drag", 81);
    const reversal = await nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "execution_ack", session: reversal.session, sequence: reversal.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: reversal.session, sequence: reversal.sequence });
    const state = await reply;
    assert.equal(state.canUndoTranslationDrag, false);
    assert.equal(f.player.canUndoTranslationDrag, false);
  } finally { endpoint?.stop(); f.close(); }
});

test("native state and event controls reach the leased player in accepted order", async () => {
  const f = fixture();
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    const initialWakeObservations = f.stats().executionWakeTimes.length;

    const state = await request(f.control.port2, "native_state_input", 20, {
      source: { kind: "control", name: "opacity" },
      value: { kind: "scalar", value: 0.75 },
    });
    assert.equal(state.type, "native_state_input");
    assert.equal(f.stats().executionWakeTimes.length, initialWakeObservations + 1);
    const event = await request(f.control.port2, "native_event", 21, {
      source: { kind: "pointer_down", button: 0 },
    });
    assert.equal(event.type, "native_event");
    assert.equal(f.stats().executionWakeTimes.length, initialWakeObservations + 2);
    const pointerInput = {
      kind: "move",
      surface_x: 10,
      surface_y: 20,
      viewport_width: 800,
      viewport_height: 400,
      button: null,
      view_revision: 3,
      shift: false,
      control: false,
      alt: false,
      meta: false,
    };
    const pointer = await request(
      f.control.port2,
      "browser_pointer_input",
      22,
      pointerInput,
    );
    assert.equal(pointer.type, "browser_pointer_input");
    assert.equal(f.stats().executionWakeTimes.length, initialWakeObservations + 3);
    assert.deepEqual(f.stats().nativeInputs, [
      {
        type: "state",
        value: {
          source: { kind: "control", name: "opacity" },
          value: { kind: "scalar", value: 0.75 },
        },
      },
      { type: "event", value: { source: { kind: "pointer_down", button: 0 } } },
      { type: "pointer", value: pointerInput },
    ]);

    f.player.setNativeStateInputJson = () => { throw new Error("native value rejected"); };
    const rejected = await request(f.control.port2, "native_state_input", 23, {
      source: { kind: "control", name: "opacity" },
      value: { kind: "bool", value: true },
    });
    assert.equal(rejected.type, "error");
    assert.match(rejected.message, /native value rejected/);
    assert.equal(f.stats().nativeInputs.length, 3);
    assert.equal(
      f.stats().executionWakeTimes.length,
      initialWakeObservations + 3,
      "failed input does not publish or replace the current Rust wake",
    );
  } finally { endpoint?.stop(); f.close(); }
});

test("forward authored-time control commits its callback phase before its matching publication presents", async () => {
  let callbackFrames = 0;
  let committed = 0;
  const f = fixture("transferable", async (phase) => {
    callbackFrames += 1;
    assert.equal(phase.time, 1.0);
    return JSON.stringify({ token: phase.token, writes: [] });
  });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.player.pause();
    const advanceForward = f.player.advanceForwardToCallbackPhaseJson;
    let advances = 0;
    f.player.advanceForwardToCallbackPhaseJson = (time) => {
      assert.equal(time, 1.0);
      advanceForward(time);
      if (advances++ === 0) {
        return JSON.stringify({ token: { sequence: "1" }, time });
      }
      return null;
    };
    f.player.commitCallbackPhaseJson = (batch) => {
      assert.equal(batch, '{"token":{"sequence":"1"},"writes":[]}');
      committed += 1;
    };
    f.player.drainDeltaJson = () => f.player.initialDeltaJson();
    const advancedDelta = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== initialDelta.sequence,
    );
    const advance = request(f.control.port2, "advance_to", 30, { time: 1.0 });
    const delta = await advancedDelta;
    let settled = false;
    advance.then(() => { settled = true; });
    await turn();
    assert.equal(callbackFrames, 1);
    assert.equal(committed, 1);
    assert.equal(settled, false, "control must wait for renderer presentation");
    f.render.port2.postMessage({
      type: "execution_presented",
      session: delta.session,
      sequence: delta.sequence,
    });
    assert.equal((await advance).time, 1.0);
    endpoint.stop();
  } finally { endpoint?.stop(); f.close(); }
});

test("callback renderer observation waits for the exact presented publication and matching result", { timeout: 5000 }, async () => {
  const f = fixture("transferable", async (phase) =>
    JSON.stringify({ token: phase.token, writes: [] }));
  let endpoint;
  try {
    const prepared = await prepareRendererObservationFixture(f, [
        { target: { slot: 4, generation: 2 } },
        { target: { slot: 9, generation: 1 } },
    ]);
    endpoint = prepared.endpoint;
    const { observationRequest: requestMessage, publicationMessage, advanced } =
      prepared.begin(37);
    const observationRequest = await requestMessage;
    const publication = await publicationMessage;
    assert.equal(observationRequest.session, publication.session);
    assert.equal(observationRequest.sequence, publication.sequence);

    let settled = false;
    advanced.then(() => { settled = true; });
    f.render.port2.postMessage({
      type: "execution_presented",
      session: publication.session,
      sequence: publication.sequence,
    });
    await turn();
    assert.equal(settled, false, "presentation alone cannot synthesize renderer evidence");

    const invalid = nextMatching(
      f.control.port2,
      (message) => message.type === "error" && message.requestId === null,
    );
    f.render.port2.postMessage({
      type: "renderer_observation",
      session: publication.session + 1,
      sequence: publication.sequence,
      json: JSON.stringify({
        outcome: "presented",
        publication: { session: publication.session + 1, sequence: publication.sequence },
      }),
    });
    assert.match((await invalid).message, /invalid publication observation/);
    await turn();
    assert.equal(settled, false, "a foreign renderer observation cannot release the control");

    const rendererObservation = {
      outcome: "resource_unavailable",
      publication: { session: publication.session, sequence: publication.sequence },
      resource: "text_upload_ranges",
    };
    f.render.port2.postMessage({
      type: "renderer_observation",
      session: publication.session,
      sequence: publication.sequence,
      json: JSON.stringify(rendererObservation),
    });
    const result = await advanced;
    assert.deepEqual(result.rendererObservation, rendererObservation);
  } finally { endpoint?.stop(); f.close(); }
});

test("malformed renderer observation rejects its control and clears the pending request", async () => {
  const f = fixture("transferable", async (phase) =>
    JSON.stringify({ token: phase.token, writes: [] }));
  let endpoint;
  try {
    const prepared = await prepareRendererObservationFixture(f, [
      { target: { slot: 4, generation: 2 } },
    ]);
    endpoint = prepared.endpoint;
    const { observationRequest, publicationMessage, advanced } = prepared.begin(39);
    const requestMessage = await observationRequest;
    const publication = await publicationMessage;
    f.render.port2.postMessage({
      type: "execution_presented",
      session: publication.session,
      sequence: publication.sequence,
    });

    const malformedDiagnostic = nextMatching(
      f.control.port2,
      (message) => message.type === "error" && message.requestId === null,
    );
    f.render.port2.postMessage({
      type: "renderer_observation",
      session: publication.session,
      sequence: publication.sequence,
      json: JSON.stringify({ outcome: "presented" }),
    });
    assert.match((await malformedDiagnostic).message, /does not match its publication/);
    const rejected = await advanced;
    assert.equal(rejected.type, "error");
    assert.match(rejected.message, /does not match its publication/);

    const noLongerPending = nextMatching(
      f.control.port2,
      (message) => message.type === "error" && message.requestId === null,
    );
    f.render.port2.postMessage({
      type: "renderer_observation",
      session: publication.session,
      sequence: publication.sequence,
      json: JSON.stringify({
        outcome: "presented",
        publication: {
          session: requestMessage.session,
          sequence: requestMessage.sequence,
        },
      }),
    });
    assert.match((await noLongerPending).message, /invalid publication observation/);
  } finally { endpoint?.stop(); f.close(); }
});

test("an unchanged callback observation fails explicitly without waiting for renderer evidence", async () => {
  const f = fixture("transferable", async (phase) =>
    JSON.stringify({ token: phase.token, writes: [] }));
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.player.pause();
    let phasePending = true;
    f.player.advanceForwardToCallbackPhaseJson = (time) => {
      if (!phasePending) return null;
      phasePending = false;
      return JSON.stringify({
        token: { sequence: "1" },
        time,
        invocations: [{ target: { slot: 4, generation: 2 } }],
      });
    };
    f.player.drainRendererObservationPublicationJson = () => {
      throw new Error("callback commit produced no retained renderer publication");
    };
    let observationRequests = 0;
    f.render.port2.on("message", (message) => {
      if (message.type === "renderer_observation_request") observationRequests += 1;
    });

    const result = await request(f.control.port2, "advance_to", 38, {
      time: 1,
      observeRenderer: true,
    });
    assert.equal(result.type, "error");
    assert.match(result.message, /no retained renderer publication/);
    assert.equal(observationRequests, 0);
  } finally { endpoint?.stop(); f.close(); }
});

test("forward timing covers ordered callback regions and waits for the exact publication", async (t) => {
  let clock = 0;
  t.mock.method(performance, "now", () => clock);
  const invoked = [];
  const f = fixture("transferable", async (phase) => {
    invoked.push(phase.region);
    clock += phase.region === 0 ? 5 : 7;
    return JSON.stringify({ token: phase.token, region: phase.region, writes: [] });
  }, null, { initiallyPaused: true }, { complete: async () => { clock += 2; } });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const first = await initial;
    for (const type of ["execution_ack", "execution_presented"]) {
      f.render.port2.postMessage({ type, session: first.session, sequence: first.sequence });
    }
    let pending = true;
    const advanceForward = f.player.advanceForwardToCallbackPhaseJson;
    const phase = { token: { sequence: "1" }, region: 0, time: 1 };
    f.player.advanceForwardToCallbackPhaseJson = time => {
      clock += 3;
      advanceForward(time);
      if (!pending) return null;
      pending = false;
      return JSON.stringify(phase);
    };
    f.player.commitCallbackPhaseJson = batch => {
      const { region } = JSON.parse(batch);
      clock += region === 0 ? 2 : 4;
      return region === 0 ? JSON.stringify({ ...phase, region: 1 }) : null;
    };
    f.player.drainDeltaJson = () => { clock += 6; return f.player.initialDeltaJson(); };
    const publication = nextMatching(f.render.port2, message => message.type === "execution_delta");
    const result = request(f.control.port2, "advance_to", 334, { time: 1, collectTimings: true });
    const delta = await publication;
    let settled = false;
    result.then(() => { settled = true; });
    // An acknowledgement of the previous image cannot finish this sample.
    f.render.port2.postMessage({ type: "execution_presented", session: first.session, sequence: first.sequence });
    await turn();
    assert.equal(settled, false);
    assert.deepEqual(invoked, [0, 1]);
    clock += 9;
    f.render.port2.postMessage({ type: "execution_presented", session: delta.session, sequence: delta.sequence });
    const advanced = await result;
    assert.equal(advanced.time, 1);
    assert.deepEqual(advanced.sampleTiming, {
      rustDriveMs: 6, callbackPhaseMs: 20,
      callbackRunMs: 12, callbackCommitMs: 6, callbackCompleteMs: 2,
      presentationWaitMs: 9, deltaDrainMs: 6, deltaMetadataMs: 0, deltaSendMs: 0,
      segmentHandoffMs: 0, authoringBoundaryWaitMs: 0, endpointMs: 41,
    });
  } finally { endpoint?.stop(); f.close(); }
});

test("forward timing rejects invalid flags before advancing", async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    f.player.advanceForwardToCallbackPhaseJson = () => assert.fail("invalid diagnostic cannot advance");
    const result = await request(f.control.port2, "advance_to", 335, { time: 1, collectTimings: "true" });
    assert.equal(result.type, "error");
    assert.match(result.message, /flag must be a boolean/);
    assert.equal(result.sampleTiming, undefined);
  } finally { endpoint?.stop(); f.close(); }
});

test("forward authored-time control crosses every required barrier before publishing its requested frame", async () => {
  const callbackTimes = [];
  const committedTokens = [];
  const f = fixture("transferable", async (phase) => {
    callbackTimes.push(phase.time);
    return JSON.stringify({ token: phase.token, writes: [] });
  });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.player.pause();
    const advanceForward = f.player.advanceForwardToCallbackPhaseJson;
    const barriers = [1, 2];
    f.player.advanceForwardToCallbackPhaseJson = (requested) => {
      const barrier = barriers.shift();
      advanceForward(barrier ?? requested);
      return barrier === undefined
        ? null
        : JSON.stringify({ token: { sequence: String(barrier) }, time: barrier });
    };
    f.player.commitCallbackPhaseJson = (batch) => {
      committedTokens.push(JSON.parse(batch).token.sequence);
    };
    f.player.drainDeltaJson = () => f.player.initialDeltaJson();
    const finalDelta = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== initialDelta.sequence,
    );
    const advanced = request(f.control.port2, "advance_to", 33, { time: 3 });
    const delta = await finalDelta;
    let settled = false;
    advanced.then(() => { settled = true; });
    await turn();
    assert.deepEqual(callbackTimes, [1, 2]);
    assert.deepEqual(committedTokens, ["1", "2"]);
    assert.equal(settled, false, "must not resolve at an earlier callback barrier");
    f.render.port2.postMessage({
      type: "execution_presented",
      session: delta.session,
      sequence: delta.sequence,
    });
    const result = await advanced;
    assert.equal(result.time, 3);
    assert.equal(result.sampleTiming, undefined, "ordinary callback playback does not collect timings");
    endpoint.stop();
  } finally { endpoint?.stop(); f.close(); }
});

test("forward authored-time control accepts an unchanged already coherent frame without a redraw", async () => {
  const f = fixture();
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    const advanceForward = f.player.advanceForwardToCallbackPhaseJson;
    f.player.advanceForwardToCallbackPhaseJson = (time) => {
      assert.equal(time, 0.5);
      advanceForward(time);
      return null;
    };
    f.player.drainDeltaJson = () => null;
    const whilePlaying = await request(f.control.port2, "advance_to", 31, { time: 0.5 });
    assert.equal(whilePlaying.type, "error");
    assert.match(whilePlaying.message, /pause semantic execution/);
    f.player.pause();
    assert.equal((await request(f.control.port2, "advance_to", 31, { time: 0.5 })).time, 0.5);
    endpoint.stop();
  } finally { endpoint?.stop(); f.close(); }
});

test("unchanged control waits for the initial publication's exact presentation", async () => {
  const f = fixture();
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.player.pause();
    f.player.drainDeltaJson = () => null;

    const result = nextMatching(f.control.port2, (message) => message.requestId === 34);
    f.control.port2.postMessage({
      channel: "noon.engine",
      protocolVersion: 1,
      type: "advance_to",
      requestId: 34,
      time: 0.5,
    });
    let settled = false;
    result.then(() => { settled = true; });
    await turn();
    assert.equal(settled, false, "unchanged control must retain the initial presentation barrier");

    const invalid = nextMatching(
      f.control.port2,
      (message) => message.type === "error" && message.requestId === null,
    );
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session + 1,
      sequence: initialDelta.sequence,
    });
    assert.match((await invalid).message, /invalid execution publication/);
    await turn();
    assert.equal(settled, false, "a foreign-session presentation must not release the barrier");

    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    assert.equal((await result).time, 0.5);
  } finally { endpoint?.stop(); f.close(); }
});

test("unchanged control waits for a previously sent publication still pending presentation", async () => {
  const f = fixture();
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });

    const changed = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== initialDelta.sequence,
    );
    const seek = request(f.control.port2, "seek", 35, { time: 0.5 });
    const changedDelta = await changed;
    assert.equal((await seek).time, 0.5);
    f.player.pause();
    f.player.drainDeltaJson = () => null;

    const advance = request(f.control.port2, "advance_to", 36, { time: 0.5 });
    let settled = false;
    advance.then(() => { settled = true; });
    await turn();
    assert.equal(settled, false, "unchanged control must wait for the preceding seek publication");
    f.render.port2.postMessage({
      type: "execution_presented",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    await turn();
    assert.equal(settled, false, "an older presentation must not release the newer barrier");
    f.render.port2.postMessage({
      type: "execution_presented",
      session: changedDelta.session,
      sequence: changedDelta.sequence,
    });
    assert.equal((await advance).time, 0.5);
  } finally { endpoint?.stop(); f.close(); }
});

test("forward authored-time control rejects when the renderer fails before presentation", async () => {
  const f = fixture();
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({
      type: "execution_ack",
      session: initialDelta.session,
      sequence: initialDelta.sequence,
    });
    f.player.pause();
    f.player.drainDeltaJson = () => f.player.initialDeltaJson();
    const advancedDelta = nextMatching(
      f.render.port2,
      (message) => message.type === "execution_delta" && message.sequence !== initialDelta.sequence,
    );
    const result = request(f.control.port2, "advance_to", 32, { time: 0.5 });
    await advancedDelta;
    f.render.port2.postMessage({ type: "render_error", message: "presentation failed" });
    const rejected = await result;
    assert.equal(rejected.type, "error");
    assert.match(rejected.message, /presentation failed/);
    endpoint.stop();
  } finally { endpoint?.stop(); f.close(); }
});

test("initial snapshot failure returns the exact player for retry", async () => {
  const f = fixture();
  f.player.initialDeltaJson = () => { throw new Error("snapshot failed"); };
  try {
    await assert.rejects(f.attach(), /snapshot failed/);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().returnedPlayer, f.player);
    assert.equal(f.stats().stopped, 1);
  } finally { f.close(); }
});

test("player construction failure closes both transferred ports", async () => {
  const control = new MessageChannel();
  const render = new MessageChannel();
  let closed = 0;
  for (const port of [control.port1, render.port1]) {
    const close = port.close.bind(port);
    port.close = () => { closed += 1; close(); };
  }
  let stopped = 0;
  await assert.rejects(attachSemanticEngine({
    createExecutionPlayer: () => { throw new Error("lowering failed"); },
    returnExecutionPlayer: () => { throw new Error("must not return an uncreated player"); },
    discardExecutionPlayer: () => { throw new Error("must not discard an uncreated player"); },
    retireExecutionSource: () => { throw new Error("must not retire an uncreated source"); },
  }, {
    controlPort: control.port1, renderPort: render.port1, session: 7,
    loopDurationSeconds: 2, transportMode: "transferable",
  }, () => { stopped += 1; }), /lowering failed/);
  assert.equal(closed, 2);
  assert.equal(stopped, 1);
  control.port2.close();
  render.port2.close();
});


test("shared setup cannot expose a snapshot before its resource bundle", async () => {
  const f = fixture("shared");
  let endpoint;
  try {
    const received = [];
    const setup = new Promise((resolve, reject) => {
      f.render.port2.on("message", (message) => {
        received.push(message.type);
        if (message.type !== "transport_setup") return;
        try {
          assert.deepEqual(received, ["retained_resources", "transport_setup"]);
          const reader = new SharedExecutionDeltaReader(message.mailbox);
          const snapshots = [];
          reader.drain((json) => { snapshots.push(JSON.parse(json)); return true; });
          assert.equal(snapshots.length, 1);
          assert.equal(snapshots[0].snapshot, true);
          resolve();
        } catch (error) { reject(error); }
      });
    });
    endpoint = await f.attach();
    await setup;
  } finally { endpoint?.stop(); f.close(); }
});

test("required initial callback withholds the first delta until its exact batch commits", async () => {
  let resolvePhase;
  const phase = new Promise((resolve) => { resolvePhase = resolve; });
  const lifecycle = [];
  const f = fixture("transferable", () => phase, null, { initiallyPaused: true }, {
    complete: async () => lifecycle.push("complete"),
    discard: async () => lifecycle.push("discard"),
  });
  let committed = 0;
  let callbackObservedPaused = false;
  try {
    f.player.initialCallbackPhaseJson = () => {
      callbackObservedPaused = !f.player.isPlaying();
      return JSON.stringify({ token: { sequence: "0" } });
    };
    f.player.commitCallbackPhaseJson = (batch) => {
      assert.equal(batch, "{\"token\":{\"sequence\":\"0\"},\"writes\":[]}");
      committed += 1;
      lifecycle.push("commit");
    };
    const resources = nextMatching(f.render.port2, (message) => message.type === "retained_resources");
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    const wake = nextMatching(f.render.port2, (message) => message.type === "execution_wake");
    const attached = f.attach();
    await resources;
    let early = false;
    let wakeEarly = false;
    initial.then(() => { early = true; });
    wake.then(() => { wakeEarly = true; });
    await turn();
    assert.equal(early, false);
    assert.equal(wakeEarly, false, "the renderer stays unscheduled behind the initial barrier");
    assert.equal(committed, 0);
    assert.equal(callbackObservedPaused, true);
    resolvePhase("{\"token\":{\"sequence\":\"0\"},\"writes\":[]}");
    const endpoint = await attached;
    assert.equal(committed, 1);
    assert.deepEqual(lifecycle, ["commit", "complete"]);
    const delta = await initial;
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(delta).json).snapshot, true);
    assert.equal((await wake).cadence, "idle");
    endpoint.stop();
  } finally { f.close(); }
});

test("initial mixed callback regions complete once before the first publication", { timeout: 5000 }, async () => {
  const lifecycle = [];
  const f = fixture("transferable", async (phase) => {
    lifecycle.push(`run:${phase.region}`);
    return JSON.stringify({ token: phase.token, region: phase.region, writes: [] });
  }, null, { initiallyPaused: true }, {
    complete: async () => lifecycle.push("complete"),
  });
  let endpoint;
  try {
    f.player.initialCallbackPhaseJson = () => JSON.stringify({ token: { sequence: "0" }, region: 0 });
    f.player.commitCallbackPhaseJson = (batch) => {
      const { region } = JSON.parse(batch);
      lifecycle.push(`commit:${region}`);
      return region === 0
        ? JSON.stringify({ token: { sequence: "0" }, region: 1 })
        : null;
    };
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    assert.deepEqual(lifecycle, ["run:0", "commit:0", "run:1", "commit:1", "complete"]);
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(await initial).json).snapshot, true);
  } finally { endpoint?.stop(); f.close(); }
});

test("stopping an attachment discards a late callback result before returning its player", async () => {
  let resolvePhase;
  let phaseStarted;
  const phase = new Promise((resolve) => { resolvePhase = resolve; });
  const began = new Promise((resolve) => { phaseStarted = resolve; });
  let discarded = 0;
  const f = fixture("transferable", () => {
    phaseStarted();
    return phase;
  }, null, {}, { discard: async () => { discarded += 1; } });
  let committed = 0;
  let failed = 0;
  try {
    const ready = next(f.control.port2);
    const endpoint = await f.attach();
    await ready;
    const initial = await nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "execution_ack", session: initial.session, sequence: initial.sequence });
    f.player.tickCallbackPhaseJson = () => JSON.stringify({ token: { sequence: "1" } });
    f.player.commitCallbackPhaseJson = () => { committed += 1; };
    f.player.failCallbackPhaseJson = () => { failed += 1; };
    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    await began;
    endpoint.stop();
    resolvePhase("{\"token\":{\"sequence\":\"1\"},\"writes\":[]}");
    await turn();
    assert.equal(committed, 0);
    assert.equal(failed, 1);
    assert.equal(discarded, 1, "late stopped callback discards pending Python wrapper work");
    assert.equal(f.stats().returned, 1);
  } finally { f.close(); }
});

test("a callback failure latches the endpoint and never invokes the opaque callback again", async () => {
  let invocations = 0;
  const failure = new Error("opaque callback failed");
  let discarded = 0;
  let completed = 0;
  const f = fixture("transferable", async () => {
    invocations += 1;
    throw failure;
  }, null, {}, {
    complete: async () => { completed += 1; },
    discard: async () => { discarded += 1; },
  });
  let failed = 0;
  try {
    const ready = next(f.control.port2);
    const endpoint = await f.attach();
    await ready;
    const initial = await nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "execution_ack", session: initial.session, sequence: initial.sequence });
    f.player.tickCallbackPhaseJson = () => JSON.stringify({ token: { sequence: "2" } });
    f.player.failCallbackPhaseJson = () => { failed += 1; };

    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    await nextMatching(f.control.port2, (message) => message.type === "error" && /opaque callback failed/.test(message.message));
    f.render.port2.postMessage({ type: "tick", timestamp: 32 });
    await turn();
    assert.equal(invocations, 1);
    assert.equal(failed, 1);
    assert.equal(discarded, 1, "failed Rust callback commit discards pending Python wrapper work");
    assert.equal(completed, 0, "failed Rust callback commit never finalizes wrapper work");
    endpoint.stop();
  } finally { f.close(); }
});

test("a rejected Rust callback commit discards wrapper work without finalizing it", async () => {
  let discarded = 0;
  let completed = 0;
  const f = fixture("transferable", async (phase) =>
    JSON.stringify({ token: phase.token, writes: [] }), null, {}, {
      complete: async () => { completed += 1; },
      discard: async () => { discarded += 1; },
    });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    const initial = await nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "execution_ack", session: initial.session, sequence: initial.sequence });
    f.player.tickCallbackPhaseJson = () => JSON.stringify({ token: { sequence: "3" } });
    f.player.commitCallbackPhaseJson = () => { throw new Error("Rust callback commit rejected"); };

    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    await nextMatching(
      f.control.port2,
      (message) => message.type === "error" && /Rust callback commit rejected/.test(message.message),
    );
    assert.equal(discarded, 1);
    assert.equal(completed, 0);
  } finally { endpoint?.stop(); f.close(); }
});

test("a typed callback-advance failure is surfaced once and never retried", async () => {
  let ticks = 0;
  const f = fixture("transferable", async () => {
    throw new Error("callback should not run after advance failure");
  });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    f.player.tickCallbackPhaseJson = () => {
      ticks += 1;
      throw new Error("unsupported required callback target");
    };

    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    await nextMatching(
      f.control.port2,
      (message) => message.type === "error" && /unsupported required callback target/.test(message.message),
    );
    f.render.port2.postMessage({ type: "tick", timestamp: 32 });
    await turn();

    assert.equal(ticks, 1);
  } finally { endpoint?.stop(); f.close(); }
});

test("full transport queues controls until a writable event without recursive draining", async () => {
  const f = fixture();
  try {
    const ready = next(f.control.port2);
    const endpoint = await f.attach();
    await ready;
    const initial = await nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.player.drainDeltaJson = () => f.player.initialDeltaJson();
    const tick = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    const second = await tick;
    const paused = request(f.control.port2, "pause", 8);
    await turn();
    f.render.port2.postMessage({ type: "execution_ack", session: initial.session, sequence: initial.sequence });
    assert.equal((await paused).playing, false);
    f.render.port2.postMessage({ type: "execution_ack", session: second.session, sequence: second.sequence });
    endpoint.stop();
  } finally { f.close(); }
});

test("stalled native-event queue rejects overflow and preserves accepted command order", async () => {
  const f = fixture();
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    const endpoint = await f.attach();
    await ready;
    const first = await initial;
    f.player.drainDeltaJson = () => f.player.initialDeltaJson();
    const tick = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    f.render.port2.postMessage({ type: "tick", timestamp: 16 });
    await tick;
    f.player.drainDeltaJson = () => null;
    const accepted = [];
    f.control.port2.on("message", (message) => {
      if (message.type === "native_event") accepted.push(message.requestId);
    });
    const rejected = nextMatching(f.control.port2, (message) => message.type === "error");
    for (let id = 1; id <= MAX_PENDING_SEMANTIC_CONTROLS + 1; id += 1) {
      f.control.port2.postMessage({
        channel: "noon.engine", protocolVersion: 1, type: "native_event", requestId: id,
        source: { kind: "control_commit", name: `control-${id}` },
      });
    }
    const overflow = await rejected;
    assert.equal(overflow.requestId, MAX_PENDING_SEMANTIC_CONTROLS + 1);
    assert.match(overflow.message, /control queue is full/);
    assert.deepEqual(accepted, []);
    const drained = nextMatching(f.control.port2,
      (message) => message.requestId === MAX_PENDING_SEMANTIC_CONTROLS);
    f.render.port2.postMessage({ type: "execution_ack", session: first.session, sequence: first.sequence });
    await drained;
    assert.deepEqual(accepted, Array.from({ length: MAX_PENDING_SEMANTIC_CONTROLS }, (_, index) => index + 1));
    assert.deepEqual(
      f.stats().nativeInputs.map(({ value }) => value.source.name),
      Array.from({ length: MAX_PENDING_SEMANTIC_CONTROLS }, (_, index) => `control-${index + 1}`),
    );
    endpoint.stop();
  } finally { f.close(); }
});


for (const stage of ["initial", "intermediate", "endpoint"]) {
  test(`renderer failure terminates ${stage} continuation once`, async () => {
    const failures = [];
    let completed = 0;
    let drives = 0;
    const f = fixture("transferable", null, {
      generation: 26,
      onComplete: () => { completed += 1; },
      onError: (generation, error) => { failures.push({ generation, error }); },
    });
    let endpoint;
    try {
      f.player.driveLiveSegmentFromWallTime = () => {
        drives += 1;
        return { callbackPhaseJson: null, reachedEndpoint: stage === "endpoint" };
      };
      f.player.drainDeltaJson = () => f.player.seekDeltaJson(0.5);
      if (stage === "initial") {
        const publication = nextMatching(f.render.port2, message => message.type === "execution_delta");
        endpoint = await f.attach();
        await publication;
      } else {
        endpoint = await attachPresented(f);
        const publication = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
        f.render.port2.postMessage({ type: "tick", timestamp: 1 });
        await publication;
      }
      const error = nextMatching(f.control.port2, (message) => message.type === "error");
      f.render.port2.postMessage({ type: "render_error", message: "upload failed" });
      await error;
      await turn();
      f.render.port2.postMessage({ type: "tick", timestamp: 2 });
      await turn();
      assert.equal(failures.length, 1);
      assert.equal(failures[0].generation, 26);
      assert.match(failures[0].error.message, /upload failed/);
      assert.equal(drives, stage === "initial" ? 0 : 1);
      assert.equal(completed, 0);
      assert.equal(f.stats().completedSegments, 0);
      assert.equal(f.stats().returned, 0);
      assert.equal(f.stats().stopped, 1);
    } finally { endpoint?.stop(); f.close(); }
  });
}


for (const mode of ["shared", "transferable"]) {
  test(`completed static input stays at authored zero without replay or source controls (${mode})`, async () => {
    const f = fixture(mode, null, null, { completedStaticSource: true });
    f.player.sealReplayForViewer = () => assert.fail("input owner cannot become immutable history");
    f.player.freshFiniteSourceDuration = () => assert.fail("no invented source duration");
    let endpoint;
    try {
      const ready = next(f.control.port2);
      endpoint = await f.attach();
      assert.equal((await ready).finiteSourceDuration, null);
      const state = await request(f.control.port2, "state", 1);
      assert.equal(state.time, 0);
      assert.equal(state.sourceExecution, "observed");
      assert.equal(state.sourcePlaybackControllable, false);
      assert.equal(state.replaySupported, false);
      assert.equal((await request(f.control.port2, "resume", 2)).playing, false);
      assert.equal((await request(f.control.port2, "pause", 3)).time, 0);
      for (const [index, type] of ["seek", "advance_to", "restart_playback", "set_loop_duration", "begin_finite_export"].entries()) {
        assert.equal((await request(f.control.port2, type, index + 4, { time: 1, duration: 1 })).type, "error");
      }
      assert.equal((await request(f.control.port2, "state", 10)).time, 0);
      assert.equal(f.stats().initialSnapshots, 1);
      assert.equal(f.stats().completedSegments, 0);
      assert.equal(f.stats().continuationDriveTimes.length, 0);
    } finally { endpoint?.stop(); f.close(); }
  });
}

test("completed source attachment publishes once without starting its old callback protocol", async () => {
  const f = fixture("transferable", () => assert.fail("completed source callback cannot restart"), {
    generation: 27, completed: true,
    onComplete: () => assert.fail("source is already complete"), onError: (_generation, error) => { throw error; },
  });
  f.player.initialCallbackPhaseJson = () => assert.fail("completed source cannot bootstrap another callback phase");
  f.player.sealReplayForViewer = () => { throw new Error("UnsupportedDomain"); };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach(); await ready;
    present(f.render.port2, await initial);
    const state = await request(f.control.port2, "state", 1);
    assert.equal(state.sourceExecution, "observed");
    assert.equal(state.sourcePlaybackControllable, false);
    assert.equal(state.replaySupported, false);
    assert.equal(state.playing, false);
    assert.equal((await request(f.control.port2, "resume", 2)).type, "error");
    assert.equal(f.player.isPlaying(), false);
    assert.equal(f.stats().completedSegments, 0);
    assert.equal(f.stats().initialSnapshots, 1);
    assert.equal(f.stats().continuationDriveTimes.length, 0);
  } finally { endpoint?.stop(); f.close(); }
});

for (const replaySupported of [true, false]) test(`source result waits for final edits before replay admission (${replaySupported})`, async () => {
  const diagnostics = [];
  let finishSegment;
  const finished = new Promise((resolve) => { finishSegment = resolve; });
  const f = fixture("transferable", null, {
    generation: 27, onComplete: finishSegment, onError: (_generation, error) => { throw error; },
  }, {}, { onExecutionDiagnostic: event => diagnostics.push(event) });
  if (!replaySupported) f.player.sealReplayForViewer = () => { throw new Error("UnsupportedDomain"); };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    const initialDelta = await initial;
    f.render.port2.postMessage({ type: "execution_ack", session: initialDelta.session, sequence: initialDelta.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: initialDelta.session, sequence: initialDelta.sequence });
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    await finished;
    assert.equal(f.stats().returned, 1);
    f.player.sectionsJson = () => '[{"name":"Tail","time":1}]';
    f.player.sectionStateJson = () => '{}';
    let dirty = true;
    f.player.drainDeltaJson = () => {
      if (!dirty) return null;
      dirty = false;
      return f.player.seekDeltaJson(1);
    };
    const changed = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
    let resultReady = false;
    const result = endpoint.publishContinuationResult(27).then(() => { resultReady = true; });
    const finalDelta = await changed;
    f.render.port2.postMessage({ type: "execution_ack", session: finalDelta.session, sequence: finalDelta.sequence });
    await turn();
    assert.equal(resultReady, false);
    assert.equal(f.stats().completedSources, 0, "transport acceptance cannot retake the completed owner");
    assert.equal(diagnostics.some(event => event.stage === "disposition"), false);
    assert.equal(finalDelta.sequence, initialDelta.sequence + 1);
    assert.equal(JSON.parse(decodeTransferableExecutionDelta(finalDelta).json).time, 1);
    f.render.port2.postMessage({ type: "execution_presented", session: finalDelta.session, sequence: finalDelta.sequence });
    await result;
    assert.equal(f.stats().completedSources, 1);
    assert.equal(diagnostics.at(-1).disposition, "observed-complete",
      "completed live execution stays observed even when final history can replay");
    assert.equal(diagnostics.at(-1).capabilities.replay, replaySupported);
    const state = await request(f.control.port2, "state", 899);
    assert.equal(state.replaySupported, replaySupported);
    assert.equal(state.sections[0].name, "Tail");
    const afterCompletion = await request(f.control.port2, "resume", 900);
    assert.equal(afterCompletion.type, replaySupported ? "resume" : "error");
    if (replaySupported) {
      assert.equal(afterCompletion.sourcePlaybackControllable, false);
      assert.equal(afterCompletion.playing, true);
      assert.equal((await request(f.control.port2, "seek", 901, { time: 0 })).time, 0);
    } else {
      assert.match(afterCompletion.message, /UnsupportedDomain/);
      assert.equal(f.player.isPlaying(), false);
    }
    assert.equal(f.stats().completedSegments, 1);
    assert.equal(f.stats().continuationDriveTimes.length, 1);
    assert.equal(f.stats().returned, 1);
    assert.equal(f.stats().resumed, 0);
    assert.equal(f.stats().initialSnapshots, 1);
  } finally { endpoint?.stop(); f.close(); }
});


for (const afterRetake of [false, true]) test(`stopping during source completion releases the actual owner (retaken=${afterRetake})`, async () => {
  let completed;
  const completion = new Promise(resolve => { completed = resolve; });
  const f = fixture("transferable", null, { generation: 28, onComplete: completed, onError() {} });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await attachPresented(f); await ready;
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    await completion;
    let dirty = afterRetake ? 2 : 1;
    f.player.drainDeltaJson = () => { if (!dirty) return null; dirty--; return f.player.seekDeltaJson(1); };
    const delta = nextMatching(f.render.port2, message => message.type === "execution_delta");
    const finishing = endpoint.publishContinuationResult(28);
    const rejected = assert.rejects(finishing, /stopped before renderer publication/);
    const final = await delta;
    if (afterRetake) {
      const tail = nextMatching(f.render.port2, message => message.type === "execution_delta");
      present(f.render.port2, final);
      await tail;
    }
    endpoint.stop(); await rejected;
    assert.equal(f.stats().completedSources, Number(afterRetake));
    assert.equal(f.stats().returned, afterRetake ? 2 : 1);
    assert.equal(f.stats().created, 1);
  } finally { endpoint?.stop(); f.close(); }
});

test("live state reports elapsed time without presenting a segment horizon as the total duration", async () => {
  const f = fixture("transferable", null, { generation: 81, onComplete() {}, onError() {} });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    assert.equal(f.context.liveHandoffDuration(), undefined, "a leased context must not be queried for its player duration");
    const before = await request(f.control.port2, "state", 501);
    assert.equal(before.durationSeconds, null);
    f.player.seekDeltaJson(0.4);
    const after = await request(f.control.port2, "state", 502);
    assert.equal(after.time, 0.4);
    assert.equal(after.durationSeconds, null);
    assert.deepEqual(f.stats().continuationDriveTimes, [], "observing progress must not schedule or drive animation");
  } finally { endpoint?.stop(); f.close(); }
});


for (const pacing of ["realtime", "external_samples"]) {
  test(`returned ${pacing} state cannot jump to the next unplayed segment endpoint`, async () => {
    let completed;
    const returned = new Promise((resolve) => { completed = resolve; });
    const f = fixture("transferable", null, {
      generation: 91,
      onComplete: completed,
      onError: (_generation, error) => { throw error; },
    }, { pacing });
    let endpoint;
    try {
      // Presentation acknowledgement is independent of playback-state reads.
      f.render.port2.on("message", (message) => {
        if (message.type !== "execution_delta") return;
        f.render.port2.postMessage({ type: "execution_ack", session: message.session, sequence: message.sequence });
        f.render.port2.postMessage({ type: "execution_presented", session: message.session, sequence: message.sequence });
      });
      const ready = next(f.control.port2);
      const activeWake = pacing === "realtime" ? nextMatching(f.render.port2, message =>
        message.type === "execution_wake" && message.cadence === "animation_frame") : null;
      endpoint = await f.attach();
      await ready;
      let sampled;
      if (pacing === "external_samples") {
        f.player.driveLiveSegmentToAuthoredTime = () => {
          f.player.seekDeltaJson(1);
          return { callbackPhaseJson: null, reachedEndpoint: true };
        };
        sampled = nextMatching(f.control.port2, (message) => message.requestId === 700);
        f.control.port2.postMessage({ channel: "noon.engine", protocolVersion: 1,
          type: "sample_to_authored_time", requestId: 700, time: 1 });
      } else {
        await activeWake;
        f.render.port2.postMessage({ type: "tick", timestamp: 1 });
      }
      await returned;
      const reads = f.stats().continuationDriveTimes.length;
      // Python has authored its next await but has not transferred the player.
      // Querying its horizon here used to publish 100 as the elapsed time.
      f.context.liveHandoffDuration = () => 100;
      const state = await request(f.control.port2, "state", 701);
      assert.equal(state.time, 1);
      assert.equal(state.playing, pacing === "realtime");
      assert.equal(state.durationSeconds, null);
      assert.equal(f.stats().continuationDriveTimes.length, reads);
      if (sampled) {
        f.context.liveHandoffDuration = () => 1;
        await endpoint.publishContinuationResult(91);
        const result = await sampled;
        assert.equal(result.time, 1);
        assert.equal(result.sourceCompleted, true);
      }
    } finally { endpoint?.stop(); f.close(); }
  });
}

// Source input observes its segment wake, including pure waits. It must not use
// the generic finite/looping wake instead. Cover each input/transport lane.
const continuationWakeInputCases = [
  ["native_state_input", {
    source: { kind: "control", name: "opacity" },
    value: { kind: "scalar", value: 0.75 },
  }],
  ["native_event", { source: { kind: "wheel" } }],
  ["browser_pointer_input", {
    kind: "move", surface_x: 200, surface_y: 100,
    viewport_width: 800, viewport_height: 400, view_revision: 0,
  }],
];

for (const [inputType, fields] of continuationWakeInputCases) {
  for (const cadence of ["animation_frame", "timer"]) {
    test(`native input preserves active continuation wake: ${inputType}/${cadence}`, { timeout: 5000 }, async () => {
      let completed;
      let failed;
      const completion = new Promise((resolve, reject) => { completed = resolve; failed = reject; });
      const f = fixture("transferable", null, {
        generation: 71,
        onComplete: completed,
        onError: (_generation, error) => failed(error),
      });
      let endpoint;
      let ordinaryReads = 0;
      let segmentReads = 0;
      let delay = 250;
      try {
        // Distinct finite and segment wake answers expose accidental routing.
        f.player.executionWake = () => {
          ordinaryReads += 1;
          return { cadence: "idle", timerAfterMilliseconds: undefined };
        };
        f.player.liveSegmentWake = () => {
          segmentReads += 1;
          return { cadence, timerAfterMilliseconds: cadence === "timer" ? delay : undefined };
        };
        const ready = next(f.control.port2);
        const initial = nextMatching(f.render.port2, (message) => message.type === "execution_delta");
        const initialWake = nextMatching(f.render.port2, (message) => message.type === "execution_wake");
        endpoint = await f.attach();
        await ready;
        assert.equal((await initialWake).cadence, "idle");
        const publication = await initial;
        const activeWake = nextMatching(f.render.port2, message =>
          message.type === "execution_wake" && message.cadence === cadence);
        f.render.port2.postMessage({ type: "execution_ack", session: publication.session, sequence: publication.sequence });
        f.render.port2.postMessage({ type: "execution_presented", session: publication.session, sequence: publication.sequence });
        await activeWake;

        const inputWake = nextMatching(f.render.port2, (message) => message.type === "execution_wake");
        const reply = await request(f.control.port2, inputType, 170, fields);
        assert.equal(reply.type, inputType, reply.message);
        const wake = await inputWake;
        assert.equal(wake.cadence, cadence, "input must not replace an active segment wake with idle");
        assert.equal(wake.timerAfterMilliseconds, cadence === "timer" ? delay : null);
        assert.equal(ordinaryReads, 0, "input cannot observe the ordinary playback clock during a lease");
        assert.equal(segmentReads, 2);
        assert.equal(f.stats().nativeInputs.length, 1);
        assert.equal(f.player.time(), 0, "input never advances authored time");
        assert.equal(f.stats().completedSegments, 0);
        assert.equal(f.stats().returned, 0);

        // The next due platform wake still reaches shared segment completion,
        // instead of requiring another input or an unrelated timer to unstick it.
        delay = 0;
        f.render.port2.postMessage({ type: "tick", timestamp: 1 });
        assert.equal(await completion, 71);
        assert.equal(f.stats().completedSegments, 1);
        assert.equal(f.stats().returned, 1);
        assert.equal(f.player.time(), 1);
      } finally { endpoint?.stop(); f.close(); }
    });
  }
}

test("external sample input never arms a realtime continuation wake", { timeout: 5000 }, async () => {
  const f = fixture("transferable", null, {
    generation: 72, onComplete: () => {}, onError: () => {},
  }, { pacing: "external_samples" });
  let endpoint;
  let wakeReads = 0;
  const wakes = [];
  try {
    f.player.executionWake = f.player.liveSegmentWake = () => {
      wakeReads += 1;
      return { cadence: "animation_frame" };
    };
    f.render.port2.on("message", (message) => {
      if (message.type === "execution_wake") wakes.push(message.cadence);
    });
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    let requestId = 180;
    for (const [inputType, fields] of continuationWakeInputCases) {
      const reply = await request(f.control.port2, inputType, requestId++, fields);
      assert.equal(reply.type, inputType, reply.message);
    }
    await turn();
    assert.deepEqual(wakes, ["idle"]);
    assert.equal(wakeReads, 0);
    assert.equal(f.player.time(), 0);
    assert.equal(f.stats().completedSegments, 0);
  } finally { endpoint?.stop(); f.close(); }
});

test("rejected continuation pointer input preserves its existing wake", { timeout: 5000 }, async () => {
  const f = fixture("transferable", null, {
    generation: 73, onComplete: () => {}, onError: () => {},
  });
  let endpoint;
  let ordinaryReads = 0;
  let segmentReads = 0;
  const wakes = [];
  try {
    f.player.executionWake = () => { ordinaryReads += 1; return { cadence: "idle" }; };
    f.player.liveSegmentWake = () => {
      segmentReads += 1;
      return { cadence: "timer", timerAfterMilliseconds: 250 };
    };
    f.player.submitBrowserPointerInputJson = () => { throw new Error("pointer rejected"); };
    f.render.port2.on("message", (message) => {
      if (message.type === "execution_wake") wakes.push(message.cadence);
    });
    const ready = next(f.control.port2);
    endpoint = await attachPresented(f);
    await ready;
    const reply = await request(f.control.port2, "browser_pointer_input", 190, continuationWakeInputCases[2][1]);
    assert.equal(reply.type, "error");
    assert.match(reply.message, /pointer rejected/);
    await turn();
    assert.deepEqual(wakes, ["idle", "timer"]);
    assert.equal(segmentReads, 1);
    assert.equal(ordinaryReads, 0);
    assert.equal(f.stats().nativeInputs.length, 0);
    assert.equal(f.player.time(), 0);
  } finally { endpoint?.stop(); f.close(); }
});


test("unavailable replay preserves final presentation and rejects transport commands", async () => {
  const f = fixture();
  f.player.sealReplayForViewer = () => { throw new Error("RetentionLimit"); };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach(); await ready;
    const observed = await request(f.control.port2, "state", 901);
    assert.equal(observed.replaySupported, false);
    assert.equal(observed.playing, false);
    assert.match(observed.replayUnavailable, /RetentionLimit/);
    for (const command of ["seek", "resume", "restart_playback"]) {
      const reply = await request(f.control.port2, command, 902, { time: 0 });
      assert.equal(reply.type, "error");
      assert.match(reply.message, /Replay unavailable/);
    }
  } finally { endpoint?.stop(); f.close(); }
});

test("source continuation never seals a still-growing execution plan", async () => {
  const f = fixture("transferable", null, { generation: 901, onComplete() {}, onError() {} });
  f.player.sealReplayForViewer = () => { throw new Error("must not seal source-owned playback"); };
  let endpoint;
  try { const ready = next(f.control.port2); endpoint = await f.attach(); await ready;
    assert.equal((await request(f.control.port2, "state", 903)).durationSeconds, null);
  } finally { endpoint?.stop(); f.close(); }
});

for (const [sealError, reason] of [
  ["Incomplete", "Incomplete"],
  ["UnsupportedDomain", "UnsupportedDomain"],
  ["UnrecordedInput", "UnrecordedInput"],
  ["RetentionLimit", "RetentionLimit"],
  ["replay unavailable: UnsupportedDomain", "UnsupportedDomain"],
  ["replay unavailable: RetentionLimit", "RetentionLimit"],
  ["replay unavailable: UnsupportedDomain: detail", "UnsupportedDomain: detail"],
]) {
  test(`replay rejection (${sealError}) preserves the normalized reason and paused forward observation`, async () => {
    const f = fixture();
    f.player.sealReplayForViewer = () => { throw new Error(sealError); };
    let seeks = 0;
    f.player.seekDeltaJson = () => { seeks += 1; throw new Error("forward controls must not seek"); };
    let ticks = 0;
    f.player.tickCallbackPhaseJson = () => { ticks += 1; return null; };
    f.render.port2.on("message", (message) => {
      if (message.type !== "execution_delta") return;
      f.render.port2.postMessage({ type: "execution_ack", session: message.session, sequence: message.sequence });
      f.render.port2.postMessage({ type: "execution_presented", session: message.session, sequence: message.sequence });
    });
    let endpoint;
    try {
      const ready = next(f.control.port2);
      endpoint = await f.attach(); await ready;
      const paused = await request(f.control.port2, "pause", 910);
      assert.equal(paused.type, "pause", paused.message);
      assert.equal(paused.playing, false);
      const first = await request(f.control.port2, "advance_to", 911, { time: 0.4 });
      assert.equal(first.type, "advance_to", first.message);
      assert.equal(first.time, 0.4);
      assert.equal(first.replaySupported, false);
      assert.equal(first.replayUnavailable, reason);
      // Forward validity is still decided by the player, not a second JS clock.
      for (const time of [0.2, -1, NaN, Infinity]) {
        const rejected = await request(f.control.port2, "advance_to", 912, { time });
        assert.equal(rejected.type, "error");
        assert.match(rejected.message, /invalid forward time/);
        assert.equal(f.player.time(), 0.4);
      }
      const second = await request(f.control.port2, "advance_to", 913, { time: 0.8 });
      assert.equal(second.time, 0.8);
      assert.equal(second.playing, false);
      for (const command of ["seek", "resume", "restart_playback", "set_loop_duration"]) {
        const rejected = await request(f.control.port2, command, 914, { time: 0, loopDurationSeconds: 4 });
        assert.equal(rejected.type, "error");
        assert.match(rejected.message, /Replay unavailable/);
      }
      f.render.port2.postMessage({ type: "tick", timestamp: 1000 });
      await turn(); await turn();
      assert.equal(f.player.time(), 0.8);
      assert.equal(ticks, 0, "denied replay must not restart through a renderer wake");
      assert.equal(seeks, 0);
      assert.equal(f.stats().created, 1);
    } finally { endpoint?.stop(); f.close(); }
  });
}

test("non-replayable callback observation still waits for matching renderer evidence", { timeout: 3000 }, async () => {
  let callbacks = 0;
  const f = fixture("transferable", async (phase) => {
    callbacks += 1;
    return JSON.stringify({ token: phase.token, writes: [] });
  });
  f.player.sealReplayForViewer = () => { throw new Error("Incomplete"); };
  let endpoint;
  try {
    const prepared = await prepareRendererObservationFixture(f, [
      { target: { slot: 4, generation: 2 } },
    ]);
    endpoint = prepared.endpoint;
    const { observationRequest, publicationMessage, advanced } = prepared.begin(920);
    // Surface an admission failure immediately instead of hanging on a missing publication.
    const [observation, publication] = await Promise.race([
      Promise.all([observationRequest, publicationMessage]),
      advanced.then((reply) => {
        assert.notEqual(reply.type, "error", reply.message);
        throw new Error("forward observation completed before its renderer evidence");
      }),
    ]);
    assert.equal(callbacks, 1);
    assert.equal(f.stats().committedPhases, 1);
    assert.equal(observation.session, publication.session);
    assert.equal(observation.sequence, publication.sequence);
    let settled = false;
    advanced.then(() => { settled = true; });
    f.render.port2.postMessage({ type: "execution_ack", session: publication.session, sequence: publication.sequence });
    f.render.port2.postMessage({ type: "execution_presented", session: publication.session, sequence: publication.sequence });
    await turn(); await turn();
    assert.equal(settled, false, "presentation alone cannot replace callback renderer evidence");
    const evidence = {
      outcome: "presented",
      publication: { session: publication.session, sequence: publication.sequence },
    };
    f.render.port2.postMessage({ type: "renderer_observation", ...evidence.publication, json: JSON.stringify(evidence) });
    const result = await advanced;
    assert.equal(result.type, "advance_to");
    assert.equal(result.time, 1);
    assert.equal(result.playing, false);
    assert.equal(result.replaySupported, false);
    assert.deepEqual(result.rendererObservation, evidence);
    assert.equal(callbacks, 1, "observation must not re-execute the callback");
  } finally { endpoint?.stop(); f.close(); }
});

test("real-time state observes the Rust wait clock without driving or publishing", async () => {
  const f = fixture();
  let endpoint;
  const observations = [];
  f.player.playbackTimeAt = now => { observations.push(now); return 0.75; };
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach(); await ready;
    const before = f.stats();
    const observed = await request(f.control.port2, "state", 900);
    assert.equal(observed.time, 0.75);
    assert.equal(f.player.time(), 0);
    assert.equal(observations.length, 1);
    assert.ok(Number.isFinite(observations[0]));
    assert.equal(f.stats().drained, before.drained);
    assert.deepEqual(f.stats().continuationDriveTimes, []);
    assert.deepEqual(f.stats().authoredSampleTimes, []);
  } finally { endpoint?.stop(); f.close(); }
});

test("pausing in a wait commits the observed time before freezing the replay clock", async () => {
  const f = fixture(); let endpoint;
  f.player.playbackTimeAt = () => f.player.isPlaying() ? 0.75 : f.player.time();
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach(); await ready;
    const paused = await request(f.control.port2, "pause", 901);
    assert.equal(paused.time, 0.75);
    assert.equal(paused.playing, false);
    assert.equal(f.player.time(), 0.75);
    assert.equal((await request(f.control.port2, "state", 902)).time, 0.75);
  } finally { endpoint?.stop(); f.close(); }
});


test("external-sample state never projects wall time", async () => {
  const f = fixture("transferable", null, { generation: 93, onComplete() {}, onError() {} }, { pacing: "external_samples" });
  let endpoint;
  f.player.playbackTimeAt = () => { throw new Error("unexpected wall-time projection"); };
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach(); await ready;
    f.player.seekDeltaJson(0.25);
    assert.equal((await request(f.control.port2, "state", 903)).time, 0.25);
    assert.deepEqual(f.stats().authoredSampleTimes, []);
  } finally { endpoint?.stop(); f.close(); }
});

test("seek acknowledgements retain the exact evaluated time", async () => {
  const f = fixture(); let endpoint;
  f.player.playbackTimeAt = () => { throw new Error("unexpected wall-time projection"); };
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach(); await ready;
    const result = await request(f.control.port2, "seek", 904, { time: 0.25 });
    assert.equal(result.time, 0.25);
    assert.ok(Number.isFinite(result.commandTiming.acceptedEpochMs));
    assert.equal(result.commandTiming.presentationSettledEpochMs, undefined,
      "nonblocking command acknowledgement does not claim a presentation before its receipt arrives");
    assert.deepEqual(result.commandPublication, { session: 7, sequence: 1, time: 0.25 });
  } finally { endpoint?.stop(); f.close(); }
});

test("unchanged observed controls require Rust no-change evidence before reusing a shown frame", async () => {
  const f = fixture(); let endpoint;
  let proof = { session: 7, sequence: 0, time: 0, publicationContext: { frameEpoch: "1" } };
  f.player.takeNoChangePresentationJson = () => JSON.stringify(proof);
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach(); await ready;
    present(f.render.port2, await initial);
    await turn();

    const paused = await request(f.control.port2, "pause", 905);
    assert.deepEqual(paused.commandPublication, { session: 7, sequence: 0, time: 0 });
    assert.equal(paused.presentationReceipt, undefined,
      "nonblocking no-change evidence does not claim a command-time renderer receipt");
    assert.equal(paused.commandTiming.presentationSettledEpochMs, undefined);

    proof = { ...proof, sequence: 99 };
    const resumed = await request(f.control.port2, "resume", 906);
    assert.equal(resumed.commandPublication, undefined, "a stale Rust proof cannot name the cached frame");
    assert.equal(resumed.presentationReceipt, undefined);
    assert.equal(resumed.commandTiming.presentationSettledEpochMs, undefined);
  } finally { endpoint?.stop(); f.close(); }
});


test("callback-stalled pointer controls keep bounded order and occurrence-local motion evidence", async () => {
  let release;
  let entered;
  const callbackStarted = new Promise(resolve => { entered = resolve; });
  const barrier = new Promise(resolve => { release = resolve; });
  const f = fixture("transferable", async phase => {
    entered();
    await barrier;
    return JSON.stringify({ token: phase.token, writes: [] });
  });
  let endpoint;
  try {
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    const first = await initial;
    f.render.port2.postMessage({ type: "execution_ack", session: first.session, sequence: first.sequence });
    f.player.tickCallbackPhaseJson = () => JSON.stringify({ token: { sequence: 1 }, time: 0 });
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    await callbackStarted;
    const inputs = Array.from({ length: MAX_PENDING_SEMANTIC_CONTROLS }, (_, i) => ({
      kind: i === 0 ? "press" : i === MAX_PENDING_SEMANTIC_CONTROLS - 1 ? "release" : "move",
      surface_x: i === 1 ? 700 : 20,
      surface_y: 40,
      viewport_width: 800, viewport_height: 400,
      button: i === 0 || i === MAX_PENDING_SEMANTIC_CONTROLS - 1 ? 0 : null,
      view_revision: 3,
      shift: i === 0, control: false, alt: false, meta: false,
    }));
    const replies = [];
    f.control.port2.on("message", message => {
      if (message.type === "browser_pointer_input") replies.push(message.requestId);
    });
    const overflow = nextMatching(f.control.port2, message => message.type === "error");
    for (let i = 0; i <= inputs.length; i += 1) {
      f.control.port2.postMessage({
        channel: "noon.engine", protocolVersion: 1, type: "browser_pointer_input",
        requestId: i, ...inputs[i % inputs.length],
      });
    }
    const rejection = await overflow;
    assert.equal(rejection.requestId, inputs.length);
    assert.match(rejection.message, /control queue is full/);
    assert.deepEqual(f.stats().nativeInputs, [], "input must not bypass the required callback barrier");
    assert.deepEqual(replies, []);
    const drained = nextMatching(f.control.port2, message => message.requestId === inputs.length - 1);
    release();
    await drained;
    assert.equal(f.stats().committedPhases, 1);
    assert.deepEqual(replies, inputs.map((_, i) => i));
    assert.deepEqual(f.stats().nativeInputs, inputs.map(value => ({ type: "pointer", value })));
    assert.equal(f.player.time(), 0, "delivery does not advance authored time");
  } finally { release(); endpoint?.stop(); f.close(); }
});

for (const transportMode of ["transferable", "shared"]) {
  test(`selection presentation uses ordinary ${transportMode} ordering while paused`, { timeout: 5000 }, async () => {
    const f = fixture(transportMode, null, null, { initiallyPaused: true });
    let endpoint;
    let reader;
    let sequence = 1;
    let pending = null;
    const deltas = [];
    const configurations = [];
    // This test doubles the Rust boundary, not picking or renderer semantics.
    const overlay = {
      geometry: { kind: "circle", radius: 1 },
      transform: { translation: { x: 0, y: 0 }, scale: { x: -2, y: 0.5 }, rotation: 0.7 },
    };
    f.player.setPointerFillSelection = value => { configurations.push(value); };
    f.player.drainDeltaJson = () => {
      if (pending === null) return null;
      const delta = pending;
      pending = null;
      return JSON.stringify(delta);
    };
    const receive = json => {
      const delta = JSON.parse(json);
      deltas.push(delta);
      f.render.port2.postMessage({ type: "execution_ack", session: 7, sequence: delta.sequence });
      f.render.port2.postMessage({ type: "transport_writable" });
      return true;
    };
    f.render.port2.on("message", message => {
      if (message.type === "transport_setup") {
        reader = new SharedExecutionDeltaReader(message.mailbox);
        reader.drain(receive);
      } else if (message.type === "shared_delta") reader.drain(receive);
      else if (message.type === "execution_delta") receive(decodeTransferableExecutionDelta(message).json);
    });
    const waitForDeltas = async count => {
      for (let n = 0; n < 50 && deltas.length < count; n += 1) await turn();
      assert.equal(deltas.length, count);
    };
    try {
      const ready = next(f.control.port2);
      endpoint = await f.attach();
      await ready;
      await waitForDeltas(1);
      assert.equal((await request(f.control.port2, "pointer_fill_selection", 1, { maxMovement: 4 })).type, "pointer_fill_selection");
      assert.deepEqual(configurations, [4]);
      assert.equal(deltas.length, 1, "configuration without an image change emits nothing");
      // Supply exact output from the mocked shared session after admission. JS
      // must forward this verbatim; it must not invent IDs, rows, or a new clock.
      pending = { channel: "noon.execution.retained", protocol_version: 28,
        session: 7, sequence: sequence++, snapshot: false, time: 0,
        objects: [], selection_overlay: overlay };
      const selected = await request(f.control.port2, "browser_pointer_input", 2, { kind: "release" });
      assert.equal(selected.type, "browser_pointer_input");
      await waitForDeltas(2);
      assert.deepEqual(deltas[1].selection_overlay, overlay);
      assert.deepEqual(deltas[1].objects, []);
      assert.equal(selected.time, 0);
      assert.equal(selected.playing, false);
      pending = { channel: "noon.execution.retained", protocol_version: 28,
        session: 7, sequence: sequence++, snapshot: false, time: 0, objects: [] };
      const cleared = await request(f.control.port2, "pointer_fill_selection", 3, { maxMovement: null });
      assert.equal(cleared.type, "pointer_fill_selection");
      await waitForDeltas(3);
      assert.deepEqual(configurations, [4, null]);
      assert.deepEqual(deltas.map(d => d.sequence), [0, 1, 2]);
      assert.equal(deltas[2].selection_overlay, undefined);
      assert.deepEqual(deltas.map(d => d.time), [0, 0, 0]);
      assert.equal(cleared.playing, false);
      assert.equal(f.stats().continuationDriveTimes.length, 0);
    } finally { endpoint?.stop(); f.close(); }
  });
}

test("selection configuration rejection does not drain or replace the current wake", { timeout: 5000 }, async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  let endpoint;
  let calls = 0;
  f.player.setPointerFillSelection = () => { calls += 1; throw new Error("required callback barrier"); };
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    const before = f.stats();
    for (const [index, maxMovement] of [undefined, -1, Infinity, NaN, "4", {}, true].entries()) {
      const response = await request(f.control.port2, "pointer_fill_selection", index + 10, { maxMovement });
      assert.equal(response.type, "error");
      assert.match(response.message, /selection tolerance/);
    }
    assert.equal(calls, 0, "malformed transport never reaches Rust");
    const response = await request(f.control.port2, "pointer_fill_selection", 20, { maxMovement: 4 });
    assert.equal(response.type, "error");
    assert.match(response.message, /required callback barrier/);
    assert.equal(calls, 1);
    assert.equal(f.stats().drained, before.drained);
    assert.equal(f.stats().executionWakeTimes.length, before.executionWakeTimes.length);
    assert.equal(f.player.time(), 0);
  } finally { endpoint?.stop(); f.close(); }
});

for (const cancelFails of [false, true]) {
  test(`worker receipt invalidations retain the acknowledged frame behind backpressure${cancelFails ? " and stop on cancellation failure" : ""}`, async () => {
    const f = fixture();
    let endpoint;
    const calls = [];
    try {
      f.player.notePointerPresentationJson = (json) => {
        calls.push(["presented", JSON.parse(json).presentation]);
        return true;
      };
      f.player.invalidatePointerPresentationJson = (json) => {
        calls.push(["cancel", JSON.parse(json).presentation]);
        if (cancelFails) throw new Error("guarded cancellation failed");
        return true;
      };
      const ready = next(f.control.port2);
      const initial = nextMatching(f.render.port2, m => m.type === "execution_delta");
      endpoint = await f.attach();
      await ready;
      const first = await initial;
      const receiptA = { session: first.session, sequence: first.sequence, presentation: 1, view_revision: 1 };
      const acknowledged = nextMatching(f.control.port2, m => m.type === "pointer_presented");
      f.render.port2.postMessage({ type: "execution_presented", session: first.session, sequence: first.sequence, pointerReceipt: receiptA });
      await acknowledged;
      const secondDelta = nextMatching(f.render.port2, m => m.type === "execution_delta");
      await request(f.control.port2, "seek", 401, { time: 0.5 });
      const second = await secondDelta;
      // Both consumed acknowledgements are withheld, so lifecycle cleanup must
      // stay ordered behind the existing transport boundary rather than recurse.
      const receiptB = { ...receiptA, sequence: second.sequence, presentation: 2 };
      const invalidatedB = nextMatching(f.control.port2, m =>
        m.type === "pointer_presentation_invalidated" && m.receipt.presentation === 2);
      f.render.port2.postMessage({ type: "pointer_presentation_invalidated", receipt: receiptA });
      f.render.port2.postMessage({ type: "execution_presented", session: second.session, sequence: second.sequence, pointerReceipt: receiptB });
      f.render.port2.postMessage({ type: "pointer_presentation_invalidated", receipt: receiptB });
      await invalidatedB;
      assert.deepEqual(calls, [["presented", 1]], "repaint acknowledgement waits for old contact cleanup");
      const failure = cancelFails
        ? nextMatching(f.control.port2, m => m.type === "error" && /guarded cancellation failed/.test(m.message))
        : null;
      f.render.port2.postMessage({ type: "execution_ack", session: first.session, sequence: first.sequence });
      if (failure) await failure;
      else {
        // A later render-port message is an ordered fence after writable delivery.
        const receiptC = { ...receiptB, presentation: 3 };
        const recovered = nextMatching(f.control.port2, m =>
          m.type === "pointer_presented" && m.receipt.presentation === 3);
        f.render.port2.postMessage({ type: "execution_presented", session: second.session, sequence: second.sequence, pointerReceipt: receiptC });
        await recovered;
      }
      assert.deepEqual(calls, cancelFails
        ? [["presented", 1], ["cancel", 1]]
        : [["presented", 1], ["cancel", 1], ["presented", 3]],
      "cancel frame A, never acknowledge already-invalidated frame B");
      assert.equal(f.stats().stopped, cancelFails ? 1 : 0);
    } finally { endpoint?.stop(); f.close(); }
  });
}

for (const [width, height] of [[0, 0], [0, 400], [800, 0]]) {
  test(`unavailable pointer view ${width}x${height} cannot block registration or reveal`, async () => {
    const f = fixture();
    let endpoint, watchdog;
    try {
      f.player.setBrowserPointerViewJson = () => {};
      f.player.drainDeltaJson = () => f.player.seekDeltaJson(f.player.time());
      const ready = next(f.control.port2);
      const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
      endpoint = await f.attach(); await ready;
      const first = await initial;
      f.render.port2.postMessage({ type: "execution_ack", session: first.session, sequence: first.sequence });
      f.render.port2.postMessage({ type: "execution_presented", session: first.session, sequence: first.sequence });
      const hidden = nextMatching(f.render.port2, message => message.type === "execution_delta");
      const registered = nextMatching(f.control.port2, message => message.requestId === 501);
      f.control.port2.postMessage({ channel: "noon.engine", protocolVersion: 1,
        type: "browser_pointer_view", requestId: 501, view: { revision: 1, width, height } });
      const hiddenDelta = await hidden;
      // Consumption can succeed while a zero-sized surface cannot present.
      f.render.port2.postMessage({ type: "execution_ack", session: hiddenDelta.session, sequence: hiddenDelta.sequence });
      const reply = await Promise.race([registered, new Promise((_, reject) => {
        watchdog = setTimeout(() => reject(new Error("unavailable view registration waited for impossible presentation")), 1000);
      })]);
      clearTimeout(watchdog);
      assert.equal(reply.type, "browser_pointer_view");
      const visible = nextMatching(f.render.port2, message => message.type === "execution_delta");
      const revealed = nextMatching(f.control.port2, message => message.requestId === 502);
      f.control.port2.postMessage({ channel: "noon.engine", protocolVersion: 1,
        type: "browser_pointer_view", requestId: 502, view: { revision: 2, width: 800, height: 400 } });
      const visibleDelta = await visible;
      f.render.port2.postMessage({ type: "execution_ack", session: visibleDelta.session, sequence: visibleDelta.sequence });
      f.render.port2.postMessage({ type: "execution_presented", session: visibleDelta.session, sequence: visibleDelta.sequence });
      assert.equal((await revealed).type, "browser_pointer_view");
      assert.equal(f.player.time(), 0);
    } finally { clearTimeout(watchdog); endpoint?.stop(); f.close(); }
  });
}

for (const outcome of [true, false, undefined]) {
  test(`worker inspection control preserves shared acceptance ${String(outcome)} and never advances authored time`, async () => {
    const f = fixture(); let endpoint; const calls = [];
    f.player.scrollInspectionViewJson = json => { calls.push(JSON.parse(json)); return outcome; };
    try {
      const ready = next(f.control.port2); endpoint = await f.attach(); await ready;
      const input = { view_revision: 1, viewport_width: 800, viewport_height: 400,
        surface_x: 400, surface_y: 200, delta_pixels: -100 };
      const presentation = { session: 7, sequence: 0, presentation: 1, view_revision: 1 };
      const result = await request(f.control.port2, "inspection_scroll", 991, { input, presentation });
      assert.equal(result.type, "inspection_scroll");
      assert.equal(result.inspectionScrollChanged, outcome ?? null);
      assert.deepEqual(calls, [{ ...input, presentation }]);
      assert.equal(result.time, 0);
      assert.deepEqual(f.stats().nativeInputs, [], "inspection must not also emit a semantic wheel occurrence");
    } finally { endpoint?.stop(); f.close(); }
  });
}

test("worker inspection errors retain their cause without admitting or resuming execution", async () => {
  const f = fixture(); let endpoint;
  f.player.scrollInspectionViewJson = () => { throw new Error("required callback pending"); };
  try {
    const ready = next(f.control.port2); endpoint = await f.attach(); await ready;
    const result = await request(f.control.port2, "inspection_scroll", 992, { input: {}, presentation: null });
    assert.equal(result.type, "error"); assert.match(result.message, /required callback pending/);
    assert.equal(f.player.time(), 0); assert.equal(f.stats().completedSegments, 0);
  } finally { endpoint?.stop(); f.close(); }
});


test("non-replayable paused scenes drive native interaction wakes and settle", { timeout: 3000 }, async () => {
  const f = fixture();
  f.player.sealReplayForViewer = () => { throw new Error("UnsupportedDomain"); };
  let active = false, ticks = 0;
  f.player.executionWake = () => ({ presentNow: false, cadence: active ? "animation_frame" : "idle" });
  f.player.submitBrowserPointerInputJson = () => { active = true; return true; };
  f.player.tickCallbackPhaseJson = () => { ticks++; active = false; return null; };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach(); await ready;
    const inputWake = nextMatching(f.render.port2, message => message.type === "execution_wake" && message.cadence === "animation_frame");
    const response = await request(f.control.port2, "browser_pointer_input", 991, { input: {} });
    assert.equal(response.pointerInputAccepted, true);
    assert.equal(response.replaySupported, false);
    assert.equal(response.playing, false);
    await inputWake;
    const idle = nextMatching(f.render.port2, message => message.type === "execution_wake" && message.cadence === "idle");
    f.render.port2.postMessage({ type: "tick", timestamp: 1000 });
    await idle;
    assert.equal(ticks, 1);
    assert.equal(f.player.time(), 0, "interaction must not advance authored time");
    assert.equal(f.player.isPlaying(), false);
    f.render.port2.postMessage({ type: "tick", timestamp: 1016 });
    await turn(); await turn();
    assert.equal(ticks, 1, "settled runtime ignores a stale platform wake");
    const rejected = await request(f.control.port2, "seek", 992, { time: 0 });
    assert.equal(rejected.type, "error");
    assert.match(rejected.message, /Replay unavailable/);
  } finally { endpoint?.stop(); f.close(); }
});

test("finite completion probes use the Rust target and await its matching presentation", async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  const requested = 2 + 1e-9;
  f.player.freshFiniteSourceDuration = () => 1.125;
  f.player.finiteSourceProbeJson = time => {
    assert.equal(time, requested);
    assert.equal(f.player.time(), 0, "querying the source bound must not advance");
    return JSON.stringify({ targetTime: 1.125, sourceCompleted: true });
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    assert.equal((await ready).finiteSourceDuration, 1.125);
    const first = await initial;
    present(f.render.port2, first);
    f.player.drainDeltaJson = () => f.player.initialDeltaJson();
    const publication = nextMatching(f.render.port2, message => message.type === "execution_delta");
    let settled = false;
    const result = request(f.control.port2, "advance_to", 1001, {
      time: requested, stopAtSourceCompletion: true,
    }).then(value => { settled = true; return value; });
    const delta = await publication;
    present(f.render.port2, first);
    await turn();
    assert.equal(settled, false, "the prior picture cannot acknowledge the endpoint");
    assert.equal(f.player.time(), 1.125, "host forwards Rust's target unchanged");
    present(f.render.port2, delta);
    const completed = await result;
    assert.equal(completed.time, 1.125);
    assert.equal(completed.sourceCompleted, true);
    assert.equal(f.stats().created, 1);
    assert.equal(f.stats().returned, 0);
  } finally { endpoint?.stop(); f.close(); }
});

for (const replaySupported of [true, false]) test(`finite audio diagnostics wait for playback completion (replay=${replaySupported})`, async () => {
  const events = [], f = fixture("transferable", null, null, {}, { onExecutionDiagnostic: event => events.push(event) });
  let time = 0, endpoint;
  Object.assign(f.player, { hasAudio: () => true, finiteAudioDuration: () => 2,
    audioResourceBundleBytes: () => new Uint8Array([2]), time: () => time, playbackTimeAt: () => time,
    sealReplayForViewer() { if (!replaySupported) throw new Error("replay unavailable"); } });
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    assert.deepEqual(events.map(event => event.stage), ["attached", "terminal-adopted"]);
    assert.equal(events[0].capabilities.audio, true);
    assert.equal(events[0].capabilities.commands.includes("loop"), false);
    await request(f.control.port2, "state", 1);
    assert.equal(events.some(event => event.stage === "disposition"), false,
      "source cleanup and a paused audio start do not complete playback");
    time = 2;
    await request(f.control.port2, "state", 2); await request(f.control.port2, "state", 3);
    assert.equal(events.filter(event => event.stage === "disposition").length, 1);
    assert.equal(events.at(-1).disposition, "finite-complete");
  } finally { endpoint?.stop(); f.close(); }
});

test("finite audio prepares silently and anchors resume/seek only after matching presentation", async () => {
  const f = fixture();
  f.player.hasAudio = () => true;
  f.player.finitePlaybackDuration = () => 2;
  f.player.sectionsJson = () => JSON.stringify([{ index: 0, name: "Opening", time: 0 }]);
  f.player.sectionStateJson = () => JSON.stringify({ current: 0, previous: null, next: null });
  f.player.audioResourceBundleBytes = () => new Uint8Array([2, 3, 4]);
  f.player.audioAnchorJson = sampledEpochMs => JSON.stringify({
    session: 7, time: f.player.time(), playing: f.player.isPlaying(), sampledEpochMs,
  });
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    const prepared = await ready;
    assert.equal(prepared.playing, false);
    assert.equal(prepared.hasAudio, true);
    assert.deepEqual(prepared.audioResources, new Uint8Array([2, 3, 4]));
    assert.deepEqual(prepared.sections, [{ index: 0, name: "Opening", time: 0 }]);
    let settled = false;
    const resumed = request(f.control.port2, "resume", 1).then(result => { settled = true; return result; });
    await turn();
    assert.equal(settled, false, "an unpresented first picture cannot start audio");
    present(f.render.port2, await initial);
    const playing = await resumed;
    assert.equal(playing.audioAnchor.playing, true);
    assert.equal(playing.audioAnchor.time, 0);
    assert.ok(Number.isFinite(playing.audioAnchor.sampledEpochMs));
    assert.ok(Number.isFinite(playing.commandTiming.acceptedEpochMs));
    assert.equal(playing.commandTiming.presentationSettledEpochMs, undefined,
      "resume does not reuse a prior frame without Rust no-change proof");
    assert.equal(playing.presentationReceipt, undefined);
    const changed = nextMatching(f.render.port2, message => message.type === "execution_delta");
    settled = false;
    const seeking = request(f.control.port2, "seek", 2, { time: 1.25 }).then(result => { settled = true; return result; });
    const delta = await changed;
    await turn();
    assert.equal(settled, false, "seek must wait for the selected picture");
    assert.equal(f.player.isPlaying(), false, "clock stays pinned during seek presentation");
    present(f.render.port2, delta);
    const sought = await seeking;
    assert.equal(sought.audioAnchor.time, 1.25);
    assert.equal(sought.audioAnchor.playing, true);
    assert.ok(sought.commandTiming.presentationSettledEpochMs >= sought.commandTiming.acceptedEpochMs);
    assert.deepEqual(sought.presentationReceipt, { session: 7, sequence: delta.sequence,
      time: 1.25, unchanged: false });
    assert.equal((await request(f.control.port2, "state", 3)).presentationReceipt, undefined);
    await request(f.control.port2, "pause", 4);
    const paused = await request(f.control.port2, "state", 5);
    assert.equal(paused.presentationReceipt?.sequence, delta.sequence);
    assert.equal(paused.presentationReceipt?.time, 1.25);
    assert.equal(f.stats().created, 1, "the original player remains sole execution owner");
  } finally { endpoint?.stop(); f.close(); }
});

function sceneControlFixture(audio = true) {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  let pending = null, nextAction = null, sequence = 0n, accepted = true;
  const input = f.player.submitBrowserPointerInputJson;
  f.player.submitBrowserPointerInputJson = json => {
    input(json);
    if (accepted && nextAction !== null) {
      pending = { sequence: String(++sequence), action: nextAction };
      nextAction = null;
    }
    return accepted;
  };
  f.player.pendingSceneControlJson = () => pending === null ? undefined : JSON.stringify(pending);
  f.player.takeSceneControl = value => {
    if (pending === null || value !== BigInt(pending.sequence)) return undefined;
    const action = pending.action;
    pending = null;
    return action;
  };
  f.player.cancelSceneControl = () => { pending = null; };
  f.player.finitePlaybackDuration = () => 2;
  f.player.sectionsJson = () => JSON.stringify([
    { index: 0, name: "Opening", time: 0 }, { index: 1, name: "Example", time: 1 },
  ]);
  f.player.sectionStateJson = time => JSON.stringify({
    previous: time > 0 ? 0 : null, next: time < 1 ? 1 : null,
  });
  f.player.seekSectionDeltaJson = previous => f.player.seekDeltaJson(previous ? 0 : 1);
  if (audio) {
    f.player.hasAudio = () => true;
    f.player.audioResourceBundleBytes = () => new Uint8Array([2, 3]);
    f.player.audioAnchorJson = sampledEpochMs => JSON.stringify({
      session: 7, time: f.player.time(), playing: f.player.isPlaying(), sampledEpochMs,
    });
  }
  return { ...f,
    arm(action, admit = true) { nextAction = action; accepted = admit; },
    pending: () => pending,
    async attachPresented() {
      const ready = next(f.control.port2);
      const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
      const endpoint = await f.attach();
      await ready;
      present(f.render.port2, await initial);
      await turn();
      return endpoint;
    },
    pointer(id) {
      return request(f.control.port2, "browser_pointer_input", id, { input: { kind: "release" } });
    },
  };
}

test("scene Play retains only its Rust receipt across device unlock and hover cannot redeliver it", async () => {
  const f = sceneControlFixture();
  let endpoint;
  try {
    endpoint = await f.attachPresented();
    f.arm("toggle_playback");
    const clicked = await f.pointer(1);
    assert.deepEqual(clicked.sceneControl, { sequence: "1", action: "toggle_playback" });
    assert.equal(clicked.playing, false);
    assert.equal(clicked.audioAnchor, undefined);
    const moved = await f.pointer(2);
    assert.equal(moved.sceneControl, undefined, "unchanged pending receipt is not a new action");
    const wrong = await request(f.control.port2, "scene_control", 3, { sequence: "0" });
    assert.equal(wrong.sceneControlApplied, false);
    assert.equal(f.pending().sequence, "1", "an old completion cannot consume a newer receipt");
    const completed = await request(f.control.port2, "scene_control", 4, { sequence: "1" });
    assert.equal(completed.sceneControlApplied, true);
    assert.equal(completed.sceneControlAction, "toggle_playback");
    assert.equal(completed.playing, true);
    assert.equal(completed.audioAnchor.playing, true);
    assert.equal(f.pending(), null);
    assert.equal(f.stats().created, 1);
  } finally { endpoint?.stop(); f.close(); }
});

test("scene sections wait for their picture, preserve playing state, and mute leaves the anchor alone", async () => {
  const f = sceneControlFixture();
  let endpoint;
  try {
    endpoint = await f.attachPresented();
    await request(f.control.port2, "resume", 1);
    f.arm("next_section");
    const changed = nextMatching(f.render.port2, message => message.type === "execution_delta");
    let settled = false;
    const clicked = f.pointer(2).then(result => { settled = true; return result; });
    const delta = await changed;
    await turn();
    assert.equal(settled, false);
    assert.equal(f.player.isPlaying(), false, "clock is pinned until the target picture presents");
    present(f.render.port2, delta);
    const sought = await clicked;
    assert.equal(sought.sceneControlApplied, true);
    assert.equal(sought.time, 1);
    assert.equal(sought.playing, true);
    assert.equal(sought.audioAnchor.time, 1);
    assert.equal(sought.audioAnchor.playing, true);
    f.arm("toggle_audio_muted");
    const muted = await f.pointer(3);
    assert.equal(muted.sceneControlAction, "toggle_audio_muted");
    assert.equal(muted.sceneControlApplied, true);
    assert.equal(muted.audioAnchor, undefined, "viewer mute must not restart the source");
    assert.equal(muted.time, 1);
    assert.equal(muted.playing, true);
  } finally { endpoint?.stop(); f.close(); }
});

test("a finite scene without audio can resume, navigate paused, and restart from completion", async () => {
  const f = sceneControlFixture(false);
  let endpoint;
  try {
    endpoint = await f.attachPresented();
    f.arm("toggle_playback");
    const played = await f.pointer(1);
    assert.equal(played.sceneControlApplied, true);
    assert.equal(played.sceneControl, undefined, "silent scenes do not await an audio unlock");
    assert.equal(played.playing, true);
    await request(f.control.port2, "pause", 2);
    f.arm("next_section");
    const changed = nextMatching(f.render.port2, message => message.type === "execution_delta");
    const seeking = f.pointer(3);
    present(f.render.port2, await changed);
    const sought = await seeking;
    assert.equal(sought.time, 1);
    assert.equal(sought.playing, false);
    const endpointDelta = nextMatching(f.render.port2, message => message.type === "execution_delta");
    await request(f.control.port2, "seek", 4, { time: 2 });
    present(f.render.port2, await endpointDelta);
    f.arm("toggle_playback");
    const restartedDelta = nextMatching(f.render.port2, message => message.type === "execution_delta");
    let settled = false;
    const restarting = f.pointer(5).then(result => { settled = true; return result; });
    const delta = await restartedDelta;
    await turn();
    assert.equal(settled, false, "restart must present time zero before resuming");
    present(f.render.port2, delta);
    const restarted = await restarting;
    assert.equal(restarted.time, 0);
    assert.equal(restarted.playing, true);
  } finally { endpoint?.stop(); f.close(); }
});

test("superseding transport and exact-sequence cancellation cannot revive pending scene Play", async () => {
  const f = sceneControlFixture();
  let endpoint;
  try {
    endpoint = await f.attachPresented();
    f.arm("toggle_playback");
    await f.pointer(1);
    await request(f.control.port2, "pause", 2);
    const retired = await request(f.control.port2, "scene_control", 3, { sequence: "1" });
    assert.equal(retired.sceneControlApplied, false);
    assert.equal(retired.playing, false);
    f.arm("toggle_playback");
    await f.pointer(4);
    await request(f.control.port2, "scene_control", 5, { sequence: "1", cancel: true });
    assert.equal(f.pending().sequence, "2");
    const canceled = await request(f.control.port2, "scene_control", 6, { sequence: "2", cancel: true });
    assert.equal(canceled.sceneControlApplied, false);
    assert.equal(f.pending(), null);
    const stale = await request(f.control.port2, "scene_control", 7, { sequence: "2" });
    assert.equal(stale.playing, false);
    assert.equal(stale.audioAnchor, undefined);
    for (const sequence of [2, "-1", "01", "18446744073709551616"]) {
      const invalid = await request(f.control.port2, "scene_control", 8, { sequence });
      assert.equal(invalid.type, "error");
      assert.match(invalid.message, /exact input sequence/);
    }
    f.arm("toggle_playback", false);
    const rejected = await f.pointer(9);
    assert.equal(rejected.pointerInputAccepted, false);
    assert.equal(rejected.sceneControl, undefined);
    assert.equal(rejected.sceneControlApplied, undefined);
  } finally { endpoint?.stop(); f.close(); }
});

test("finite export retains presentation barriers and rejects competing controls", async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  let active = false, acknowledged = 0, advances = 0, dirty = false;
  const observation = () => ({ requested_time: acknowledged ? 1.5 : 1, published_time: 1,
    publication: { scene_revision: "1", execution_revision: "2", frame_epoch: "3" } });
  f.player.finiteExportActive = () => active;
  f.player.beginFiniteExportJson = () => { active = true; return JSON.stringify({ audio: false }); };
  f.player.finiteExportStatusJson = () => JSON.stringify({ kind: "needs_sample", requested_time: acknowledged ? 1.5 : 1, target_time: 1 });
  f.player.observeFiniteExportJson = () => JSON.stringify({ kind: "sample", observation: observation(), frame: { held: acknowledged > 0 } });
  f.player.acknowledgeFiniteExportJson = value => {
    assert.deepEqual(JSON.parse(value), observation());
    acknowledged += 1;
    return JSON.stringify({ kind: "needs_sample", requested_time: 1.5, target_time: 1 });
  };
  f.player.cancelFiniteExport = () => { active = false; };
  const advance = f.player.advanceForwardToCallbackPhaseJson;
  f.player.advanceForwardToCallbackPhaseJson = time => { advances += 1; dirty = true; return advance(time); };
  f.player.drainDeltaJson = () => { if (!dirty) return null; dirty = false; return f.player.initialDeltaJson(); };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    await ready;
    present(f.render.port2, await initial);
    await request(f.control.port2, "begin_finite_export", 1, { frameOptions: {} });
    const denied = await request(f.control.port2, "resume", 2);
    assert.equal(denied.type, "error");
    assert.match(denied.message, /finite export owns paused execution/);
    assert.equal(f.player.isPlaying(), false);
    const changed = nextMatching(f.render.port2, message => message.type === "execution_delta");
    let settled = false;
    const sampling = request(f.control.port2, "sample_finite_export", 3).then(value => { settled = true; return value; });
    const delta = await changed;
    await turn();
    assert.equal(settled, false, "pixel consumers wait for the exact retained publication");
    present(f.render.port2, delta);
    const sampled = await sampling;
    assert.equal(sampled.finiteExport.frame.held, false);
    await request(f.control.port2, "acknowledge_finite_export", 4, { observation: sampled.finiteExport.observation });
    const held = await request(f.control.port2, "sample_finite_export", 5);
    assert.equal(held.finiteExport.frame.held, true);
    assert.equal(advances, 1, "a terminal held frame reuses the same publication epoch");
    await request(f.control.port2, "cancel_finite_export", 6);
    assert.equal(active, false);
  } finally { endpoint?.stop(); f.close(); }
});

test("endpoint stop cancels pending scene Play before returning or retiring its owner", async () => {
  const f = fixture();
  let pending = { sequence: "17", action: "toggle_playback" };
  const order = [];
  f.player.cancelSceneControl = () => { order.push("cancel"); pending = null; };
  const returnPlayer = f.context.returnExecutionPlayer;
  f.context.returnExecutionPlayer = (player) => {
    assert.equal(pending, null, "a returned player must not retain deferred Play");
    order.push("return");
    returnPlayer(player);
  };
  f.context.retireExecutionSource = () => {
    assert.equal(pending, null);
    order.push("retire");
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    endpoint.stop({ retireSource: true });
    assert.deepEqual(order, ["cancel", "return", "retire"]);
    assert.equal(f.stats().returnedPlayer, f.player);
    assert.equal(f.stats().stopped, 1);
  } finally { f.close(); }
});

test("rejected discard keeps its exact owner but never its cancelled scene Play", async () => {
  const continuation = { generation: 12, onComplete() { assert.fail("must not complete"); } };
  const f = fixture("transferable", null, continuation);
  let pending = { sequence: "17", action: "toggle_playback" };
  let cancellations = 0, attempts = 0;
  f.player.cancelSceneControl = () => { cancellations += 1; pending = null; };
  const discard = f.context.discardExecutionPlayer;
  const failure = new Error("shared source retirement rejected");
  failure.takePlayer = () => f.player;
  f.context.discardExecutionPlayer = (player) => {
    assert.equal(player, f.player);
    assert.equal(pending, null, "even a rejected exit must cancel deferred Play");
    if (attempts++ === 0) throw failure;
    discard(player);
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    endpoint = await f.attach();
    await ready;
    assert.throws(() => endpoint.stop(), error => error === failure);
    assert.equal(f.stats().stopped, 0);
    assert.equal(f.stats().discarded, 0);
    assert.equal(pending, null);
    endpoint.stop();
    assert.equal(cancellations, 2);
    assert.equal(attempts, 2);
    assert.equal(f.stats().discarded, 1);
    assert.equal(f.stats().returned, 0);
    assert.equal(f.stats().completedSegments, 0);
    assert.equal(f.stats().stopped, 1);
  } finally { f.close(); }
});

test("source effect preparation publishes only after GPU readiness and waits for retention", { timeout: 5000 }, async () => {
  let complete;
  const completed = new Promise(resolve => { complete = resolve; });
  const f = fixture("transferable", null, { generation: 9, onComplete: complete, onError: assert.fail });
  let endpoint, published = 0;
  f.context.publishPreparedEffects = () => { published++; };
  f.context.drainReturnedPublicationJson = () => f.player.seekDeltaJson(f.player.time());
  f.context.effectPreparationResources = () => new Uint8Array([1]);
  const staged = {};
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, m => m.type === "execution_delta");
    endpoint = await f.attach(); await ready;
    const first = await initial;
    f.render.port2.postMessage({ type: "execution_presented", session: 7, sequence: first.sequence });
    f.render.port2.postMessage({ type: "tick", timestamp: 1 });
    await completed;

    let requestReady = nextMatching(f.render.port2, m => m.type === "prepare_effect_programs");
    const failed = assert.rejects(endpoint.prepareSourceEffects(9, staged), /compiler failed/);
    let resource = await requestReady;
    assert.equal(published, 0);
    f.render.port2.postMessage({ type: "effect_programs_prepared", session: 7, requestId: resource.requestId, error: "compiler failed" });
    await failed;
    assert.equal(published, 0, "failed device work cannot publish CPU state");

    requestReady = nextMatching(f.render.port2, m => m.type === "prepare_effect_programs");
    const deltaReady = nextMatching(f.render.port2, m => m.type === "execution_delta");
    let settled = false;
    const success = endpoint.prepareSourceEffects(9, staged).then(() => { settled = true; });
    resource = await requestReady;
    await assert.rejects(endpoint.prepareSourceEffects(9, staged), /current returned source lease/);
    f.render.port2.postMessage({ type: "effect_programs_prepared", session: 7, requestId: resource.requestId });
    const delta = await deltaReady;
    assert.equal(published, 1);
    assert.equal(settled, false, "the source cannot resume before its frame is retained");
    f.render.port2.postMessage({ type: "execution_presented", session: 7, sequence: delta.sequence });
    await success;

    requestReady = nextMatching(f.render.port2, m => m.type === "prepare_effect_programs");
    const cancelled = assert.rejects(endpoint.prepareSourceEffects(9, staged), /stopped before resource preparation/);
    resource = await requestReady;
    endpoint.stop();
    f.render.port2.postMessage({ type: "effect_programs_prepared", session: 7, requestId: resource.requestId });
    await cancelled;
    assert.equal(published, 1, "late device completion cannot revive a retired source");
  } finally { endpoint?.stop(); f.close(); }
});


test("prepared source effect preparation keeps the paused reader as presentation authority", { timeout: 5000 }, async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  let preparedPlaying = false, published = 0, drained = 0, wakes = 0, deltaCount = 0;
  f.render.port2.on("message", message => {
    if (message.type === "execution_delta") deltaCount += 1;
  });
  f.player.setPreparedPlaying = value => { preparedPlaying = value; };
  f.player.preparedPlaying = () => preparedPlaying;
  f.player.preparedTime = () => f.player.time();
  f.player.preparedPlaybackTimeAt = () => f.player.time();
  f.player.preparedFrontier = () => 1;
  f.player.sourceExecutionReady = () => false;
  f.player.stopSourcePreparation = () => {};
  f.player.free = () => {};
  f.player.preparedPlaybackStateJson = () => JSON.stringify({
    time: f.player.time(), frontier: 1, end: null,
    seekRange: { start: 0, end: 0.9999999999999999 }, playing: preparedPlaying,
    buffering: false, completed: false, advancing: false,
    loopDuration: null, loopCount: 0, loopError: null,
  });
  f.player.sectionsJson = () => "[]";
  f.context.effectPreparationResources = () => new Uint8Array([1, 2, 3]);
  f.context.publishPreparedEffects = () => { published += 1; };
  f.context.drainReturnedPublicationJson = () => { drained += 1; return null; };
  let resolveInitialWake;
  const initialWake = new Promise(resolve => { resolveInitialWake = resolve; });
  const prepared = {
    player: f.player, generation: 74, wakeSource() { wakes += 1; resolveInitialWake?.(); resolveInitialWake = null; },
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach(prepared);
    await ready;
    const first = await initial;
    present(f.render.port2, first);
    await initialWake;
    await request(f.control.port2, "state", 900);
    const wakeCount = wakes;
    const beforeTime = f.player.time();
    assert.equal(deltaCount, 1);

    await assert.rejects(
      endpoint.prepareSourceEffects(75, { startsSegment: false }),
      /current returned source lease/,
      "a stale continuation generation cannot prepare a module",
    );

    const staged = { startsSegment: false };
    let resourceReady = nextMatching(f.render.port2, message => message.type === "prepare_effect_programs");
    let released = nextMatching(f.render.port2, message => message.type === "release_effect_programs");
    const failedPreparation = assert.rejects(
      endpoint.prepareSourceEffects(74, staged),
      /shader compilation failed/,
    );
    let resource = await resourceReady;
    f.render.port2.postMessage({
      type: "effect_programs_prepared", session: resource.session,
      requestId: resource.requestId, error: "shader compilation failed",
    });
    await failedPreparation;
    await released;
    assert.equal(published, 0, "failed device work cannot commit the source edit");

    resourceReady = nextMatching(f.render.port2, message => message.type === "prepare_effect_programs");
    released = nextMatching(f.render.port2, message => message.type === "release_effect_programs");
    const operation = endpoint.prepareSourceEffects(74, staged);
    resource = await resourceReady;
    assert.equal(published, 0, "source semantics wait for successful device compilation");
    f.render.port2.postMessage({
      type: "effect_programs_prepared", session: resource.session, requestId: resource.requestId,
    });
    await operation;
    await released;

    assert.equal(published, 1);
    assert.equal(drained, 0, "future source state is not sent as a display publication");
    assert.equal(deltaCount, 1, "shader preparation does not fabricate a new picture");
    assert.equal(f.player.time(), beforeTime);
    assert.equal(wakes, wakeCount, "source resumes only through its prepared-driver barrier");
  } finally { endpoint?.stop(); f.close(); }
});

test("silent execution publishes Rust cue metadata and forwards strict section navigation", async () => {
  const f = fixture();
  const sections = [{ index: 0, name: "Start", time: 0 }, { index: 1, name: "Detail", time: 0.75 }];
  f.player.sectionsJson = () => JSON.stringify(sections);
  f.player.sectionStateJson = time => JSON.stringify({ current: 0, previous: null, next: 1, observedTime: time });
  const directions = [];
  f.player.playbackTimeAt = () => 0.5;
  f.player.seekSectionDeltaJson = (previous, observedTime) => {
    directions.push([previous, observedTime]);
    return f.player.seekDeltaJson(previous ? 0 : 0.75);
  };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach();
    assert.deepEqual((await ready).sections, sections);
    present(f.render.port2, await initial);
    const observation = await request(f.control.port2, "state", 1);
    assert.deepEqual(observation.sections, sections);
    assert.equal(observation.sectionState.observedTime, observation.time);
    for (const [id, previous, time] of [[2, false, 0.75], [3, true, 0]]) {
      const changed = nextMatching(f.render.port2, message => message.type === "execution_delta");
      const result = request(f.control.port2, "seek_section", id, { previous });
      present(f.render.port2, await changed);
      assert.equal((await result).time, time);
    }
    assert.deepEqual(directions, [[false, 0.5], [true, 0.5]], "relative seeks use the Rust clock observation, not stale frame time");
  } finally { endpoint?.stop(); f.close(); }
});

test("prepared execution publishes admitted Rust cues and waits for section presentation", async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: true });
  const calls = [];
  let currentPublication = null;
  let noChangeProof = null;
  let preparedPlaying = false;
  f.player.setPreparedPlaying = value => { preparedPlaying = value; };
  f.player.preparedTime = () => f.player.time();
  f.player.preparedPlaybackTimeAt = () => f.player.time();
  f.player.preparedFrontier = () => 1;
  f.player.preparedPlaybackStateJson = () => JSON.stringify({
    time: f.player.time(), frontier: 1, end: null,
    seekRange: { start: 0, end: 0.9999999999999999 }, playing: preparedPlaying,
    buffering: false, completed: false, advancing: false,
    loopDuration: null, loopCount: 0, loopError: null,
  });
  f.player.sectionsJson = () => JSON.stringify([
    { index: 0, name: "Start", time: 0 },
    { index: 1, name: "Interior", time: 0.75 },
  ]);
  f.player.sectionStateJson = time => JSON.stringify({ current: 0, previous: null, next: 1, observedTime: time });
  f.player.seekSectionDeltaJson = (previous, time) => {
    calls.push([previous, time]);
    if (!previous && f.player.time() >= 0.75) {
      noChangeProof = JSON.stringify({ ...currentPublication, time: f.player.time() });
      return null;
    }
    const delta = f.player.seekDeltaJson(previous ? 0 : 0.75);
    const publication = JSON.parse(delta);
    currentPublication = { session: publication.session, sequence: publication.sequence };
    noChangeProof = JSON.stringify({ ...currentPublication, time: 0 });
    return delta;
  };
  f.player.sourceExecutionReady = () => false;
  f.player.takePreparedNoChangePresentationJson = () => {
    const proof = noChangeProof;
    noChangeProof = null;
    return proof;
  };
  f.player.setPreparedLoopDuration = () => {};
  f.player.stopSourcePreparation = () => {};
  f.player.free = () => {};
  const prepared = { player: f.player, generation: 1, wakeSource() {} };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach(prepared);
    const state = await ready;
    assert.deepEqual(state.sections, [
      { index: 0, name: "Start", time: 0 },
      { index: 1, name: "Interior", time: 0.75 },
    ]);
    assert.equal(state.sectionState.observedTime, state.time);
    present(f.render.port2, await initial);

    let settled = false;
    const seeking = request(f.control.port2, "seek_section", 1, { previous: false })
      .then(result => { settled = true; return result; });
    const delta = await nextMatching(f.render.port2, message => message.type === "execution_delta");
    await turn();
    assert.equal(settled, false, "section navigation waits for the chosen picture to be presented");
    assert.deepEqual(calls, [[false, 0]]);
    present(f.render.port2, delta);
    const result = await seeking;
    assert.equal(result.time, 0.75);
    assert.ok(result.commandTiming.presentationSettledEpochMs >= result.commandTiming.acceptedEpochMs);

    noChangeProof = JSON.stringify({ ...currentPublication, time: 0 });
    const unchanged = await request(f.control.port2, "seek_section", 2, { previous: false });
    assert.deepEqual(calls, [[false, 0], [false, 0.75]]);
    assert.deepEqual(unchanged.presentationReceipt, {
      session: currentPublication.session,
      sequence: currentPublication.sequence,
      time: 0.75,
      unchanged: true,
    }, "a no-target command replaces a stale proof with the current displayed receipt");
  } finally { endpoint?.stop(); f.close(); }
});

test("prepared no-target section acknowledgement keeps the Rust playhead without a new picture", async () => {
  const f = fixture("transferable", null, null, { initiallyPaused: false });
  let currentPublication = null;
  let noChangeProof = null;
  let playing = true;
  let sectionQueries = [];
  let deltaCount = 0;
  f.render.port2.on("message", message => {
    if (message.type === "execution_delta") deltaCount += 1;
  });
  f.player.seekDeltaJson(3);
  const initialDelta = f.player.initialDeltaJson;
  f.player.initialDeltaJson = () => {
    const delta = JSON.parse(initialDelta());
    currentPublication = { session: delta.session, sequence: delta.sequence };
    return JSON.stringify(delta);
  };
  f.player.setPreparedPlaying = value => { playing = value; };
  f.player.preparedTime = () => f.player.time();
  f.player.preparedPlaybackTimeAt = () => 4;
  f.player.preparedFrontier = () => 5;
  f.player.preparedPlaybackStateJson = () => JSON.stringify({
    time: f.player.time(), frontier: 5, end: null,
    seekRange: { start: 0, end: 4.999999999999999 }, playing,
    buffering: false, completed: false, advancing: true,
    loopDuration: null, loopCount: 0, loopError: null,
  });
  f.player.sectionsJson = () => JSON.stringify([
    { index: 0, name: "Start", time: 0 },
    { index: 1, name: "Last", time: 2 },
  ]);
  f.player.sectionStateJson = time => {
    sectionQueries.push(time);
    return JSON.stringify({ current: 1, previous: 0, next: null });
  };
  f.player.seekSectionDeltaJson = (previous, time) => {
    assert.equal(previous, false);
    assert.equal(time, 4);
    assert.equal(JSON.parse(f.player.sectionStateJson(time)).next, null);
    noChangeProof = JSON.stringify({ ...currentPublication, time: f.player.time() });
    return f.player.drainDeltaJson();
  };
  f.player.sourceExecutionReady = () => false;
  f.player.takePreparedNoChangePresentationJson = () => {
    const proof = noChangeProof;
    noChangeProof = null;
    return proof;
  };
  f.player.setPreparedLoopDuration = () => {};
  f.player.stopSourcePreparation = () => {};
  f.player.free = () => {};
  const prepared = { player: f.player, generation: 1, wakeSource() {} };
  let endpoint;
  try {
    const ready = next(f.control.port2);
    const initial = nextMatching(f.render.port2, message => message.type === "execution_delta");
    endpoint = await f.attach(prepared);
    const initialState = await ready;
    assert.equal(initialState.time, 3);
    present(f.render.port2, await initial);
    await turn();

    const result = await request(f.control.port2, "seek_section", 2, { previous: false });
    assert.equal(result.time, 4, "the no-op acknowledgement preserves the logical playhead");
    assert.equal(result.playing, true, "a no-target query preserves playback intent");
    assert.equal(f.player.time(), 3, "the reader remains at its displayed sample");
    assert.deepEqual(result.presentationReceipt, {
      ...currentPublication,
      time: 3,
      unchanged: true,
    }, "the receipt stays attached to the unchanged displayed sample");
    assert.equal(result.sectionState.next, null);
    assert.ok(sectionQueries.filter(time => time === 4).length >= 3,
      "Rust cue metadata detects the no-target query and describes its logical acknowledgement");
    await turn();
    assert.equal(deltaCount, 1, "the no-target query does not force a renderer upload");
    assert.equal(f.stats().initialSnapshots, 1);
  } finally { endpoint?.stop(); f.close(); }
});


test("shared endpoint continues an oversized initial snapshot only under transport credits", { timeout: 3000 }, async () => {
  const f = fixture("shared", null, null, { sharedSlotCapacity: 256 });
  const original = f.player.initialDeltaJson;
  let expected, reader, applied = 0;
  f.player.initialDeltaJson = () => {
    expected = JSON.stringify({ ...JSON.parse(original()), payload: "opaque geometry".repeat(200) });
    return expected;
  };
  let complete;
  const completed = new Promise(resolve => { complete = resolve; });
  const apply = json => {
    assert.equal(json, expected); applied++;
    f.render.port2.postMessage({ type: "execution_presented", session: 7, sequence: 0 });
    complete(); return true;
  };
  f.render.port2.on("message", message => {
    if (message.type === "transport_setup") reader = new SharedExecutionDeltaReader(message.mailbox);
    if ((message.type === "transport_setup" || message.type === "shared_delta") && reader) {
      if (reader.drain(apply) > 0) f.render.port2.postMessage({ type: "transport_writable" });
    }
  });
  let endpoint;
  try {
    endpoint = await f.attach(); await completed;
    assert.equal(applied, 1);
    assert.equal(f.stats().initialSnapshots, 1, "credits must never regenerate source output");
  } finally { endpoint?.stop(); f.close(); }
});
