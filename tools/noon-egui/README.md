# Noon Sketch

How do you start a diagram? Drag on the canvas to draw a rectangle. The editor selects it when you release so you can move it immediately.

## Run locally

```sh
cargo run --locked --manifest-path tools/noon-egui/Cargo.toml
```

In a WebGPU browser, build the same Rust editor with the matching `wasm-bindgen` CLI.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
cargo build --locked --release --manifest-path tools/noon-egui/Cargo.toml --target wasm32-unknown-unknown --lib
wasm-bindgen tools/noon-egui/target/wasm32-unknown-unknown/release/noon_egui_prototype.wasm \
  --target web --out-dir tools/noon-egui/web/pkg
python3 -m http.server --bind 127.0.0.1 --directory tools/noon-egui/web 8080
```

Open [Noon Sketch](http://127.0.0.1:8080) in a WebGPU browser.

To create equations or open drawings that contain Typst, add `--features equations` to the native `cargo run` or browser `cargo build` command. This build includes Noon's shared Typst compiler.

## Package the app

Use Python 3.9 or later and the repository's pinned Rust toolchain.

- On macOS, run `python3 tools/noon-egui/package.py macos /tmp/noon-sketch-mac`. Open `Noon Sketch.app` in that folder. This is an ad-hoc-signed bundle for local use on the build Mac's architecture.
- For web, install the wasm32 target and matching `wasm-bindgen` as shown above, then run `python3 tools/noon-egui/package.py web /tmp/noon-sketch-web`. Serve that directory over HTTPS or on localhost and open `index.html`.

Pass `--equations` to either command to include the Typst compiler. Use a new destination each time. Both packages run the editor without a Python interpreter.

## Try an editable example

Open **Drawing files → Signal handoff** to play a connected diagram. The two waveforms reveal in sequence, the output card lifts with its waveform and label, and the arrow stays attached. The last reveal draws a freehand callout. Return to Layout to revise the drawing or export its Python from **Source**.

In an equations build, open **Drawing files → Rise over run**. Preview the lesson to watch a point travel along the line. The marked run of 2 and rise of 4 explain the slope.

Return to Layout, select the purple point at the lower end of the line, then open Timeline and shorten the Move to 1.4 seconds. In **Scene**, select **Slope calculation** and use **Edit equation** to enter `m = frac(5 - 1, 2 - 0) = 2`. Replay to see the point arrive earlier and the revised equation reveal at its original time. Save the drawing or export its Python from **Source**.

## Draw and inspect

- **R** draws a rectangle, **C** draws a circle, and **L** draws a line. Open **More shapes** beside Circle for ellipse, triangle, and diamond. Drag on the canvas to size a shape or press **Enter** with the drawing tool active to place it at the center. Use the arrow keys to move the selected object. **V** selects and moves shapes. **H**, middle drag, or Space+drag pans the view. Scroll or pinch over the canvas to zoom. **Fit frame** returns to the authored output frame.
- **Escape** cancels the active gesture. **Delete** removes the selected object. Use the undo and redo icons, **Ctrl+Z** and **Ctrl+Shift+Z** on Windows/Linux, or **⌘Z** and **⌘⇧Z** on macOS to reverse drawing edits.
- Select a top-level shape and use the copy icon or **Shift+D** to duplicate it at the same position. Drag the copy or tap the arrow keys to place it. Each nudge moves the selection by 0.1 scene units.
- To group adjacent objects in scene order, select the first object and use **Select objects to group**. Click or tap the other objects on the canvas and confirm with the group icon. **Escape** cancels the selection.
- Press **T** or select the Text icon, click where the label belongs, and type. **Enter** adds a line. Finish any IME composition, then use the check icon or **Ctrl+Enter** (**⌘Enter** on macOS) to apply. Click an existing label to select it and use the arrow keys to move it. Double-click it or click it with the Text tool to edit.
- In the equations build, choose **Math equation** in a new label to enter Typst math, such as `frac(x, 2)`. Double-click a saved equation to edit its expression. Sketch preserves the expression in the drawing and includes it in generated Noon Python.
- Press **P** or choose **Freehand** in the toolbar, then drag to draw a stroke. Release to smooth and save the curve as a Noon path. Use **Escape** to cancel while drawing. Click a saved stroke and use the arrow keys to move it. Choose **Edit path points** to drag its anchors individually. Release to apply each move and use the check icon to finish.
- Choose **More shapes → Attached arrow** or press **A**, then drag from one shape to another. With the canvas focused, use the arrow keys to move the cursor and press **Enter** on each shape. **Escape** cancels placement. The arrow follows both shapes, including during preview. Select the arrow and choose **Edit connector anchors** to move its attachment points. In older connected examples, you can also select either connected object to edit the anchors. Drag either anchor to a new attachment position. Use the check icon to finish. The connection follows its objects when you move or animate them.
- While editing points or connector anchors, use **[** or **]** to select a handle. The arrow keys preview a move. Press **Enter** to apply it as one undoable edit or **Escape** to discard it.
- **View** opens Scene, Properties, Source, and Timeline. Narrow windows show one panel at a time and restore the desktop arrangement when widened. Preview hides editing panels until you return to layout. **Focus canvas** hides the panels.
- With a row focused in **Scene**, use **Up** and **Down** to select adjacent objects or **Home** and **End** to jump to the first or last object. Use the pencil to name the selected object. Press **Enter** or use the check icon to apply. An empty name restores the default label. The arrow icons change the object's position in scene order.
- **Properties** offers fill colors and sets whether new shapes use a hand-drawn outline.
- **Source** shows syntax-highlighted Python generated from the committed scene. Select text for an excerpt or use **Copy Python** to copy the whole file at any scroll position. You can also save it on desktop or download it in the browser.
- Use the folder menu or press **Ctrl/⌘+O** to open a `.noon` drawing and **Ctrl/⌘+S** to save. On desktop, the first save asks where to write. Subsequent saves update that file unless it has changed on disk. Press **Ctrl/⌘+Shift+S** to save to a new path. In the browser, saving requests a download and keeps the tab’s recovery copy. Sketch asks before replacing a drawing with unsaved edits.
- Use **Export frame PNG** on desktop or **Download frame PNG** in the browser to save a 1280 × 720 still. Export from Layout or pause Preview at the frame you want. The PNG uses the authored camera on an opaque black background.
- After a short pause, Sketch keeps a recovery copy of unsaved edits. Reopen the desktop app or reload the same browser tab to restore it. To keep a separate file, use the folder menu. If Sketch cannot restore the copy, it keeps the original and pauses automatic recovery. Use **Drawing files → Recovery copy…** to save or discard it.
- If the browser loses its graphics device, choose **Retry graphics**. Sketch restores Layout with the same drawing and Undo history. If Sketch reports a recovery-copy error, save the drawing after graphics restarts. The desktop app tries to reopen its window automatically. If the renderer stops before the window can reopen, Sketch checkpoints the draft and asks you to reopen the app. Choose **Restore drawing** after reopening, or use **Save drawing…** if Sketch could not update the recovery copy.
- Select a shape and open **Animate** to reveal it or place a Move destination on the canvas. Click to place the destination, or move it with the arrow keys and press **Enter** to apply. **Escape** cancels placement. **Preview drawing** opens Play, Pause, and scrub controls for the whole drawing. **Return to layout** resumes editing. Open **Timeline** to see the selected object's actions in start-time order. Select a bar to adjust its start time, duration, easing, or Move destination. The trash icon removes that action and Undo restores it.
- With a Timeline action focused, use **Up** and **Down** to select adjacent actions or **Home** and **End** to jump to the first or last action. **Delete** or **Backspace** removes the focused action.
- In Preview, tap **Space** with the canvas or playhead focused to play or pause. Hold **Space** and drag the canvas to pan.

Generated Python supports actions that start together and actions that play one after the other. The `.noon` drawing preserves the shared engine's supported preview tracks, including staggered overlaps.

The shared Rust engine handles picking, edits, preview, rendering, and Python generation. Edit the drawing on the canvas or copy the generated code into a Python scene of your own.

The toolbar uses a local subset of [Google Material Symbols Rounded](https://github.com/google/material-design-icons/tree/10ecc14790612ca8fd164e3f4ffe9c16fc50d5b7/variablefont) under the [Apache 2.0 license](assets/material-symbols-LICENSE.txt). Each drawing tool shows its shortcut. Hover for the control name. Use **Tab** or **Shift+Tab** to move among controls, and **Enter** or **Space** to activate the focused one. **Escape** closes the View menu.

Source uses [Google Sans Code](https://github.com/google/fonts/tree/9e108e1439daa51f8dddeb8834e9617816b50c01/ofl/googlesanscode) under the [SIL Open Font License](assets/GoogleSansCode-OFL.txt). [Syntect](https://github.com/trishume/syntect) highlights it with the [Sublime Text Python grammar](https://github.com/sublimehq/Packages/tree/fa6b8629c95041bf262d4c1dab95c456a0530122/Python).

To regenerate `assets/python.packdump`, load `Python.sublime-syntax`, `Regular Expressions (Python).sublime-syntax`, `RegExp.sublime-syntax`, and `SQL.sublime-syntax` from that revision with Syntect 5.3’s `SyntaxSetBuilder::add_from_folder(folder, true)`. Check `find_unlinked_contexts()` on the resulting set, then save it with `syntect::dumps::dump_to_file`.

## Check browser interactions

After building the browser package, run the WebGPU smoke test from the repository root. It exercises touch cancellation, canvas navigation, floating panels, resize, keyboard access, and saving and reopening a drawing through the real editor.

```sh
npm install --no-save --ignore-scripts --package-lock=false playwright@1.62.1 pngjs@7.0.0
npx playwright install chromium
node tools/noon-egui/tests/web-smoke.mjs
```

Set `NOON_SKETCH_WEB_ROOT` to test a staged web package. Set `NOON_SKETCH_EQUATIONS=1` when that package includes the equation compiler to exercise equation creation, editing, and export.

Run `npx playwright install webkit` and set `NOON_SKETCH_BROWSER=webkit` for the portable smoke tests. Touch injection, accessibility-tree inspection, and IME composition use Chromium's DevTools protocol.
