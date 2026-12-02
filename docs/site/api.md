# API reference

Find the API for the next operation in your scene. The Python and Rust guides map
common tasks to the relevant types and methods. The generated references show
signatures, defaults, and source for this version of Noon.

## Choose a reference

| You are writing | API guide | Full index |
| --- | --- | --- |
| Python, in a browser or natively | [Python API guide](python-api.html) | [Python symbols](#python) |
| Rust | [Rust API guide](rust-api.html) | [Rust types, traits, and functions](rust/noon/all.html) |
| A native viewer | [Rust hosts](rust-api.html#run-a-viewer-or-export-frames) | [Native host API](rust/noon_native/index.html) |
| A native export tool | [Exporting visuals](export.html) | [Export host API](rust/noon_export/index.html) |

## Common starting points

[Scene](python-Scene.html) · [Mobject](python-Mobject.html) ·
[Circle](python-Circle.html) · [Square](python-Square.html) ·
[VGroup](python-VGroup.html) · [Text](python-Text.html) ·
[Create](python-Create.html) · [Transform](python-Transform.html)

## Rust

[Open generated Rustdoc](rust/noon/index.html) for public signatures, traits,
types and docstrings in this checkout's default feature profile. Each generated
page has a link back to this documentation. Host-specific setup is covered in
[the implementation reference](reference.html), not inferred from a symbol name.

## Python

Use **Find a symbol** below for classes, functions, constants, or source
modules. To look up playback, open [`Scene`](python-Scene.html) and select
`Scene.play` in **On this page**. Callable entries show the signature,
defaults, and a link to the declaration.

<!-- noon:python-index -->

## Coverage and host support

The index reads `noon.__all__` and its local declarations without importing the
runtime. It links public base classes and shows methods inherited from local
implementation bases. The coverage report lists unresolved exports. Methods
attached only at runtime and external base classes are outside the static index.

For behavior and restrictions, start with [scene authoring](guide.html),
[playback](playback.html), or the [host references](reference.html).
