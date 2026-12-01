import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';

// Test-owned expectations for the public showcase catalog.
// This ledger binds exact source bytes; it does not grant runtime admission.
const replayCommands = Object.freeze(["play", "pause", "seek", "restart"]);
const ordinaryCommands = Object.freeze([...replayCommands, "loop"]);
const sectionCommands = Object.freeze([...ordinaryCommands, "sections"]);
const audioCommands = Object.freeze([...replayCommands, "sections"]);
const initialObservedCommands = Object.freeze(["play", "pause"]);
const rows = [
  ['showcase-first-scene','showcase_first_scene.py','1a6ba47220c25148f6c24d1fc82733e728690c7548ab1183e8f9905d0396f7e8','incremental','ordinary',[], 'looped'],
  ['showcase-group-animation','showcase_group_animation.py','30d9a8033386e99d88a7ad1a314f63b864712fc675ce996e5f92f4c76640f9f0','incremental','ordinary',[], 'looped'],
  ['showcase-dynamic-scene','showcase_dynamic_scene.py','bcc689a8cb5d71eefc2afdf69b187260ebf0df5029cc67cca08db43d01541dca','incremental','ordinary',[], 'looped'],
  ['showcase-group-opacity','showcase_group_opacity.py','6a139b18b7ff1d32bef0a20481927061c91dbdc2f1e0c5a1425e3162ecd91da5','incremental','ordinary',[], 'looped'],
  ['showcase-mounted-callout','showcase_mounted_callout.py','a44f44093c25e72b21937f038f25d6b9220c03a1adcfb617e95a69e7488d5b14','incremental','ordinary',[], 'looped'],
  ['showcase-background-music','background_music_lesson.py','b5bcced4ffb30c44b4bf476e16ae1416a6fad072d2f0df88edd98346a4711a40','immutable','immutable',['audio','sections'], 'finite-complete'],
  ['showcase-entrances-exits','showcase_entrances_exits.py','55818966017c4643b8abb1fab036164f28fc9c019b2ce3b415e28679c1911f73','incremental','ordinary',[], 'looped'],
  ['showcase-timing','showcase_timing.py','d0fa3d4e2281f066a2aaa35ae1f5b3e1272b5a2f1d202437a80a457c238e7c2b','incremental','ordinary',[], 'looped'],
  ['showcase-gpu-glow','showcase_gpu_glow.py','526c40036c50a960cdb2b6e01e13178f5d989e1f7680ca7e14af856063be49da','incremental','ordinary',[], 'looped'],
  ['showcase-painted-surfaces','showcase_painted_surfaces.py','ba191918aefbdc28ea4e9991b938d5ed46548bf45cdcfc79c7488865f0e26f80','incremental','ordinary',[], 'looped'],
  ['showcase-layered-effects','showcase_layered_effects.py','7ba83b94112f75f950623094da4fe62443c210bbbfababec30db34485f4638cc','incremental','ordinary',[], 'looped'],
  ['showcase-bloom-emission','showcase_bloom_emission.py','e463bd2116aad0dfb4f3f059bb359101319f518620801a6ba6a6924000f1c8c9','incremental','ordinary',[], 'looped'],
  ['showcase-group-slicing','showcase_group_slicing.py','1efe31b9783f9bc531b93915cb8d851e09e9ab258b3a6262c2a96084e7e94e69','incremental','ordinary',[], 'looped'],
  ['showcase-bezier-paths','showcase_bezier_paths.py','60e5708b4a235f68c8b0788fd57fb219fdc4a2949aa61573d1aa0cef267ff84b','incremental','ordinary',[], 'looped'],
  ['showcase-transform-ownership','showcase_transform_ownership.py','92f4a1c5e4f50eac1ca45e9abf399228d3e235dc4cd70115560d05ed16d32139','incremental','ordinary',[], 'looped'],
  ['showcase-shape-matching','showcase_shape_matching.py','3f407fa427902125efd71645fc6d93bce1c70755f91be08e4fc77e043dc298e3','incremental','ordinary',[], 'looped'],
  ['showcase-ordered-reveal','showcase_ordered_reveal.py','36a2186b6bcfb4eb2be4e6a8cc0bc84728e7e7fa5fe1ef99f39d863fd66b8d7c','incremental','ordinary',[], 'looped'],
  ['showcase-text-math','showcase_text_math.py','f2734b513f9f5d590a6e7b6b62f9939a0aa83dab51f9237041cb1f8c7af2b408','incremental','ordinary',[], 'looped'],
  ['showcase-three-of-each','showcase_three_of_each.py','86191331e5c928793fee0a81120e4c38e50105aeef7203bf6544481a00fc39af','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-code-blocks','showcase_code_blocks.py','8a4530c141a38d0b4a6357ed75075fe8e08023e1c93fd1120f618dc21f140427','incremental','ordinary',[], 'looped'],
  ['showcase-latex-create','showcase_latex_create.py','bb59b97174b6332f33ac3c43384319d434f7435a5a1bbdb529e69fff9c010a40','incremental','ordinary',[], 'looped'],
  ['showcase-sketch-text','showcase_sketch_text.py','d51a781ee279d12c4bbf92ae517b685a9f979d3526c4504377de4af803f6bc59','incremental','ordinary',[], 'looped'],
  ['showcase-equation-card','showcase_equation_card.py','cbf094a27a016592da352f2d3a023c9539e327d3025f992e769f249c2a85d2ac','incremental','ordinary',[], 'looped'],
  ['showcase-coordinate-plotting','showcase_coordinate_plotting.py','c57bc27a8164d6ca0e576212c1b17233079b2d80d74d18cab34a287b4b16eae1','incremental','ordinary',[], 'looped'],
  ['showcase-spatial-scene','showcase_spatial_scene.py','fdb34592531156b14af2393d4c2073acc86f3a9003d5785d4524758b45adec13','incremental','ordinary',[], 'looped'],
  ['showcase-three-d-axes','showcase_three_d_axes.py','50fb6b2666edde3a52dfb291336369a0fdb76a42cbad1d5e9b0aab009d8ac4f0','incremental','ordinary',[], 'looped'],
  ['showcase-linear-algebra','showcase_linear_algebra.py','259aa762117cbd89f4cd9933a47c1c198d4447ac368ff05669e309f7a7c16b83','incremental','ordinary',[], 'looped'],
  ['showcase-reactive-relationships','showcase_reactive_relationships.py','d1fb1bbf8a391251346f96b6b1157390ce8637db395bf8ce9e4e31f05887b8eb','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-camera-follows-path','showcase_camera_follows_path.py','efc127e9152ef0748cbaa44e5adcc994233ae8f1af89c99e3b088dc6825e9fb9','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-always-redraw','showcase_always_redraw.py','ba4bb6ea213b2aa3253f11ced91c2f0e61722a48bd158a93abdabe81fb0a8d00','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-raster-images','showcase_raster_images.py','7901ef5acf95d33125c853c7aef65f6b12e8cc659441c13d4a7c26b6c507492d','incremental','ordinary',[], 'looped'],
  ['showcase-pointer-selection','showcase_pointer_selection.py','98b599c22c9871165bcae52e2cbbbed192eb61dd86b30c2de660058e7ff2a15c','incremental','ordinary',['native-input'], 'looped'],
  ['showcase-translation-drag','showcase_translation_drag.py','d6120f1a6cc3117d50661a5320a012b511c3ec0b5cef9ccfa6971b040cbbd612','incremental','ordinary',['native-input'], 'finite-complete', true],
  ['showcase-triangle-light','showcase_triangle_light.py','242698c9d9e6063dfc920be09af25b1112c615e3528507b920c3b1e1e062eaa7','incremental','ordinary',[], 'looped'],
  ['showcase-cuda-transpose','cuda_transpose_banks.py','e73c64feee8e938cc7f5845297584bf07d6de54d2ea77b2b1eb63ce7d0b23da3','incremental','ordinary',[], 'looped', true],
  ['showcase-shader-material','showcase_shader_material.py','cfe0de84b5e1ae00e010ec40155267ad14cdf6066d4209f82149978910348689','incremental','ordinary',[], 'looped'],
  ['showcase-glass-lens','showcase_glass_lens.py','33103a1db643b62d5c14384046a5ea5f4e33e75052048b2c783c85a70ca10d52','incremental','ordinary',[], 'looped'],
  ['showcase-wave-interference','showcase_wave_interference.py','90222ca44bc6c821bdae34453bca323b532090aca125637c0fabea455f4fa128','incremental','ordinary',['sections'], 'looped'],
  ['showcase-editorial-cover','showcase_editorial_cover.py','88addadbd590a95992ec1a37ccbd9b28e0aec31e0c97ff34e9b140f0e2ea2f12','incremental','ordinary',['sections'], 'looped'],
  ['showcase-cache-locality','showcase_cache_locality.py','f926b830c01d43ae065fb0d40b04caad79934ed34be37cd2a09d76c3fcb254ef','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-doubling-curve','showcase_doubling_curve.py','a5de438e8df1782cbc45478770d51cc2de9a268f99b823234da96adc17238bf0','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-channel-flow','showcase_channel_flow.py','078a5f41f28967e1eaa3f0005960ca80623ead54e5b1752f7a4176e70a09ca5c','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-neon-glow','showcase_neon_glow.py','8afc4e03ec664f0faeaa71735f3ed13bf9da7da95a814dd225350f2319f0701c','incremental','ordinary',['sections'], 'looped'],
  ['showcase-riemann-sums','showcase_riemann_sums.py','1ae88bcdd5dcd8ae6bf2fa54e71e705e0c4e0d1e549b18ff67f2ac77fd9c9611','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-galton-board','showcase_galton_board.py','1fa1751f4649deae1e51cd83dc67dc74156a6baff7572c777987f0e774c8ab49','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-vector-cutout','showcase_vector_cutout.py','103d703d30623202e7127e159fbd2c7c45b846ed27757929ff1d4c55107274f2','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-fourier-epicycles','showcase_fourier_epicycles.py','44085edde6cf80f56c71152131aed2c665359561dfbaa5f250a27f51a7ee5439','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-miura-ori','showcase_miura_ori.py','4fbd478fc05fe003540121dcb3b8e33e0a6e61d5033023cee0ef8dd82a8f4253','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-pythagoras','showcase_pythagoras.py','63d34f23d78383eddf4bcda7c7bbeefaccf58479c8aaaeada4a8db0b34c69c09','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-circle-area-signals','showcase_circle_area_signals.py','90a0780f39059407ae4d36b3c976e6ef995ae6697c2888c1618fe51fbad0c435','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-brand-value-race','showcase_brand_value_race.py','da5efec1c0e9ed12dbc5919de7e35936c79f2a2cd27c512efbcc6f045967b30d','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-drip-fill-gauge','showcase_drip_fill_gauge.py','6e1582c8432dc9fd88de0df2e54e4f1bf07131f20dae93def3393938abbb76e8','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-character-rigs','showcase_character_rigs.py','8f4450139597368def1bd3c17cc17cb8fee09d7ccfd3fcb641d85b2ce1146f8b','observed','observed-replay',[], 'observed-complete'],
  ['showcase-shape-characters','showcase_shape_characters.py','aff850534219adffeb89f6e3d5222931b75df8f16b7073ba4ae61159ad6b04df','observed','observed-replay',[], 'observed-complete'],
  ['showcase-drawn-sleeve-fold','showcase_drawn_sleeve_fold.py','5282e636f2d8cfe58b472c8222146f346a95bcf2100e98e3f5f211bdd7c72cbf','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-target-pointing','showcase_target_pointing.py','93556071296257da41f09399d05cd0726bb80e0957b6dd5d63a3171389dd015e','incremental','ordinary',[], 'finite-complete', true],
  ['showcase-retarget-blink','showcase_retarget_blink.py','8eee8e589bc7a0126df0f98b94af976d33c51e43dd6b5a818cb498045dd62660','observed','observed-replay',[], 'observed-complete'],
  ['showcase-pocket-light','showcase_pocket_light.py','10822062314c0274b59598a4cfef5c3626f2ce7cbda53f61e2db94fdaf1497d9','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-night-freight','showcase_night_freight.py','d2008d4cb0386c97c311f9598c3fb9f881b419777b80f34050a439639ec8a3b9','incremental','ordinary',['sections'], 'finite-complete', true],
  ['showcase-night-tide','showcase_night_tide.py','1393528c6728b554b5ffae029039f94b12ec38080ebded6c5f92e32f1ff07f3d','incremental','ordinary',[], 'looped', true],
];

