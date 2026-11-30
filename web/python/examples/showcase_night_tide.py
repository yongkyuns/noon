"""Night Tide, an original six-second loop with two animated vector mattes."""

from math import cos, sin

from noon import *


TURN = 6.283185307179586


def moon_x(angle):
    return 1.40 * cos(angle - 1.65)


def moon_y(angle):
    return -0.33 + 0.67 * sin(angle - 1.65)


def wave(period, height, amplitude, depth, color, phase=0):
    """Repeat a cubic wave beyond either edge of the window."""
    samples = 8
    step = period / samples
    left = -7.875
    count = round(10.5 / step)
    phase += TURN * left / period

    def sample(i, offset):
        angle = TURN * (i % samples) / samples + phase
        x = left + i * step
        y = height + amplitude * sin(angle) - offset
        tangent = amplitude * cos(angle) * TURN / period
        return x, y, tangent

    path = VMobject(fill_color=color, fill_opacity=1, stroke_width=0)
    start_x, start_y, _ = sample(0, 0)
    path.start_new_path((start_x, start_y, 0))
    for indices, offset, delta in ((range(count), 0, 1), (range(count, 0, -1), depth, -1)):
        if delta < 0:
            x, y, _ = sample(count, depth)
            path.add_line_to((x, y, 0))
        for i in indices:
            x0, y0, slope0 = sample(i, offset)
            x1, y1, slope1 = sample(i + delta, offset)
            handle = (x1 - x0) / 3
            path.add_cubic_bezier_curve_to(
                (x0 + handle, y0 + handle * slope0, 0),
                (x1 - handle, y1 - handle * slope1, 0),
                (x1, y1, 0),
            )
    return path.close_path()


class NightTide(Scene):
    def construct(self):
        paper = Rectangle(width=16, height=8, stroke_width=0, fill_opacity=1)
        paper.set_fill(RadialGradient([(0, Color(0.97, 0.94, 0.87)), (1, Color(0.84, 0.79, 0.70))],
                                     center=(0.5, 0.5), radii=(0.62, 0.96)))
        sky = Circle(radius=2.57, stroke_width=0, fill_opacity=1)
        sky.set_fill(LinearGradient([(0, Color(0.075, 0.094, 0.19)), (0.5, Color(0.145, 0.157, 0.314)), (1, Color(0.21, 0.22, 0.39))],
                                     start=(0.5, 0), end=(0.5, 1)))
        orbit = Circle(radius=2.83, color=color_from_hex("#544240"),
                       stroke_width=1.7, stroke_opacity=0.38)
        marker = Circle(radius=0.073, color=color_from_hex("#DE4D30"),
                        stroke_width=0, fill_opacity=1)
        moon_rim = Circle(radius=0.79, color=color_from_hex("#FFD69E"),
                          stroke_width=1.8, stroke_opacity=0.47)

        swell_period = 5.25
        drift_period = swell_period / 2
        deep = wave(drift_period, -0.33, 0.29, 3, color_from_hex("#3D6996"), 2.27)
        aqua = wave(drift_period, -0.84, 0.29, 0.50, color_from_hex("#59BAB2"), 2.27)
        coral = wave(swell_period, 0.49, 0.49, 0.86, color_from_hex("#F97A42"))
        gold = wave(swell_period, 0.49, 0.49, 0.21, color_from_hex("#FFBD66"))
        waves = VGroup(deep, aqua, coral, gold)
        window = VGroup(waves)

        moon_rim.move_to((moon_x(0), moon_y(0), 0))
        self.add(paper, orbit, sky, window, moon_rim, marker)
        phase = self.value_tracker(0)
        self.bind_sampled(marker, phase, "position", [
            (i / 72, 2.83 * cos(TURN * (i % 72) / 72 + 2.25),
             2.83 * sin(TURN * (i % 72) / 72 + 2.25))
            for i in range(73)
        ])
        window.add_effect(CircleMask(2.57), name="window", scope="composed")
        hole = CircleMask(0.79, center=(moon_x(0), moon_y(0)), inverted=True)
        waves.add_effect(hole, name="eclipse", scope="composed")
        center = hole.parameter("center")

        # Ordinary retained tracks move the mask, its rim and the printed orbit
        # together. The wave paths stay editable and only their pose changes.
        for i in range(1, 13):
            angle = TURN * i / 12
            self.play(
                waves.animate.shift((swell_period / 12, 0, 0)).set_effect(
                    "eclipse", parameters={center: (moon_x(angle), moon_y(angle))}),
                moon_rim.animate.move_to((moon_x(angle), moon_y(angle), 0)),
                phase.animate.set_value(i / 12),
                run_time=0.5,
                rate_func=linear,
            )
