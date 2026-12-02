# Your first animation

Make a blue circle turn green and move farther upward. You can do both in the
browser by editing the scene's Python source.

## Browser

The live scene starts automatically with a mouse or trackpad. If you see
**Play scene**, tap it. The first load needs a network connection to download
Noon's WebAssembly engine and the Python runtime. Wait for the circle and square,
then watch them move and return.

<!-- noon:demo showcase-first-scene -->

Use **View / Code** to switch between the animation and its Python source.
Edits run automatically after you pause typing. For manual runs and the full
timeline, [open the same scene in the playground](../../playground.html?catalog=showcase&example=showcase-first-scene).

## 1. Change a color

Switch to **Code**. Find the line that creates the circle:

```python
circle = Circle(radius=0.75, color=BLUE).set_fill(BLUE, opacity=0.8)
```

Change both occurrences of `BLUE` to `GREEN`, then switch back to **View**.
Once the revised scene starts, the circle has a green outline and fill. The
square stays pink.

## 2. Change the motion

In **Code**, find `circle.animate.shift(0.7 * UP)`. Change `0.7` to `1.2`. Change
`0.7` to `1.2` in the later `DOWN` shift too. In **View**, the circle now rises
farther and returns to the original position.

Try changing `run_time=1.6` on the upward move to `3.2`. The circle travels the
same distance in twice the authored time. The square turns more slowly too,
because both animations are in that `play` call.

## 3. Understand the structure

The core pattern is small. The live example adds captions and a few more steps:

```python
from noon import *

class Demo(Scene):
    def construct(self):
        circle = Circle(color=BLUE)
        square = Square(color=PINK)
        square.next_to(circle, RIGHT)

        self.play(Create(circle), Create(square))
        self.play(circle.animate.shift(UP), run_time=2)
        self.wait(1)
```

`construct` describes what the scene should do. `Circle` and `Square` create
objects, and `next_to` arranges them. `Create` introduces the objects.
`.animate` describes a change, and `wait` holds the current view.

Two animations inside one `play` call run together. Separate `play` calls happen
in sequence. These ideas are enough to begin; the [authoring guide](guide.html)
goes into scene membership, families, coordinates, and animation composition.

## When an edit does not work

Open **Code** to read the error and correct the draft. Use Undo in the editor
to reverse an accidental change. If the unchanged scene will not start, see
[troubleshooting](troubleshooting.html#the-preview-is-blank).

## Continue from here

Follow the [Python walkthrough](python.html) to move a group of shapes in
two timed steps, or try the same lesson in the [Rust walkthrough](rust.html).
The [scene authoring guide](guide.html) explains the concepts used in both.
