"""Retained moving dashes and circular dots on open and closed paths."""
from noon import Circle, Create, Path, Scene, StrokeFlow, TEAL, VectorPath, YELLOW, linear


class FlowingPaths(Scene):
    def construct(self):
        bezier = VectorPath().move_to((-3.7, -0.7)).cubic_to((-3.4, 2), (-1.35, -2), (-0.65, 0.75))
        curve = Path(bezier, stroke=YELLOW, stroke_width=18, fill=None,
                     stroke_width_mode="scale_with_object", stroke_flow=StrokeFlow(0.25, 0.35, phase=-0.23))
        ring = Circle(1.25, stroke=TEAL, stroke_width=18, fill=None,
                      stroke_width_mode="scale_with_object", stroke_flow=StrokeFlow.dots(0.6, phase=-0.23)).shift((2, 0, 0))
        self.play(Create(curve), Create(ring), run_time=1, rate_func=linear)
        self.play(curve.animate.set_stroke_flow(StrokeFlow(0.25, 0.35, phase=1.57)),
                  ring.animate.set_stroke_flow(StrokeFlow.dots(0.6, phase=1.57)), run_time=2, rate_func=linear)
        self.wait(0.25)
        self.play(curve.animate.set_stroke_flow(StrokeFlow(0.25, 0.35, phase=-0.23)),
                  ring.animate.set_stroke_flow(StrokeFlow.dots(0.6, phase=-0.23)), run_time=1, rate_func=linear)
        curve.set_stroke_flow(None)
        self.wait(0.25)