export const SHOWCASE_PROFILE_EXPECTATIONS = Object.freeze(rows.map(
  ([id, file, sha256, profile, dispositionKind, requiredDomains, disposition, requireInitialSeek = false]) => Object.freeze({
    id,
    path: `python/examples/${file}`,
    sha256,
    owner: 'W8 catalog qualification',
    requestedProfile: 'incremental',
    attachedProfile: profile,
    dispositionKind,
    requireInitialSeek,
    completionPolicy: dispositionKind === 'ordinary' ? (disposition === 'looped' ? 'gallery-loop' : 'finite-replay')
      : dispositionKind === 'immutable' ? 'finite-audio'
        : dispositionKind === 'observed-replay' ? 'observed-then-replay'
          : dispositionKind === 'callback' ? 'observed-nonreplayable' : 'native-input-handoff',
    requiredDomains: Object.freeze(requiredDomains),
    seekRangePolicy: dispositionKind === 'callback' ? 'unavailable'
      : dispositionKind === 'observed-replay' ? 'closed-on-completion'
        : dispositionKind === 'immutable' ? 'closed-inclusive'
          : dispositionKind === 'input-handoff' ? 'open-exclusive-to-unavailable'
            : 'open-exclusive-to-closed-inclusive',
    audioPolicy: requiredDomains.includes('audio') ? 'authored-audio' : 'none',
    inputPolicy: id === 'showcase-translation-drag' ? 'viewer-drag'
      : id === 'showcase-pointer-selection' ? 'selection-inspection' : 'none',
    capabilities: Object.freeze({
      attachedCommands: profile === 'observed' ? initialObservedCommands
        : dispositionKind === 'immutable' ? audioCommands
          : requiredDomains.includes('sections') ? sectionCommands : ordinaryCommands,
      dispositionCommands: dispositionKind === 'ordinary' || dispositionKind === 'observed-replay'
        ? requiredDomains.includes('sections') ? sectionCommands : ordinaryCommands
        : dispositionKind === 'immutable' ? audioCommands : [],
      replayAtDisposition: dispositionKind === 'ordinary' || dispositionKind === 'immutable' ||
        dispositionKind === 'observed-replay',
      audio: requiredDomains.includes('audio'),
      sections: requiredDomains.includes('sections'),
    }),
    transitions: Object.freeze(dispositionKind === 'input-handoff'
      ? ['incremental', 'observed']
      : profile === 'incremental'
      ? ['incremental']
      : profile === 'immutable'
        ? ['immutable']
        : profile === 'observed'
          ? ['observed']
          : ['incremental', 'observed']),
    disposition,
  }),
));

