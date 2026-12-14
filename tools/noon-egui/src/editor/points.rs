use std::sync::Arc;

use eframe::egui::{self, Pos2, Rect};
use noon::Mobject;
use noon_core::{NativePointerCancellation, PathCommand, Transform2D, Vec2, VectorPath};

use super::{Editor, Gesture, Tool, NUDGE_DIRECTIONS, NUDGE_STEP};
use crate::document::ConnectionAnchors;
use crate::theme;

struct Anchor {
    point_index: usize,
    position: Vec2,
}

const APPLY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Enter);

pub(super) struct PointEdit {
    target: PointTarget,
    active: usize,
    steps: Vec2,
}

enum PointTarget {
    Path {
        object: Mobject,
        path: Arc<VectorPath>,
        pose: Transform2D,
        anchors: Vec<Anchor>,
    },
    Connection(ConnectionAnchors),
}

impl PointTarget {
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

impl PointEdit {
    pub(super) fn discard_nudge(&mut self) -> bool {
        std::mem::replace(&mut self.steps, Vec2::ZERO) != Vec2::ZERO
    }

    fn nudge_offset(&self) -> Vec2 {
        let (pose, _) = self.target.handle(self.active);
        local_offset(pose, self.steps * NUDGE_STEP as f32).unwrap_or(Vec2::ZERO)
    }

    fn step(&mut self, delta: isize) {
        let next = (self.active as isize + delta).rem_euclid(self.target.handles() as isize);
        if self.active != next as usize {
            self.active = next as usize;
            self.discard_nudge();
        }
    }
}

fn local_offset(pose: Transform2D, world: Vec2) -> Option<Vec2> {
    let delta = world.rotate(-pose.rotation);
    let offset = Vec2::new(delta.x / pose.scale.x, delta.y / pose.scale.y);
    (offset.x.is_finite() && offset.y.is_finite()).then_some(offset)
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
    pub(super) fn begin_path_edit(
        &mut self,
        ctx: &egui::Context,
        object: &Mobject,
        path: Arc<VectorPath>,
    ) {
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
        if anchors.is_empty() {
            return;
        }
        self.start_point_edit(
            ctx,
            PointTarget::Path {
                object: object.clone(),
                path,
                pose,
                anchors,
            },
        );
    }

    pub(super) fn begin_connection_edit(
        &mut self,
        ctx: &egui::Context,
        connection: ConnectionAnchors,
    ) {
        self.start_point_edit(ctx, PointTarget::Connection(connection));
    }

    fn start_point_edit(&mut self, ctx: &egui::Context, target: PointTarget) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.tool = Tool::Select;
        self.rename = None;
        self.status.clear();
        self.point_edit = Some(PointEdit {
            target,
            active: 0,
            steps: Vec2::ZERO,
        });
        Self::focus_point_canvas(ctx);
    }

    pub(super) fn point_shortcuts(&mut self, ctx: &egui::Context) {
        let Some(edit) = self.point_edit.as_mut().filter(|_| self.gesture.is_none()) else {
            return;
        };
        let canvas_focused =
            ctx.memory(|memory| memory.focused().is_none_or(|id| id == Self::canvas_id()));
        let (apply, arrows) = ctx.input_mut(|input| {
            let previous =
                input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::OpenBracket);
            let next = input.count_and_consume_key(egui::Modifiers::NONE, egui::Key::CloseBracket);
            edit.step(next as isize - previous as isize);
            let mut steps = Vec2::ZERO;
            let mut arrows = false;
            for (key, direction) in NUDGE_DIRECTIONS {
                let presses = input.count_and_consume_key(egui::Modifiers::NONE, key);
                steps += direction * presses as f32;
                arrows |= presses > 0;
            }
            let (pose, _) = edit.target.handle(edit.active);
            let proposed = edit.steps + steps;
            if steps != Vec2::ZERO && local_offset(pose, proposed * NUDGE_STEP as f32).is_some() {
                edit.steps = proposed;
            }
            let apply =
                canvas_focused && edit.steps != Vec2::ZERO && input.consume_shortcut(&APPLY);
            (apply, arrows)
        });
        if arrows {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        if apply {
            self.apply_nudge(ctx);
        }
    }

