# Content, API contracts, and documentation review

## README and first experience

The README and site homepage should give a new creator an accurate answer:
what Noon makes possible, what a result looks like, and how to try it.

- Open with a concrete description of the project and audience. Preserve the
  current scope and experimental/release status. Avoid broad claims about
  Manim compatibility, speed, or availability without qualification.
- Lead with a small curated set of real Noon outputs and the shortest working
  browser or local path. Pair representative media with its editable source.
  Keep the existing media allowlist/provenance in `docs/project-site.md`.
- Give clear next steps for Python authors, Rust authors, and contributors.
  Link detailed installation/host requirements, feature recipes, API lookup,
  troubleshooting and implementation details to their owning pages.
- Keep the root README a front door, not a release log or full API inventory.
  Move new feature recipes to the relevant guide or reference when appropriate;
  don't remove useful instructions or links without a maintained destination.
- Show the working directory, toolchain, prerequisite and expected visible
  result for each command. Label checkout builds and candidates accurately;
  do not direct users to unrelated packages sharing the Noon name.

## Progressive guides

Use the shared [lecture design](../../../../skills/noon-authoring/references/lecture-design.md)
workflow for the reader's learning goal, prerequisites, source-grounded claims,
likely misconception, and a small transfer check. For a tutorial, choose a
recognizable visual goal; for an explanation, choose the mechanism the reader
should understand. Show the initial state, a small working program and its
visible result. Introduce shapes, layout, text, timing or interaction only when
they contribute to that goal. Make each edit observable. End with a useful
variation and its expected result so the reader can apply the same rule.

Prefer a maintained source example over a copied untested fragment. Mark partial
snippets and supply required imports/assets, scene entry point and host setup.
Label what viewers can observe at a particular time and distinguish authored
scene time, host wall time, and capture time. Use the scene-authoring skill for
actual visual work and tests. Don't hide an API limitation by rewriting the
lesson to use unrelated semantics or a different engine.

## API contracts

Generated Rustdoc and source-derived Python pages own signatures and declarations.
Update owning source docs and regenerate through existing builders. Do not
hand-edit generated pages or duplicate reference inventories in guide prose.

Document the details a caller cannot safely infer from a signature:

| Contract | Details when relevant |
| --- | --- |
| Inputs | Units, coordinates, color space, defaults, valid ranges, accepted values |
| Scene semantics | Membership, identity, copying, layout/bounds, ordering, lifetime |
| Animation | Authored time, duration, easing, composition, endpoint and seek behavior |
| Interaction | Host input ownership, callbacks, replay/continuation limits, atomic edits |
| Errors | Invalid handles/arguments, exceptions, rollback, panics and unsafe conditions |
| Availability | Native Rust, direct Rust/WASM, native Python, browser Python, optional features |

Trace shared semantic behavior to Rust. For a frontend-specific convenience,
state the wrapper's contract without suggesting a second engine. Use tested
Rust examples/doctests and executable Python examples as appropriate. Keep
capability discovery, supported behavior, paired semantic equivalence,
visual qualification and host-specific support distinct. The Python index's
static export inventory alone is not a feature-support table.

## Review for drift

1. Pin the change scope or PR base/head. Identify observable changes: public
   names/signatures, defaults, semantics, capabilities, host restrictions,
   installation/export commands, examples, or claims.
2. Search for affected old/new identifiers and workflows in the root README,
   `docs/site/`, `REFERENCE.md`, source docs, examples, gallery manifests and
   relevant architecture pages. Include incoming anchors and example links.
3. Classify discrepancies as stale, missing, duplicated, generated, or
   intentionally historical. Update the canonical source and regenerate
   dependent output when required. Remove stale promises; preserve historical
   evidence and the sole architecture authority.
4. Run the relevant existing checks and, for changed visual behavior, use the
   authoring skill to inspect actual output. Do not claim all frontends work
   from one frontend's test. See [site and visuals](site-and-visuals.md).
5. Report concrete issues by file/line, reader impact, evidence and focused
   remedy. Separate factual/behavior defects from editorial preferences.
   State what remains unverified.

For broad audits, walk one new-reader route and one returning-reader lookup.
Check that the guide, API reference, and examples link to each other naturally,
and that every important claim has a maintained source.
