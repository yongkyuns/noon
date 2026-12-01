"""Insert a guard and remove a debug print inside one reserved Code panel."""
from noon import Code, FadeOut, Scene, Text, Write


BEFORE = "for item in items:\n    print(item)\n    seen += 1"
GUARD = "    if item is None: continue"
EXPANDED = "for item in items:\n" + GUARD + "\n    print(item)\n    seen += 1"


class AddMissingItemGuard(Scene):
    def construct(self):
        title = Text("Skip missing items", font_size=40).move_to((0, 2.3, 0))
        code = Code(
            code_string=BEFORE,
            reserved_source=EXPANDED,
            line_capacity=4,
            language="python",
            formatter_style="monokai",
            background="window",
            paragraph_config={"font_size": 34},
        )
        debug, counter = code.code_lines[1], code.code_lines[2]
        self.add(title, code)
        self.wait(0.6)

        debug_start, counter_start = debug.get_center(), counter.get_center()
        _, added = code.splice_lines(1, 1, [GUARD])
        debug_end, counter_end = debug.get_center(), counter.get_center()
        debug.move_to(debug_start)
        counter.move_to(counter_start)
        added[0].set_opacity(0)
        self.play(debug.animate.move_to(debug_end), counter.animate.move_to(counter_end),
                  run_time=0.35)
        added[0].set_opacity(1)
        self.play(Write(added[0]), run_time=0.4)
        self.wait(0.4)

        removed, _ = code.splice_lines(2, 3, [])
        counter_destination = counter.get_center()
        counter.move_to(counter_end)
        self.add(removed[0])
        self.play(FadeOut(removed[0]), run_time=0.3)
        self.play(counter.animate.move_to(counter_destination), run_time=0.3)
        self.wait(0.6)
