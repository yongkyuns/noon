"""Fix a running total by editing one reserved line in an ordinary Code block."""
from noon import BLUE, Code, FadeOut, Scene, Text, Write


BEFORE = "total = 0\n\nfor x in values:\n    total = x\n    yield total"
REPLACEMENT = "    total = total + x"
AFTER = BEFORE.replace("    total = x", REPLACEMENT)


class FixTheRunningTotal(Scene):
    def construct(self):
        title = Text("Keep the previous total", font_size=36).move_to((0, 2.55, 0))
        code = Code(
            code_string=BEFORE,
            reserved_source=AFTER,
            language="python",
            formatter_style="monokai",
            background="window",
            paragraph_config={"font_size": 36},
        )
        code.highlight_lines(3, color=BLUE, fill_opacity=0.22)
        self.add(title, code)
        self.wait(0.75)

        previous, current = code.replace_line(3, REPLACEMENT)
        self.add(previous)
        self.play(FadeOut(previous), Write(current), run_time=0.85)
        self.wait(0.8)
