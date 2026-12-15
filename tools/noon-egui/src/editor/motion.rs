use eframe::egui::{self, Align2, Event, Id, Key, Modifiers, Pos2, Rect, Sense, StrokeKind};
use noon::{
    AuthoringPreviewStatus, DeclaredAnimation, EffectiveMobjectLayout, Mobject, PlanarAnimation,
    SceneEditError,
};
use noon_core::{NativePointerCancellation, RateFunction, SemanticNodeId, TrackTiming, Vec2};
use noon_runtime::TimelineWakeState;

use super::{Editor, Panel, Tool, DUPLICATE, NUDGE_DIRECTIONS, NUDGE_STEP, TWO_ROW_TOOLBAR_WIDTH};
use crate::theme;

const FIRST_ACTION: TrackTiming = TrackTiming::new(0.0, 1.0, RateFunction::Smooth);
const PLAYBACK_SPACE: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(Modifiers::NONE, Key::Space);
const AXIS_LEFT: f32 = 58.0;
const AXIS_RIGHT: f32 = 10.0;

#[derive(Default)]
pub(super) struct Motion {
    pub(super) endpoint: Option<Endpoint>,
    pub(super) space_playback_armed: bool,
    scrubber: Option<Id>,
    inspected_track: Option<SemanticNodeId>,
    pub(super) timeline_rows: Vec<TimelineRow>,
    reveal_row: Option<Id>,
}

#[derive(Clone, Copy)]
pub(super) struct TimelineRow {
    widget: Id,
    track: SemanticNodeId,
}

pub(super) struct Endpoint {
    track: Option<DeclaredAnimation>,
    steps: Vec2,
}

impl Endpoint {
    fn timing_and_destination(
        &self,
        from: (f64, f64),
    ) -> Result<(TrackTiming, (f64, f64)), SceneEditError> {
        let (timing, end) = self
            .track
            .as_ref()
            .map(DeclaredAnimation::planar_track)
            .transpose()?
            .unwrap_or((FIRST_ACTION, None));
        let (x, y) = end.map_or(from, |end| (end.x, end.y));
        Ok((
            timing,
            (
                x + f64::from(self.steps.x) * NUDGE_STEP,
                y + f64::from(self.steps.y) * NUDGE_STEP,
            ),
        ))
    }
}

impl Editor {
    pub(super) fn preview_open(&self) -> bool {
        self.document.execution.session().authoring_preview_active()
    }

