use eframe::egui::{self, Event, Key, PointerButton, Pos2};

use super::{Editor, Gesture, Tool, DEFAULT_INK};
use crate::theme;

const MAX_POINTS: usize = 512;

pub(super) struct StrokeSamples {
    points: Vec<Pos2>,
    spacing: f32,
}

impl StrokeSamples {
    pub(super) fn new(origin: Pos2) -> Self {
        Self {
            points: vec![origin],
            spacing: 3.0,
        }
    }

    fn push(&mut self, point: Pos2, final_point: bool) {
        let last = self.points[self.points.len() - 1];
        if point == last || !final_point && last.distance_sq(point) < self.spacing * self.spacing {
            return;
        }
        if self.points.len() == MAX_POINTS {
            // Coalesce a long stream while retaining its origin and final sample.
            for index in 1..MAX_POINTS / 2 {
                self.points[index] = self.points[index * 2];
            }
            self.points.truncate(MAX_POINTS / 2);
            self.spacing *= 2.0;
        }
        self.points.push(point);
    }

    pub(super) fn paint(&self, ui: &egui::Ui) {
        if self.points.len() > 1 {
            ui.painter().add(egui::Shape::line(
                self.points.clone(),
                ui.visuals().selection.stroke,
            ));
        }
    }
}

impl Editor {
    pub(super) fn stroke_tool(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let active = self.tool == Tool::Freehand;
        let button = theme::icon(theme::FREEHAND)
            .selected(active)
            .frame_when_inactive(active)
            .shortcut_text("P");
        let control = theme::describe_shortcut(
            ui.add_enabled(enabled, button),
            "Freehand",
            Some(active),
            egui::KeyboardShortcut::new(egui::Modifiers::NONE, Key::P),
        );
        if control.clicked() {
            self.change_tool(Tool::Freehand);
        }
    }

    pub(super) fn freehand_input(
        &mut self,
        mut stroke: StrokeSamples,
        ctx: &egui::Context,
        pointer: Pos2,
        released: bool,
    ) {
        ctx.input(|input| {
            let start = input
                .events
                .iter()
                .rposition(|event| {
                    matches!(
                        event,
                        Event::PointerButton {
                            button: PointerButton::Primary,
                            pressed: true,
                            ..
                        }
                    )
                })
                .map_or(0, |index| index + 1);
            for event in &input.events[start..] {
                match *event {
                    Event::PointerMoved(point) => stroke.push(point, false),
                    Event::PointerButton {
                        button: PointerButton::Primary,
                        pressed: false,
                        ..
                    } => break,
                    _ => {}
                }
            }
        });
        stroke.push(pointer, released);
        if !released {
            self.gesture = Some(Gesture::Freehand(stroke));
            return;
        }
        let points: Vec<_> = stroke
            .points
            .into_iter()
            .filter_map(|point| self.canvas.point(point))
            .collect();
        match self.document.add_stroke(&points, DEFAULT_INK) {
            Ok(Some(object)) => {
                self.select(Some(object));
                self.tool = Tool::Select;
                self.python = None;
                self.refresh_drag_targets();
            }
            Ok(None) => {}
            Err(error) => self.status = error.to_string(),
        }
    }
}
