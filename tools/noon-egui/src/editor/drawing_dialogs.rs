use eframe::egui;
use noon::{SceneFileError, TextAuthoringError};

use super::{save_project, Document, Editor, ProjectFile, SaveDestination};

pub(super) enum DrawingDialog {
    Open(Document, ProjectFile),
    Recover(Document),
    OpenFailed(OpenFailure, Option<String>),
    PreservedRecovery,
}

pub(super) struct OpenFailure {
    detail: String,
    guidance: &'static str,
}

impl OpenFailure {
    pub(super) fn read(detail: String) -> Self {
        Self {
            detail,
            guidance: "Try opening another saved .noon copy.",
        }
    }

    fn project(error: SceneFileError) -> Self {
        let (detail, guidance) = match error {
            SceneFileError::Version(version) => (
                format!("This drawing uses format version {version}."),
                "Open it in a Sketch build that supports this format.",
            ),
            SceneFileError::Unsupported("the file requires Typst support") => (
                "This drawing contains a Typst equation.".into(),
                "Open it in a Sketch build with equations enabled.",
            ),
            SceneFileError::Text(TextAuthoringError::FontUnavailable(family)) => (
                format!("The font {family} is unavailable."),
                "Ask for a copy saved with a bundled font such as Arimo.",
            ),
            SceneFileError::Format(_) => {
                return Self::read("The drawing data is incomplete or malformed.".into());
            }
            error => return Self::read(error.to_string()),
        };
        Self { detail, guidance }
    }

    fn message(&self) -> String {
        format!("{} {}", self.detail, self.guidance)
    }
}

pub(super) fn prepare_project(bytes: &[u8]) -> Result<Document, OpenFailure> {
    let mut document = Document::open_project(bytes).map_err(OpenFailure::project)?;
    document
        .refresh_drag_targets()
        .map_err(|error| OpenFailure::read(error.to_string()))?;
    Ok(document)
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Dismiss,
    Replace,
    SaveCopy,
    DiscardRecovery,
}

impl Editor {
    pub(super) fn check_recovery(&mut self) {
        let result = self
            .recovery
            .load()
            .map_err(OpenFailure::read)
            .and_then(|bytes| bytes.as_deref().map(prepare_project).transpose());
        match result {
            Ok(Some(mut document)) => {
                document.mark_recovered();
                self.present_drawing_dialog(DrawingDialog::Recover(document));
            }
            Ok(None) => {}
            Err(failure) => {
                self.recovery.preserve_unreadable(failure.message());
                self.present_drawing_dialog(DrawingDialog::PreservedRecovery);
            }
        }
    }

    pub(super) fn present_drawing_dialog(&mut self, dialog: DrawingDialog) {
        self.drawing_dialog = Some(dialog);
        self.focus_drawing_dialog = true;
    }

    fn copy_recovery(&self) -> Result<Option<ProjectFile>, String> {
        let bytes = self
            .recovery
            .load()?
            .ok_or("The recovery copy is no longer available.")?;
        save_project(
            &ProjectFile::named("recovered.noon"),
            &bytes,
            SaveDestination::Current,
        )
    }

    pub(super) fn show_drawing_dialog(&mut self, ctx: &egui::Context) {
        let Some(drawing) = &self.drawing_dialog else {
            return;
        };
        let (heading, message, actions): (&str, String, &[(&str, Action)]) = match drawing {
            DrawingDialog::Open(..) => (
                "Open another drawing?",
                "The current drawing has unsaved changes.".into(),
                &[
                    ("Keep editing", Action::Dismiss),
                    ("Discard changes and open", Action::Replace),
                ],
            ),
            DrawingDialog::Recover(_) => (
                "Recover your drawing?",
                "Sketch saved a copy of your unsaved edits.".into(),
                &[
                    ("Restore drawing", Action::Replace),
                    ("Discard recovery copy", Action::DiscardRecovery),
                ],
            ),
            DrawingDialog::OpenFailed(failure, name) => (
                "Could not open drawing",
                match name {
                    Some(name) => format!("{name}\n{}", failure.message()),
                    None => failure.message(),
                },
                &[("Done", Action::Dismiss)],
            ),
            DrawingDialog::PreservedRecovery => (
                "Could not restore drawing",
                format!(
                    "{}\n\nAutomatic recovery is paused. Save new work from the folder menu.",
                    self.recovery.preserved_reason().unwrap_or_default()
                ),
                &[
                    ("Keep recovery copy", Action::Dismiss),
                    (
                        if cfg!(target_arch = "wasm32") {
                            "Download recovery copy"
                        } else {
                            "Save recovery copy…"
                        },
                        Action::SaveCopy,
                    ),
                    ("Discard recovery copy", Action::DiscardRecovery),
                ],
            ),
        };
        let width = (ctx.content_rect().width() - 68.0).clamp(144.0, 348.0);
        let accessible_message = format!("{heading}. {message}");
        let mut focus = self.focus_drawing_dialog;
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme()))
            .inner_margin(20)
            .corner_radius(20);
        let dialog = egui::Modal::new(egui::Id::unique("drawing dialog"))
            .frame(frame)
            .show(ctx, |ui| {
                ctx.accesskit_node_builder(ui.unique_id(), |node| {
                    node.set_role(egui::accesskit::Role::Dialog);
                    node.set_modal();
                    node.set_label(heading);
                });
                ui.set_width(width);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                ui.heading(heading);
                ui.label(&message);
                ui.add_space(4.0);
                let mut selected = None;
                ui.horizontal_wrapped(|ui| {
                    for (index, &(label, action)) in actions.iter().enumerate() {
                        let button =
                            ui.add(egui::Button::new(label).min_size(egui::vec2(44.0, 44.0)));
                        if index == 0 {
                            ctx.accesskit_node_builder(button.id, |node| {
                                node.set_description(accessible_message.clone());
                            });
                            if focus && ui.is_visible() {
                                ctx.memory_mut(|memory| memory.request_focus(button.id));
                                focus = false;
                            }
                        }
                        if button.clicked() {
                            selected = Some(action);
                        }
                    }
                });
                selected
            });
        self.focus_drawing_dialog = focus;
        let action = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(Action::Dismiss));
        match action {
            Some(Action::SaveCopy) => {
                match self.copy_recovery() {
                    Ok(Some(file)) => {
                        self.status = if cfg!(target_arch = "wasm32") {
                            format!("Download requested for {}.", file.name)
                        } else {
                            format!("Saved {}.", file.name)
                        };
                    }
                    Ok(None) => return,
                    Err(error) => self.status = format!("Could not save recovery copy. {error}"),
                }
                self.drawing_dialog = None;
            }
            Some(Action::DiscardRecovery) => {
                let result = if matches!(drawing, DrawingDialog::PreservedRecovery) {
                    self.recovery.discard_preserved()
                } else {
                    self.recovery.clear()
                };
                if let Err(error) = result {
                    self.status = format!("Could not remove the recovery copy. {error}");
                }
                self.drawing_dialog = None;
            }
            Some(Action::Replace) => match self.drawing_dialog.take() {
                Some(DrawingDialog::Open(document, file)) => self.replace_document(document, file),
                Some(DrawingDialog::Recover(document)) => {
                    self.replace_document(document, ProjectFile::named("recovered.noon"));
                }
                _ => {}
            },
            Some(Action::Dismiss) => self.drawing_dialog = None,
            None => return,
        }
        ctx.memory_mut(|memory| memory.request_focus(Self::canvas_id()));
        #[cfg(target_arch = "wasm32")]
        crate::web_accessibility::request_focus(ctx, Self::canvas_id());
        ctx.request_repaint();
    }
}