// Seek/input policy and owner are expectations for the relevant W5/W6 oracles;
// an execution trace alone does not prove range readiness or semantic domains.

export function evaluateShowcaseDiagnostics(expected, diagnostics) {
  try {
    return { status: 'observed-match', result: validateShowcaseDiagnostics(expected, diagnostics) };
  } catch (error) {
    return { status: 'failed', reason: String(error) };
  }
}

export function galleryCaseLifecycleReady({ patchApplied, runInFlight, requiresDisposition,
  diagnostics, exampleId }) {
  if (!patchApplied || runInFlight) return false;
  if (!requiresDisposition) return true;
  return diagnostics?.context?.exampleId === exampleId && Array.isArray(diagnostics.events) &&
    diagnostics.events.some(event => event.stage === 'disposition');
}

export function showcaseAudioGestureReady({ expected, patchApplied, runInFlight,
  diagnostics, playback, playButtonDisabled }) {
  if (expected?.audioPolicy !== 'authored-audio' || !patchApplied || runInFlight ||
      diagnostics?.context?.exampleId !== expected.id || playback?.playing !== 'false' ||
      playButtonDisabled !== false) return false;
  return diagnostics.events?.some(event => event.stage === 'attached' &&
    event.profile === expected.attachedProfile && event.capabilities?.audio === true &&
    event.capabilities.commands?.includes('play')) === true;
}

