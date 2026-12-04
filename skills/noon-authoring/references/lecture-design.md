# Designing a lecture or tutorial

- [Explanation or tutoring](#choose-explanation-or-tutoring)
- [Factual grounding](#ground-the-explanation)
- [Opening and context](#earn-the-opening)
- [Storyboard](#storyboard-the-explanation)
- [Visual continuity](#carry-meaning-across-beats)
- [Mathematical motion](#make-mathematics-visible)
- [Teaching review](#verify-the-teaching-sequence)
- [Examples](#further-examples) and [workflow sources](#workflow-sources)

## Choose explanation or tutoring

Deliver the requested explanation, scene, or recorded lesson directly. Infer the
audience and prerequisites from the brief; ask only when missing context materially
changes the content. Reserve a diagnostic or question-by-question teaching loop
for explicitly interactive tutoring. Ask one prediction or application question
at a time, adapt to the answer, and explain the missing step when needed. A recorded
lesson can invite a pause to predict, but must continue with a complete explanation.

Keep standalone lessons lightweight. Track progress or schedule review only when
an ongoing learning workflow is requested; do not create a course workspace or
require a quiz for an ordinary explanation.

## Ground the explanation

Check claims, equations, units, and behavior against primary sources, current
code, or supplied data before storyboarding. Compute worked results from the same
inputs used in the visual. Keep source pointers in the scene or existing notes.
State model assumptions where they affect the conclusion, label illustrative
values, and explain where an analogy stops matching the real system. Use the
project's established terms and introduce unfamiliar terms beside their referents.

## Earn the opening

Open with something the viewer can inspect and a question they want resolved:
a surprising outcome, an apparent contradiction, a prediction, or a concrete
task whose obvious solution fails. Establish what is happening and why the answer
matters before asking the viewer to absorb a vocabulary list. A title or brief
formula preview can promise the destination; it must not carry the opening alone.

Use background, applications, or history when they make the problem meaningful.
For example, show the measurement a navigator lacks before introducing an estimator.
Source any historical claim, connect it to the visible problem, and return to that
problem promptly. A mandatory biography or decorative anecdote can delay the hook.
Do not invent history to manufacture stakes.

Give the viewer a chance to anticipate an outcome, then preserve that unresolved
question through the explanation. Plan the closing payoff now: the viewer should
be able to revisit the opening case and explain or predict it with the new idea.

## Storyboard the explanation

Write one sentence a viewer should be able to say or one task they should be able
to perform afterward. Infer the audience, prerequisites, and viewing conditions
from the request and its destination. A silent embed on a phone needs enough
context in the canvas to stand on its own. For a narrated lesson, map the
spoken script to visual beats and reserve the canvas for the objects, symbols,
and relationships the viewer needs to follow.

Identify the misconception most likely to survive the explanation. Choose a
worked case or counterexample that makes the distinction visible without changing
unrelated conditions. Choose a continuing visual subject: the same moving target,
vector, circuit, sample, or geometric piece should connect the important beats.
For each core beat, finish this sentence: **When this visible input or action changes
this state, the viewer can infer this relationship because this reference remains
visible.** A fade that only reveals a paragraph or completed equation is not the
operation being explained.

Use that sequence to choose sections and preview samples. Keep a short plan inline;
for a substantial lesson, use a compact table in the existing scene notes:

| Question or misconception | Visible operation and state change | Retained reference and focus | Cue or hold | Inference or prediction |
| --- | --- | --- | --- | --- |
| What needs explaining? | What happens, and why? | What stays recognizable; where should the viewer look? | Phrase or observation time | What can the viewer now predict? |

Before expanding a substantial new lesson, prototype its opening and one complete
worked mechanism. Review whether a viewer can follow the action and its consequence
using the figure and concise labels. If the explanation still depends on paragraphs
beside an unchanged picture, revise the representation before adding more chapters.
This is an authoring checkpoint, not an extra permission request or a requirement
to build a separate scene framework.

Plan only the detail needed to author and review the scene. For spoken material,
follow [narration timing](narration.md) once the actual audio is available.
A causal explanation often develops like this.

1. **Pose a concrete puzzle.** Show the input, intended outcome, or two similar
   cases with a surprising difference. Give the viewer time to form a guess.
2. **Make the mechanism visible.** Start with one small, fully worked case.
   Introduce names when their referents are visible. Show the state before an
   action, the action itself, and the resulting state. Expose hidden state when
   the explanation depends on it.
3. **Name and generalize the relationship.** Assemble notation from the visible
   quantities and operations. Carry the same worked values into the formula so
   the viewer can connect the picture, arithmetic, and symbols.
4. **Change one condition.** Keep the same input and visual encoding in a
   comparison. Give viewers time to predict what the changed condition does.
   Walk through the point where outcomes first diverge at a readable pace.
5. **Resolve the opening question.** Tie the result to the visible mechanism.
   State any model assumption that the conclusion depends on. In a tutorial,
   give the viewer a small change to make and a result to check.

For example, two loops visit all 16 entries of a matrix. Where do their memory
requests differ? Move the same tiles into address order and keep their line
colors. Follow a cache miss as four tiles load into a single slot. Show a read
that hits the loaded line, then a read that replaces it. Give each loop its own
slot and compare the first few reads slowly. The final totals follow from which
line each loop needs next. The aligned layout and one-slot cache explain the
counts for this example.

## Carry meaning across beats

Choose the explanatory job before choosing an animation API:

| Job | Useful visible action | What to preserve |
| --- | --- | --- |
| Construction | Draw a path as it is traversed; build one segment or component at a time | The starting point and the rule generating the next part |
| Correspondence | Move a copy of a geometric quantity into its graph or equation | Identity, labels, and a recognizable source |
| Intervention | Change one parameter and update the linked views together | Input or baseline needed to attribute the effect |
| Comparison | Align before/after or competing cases; highlight their first divergence | Common axes, scale, units, and shared conditions |
| Refinement | Subdivide an approximation or shrink a local interval | The whole object and the quantity being approximated |
| Recap | Return attention to established objects and replay the decisive change | The opening question and learned visual encoding |

Keep positions, labels, and colors stable for objects the audience must recognize.
At each transition, decide what persists, changes, becomes a reference, or leaves.
Retain an anchor or an unobtrusive before-state when it supports the inference.
A full scene reset is appropriate when the conceptual setting changes; repeated
fade-out/title/fade-in resets usually discard context the next beat still needs.
Do not morph unrelated objects merely to make a transition smooth.

Direct attention to one relationship at a time. Use local emphasis, contrast, or
framing; keep unrelated motion quiet and retire stale annotations. Reveal a guide
or segment before its label when its construction is the point. Show consequences
when their causes occur, and synchronize changes that represent the same event.
Avoid multiple independent reading targets during a demanding operation. Use a
label, shape, or outline alongside meaningful color, and keep necessary references
legible when dimming them.

Vary the rhythm with the reasoning: observe, predict, work the first operation
slowly, repeat familiar operations faster, and hold on the inference. Do not use
one fade-and-wait duration for every beat or treat a global slowdown as a pacing
review. Let a new representation settle before explaining its next detail. Smooth
easing can help a repositioning; it does not replace clear causality or continuity.
Camera motion should reveal needed scale or context, with orientation restored.

## Make mathematics visible

Give each important term a visible referent and each operation a visible effect.
For a matrix, show what happens to the basis vectors and carry their coordinates
into its columns. For a scalar estimator, keep the prediction and observation visible,
show their gap, then move the estimate by the appropriate fraction of that gap.
The equation should name a relationship the viewer has just inspected. A short
formula preview or a formula-first reference for an expert audience is compatible
with this principle; the core explanation still needs visible meaning.

Keep diagrams, numerical values, and notation on the same worked example. Match
their labels and emphasis as a quantity moves between representations. Reveal
terms in the order needed for the inference rather than presenting the entire
recursion at once. Keep captions for context, questions, assumptions, and claims
the geometry cannot convey; an animated page of prose is still a page of prose.

Animate valid mathematical states. Derive linked views and readouts from the same
parameter or computed states using a qualified Noon pattern. An arbitrary shape
morph between two valid graphs or probability distributions need not describe a
valid intermediate model. If continuous interpolation has no justified meaning,
stage an explicit before/after comparison. Distinguish illustrative repositioning
from physical or data time: easing a time sweep must not silently change the
velocity, sampling interval, or other relationship being taught. Discover actual
Noon capabilities before adopting an upstream updater or camera technique.

In a Kalman lesson, work one prediction, observation, innovation, correction, and
uncertainty update in view before accelerating repeated updates into a trajectory.
Hold the prior and measurement value fixed when comparing measurement uncertainties.
Show prediction-only updates during a measurement gap and let uncertainty evolve
according to the chosen dynamics and process noise; growth is not universal.
Show the returning observation trigger correction. A finished trace plus a caption
describing these events does not expose the mechanism.

## Verify the teaching sequence

Use [Noon's preview workflow](../SKILL.md#qualified-local-preview-route) to
sample just before, during, and after the important changes. For each sampled
beat, check what the viewer would know at that point. For a new or substantially
restaged lesson, review the full sequence at its intended playback pace, including
the opening and payoff. Stills cannot show attention conflicts, dead time, rushed
inferences, or repeated resets. For a narrow repair, replay the affected passage
and its neighboring transitions; broaden review if timing or composition changes.
If playback review is unavailable, identify it as unverified rather than calling
the lesson polished or engaging.

Use these questions as acceptance criteria, not merely storyboard suggestions:

- Does the opening establish a concrete situation and an unresolved question
  before sustained definitions or notation? Does the ending visibly resolve it?
- Can the viewer identify the action, its consequence, and the retained comparison
  in the central worked mechanism? If text supplies every causal step while the
  figure remains unchanged, redesign the beat.
- Can the same objects and quantities be followed across representations? Are
  intermediate states meaningful, and do linked labels and plots agree?
- Is attention directed where the inference happens, with enough observation time
  and no competing motion or reading? Does repetition accelerate only after the
  rule has been demonstrated?
- Are new symbols attached to visible quantities, assumptions stated where needed,
  and the actual example consistent with the arithmetic and simulation?

In a standalone embed, also inspect the smallest intended viewport with controls
visible and audio muted. Concise labels and captions must preserve the question,
operations, and conclusion without surrounding article text or narration. Avoid
turning the silent version into a transcript covering the figure. Try the suggested
edit if the lesson offers one. These checks assess the artifact; playback completion,
self-review, or agreement does not establish that a learner understands it.

A useful final check is to work through an unseen case using only the visible
rule. In the cache example, pause after reading address 0 and predict what will
happen on a read of address 2 or address 8. Then verify the displayed comparison
and totals follow the same rule.

When an explanation does not land, locate the missing prerequisite or inference.
Use a smaller worked case or change the representation while preserving established
terminology. Restore the context connecting the steps instead of just shortening
or repeating the same explanation.

## Further examples

These are source-specific examples, not claims that every 3Blue1Brown video uses
one template. The scene links pin the reviewed revision so the named methods remain
traceable. Study the explanation and identity relationships, not just the effects.

- [Essence of Calculus, published lesson](https://www.3blue1brown.com/lessons/essence-of-calculus/)
  and [chapter 1 source](https://github.com/3b1b/videos/blob/31f8ffe785e860477a6051fde983c02c7d165bc2/_2017/eoc/chapter1.py):
  `ApproximateOneRing` isolates a piece, straightens it, and relates its dimensions
  to an approximation; `GraphRectangles` carries the ring construction into a graph.
  A continuing concrete object motivates the general idea.
- [Linear transformations](https://github.com/3b1b/videos/blob/31f8ffe785e860477a6051fde983c02c7d165bc2/_2016/eola/chapter3.py):
  `MatrixVectorMultiplication.build_to_matrix` moves transformed basis-vector
  coordinates into matrix columns. The notation inherits meaning from the geometry.
- [Derivatives](https://github.com/3b1b/videos/blob/31f8ffe785e860477a6051fde983c02c7d165bc2/_2017/eoc/chapter2.py):
  `CompareTwoTimes` aligns states; `SecantLineToTangentLine` shrinks the interval
  while preserving the local construction. The limiting process is visible.
- [Fourier transforms](https://github.com/3b1b/videos/blob/31f8ffe785e860477a6051fde983c02c7d165bc2/_2018/fourier.py):
  `AddingPureFrequencies` works one sample before tracing the sum;
  `DrawFrequencyPlot.change_frequency` coordinates geometry, numeric frequency,
  guides, and linked plot motion. One controlled change explains several views.
- [Bayes' theorem](https://github.com/3b1b/videos/blob/31f8ffe785e860477a6051fde983c02c7d165bc2/_2019/bayes/part1.py):
  `StateGoal` promises understanding, previews uses, and introduces a historical
  search vignette; `DescriptionOfSteve` invites a prediction. Motivation and a
  question give the later symbols a purpose.
- The ManimGL skills show how to outline a lesson, inspect selected beats, and
  iterate at a checkpoint. Apply these habits using Noon's preview controls.
  [ManimGL Video](https://github.com/do-gongil/manimgl-skill/blob/main/skills/manimgl-video/SKILL.md),
  [ManimGL Interactive Development](https://github.com/adithya-s-k/manim_skill/blob/main/skills/manimgl-best-practices/rules/interactive.md)

## Workflow sources

The teaching guidance synthesizes workflow ideas in Noon-specific wording:

- [Grant Sanderson's advice](https://www.3blue1brown.com/about/): concrete examples,
  purposeful movement, and pictures that explain rather than text that merely moves.
- [Summer of Math Exposition criteria](https://www.3blue1brown.com/blog/some1/):
  early motivation, clarity, and a memorable insight. Use these as design aims,
  not a universal timing quota or evidence of measured learning gains.
- [Matt Pocock's teach](https://github.com/mattpocock/skills/blob/main/skills/productivity/teach/SKILL.md): useful learning goals, sourced lessons, and applied feedback.
- [Jane Street's socratic-tutor](https://github.com/janestreet/agent_skills/blob/master/socratic-tutor/SKILL.md): explicit tutoring intent and demonstrated understanding.
- [Matt Pocock's wait-what](https://github.com/mattpocock/skills/blob/main/skills/productivity/wait-what/SKILL.md): restore context and use consistent, clear terminology.
- [Manim Composer](https://github.com/adithya-s-k/manim_skill/blob/main/skills/manim-composer/SKILL.md): misconceptions, visual narrative, and scene planning.
- [Nico Bailon's Visual Explainer](https://github.com/nicobailon/visual-explainer/blob/main/plugins/visual-explainer/SKILL.md): figures that explain mechanisms and purposeful motion.

These sources do not establish Noon API support or measured teaching effectiveness.
Historical ManimGL helpers, characters, fonts, and camera APIs are not Noon defaults.
Use the existing capability discovery and verified examples to realize the idea.
Retain the applicable notices if copying upstream text, assets, or code; the
workflow synthesis does not require their runtimes or installation scripts.
