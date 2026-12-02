# Noon Sketch

Draw a rectangle on a Noon canvas and see the Python scene update as you move or recolor it. Run the native prototype from the repository root.

```sh
cargo run --manifest-path tools/noon-egui/Cargo.toml
```

- Drag to draw a rectangle. Choose **Sketch new shapes** for hand-drawn strokes.
- In **Select** mode, click a rectangle or drag to move it. Use the palette to change its fill.
- **Copy** copies the Python scene. **Save .py** creates a new file at the path shown, relative to the working directory unless you specify an absolute path.

The editor updates Noon’s Rust scene directly and uses Noon’s GPU renderer and object picking. The Python panel reads the same scene state. This prototype covers 2D rectangles and exports a static Python scene for use in the Playground or the existing export CLI.
