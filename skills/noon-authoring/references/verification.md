# Verification

- [Faithful ports](#faithful-scene-ports)
- [Explainer acceptance](#explainer-acceptance)
- [First-play seeking](#first-play-seeking)
- [Viewer feedback](#feedback-from-the-live-viewer)
- [Repository validation](#repository-validation)

Treat code execution, semantic correctness, rendered appearance, and mathematical
correctness as separate checks. A scene can run successfully while displaying the
wrong starting object, dropping a label, or using incorrect timing.

For an explainer, check the [teaching sequence](lecture-design.md#verify-the-teaching-sequence)
against its intended outcome and source-backed example. Check narration and captions
against the [measured cue plan](narration.md). A layout check does not establish
mathematical correctness, synchronized speech, or learner understanding.

Inspect frames at activation/completion boundaries and inside each significant
transition. Check object count/membership, source-versus-target identity, endpoints,
layout, clipping, glyphs, and explanatory pacing. Include an initial frame and the
intended final state, but do not reject a deliberately empty frame after removal.

Record the actual source, Noon revision, execution host/backend, and requested and
observed scene times when the available tooling exposes them. Null or unavailable
metadata is not a license to guess. Compare raster evidence only within the
qualified backend and tolerance policy; do not require universal cross-GPU bit
identity or widen thresholds to make a failing scene pass.

## Explainer acceptance

Apply the [teaching review](lecture-design.md#verify-the-teaching-sequence) as a
separate acceptance step. Keep the evidence for these checks distinct:

| Check | Evidence and limits |
| --- | --- |
| Content and model | Source-backed claims, correct worked arithmetic, assumptions, and simulation behavior; playback alone does not verify these. |
| Target runtime | Exact source loads, runs, and seeks in its target profile; a local run does not establish behavior on a deployed playground. |
| Composition and transitions | Inspected initial, interior, and final states show legible labels, stable correspondence, and valid intermediate states. |
| Explanation over time | Full intended-pace review of a new or substantially restaged lesson checks its hook, central mechanism, attention, rhythm, and payoff. Selected screenshots or seek samples do not replace it. |

Review the opening and one complete worked mechanism before expanding a substantial
new explainer. Reject a core beat whose causal explanation exists only in prose
beside an unchanged figure. For a narrow repair, replay the affected passage and
adjacent transitions; review more when composition or timing changes. In the report,
name the source/version and passages actually reviewed. Mark missing playback or
audio review as unverified; do not infer polish, engagement, or learner mastery
from successful execution. A peer review of source is useful but is not a rendered
playback review or a learner study.

## Faithful scene ports

Identify the upstream scene and exact source revision or release. Use the
original footage or frames as the visual reference when available. Credit the
original authors in the source and any gallery entry, and follow the source license.

Preserve the scene's mathematical meaning, text and formulas, composition,
styling, camera motion, animation order, timing, holds, and final state. Keep
authored randomness, audio, and interactions where they affect the result.
Use equivalent Noon operations that preserve the visible behavior.

Compare the Noon render with the reference at matching scene times and framing.
Inspect the opening, transition interiors, and final state, then watch the full
sequence at playback speed. Resolve material differences before calling the
port complete. If a required Noon capability or reference is unavailable, report
the exact gap and any differences you observed.

## First-play seeking

Open the exact scene in a fresh session of its normal target player. On the
initial run, seek forward and backward between two buffered times as soon as
the first playable interval is available. For incremental preparation, do this
while later history is still being prepared. Check that the range grows as
history arrives and that the player presents the expected state at the selected
time. For a fully prepared timeline, test once the controls become available.

For checked-in gallery scenes that prepare incrementally, use
`requireInitialSeek` in `scripts/playground-profile-expectations.mjs` to guard
initial admission. Exercise the actual browser scrubber on that same run and
record the selected and presented times. Use the preview CLI for forward-only
frame inspection.

If first-play seeking is impossible for a faithful scene, report the exact
blocker and when seeking becomes available, if ever. If you could not exercise
the player, report that first-play seeking is unverified.

## Feedback from the live viewer

Read the `Noon feedback` comments in the scene source. Use the recorded time,
region, and any object hints to find the visual. Match the source revision and
scene or section before interpreting the timestamp. Inspect that frame and nearby
transition frames; obtain a fresh sample if the retained evidence is stale. If
capture is unavailable, distinguish a source-based repair from a verified visual fix.

Address each comment in the editable scene source. Keep unrelated timing and
visuals stable, then replay the affected transition and its boundaries. Recheck
later cue offsets after a duration change, and review the whole sequence when the
change affects composition or pacing. Use the existing runner and its budgets;
do not introduce another renderer or an unbounded retry loop. When the same failure
persists, investigate its cause or report the precise capability gap.
[Live viewer feedback](../../../docs/live-viewer-feedback.md)

The [ManimGX authoring skill](https://github.com/academa-labs/manimgx/blob/main/skills/manimgx/SKILL.md)
and [Yusuke's Manim skill](https://github.com/Yusuke710/manim-skill) provide useful
inspect-and-revise workflow examples. Their inspectors and commands are not Noon
tools. In particular, `noon_inspect` reports retained metadata; it does not perform
automatic clipping/overlap detection or replace looking at the sampled images.

## Repository validation

For repository changes, the existing validation entrypoints are:

```bash
bash scripts/check.sh fast
bash scripts/check.sh full
```

The fast gate is not a substitute for browser/parity checks. With the existing
browser build and its dependencies available, the maintained tutorial corpus can
be exercised with:

```bash
node scripts/manim-tutorial-smoke.mjs
```

This is a corpus test, not a general source-to-video CLI or a security sandbox.
Do not claim that invoking it verifies a newly authored source file unless that
file was actually included in the run. CI declarations and manifest labels are
not current test results. Report the exact tests and images actually inspected.

Do not execute untrusted scene code against unrestricted host files, credentials,
or networking. AST parsing, a browser worker, local MCP transport, and a timeout
are not by themselves sufficient isolation. Use the boundary required by the
[qualified preview workflow](../SKILL.md#qualified-local-preview-route); the corpus
smoke harness is not a substitute for that boundary or a hardened remote service.
