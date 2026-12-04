use eframe::egui;
use noon::Mobject;
use noon_core::{Color, NativePointerCancellation, SemanticAuthoredText, Vec2};

use super::{Editor, Tool, TWO_ROW_TOOLBAR_WIDTH};
use crate::theme;

const LABEL_INK: Color = Color::from_hex(0x7D7497);
pub(crate) const EDIT_LABEL: &str = "Edit label";
const APPLY: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);

pub(super) struct LabelDraft {
    object: Option<Mobject>,
    anchor: Vec2,
    text: String,
    focus_on_open: bool,
}

pub(super) fn is_label(object: &Mobject) -> bool {
    object
        .state()
        .is_ok_and(|state| matches!(state.authored_text(), Some(SemanticAuthoredText::Plain(_))))
}

impl Editor {
    pub(super) fn start_label(&mut self, anchor: Vec2) {
        self.begin_label(None, anchor, String::new());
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
        let Some(text) = self.document.editable_label(object) else {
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
            Vec2::new(layout.center.0 as f32, layout.center.1 as f32),
            text.to_string(),
        );
    }

    fn begin_label(&mut self, object: Option<Mobject>, anchor: Vec2, text: String) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.rename = None;
        self.status.clear();
        self.label = Some(LabelDraft {
            object,
            anchor,
            text,
            focus_on_open: true,
        });
    }

    fn apply_label(&mut self) {
        let Some(draft) = self.label.take() else {
            return;
        };
        if draft.text.trim().is_empty() {
            self.label = Some(draft);
            return;
        }
        if let Some(object) = &draft.object {
            match self.document.edit_label(object, &draft.text) {
                Ok(changed) => {
                    if changed {
                        self.python = None;
                    }
                    self.status.clear();
                }
                Err(error) => {
                    self.status = error.to_string();
                    self.label = Some(draft);
                }
            }
        } else {
            match self
                .document
                .add_label(&draft.text, draft.anchor, LABEL_INK)
            {
                Ok(object) => {
                    self.select(Some(object));
                    self.tool = Tool::Select;
                    self.python = None;
                    self.refresh_drag_targets();
                }
                Err(error) => {
                    self.status = error.to_string();
                    self.label = Some(draft);
                }
            }
        }
    }

    pub(super) fn label_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.label = None;
        }
    }

    pub(super) fn label_editor(&mut self, ctx: &egui::Context) {
        if self.replacement.is_some() {
            return;
        }
        let Some(draft) = &mut self.label else {
            return;
        };
        let keyboard_apply = ctx.input_mut(|input| input.focused && input.consume_shortcut(&APPLY));
        let bounds = ctx.content_rect();
        let width = 228.0_f32.min(bounds.width() - 52.0).max(80.0);
        let top = bounds.top()
            + if bounds.width() < TWO_ROW_TOOLBAR_WIDTH {
                128.0
            } else {
                80.0
            };
        let anchor = self
            .canvas
            .project_on_surface(draft.anchor)
            .unwrap_or(bounds.center());
        let position = egui::pos2(
            (anchor.x - width * 0.5).clamp(
                bounds.left() + 12.0,
                (bounds.right() - width - 27.0).max(bounds.left() + 12.0),
            ),
            (anchor.y + 14.0).clamp(top, (bounds.bottom() - 150.0).max(top)),
        );
        let (apply, cancel) = egui::Area::new(egui::Id::unique("label draft"))
            .fixed_pos(position)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let label = ui.label("Label text");
                        let field = ui
                            .add(
                                egui::TextEdit::multiline(&mut draft.text)
                                    .desired_width(width)
                                    .desired_rows(2),
                            )
                            .labelled_by(label.id);
                        if std::mem::take(&mut draft.focus_on_open) {
                            field.request_focus();
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ready = !draft.text.trim().is_empty();
                            let button = if ready {
                                theme::primary_icon(theme::CONFIRM, ui.visuals())
                            } else {
                                theme::icon(theme::CONFIRM)
                            };
                            let apply = theme::describe_shortcut(
                                ui.add_enabled(ready, button),
                                "Apply label",
                                None,
                                APPLY,
                            )
                            .clicked();
                            let cancel = theme::describe(
                                ui.add(theme::icon(theme::CLOSE)),
                                "Cancel label",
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
        }
    }
}
