use eframe::egui::{self, Align2, Pos2, Rect, StrokeKind};
use noon::{DeclaredAnimation, EffectiveMobjectLayout, Mobject, PlanarAnimation};
use noon_core::{NativePointerCancellation, RateFunction, TrackTiming, Vec2};

use super::{Editor, Tool};
use crate::theme;

const FIRST_ACTION: TrackTiming = TrackTiming::new(0.0, 1.0, RateFunction::Smooth);

#[derive(Default)]
pub(super) struct Motion {
    pub(super) timeline_open: bool,
    pub(super) duration: Option<f64>,
    pub(super) endpoint: Option<Endpoint>,
}

pub(super) enum Endpoint {
    New,
    Existing(DeclaredAnimation),
}

impl Editor {
    pub(super) fn enter_preview(&mut self) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        match self.document.execution.begin_drawing_preview() {
            Ok(Some(duration)) => {
                self.motion.duration = Some(duration);
                self.seek_preview(0.0);
            }
            Ok(None) => self.status = "Add a Reveal or Move to preview this drawing.".to_owned(),
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn leave_preview(&mut self) {
        match self.document.execution.show_authoring_layout() {
            Ok(()) => {
                self.motion.duration = None;
                self.status.clear();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn seek_preview(&mut self, time: f64) {
        self.status = match self.document.execution.seek_authoring_preview(time) {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        };
    }

    fn start_endpoint(&mut self, endpoint: Endpoint) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.tool = Tool::Select;
        self.status = "Place the Move destination on the canvas. Esc cancels.".to_owned();
        self.motion.endpoint = Some(endpoint);
    }

    pub(super) fn place_endpoint(&mut self, pointer: Pos2) {
        let Some((point, object)) = self.canvas.point(pointer).zip(self.selected.as_ref()) else {
            return;
        };
        let Some(endpoint) = self.motion.endpoint.take() else {
            return;
        };
        let scene = self.document.execution.scene();
        let placement = (|| {
            let start = scene.authored(object)?.transform.translation;
            let center = scene.effective_layout(object)?.center;
            let from = (start.x, start.y);
            let to = (
                start.x + f64::from(point.x) - center.0,
                start.y + f64::from(point.y) - center.1,
            );
            Ok::<_, noon::AuthoringError>((from, to))
        })();
        let (from, to) = match placement {
            Ok(positions) => positions,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let result = match endpoint {
            Endpoint::New => self
                .document
                .add_animation(object, PlanarAnimation::Move { from, to }, FIRST_ACTION)
                .map(|()| true),
            Endpoint::Existing(track) => track
                .planar_track()
                .and_then(|(timing, _)| self.document.edit_animation(&track, timing, Some(to))),
        };
        self.animation_result(result);
    }

    fn animation_result(&mut self, result: Result<bool, noon::SceneEditError>) {
        match result {
            Ok(changed) => {
                if changed {
                    self.python = None;
                }
                self.status.clear();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn endpoint_overlay(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        layout: EffectiveMobjectLayout,
    ) {
        if self.motion.endpoint.is_none() {
            return;
        }
        let center = Vec2::new(layout.center.0 as f32, layout.center.1 as f32);
        let Some(start) = self.canvas.project(rect, center) else {
            return;
        };
        let Some(target) = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|position| rect.contains(*position))
        else {
            return;
        };
        let bounds = Vec2::new(layout.width as f32, layout.height as f32) * 0.5;
        let Some(lower) = self.canvas.project(rect, center - bounds) else {
            return;
        };
        let Some(upper) = self.canvas.project(rect, center + bounds) else {
            return;
        };
        let stroke = ui.visuals().selection.stroke;
        let painter = ui.painter();
        painter.line_segment([start, target], stroke);
        painter.rect_stroke(
            Rect::from_two_pos(lower, upper).translate(target - start),
            3.0,
            stroke,
            StrokeKind::Outside,
        );
        painter.circle_stroke(target, 5.0, stroke);
    }

    pub(super) fn motion_controls(&mut self, ctx: &egui::Context) {
        if self.selected.is_none() && self.motion.duration.is_none() {
            return;
        }
        egui::Area::new(egui::Id::unique("animation controls"))
            .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -78.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(5))
                    .show(ui, |ui| {
                        if let Some(duration) = self.motion.duration {
                            self.preview_controls(ui, duration);
                        } else if self.motion.endpoint.is_some() {
                            let close = theme::describe(
                                ui.add(theme::icon(theme::CLOSE)),
                                "Cancel Move destination",
                                None,
                            );
                            if close.clicked() {
                                self.cancel_gesture(NativePointerCancellation::Cancelled);
                            }
                        } else if let Some(object) = self.selected.clone() {
                            ui.horizontal(|ui| self.selected_motion_controls(ui, &object));
                        }
                    });
            });
    }

    fn selected_motion_controls(&mut self, ui: &mut egui::Ui, object: &Mobject) {
        let scene = self.document.execution.scene();
        let tracks = scene.planar_tracks(object).unwrap_or_default();
        let (menu, _) = egui::containers::menu::MenuButton::from_button(theme::icon(
            theme::ANIMATE,
        ))
        .ui(ui, |ui| {
            if ui.button("Reveal").clicked() {
                ui.close();
                let result = self
                    .document
                    .add_animation(object, PlanarAnimation::Reveal, FIRST_ACTION)
                    .map(|()| true);
                self.animation_result(result);
            }
            if ui.button("Move").clicked() {
                ui.close();
                self.start_endpoint(Endpoint::New);
            }
        });
        theme::describe(menu, "Animate", None);
        if !tracks.is_empty() {
            if theme::describe(ui.add(theme::icon(theme::PREVIEW)), "Preview drawing", None)
                .clicked()
            {
                self.enter_preview();
            }
            if theme::describe(
                ui.add(theme::icon(theme::TIMELINE).selected(self.motion.timeline_open)),
                "Timeline",
                Some(self.motion.timeline_open),
            )
            .clicked()
            {
                self.motion.timeline_open = !self.motion.timeline_open;
            }
        }
    }

    fn preview_controls(&mut self, ui: &mut egui::Ui, duration: f64) {
        let mut time = self.document.execution.session().frame().time;
        ui.horizontal(|ui| {
            if theme::describe(ui.add(theme::icon(theme::LAYOUT)), "Return to layout", None)
                .clicked()
            {
                self.leave_preview();
                return;
            }
            if theme::describe(ui.add(theme::icon(theme::START)), "Preview start", None).clicked() {
                self.seek_preview(0.0);
            }
            if theme::describe(ui.add(theme::icon(theme::END)), "Preview end", None).clicked() {
                self.seek_preview(duration);
            }
            ui.spacing_mut().slider_width = 105.0;
            if ui
                .add(
                    egui::Slider::new(&mut time, 0.0..=duration)
                        .suffix(" s")
                        .text("Preview"),
                )
                .changed()
            {
                self.seek_preview(time);
            }
        });
    }

    pub(super) fn timeline(&mut self, ctx: &egui::Context) {
        let mut open = self.motion.timeline_open;
        let bottom = if ctx.content_rect().width() < 570.0 {
            -154.0
        } else {
            -78.0
        };
        egui::Window::new("Timeline")
            .id(egui::Id::unique("animation timeline"))
            .open(&mut open)
            .anchor(Align2::LEFT_BOTTOM, egui::vec2(14.0, bottom))
            .collapsible(false)
            .default_width(224.0)
            .show(ctx, |ui| {
                if self.motion.duration.is_none() {
                    let preview = ui.add(theme::icon(theme::PREVIEW));
                    if theme::describe(preview, "Preview timeline", None).clicked() {
                        self.enter_preview();
                    }
                }
                let Some(object) = self.selected.as_ref() else {
                    ui.label("Select an object to see its actions.");
                    return;
                };
                let tracks = match self.document.execution.scene().planar_tracks(object) {
                    Ok(tracks) => tracks,
                    Err(error) => {
                        ui.label(error.to_string());
                        return;
                    }
                };
                ui.add_enabled_ui(self.motion.duration.is_none(), |ui| {
                    for track in tracks {
                        ui.push_id(egui::IdSalt::new(track.node_id()), |ui| {
                            self.track_row(ui, track)
                        });
                    }
                });
            });
        self.motion.timeline_open = open;
    }

    fn track_row(&mut self, ui: &mut egui::Ui, track: DeclaredAnimation) {
        let Ok((timing, endpoint)) = track.planar_track() else {
            return;
        };
        let action = if endpoint.is_some() { "Move" } else { "Reveal" };
        ui.label(format!("{action} · {:.2} s", timing.start_time));
        ui.horizontal(|ui| {
            let name = ui.label("Duration (s)");
            let id = ui.scope_id().with("duration");
            let mut text = ui
                .ctx()
                .data_mut(|data| data.get_temp::<String>(id))
                .unwrap_or_else(|| timing.duration.to_string());
            let field = ui
                .add(
                    egui::TextEdit::singleline(&mut text)
                        .id(id)
                        .desired_width(42.0),
                )
                .labelled_by(name.id);
            if field.lost_focus() {
                ui.ctx().data_mut(|data| data.remove::<String>(id));
                match text.parse::<f64>() {
                    Ok(duration) => self.update_track(&track, TrackTiming { duration, ..timing }),
                    Err(_) => self.status = "Enter a duration in seconds.".to_owned(),
                }
            } else if field.changed() {
                ui.ctx().data_mut(|data| data.insert_temp(id, text));
            }
        });
        const EASING: [(RateFunction, &str); 5] = [
            (RateFunction::Linear, "Linear"),
            (RateFunction::Smooth, "Smooth"),
            (RateFunction::EaseInSine, "Sine in"),
            (RateFunction::EaseOutSine, "Sine out"),
            (RateFunction::EaseInOutSine, "Sine in/out"),
        ];
        if let Some((_, name)) = EASING.iter().find(|(rate, _)| *rate == timing.easing) {
            let label = ui.label("Rate function");
            egui::ComboBox::from_id_salt("easing")
                .selected_text(*name)
                .show_ui(ui, |ui| {
                    for (easing, name) in EASING {
                        if ui.selectable_label(easing == timing.easing, name).clicked() {
                            ui.close();
                            self.update_track(&track, TrackTiming { easing, ..timing });
                        }
                    }
                })
                .response
                .labelled_by(label.id);
        }
        if endpoint.is_some() && ui.button("Change destination").clicked() {
            self.start_endpoint(Endpoint::Existing(track));
        }
        ui.separator();
    }

    fn update_track(&mut self, track: &DeclaredAnimation, timing: TrackTiming) {
        let result = self.document.edit_animation(track, timing, None);
        self.animation_result(result);
    }
}
