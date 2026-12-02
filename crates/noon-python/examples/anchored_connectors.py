"""Resize and move a queue while a retained arrow stays on both card edges."""
from noon import BLUE, TEAL, Rectangle, Scene, Text, VGroup


class QueueAndWorker(Scene):
    def construct(self):
        title = Text("From queue to worker", font_size=42).move_to((0, 2.15, 0))
        queue_card = Rectangle(width=2.8, height=1.1, color=TEAL, fill_opacity=0.14)
        queue_card.move_to((-2.65, -0.25, 0))
        worker_card = Rectangle(width=2.4, height=1.1, color=BLUE, fill_opacity=0.14)
        worker_card.move_to((2.65, -0.25, 0))
        queue_label = Text("Request queue", font_size=24).move_to(queue_card)
        worker_label = Text("Worker", font_size=24).move_to(worker_card)
        queue = VGroup(queue_card, queue_label)
        connection = self.connect(queue_card, worker_card,
                                  start_anchor=(1.4, 0), end_anchor=(-1.2, 0),
                                  kind="arrow")
        self.add(title, VGroup(connection, queue, worker_label))
        self.wait(0.65)

        self.play(queue_card.animate.scale(1.35).rotate(0.15), run_time=0.8)
        self.wait(0.25)
        self.play(queue.animate.shift((0.25, 0.9, 0)), run_time=0.8)
        self.wait(0.6)
