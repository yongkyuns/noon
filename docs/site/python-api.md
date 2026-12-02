# Python API guide

Find the Python operation that changes the shape, timing, or camera in your
scene. Start with the [Python walkthrough](python.html) if you need a runnable
scene. This guide uses the `noon` module shared by browser and native Python.
Check [host support](#choose-a-host) before relying on audio, video, external
resources, or callbacks.

## Create, mount, and lay out objects

Subclass [`Scene`](python-Scene.html) and write the scene in `construct`.
Construct shapes such as [`Circle`](python-Circle.html),
[`Polygon`](python-Polygon.html), or a [`Path`](python-Path.html) from
[`VectorPath`](python-VectorPath.html) commands. Mount them with `Scene.add` or
introduce a supported drawable with [`Create`](python-Create.html).

Most placement and bounds operations, including `move_to`, `next_to`, and
`get_center`, live on [`Mobject`](python-Mobject.html). Use
[`VMobject`](python-VMobject.html) for vector path edits and separate fill and
stroke. Use [`VGroup`](python-VGroup.html) for vector families or
[`Group`](python-Group.html) for general groups. Coordinates and spacing use
scene units. Rotations use radians unless the entry specifies otherwise.

## Animate and respond to input

Read [`Scene.play`](search.html?q=Scene.play) and [`Scene.wait`](search.html?q=Scene.wait)
for time in seconds, simultaneous requests, and easing. Chain supported edits
through a mobject's `animate` builder. Use [`Transform`](python-Transform.html)
to keep source identity or [`ReplacementTransform`](python-ReplacementTransform.html)
to replace its scene membership. Use [`Succession`](python-Succession.html) or
[`LaggedStart`](python-LaggedStart.html) for ordered or overlapping starts.

Use [`ValueTracker`](python-ValueTracker.html) to animate a scalar.
[`Scene`](python-Scene.html) owns supported property bindings, input signals,
and click actions. Callback-dependent or input-driven work can restrict replay
and export. See [playback and interaction](playback.html) for first-run seeking
and viewer controls.

## Add content, plots, and effects

- **Text and assets.** Use [`Text`](python-Text.html) for plain text,
  [`MathTypst`](python-MathTypst.html) for Typst equations, and
  [`MathTex`](python-MathTex.html) when the host has LaTeX preparation.
  See [`ImageMobject`](python-ImageMobject.html) for bitmaps and
  [`SVGMobject`](python-SVGMobject.html) for vector imports.
- **Data and coordinates.** Use [`Axes`](python-Axes.html) and `Axes.plot` for
  a function graph. Use `coords_to_point` (also `c2p`) to convert data values
  before placing a marker. See [`BarChart`](python-BarChart.html),
  [`Table`](python-Table.html), and [`Graph`](python-Graph.html) for data displays.
- **Color and compositing.** See [`Color`](python-Color.html), the
  [exported palette](api.html#python), [`Glow`](python-Glow.html), and
  [`Clip`](python-Clip.html). `Mobject.add_effect` attaches an effect by name.
- **Cameras and 3D.** See [`MovingCameraScene`](python-MovingCameraScene.html)
  and [`ZoomedScene`](python-ZoomedScene.html) for planar framing. Use
  [`ThreeDScene`](python-ThreeDScene.html) or [`SpatialScene`](python-SpatialScene.html)
  with [`Mesh3D`](python-Mesh3D.html) and [`WorldTransformTo`](python-WorldTransformTo.html)
  for spatial scenes.

## Choose a host

[Browser integration](web-runtime.html) explains assets, graphics capabilities,
and audio gestures. [Native Python](native-python.html) explains the CPython
package, commands, and supported profiles. [Exporting visuals](export.html)
lists the available still, image sequence, and video workflows. Use
[`NoonError`](python-NoonError.html) and its subclasses when handling typed
engine errors, and [troubleshooting](troubleshooting.html) for a failed run.

## Look up an exact signature

Use the [Python index](api.html#python) to find an import by name or
[search](search.html?q=Axes.c2p) for a member such as `Axes.c2p`. Class pages
show constructors, properties, aliases, and declared attributes. Follow the
base-class link when a method is defined higher up, for example `Circle` →
`VMobject` → `Mobject`. Each callable links to its owning declaration.
