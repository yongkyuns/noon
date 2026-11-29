from noon import *


class TexturedSaddle(ThreeDScene):
    def construct(self):
        self.set_camera_orientation(phi=0.64, theta=-1.12, focal_distance=10, zoom=1.65)
        face = Mesh3D.parametric(lambda u, v: (u, v, 0.45 * u * v), u_range=(-1.5, 1.5),
                                 v_range=(-1, 1), resolution=(12, 8), color=WHITE, point_lit=False)
        pixels = [[[255, 64, 16, 255], [255, 224, 32, 255]],
                  [[16, 96, 255, 255], [32, 208, 96, 255]]]
        face.set_fill(ImagePaint(pixels, sampling="nearest"), opacity=1)
        self.add_world_mobjects(face)
        self.wait(0.25)
        self.move_camera(phi=1.1, theta=0.67, run_time=2.5, rate_func=linear)
        self.wait(0.25)