export function validateGalleryRuntimeBuildIdentity(identity, { requireSourceRevision = false } = {}) {
  assert.equal(identity?.schema, 1, 'served runtime build identity has an unsupported schema');
  assert.match(identity.buildId ?? '', /^[0-9a-f]{64}$/, 'served runtime build identity has no build ID');
  if (requireSourceRevision) {
    assert.match(identity.sourceRevision ?? '', /^[0-9a-f]{40}$/, 'profile gate requires a clean packaged source revision');
  } else {
    assert.ok(identity.sourceRevision === null || /^[0-9a-f]{40}$/.test(identity.sourceRevision),
      'served runtime build identity has an invalid source revision');
  }
  assert.deepEqual(Object.keys(identity.files ?? {}).sort(), ['glue', 'verifier', 'wasm', 'worker'],
    'served runtime build identity has an incomplete file inventory');
  const paths = { worker: './python-worker.js', wasm: './pkg/noon_web_bg.wasm',
    glue: './pkg/noon_web.js', verifier: './runtime-build-verifier.js' };
  for (const [name, file] of Object.entries(identity.files)) {
    assert.match(file?.sha256 ?? '', /^[0-9a-f]{64}$/, 'served runtime build identity has an invalid file hash');
    assert.equal(file.path, paths[name], `served runtime build identity has an invalid ${name} path`);
  }
  return identity;
}