    fn apply_nudge(&mut self, ctx: &egui::Context) {
        let Some(edit) = self.point_edit.as_mut() else {
            return;
        };
        let (handle, offset) = (edit.active, edit.nudge_offset());
        edit.discard_nudge();
        self.commit_point(handle, offset);
        Self::focus_point_canvas(ctx);
    }

    fn focus_point_canvas(ctx: &egui::Context) {
        let canvas = Self::canvas_id();
        ctx.memory_mut(|memory| memory.request_focus(canvas));
        #[cfg(target_arch = "wasm32")]
        crate::web_accessibility::request_focus(ctx, canvas);
        ctx.request_repaint();
    }

    pub(super) fn point_controls(&mut self, ui: &mut egui::Ui) {
        let Some(edit) = self.point_edit.as_ref() else {
            return;
        };
        let connection = matches!(edit.target, PointTarget::Connection(_));
        let (name, finish) = if connection {
            ("Anchor", "Finish editing connector")
        } else {
            ("Point", "Finish editing path")
        };
        let position = format!("{name} {} of {}", edit.active + 1, edit.target.handles());
        let moving = edit.steps != Vec2::ZERO;
        let complete = ui
            .horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(&position);
                    ui.small(if moving {
                        "Enter to apply · Esc to cancel"
                    } else {
                        "[ ] select · Arrow keys move"
                    });
                });
                ui.push_id(moving, |ui| {
                    let done = ui.add_enabled(
                        self.gesture.is_none(),
                        theme::primary_icon(theme::CONFIRM, ui.visuals()),
                    );
                    ui.ctx()
                        .accesskit_node_builder(done.id, |node| node.set_description(&position));
                    if moving {
                        theme::describe_shortcut(done, "Apply point position", None, APPLY)
                            .clicked()
                    } else {
                        theme::describe(done, finish, None).clicked()
                    }
                })
                .inner
            })
            .inner;
        if complete {
            if moving {
                self.apply_nudge(ui.ctx());
            } else {
                self.point_edit = None;
                Self::focus_point_canvas(ui.ctx());
            }
        }
    }

    pub(super) fn begin_point_drag(&mut self, press: Pos2) {
        let Some(edit) = self.point_edit.as_mut() else {
            return;
        };
        let Some(origin) = self.canvas.point(press) else {
            return;
        };
        let target = (0..edit.target.handles())
            .filter_map(|index| {
                let (pose, point) = edit.target.handle(index);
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
            edit.active = handle;
            edit.discard_nudge();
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
        let (Some(edit), Some(world)) = (self.point_edit.as_ref(), self.canvas.point(pointer))
        else {
            return;
        };
        let (pose, _) = edit.target.handle(handle);
        let Some(offset) = local_offset(pose, world - origin) else {
            return;
        };
        if !released {
            self.gesture = Some(Gesture::PointDrag {
                handle,
                origin,
                offset,
            });
            return;
        }
        self.commit_point(handle, offset);
    }

    fn commit_point(&mut self, handle: usize, offset: Vec2) {
        let Some(edit) = self.point_edit.as_mut() else {
            return;
        };
        let (_, original) = edit.target.handle(handle);
        let position = original + offset;
        if offset == Vec2::ZERO || !position.x.is_finite() || !position.y.is_finite() {
            return;
        }
        let mut retained = true;
        let result = match &mut edit.target {
            PointTarget::Path {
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
            PointTarget::Connection(connection) => {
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
        let (active, offset) = match self.gesture {
            Some(Gesture::PointDrag { handle, offset, .. }) => (handle, offset),
            _ => (edit.active, edit.nudge_offset()),
        };
        for handle in 0..edit.target.handles() {
            let (pose, point) = edit.target.handle(handle);
            let project = |point| self.canvas.project(rect, pose.transform_point(point));
            let Some(original) = project(point) else {
                continue;
            };
            if handle == active {
                if offset != Vec2::ZERO {
                    if let Some(target) = project(point + offset) {
                        painter.line_segment([original, target], stroke);
                        painter.circle_filled(target, 5.0, stroke.color);
                        continue;
                    }
                }
                painter.circle_filled(original, 4.5, stroke.color);
            } else if rect.expand(5.0).contains(original) {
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
