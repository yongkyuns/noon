use eframe::egui::{self, Key, Modifiers, Pos2, Rect};
use noon::Mobject;
use noon_core::Vec2;

use super::{Editor, Tool, NUDGE_DIRECTIONS};

pub(super) const HINT: &str = "Drag between shapes or use the arrow keys and Enter.";

pub(super) struct ConnectorAnchor {
    object: Mobject,
    local: Vec2,
}

pub(super) struct KeyboardConnector {
    cursor: Vec2,
    start: Option<ConnectorAnchor>,
    on_shape: bool,
}

impl Editor {
    pub(super) fn connector_anchor(&self, position: Pos2) -> Option<ConnectorAnchor> {
        let id = self.canvas.pick(&self.document, position).ok()??;
        let object = self.document.drawing_object(id)?;
        let world = self.canvas.point(position)?;
        let local = self
            .document
            .execution
            .scene()
            .connection_anchor_at(&object, world)
            .ok()?;
        Some(ConnectorAnchor { object, local })
    }

    pub(super) fn place_connector(
        &mut self,
        start: &ConnectorAnchor,
        end: &ConnectorAnchor,
    ) -> bool {
        match self
            .document
            .add_connector((&start.object, start.local), (&end.object, end.local))
        {
            Ok(()) => {
                self.change_tool(Tool::Select);
                self.python = None;
                self.status.clear();
                self.refresh_drag_targets();
                true
            }
            Err(error) => {
                self.status = error.to_string();
                false
            }
        }
    }

    pub(super) fn keyboard_connector_input(&mut self, response: &egui::Response) {
        let ctx = &response.ctx;
        if self.tool != Tool::Connect
            || self.preview_open()
            || self.drawing_dialog.is_some()
            || self.project_picker.is_some()
            || self.gesture.is_some()
            || egui::Popup::is_any_open(ctx)
            || !ctx.memory(|memory| memory.focused().is_none_or(|id| id == Self::canvas_id()))
        {
            return;
        }
        let (step, place) = ctx.input_mut(|input| {
            if !input.focused || input.pointer.any_down() {
                return (Vec2::ZERO, false);
            }
            let step = NUDGE_DIRECTIONS
                .iter()
                .fold(Vec2::ZERO, |sum, &(key, direction)| {
                    sum + direction * input.count_and_consume_key(Modifiers::NONE, key) as f32
                });
            (step, input.consume_key(Modifiers::NONE, Key::Enter))
        });
        if step == Vec2::ZERO && !place {
            return;
        }
        ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        let mut draft = self.keyboard_connector.take().unwrap_or(KeyboardConnector {
            cursor: self.canvas.view_center().unwrap_or(Vec2::ZERO),
            start: None,
            on_shape: false,
        });
        let bounds = response.rect.shrink(2.0);
        let cursor = self
            .canvas
            .project_on_surface(draft.cursor)
            .unwrap_or(bounds.center());
        let cursor = (cursor + egui::vec2(step.x, -step.y) * 8.0).clamp(bounds.min, bounds.max);
        if let Some(world) = self.canvas.point(cursor) {
            draft.cursor = world;
        }
        let end = self.connector_anchor(cursor).filter(|end| {
            draft
                .start
                .as_ref()
                .is_none_or(|start| start.object != end.object)
        });
        draft.on_shape = end.is_some();
        if let Some(end) = end.filter(|_| place) {
            if let Some(start) = &draft.start {
                if self.place_connector(start, &end) {
                    ctx.request_repaint();
                    return;
                }
            } else {
                draft.start = Some(end);
                draft.on_shape = false;
                self.status = "Move to the other shape and press Enter.".into();
            }
        } else if place {
            self.status = if draft.start.is_some() {
                "Move to the other shape and press Enter.".into()
            } else {
                "Move to the first shape and press Enter.".into()
            };
        }
        self.keyboard_connector = Some(draft);
        ctx.request_repaint();
    }

    pub(super) fn paint_connector(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        start: &ConnectorAnchor,
        end: Vec2,
    ) {
        let Ok(state) = self.document.execution.scene().effective(&start.object) else {
            return;
        };
        let start = state.transform.transform_point(start.local);
        let Some((start, end)) = self
            .canvas
            .project(rect, start)
            .zip(self.canvas.project(rect, end))
        else {
            return;
        };
        let stroke = ui.visuals().selection.stroke;
        let delta = end - start;
        let length = delta.length();
        if length > 1.0 {
            let tip = delta * (32.0 / length).min(1.0);
            ui.painter().line_segment([start, end - tip], stroke);
            ui.painter().arrow(end - tip, tip, stroke);
        }
        ui.painter().circle_stroke(start, 5.0, stroke);
    }

    pub(super) fn paint_keyboard_connector(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        draft: &KeyboardConnector,
    ) {
        if let Some(start) = &draft.start {
            self.paint_connector(ui, rect, start, draft.cursor);
        }
        if let Some(cursor) = self.canvas.project(rect, draft.cursor) {
            let stroke = ui.visuals().selection.stroke;
            ui.painter().circle_stroke(cursor, 8.0, stroke);
            if draft.on_shape {
                ui.painter().circle_filled(cursor, 3.0, stroke.color);
            }
        }
    }
}
