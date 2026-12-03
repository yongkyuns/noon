# Noon

Noon is an experimental, open-source engine for creating animated diagrams,
explanations, and interactive visuals. Write Python scenes in the browser or
on your machine, or author scenes directly in Rust. The Python API draws on
[Manim Community Edition](https://www.manim.community/).

[Website](https://yongkyuns.github.io/noon/) ·
[Documentation](https://yongkyuns.github.io/noon/site/docs/index.html) ·
[Examples](https://yongkyuns.github.io/noon/site/docs/examples.html) ·
[API reference](https://yongkyuns.github.io/noon/site/docs/api.html)

## Try it in the browser

Open [Your first animation](https://yongkyuns.github.io/noon/site/docs/getting-started.html).
If you see **Play scene**, tap it. The first load downloads the engine and
Python runtime. Once the circle and square appear, open **Code**, change both
occurrences of `BLUE` on the circle's line to `GREEN`, and return to **View**.
The edit runs after you pause typing. The circle turns green and the square stays
pink.

Open the [full playground](https://yongkyuns.github.io/noon/playground.html?catalog=showcase&example=showcase-first-scene)
for the **Run** button and timeline. The browser needs WebGPU or WebGL2.

## A few examples

Click a Noon-rendered excerpt to run the complete scene in the playground and
edit its Python source.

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

## Run it locally

Both paths open the same two-second lesson in a native window. Look for a title,
an equation, and two shapes that move right together in two steps. Use a POSIX
shell, the [pinned Rust toolchain](rust-toolchain.toml), and a working graphics
driver. For platform prerequisites, see [Choose your setup](https://yongkyuns.github.io/noon/site/docs/installation.html).
Build from a checkout while the registry names are still being chosen.

```bash
git clone https://github.com/yongkyuns/noon.git
cd noon
```

### Python

With CPython 3.11 or newer, build the native extension and run the checked-in scene.

```bash
python3 scripts/build-native-python.py --profile dev
PYTHONPATH=build/python python3 -m noon_native web/python/examples/first_lesson.py
```

Follow the [Python walkthrough](https://yongkyuns.github.io/noon/site/docs/python.html)
to see how the source groups the shapes and sets their timing.

### Rust

Run the matching example directly from Rust.

```bash
cargo run --locked -p noon-native --example first_lesson
```

The [Rust walkthrough](https://yongkyuns.github.io/noon/site/docs/rust.html)
explains the constructor and how to export it. For a local browser build or
direct Rust/WASM authoring, follow the [web guide](web/README.md). The
[scene authoring guide](https://yongkyuns.github.io/noon/site/docs/guide.html) covers paints, sketch strokes,
and spatial scenes with links to the checked-in examples.

## Release candidates

Registry names are not yet finalized, and the existing `noon` entries on
crates.io and PyPI are unrelated projects. The current checkout supports
packaging and qualifying Rust crates, native Python wheels, and versioned
browser archives without publishing them. For the commands, supported
platforms, and limitations, see [initial release candidates](REFERENCE.md#initial-release-candidates).

## Current scope and Manim compatibility

If you know Manim, start with `Scene`, `play`, `Create`, `Transform`, and
`.animate`. Noon follows ManimCE for supported operations, especially common 2D
scenes. APIs and coverage are evolving across browser Python, native Python, and
Rust. Check the [implementation reference](REFERENCE.md) for host support and
playback limits.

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
