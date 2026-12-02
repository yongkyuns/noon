# Rust API guide

Find the Rust type or method that authors, plays, or exports a scene. The
[`noon` crate](rust/noon/index.html) owns scene authoring and execution. The
native viewer and file exporter supply the host. Start with the [Rust
walkthrough](rust.html) for a complete constructor you can run in both.

## Choose how to author the scene

- **Synchronous lesson.** Write an ordinary function accepting
  [`&BlockingScene`](rust/noon/struct.BlockingScene.html). `play` and `wait`
  resume your code after the engine admits completion. The host services
  rendering and input while each call waits.
- **Async lesson.** Use [`Scene::script`](rust/noon/struct.Scene.html#method.script)
  with [`ScriptScene`](rust/noon/struct.ScriptScene.html). Await each `play`
  or `wait` before the next authoring step.
- **Explicit timeline or host integration.** Build a [`Scene`](rust/noon/struct.Scene.html)
  and declare timed edits on its authored cursor. Use
  [`Scene::into_execution`](rust/noon/struct.Scene.html#method.into_execution)
  when the host needs to control execution separately from the authoring calls.

## Create and arrange scene objects

Scene constructors return typed [`Mobject`](rust/noon/struct.Mobject.html)
or [`MobjectFamily`](rust/noon/struct.MobjectFamily.html) handles. Mount
detached objects and families before displaying them. Use the scene's
membership and layout methods to preserve identities and apply durable edits.
For an explicit scene, see
[`Scene::family`](rust/noon/struct.Scene.html#method.family),
[`Scene::edit_membership`](rust/noon/struct.Scene.html#method.edit_membership),
and [`FamilyArrangeOptions`](rust/noon/struct.FamilyArrangeOptions.html).

Query [`Scene::authored`](rust/noon/struct.Scene.html#method.authored) for a
base value and [`Scene::effective`](rust/noon/struct.Scene.html#method.effective)
for an observation from the current publication. The scene needs an execution
before it can provide the latter.

## Animate and build visual content

- **Timing and movement.** Pass [`Create`](rust/noon/struct.Create.html),
  an [`Animate`](rust/noon/struct.Animate.html) request, or parallel requests
  to `play`. In `play_with`, set [`AnimationOptions`](rust/noon/struct.AnimationOptions.html)
  for duration and [`RateFunction`](rust/noon/enum.RateFunction.html) for easing.
  A completed call observes the engine's logical boundary.
- **Text and images.** See [`Text`](rust/noon/struct.Text.html),
  [`MathTypst`](rust/noon/struct.MathTypst.html), and
  [`Scene::image`](rust/noon/struct.Scene.html#method.image). Availability
  follows the text provider and image features enabled in the build.
- **Plots and numeric displays.** See [`Scene::axes`](rust/noon/struct.Scene.html#method.axes),
  [`Scene::function_plot`](rust/noon/struct.Scene.html#method.function_plot),
  [`ValueTracker`](rust/noon/struct.ValueTracker.html), and
  [`Table`](rust/noon/struct.Table.html). Plot coordinates use the axis mapping
  before geometry is placed in the scene.
- **Effects, camera, and interaction.** See the [`effects` module](rust/noon/effects/index.html),
  [`Scene::camera_3d`](rust/noon/struct.Scene.html#method.camera_3d), and
  [`Scene::on_click_indicate`](rust/noon/struct.Scene.html#method.on_click_indicate).
  Use scene input signals for declarative bindings and
  [host integration](rust/noon/integration/index.html) for input delivery.

## Run a viewer or export frames

Open a window with [`noon_native::run_scene`](rust/noon_native/fn.run_scene.html)
for ordinary source or [`run_live_program`](rust/noon_native/fn.run_live_program.html)
for a continuation. Configure the window through
[`NativeViewportConfig`](rust/noon_native/struct.NativeViewportConfig.html).
For direct Rust/WASM, follow [browser integration](web-runtime.html).

Use [`noon_export::output::export_blocking_scene`](rust/noon_export/output/fn.export_blocking_scene.html)
with [`CaptureOptions`](rust/noon_export/struct.CaptureOptions.html) and
[`OutputOptions`](rust/noon_export/output/struct.OutputOptions.html). See
[exporting visuals](export.html) for prerequisites and finite timeline support.

## Look up an exact signature

Use the generated item indexes for [`noon`](rust/noon/all.html),
[`noon_native`](rust/noon_native/all.html), and [`noon_export`](rust/noon_export/all.html).
On a type page, inspect **Methods**, **Trait Implementations**, and the source
link for the contract in this revision. The site generates the default native
Cargo profile. To inspect an optional feature set locally, run `cargo doc`
from the checkout root with the same package, target, and feature flags as
your build. [Rust library details](native-rust.html) explains the host and
integration boundaries.
