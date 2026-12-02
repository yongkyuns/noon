// The same authored program runs directly in Rust/WASM and through Pyodide.
// Core/native raster tests independently qualify pattern geometry; this checks
// that language bindings, Create, targets and continuation completion agree.
import { qualifyPairedAuthoring } from "./paired-authoring-qualification.mjs";
import { disableAuthoringJspi } from "./playground-browser-support.mjs";

const times = [0, 0.5, 1, 1.5, 2.75, 3, 3.125, 3.25, 3.75, 4.25, 4.5];
await qualifyPairedAuthoring({
  artifactDirectory: "browser-smoke-artifacts/stroke-flow",
  prepareContext: disableAuthoringJspi,
  cases: [0.5, 1.5, 2.75, 3.125, 3.75, 4.5].map(sampleTime => ({
    id: `stroke-flow-${sampleTime}`, file: "stroke_flow.py",
    factory: "createDirectStrokeFlowSmokeRenderer", objectCount: 2,
    duration: 4.5, sampleTime, playback: "live", canvasSize: [960, 540],
    boundaries: [1, 3, 3.25, 4.25], pythonFrameTimes: times,
    directHeldSampleTime: sampleTime === 3.125 ? 3 : undefined,
    stopAtSourceCompletion: sampleTime === 4.5,
  })),
});
