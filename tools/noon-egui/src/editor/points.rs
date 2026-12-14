use std::sync::Arc;

use eframe::egui::{self, Pos2, Rect};
use noon::Mobject;
use noon_core::{NativePointerCancellation, PathCommand, Transform2D, Vec2, VectorPath};

use super::{Editor, Gesture, Tool};
use crate::document::ConnectionAnchors;
use crate::theme;

pub(super) struct Anchor {
    point_index: usize,
    position: Vec2,
}

pub(super) enum PointEdit {
    Path {
        object: Mobject,
        path: Arc<VectorPath>,
        pose: Transform2D,
        anchors: Vec<Anchor>,
    },
    Connection(ConnectionAnchors),
}

impl PointEdit {
    fn handles(&self) -> usize {
        match self {
            Self::Path { anchors, .. } => anchors.len(),
            Self::Connection(connection) => connection.points.len(),
        }
    }

    fn handle(&self, index: usize) -> (Transform2D, Vec2) {
        match self {
            Self::Path { pose, anchors, .. } => (*pose, anchors[index].position),
            Self::Connection(connection) => {
                let (x, y) = connection.points[index];
                (connection.poses[index], Vec2::new(x as f32, y as f32))
            }
        }
    }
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
        let anchors = anchors(&path);
        self.start_point_edit(PointEdit::Path {
            object: object.clone(),
            path,
            pose,
            anchors,
        });
    }

    pub(super) fn begin_connection_edit(&mut self, connection: ConnectionAnchors) {
        self.start_point_edit(PointEdit::Connection(connection));
    }

    fn start_point_edit(&mut self, edit: PointEdit) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.tool = Tool::Select;
        self.rename = None;
        self.status.clear();
        self.point_edit = Some(edit);
    }

    pub(super) fn point_controls(&mut self, ui: &mut egui::Ui) {
        let (instruction, finish) = if matches!(self.point_edit, Some(PointEdit::Connection(_))) {
            ("Drag an anchor", "Finish editing connector")
        } else {
            ("Drag a point", "Finish editing path")
        };
        ui.horizontal(|ui| {
            ui.label(instruction);
            let done = ui.add(theme::primary_icon(theme::CONFIRM, ui.visuals()));
            if theme::describe(done, finish, None).clicked() {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
                self.point_edit = None;
            }
        });
    }

    pub(super) fn begin_point_drag(&mut self, press: Pos2) {
        let Some(edit) = self.point_edit.as_ref() else {
            return;
        };
        let Some(origin) = self.canvas.point(press) else {
            return;
        };
        let target = (0..edit.handles())
            .filter_map(|index| {
                let (pose, point) = edit.handle(index);
                if pose.scale.x == 0.0 || pose.scale.y == 0.0 {
                    return None;
                }
                let screen = self
                    .canvas
                    .project_on_surface(pose.transform_point(point))?;
                let distance = screen.distance_sq(press);
                (distance <= 16.0 * 16.0).then_some((index, distance))
            })
            .min_by(|left, right| left.1.total_cmp(&right.1));
        if let Some((handle, _)) = target {
            self.gesture = Some(Gesture::PointDrag {
                handle,
                origin,
                offset: Vec2::ZERO,
            });
        }
    }

    pub(super) fn drag_point(
        &mut self,
        handle: usize,
        origin: Vec2,
        pointer: Pos2,
        released: bool,
    ) {
        let (Some(edit), Some(world)) = (self.point_edit.as_mut(), self.canvas.point(pointer))
        else {
            return;
        };
        let (pose, original) = edit.handle(handle);
        let delta = (world - origin).rotate(-pose.rotation);
        let offset = Vec2::new(delta.x / pose.scale.x, delta.y / pose.scale.y);
        let position = original + offset;
        if !position.x.is_finite() || !position.y.is_finite() {
            return;
        }
        if !released {
            self.gesture = Some(Gesture::PointDrag {
                handle,
                origin,
                offset,
            });
            return;
        }
        let mut retained = true;
        let result = match edit {
            PointEdit::Path {
                object,
                path,
                anchors: handles,
                ..
            } => {
                let moved = move_point(path, &handles[handle], position);
                self.document
                    .replace_path(object, moved)
                    .inspect(|&changed| {
                        if !changed {
                            return;
                        }
                        if let Some(revised) = self.document.vector_path(object) {
                            *handles = anchors(&revised);
                            *path = revised;
                        } else {
                            retained = false;
                        }
                    })
            }
            PointEdit::Connection(connection) => {
                let mut points = connection.points;
                points[handle].0 += f64::from(offset.x);
                points[handle].1 += f64::from(offset.y);
                self.document
                    .edit_connection_anchors(&connection.family, points)
                    .inspect(|&changed| {
                        if changed {
                            connection.points = points;
                        }
                    })
            }
        };
        match result {
            Ok(true) => {
                self.python = None;
                self.status.clear();
                if !retained {
                    self.point_edit = None;
                }
            }
            Ok(false) => {}
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn paint_point_handles(&self, ui: &egui::Ui, rect: Rect) {
        let Some(edit) = self.point_edit.as_ref() else {
            return;
        };
        let stroke = ui.visuals().selection.stroke;
        let painter = ui.painter();
        for handle in 0..edit.handles() {
            let (pose, point) = edit.handle(handle);
            let project = |point| self.canvas.project(rect, pose.transform_point(point));
            let Some(original) = project(point) else {
                continue;
            };
            if let Some(Gesture::PointDrag {
                handle: active,
                offset,
                ..
            }) = self.gesture
            {
                if active == handle {
                    if let Some(target) = project(point + offset) {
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
