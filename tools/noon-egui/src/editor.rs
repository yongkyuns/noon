use eframe::egui::{
    self, Align2, Button, Color32, Key, PointerButton, Pos2, Rect, Stroke, StrokeKind,
};
use noon::{EffectiveMobjectLayout, Mobject};
use noon_core::{
    Color, NativePointerCancellation, SemanticPaint, StoredGeometry, Vec2, DEFAULT_FRAME_HEIGHT,
    DEFAULT_FRAME_WIDTH,
};

mod grouping;
mod label;
pub(crate) use label::EDIT_LABEL;
mod motion;
mod points;
mod stroke;
use label::LabelDraft;
use motion::Motion;
use points::PointEdit;
use stroke::StrokeSamples;

use crate::{
    canvas::Canvas,
    document::{Document, HistoryDirection, Shape},
    files::{pick_project, save_project, save_python, ProjectPicker},
    recovery::Recovery,
    theme,
};

const UNDO: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Z);
const REDO: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
    Key::Z,
);
const DUPLICATE: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, Key::D);
const NUDGE_STEP: f64 = 0.1;
const TWO_ROW_TOOLBAR_WIDTH: f32 = 488.0;
const COMPACT_PANEL_TOP: f32 = 142.0;
const DEFAULT_INK: Color = Color::from_hex(0x7D7497);

const PALETTE: [(&str, Color); 4] = [
    ("Iris", Color::from_hex(0x738DFF)),
    ("Mint", Color::from_hex(0x58CCB5)),
    ("Honey", Color::from_hex(0xF0B963)),
    ("Rose", Color::from_hex(0xEC82AB)),
];

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Select,
    Draw(Shape),
    Freehand,
    Text,
    Hand,
}

impl Tool {
    const BUTTONS: [(Self, &'static str, Key, char); 6] = [
        (Self::Select, "Select", Key::V, theme::SELECT),
        (
            Self::Draw(Shape::Rectangle),
            "Rectangle",
            Key::R,
            theme::RECTANGLE,
        ),
        (Self::Draw(Shape::Circle), "Circle", Key::C, theme::CIRCLE),
        (Self::Freehand, "Freehand", Key::P, theme::FREEHAND),
        (Self::Text, "Text", Key::T, theme::TEXT),
        (Self::Hand, "Pan view", Key::H, theme::HAND),
    ];

    fn cursor(self) -> egui::CursorIcon {
        match self {
            Self::Select => egui::CursorIcon::Default,
            Self::Draw(_) | Self::Freehand | Self::Text => egui::CursorIcon::Crosshair,
            Self::Hand => egui::CursorIcon::Grab,
        }
    }
}

enum Gesture {
    Draw {
        shape: Shape,
        start: Vec2,
        end: Vec2,
    },
    Freehand(StrokeSamples),
    PointDrag {
        handle: usize,
        origin: Vec2,
        offset: Vec2,
    },
    Move {
        previous: Pos2,
    },
    Pan {
        button: PointerButton,
        previous: Pos2,
    },
}

enum PendingDrawing {
    Open(Document, String),
    Recover(Document),
}

pub(crate) struct Editor {
    document: Document,
    canvas: Canvas,
    tool: Tool,
    gesture: Option<Gesture>,
    selected: Option<Mobject>,
    group_draft: Option<Vec<Mobject>>,
    point_edit: Option<PointEdit>,
    label: Option<LabelDraft>,
    fill: usize,
    sketch: bool,
    scene_open: bool,
    rename: Option<String>,
    properties_open: bool,
    source_open: bool,
    fit_requested: bool,
    focus_canvas: bool,
    motion: Motion,
    python: Option<Result<String, String>>,
    output: String,
    project_name: String,
    project_picker: Option<ProjectPicker>,
    replacement: Option<PendingDrawing>,
    recovery: Recovery,
    status: String,
}

impl Editor {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .ok_or("Noon Sketch requires a WGPU device")?;
        theme::configure(&cc.egui_ctx);
        let mut editor = Self {
            document: Document::new()?,
            canvas: Canvas::new(gpu),
            tool: Tool::Draw(Shape::Rectangle),
            gesture: None,
            selected: None,
            group_draft: None,
            point_edit: None,
            label: None,
            fill: 0,
            sketch: true,
            scene_open: false,
            rename: None,
            properties_open: false,
            source_open: false,
            fit_requested: true,
            focus_canvas: false,
            motion: Motion::default(),
            python: None,
            output: "diagram.py".into(),
            project_name: "drawing.noon".into(),
            project_picker: None,
            replacement: None,
            recovery: Recovery::new(),
            status: String::new(),
        };
        match editor
            .recovery
            .load()
            .and_then(|bytes| bytes.as_deref().map(prepare_project).transpose())
        {
            Ok(Some(mut project)) => {
                project.mark_recovered();
                editor.replacement = Some(PendingDrawing::Recover(project));
            }
            Ok(None) => {}
            Err(error) => editor.status = format!("Could not read the recovery copy. {error}"),
        }
        Ok(editor)
    }

    fn cancel_gesture(&mut self, reason: NativePointerCancellation) {
        if let Err(error) = self.canvas.cancel_drag(&mut self.document, reason) {
            self.status = error.to_string();
        }
        self.gesture = None;
        self.group_draft = None;
        self.motion.endpoint = None;
    }

    fn change_tool(&mut self, tool: Tool) {
        if self.tool != tool {
            self.cancel_gesture(NativePointerCancellation::Cancelled);
            self.label = None;
            self.point_edit = None;
            self.tool = tool;
        }
    }

