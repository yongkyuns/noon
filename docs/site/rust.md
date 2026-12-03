# Rust walkthrough

Move two shapes as a group, open the scene in a native window, and export it as
video or PNG frames. The constructor uses a synchronous `BlockingScene`,
ordinary Rust functions, and a loop. This is the [same lesson as in Python](python.html).

## The complete synchronous lesson

<!-- noon:source crates/noon/src/example_scenes/first_lesson.rs -->

## What the code owns

`BlockingScene` exposes the scene-authoring operations. The `step` helper receives
that scene and a typed family handle. It returns `Result<(), ScriptError>` so
errors propagate through ordinary Rust error handling. It does not allocate or
manage a separate renderer or event loop.

`scene.family` groups the shape handles. The animation builder describes a shift;
`AnimationOptions` supplies its duration and rate function. `scene.play_with`
waits at the engine's logical completion boundary before the loop continues.
The title, formula and final caption use the same scene resource path.

## Run in a native window

```sh
cargo run --locked -p noon-native --example first_lesson
```

Run from the checkout root after [setting up native Rust](installation.html#native-rust).
The window shows a title, an equation, two steps to the right, and a final caption.
See [Rust library details](native-rust.html) for using the host runner in your application.

## Export the unchanged constructor

```sh
cargo run -p noon-export --example first_lesson -- lesson.mp4
cargo run -p noon-export --example first_lesson -- --png lesson-images
```

These commands run the same finite lesson through the native export host. An
installed FFmpeg is needed for MP4, and rendering needs a supported native GPU
backend. See [exporting visuals](export.html) for restrictions and output policy.

## Rust in a browser

Rust source compiled to WASM uses the same semantic, runtime, and renderer
responsibilities. Browser integration supplies the canvas and event loop; Python
is optional, not a mandatory bridge between the Rust layers. Follow
[browser integration](web-runtime.html) for the existing direct Rust/WASM examples.
Source changes require a rebuild rather than entering Rust into the Python editor.

## API and asynchronous authoring

The [Rust API guide](rust-api.html) links tasks to the relevant types and methods.
The generated [Rust API](rust/noon/index.html) contains compiler-produced
signatures and trait relationships. The [implementation reference](reference.html#authoring)
also explains `Scene::script`, async completion boundaries, ordinary callbacks,
and the timing difference between Rust animation builders and Python `.animate`.
Both interfaces reach the same shared engine; choose according to the host and
control flow you need.
