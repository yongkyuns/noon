mod text_input;

use eframe::egui;
use noon::Mobject;
use noon_core::{NativePointerCancellation, Vec2};
use text_input::TextDraft;

use super::{Editor, Tool, COMPACT_PANEL_TOP, DEFAULT_INK, TWO_ROW_TOOLBAR_WIDTH};
use crate::document::LabelKind;
use crate::theme;

const APPLY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);

pub(super) struct LabelDraft {
    object: Option<Mobject>,
    kind: LabelKind,
    anchor: Vec2,
    input: TextDraft,
    focus_on_open: bool,
}

pub(super) fn is_label(object: &Mobject) -> bool {
    object
        .state()
        .is_ok_and(|state| state.authored_text().is_some())
}

impl Editor {
    pub(super) fn start_label(&mut self, anchor: Vec2) {
        self.begin_label(None, LabelKind::Plain, anchor, String::new());
    }

    pub(super) fn label_at(&mut self, pointer: egui::Pos2) {
        match self.canvas.pick(&self.document, pointer) {
            Ok(target) => {
                if let Some(object) = target
                    .and_then(|id| self.document.drawing_object(id))
                    .filter(is_label)
                {
                    self.select(Some(object.clone()));
                    self.start_label_edit(&object);
                } else if let Some(anchor) = self.canvas.point(pointer) {
                    self.start_label(anchor);
                }
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    pub(super) fn start_label_edit(&mut self, object: &Mobject) {
        let Some((kind, text)) = self
            .document
            .label_kind(object)
            .zip(self.document.editable_label(object))
        else {
            self.status = "This label is not editable in the current view.".to_owned();
            return;
        };
        let layout = match self.document.execution.scene().effective_layout(object) {
            Ok(layout) => layout,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        self.begin_label(
            Some(object.clone()),
            kind,
            Vec2::new(layout.center.0 as f32, layout.center.1 as f32),
            text.to_string(),
        );
    }

    fn begin_label(
        &mut self,
        object: Option<Mobject>,
        kind: LabelKind,
        anchor: Vec2,
        text: String,
    ) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.rename = None;
        self.status.clear();
        self.label = Some(LabelDraft {
            object,
            kind,
            anchor,
            input: TextDraft::new(text),
            focus_on_open: true,
        });
    }

    fn apply_label(&mut self) {
        let Some(mut draft) = self.label.take() else {
            return;
        };
        let text = draft.input.text();
        if text.trim().is_empty() {
            self.label = Some(draft);
            return;
        }
        if let Some(object) = &draft.object {
            match self.document.edit_label(object, text) {
                Ok(changed) => {
                    if changed {
                        self.python = None;
                    }
                    self.status.clear();
                }
                Err(error) => {
                    self.status = error.to_string();
                    draft.focus_on_open = true;
                    self.label = Some(draft);
                }
            }
        } else {
            match self
                .document
                .add_label(draft.kind, text, draft.anchor, DEFAULT_INK)
            {
                Ok(object) => {
                    self.select(Some(object));
                    self.tool = Tool::Select;
                    self.python = None;
                    self.refresh_drag_targets();
                }
                Err(error) => {
                    self.status = error.to_string();
                    draft.focus_on_open = true;
                    self.label = Some(draft);
                }
            }
        }
    }

    pub(super) fn label_editor(&mut self, ctx: &egui::Context) {
        if self.drawing_dialog.is_some() {
            return;
        }
        let Some(draft) = &mut self.label else {
            return;
        };
        let field_id = egui::Id::unique("label draft text");
        let edit_frame = draft.input.begin_edit(ctx, field_id);
        let composing = edit_frame.composing;
        let (keyboard_apply, keyboard_cancel) = ctx.input_mut(|input| {
            let apply = input.focused && input.consume_shortcut(&APPLY);
            let cancel =
                input.focused && input.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            // Candidate confirmation and its key can arrive in the same frame.
            (apply && !composing, cancel && !composing)
        });
        if keyboard_cancel {
            self.label = None;
            self.status.clear();
            return;
        }
        let bounds = ctx.content_rect();
        let width = 228.0_f32.min(bounds.width() - 52.0).max(80.0);
        let top = bounds.top()
            + if bounds.width() < TWO_ROW_TOOLBAR_WIDTH {
                COMPACT_PANEL_TOP
            } else {
                80.0
            };
        let anchor = self
            .canvas
            .project_on_surface(draft.anchor)
            .unwrap_or(bounds.center());
        let choose_kind = cfg!(feature = "equations") && draft.object.is_none();
        let max_height = if choose_kind { 190.0 } else { 150.0 };
        let position = egui::pos2(
            (anchor.x - width * 0.5).clamp(
                bounds.left() + 12.0,
                (bounds.right() - width - 27.0).max(bounds.left() + 12.0),
            ),
            (anchor.y + 14.0).clamp(top, (bounds.bottom() - max_height).max(top)),
        );
        let (apply, cancel) = egui::Area::new(egui::Id::unique("label draft"))
            .fixed_pos(position)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_width(width);
                        #[cfg(feature = "equations")]
                        if choose_kind {
                            let mut equation = draft.kind == LabelKind::Equation;
                            if ui.checkbox(&mut equation, "Math equation").changed() {
                                draft.kind = if equation {
                                    LabelKind::Equation
                                } else {
                                    LabelKind::Plain
                                };
                                draft.focus_on_open = true;
                            }
                        }
                        let (caption, hint) = match draft.kind {
                            LabelKind::Plain => ("Label text", ""),
                            #[cfg(feature = "equations")]
                            LabelKind::Equation => ("Equation (Typst)", "frac(x, 2)"),
                            #[cfg(feature = "equations")]
                            LabelKind::Typst => ("Typst source", ""),
                        };
                        let label = ui.label(caption);
                        let field = draft
                            .input
                            .show(ui, edit_frame, |text| {
                                egui::TextEdit::multiline(text)
                                    .desired_width(width)
                                    .desired_rows(2)
                                    .hint_text(hint)
                            })
                            .labelled_by(label.id);
                        if std::mem::take(&mut draft.focus_on_open) {
                            field.request_focus();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ready = !composing && !draft.input.text().trim().is_empty();
                            let button = if ready {
                                theme::primary_icon(theme::CONFIRM, ui.visuals())
                            } else {
                                theme::icon(theme::CONFIRM)
                            };
                            let apply = theme::describe_shortcut(
                                ui.add_enabled(ready, button),
                                &format!("Apply {}", draft.kind.name()),
                                None,
                                APPLY,
                            )
                            .clicked();
                            let cancel = theme::describe(
                                ui.add(theme::icon(theme::CLOSE)),
                                &format!("Cancel {}", draft.kind.name()),
                                None,
                            )
                            .clicked();
                            (apply, cancel)
                        })
                        .inner
                    })
                    .inner
            })
            .inner;
        if apply || keyboard_apply {
            self.apply_label();
        } else if cancel {
            self.label = None;
            self.status.clear();
        }
    }
}