    fn select(&mut self, selected: Option<Mobject>) {
        if self.selected != selected {
            self.motion.endpoint = None;
            self.rename = None;
            self.point_edit = None;
            self.status.clear();
        }
        self.selected = selected;
        if let Some(SemanticPaint::Solid(color)) = self
            .selected
            .as_ref()
            .and_then(|object| object.state().ok())
            .and_then(|state| state.style.fill)
        {
            if let Some(fill) = PALETTE.iter().position(|(_, entry)| *entry == color) {
                self.fill = fill;
            }
        }
    }

    fn delete_selection(&mut self) {
        let Some(object) = self
            .selected
            .clone()
            .filter(|object| self.document.is_root_object(object))
        else {
            return;
        };
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        match self.document.remove(&object) {
            Ok(true) => {
                self.select(None);
                self.python = None;
                self.refresh_drag_targets();
            }
            Ok(false) => {}
            Err(error) => self.status = error.to_string(),
        }
    }

    fn duplicate_selection(&mut self) {
        let Some(source) = self
            .selected
            .as_ref()
            .filter(|object| self.document.is_root_object(object))
        else {
            return;
        };
        match self.document.duplicate(source) {
            Ok(copy) => {
                self.change_tool(Tool::Select);
                self.select(Some(copy));
                self.python = None;
                self.refresh_drag_targets();
                if self.status.is_empty() {
                    self.status = "Drag or use arrow keys to place the copy.".to_owned();
                }
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn selected_shortcuts(&mut self, ctx: &egui::Context) {
        if self.selected.is_none() || self.tool != Tool::Select || self.gesture.is_some() {
            return;
        }
        let mut duplicate = false;
        let mut motion = Vec2::ZERO;
        ctx.input_mut(|input| {
            input.events.retain(|event| {
                let egui::Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    repeat,
                    ..
                } = event
                else {
                    return true;
                };
                if *key == DUPLICATE.logical_key && *modifiers == DUPLICATE.modifiers {
                    duplicate |= !repeat;
                    return false;
                }
                if *modifiers != egui::Modifiers::NONE {
                    return true;
                }
                let direction = match key {
                    Key::ArrowLeft => Vec2::new(-1.0, 0.0),
                    Key::ArrowRight => Vec2::new(1.0, 0.0),
                    Key::ArrowDown => Vec2::new(0.0, -1.0),
                    Key::ArrowUp => Vec2::new(0.0, 1.0),
                    _ => return true,
                };
                if !repeat {
                    motion += direction;
                }
                false
            });
        });
        if duplicate {
            self.duplicate_selection();
        }
        if let Some(object) = self.selected.as_ref().filter(|_| motion != Vec2::ZERO) {
            match self.document.nudge(
                object,
                f64::from(motion.x) * NUDGE_STEP,
                f64::from(motion.y) * NUDGE_STEP,
            ) {
                Ok(true) => {
                    self.python = None;
                    self.status.clear();
                }
                Ok(false) => {}
                Err(error) => self.status = error.to_string(),
            }
        }
    }

    fn step_history(&mut self, direction: HistoryDirection) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.rename = None;
        match self.document.step_history(direction) {
            Ok(Some(kind)) => {
                self.point_edit = None;
                let selected = self
                    .selected
                    .as_ref()
                    .and_then(|object| self.document.drawing_object(object.node_id()));
                self.select(selected);
                self.python = None;
                self.status.clear();
                if kind.changes_membership() {
                    self.refresh_drag_targets();
                }
            }
            Ok(None) => {}
            Err(error) => self.status = error.to_string(),
        }
    }

    fn refresh_drag_targets(&mut self) {
        self.status = self
            .document
            .refresh_drag_targets()
            .err()
            .map_or_else(String::new, |error| error.to_string());
    }

    fn begin_open(&mut self, ctx: &egui::Context) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        match pick_project(ctx) {
            Ok(picker) => self.project_picker = Some(picker),
            Err(error) => self.status = error,
        }
    }

    fn receive_open(&mut self) {
        let Some(result) = self.project_picker.as_ref().and_then(ProjectPicker::take) else {
            return;
        };
        self.project_picker = None;
        let opened = result.and_then(|file| {
            file.map(|file| prepare_project(&file.bytes).map(|document| (document, file.name)))
                .transpose()
        });
        match opened {
            Ok(Some((document, name))) if self.document.is_dirty() => {
                self.replacement = Some(PendingDrawing::Open(document, name))
            }
            Ok(Some((document, name))) => self.replace_document(document, name),
            Ok(None) => {}
            Err(error) => self.status = format!("Could not open drawing. {error}"),
        }
    }

