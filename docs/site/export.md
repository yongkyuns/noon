# Exporting visuals

Save a still image, a sequence of frames, or an MP4. Start with the same
two-second lesson used in the walkthroughs. It has a fixed timeline and runs
without input, so you can check the output against what you saw in the viewer.

## Rust: PNG frames or MP4

From the checkout root, run the paired Rust lesson through the export host.
Use a supported graphics driver for either command. MP4 also requires FFmpeg
with the `libx264` encoder.

```sh
cargo run --locked -p noon-export --example first_lesson -- lesson.mp4
cargo run --locked -p noon-export --example first_lesson -- --png lesson-images
```

Open `lesson.mp4` to watch both steps, or inspect the numbered PNGs in
`lesson-images`. The renderer runs without a native window. See
[native export details](export-details.html#video-and-png-output) for dimensions
and frame sampling.

## Installed native Python

With the matching [native wheel](native-python.html#release-status) installed,
run these commands from the checkout root. A snapshot needs native GPU
rendering. The MP4 also needs FFmpeg with `libx264`.

```sh
noon web/python/examples/first_lesson.py \
  --snapshot lesson.png --time 1.75
noon web/python/examples/first_lesson.py \
  --mp4 lesson.mp4 --fps 30000/1001 \
  --width 1280 --height 720
```

The still at 1.75 seconds shows the shapes after both steps and the final
caption. If you [built the extension locally](installation.html#native-python),
replace `noon` with `PYTHONPATH=build/python python3 -m noon_native`.
See [native Python output options](native-python.html#output-controls) for
the supported export profiles.

## Browser Python capture

Use the [browser capture command](web-runtime.html#background-audio-and-scene-navigation)
to export a supported Python scene through the browser runtime, including
the soundtrack in the linked example. It runs locally from the checkout with
the built browser package, Playwright Chromium, Rust, and FFmpeg.

## Verify an export

Play the MP4 or open the PNGs. Check the dimensions, timing, and last frame.
If the lesson exports and your own scene fails, check whether it depends on
live callbacks, input, or an audio feature outside the export profile.
See [MP4 troubleshooting](troubleshooting.html#mp4-creation-fails).
