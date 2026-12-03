# Playback and interaction

Pause, seek, or restart a scene from the full playground. The controls show
which parts are ready to replay. Availability depends on how the scene is authored.

## Run, replay, and restart

**Run** executes the source again. **Restart** returns to the beginning using
prepared history when replay is available. You can seek into prepared history
on the first run as soon as it becomes available. For example, `0.00 / 4.00+ s`
means the timeline is ready through four seconds and the total duration is
still unknown.

Some callback-dependent or input-driven scenes do not retain seekable history.
If the controls stay disabled, check the playground status and
[troubleshooting](troubleshooting.html#seek-restart-or-export-is-unavailable).

## Lesson sections

Use `self.next_section("Name")` between ordinary Python `play` and `wait` calls
to label the current authored time. Completed replayable lessons can display
section markers and previous/next controls. These markers are navigation cues,
not interpolation keyframes.

## Keyboard controls

Focus the playback panel to use **Space** for play or pause, **Left/Right** to
seek five seconds, **Page Up/Page Down** to navigate lesson sections, and
**Home** to restart. Buttons, sliders, and the source editor keep their own
keyboard behavior. See [all playground shortcuts](web-runtime.html#lesson-key-points).

In an embedded **View**, focus the scene and use **Space** to pause or play,
**Home** to restart, and the arrow keys to seek when the scene supports playback.

## Click and camera controls

In the playground, click a drawable to briefly indicate it while the scene is
playing or paused. A drawable in one mounted group can pulse with that group.
In a 3D scene, drag to orbit, Shift-drag to pan, and scroll to zoom. Double-click
to ease back to the scripted camera. These camera changes stay in the viewer.
Scenes with [authored input actions](reference.html#source-declared-click-indication)
can attach their own behavior to a click.

## Documentation preview lifecycle

Embedded scenes start automatically with a mouse or trackpad. On touch devices,
tap **Play scene** to start a preview. Up to two touch previews can run together.
Close one to start another.

**Code** opens the Python editor. A pause in typing runs the revised source.
Switching between **View** and **Code** keeps your draft and playback position.
Open the full playground to see the timeline and playback toolbar.

## Audio and live input

Browser audio requires an appropriate user gesture. Preparation should not
produce sound; picture and audio share the engine's authored time. Supported
finite audio declarations, callback restrictions and export combinations are
listed in [browser integration](web-runtime.html#background-audio-and-scene-navigation).
Native Python does not automatically inherit every browser audio capability.
