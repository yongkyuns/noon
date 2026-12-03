# Scene authoring

Group shapes so they move together, then decide which changes happen at the
same time. The [Python](python.html) and [Rust](rust.html) walkthroughs introduce
these ideas with a runnable scene.

## Scene, objects, and layout

A scene holds authored objects and their relationships. A shape declaration is
not a DOM element. Arrangement methods such as `next_to`, `shift` and grouping
operate in scene coordinates through the shared semantic engine. The web page's
CSS size affects presentation, not the authored geometric coordinates.

Use families when several shapes should share an animation. Keep permanent
scene edits distinct from effective values produced by an active animation or
updater; this distinction matters when querying live state and adding callbacks.
The [implementation reference](reference.html#authoring) explains these boundaries.

To keep a line or arrow attached to moving 2D shapes, use `Scene.connect` and
add the returned group to the scene. Anchors are points in each shape's local
coordinates and follow the shape's transforms. See the
[anchored connectors example](../../crates/noon-python/examples/anchored_connectors.py)
and its [native Rust counterpart](../../crates/noon-native/examples/anchored_connectors.rs).

## Introduce and animate objects

```python
from noon import *

class Demo(Scene):
    def construct(self):
        circle = Circle(color=BLUE)
        square = Square(color=PINK).next_to(circle, RIGHT)
        self.play(Create(circle), Create(square))
        self.play(circle.animate.shift(UP),
                  square.animate.rotate(PI / 4), run_time=2)
        self.wait(1)
```

Animations passed to one ordinary `play` run together; successive calls express
successive segments. `wait` advances authored time. In Rust, tuples, arrays and
vectors can group animation requests; use the documented timing options rather
than manually driving wall-clock time.

## Text, formulae, plots and code

The first lesson uses `Text` and `MathTypst`. Typst and LaTeX are separate paths:
do not assume a LaTeX expression can be passed unchanged to a Typst constructor.
Read the [implementation reference](reference.html) for text resources,
`Tex`/`MathTex` preparation, plotting, code blocks, images and supported profiles.
The generated [Python API](api.html#python) links the current constructors and
their source declarations.

## Paints, shaders and effects

Paints determine a surface's appearance; effects may operate on a rendered
object or group. The supported effect profile and compositing order matter.
Start with a qualified example rather than applying a browser-only API to a
native Python scene without checking its host support.

[Interference is addition](../../playground.html?catalog=showcase&example=showcase-wave-interference) uses analytic
wave fields and a shared shader material; it is not a numerical wave simulation.
[Make it move](../../playground.html?catalog=showcase&example=showcase-editorial-cover) combines type, animated color, grain and
backdrop effects. Full details remain in
[paints, effects and shader materials](reference.html#paints-effects-and-shader-materials).

### Sketch strokes

Use `stroke=SketchStroke(TEAL, roughness=1.25, seed=8)` when creating a shape,
or `obj.set_stroke(SketchStroke(TEAL), width=3)` to style an existing object.
Noon adapts [RoughJS](https://github.com/rough-stuff/rough) stroke algorithms
to retained contours. The [hand-drawn diagram](../../web/python/examples/hand_drawn.py)
pairs a seeded stroke with `HatchPaint` and `Create`. See also
[open paths and filled contours](../../web/python/examples/hand_drawn_paths.py)
and [text and equation outlines](../../web/python/examples/showcase_sketch_text.py).
Run the paired native diagram from the checkout with
`cargo run --locked -p noon-native --example hand_drawn`.

## Spatial scenes and cameras

Spatial geometry, world transforms and cameras use the shared Rust operations,
not a separate scene engine. Coverage differs by host and feature combination.
Consult the spatial sections in [the reference](reference.html), then run the
paired source example on the actual target before relying on a capability.

- **Reveal geometry during an orbit.** The
  [3D sketch paths](../../web/python/examples/sketch_paths_3d.py) draw strokes
  while their fills appear. [Surface Create](../../web/python/examples/surface_create.py)
  reveals a checkerboard saddle along its `u` parameter.
- **Show edges or the outline.** [Cube](../../web/python/examples/cube_sketch_wireframe.py)
  and [prism](../../web/python/examples/prism_sketch_wireframe.py) sketch their edges.
  [Mesh creases](../../web/python/examples/mesh_sketch_creases.py) omit shared coplanar
  edges of a closed mesh. The [mesh silhouette](../../web/python/examples/mesh_sketch_silhouette.py)
  uses `silhouette=True` to keep the contour as the camera moves.
- **Follow smooth silhouettes.** Compare the
  [sphere](../../web/python/examples/sphere_sketch_silhouette.py),
  [capped cylinder](../../web/python/examples/cylinder_sketch_silhouette.py),
  [capped cone](../../web/python/examples/cone_sketch_silhouette.py),
  [torus](../../web/python/examples/torus_sketch_silhouette.py), and
  [Line3D](../../web/python/examples/line3d_sketch_silhouette.py) examples.
  For Line3D, `thickness` is the tube radius.

The [native examples directory](../../crates/noon-native/examples) includes
the matching scenes for these sketch and reveal techniques.

## Callbacks and interaction

Ordinary code computes values during authoring. An updater or input-driven action
may instead require host code while the scene is running. That can restrict
preparation, seeking or export. Do not promise deterministic replay for an
unrecorded input-dependent scene. See [playback and interaction](playback.html).