    fn replace_document(&mut self, document: Document, name: String) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.label = None;
        self.select(None);
        self.python = None;
        self.canvas.reset_document();
        self.document = document;
        self.fit_requested = true;
        self.tool = Tool::Select;
        self.status = if self.document.is_dirty() {
            "Restored the recovery copy.".to_owned()
        } else {
            match self.recovery.clear() {
                Ok(()) => format!("Opened {name}."),
                Err(error) => format!("Opened {name}. Could not remove the recovery copy. {error}"),
            }
        };
        self.recovery.follow(&self.document);
        self.project_name = name;
    }

    fn save_drawing(&mut self) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        let bytes = match self.document.project_bytes() {
            Ok(bytes) => bytes,
            Err(error) => {
                self.status = format!("Could not save drawing. {error}");
                return;
            }
        };
        #[cfg(target_arch = "wasm32")]
        let recovery = self.recovery.flush_with_bytes(&self.document, Some(&bytes));
        match save_project(&self.project_name, &bytes) {
            Ok(Some(name)) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.document.mark_saved();
                    self.status = format!("Saved {name}.");
                }
                #[cfg(target_arch = "wasm32")]
                {
                    self.status = format!("Download requested for {name}.");
                    if let Err(error) = recovery {
                        self.status
                            .push_str(&format!(" Could not update the recovery copy. {error}"));
                    }
                }
                self.project_name = name;
            }
            Ok(None) => {}
            Err(error) => self.status = format!("Could not save drawing. {error}"),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn flush_recovery(&mut self) -> Result<(), String> {
        self.recovery.flush(&self.document)
    }

    fn replace_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.replacement else {
            return;
        };
        let recovering = matches!(pending, PendingDrawing::Recover(_));
        let (heading, message, cancel, accept) = if recovering {
            (
                "Recover your drawing?",
                "Sketch saved a copy of your unsaved edits.",
                "Discard recovery copy",
                "Restore drawing",
            )
        } else {
            (
                "Open another drawing?",
                "The current drawing has unsaved changes.",
                "Keep editing",
                "Discard changes and open",
            )
        };
        let dialog = egui::Modal::new(egui::Id::unique("replace drawing")).show(ctx, |ui| {
            ui.heading(heading);
            ui.label(message);
            ui.horizontal(|ui| (ui.button(cancel).clicked(), ui.button(accept).clicked()))
                .inner
        });
        let (cancelled, accepted) = dialog.inner;
        if accepted {
            match self.replacement.take() {
                Some(PendingDrawing::Open(document, name)) => self.replace_document(document, name),
                Some(PendingDrawing::Recover(document)) => {
                    self.replace_document(document, "recovered.noon".to_owned())
                }
                None => {}
            }
            ctx.request_repaint();
        } else if cancelled || dialog.should_close() {
            self.replacement = None;
            if recovering && cancelled {
                if let Err(error) = self.recovery.clear() {
                    self.status = format!("Could not remove the recovery copy. {error}");
                }
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| {
            !input.focused || input.events.contains(&egui::Event::WindowFocused(false))
        }) {
            self.cancel_gesture(NativePointerCancellation::FocusLost);
            return;
        }
        let (touch_cancelled, pointer_gone) = ctx.input(|input| {
            let touch_cancelled = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Touch {
                        phase: egui::TouchPhase::Cancel,
                        ..
                    }
                )
            });
            let pointer_gone = !input.pointer.any_released()
                && input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::PointerGone));
            (touch_cancelled, pointer_gone)
        });
        if touch_cancelled {
            self.cancel_gesture(NativePointerCancellation::CaptureLost);
            // A cancelled touch has no paired primary-button release. Clear
            // egui's local contact so later presses can acquire the canvas.
            ctx.stop_dragging();
            ctx.input_mut(|input| input.pointer = Default::default());
            return;
        }
        if self.gesture.is_some() && pointer_gone {
            self.cancel_gesture(NativePointerCancellation::CaptureLost);
            return;
        }
        let plain = |key| ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        if self.replacement.is_none() && self.rename.is_some() && plain(Key::Escape) {
            self.rename = None;
            return;
        }
        if self.replacement.is_none() && self.label.is_some() {
            self.label_shortcuts(ctx);
            return;
        }
        if self.replacement.is_some() || ctx.text_edit_focused() || egui::Popup::is_any_open(ctx) {
            return;
        }
        if self.preview_open() {
            if plain(Key::Escape) {
                self.leave_preview(ctx);
            } else if plain(Key::H) {
                self.change_tool(Tool::Hand);
            }
            return;
        }
        if self.motion.endpoint.is_some() {
            if plain(Key::Escape) {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
            }
            return;
        }
        if self.group_draft.is_some() {
            if plain(Key::Escape) {
                self.cancel_grouping();
            }
            return;
        }
        if ctx.input_mut(|input| input.consume_shortcut(&REDO)) {
            self.step_history(HistoryDirection::Redo);
        } else if ctx.input_mut(|input| input.consume_shortcut(&UNDO)) {
            self.step_history(HistoryDirection::Undo);
        }
        if plain(Key::Escape) {
            if self.gesture.is_some() {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
            } else if self.point_edit.is_some() {
                self.point_edit = None;
            } else {
                self.select(None);
            }
        }
        if self.point_edit.is_some() {
            return;
        }
        if plain(Key::Delete) || plain(Key::Backspace) {
            self.delete_selection();
        }
        for (tool, _, key, _) in Tool::BUTTONS {
            if plain(key) {
                self.change_tool(tool);
            }
        }
        self.selected_shortcuts(ctx);
    }

    fn floating_controls(&mut self, ctx: &egui::Context) {
        let width = ctx.content_rect().width();
        let separate_workspace = width < TWO_ROW_TOOLBAR_WIDTH;
        egui::Area::new(egui::Id::unique("tools"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if width < 450.0 {
                                ui.spacing_mut().item_spacing.x = 4.0;
                            }
                            for (tool, label, key, glyph) in Tool::BUTTONS {
                                let selected = self.tool == tool;
                                let button = theme::icon(glyph)
                                    .selected(selected)
                                    .frame_when_inactive(selected);
                                let control = theme::describe_shortcut(
                                    ui.add_enabled(
                                        !self.preview_open() || tool == Tool::Hand,
                                        button,
                                    ),
                                    label,
                                    Some(selected),
                                    egui::KeyboardShortcut::new(egui::Modifiers::NONE, key),
                                );
                                if control.enabled() {
                                    ui.painter().text(
                                        control.rect.right_bottom() - egui::vec2(5.0, 3.0),
                                        Align2::RIGHT_BOTTOM,
                                        key.name(),
                                        egui::FontId::monospace(10.5),
                                        ui.visuals().weak_text_color(),
                                    );
                                }
                                if control.clicked() {
                                    self.change_tool(tool);
                                }
                            }
                            if !separate_workspace {
                                ui.separator();
                                self.workspace_controls(ui);
                            }
                        });
                    });
            });
        if separate_workspace {
            egui::Area::new(egui::Id::unique("workspace controls"))
                .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 76.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| ui.horizontal(|ui| self.workspace_controls(ui)));
                });
        }

        egui::Area::new(egui::Id::unique("navigation"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if self.document.has_history()
                                && !self.preview_open()
                                && self.label.is_none()
                            {
                                self.history_button(ui, HistoryDirection::Undo);
                                self.history_button(ui, HistoryDirection::Redo);
                            }
                            if theme::describe(ui.add(theme::icon(theme::FIT)), "Fit frame", None)
                                .clicked()
                            {
                                self.cancel_gesture(NativePointerCancellation::Cancelled);
                                self.fit_requested = true;
                                ctx.request_repaint();
                            }
                        });
                    });
            });
        if !self.status.is_empty() {
            let narrow = ctx.content_rect().width() < 570.0;
            let (corner, offset) = if narrow {
                (
                    Align2::CENTER_TOP,
                    egui::vec2(
                        0.0,
                        if separate_workspace {
                            COMPACT_PANEL_TOP
                        } else {
                            83.0
                        },
                    ),
                )
            } else {
                (Align2::LEFT_BOTTOM, egui::vec2(14.0, -14.0))
            };
            egui::Area::new(egui::Id::unique("status"))
                .anchor(corner, offset)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width((ctx.content_rect().width() - 40.0).max(0.0));
                        ui.label(&self.status);
                    });
                });
        }
    }

    fn workspace_controls(&mut self, ui: &mut egui::Ui) {
        let (view, _) = egui::containers::menu::MenuButton::from_button(theme::icon(theme::PANELS))
            .ui(ui, |ui| {
                if ui
                    .checkbox(&mut self.focus_canvas, "Focus canvas")
                    .changed()
                {
                    ui.close();
                }
                ui.separator();
                let timeline_available = self.timeline_available(ui.ctx());
                ui.add_enabled_ui(!self.focus_canvas, |ui| {
                    for (open, label) in [
                        (&mut self.scene_open, "Scene"),
                        (&mut self.properties_open, "Properties"),
                        (&mut self.source_open, "Source"),
                    ] {
                        if ui.checkbox(open, label).changed() {
                            ui.close();
                        }
                    }
                    if timeline_available
                        && ui
                            .checkbox(&mut self.motion.timeline_open, "Timeline")
                            .changed()
                    {
                        ui.close();
                    }
                });
            });
        theme::describe(view, "View", None);
        self.file_menu(ui);
        let can_preview = !self.preview_open()
            && self.gesture.is_none()
            && self.label.is_none()
            && self.rename.is_none()
            && self.group_draft.is_none()
            && self.point_edit.is_none()
            && self.motion.endpoint.is_none();
        let preview = ui.add_enabled(can_preview, theme::icon(theme::PLAY));
        if theme::describe(preview, "Preview drawing", None).clicked() {
            self.enter_preview(ui.ctx());
        }
    }

    fn file_menu(&mut self, ui: &mut egui::Ui) {
        let (files, _) = egui::containers::menu::MenuButton::from_button(theme::icon(
            theme::FOLDER,
        ))
        .ui(ui, |ui| {
            if ui
                .add_enabled(self.project_picker.is_none(), Button::new("Open drawing…"))
                .clicked()
            {
                ui.close();
                self.begin_open(ui.ctx());
            }
            let label = if cfg!(target_arch = "wasm32") {
                "Download drawing"
            } else {
                "Save drawing…"
            };
            if ui.button(label).clicked() {
                ui.close();
                self.save_drawing();
            }
            if self.document.is_dirty() {
                ui.separator();
                ui.label("Unsaved changes");
            }
        });
        theme::describe(files, "Drawing files", None);
    }

    fn history_button(&mut self, ui: &mut egui::Ui, direction: HistoryDirection) {
        let (glyph, verb, shortcut) = match direction {
            HistoryDirection::Undo => (theme::UNDO, "Undo", UNDO),
            HistoryDirection::Redo => (theme::REDO, "Redo", REDO),
        };
        let edit = self.document.history_kind(direction);
        let label = edit.map_or_else(
            || verb.to_owned(),
            |kind| format!("{verb} {}", kind.label()),
        );
        let response = ui.add_enabled(edit.is_some(), theme::icon(glyph));
        if theme::describe_shortcut(response, &label, None, shortcut).clicked() {
            self.step_history(direction);
        }
    }

    fn scene_panel(&mut self, ui: &mut egui::Ui) {
        let can_edit = self.gesture.is_none();
        let mut selected = None;
        let objects = match self.document.canvas_objects() {
            Ok(objects) => objects,
            Err(error) => {
                ui.label(error.to_string());
                return;
            }
        };
        if objects.is_empty() {
            ui.label("No objects yet");
        } else {
            let row_height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().max_height(260.0).show_rows(
                ui,
                row_height,
                objects.len(),
                |ui, range| {
                    for index in range {
                        let object = &objects[index];
                        let current = self
                            .group_draft
                            .as_ref()
                            .map_or(self.selected.as_ref() == Some(object), |draft| {
                                draft.contains(object)
                            });
                        let available = can_edit
                            && (self.group_draft.is_none() || self.document.is_root_object(object));
                        let label = self
                            .document
                            .execution
                            .scene()
                            .authored_name(object.into())
                            .ok()
                            .flatten()
                            .map(|name| name.to_string())
                            .unwrap_or_else(|| format!("{} {}", object_kind(object), index + 1));
                        if ui
                            .add_enabled(available, Button::new(label).selected(current))
                            .clicked()
                        {
                            selected = Some(object.clone());
                        }
                    }
                },
            );
        }
        if let Some(object) = selected {
            if self.group_draft.is_some() {
                self.toggle_group_member(object);
            } else {
                self.select(Some(object));
            }
        }
        if can_edit
            && self.group_draft.is_none()
            && self.point_edit.is_none()
            && self.motion.endpoint.is_none()
            && ui.is_enabled()
        {
            self.scene_object_controls(ui);
        }
    }

    fn scene_object_controls(&mut self, ui: &mut egui::Ui) {
        let Some(object) = self.selected.clone() else {
            return;
        };
        ui.separator();
        let opening = self.rename.is_none();
        if opening {
            let [earlier, later] = self.document.adjacent_placements(&object);
            let (rename, placement) = ui
                .horizontal(|ui| {
                    let edit = ui.add(theme::icon(theme::EDIT));
                    let rename = theme::describe(edit, "Rename object", None).clicked();
                    let mut placement = None;
                    for (target, glyph, label) in [
                        (earlier, theme::UP, "Move earlier in scene order"),
                        (later, theme::DOWN, "Move later in scene order"),
                    ] {
                        let button = ui.add_enabled(target.is_some(), theme::icon(glyph));
                        if theme::describe(button, label, None).clicked() {
                            placement = target;
                        }
                    }
                    (rename, placement)
                })
                .inner;
            if let Some(placement) = placement {
                match self.document.reorder(&object, placement) {
                    Ok(changed) => {
                        if changed {
                            self.python = None;
                        }
                        self.status.clear();
                    }
                    Err(error) => self.status = error.to_string(),
                }
                return;
            }
            if !rename {
                return;
            }
            match self
                .document
                .execution
                .scene()
                .authored_name((&object).into())
            {
                Ok(name) => {
                    self.rename = Some(name.map_or_else(String::new, |name| name.to_string()))
                }
                Err(error) => {
                    self.status = error.to_string();
                    return;
                }
            }
        }
        let name = self.rename.as_mut().expect("open name editor has a draft");
        let id = ui.make_persistent_id("scene object name");
        let enter = ui.memory(|memory| memory.has_focus(id))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Enter));
        let field = ui.add(
            egui::TextEdit::singleline(name)
                .id(id)
                .desired_width(170.0)
                .hint_text("Object name"),
        );
        if opening {
            field.request_focus();
            ui.ctx().request_repaint();
        }
        let (apply, cancel) = ui
            .horizontal(|ui| {
                let apply = ui.add(theme::primary_icon(theme::CONFIRM, ui.visuals()));
                let apply = theme::describe(apply, "Apply name", None).clicked();
                let cancel = ui.add(theme::icon(theme::CLOSE));
                let cancel = theme::describe(cancel, "Cancel rename", None).clicked();
                (apply, cancel)
            })
            .inner;
        if cancel {
            self.rename = None;
        } else if apply || enter {
            match self.document.rename(&object, name) {
                Ok(changed) => {
                    self.rename = None;
                    if changed {
                        self.python = None;
                    }
                    self.status.clear();
                }
                Err(error) => self.status = error.to_string(),
            }
        }
    }

    fn properties(&mut self, ui: &mut egui::Ui) {
        let current = self.selected.as_ref().map_or(Some(self.fill), |object| {
            let state = object.state().ok()?;
            let SemanticPaint::Solid(fill) = state.style.fill? else {
                return None;
            };
            PALETTE.iter().position(|(_, color)| *color == fill)
        });
        let mut chosen = None;
        let label = ui.label(self.selected.as_ref().map_or_else(
            || "New shape fill".to_owned(),
            |object| format!("{} fill", object_kind(object)),
        ));
        egui::ComboBox::from_id_salt("shape-fill")
            .width(116.0)
            .selected_text(current.map_or("Custom", |index| PALETTE[index].0))
            .show_ui(ui, |ui| {
                for (index, (name, color)) in PALETTE.iter().enumerate() {
                    let rgb =
                        [color.red, color.green, color.blue].map(|v| (255.0 * v).round() as u8);
                    let swatch = egui::Atom::paint(egui::vec2(14.0, 14.0), move |ui, args| {
                        ui.painter().circle(
                            args.rect.center(),
                            6.0,
                            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                            ui.visuals().window_stroke,
                        );
                    });
                    if ui
                        .add(Button::selectable(current == Some(index), (swatch, *name)))
                        .clicked()
                    {
                        chosen = Some(index);
                        ui.close();
                    }
                }
            })
            .response
            .labelled_by(label.id);
        if let Some(index) = chosen.filter(|index| Some(*index) != current) {
            let changed = self.selected.as_ref().map_or(Ok(false), |object| {
                self.document.set_fill(object, PALETTE[index].1)
            });
            match changed {
                Ok(changed) => {
                    self.fill = index;
                    if changed {
                        self.python = None;
                    }
                    self.status.clear();
                }
                Err(error) => self.status = error.to_string(),
            }
        }
        let delete = theme::icon(theme::DELETE).shortcut_text("Del");
        let deletable = self
            .selected
            .as_ref()
            .is_some_and(|object| self.document.is_root_object(object));
        let response = ui.add_enabled(deletable, delete);
        if theme::describe(response, "Delete object", None).clicked() {
            self.delete_selection();
        }
        ui.separator();
        ui.checkbox(&mut self.sketch, "Hand-drawn outline for new shapes");
    }

    fn source(&mut self, ui: &mut egui::Ui) {
        let output = self.python.get_or_insert_with(|| {
            self.document
                .execution
                .scene()
                .to_authoring_python()
                .map_err(|error| error.to_string())
        });
        let python = match output.as_deref() {
            Ok(python) => python,
            Err(error) => {
                ui.label(error.as_str());
                return;
            }
        };
        ui.horizontal_wrapped(|ui| {
            if theme::describe(ui.add(theme::icon(theme::COPY)), "Copy Python", None).clicked() {
                ui.ctx().copy_text(python.to_owned());
            }
            let is_web = cfg!(target_arch = "wasm32");
            ui.add(
                egui::TextEdit::singleline(&mut self.output)
                    .desired_width(122.0)
                    .hint_text(if is_web { "File name" } else { "Output path" }),
            );
            let label = if is_web { "Download .py" } else { "Save .py" };
            let glyph = if is_web { theme::DOWNLOAD } else { theme::SAVE };
            if theme::describe(ui.add(theme::icon(glyph)), label, None).clicked() {
                let destination = self.output.trim();
                self.status = match save_python(destination, python) {
                    Ok(()) if is_web => "Download requested.".to_owned(),
                    Ok(()) => format!("Saved {destination}."),
                    Err(error) => error,
                };
            }
        });
        egui::ScrollArea::both().show(ui, |ui| {
            ui.add(
                egui::Label::new(egui::RichText::new(python).monospace())
                    .extend()
                    .selectable(true),
            );
        });
    }

    fn select_at(&mut self, pointer: Pos2, modifiers: egui::Modifiers, drag: bool) -> bool {
        match self
            .canvas
            .press(&mut self.document, pointer, modifiers, drag)
        {
            Ok(target) => {
                let object = target.and_then(|id| self.document.drawing_object(id));
                if self.group_draft.is_some() {
                    if let Some(object) = object {
                        self.toggle_group_member(object);
                    }
                    return true;
                }
                self.select(object);
                if self.document.execution.session().translation_drag_active() {
                    self.gesture = Some(Gesture::Move { previous: pointer });
                }
                true
            }
            Err(error) => {
                self.status = error.to_string();
                false
            }
        }
    }

    fn canvas_input(&mut self, response: &egui::Response) {
        let (pointer, press, modifiers, space) = response.ctx.input(|input| {
            (
                input.pointer.interact_pos(),
                input.pointer.press_origin(),
                input.modifiers,
                input.key_down(Key::Space),
            )
        });
        let Some(pointer) = pointer else {
            if self.gesture.is_some() {
                self.cancel_gesture(NativePointerCancellation::CaptureLost);
            }
            return;
        };
        let pan_mode =
            self.tool == Tool::Hand || space && !response.ctx.egui_wants_keyboard_input();
        let origin = press.unwrap_or(pointer);
        let primary = PointerButton::Primary;
        let middle = PointerButton::Middle;
        if response.drag_started_by(middle) || pan_mode && response.drag_started_by(primary) {
            self.gesture = Some(Gesture::Pan {
                button: if response.drag_started_by(middle) {
                    middle
                } else {
                    primary
                },
                previous: origin,
            });
        } else if !pan_mode && self.label.is_some() {
            return;
        } else if !pan_mode && self.point_edit.is_some() {
            if response.drag_started_by(primary) {
                self.begin_point_drag(origin);
            }
        } else if !pan_mode && self.group_draft.is_some() {
            if response.clicked_by(primary) {
                self.select_at(pointer, modifiers, false);
                return;
            }
        } else if !pan_mode && self.motion.endpoint.is_some() {
            if response.clicked_by(primary) || response.drag_stopped_by(primary) {
                self.place_endpoint(pointer);
            }
            return;
        } else if !self.preview_open() && response.drag_started_by(primary) {
            match self.tool {
                Tool::Draw(shape) => {
                    if let (Some(start), Some(end)) =
                        (self.canvas.point(origin), self.canvas.point(pointer))
                    {
                        self.gesture = Some(Gesture::Draw { shape, start, end });
                    }
                }
                Tool::Freehand => {
                    self.gesture = Some(Gesture::Freehand(StrokeSamples::new(origin)));
                }
                Tool::Select => {
                    self.select_at(origin, modifiers, true);
                    // The effective publication may change on press. Consume
                    // subsequent movement against the newly rendered receipt.
                    response.ctx.request_repaint();
                    return;
                }
                Tool::Hand | Tool::Text => {}
            }
        }
        let Some(gesture) = self.gesture.take() else {
            if !self.preview_open()
                && !pan_mode
                && self.point_edit.is_none()
                && response.clicked_by(primary)
            {
                match self.tool {
                    Tool::Select => {
                        if self.select_at(pointer, modifiers, false)
                            && response.double_clicked_by(primary)
                        {
                            if let Some(label) = self.selected.clone().filter(label::is_label) {
                                self.start_label_edit(&label);
                            }
                        }
                    }
                    Tool::Text => self.label_at(pointer),
                    _ => {}
                }
            }
            if response.hovered() {
                let (zoom, scroll) = response
                    .ctx
                    .input(|input| (input.zoom_delta(), input.smooth_scroll_delta.y));
                let factor = if zoom != 1.0 {
                    1.0 / f64::from(zoom)
                } else {
                    (-f64::from(scroll) / 500.0).exp()
                };
                if factor != 1.0 {
                    if let Err(error) = self.canvas.zoom(&mut self.document, pointer, factor) {
                        self.status = error.to_string();
                    }
                }
            }
            return;
        };
        let button = match gesture {
            Gesture::Pan { button, .. } => button,
            _ => primary,
        };
        let released = response
            .ctx
            .input(|input| input.pointer.button_released(button));
        let held = response
            .ctx
            .input(|input| input.pointer.button_down(button));
        if !held && !released {
            self.cancel_gesture(NativePointerCancellation::CaptureLost);
            return;
        }
        match gesture {
            Gesture::Freehand(stroke) => {
                self.freehand_input(stroke, &response.ctx, pointer, released)
            }
            Gesture::PointDrag { handle, origin, .. } => {
                self.drag_point(handle, origin, pointer, released)
            }
            Gesture::Draw { shape, start, end } => {
                let end = self.canvas.point(pointer).unwrap_or(end);
                if released {
                    match self.document.add_shape(
                        shape,
                        start,
                        end,
                        PALETTE[self.fill].1,
                        self.sketch,
                    ) {
                        Ok(Some(object)) => {
                            self.select(Some(object));
                            self.tool = Tool::Select;
                            self.python = None;
                            self.refresh_drag_targets();
                        }
                        Ok(None) => {}
                        Err(error) => self.status = error.to_string(),
                    }
                } else {
                    self.gesture = Some(Gesture::Draw { shape, start, end });
                }
            }
            Gesture::Move { previous } => {
                if !released && pointer == previous {
                    self.gesture = Some(gesture);
                    return;
                }
                match self
                    .canvas
                    .drag(&mut self.document, pointer, modifiers, released)
                {
                    Ok(committed) => {
                        if committed {
                            self.python = None;
                            self.status.clear();
                        }
                        if !released {
                            self.gesture = Some(Gesture::Move { previous: pointer });
                        }
                    }
                    Err(error) => {
                        self.cancel_gesture(NativePointerCancellation::Cancelled);
                        self.status = error.to_string();
                    }
                }
            }
            Gesture::Pan { previous, .. } => {
                let delta = pointer - previous;
                if delta != egui::Vec2::ZERO {
                    if let Err(error) = self.canvas.pan(&mut self.document, delta) {
                        self.status = error.to_string();
                    }
                }
                if !released {
                    self.gesture = Some(Gesture::Pan {
                        button,
                        previous: pointer,
                    });
                }
            }
        }
    }

    fn outline(&self, ui: &egui::Ui, rect: Rect, start: Vec2, end: Vec2) {
        if let (Some(a), Some(b)) = (
            self.canvas.project(rect, start),
            self.canvas.project(rect, end),
        ) {
            ui.painter().rect_stroke(
                Rect::from_two_pos(a, b).expand(3.0),
                3.0,
                ui.visuals().selection.stroke,
                StrokeKind::Outside,
            );
        }
    }

    fn prepare_view(
        &mut self,
        rect: Rect,
        scale: f32,
        fill: Color32,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if self.fit_requested {
            self.fit_requested = false;
            self.document
                .execution
                .session_mut()
                .reset_inspection_view()?;
            self.canvas.render(&mut self.document, rect, scale, fill)?;
            let usable = (rect.size() - egui::vec2(48.0, 128.0)).max(rect.size() * 0.5);
            let fit = (rect.height() / usable.y)
                .max((DEFAULT_FRAME_WIDTH / DEFAULT_FRAME_HEIGHT) * rect.height() / usable.x);
            self.canvas
                .zoom(&mut self.document, rect.center(), f64::from(fit))?;
        }
        self.canvas.render(&mut self.document, rect, scale, fill)?;
        Ok(())
    }

    fn outline_object(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        object: &Mobject,
    ) -> Option<EffectiveMobjectLayout> {
        let layout = self
            .document
            .execution
            .scene()
            .effective_layout(object)
            .ok()?;
        let center = Vec2::new(layout.center.0 as f32, layout.center.1 as f32);
        let half = Vec2::new(layout.width as f32, layout.height as f32) * 0.5;
        self.outline(ui, rect, center - half, center + half);
        Some(layout)
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        if rect.width().min(rect.height()) < 4.0 {
            return;
        }
        let response = ui
            .allocate_rect(rect, egui::Sense::click_and_drag())
            .on_hover_cursor(if matches!(self.gesture, Some(Gesture::Pan { .. })) {
                egui::CursorIcon::Grabbing
            } else if self.motion.endpoint.is_some() {
                egui::CursorIcon::Crosshair
            } else if self.point_edit.is_some() {
                egui::CursorIcon::Move
            } else if self.preview_open() && self.tool != Tool::Hand {
                egui::CursorIcon::Default
            } else {
                self.tool.cursor()
            });
        let scale = ui.ctx().pixels_per_point();
        if self.canvas.surface_changed(rect, scale) {
            self.cancel_gesture(NativePointerCancellation::CaptureLost);
        }
        let fill = ui.visuals().panel_fill;
        if let Err(error) = self.prepare_view(rect, scale, fill) {
            self.status = error.to_string();
            return;
        }
        self.canvas_input(&response);
        match self.canvas.render(&mut self.document, rect, scale, fill) {
            Ok(texture) => ui.painter().image(
                texture,
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            ),
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        // The authored output starts at the default 16:9 frame. The outline is
        // an editor overlay projected with the independent inspection camera.
        let half = Vec2::new(DEFAULT_FRAME_WIDTH, DEFAULT_FRAME_HEIGHT) * 0.5;
        if let (Some(a), Some(b)) = (
            self.canvas.project(rect, -half),
            self.canvas.project(rect, half),
        ) {
            let frame = Rect::from_two_pos(a, b);
            let inside = rect.intersect(frame);
            let shade = Color32::from_black_alpha(if ui.visuals().dark_mode { 65 } else { 19 });
            let painter = ui.painter();
            if inside.is_positive() {
                let (left, top, right, bottom) =
                    (inside.left(), inside.top(), inside.right(), inside.bottom());
                for margin in [
                    Rect::from_min_max(rect.min, Pos2::new(rect.right(), top)),
                    Rect::from_min_max(Pos2::new(rect.left(), bottom), rect.max),
                    Rect::from_min_max(Pos2::new(rect.left(), top), Pos2::new(left, bottom)),
                    Rect::from_min_max(Pos2::new(right, top), Pos2::new(rect.right(), bottom)),
                ] {
                    if margin.is_positive() {
                        painter.rect_filled(margin, 0.0, shade);
                    }
                }
            } else {
                painter.rect_filled(rect, 0.0, shade);
            }
            painter.rect_stroke(
                frame,
                0.0,
                Stroke::new(
                    1.0,
                    ui.visuals()
                        .window_stroke
                        .color
                        .lerp_to_gamma(ui.visuals().weak_text_color(), 0.3),
                ),
                StrokeKind::Inside,
            );
        }
        if self.preview_open() {
            return;
        }
        if self.point_edit.is_some() {
            self.paint_point_handles(ui, rect);
        } else if let Some(Gesture::Freehand(stroke)) = &self.gesture {
            stroke.paint(ui);
        } else if let Some(Gesture::Draw { shape, start, end }) = self.gesture {
            let center = (start + end) * 0.5;
            let half = shape.half_extents(start, end);
            match shape {
                Shape::Rectangle => self.outline(ui, rect, start, end),
                Shape::Circle => {
                    if let (Some(center), Some(edge)) = (
                        self.canvas.project(rect, center),
                        self.canvas.project(rect, center + Vec2::new(half.x, 0.0)),
                    ) {
                        ui.painter().circle_stroke(
                            center,
                            center.distance(edge),
                            ui.visuals().selection.stroke,
                        );
                    }
                }
            }
        } else if let Some(draft) = &self.group_draft {
            for object in draft {
                self.outline_object(ui, rect, object);
            }
        } else if let Some(object) = &self.selected {
            if let Some(layout) = self.outline_object(ui, rect, object) {
                self.endpoint_overlay(ui, rect, layout);
            }
        } else if let Some(hint) = match self.tool {
            Tool::Draw(Shape::Rectangle) => Some("Drag to draw a rectangle"),
            Tool::Draw(Shape::Circle) => Some("Drag diagonally to draw a circle"),
            Tool::Freehand => Some("Drag to draw a stroke"),
            Tool::Text if self.label.is_none() => Some("Place a label on the canvas"),
            _ => None,
        }
        .filter(|_| self.document.is_empty())
        {
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 24.0),
                Align2::CENTER_CENTER,
                hint,
                egui::FontId::proportional(15.0),
                ui.visuals().weak_text_color(),
            );
        }
    }
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive_open();
        self.shortcuts(&ctx);
        self.tick_preview(&ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.canvas_ui(ui));

        if !self.focus_canvas {
            self.panels(&ctx);
            self.timeline(&ctx);
        }
        self.floating_controls(&ctx);
        self.motion_controls(&ctx);
        self.label_editor(&ctx);
        self.replace_dialog(&ctx);
        if let Err(error) = self.recovery.tick(&ctx, &self.document) {
            self.status = format!("Could not update the recovery copy. {error}");
            ctx.request_repaint();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_exit(&mut self) {
        if let Err(error) = self.recovery.flush(&self.document) {
            eprintln!("Noon Sketch could not save its recovery copy. {error}");
        }
    }
}

