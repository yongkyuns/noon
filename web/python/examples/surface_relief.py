from noon import *


class SurfaceRelief(ThreeDScene):
    def construct(self):
        self.set_camera_orientation(phi=0.64, theta=-1.12, focal_distance=10, zoom=1.65)
        axes = ThreeDAxes()
        face = Surface(lambda u, v: (u, v, u * v), u_range=(-1.5, 1.5),
                       v_range=(-1.0, 1.0), resolution=(12, 8), stroke_width=0)
        face.set_fill_by_value(axes, [(BLUE, -1.0), (WHITE, 0.0), (ORANGE, 1.0)])
        grid = SurfaceMesh(face, resolution=(7, 5), stroke_color=GREY_A, stroke_width=1.5, normal_nudge=0.015)
        self.add_world_mobjects(face, grid)
        self.wait(0.25)
        self.move_camera(phi=1.1, theta=0.67, run_time=2.5, rate_func=linear)
        self.wait(0.25)
