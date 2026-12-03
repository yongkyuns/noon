# Troubleshooting

Start with the matching symptom below. Try the unchanged example on the same
host so you can tell whether the problem is in setup, playback, or your edits.

## The preview is blank

If the preview shows **Play scene**, tap it. The first run needs a network
connection and WebGPU or WebGL2. If **Retry** appears, use it to reload the
preview. If the scene reports an error, open **Code** for the diagnostic and
correct the draft. Try [the unchanged first scene](../../playground.html?catalog=showcase&example=showcase-first-scene)
in the full playground to compare.

## Editing does not update the view

Wait for a typing pause or finish an input-method composition. The embed uses
the gallery's debounced auto-run, not execution after each partial keystroke.
View/Code changes retain the draft; they do not submit source or restart playback.
Use the [full playground](../../playground.html?catalog=showcase) to inspect
playback and recovery controls or compare the same unchanged source.

## Import or native build fails

Use the pinned Rust toolchain and supported CPython version. The development
extension command needs the correct `PYTHONPATH`; an installed matching wheel
should not. A wheel for another interpreter, ABI or platform will not become
compatible by renaming it. Consult [native Python details](native-python.html)
and the candidate guidance in [the reference](reference.html#initial-release-candidates).

## Text or equations differ from expectations

Check the text constructor, font resources and whether you are using Typst or
LaTeX. LaTeX preparation has its own host requirements. Start from the matching
text example in [the reference](reference.html), not a different renderer's
implicit asset or font behavior.

## Seek, restart, or export is unavailable

If the timeline shows a striped end, the scene is still preparing. Seek within
the available range or wait for more of it to become ready. **Replay unavailable**
means the viewer cannot use retained history for that run. Live callbacks and
unrecorded input can cause this. See [how playback reports readiness](playback.html#run-replay-and-restart)
and [what each export path supports](export.html).

## MP4 creation fails

Confirm FFmpeg is installed with the needed encoder, the graphics driver supports
capture, and the destination policy allows the output. Test a finite unchanged
lesson first. Consult [native export details](export-details.html) for cancellation,
limits and output handling.

## How to report a useful issue

Include a minimal source, exact revision or candidate filename, host details,
expected result and complete diagnostic. A screenshot helps explain visual
behavior; a short reproducible program helps distinguish semantics, host and
renderer failures. Never include access tokens or private paths unnecessarily.
