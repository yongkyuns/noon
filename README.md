# Noon

Noon is an experimental animation engine inspired by [Manim](https://www.manim.community/).
It is written in Rust, with performance in mind, and supports authoring in **Python
(native and web)** and **Rust**.

The goal is to make creating animated visuals feel frictionless. Mathematical
explanations are one use, but the scope also includes simulations, interactive
design, and other kinds of visual experiments.

[Website](https://yongkyuns.github.io/noon/) ·
[Try the playground](https://yongkyuns.github.io/noon/playground.html?catalog=showcase) ·
[Implementation reference](REFERENCE.md) · [Architecture](docs/architecture.md)

## A few examples

These GIFs are excerpts rendered by Noon. Click one to open its editable Python
source and run the complete scene in the browser. They show the output, not a
performance benchmark.

| Why loop order changes cache misses | Why a doubling curve becomes a straight line |
| --- | --- |
| [![Four adjacent values move from memory into a cache slot](https://yongkyuns.github.io/noon/site/media/showcase-cache-locality.gif)](https://yongkyuns.github.io/noon/playground.html?catalog=showcase&example=showcase-cache-locality) | [![A curved plot straightens as the vertical scale changes](https://yongkyuns.github.io/noon/site/media/showcase-doubling-curve.gif)](https://yongkyuns.github.io/noon/playground.html?catalog=showcase&example=showcase-doubling-curve) |
| Trace array reads and cache-line replacement. | Follow a plotted point and change the vertical scale. |
| **Why water speeds up through a narrow channel** | **Why a neon sign glows beyond its edges** |
| [![Two colored volumes extend downstream in a 3D channel](https://yongkyuns.github.io/noon/site/media/showcase-channel-flow.gif)](https://yongkyuns.github.io/noon/playground.html?catalog=showcase&example=showcase-channel-flow) | [![Three panels separate a sharp stroke, its soft halo, and the combined result](https://yongkyuns.github.io/noon/site/media/showcase-neon-glow.gif)](https://yongkyuns.github.io/noon/playground.html?catalog=showcase&example=showcase-neon-glow) |
| Use a 3D camera to compare equal volumes through different sections. | Build and combine the sharp and soft layers of neon light. |

**Rectangles become an integral**

[![Left-edge rectangles get thinner under a yellow curve](https://yongkyuns.github.io/noon/site/media/showcase-riemann-sums.gif)](https://yongkyuns.github.io/noon/playground.html?catalog=showcase&example=showcase-riemann-sums)

The [gallery](https://yongkyuns.github.io/noon/playground.html?catalog=showcase)
also includes plots, text and equations, code blocks, 3D examples, audio, and
input-driven scenes such as
[click selection](https://yongkyuns.github.io/noon/playground.html?example=showcase-pointer-selection)
and [dragging objects](https://yongkyuns.github.io/noon/playground.html?example=showcase-translation-drag).
Each example has its source available to edit.

## Try it in the browser

Open the [playground](https://yongkyuns.github.io/noon/playground.html?example=showcase-first-scene),
choose an example, and press **Run**. Edit the Python source and run it again.
There is nothing to install; the first run downloads the WebAssembly engine and
Pyodide. Rendering uses WebGPU or WebGL2, depending on the browser and device.

A small scene looks like this:

```python
from noon import *

class Demo(Scene):
    def construct(self):
        circle = Circle(color=BLUE)
        square = Square(color=PINK)
        square.next_to(circle, RIGHT)

        self.play(Create(circle), Create(square))
        self.play(
            circle.animate.shift(UP),
            square.animate.rotate(PI / 4),
            run_time=2,
        )
        self.wait(1)
```

The [first-scene example](web/python/examples/showcase_first_scene.py) adds
captions, styling, and a few more animation steps.

## Run it locally

Start from a checkout. Native builds use the Rust toolchain pinned in
[`rust-toolchain.toml`](rust-toolchain.toml); Python also needs CPython 3.11 or newer.
The commands below use a POSIX shell. Native windows require a working graphics
adapter and the platform's usual window-system dependencies.

```bash
git clone https://github.com/yongkyuns/noon.git
cd noon
```

### Python

Build the native extension and run a scene through the shared Rust engine:

```bash
python3 scripts/build-native-python.py --profile dev
PYTHONPATH=build/python python3 -m noon_native web/python/examples/ordinary_affine_play.py
```

This is the native CPython path, not the browser exporter. See
[Native CPython](REFERENCE.md#native-cpython) for headless execution, snapshots,
scene selection, and current limitations. This command builds the extension
from the checkout; prepublication wheel candidates are described below.

### Rust

Run an existing native example:

```bash
cargo run -p noon-native --example ordinary_affine_play
```

Rust uses the same engine directly, without Python. See the
[native examples](crates/noon-native/examples) and
[Rust authoring reference](REFERENCE.md#authoring) for scene construction,
and sequential animation. Rust also runs as WebAssembly; host setup differs
from the native runner.

For a local browser build, follow the [web guide](web/README.md).

The [hand-drawn diagram](web/python/examples/hand_drawn.py) uses
`stroke=SketchStroke(TEAL, roughness=1.25, seed=8)` on a `Rectangle` with
`Create` and `HatchPaint`. The same stroke works on lines, arrows, and circles.
Noon adapts the [RoughJS](https://github.com/rough-stuff/rough) line and Bézier
stroke algorithms to retained contours.
Run the paired Rust demo with `cargo run -p noon-native --example hand_drawn`.
The [sketch path demo](web/python/examples/hand_drawn_paths.py) uses the same
style on an open `Path` and a `VMobject` with a filled contour and a hole.
The [sketch text demo](web/python/examples/showcase_sketch_text.py) uses the same stroke
on `Text` and `MathTex` glyph outlines with `Create` and `Write`.
The [3D sketch path demo](web/python/examples/sketch_paths_3d.py) uses `Create`
on world-space paths during a camera orbit. The stroke draws progressively
while the fill eases in. Run the paired Rust demo with
`cargo run -p noon-native --example spatial_sketch_paths`.
The [surface Create demo](web/python/examples/surface_create.py) reveals a checkerboard
saddle along its `u` axis as the camera orbits a foreground panel. Run it with
`cargo run -p noon-native --example surface_create`.
The [cube sketch demo](web/python/examples/cube_sketch_wireframe.py) uses
`Cube(stroke=SketchStroke(TEAL))` on all 12 edges with opaque, unlit faces.
Use `fill_opacity=0` for a bare wireframe.
The [prism sketch demo](web/python/examples/prism_sketch_wireframe.py) uses the
same edge style on `Prism(dimensions=(3.5, 1.75, 1.25), stroke=SketchStroke(TEAL))`.
Run the paired Rust demo with `cargo run -p noon-native --example prism_sketch_wireframe`.
The [mesh crease demo](web/python/examples/mesh_sketch_creases.py) uses
`Mesh3D.polyhedron(vertices, triangles, stroke=SketchStroke(TEAL))` on a closed,
consistently wound mesh with opaque, unlit faces. Shared coplanar edges are
omitted. Run the paired Rust demo with `cargo run -p noon-native --example mesh_sketch_creases`.
The [silhouette demo](web/python/examples/mesh_sketch_silhouette.py) uses
`silhouette=True` to keep only the contour as the camera moves. Run the paired
Rust demo with `cargo run -p noon-native --example mesh_sketch_silhouette`.
The [smooth sphere demo](web/python/examples/sphere_sketch_silhouette.py) uses
`Sphere(stroke=SketchStroke(TEAL))` to draw a smooth, seeded silhouette through
camera motion. The sketch profile uses a full sphere with an opaque, unlit fill.
Run the paired Rust demo with `cargo run -p noon-native --example sphere_sketch_silhouette`.
The [smooth cylinder demo](web/python/examples/cylinder_sketch_silhouette.py) uses
`Cylinder(stroke=SketchStroke(TEAL))` on an opaque, unlit capped cylinder.
Its retained contour follows the side and visible rim arcs into the end-on view.
Run the paired Rust demo with `cargo run -p noon-native --example cylinder_sketch_silhouette`.
The [capped cone demo](web/python/examples/cone_sketch_silhouette.py) uses
`Cone(show_base=True, stroke=SketchStroke(TEAL))` with opaque, unlit faces.
The contour follows the apex and base rim through a side-on to base-on orbit.
Run the paired Rust demo with `cargo run -p noon-native --example cone_sketch_silhouette`.
The [torus sketch demo](web/python/examples/torus_sketch_silhouette.py) uses
`Torus(stroke=SketchStroke(TEAL))` with an opaque, unlit fill. Its inner rim
closes as the camera approaches edge-on while the outer contour stays visible.
Run the paired Rust demo with `cargo run -p noon-native --example torus_sketch_silhouette`.
The [sketched Line3D demo](web/python/examples/line3d_sketch_silhouette.py) uses
`Line3D(start, end, thickness=0.62, stroke=SketchStroke(TEAL))` to sketch the
capped tube between two endpoints. Thickness is the tube radius.
Run the paired Rust demo with `cargo run -p noon-native --example line3d_sketch_silhouette`.
Use `obj.set_stroke(SketchStroke(TEAL), width=3)` to style an existing shape,
text object, or group. `SVGMobject`, `Axes`, and `VGroup` also accept the
`stroke=` option at construction.

## Release candidates

Registry names are not yet finalized, and the existing `noon` entries on
crates.io and PyPI are unrelated projects. The current checkout supports
packaging and qualifying Rust crates, native Python wheels, and versioned
browser archives without publishing them. For the commands, supported
platforms, and limitations, see [initial release candidates](REFERENCE.md#initial-release-candidates).

## Current scope and Manim compatibility

Noon follows much of **Manim Community Edition's semantics and visual behavior**
for supported features, particularly common 2D authoring. Familiar operations such
as `Scene`, `play`, `wait`, `Create`, `Transform`, and `.animate` are the intended
starting point. It is not a drop-in implementation of every Manim class, option,
or renderer behavior.

Compatibility is useful, but it is **not a strict long-term goal**. As new features
are added, Noon may take a different direction. Its own runtime, rendering,
interaction, and performance constraints also differ from Manim's.

Noon remains experimental. APIs are changing, and feature coverage differs
between native Python, browser Python, and Rust. In native Python, arbitrary
callbacks use sampled execution, drag scenes open at their authored endpoint,
and device audio is available in audio-enabled builds. See the
[implementation reference](REFERENCE.md) for feature setup and playback support.

## Project background

Noon started years ago as a minimal working prototype. It was recently redesigned
with AI agents, which now contribute much of the development. The project is an
ongoing exploration of what a tool for authoring animated visuals can be.

## Development

The [architecture guide](docs/architecture.md) explains the shared Rust engine and
is the authority for its design. The previous detailed README is retained as the
[implementation reference](REFERENCE.md), including host-specific boundaries and
advanced examples. [Open issues](https://github.com/yongkyuns/noon/issues) track
current work.

Run the repository's validation entrypoint when changing code:

```bash
bash scripts/check.sh fast
```

Bug reports are most useful with a small scene, the revision used, the host or
browser, and what you expected to see. Captured website media and their source
hashes are regenerated by the Pages build; see
[website maintenance](docs/project-site.md).