export function assertGalleryRuntimeBuildIdentityUnchanged(before, after) {
  assert.deepEqual(after, before, 'served runtime package identity changed during execution');
}

export function validateShowcaseInventory(manifestEntries, readSource) {
  const actual = new Map(manifestEntries.map(entry => [entry.id, entry]));
  assert.equal(actual.size, manifestEntries.length, 'showcase manifest contains duplicate IDs');
  assert.deepEqual([...actual.keys()].sort(), SHOWCASE_PROFILE_EXPECTATIONS.map(row => row.id).sort(),
    'showcase catalog IDs differ from the test-owned profile inventory');
  for (const expected of SHOWCASE_PROFILE_EXPECTATIONS) {
    const entry = actual.get(expected.id);
    assert.equal(entry.path, expected.path, `${expected.id}: source path changed`);
    const bytes = readSource(entry.path);
    const sha256 = createHash('sha256').update(bytes).digest('hex');
    assert.equal(sha256, expected.sha256, `${expected.id}: source hash changed`);
  }
}

export function validateShowcaseDiagnostics(expected, diagnostics) {
  assert.ok(expected.disposition, `${expected.id}: completion/disposition policy is unresolved`);
  assert.ok(diagnostics && diagnostics.schemaVersion === 1, `${expected.id}: missing diagnostics schema`);
  assert.ok(diagnostics.context?.exampleId === expected.id, `${expected.id}: diagnostics belong to another example`);
  assert.equal(diagnostics.requestedProfile, expected.requestedProfile,
    `${expected.id}: caller requested an unexpected profile`);
  assert.ok(Number.isSafeInteger(diagnostics.interpreterGeneration) && diagnostics.interpreterGeneration >= 0, `${expected.id}: missing interpreter identity`);
  assert.ok(Number.isSafeInteger(diagnostics.runRequestId) && diagnostics.runRequestId >= 0, `${expected.id}: missing run request identity`);
  assert.ok(Number.isSafeInteger(diagnostics.context.selectionGeneration) && diagnostics.context.selectionGeneration >= 0 &&
    Number.isSafeInteger(diagnostics.context.runGeneration) && diagnostics.context.runGeneration >= 0, `${expected.id}: missing run context identity`);
  assert.equal(diagnostics.droppedEvents, 0, `${expected.id}: diagnostics dropped events`);
  assert.ok(Array.isArray(diagnostics.events), `${expected.id}: missing diagnostic events`);
  const events = diagnostics.events;
  assert.ok(events.every((event, index) => Number.isSafeInteger(event.sequence) &&
    (diagnostics.droppedEvents > 0 ? index === 0 || event.sequence > events[index - 1].sequence : event.sequence === index)),
  `${expected.id}: event sequence is invalid`);
  const attached = events.filter(event => event.stage === 'attached');
  assert.equal(attached.length, 1, `${expected.id}: expected one actual attachment`);
  assert.equal(attached[0].profile, expected.attachedProfile,
    `${expected.id}: requested profile ${expected.requestedProfile} did not attach as ${expected.attachedProfile}`);
  if (expected.requireInitialSeek) {
    const { seekRange, preparedFrontier, durationSeconds } = attached[0];
    assert.ok(durationSeconds === null && seekRange?.start === 0 && Number.isFinite(seekRange?.end) &&
      seekRange.end > 0 && seekRange.end < preparedFrontier,
    `${expected.id}: attachment must expose selectable history before terminal adoption`);
  }
  const changes = events.filter(event => event.stage === 'attached' || event.stage === 'profile-change')
    .map(event => event.profile);
  assert.deepEqual(changes, expected.transitions, `${expected.id}: unexpected profile transition`);
  if (expected.dispositionKind === 'observed-replay') {
    assert.equal(attached[0].reason?.code, 'host_effects',
      `${expected.id}: expected an observed first pass`);
    assert.equal(attached[0].capabilities?.replay, false,
      `${expected.id}: replay must become available after the observed first pass`);
  }
  if (expected.dispositionKind === 'callback') {
    const reason = events.find(event => ['attached', 'source-requirement'].includes(event.stage) &&
      event.reason?.code === 'host_callbacks');
    assert.ok(reason && reason.profile === 'observed' && reason.contextId === attached[0].contextId &&
      reason.continuationGeneration === attached[0].continuationGeneration &&
      reason.sequence < events.find(event => event.stage === 'disposition')?.sequence,
    `${expected.id}: observed source lacks the expected callback reason`);
    assert.ok(events.filter(event => event.stage === 'source-requirement').length <= 1,
      `${expected.id}: duplicate callback requirement observation`);
  }
  if (expected.dispositionKind === 'input-handoff') {
    const attachment = attached[0];
    const handoff = events.find(event => event.stage === 'profile-change' && event.profile === 'observed');
    assert.ok(handoff && handoff.reason?.code === 'native_input',
      `${expected.id}: native-input handoff was not observed`);
    assert.ok(handoff.boundaryValidated === true && Number.isFinite(handoff.preparedFrontier) &&
      Number.isFinite(handoff.time) && handoff.time >= 0 && handoff.time < handoff.preparedFrontier,
    `${expected.id}: native-input handoff lacks a validated selected-prefix sample`);
    assert.ok(attachment.contextId != null && handoff.contextId === attachment.contextId &&
      attachment.continuationGeneration != null &&
      handoff.continuationGeneration === attachment.continuationGeneration,
    `${expected.id}: native-input handoff replaced the original source context`);
  }
  const disposition = events.filter(event => event.stage === 'disposition');
  assert.equal(disposition.length, 1, `${expected.id}: missing or duplicate cleanup disposition`);
  assert.ok(attached[0].contextId != null && disposition[0].contextId === attached[0].contextId,
    `${expected.id}: cleanup disposition belongs to another source context`);
  for (const event of events.filter(event => ['profile-change', 'source-complete', 'terminal-adopted'].includes(event.stage))) {
    assert.equal(event.contextId, attached[0].contextId,
      `${expected.id}: lifecycle event belongs to another source context`);
  }
  assert.equal(disposition[0].disposition, expected.disposition,
    `${expected.id}: unexpected terminal disposition`);
  if (expected.disposition === 'looped' || expected.disposition === 'finite-complete') {
    const completion = events.find(event => event.stage === 'source-complete');
    const adoption = events.find(event => event.stage === 'terminal-adopted');
    assert.ok(completion && adoption && events.indexOf(completion) < events.indexOf(disposition[0]) &&
      events.indexOf(adoption) < events.indexOf(disposition[0]),
    `${expected.id}: terminal disposition lacks source completion or terminal adoption`);
    assert.ok(completion.contextId != null && completion.contextId === adoption.contextId &&
      completion.contextId === disposition[0].contextId,
    `${expected.id}: terminal evidence belongs to different source contexts`);
    if (expected.dispositionKind === 'ordinary') {
      const started = events.find(event => event.stage === 'playback-started');
      assert.ok(started && events.indexOf(completion) < events.indexOf(started) &&
        events.indexOf(adoption) < events.indexOf(started) && started.contextId === completion.contextId &&
        started.preparing === false && Number.isFinite(started.durationSeconds) &&
        started.durationSeconds > 0 && started.seekRange?.start === 0 &&
        started.seekRange?.end === started.durationSeconds,
      `${expected.id}: first playback must follow source completion with its full terminal timeline`);
    }
  }
  if (expected.disposition === 'looped') {
    assert.ok(Number.isSafeInteger(disposition[0].loopCount) && disposition[0].loopCount >= 1,
      `${expected.id}: loop disposition lacks a completed wrap`);
  }
  const attachedCapabilities = attached[0].capabilities;
  const dispositionCapabilities = disposition[0].capabilities;
  assert.ok(attachedCapabilities && dispositionCapabilities, `${expected.id}: missing phase capabilities`);
  assert.ok(Array.isArray(attachedCapabilities.commands) && Array.isArray(dispositionCapabilities.commands),
    `${expected.id}: command capabilities must be explicit in both phases`);
  for (const command of expected.capabilities.attachedCommands) {
    assert.ok(attachedCapabilities.commands?.includes(command),
      `${expected.id}: required attached command ${command} unavailable`);
  }
  for (const command of expected.capabilities.dispositionCommands) {
    assert.ok(dispositionCapabilities.commands?.includes(command),
      `${expected.id}: required disposition command ${command} unavailable`);
  }
  if (expected.dispositionKind === 'callback' || expected.dispositionKind === 'input-handoff') {
    const transportCommands = ['play', 'pause', 'seek', 'restart', 'replay', 'loop'];
    assert.ok(!transportCommands.some(command => dispositionCapabilities.commands?.includes(command)),
      `${expected.id}: nonreplayable disposition advertises transport commands`);
  }
  for (const key of ['audio', 'sections']) {
    assert.equal(dispositionCapabilities[key], expected.capabilities[key],
      `${expected.id}: ${key} capability mismatch`);
  }
  assert.equal(dispositionCapabilities.replay, expected.capabilities.replayAtDisposition,
    `${expected.id}: replay capability mismatch at disposition`);
  // requiredDomains are semantic obligations checked by their owning W5/W6
  // source/domain oracles; diagnostics deliberately do not infer them.
  return { id: expected.id, profile: attached[0].profile, transitions: changes,
    disposition: disposition[0].disposition };
}
