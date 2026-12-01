"""Move one row highlight through the reads and writes of a prefix sum."""
from noon import BLUE, Code, Scene, Transform


class PrefixSumFocus(Scene):
    def construct(self):
        code = Code(
            code_string="total = 0\n\nfor x in values:\n    total += x\n    yield total",
            language="python",
            formatter_style="monokai",
            background="window",
            paragraph_config={"font": "DejaVu Sans Mono", "font_size": 36},
        )
        focus = code.highlight_lines(0, color=BLUE, fill_opacity=0.25)
        self.add(code)
        self.wait(0.7)
        for start, stop in [(2, 4), (4, 5)]:
            target = code.get_highlighted_lines(start, stop, color=BLUE, fill_opacity=0.25)
            self.play(Transform(focus, target), run_time=0.65)
            self.wait(0.6)
