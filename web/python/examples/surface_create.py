"""Reveal an opaque saddle along u during a camera orbit around a foreground panel."""
from noon import *


class SurfaceCreate(ThreeDScene):
    def construct(self):
        self.set_camera_orientation(phi=0.62, theta=-1.85, focal_distance=10, zoom=1.55)
        surface = Surface(
            lambda u, v: (u, v, 0.42 * u * v),
            u_range=(-2.4, 2.4), v_range=(-1.45, 1.45), resolution=(16, 10),
            fill_color=BLUE_D, checkerboard_colors=False, stroke_width=0,
            shade_in_3d=False, point_lit=True,
        )
        light = self.point_light(position=(-3, -4, 5), intensity=0.72)
        panel = Rectangle(width=0.72, height=1.5, fill_color=RED_E,
                          fill_opacity=1, stroke_width=0)
        self.set_world_transform(panel, translation=(-0.2, 0, 0.45))
        self.add_world_mobjects(light, panel)
        self.move_camera(phi=0.90, theta=-0.8, added_anims=(Create(surface),),
                         run_time=2.6, rate_func=linear)
        self.wait(0.4)