fn prepare_project(bytes: &[u8]) -> Result<Document, String> {
    let mut document = Document::open_project(bytes).map_err(|error| error.to_string())?;
    document
        .refresh_drag_targets()
        .map_err(|error| error.to_string())?;
    Ok(document)
}

fn object_kind(object: &Mobject) -> &'static str {
    if label::is_label(object) {
        return "Label";
    }
    match object
        .state()
        .ok()
        .and_then(|state| state.content.geometry())
    {
        Some(StoredGeometry::Rectangle { .. }) => "Rectangle",
        Some(StoredGeometry::Circle { .. }) => "Circle",
        Some(StoredGeometry::Line { .. }) => "Line",
        Some(StoredGeometry::Resource(_)) => "Path",
        _ => "Object",
    }
}

impl Editor {
    fn panels(&mut self, ctx: &egui::Context) {
        let top = if ctx.content_rect().width() < TWO_ROW_TOOLBAR_WIDTH {
            COMPACT_PANEL_TOP
        } else {
            80.0
        };
        let mut scene_open = self.scene_open;
        egui::Window::new("Scene")
            .open(&mut scene_open)
            .anchor(Align2::LEFT_TOP, egui::vec2(14.0, top))
            .collapsible(false)
            .default_width(182.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!self.preview_open() && self.label.is_none(), |ui| {
                    self.scene_panel(ui)
                })
            });
        self.scene_open = scene_open;
        if !scene_open {
            self.rename = None;
        }

        let mut properties_open = self.properties_open;
        egui::Window::new("Properties")
            .open(&mut properties_open)
            .anchor(Align2::RIGHT_TOP, egui::vec2(-14.0, top))
            .collapsible(false)
            .default_width(214.0)
            .show(ctx, |ui| {
                ui.add_enabled_ui(
                    !self.preview_open()
                        && self.group_draft.is_none()
                        && self.point_edit.is_none()
                        && self.label.is_none(),
                    |ui| self.properties(ui),
                )
            });
        self.properties_open = properties_open;

        let mut source_open = self.source_open;
        egui::Window::new("Generated Python")
            .open(&mut source_open)
            .anchor(Align2::LEFT_BOTTOM, egui::vec2(14.0, -14.0))
            .collapsible(false)
            .default_size([360.0, 300.0])
            .max_size(ctx.content_rect().size() - egui::vec2(28.0, 144.0))
            .show(ctx, |ui| self.source(ui));
        self.source_open = source_open;
    }
}
