# Narration, captions, and cue timing

Use speech when requested or established by the brief. Keep a silent lesson
self-contained. Prepare narration as an asset for the existing scene; use the
shared scene clock and the target host's qualified audio/export path.

## Discover the target profile

Read the current [audio facade](../../../web/python/_noon_audio.py), a relevant
[paired example](../../../web/python/examples/background_music_lesson.py), and
the target's [export guide](../../../crates/noon-export/README.md) or
[native Python guide](../../../crates/noon-python/README.md). Check the relevant
architecture/qualification limits before promising playback, seeking, or export.
Do not infer support for every sequential or retained-history scene from one
successful finite soundtrack example. If source and documentation disagree,
report the profile-specific uncertainty and verify it through the existing path.

The finite Python surface accepts decoded PCM through
`AudioSource.from_interleaved(...)` and attaches it with `Scene.audio(...)`.
Declare clips before execution. A clip's `start_time` is absolute authored
seconds and defaults to zero; attaching it does not advance the authoring cursor.
Use `Scene.time` and the shared clip observations where applicable, not a parallel
wall-clock scheduler. Rust uses `Scene::audio` with `AudioResource` and
`AudioClipOptions` over the same shared semantics.

Noon does not provide the external skills' TTS, word-alignment, `say`, or subtitle
APIs. Prepare those assets separately when available; do not invent Noon methods
or silently switch to a different animation engine. Use existing approved tools
and the requested voice/language rather than importing an upstream provider or
installation script as a mandatory dependency.

## Measure the spoken explanation

Build the script around the [visible mechanism](lecture-design.md#make-mathematics-visible).
At a cue, the viewer should be able to locate the quantity being discussed and
follow its change. Do not read a dense formula while introducing an unrelated
diagram elsewhere. Introduce a referent before expecting the audience to track
it, and leave space after a decisive change for the inference to register. Motion
and speech can overlap when they explain the same action.

1. Write one idea per visual beat using the established terms. Match the spoken
   equation, diagram, and numeric example. Keep labels visible while they are
   discussed; reserve narration for relationships the picture needs help conveying.
2. Record or synthesize the actual speech. Listen for technical names, symbols,
   numbers, and missing phrases. A transcript/alignment check can help, but does
   not establish pronunciation or natural pacing by itself.
3. Measure the resulting clip and relevant cue times. For PCM, duration is frame
   count divided by sample rate; interleaved stereo samples contain two samples
   per frame. Use word timestamps when supplied or aligned, otherwise mark phrases
   against the actual audio. Word counts and estimated durations are provisional.
4. Record only the cue detail needed to author and revise the lesson:

   | Beat | Spoken phrase | Measured scene interval | Visible event |
   | --- | --- | --- | --- |
   | Stable scene/beat name | Exact cue in the recording | Start and end, including clip offset | What changes as the phrase is heard |

   Keep cue notes with the editable source or existing scene notes. Treat them as
   authoring inputs, not a new scene format or execution authority. Resolve missing
   or ambiguous phrases, reversed times, and unintended overlaps before rendering.
5. Fit the visual event and a readable hold within its measured interval. If the
   explanation is too crowded, simplify the beat or extend it. Recompute affected
   timings when words, pauses, audio trim, or scene duration change. Reuse unchanged
   audio only when its text, voice settings, and cue mapping still match.

## Verify and deliver

Inspect the relevant transition frames and watch/listen to the finished sequence
at playback speed. Check the start, middle, and end for drift, wrong spoken values,
clipped words, unintended silence, and events occurring before their explanation.
Verify the final audio/video durations and ending. Still frames and clip metadata
alone cannot establish audible synchronization.

When captions are requested, derive them from the actual script and measured
audio. Check text, ordering, timing, reading time, and visibility in the intended
player. Deliver sidecar captions only when that is the chosen supported route;
do not claim they are embedded or rendered unless that output was inspected.

For a silent standalone lesson, use short contextual captions, local labels, and
observation holds to carry the same reasoning. Review it with audio muted. Preserve
the mechanism in the figure instead of placing a full narration transcript over it.
If speech is included, distinguish concise on-canvas teaching text from accessibility
captions; keep the latter complete and synchronized through the supported route.

Return the editable scene with its required audio/caption assets and useful cue
notes. If speech, alignment, or the target export route is unavailable, deliver
the useful source/storyboard work with provisional timing clearly identified.
Distinguish a checked silent preview from a verified narrated result.

## Workflow sources

Workflow ideas are rewritten for Noon's existing runtime:

- [Yusuke's Manim skill](https://github.com/Yusuke710/manim-skill): measured narration, subtitle checks, and scene/timestamp feedback.
- [Paul Lemaistre's explainer-video](https://github.com/PaulLemaistre/explainer-video): word timings, explicit cue matching, and duration checks.
- [Manoletre's explainer-video](https://github.com/manoletre/explainer-video/blob/main/SKILL.md): source-backed examples and aligning visible events with spoken phrases.

These references do not establish Noon capabilities. Preserve applicable notices
if copying their text, code, or assets; their renderer, house style, and dependency
choices are not requirements for a Noon lesson.
