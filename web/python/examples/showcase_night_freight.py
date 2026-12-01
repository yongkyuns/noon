"""Night Freight, an original motion study for Noon's playback and export shutters."""

from noon import *


class NightFreight(MovingCameraScene):
    def construct(self):
        self.set_motion_blur(strength=1.0)
        navy = color_from_hex("#101C2A")
        slate = color_from_hex("#2F4656")
        ice = color_from_hex("#8CE0CA")
        copper = color_from_hex("#F4A46E")
        cream = color_from_hex("#FFDFC3")

        def tile(width, height, fill, x=0, y=0):
            return Rectangle(width=width, height=height, stroke_width=0,
                             fill_opacity=1, fill_color=fill).move_to((x, y, 0))

        sky = tile(60, 10, navy, 7, 0)
        sky.set_fill(LinearGradient(
            [(0, Color(0.063, 0.110, 0.165)), (0.65, Color(0.110, 0.188, 0.239)),
             (1, Color(0.051, 0.090, 0.129))], start=(0, 0), end=(0, 1)), opacity=1)
        self.add(sky, tile(60, 2.2, navy, 7, -2.25))
        self.add(tile(60, 0.025, slate, 7, 1.50), tile(60, 0.025, slate, 7, -1.47))
        self.add(tile(60, 0.045, ice, 7, -1.80), tile(60, 0.025, slate, 7, -2.00))

        # Alternating sleepers and distant lamps make camera motion visible.
        for i in range(-8, 19):
            x = i * 1.6
            self.add(tile(0.055, 2.45, slate, x, -0.08),
                     tile(0.48, 0.055, slate, x + 0.22, -2.12))
            if i % 2 == 0:
                self.add(tile(0.65, 0.045, ice, x + 0.40, 1.22),
                         tile(0.13, 0.045, copper, x + 1.05, 1.22))

        wordmark = Text("NIGHT FREIGHT", font="Libertinus Serif", font_size=50, color=cream)
        wordmark.move_to((-3.40, 2.53, 0))
        self.add(wordmark)
        for x, name in ((5.0, "WEST SIGNAL"), (10.4, "EAST SIGNAL"), (18.8, "LINE CLEAR")):
            label = Text(name, font="Arimo", font_size=21, color=ice).move_to((x, 2.21, 0))
            self.add(label, tile(2.0, 0.025, slate, x, 1.92))

        hull = RoundedRectangle(width=3.8, height=0.97, corner_radius=0.25,
                                stroke_width=0, fill_opacity=1, fill_color=copper)
        hull.set_fill(LinearGradient(
            [(0, Color(0.996, 0.792, 0.569)), (0.58, Color(0.957, 0.643, 0.431)),
             (1, Color(0.655, 0.306, 0.216))],
            start=(0, 0), end=(0, 1)), opacity=1)
        carriage = VGroup(
            tile(3.26, 0.12, slate, -0.03, -0.55), hull,
            tile(2.76, 0.28, navy, -0.13, 0.11),
            tile(1.40, 0.035, ice, -0.75, -0.18),
            tile(0.16, 0.09, cream, 1.75, -0.10),
        )
        for x in (-1.07, -0.45, 0.17, 0.79):
            carriage.add(tile(0.045, 0.28, copper, x, 0.11))
        carriage.move_to((-4.5, -0.67, 0))
        self.add(carriage)

        # Foreground pylons occlude the train during its exposure.
        for x in (-6.7, -0.55, 5.65, 11.85, 18.05):
            self.add(tile(0.16, 3.55, navy, x, -0.32),
                     tile(0.032, 3.55, slate, x - 0.096, -0.32),
                     tile(0.11, 0.16, copper, x, 0.98))

        self.next_section("Night Freight")
        self.wait(0.75)
        self.next_section("Train moves")
        self.play(carriage.animate.shift(8.4 * RIGHT), run_time=0.65, rate_func=smooth)
        self.wait(0.8)
        self.next_section("Camera moves")
        self.play(self.camera.frame.animate.shift(5.4 * RIGHT), run_time=0.65, rate_func=smooth)
        self.wait(0.75)
        self.next_section("Camera tracks the train")
        self.play(carriage.animate.shift(8.4 * RIGHT), self.camera.frame.animate.shift(8.4 * RIGHT),
                  run_time=0.85, rate_func=smooth)
        self.wait(1.2)
