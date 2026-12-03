---
name: noon-documentation
description: Write, maintain, or audit Noon's developer README, installation and authoring guides, Rust and Python API documentation, examples, diagrams, and documentation website. Use for public behavior changes, documentation drift, and reader-experience review. Delegate scene authoring and visual qualification to noon-authoring; do not use this skill to define engine architecture.
---

# Noon documentation

Help someone create a visual result, understand the API, or find an exact
contract. Make the public introduction inviting without promising unqualified
features. Preserve the shared Rust engine and the existing editorial identity.

## 1. Locate the reader's task and the owning source

Read the applicable root `AGENTS.md`, [architecture](../../../docs/architecture.md)
for relevant ownership, and [project site](../../../docs/project-site.md) for
site/media work. Identify the reader, starting state, task, and observable
success. Ask only if a material distinction is unresolved.

| Surface | Owner (repository-root paths) |
| --- | --- |
| Project introduction | `README.md`, `web/site/index.html` |
| Public documentation | `docs/site/`, `scripts/build-project-docs.sh`, `scripts/site/` |
| Detailed implementation reference | `REFERENCE.md` |
| Rust and Python API | Owning Rust items and Python declarations; generated reference pages |
| Site presentation and live examples | `web/site/`, `web/site/examples.json`, canonical playground |
| Scene capability, examples, qualification | `skills/noon-authoring/`, `docs/gallery-curation.md`, owning examples/tests |
| Internal architecture and diagrams | `docs/architecture.md`, `docs/type-map.md`, `docs/diagrams/` |

Choose one dominant purpose: tutorial (learn through a result), how-to (complete
a task), reference (look up facts), or explanation (understand a model).
Cross-link instead of duplicating. Keep creator documentation distinct from
maintainer internals; never create a second architecture or roadmap.

## 2. Lead with a useful result

For README, walkthrough, API or change-review work, read
[content and contracts](references/content-and-contracts.md).

For tutorials and conceptual explanations, reuse the shared
[lecture design](../../../skills/noon-authoring/references/lecture-design.md)
workflow. Default to a direct explanation; use interactive tutoring only when
requested. Keep the learning goal, source grounding and teaching sequence in
that workflow rather than introducing a separate pedagogy guide.

Show what a scene does before explaining its mechanics. A beginner should
make or edit something recognizable early, then learn each new concept when it
helps change the result. Prefer one useful, complete scene to a catalogue of
methods. Keep the source visible, copyable, and editable.

Distinguish creator-friendly Python ergonomics from shared Rust behavior;
Rust remains first-class on native and direct Rust/WASM. Do not describe
a Python-only convenience as a shared API. Use existing paired examples when
teaching common semantics and maintain equivalent executable proof for
significant common semantics as required by AGENTS.md.

Use plain, active sentences and concrete verbs. Avoid generic enthusiasm,
repeated summaries, inventories masquerading as tutorials, and lists of
internal implementation details. Explain limitations where they affect the
reader; don't bury them or repeat warnings across every page.

## 3. Qualify examples and claims

Use [noon-authoring](../../../skills/noon-authoring/SKILL.md) to discover current
capabilities, select a real example, author or modify a scene, and inspect
rendered output. Reuse its preview and verification routes. An exported name
or a ready example is not proof of every host/option combination. Do not
substitute another renderer or claim that an uninspected frame looks correct.

Verify public signatures and defaults against the owning source, host support
against actual qualification, and installation against real artifacts. Native
Rust, direct Rust/WASM, native CPython, and browser Python have distinct host
setup and capability limits. Label which path was tested. Never claim registry
publication, complete Manim compatibility, or performance from a demo.

## 4. Review visual communication and the actual site

Read [site and visuals](references/site-and-visuals.md) when editing diagrams,
media, navigation, site styles, controls or interactive documentation. Preserve
existing components, visual tokens and live runtime ownership. Prefer
meaningful visuals over decoration, and a reading path over a dashboard.

Build the relevant site and inspect the affected pages and representative
long/code-heavy pages at desktop and phone sizes, light and dark themes.
Check links, focus, keyboard/touch controls, code, layouts and live examples
as applicable. Keep structural/layout checks, actual runtime rendering and
performance evidence separate.

## 5. Review for drift and report

For changed public behavior, use the drift audit in
[content and contracts](references/content-and-contracts.md#review-for-drift).
Use the current documented validation entrypoints and select checks that
resolve concrete risk. Do not add new test frameworks or regenerate unrelated
assets for a prose-only edit.

Report the reader improvement, changed sources, commands run, observed output,
and unresolved checks. Separate API/source checks, real rendered inspection,
host support, and publication status. Follow the existing deployment
authorization; a documentation change or merge is not a deployment request.
