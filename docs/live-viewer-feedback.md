# Mark up a paused lesson

In the playground, select **Comment** above a scene with prepared playback or
a loaded finite soundtrack scene such as **Double the input**.
Noon pauses the preview so you can drag a rectangle right on the scene, click
to drop a pin, or press Enter to mark the center. Write your note under the
preview and select **Add to source**. The note is appended to the current Python
draft as ordinary comments, including the captured time, image-relative bounds,
and hash of the source that produced the frame. Existing edits stay in the draft
and playback stays paused.

With prepared playback, releasing a rectangle checks the paused frame for up to four
overlapping 2D objects. The comment includes their types, visible text, and
Python creation or caller lines when available. Dense scenes can yield a partial
list, and the marked region still gives the reviewer a place to look.

Use **Save .py** to save the annotated scene. An agent can use the `Noon feedback`
comments, recorded times, and object hints to address the notes in the Python
source. Coordinates start at the top-left of the captured image. Use **Run** to
play the revised scene.

## Inspect a paused object

Select **Inspect** in the Playground, then click an object in a scene with
prepared playback. The panel reports the picked object, its unambiguous outer
group when available, its bounds and current values, and the timeline channels
known for that object. **Line** and **Called from line** jump to the Python
source that produced the frame when the editor still matches that Run. Click
again after scrubbing to inspect the newly displayed frame.

For visible, fully revealed text in 2D, **Frame edge** flags text bounds
that extend past the displayed frame. Check the paused picture to see which
letters are cut off, then follow the source link to adjust the label.

**Text size** flags visible plain or markup text whose estimated font height is
below 12 CSS pixels in the current 2D preview. Select the label again after
resizing or changing the view to check its new size. Readability also depends
on the font and contrast.

**Text overlap** shows one other visible label whose bounds intersect yours
inside the frame and links to its source when available. The inspector searches
a bounded set of nearby objects. Check the picture to see whether the overlap
affects readability or is intentional.

**Text coverage** checks text against the fill of a solid, opaque, unrotated
rectangle drawn in front of it. Select the uncovered part of a label or select
the rectangle to find a fully hidden label. The inspector links to the other
object's source when available. Partial coverage is estimated from bounds.

The panel uses the existing viewer pickers. Planar coverage follows their
shape and bounds rules. The 3D picker follows filled mesh triangles. An object
with no recorded Python site can still be inspected.
