from noon import *


class SurfaceMorph(ThreeDScene):
    def construct(self):
        self.set_camera_orientation(phi=0.64, theta=-1.12, focal_distance=10, zoom=1.65)
        flat = Mesh3D.parametric(lambda u, v: (u, v, 0.0), u_range=(-1.5, 1.5),
                                 v_range=(-1, 1), resolution=(12, 8), color=BLUE, point_lit=False)
        saddle = Mesh3D.parametric(lambda u, v: (u, v, u * v), u_range=(-1.5, 1.5),
                                   v_range=(-1, 1), resolution=(12, 8), color=BLUE, point_lit=False)
        self.add_world_mobjects(flat)
        self.wait(0.25)
        self.play(Transform(flat, saddle), run_time=2.5, rate_func=linear)
        self.wait(0.25)
