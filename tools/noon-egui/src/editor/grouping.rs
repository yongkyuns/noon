use eframe::egui;
use noon::Mobject;
use noon_core::NativePointerCancellation;

use super::{Editor, Tool};
use crate::theme;

impl Editor {
    pub(super) fn begin_grouping(&mut self, object: &Mobject) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.tool = Tool::Select;
        self.rename = None;
        self.status.clear();
        self.group_draft = Some(vec![object.clone()]);
    }

    pub(super) fn cancel_grouping(&mut self) {
        self.group_draft = None;
        self.status.clear();
    }

    pub(super) fn toggle_group_member(&mut self, object: Mobject) {
        if !self.document.is_root_object(&object) {
            self.status = "Choose a top-level object.".to_owned();
            return;
        }
        if let Some(members) = &mut self.group_draft {
            if let Some(index) = members.iter().position(|member| *member == object) {
                members.remove(index);
            } else {
                members.push(object);
            }
            self.status.clear();
        }
    }

    pub(super) fn grouping_controls(&mut self, ui: &mut egui::Ui) {
        let Some(members) = &self.group_draft else {
            return;
        };
        let count = members.len();
        ui.horizontal(|ui| {
            let cancel = ui.add(theme::icon(theme::CLOSE));
            if theme::describe(cancel, "Cancel grouping", None).clicked() {
                self.cancel_grouping();
                return;
            }
            ui.label(if count < 2 {
                "Choose adjacent objects".to_owned()
            } else {
                format!("{count} selected")
            });
            let button = if count >= 2 {
                theme::primary_icon(theme::GROUP, ui.visuals())
            } else {
                theme::icon(theme::GROUP)
            };
            let apply = ui.add_enabled(count >= 2, button);
            if theme::describe(apply, "Group selected objects", None).clicked() {
                match self
                    .document
                    .group(self.group_draft.as_deref().unwrap_or_default())
                {
                    Ok(_) => {
                        self.group_draft = None;
                        self.python = None;
                        self.refresh_drag_targets();
                        if self.status.is_empty() {
                            self.status = format!("Grouped {count} objects.");
                        }
                    }
                    Err(error) => self.status = error.to_string(),
                }
            }
        });
    }
}