    pub(super) fn enter_preview(&mut self, ctx: &egui::Context) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        match self.document.execution.begin_drawing_preview() {
            Ok(Some(_)) => {
                let canvas = Self::canvas_id();
                ctx.memory_mut(|memory| memory.request_focus(canvas));
                #[cfg(target_arch = "wasm32")]
                crate::web_accessibility::request_focus(ctx, canvas);
                self.seek_preview(ctx, 0.0);
            }
            Ok(None) => {
                self.status = "Select an object and add a Reveal or Move from Animate.".to_owned()
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn leave_preview(&mut self, ctx: &egui::Context) {
        match self.document.execution.show_authoring_layout() {
            Ok(()) => {
                self.status.clear();
                ctx.request_repaint();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn seek_preview(&mut self, ctx: &egui::Context, time: f64) {
        let execution = &mut self.document.execution;
        let result = (|| {
            if execution
                .authoring_preview_status()
                .is_some_and(|status| status.playing)
            {
                execution.pause_authoring_preview(host_timestamp(ctx))?;
            }
            execution.seek_authoring_preview(time).map(|_| ())
        })();
        self.status = match result {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        };
        ctx.request_repaint();
    }

    pub(super) fn tick_preview(&mut self, ctx: &egui::Context) {
        let execution = &mut self.document.execution;
        if execution
            .authoring_preview_status()
            .is_some_and(|status| status.playing)
        {
            match execution.tick_authoring_preview(host_timestamp(ctx)) {
                Ok(status) => request_preview_wake(ctx, status),
                Err(error) => self.status = error.to_string(),
            }
        }
    }

    fn toggle_preview_playback(&mut self, ctx: &egui::Context, playing: bool) {
        let execution = &mut self.document.execution;
        let result = if playing {
            execution.pause_authoring_preview(host_timestamp(ctx))
        } else {
            execution.play_authoring_preview()
        };
        match result {
            Ok(status) => {
                self.status.clear();
                request_preview_wake(ctx, status);
                ctx.request_repaint();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn preview_space_shortcut(&mut self, ctx: &egui::Context, mut armed: bool) {
        let focused = ctx.memory(|memory| memory.focused());
        if self.gesture.is_some()
            || !focused.is_none_or(|id| id == Self::canvas_id() || Some(id) == self.motion.scrubber)
        {
            return;
        }
        let toggle = ctx.input_mut(|input| {
            // Holding Space still enables panning. A pointer press or release
            // in the same frame also disqualifies the tap.
            let idle = !input.pointer.any_down()
                && !input.pointer.any_pressed()
                && !input.pointer.any_released()
                && input.modifiers == Modifiers::NONE;
            armed &= idle;
            let mut toggle = false;
            input.events.retain(|event| {
                let Event::Key {
                    key: Key::Space,
                    modifiers: Modifiers::NONE,
                    pressed,
                    repeat,
                    ..
                } = event
                else {
                    return true;
                };
                if !pressed {
                    toggle |= std::mem::take(&mut armed);
                } else if !repeat {
                    armed = idle;
                }
                false
            });
            toggle
        });
        self.motion.space_playback_armed = armed;
        if toggle {
            if let Some(status) = self.document.execution.authoring_preview_status() {
                self.toggle_preview_playback(ctx, status.playing);
            }
        }
    }

    fn start_endpoint(&mut self, ctx: &egui::Context, track: Option<DeclaredAnimation>) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.tool = Tool::Select;
        self.status.clear();
        self.motion.endpoint = Some(Endpoint {
            track,
            steps: Vec2::ZERO,
        });
        ctx.memory_mut(|memory| memory.request_focus(Self::canvas_id()));
        ctx.request_repaint();
    }

    pub(super) fn place_endpoint(&mut self, pointer: Pos2) {
        if let Some(point) = self.canvas.point(pointer) {
            self.commit_endpoint(Some(point));
        }
    }

    pub(super) fn endpoint_shortcuts(&mut self, ctx: &egui::Context) {
        let Some(endpoint) = self.motion.endpoint.as_mut() else {
            return;
        };
        if self.gesture.is_some()
            || !ctx.memory(|memory| memory.focused().is_none_or(|id| id == Self::canvas_id()))
        {
            return;
        }
        let apply = ctx.input_mut(|input| {
            for (key, direction) in NUDGE_DIRECTIONS {
                endpoint.steps +=
                    direction * input.count_and_consume_key(Modifiers::NONE, key) as f32;
            }
            input.consume_key(Modifiers::NONE, Key::Enter) && endpoint.steps != Vec2::ZERO
        });
        if apply {
            self.commit_endpoint(None);
            ctx.request_repaint();
        }
    }

    fn commit_endpoint(&mut self, point: Option<Vec2>) {
        let Some((object, endpoint)) = self.selected.as_ref().zip(self.motion.endpoint.take())
        else {
            return;
        };
        let result = (|| {
            let scene = self.document.execution.scene();
            let start = scene.authored(object)?.transform.translation;
            let from = (start.x, start.y);
            let (timing, keyboard_target) = endpoint.timing_and_destination(from)?;
            let to = if let Some(point) = point {
                let center = scene.effective_layout(object)?.center;
                (
                    from.0 + f64::from(point.x) - center.0,
                    from.1 + f64::from(point.y) - center.1,
                )
            } else {
                keyboard_target
            };
            if let Some(track) = endpoint.track {
                self.document.edit_animation(&track, timing, Some(to))
            } else {
                self.document
                    .add_animation(object, PlanarAnimation::Move { from, to }, timing)
                    .map(|()| true)
            }
        })();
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
        let Some(endpoint) = self.motion.endpoint.as_ref() else {
            return;
        };
        let center = Vec2::new(layout.center.0 as f32, layout.center.1 as f32);
        let Some(start) = self.canvas.project(rect, center) else {
            return;
        };
        let target = if endpoint.steps == Vec2::ZERO {
            ui.ctx()
                .pointer_hover_pos()
                .filter(|position| rect.contains(*position))
        } else {
            self.selected.as_ref().and_then(|object| {
                let authored = self.document.execution.scene().authored(object).ok()?;
                let from = (
                    authored.transform.translation.x,
                    authored.transform.translation.y,
                );
                let (_, (x, y)) = endpoint.timing_and_destination(from).ok()?;
                let offset = Vec2::new((x - from.0) as f32, (y - from.1) as f32);
                self.canvas.project(rect, center + offset)
            })
        };
        let Some(target) = target else {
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
        self.motion.scrubber = None;
        if self.label.is_some() {
            return;
        }
        let preview = self.document.execution.authoring_preview_status();
        if self.selected.is_none() && preview.is_none() {
            return;
        }
        egui::Area::new(egui::Id::unique("animation controls"))
            .anchor(Align2::CENTER_BOTTOM, egui::vec2(0.0, -78.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(5))
                    .show(ui, |ui| {
                        if let Some(status) = preview {
                            self.preview_controls(ui, status);
                        } else if self.group_draft.is_some() {
                            // A queued Apply must not activate the selection toolbar after Escape.
                            ui.push_id("grouping", |ui| self.grouping_controls(ui));
                        } else if self.point_edit.is_some() {
                            ui.push_id("point editing", |ui| self.point_controls(ui));
                        } else if self.motion.endpoint.is_some() {
                            ui.horizontal(|ui| {
                                let close = theme::describe(
                                    ui.add(theme::icon(theme::CLOSE)),
                                    "Cancel Move destination",
                                    None,
                                );
                                if close.clicked() {
                                    self.cancel_gesture(NativePointerCancellation::Cancelled);
                                }
                                ui.label("Click to place, or use arrow keys and Enter");
                            });
                        } else if let Some(object) = self.selected.clone() {
                            ui.horizontal(|ui| self.selected_motion_controls(ui, &object));
                        }
                    });
            });
    }

    fn selected_motion_controls(&mut self, ui: &mut egui::Ui, object: &Mobject) {
        if let Some(kind) = self.document.label_kind(object) {
            let edit = ui.add(theme::icon(theme::TEXT));
            if theme::describe(edit, kind.edit_action(), None).clicked() {
                self.start_label_edit(object);
                return;
            }
        }
        if let Some(path) = self.document.vector_path(object) {
            let edit = ui.add_enabled(self.gesture.is_none(), theme::icon(theme::PATH));
            if theme::describe(edit, "Edit path points", None).clicked() {
                self.begin_path_edit(ui.ctx(), object, path);
                return;
            }
        }
        if let Some(connection) = self.document.connection_anchors(object) {
            let edit = ui.add_enabled(self.gesture.is_none(), theme::icon(theme::EDIT));
            if theme::describe(edit, "Edit connector anchors", None).clicked() {
                self.begin_connection_edit(ui.ctx(), connection);
                return;
            }
        }
        if self.document.is_connector_line(object) {
            return;
        }
        let scene = self.document.execution.scene();
        let tracks = scene.planar_tracks(object).unwrap_or_default();
        let (menu, _) = egui::containers::menu::MenuButton::from_button(theme::primary_icon(
            theme::ANIMATE,
            ui.visuals(),
        ))
        .ui(ui, |ui| {
            ui.set_min_width(112.0);
            let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
            let menu_item = |label| egui::Button::new((label, egui::Atom::grow()));
            if ui.add_sized(size, menu_item("Reveal")).clicked() {
                ui.close();
                let result = self
                    .document
                    .add_animation(object, PlanarAnimation::Reveal, FIRST_ACTION)
                    .map(|()| true);
                self.animation_result(result);
            }
            if ui.add_sized(size, menu_item("Move")).clicked() {
                ui.close();
                self.start_endpoint(ui.ctx(), None);
            }
        });
        theme::describe(menu, "Animate", None);
        if self.document.is_root_object(object) {
            let copy = ui.add_enabled(self.gesture.is_none(), theme::icon(theme::COPY));
            if theme::describe_shortcut(copy, "Duplicate object", None, DUPLICATE).clicked() {
                self.duplicate_selection();
            }
            if self.document.root_member_count() >= 2 {
                let group = ui.add_enabled(self.gesture.is_none(), theme::icon(theme::GROUP));
                if theme::describe(group, "Select objects to group", None).clicked() {
                    self.begin_grouping(object);
                }
            }
        }
        let timeline_open = self.panel_open(Panel::Timeline, ui.ctx());
        if !tracks.is_empty()
            && theme::describe(
                ui.add(
                    theme::icon(theme::TIMELINE)
                        .selected(timeline_open)
                        .frame_when_inactive(timeline_open),
                ),
                "Timeline",
                Some(timeline_open),
            )
            .clicked()
        {
            self.set_panel_open(Panel::Timeline, !timeline_open, ui.ctx());
        }
    }

    fn preview_controls(&mut self, ui: &mut egui::Ui, status: AuthoringPreviewStatus) {
        let compact = ui.ctx().content_rect().width() < TWO_ROW_TOOLBAR_WIDTH;
        if compact {
            ui.horizontal(|ui| self.preview_buttons(ui, status));
            if self.preview_open() {
                ui.horizontal(|ui| self.preview_scrubber(ui, status.duration, 96.0));
            }
        } else {
            ui.horizontal(|ui| {
                self.preview_buttons(ui, status);
                if self.preview_open() {
                    ui.separator();
                    self.preview_scrubber(ui, status.duration, 130.0);
                }
            });
        }
    }

    fn preview_buttons(&mut self, ui: &mut egui::Ui, status: AuthoringPreviewStatus) {
        if theme::describe(ui.add(theme::icon(theme::CLOSE)), "Return to layout", None).clicked() {
            self.leave_preview(ui.ctx());
            return;
        }
        ui.separator();
        let (glyph, name) = if status.playing {
            (theme::PAUSE, "Pause preview")
        } else {
            (theme::PLAY, "Play preview")
        };
        let play = ui.add(theme::primary_icon(glyph, ui.visuals()));
        if theme::describe_shortcut(play, name, None, PLAYBACK_SPACE).clicked() {
            self.toggle_preview_playback(ui.ctx(), status.playing);
        }
        if theme::describe(ui.add(theme::icon(theme::START)), "Preview start", None).clicked() {
            self.seek_preview(ui.ctx(), 0.0);
        }
        if theme::describe(ui.add(theme::icon(theme::END)), "Preview end", None).clicked() {
            self.seek_preview(ui.ctx(), status.duration);
        }
    }

    fn preview_scrubber(&mut self, ui: &mut egui::Ui, duration: f64, width: f32) {
        let mut time = self.document.execution.session().frame().time;
        ui.spacing_mut().slider_width = width;
        let visuals = ui.visuals_mut();
        let rail = visuals.widgets.inactive.bg_fill;
        visuals.widgets.inactive.bg_fill = rail.lerp_to_gamma(visuals.weak_text_color(), 0.62);
        let slider = ui.add(
            egui::Slider::new(&mut time, 0.0..=duration)
                .suffix(format!(" / {}", time_label(duration)))
                .text("Preview"),
        );
        self.motion.scrubber = Some(slider.id);
        ui.ctx().accesskit_node_builder(slider.id, |node| {
            node.set_keyboard_shortcut(PLAYBACK_SPACE.logical_key.name());
        });
        if slider.changed() {
            self.seek_preview(ui.ctx(), time);
        }
    }

    pub(super) fn timeline_shortcuts(&mut self, ctx: &egui::Context) -> bool {
        let rows = &self.motion.timeline_rows;
        let Some(index) = ctx
            .memory(|memory| memory.focused())
            .and_then(|focused| rows.iter().position(|row| row.widget == focused))
        else {
            return false;
        };
        let (remove, destination, take_direction) = ctx.input_mut(|input| {
            let mut remove = false;
            input.events.retain(|event| {
                if let Event::Key {
                    key: Key::Delete | Key::Backspace,
                    modifiers: Modifiers::NONE,
                    pressed: true,
                    repeat,
                    ..
                } = event
                {
                    remove |= !repeat;
                    return false;
                }
                true
            });
            let up = input.count_and_consume_key(Modifiers::NONE, Key::ArrowUp);
            let down = input.count_and_consume_key(Modifiers::NONE, Key::ArrowDown);
            let left = input.consume_key(Modifiers::NONE, Key::ArrowLeft);
            let right = input.consume_key(Modifiers::NONE, Key::ArrowRight);
            let first = input.consume_key(Modifiers::NONE, Key::Home);
            let last = input.consume_key(Modifiers::NONE, Key::End);
            let destination = if first {
                0
            } else if last {
                rows.len() - 1
            } else {
                index
                    .saturating_add_signed(down as isize - up as isize)
                    .min(rows.len() - 1)
            };
            (remove, destination, up != 0 || down != 0 || left || right)
        });
        if take_direction {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        if remove {
            self.remove_focused_action(ctx, index);
        } else if destination != index {
            self.focus_timeline_row(ctx, Some(rows[destination]));
        }
        true
    }

    fn remove_focused_action(&mut self, ctx: &egui::Context, index: usize) {
        let Some(object) = self.selected.as_ref() else {
            return;
        };
        let rows = &self.motion.timeline_rows;
        let node = rows[index].track;
        let next = rows
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|i| rows.get(i)));
        let next = next.copied();
        let result = self
            .document
            .execution
            .scene()
            .planar_tracks(object)
            .map_err(SceneEditError::from)
            .and_then(|tracks| {
                tracks
                    .iter()
                    .find(|track| track.node_id() == node)
                    .map_or(Ok(false), |track| self.document.remove_animation(track))
            });
        if matches!(result, Ok(true)) {
            self.focus_timeline_row(ctx, next);
        }
        self.animation_result(result);
    }

    fn focus_timeline_row(&mut self, ctx: &egui::Context, row: Option<TimelineRow>) {
        self.motion.reveal_row = row.map(|row| row.widget);
        let focus = self.motion.reveal_row.unwrap_or_else(Self::canvas_id);
        ctx.memory_mut(|memory| memory.request_focus(focus));
        #[cfg(target_arch = "wasm32")]
        crate::web_accessibility::request_focus(ctx, focus);
        ctx.request_repaint();
    }

    pub(super) fn timeline(&mut self, ui: &mut egui::Ui) {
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
        if tracks.is_empty() {
            ui.label("Add a Reveal or Move from Animate.");
            return;
        }
        let lanes = tracks
            .into_iter()
            .map(|track| {
                track
                    .planar_track()
                    .map(|(timing, endpoint)| (track, timing, endpoint.is_some()))
            })
            .collect::<Result<Vec<_>, _>>();
        let mut lanes = match lanes {
            Ok(lanes) => lanes,
            Err(error) => {
                ui.label(error.to_string());
                return;
            }
        };
        lanes.sort_by(|(_, left, _), (_, right, _)| left.start_time.total_cmp(&right.start_time));
        let end = lanes
            .iter()
            .map(|(_, timing, _)| timing.start_time + timing.duration)
            .fold(0.0, f64::max);
        let active = lanes
            .iter()
            .position(|(track, _, _)| Some(track.node_id()) == self.motion.inspected_track)
            .unwrap_or(0);
        let mut next = active;
        timeline_ruler(ui, end);
        for (index, (track, timing, has_endpoint)) in lanes.iter().enumerate() {
            let node = track.node_id();
            let name = if *has_endpoint { "Move" } else { "Reveal" };
            let row = timeline_bar(ui, node, name, *timing, end, index == active);
            self.motion.timeline_rows.push(TimelineRow {
                widget: row.id,
                track: node,
            });
            if self.motion.reveal_row == Some(row.id) {
                row.scroll_to_me(None);
                self.motion.reveal_row = None;
                next = index;
            } else if row.clicked() {
                next = index;
            }
        }
        ui.separator();
        let (track, timing, has_endpoint) = &lanes[active];
        ui.push_id(egui::IdSalt::new((track.node_id(), "details")), |ui| {
            self.track_controls(ui, track, *timing, *has_endpoint);
        });
        // Draw the outgoing inspector before switching so its field can
        // commit on focus loss in the same frame.
        self.motion.inspected_track = Some(lanes[next].0.node_id());
        if next != active {
            ui.ctx().request_repaint();
        }
    }

    fn track_controls(
        &mut self,
        ui: &mut egui::Ui,
        track: &DeclaredAnimation,
        timing: TrackTiming,
        has_endpoint: bool,
    ) {
        let action = if has_endpoint { "Move" } else { "Reveal" };
        let mut updated = timing;
        egui::Grid::new("action timing")
            .num_columns(2)
            .spacing(egui::vec2(12.0, 7.0))
            .show(ui, |ui| {
                for (label, value) in [
                    ("Start", &mut updated.start_time),
                    ("Duration", &mut updated.duration),
                ] {
                    match time_field(ui, action, label, *value) {
                        Ok(Some(seconds)) => *value = seconds,
                        Ok(None) => {}
                        Err(_) => {
                            self.status =
                                format!("Enter {action} {} in seconds.", label.to_lowercase())
                        }
                    }
                    ui.end_row();
                }
                const EASING: [(RateFunction, &str); 5] = [
                    (RateFunction::Linear, "Linear"),
                    (RateFunction::Smooth, "Smooth"),
                    (RateFunction::EaseInSine, "Sine in"),
                    (RateFunction::EaseOutSine, "Sine out"),
                    (RateFunction::EaseInOutSine, "Sine in/out"),
                ];
                if let Some((_, name)) = EASING.iter().find(|(rate, _)| *rate == timing.easing) {
                    let label = ui.label("Timing curve");
                    let response = egui::ComboBox::from_id_salt("easing")
                        .width(98.0)
                        .selected_text(*name)
                        .show_ui(ui, |ui| {
                            for (easing, name) in EASING {
                                if ui.selectable_label(easing == timing.easing, name).clicked() {
                                    ui.close();
                                    updated.easing = easing;
                                }
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(format!("{action} easing"))
                    });
                    ui.end_row();
                }
            });
        if updated != timing {
            let result = self.document.edit_animation(track, updated, None);
            self.animation_result(result);
        }
        ui.horizontal(|ui| {
            if has_endpoint && ui.button("Change destination").clicked() {
                self.start_endpoint(ui.ctx(), Some(track.clone()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let remove = ui.add(theme::icon(theme::DELETE));
                if theme::describe(remove, &format!("Remove {action}"), None).clicked() {
                    let result = self.document.remove_animation(track);
                    self.animation_result(result);
                }
            });
        });
    }
}

fn time_label(seconds: f64) -> String {
    if (0.01..1000.0).contains(&seconds) {
        format!("{seconds:.2} s")
    } else {
        format!("{seconds:.2e} s")
    }
}

fn timeline_ruler(ui: &mut egui::Ui, end: f64) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), Sense::hover());
    let text_color = ui.visuals().weak_text_color();
    let font = egui::FontId::monospace(11.0);
    ui.painter().text(
        Pos2::new(rect.left() + AXIS_LEFT, rect.center().y),
        Align2::LEFT_CENTER,
        "0 s",
        font.clone(),
        text_color,
    );
    ui.painter().text(
        Pos2::new(rect.right() - AXIS_RIGHT, rect.center().y),
        Align2::RIGHT_CENTER,
        time_label(end),
        font,
        text_color,
    );
}

fn timeline_bar(
    ui: &mut egui::Ui,
    track: SemanticNodeId,
    name: &str,
    timing: TrackTiming,
    end: f64,
    active: bool,
) -> egui::Response {
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 36.0));
    // Preserve focus when an edit changes where the action appears in the list.
    let id = ui.scope_id().with(("timeline action", track));
    let response = ui.interact(rect, id, Sense::click());
    let finish = timing.start_time + timing.duration;
    let label = format!("{name} action, {} to {finish} seconds", timing.start_time);
    let response = theme::describe(response, &label, Some(active));
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_keyboard_shortcut("ArrowUp ArrowDown Home End Delete Backspace");
    });
    let visuals = ui.visuals();
    let style = ui.style().interact(&response);
    let fill = if active {
        visuals.selection.bg_fill
    } else if response.hovered() {
        style.weak_bg_fill
    } else {
        visuals.window_fill
    };
    let focus = if response.has_focus() {
        visuals.selection.stroke
    } else {
        egui::Stroke::NONE
    };
    let painter = ui.painter();
    painter.rect(rect, 10.0, fill, focus, StrokeKind::Inside);
    painter.text(
        Pos2::new(rect.left() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        egui::TextStyle::Body.resolve(ui.style()),
        visuals.text_color(),
    );
    let axis = rect.left() + AXIS_LEFT..=rect.right() - AXIS_RIGHT;
    let y = rect.center().y;
    painter.hline(axis.clone(), y, visuals.window_stroke);
    let start = egui::lerp(axis.clone(), (timing.start_time / end) as f32);
    let start = start.min(axis.end() - 2.0);
    let finish = egui::lerp(axis, (finish / end) as f32).max(start + 2.0);
    let bar = Rect::from_min_max(Pos2::new(start, y - 5.0), Pos2::new(finish, y + 5.0));
    painter.rect_filled(bar, 3.0, visuals.selection.stroke.color);
    response
}

fn time_field(
    ui: &mut egui::Ui,
    action: &str,
    label: &str,
    seconds: f64,
) -> Result<Option<f64>, std::num::ParseFloatError> {
    let name = ui.label(format!("{label} (s)"));
    let id = ui.scope_id().with(label);
    let mut text = ui
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| seconds.to_string());
    let cancelled = ui.memory(|memory| memory.has_focus(id))
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let edit = egui::TextEdit::singleline(&mut text)
        .id(id)
        .desired_width(98.0);
    let mut filter = edit.get_event_filter();
    filter.escape = true;
    let field = ui.add(edit.event_filter(filter)).labelled_by(name.id);
    ui.ctx().accesskit_node_builder(field.id, |node| {
        node.set_label(format!("{action} {} (s)", label.to_lowercase()))
    });
    if cancelled {
        field.surrender_focus();
        ui.data_mut(|data| data.remove::<String>(id));
        ui.ctx().request_repaint();
    } else if field.lost_focus() {
        ui.data_mut(|data| data.remove::<String>(id));
        return text.trim().parse().map(Some);
    } else if field.changed() {
        ui.data_mut(|data| data.insert_temp(id, text));
    }
    Ok(None)
}

fn host_timestamp(ctx: &egui::Context) -> f64 {
    ctx.input(|input| input.time * 1000.0)
}

fn request_preview_wake(ctx: &egui::Context, status: AuthoringPreviewStatus) {
    match status.wake.timeline() {
        TimelineWakeState::Continuous => ctx.request_repaint(),
        TimelineWakeState::Deadline(time) => {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                (time - status.time).clamp(0.0, 3600.0),
            ));
        }
        TimelineWakeState::Quiescent => {}
    }
}
