# Documentation site, diagrams, and visual evidence

Read `docs/project-site.md`, `docs/gallery-curation.md`, and the applicable
site workflow before changing the public experience.

## Preserve the site and its identity

Use the existing `web/site/` foundation, CSS, components, and live embed
contracts. Keep the main reading column calm, with readable type, useful
navigation, clear headings, copyable code and restrained accents. A small set
of discoverable actions is better than a grid of panels and controls.
Preserve existing routes, anchors, root/project-prefix behavior, search,
no-JavaScript reading, theme choice and keyboard/touch access.

Use the site to demonstrate Noon, not a parallel presentation engine. View/Code
switching preserves draft and playback; use the canonical editor, execution
and render paths. Do not introduce extra worker/clock/scene authorities or
silently substitute a recording when the live demo fails.

## Choose visual evidence that serves the explanation

For a static architecture relationship, use the existing D2 diagram sources
and shared style in `docs/diagrams/`; update editable source first, regenerate
the checked-in SVG using the owning instructions, and inspect the rendered
figure. Keep labels, direction, ownership, boundaries, and caption accurate.
Avoid new diagram frameworks just to apply a generic skill. Use alt text,
a readable figure at article width, and a larger SVG link where needed.

For creator-facing concepts, prefer a real Noon scene when motion, sequencing,
layout, or interaction makes the explanation clearer. Reuse the shared
[explanation storyboard](../../../../skills/noon-authoring/references/lecture-design.md#storyboard-the-explanation)
to connect each visible change to the learner's question and resulting insight. Read
[noon-authoring](../../../../skills/noon-authoring/SKILL.md) for capability
discovery, source, preview, and visual verification. Preserve editable source,
mathematical meaning and provenance. Inspect initial, intermediate, and final
states, including transition interiors, plus readable thumbnails and actual
interaction where relevant. Use its qualified preview route for claims of
rendered evidence; if unavailable, report the source review and the remaining
visual check separately.

For an animated tutorial or standalone gallery embed, apply the shared
[explainer acceptance checks](../../../../skills/noon-authoring/references/verification.md#explainer-acceptance),
including its opening, visible mechanism, continuity, and intended-pace review.
Check a standalone embed with audio muted; an article's adjacent prose cannot
supply context that disappears when the scene is copied into the gallery. A static
article figure may rely on its caption and surrounding explanation. Do not duplicate
the authoring pedagogy here or treat every documentation figure as a video lesson.

Use `web/site/examples.json` and the existing media capture pipeline for curated
README GIFs or site examples. Follow `docs/project-site.md`; captured assets
must come from the actual Noon sources. Keep source/build/media identity and
sampled times. Captured motion is not a benchmark. Do not assert that a clip
is polished based only on a successful renderer exit.

## Verify proportionately

From the repository root, consult the current `docs/project-site.md`,
`scripts/check.sh`, and owning workflow for prerequisites and exact commands.
For site/README media and runtime changes, these are existing entrypoints:

| Surface | Evidence |
| --- | --- |
| Wording or link | Source accuracy and link/fragment review |
| Generated API/docs | `scripts/build-project-docs.sh` and the owning documentation/site checks |
| Site structure/control changes | `node --test scripts/project-site.test.mjs web/project-site-editorial.test.mjs web/project-site-controls.test.mjs` |
| Curated media | `node scripts/capture-project-media.mjs`, inspect actual captures and provenance |
| Staged site | `node scripts/build-project-site.mjs`, `node scripts/project-site-smoke.mjs` |
| Live embeds | `xvfb-run -a node scripts/project-site-embed-smoke.mjs` with required built runtime and browser tools |
| Engine/public semantics | Focused owning tests, paired examples, `bash scripts/check.sh fast` or required full gate |

Run only the relevant checks for instruction-only or prose changes; broader
validation is required when the shared build or runtime is touched. Inspect
desktop and mobile pages in both themes (including 320 CSS px reflow). Check
heading hierarchy, code and math legibility, focus, contrast, keyboard/touch
behavior, reduced motion, navigation and failure recovery. Preserve the
website's live experience and actual runtime gates. A layout test using
placeholders is not proof of a working runtime, and automated checks alone are
not a visual or accessibility review.

A merge or successful review build does not deploy Pages. Follow the separate
manual approval and revision pin described by `docs/project-site.md`.

## Reference influences

This workflow is written for Noon, informed by external guidance rather than
vendored third-party skills or scripts:

- [Diátaxis](https://diataxis.fr/) and [Matteo Collina's documentation skill](https://github.com/mcollina/skills/blob/main/skills/documentation/SKILL.md): page purpose and reader task.
- [Mthines docs](https://github.com/mthines/agent-skills/tree/main/skills/authoring/docs): README and change audit.
- [Vercel agent skills](https://github.com/vercel-labs/agent-skills), [web design guidelines](https://vercel.com/design/guidelines), and [Next.js docs diagrams](https://github.com/vercel/next.js/tree/canary/.agents/skills/docs-diagrams): editorial and visual review.
- [Next.js write-guide](https://github.com/vercel/next.js/tree/canary/.agents/skills/write-guide): progressive examples.
- [Matt Pocock's writing-for-agents](https://github.com/mattpocock/skills/blob/main/docs/productivity/writing-for-agents.md): focused triggers, progressive disclosure, and avoiding duplicate instructions.
- [Google developer documentation style](https://developers.google.com/style), [Rust API documentation guidelines](https://rust-lang.github.io/api-guidelines/documentation.html), [Rustdoc doctests](https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html): clear prose and executable API examples.
