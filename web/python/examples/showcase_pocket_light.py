"""VALE Pocket Light, an original 14-second product film made in Noon."""

from math import cos, sin

from noon import *


class PocketLight(ThreeDScene):
    def construct(self):
        self.set_camera_orientation(phi=1.15, theta=-1.75, gamma=-0.08, focal_distance=8,
                                    zoom=2.75, frame_center=(0.20, 0, 0.65))
        floor = Mesh3D.prism(dimensions=(90, 90, 0.12), color=color_from_hex("#302d27"),
                             point_lit=True).shift((0, 0, -0.08))
        # One soft, world-space shadow texture stays under the lamp through the orbit.
        pixels = [
            [[9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 5], [9, 11, 10, 27], [9, 11, 10, 39], [9, 11, 10, 27], [9, 11, 10, 5], [9, 11, 10, 0], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 5], [9, 11, 10, 54], [9, 11, 10, 126], [9, 11, 10, 163], [9, 11, 10, 126], [9, 11, 10, 54], [9, 11, 10, 5], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 27], [9, 11, 10, 126], [9, 11, 10, 184], [9, 11, 10, 184], [9, 11, 10, 184], [9, 11, 10, 126], [9, 11, 10, 27], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 39], [9, 11, 10, 163], [9, 11, 10, 184], [9, 11, 10, 184], [9, 11, 10, 184], [9, 11, 10, 163], [9, 11, 10, 39], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 27], [9, 11, 10, 126], [9, 11, 10, 184], [9, 11, 10, 184], [9, 11, 10, 184], [9, 11, 10, 126], [9, 11, 10, 27], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 5], [9, 11, 10, 54], [9, 11, 10, 126], [9, 11, 10, 163], [9, 11, 10, 126], [9, 11, 10, 54], [9, 11, 10, 5], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 5], [9, 11, 10, 27], [9, 11, 10, 39], [9, 11, 10, 27], [9, 11, 10, 5], [9, 11, 10, 0], [9, 11, 10, 0]],
            [[9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0], [9, 11, 10, 0]],
        ]
        shadow = Mesh3D.parametric(lambda u, v: (u, v, -0.014),
                                  u_range=(-4, 4), v_range=(-4, 4), resolution=(2, 2),
                                  color=WHITE, point_lit=False)
        shadow.set_fill(ImagePaint(pixels), opacity=1)
        # The body, rim and control are separate machined surfaces, with
        # their bevels generated directly by the rotational cross-sections.
        foot = Mesh3D.parametric(
            lambda u, v: ((1.89 + 0.56 * v) * cos(u), (1.89 + 0.56 * v) * sin(u), v),
            u_range=(0, 6.283185307179586), v_range=(0.015, 0.24), resolution=(144, 4),
            color=Color(0.145, 0.18, 0.145), point_lit=True,
        )
        housing = Mesh3D.parametric(
            lambda u, v: ((2.025 + 0.195 * cos(v)) * cos(u),
                          (2.025 + 0.195 * cos(v)) * sin(u), 0.49 + 0.30 * sin(v)),
            u_range=(0, 6.283185307179586), v_range=(-1.5707963268, 1.5707963268),
            resolution=(144, 20), color=Color(0.21, 0.282, 0.235), point_lit=True,
        )
        rim = Mesh3D.parametric(
            lambda u, v: ((2.035 + 0.105 * cos(v)) * cos(u),
                          (2.035 + 0.105 * cos(v)) * sin(u), 0.768 + 0.087 * sin(v)),
            u_range=(0, 6.283185307179586), v_range=(-0.6, 3.141592653589793),
            resolution=(144, 20), color=Color(0.66, 0.55, 0.425), point_lit=True,
        )
        deck = Mesh3D.parametric(
            lambda u, v: (v * cos(u), v * sin(u), 0.824),
            u_range=(0, 6.283185307179586), v_range=(0.001, 2.02), resolution=(144, 2),
            color=Color(0.071, 0.083, 0.069), point_lit=False,
        )
        glass = Mesh3D.parametric(
            lambda u, v: (v * cos(u), v * sin(u), 0.834),
            u_range=(0, 6.283185307179586), v_range=(0.82, 1.88), resolution=(144, 2),
            color=Color(0.204, 0.224, 0.188), point_lit=False,
        )
        knob = Mesh3D.parametric(
            lambda u, v: ((0.714 + 0.018 * cos(32 * u)) * cos(u),
                          (0.714 + 0.018 * cos(32 * u)) * sin(u), v),
            u_range=(0, 6.283185307179586), v_range=(0.83, 1.105), resolution=(256, 4),
            color=Color(0.448, 0.49, 0.398), point_lit=True,
        )
        cap = Mesh3D.parametric(
            lambda u, v: (v * cos(u), v * sin(u), 1.156 - 0.054 * (v / 0.734) ** 14),
            u_range=(0, 6.283185307179586), v_range=(0.001, 0.734), resolution=(144, 16),
            color=Color(0.28, 0.364, 0.282), point_lit=True,
        )
        index = Mesh3D.prism(dimensions=(0.04, 0.26, 0.008),
                             color=color_from_hex("#efe4bc")).shift((0, -0.47, 1.166))
        key = self.point_light(position=(-3, 0, 0.6), color=color_from_hex("#b5c8af"),
                               intensity=0.84)
        fill = self.point_light(position=(3, 4, 4), color=color_from_hex("#dac9ab"),
                                intensity=0.32)
        lamp = self.point_light(position=(0, 0, -1), color=color_from_hex("#ffbe72"),
                                intensity=0.82)
        self.add_world_mobjects(floor, shadow, foot, housing, rim, deck, glass, knob,
                               cap, index, key, fill, lamp)

        self.next_section("Catch the edge")
        self.move_camera(theta=-1.37, gamma=-0.025, zoom=2.22,
                         added_anims=(WorldTransformTo(key, translation=(-3.2, -2.5, 3.2)),),
                         run_time=2.0, rate_func=smooth)
        self.next_section("Turn the dial")
        self.move_camera(phi=0.66, theta=-1.10, zoom=2.35, frame_center=(0.14, 0, 0.83),
                         run_time=2.65, rate_func=smooth)
        angle = -0.82
        self.play(WorldTransformTo(knob, rotation=(cos(angle / 2), 0, 0, sin(angle / 2))),
                  WorldTransformTo(index, translation=(0.47 * sin(angle), -0.47 * cos(angle), 1.166),
                                   rotation=(cos(angle / 2), 0, 0, sin(angle / 2))),
                  run_time=0.35, rate_func=smooth)

        self.next_section("Bring up the light")
        # Soft radial falloff through the frosted diffuser, with a warmer lip.
        diffuser_pixels = [[
            [218, 133, 60, 255], [232, 172, 112, 255], [241, 195, 143, 255], [246, 209, 162, 255],
            [249, 218, 173, 255], [251, 223, 180, 255], [252, 226, 184, 255], [253, 228, 187, 255],
            [253, 229, 189, 255], [253, 228, 187, 255], [252, 226, 184, 255], [251, 223, 180, 255],
            [249, 218, 173, 255], [246, 209, 162, 255], [241, 195, 143, 255], [232, 172, 112, 255],
            [218, 133, 60, 255],
        ]]
        diffuser = Mesh3D.parametric(
            lambda u, v: ((0.82 + 1.06 * v) * cos(u), (0.82 + 1.06 * v) * sin(u), 0.836),
            u_range=(0, 6.283185307179586), v_range=(0, 1), resolution=(144, 2),
            color=WHITE, point_lit=False,
        )
        diffuser.set_fill(ImagePaint(diffuser_pixels), opacity=1)
        self.add_world_mobjects(diffuser)
        self.play(WorldTransformTo(lamp, translation=(0, 0, 2.6)),
                  run_time=0.55, rate_func=smooth)
        self.move_camera(phi=0.91, theta=-0.68, gamma=0.01, zoom=1.09,
                         frame_center=(-2.22, 0.0, -0.53), run_time=4.85, rate_func=smooth)

        self.next_section("VALE Pocket Light")
        wordmark = Text("VALE", font="Libertinus Serif", font_size=84, color=color_from_hex("#fff0d5"))
        product = Text("POCKET LIGHT", font="Arimo", font_size=27, color=color_from_hex("#f5dfc4"))
        line = Text("Warm light, anywhere.", font="Arimo", font_size=23, color=color_from_hex("#e0ccb6"))
        wordmark.move_to((-4.0, 0.78, 0))
        product.move_to((-4.0, -0.25, 0)).align_to(wordmark, LEFT)
        line.move_to((-4.0, -0.93, 0)).align_to(wordmark, LEFT)
        self.add_fixed_in_frame_mobjects(wordmark, product, line)
        wordmark.set_opacity(0)
        product.set_opacity(0)
        line.set_opacity(0)
        self.play(wordmark.animate.set_opacity(1), product.animate.set_opacity(1),
                  line.animate.set_opacity(1), run_time=0.6, rate_func=smooth)
        self.wait(3)
