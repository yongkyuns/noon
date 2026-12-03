# Choose your setup

Choose where you want to run your first scene. The browser tutorial opens
immediately. Use a checkout for a native window, Rust authoring, or export.

- **[Try Python in the browser](getting-started.html)** with WebGPU or WebGL2
  and a connection for the first load.
- **[Run Python locally](#native-python)** with CPython 3.11+ and the pinned
  Rust toolchain. A native window needs a graphics driver.
- **[Author scenes in Rust](#native-rust)** with the pinned Rust toolchain
  and a graphics driver.
- **[Develop the browser host](#local-web-development)** with the repository's
  WASM build tools and a local HTTP server.

> **Use this project's source or release artifacts.** See the
> [release-candidate page](reference.html#initial-release-candidates) for wheel
> and archive formats before installing a package named `noon` from a registry.

## Get a source checkout

The commands below use a POSIX shell. Platform-specific build dependencies and
Windows shell instructions are documented in the linked host references.

```sh
git clone https://github.com/yongkyuns/noon.git
cd noon
```

The repository's `rust-toolchain.toml` selects the Rust toolchain. Run commands
from the checkout root so that paths and toolchain selection resolve correctly.

## Native Python

Build the extension and run the checked-in lesson:

```sh
python3 scripts/build-native-python.py --profile dev
PYTHONPATH=build/python python3 -m noon_native web/python/examples/first_lesson.py
```

Look for an equation above a square and a circle that move right together.
The native viewer runs CPython with the Rust engine. See [native Python details](native-python.html)
for interpreter/platform requirements, wheel candidates, headless modes and
unsupported combinations. Then continue with the [Python walkthrough](python.html).

## Native Rust

Run the same paired lesson through the Rust host:

```sh
cargo run --locked -p noon-native --example first_lesson
```

The native window shows the same shapes and motion using Rust alone.
The [Rust walkthrough](rust.html) explains its complete source and synchronous
control flow. [Rust library details](native-rust.html) covers application setup.

## Local web development

Build the existing browser package, then serve it over HTTP:

```sh
bash scripts/build-web-demo.sh
python3 -m http.server --directory web 8080
```

Open `http://localhost:8080`. This is the development playground. The project
website and documentation are staged separately. Follow [browser integration](web-runtime.html)
for the repository's tool prerequisites and direct Rust/WASM examples.

Rust source compiles to WASM; changes require a rebuild. The Python editor does
not interpret Rust. A browser target also does not make Python a mandatory part
of the Rust engine.

## Check before adding complexity

Run the unchanged first lesson before adding effects, assets, callbacks or custom
source. A loaded editor alone does not establish successful rendering. Confirm
that you can see the expected animation, then make a small edit.

If that fails, keep the diagnostic and source revision and use
[troubleshooting](troubleshooting.html). For video output, read
[exporting visuals](export.html) before installing additional tools.
