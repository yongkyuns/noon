use std::sync::Arc;

use eframe::egui::{self, Pos2, Rect};
use noon::Mobject;
use noon_core::{NativePointerCancellation, PathCommand, Transform2D, Vec2, VectorPath};

use super::{Editor, Gesture, Tool};
use crate::theme;

struct Anchor {
    point_index: usize,
    position: Vec2,
}

pub(super) struct PathEdit {
    object: Mobject,
    path: Arc<VectorPath>,
    pose: Transform2D,
    anchors: Vec<Anchor>,
}

fn anchors(path: &VectorPath) -> Vec<Anchor> {
    let mut point_count = 0;
    path.commands()
        .iter()
        .filter_map(|command| {
            let (position, count) = match *command {
                PathCommand::MoveTo { to } | PathCommand::LineTo { to } => (to, 1),
                PathCommand::QuadraticTo { to, .. } => (to, 2),
                PathCommand::CubicTo { to, .. } => (to, 3),
                PathCommand::Close => return None,
            };
            point_count += count;
            Some(Anchor {
                point_index: point_count - 1,
                position,
            })
        })
        .collect()
}

fn move_point(path: &VectorPath, anchor: &Anchor, position: Vec2) -> VectorPath {
    let mut index = 0;
    path.map_xy(|x, y| {
        let moved = index == anchor.point_index;
        index += 1;
        if moved {
            (position.x.into(), position.y.into())
        } else {
            (x, y)
        }
    })
}

impl Editor {
    pub(super) fn begin_path_edit(&mut self, object: &Mobject, path: Arc<VectorPath>) {
        let observation = match self.document.execution.inspect_editable_object(object) {
            Ok(observation) => observation,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let pose = observation.effective.transform;
        if !observation.can_edit_path || pose.scale.x == 0.0 || pose.scale.y == 0.0 {
            self.status = "This path cannot be edited in its current pose.".to_owned();
            return;
        }
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.tool = Tool::Select;
        self.rename = None;
        self.status.clear();
        let anchors = anchors(&path);
        self.path_edit = Some(PathEdit {
            object: object.clone(),
            path,
            pose,
            anchors,
        });
    }

    pub(super) fn path_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Drag a point");
            let done = ui.add(theme::primary_icon(theme::CONFIRM, ui.visuals()));
            if theme::describe(done, "Finish editing path", None).clicked() {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
                self.path_edit = None;
            }
        });
    }

    pub(super) fn begin_path_drag(&mut self, press: Pos2) {
        let Some(edit) = self.path_edit.as_ref() else {
            return;
        };
        let Some(origin) = self.canvas.point(press) else {
            return;
        };
        let target = edit
            .anchors
            .iter()
            .enumerate()
            .filter_map(|(index, anchor)| {
                let screen = self
                    .canvas
                    .project_on_surface(edit.pose.transform_point(anchor.position))?;
                let distance = screen.distance_sq(press);
                (distance <= 16.0 * 16.0).then_some((index, distance))
            })
            .min_by(|left, right| left.1.total_cmp(&right.1));
        if let Some((handle, _)) = target {
            self.gesture = Some(Gesture::PathPoint {
                handle,
                origin,
                position: edit.anchors[handle].position,
            });
        }
    }

    pub(super) fn path_drag(&mut self, handle: usize, origin: Vec2, pointer: Pos2, released: bool) {
        let (Some(edit), Some(world)) = (self.path_edit.as_mut(), self.canvas.point(pointer))
        else {
            return;
        };
        let anchor = &edit.anchors[handle];
        let delta = (world - origin).rotate(-edit.pose.rotation);
        let position =
            anchor.position + Vec2::new(delta.x / edit.pose.scale.x, delta.y / edit.pose.scale.y);
        if !position.x.is_finite() || !position.y.is_finite() {
            return;
        }
        if !released {
            self.gesture = Some(Gesture::PathPoint {
                handle,
                origin,
                position,
            });
            return;
        }
        let path = move_point(&edit.path, anchor, position);
        match self.document.replace_path(&edit.object, path) {
            Ok(true) => {
                self.python = None;
                self.status.clear();
                if let Some(path) = self.document.vector_path(&edit.object) {
                    edit.anchors = anchors(&path);
                    edit.path = path;
                } else {
                    self.path_edit = None;
                }
            }
            Ok(false) => {}
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn paint_path_handles(&self, ui: &egui::Ui, rect: Rect) {
        let Some(edit) = self.path_edit.as_ref() else {
            return;
        };
        let project = |point| self.canvas.project(rect, edit.pose.transform_point(point));
        let stroke = ui.visuals().selection.stroke;
        let painter = ui.painter();
        for (handle, anchor) in edit.anchors.iter().enumerate() {
            let Some(original) = project(anchor.position) else {
                continue;
            };
            if let Some(Gesture::PathPoint {
                handle: active,
                position,
                ..
            }) = self.gesture
            {
                if active == handle {
                    if let Some(target) = project(position) {
                        painter.line_segment([original, target], stroke);
                        painter.circle_filled(target, 5.0, stroke.color);
                        continue;
                    }
                }
            }
            if rect.expand(5.0).contains(original) {
                painter.circle(original, 3.5, ui.visuals().panel_fill, stroke);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_an_anchor_preserves_controls_and_contours() {
        let path = VectorPath::new()
            .move_to(Vec2::ZERO)
            .cubic_to(
                Vec2::new(1.0, 0.0),
                Vec2::new(2.0, 0.0),
                Vec2::new(3.0, 0.0),
            )
            .close()
            .move_to(Vec2::new(5.0, 0.0))
            .quadratic_to(Vec2::new(6.0, 1.0), Vec2::new(7.0, 0.0));
        let moved = move_point(&path, &anchors(&path)[1], Vec2::new(3.0, 2.0));
        let before = path.commands();
        let after = moved.commands();
        assert_eq!(after[0], before[0]);
        assert_eq!(after[2..], before[2..]);
        assert_eq!(
            after[1],
            PathCommand::CubicTo {
                control1: Vec2::new(1.0, 0.0),
                control2: Vec2::new(2.0, 0.0),
                to: Vec2::new(3.0, 2.0),
            }
        );
    }
}
