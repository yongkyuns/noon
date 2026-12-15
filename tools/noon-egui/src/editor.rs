use eframe::egui::{
    self, Align2, Button, Color32, Key, PointerButton, Pos2, Rect, Stroke, StrokeKind,
};
use eframe::emath::GuiRounding;
use noon::{EffectiveMobjectLayout, Mobject};
use noon_core::{
    Color, NativePointerCancellation, SemanticPaint, StoredGeometry, Vec2, DEFAULT_FRAME_HEIGHT,
    DEFAULT_FRAME_WIDTH,
};

mod connector;
mod drawing_dialogs;
mod grouping;
mod label;
mod motion;
mod panels;
mod points;
mod source;
mod stroke;
use connector::{ConnectorAnchor, KeyboardConnector};
use drawing_dialogs::{prepare_project, DrawingDialog, OpenFailure};
use label::LabelDraft;
use motion::Motion;
use panels::{CompactPanel, Panel, SceneRows};
use points::PointEdit;
use source::GeneratedPython;
use stroke::StrokeSamples;

use crate::{
    canvas::Canvas,
    document::{Document, HistoryDirection, Shape, DEFAULT_INK},
    files::{
        export_frame, pick_project, save_project, ProjectFile, ProjectPicker, SaveDestination,
    },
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
const OPEN_DRAWING: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::O);
const SAVE_DRAWING: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::S);
#[cfg(not(target_arch = "wasm32"))]
const SAVE_DRAWING_AS: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT),
    Key::S,
);
const NUDGE_STEP: f64 = 0.1;
const NUDGE_DIRECTIONS: [(Key, Vec2); 4] = [
    (Key::ArrowLeft, Vec2::new(-1.0, 0.0)),
    (Key::ArrowRight, Vec2::new(1.0, 0.0)),
    (Key::ArrowDown, Vec2::new(0.0, -1.0)),
    (Key::ArrowUp, Vec2::new(0.0, 1.0)),
];
const TWO_ROW_TOOLBAR_WIDTH: f32 = 538.0;
const COMPACT_PANEL_TOP: f32 = 142.0;
const CONNECTOR_TOOL: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::NONE, Key::A);
const LINE_TOOL: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::NONE, Key::L);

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
    Connect,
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
            Self::Draw(_) | Self::Connect | Self::Freehand | Self::Text => {
                egui::CursorIcon::Crosshair
            }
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
    Connect {
        start: ConnectorAnchor,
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

pub(crate) struct Editor {
    document: Document,
    canvas: Canvas,
    tool: Tool,
    gesture: Option<Gesture>,
    selected: Option<Mobject>,
    group_draft: Option<Vec<Mobject>>,
    point_edit: Option<PointEdit>,
    keyboard_connector: Option<KeyboardConnector>,
    label: Option<LabelDraft>,
    fill: usize,
    sketch: bool,
    desktop_panels: Vec<Panel>,
    compact_panel: CompactPanel,
    scene_rows: SceneRows,
    rename: Option<String>,
    fit_requested: bool,
    focus_canvas: bool,
    motion: Motion,
    python: Option<Result<GeneratedPython, String>>,
    output: String,
    project_file: ProjectFile,
    project_picker: Option<ProjectPicker>,
    drawing_dialog: Option<DrawingDialog>,
    focus_drawing_dialog: bool,
    recovery: Recovery,
    status: String,
}

impl Editor {
    pub(super) fn canvas_id() -> egui::Id {
        egui::Id::unique("Sketch canvas input")
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn canvas_has_pointer_capture(ctx: &egui::Context) -> bool {
        ctx.read_response(Self::canvas_id())
            .is_some_and(|response| response.is_pointer_button_down_on())
    }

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
            keyboard_connector: None,
            label: None,
            fill: 0,
            sketch: true,
            desktop_panels: Vec::new(),
            compact_panel: CompactPanel::default(),
            scene_rows: SceneRows::default(),
            rename: None,
            fit_requested: true,
            focus_canvas: false,
            motion: Motion::default(),
            python: None,
            output: "diagram.py".into(),
            project_file: ProjectFile::named("drawing.noon"),
            project_picker: None,
            drawing_dialog: None,
            focus_drawing_dialog: false,
            recovery: Recovery::new(),
            status: String::new(),
        };
        editor.check_recovery();
        Ok(editor)
    }

    fn cancel_gesture(&mut self, reason: NativePointerCancellation) {
        if let Err(error) = self.canvas.cancel_drag(&mut self.document, reason) {
            self.status = error.to_string();
        }
        self.gesture = None;
        self.keyboard_connector = None;
        self.group_draft = None;
        self.motion.endpoint = None;
        self.motion.space_playback_armed = false;
    }

    fn change_tool(&mut self, tool: Tool) {
        if self.tool != tool {
            self.cancel_gesture(NativePointerCancellation::Cancelled);
            self.label = None;
            self.point_edit = None;
            if self.tool == Tool::Connect {
                self.status.clear();
            }
            self.tool = tool;
            if tool == Tool::Connect {
                self.select(None);
                self.status = connector::HINT.into();
            }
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
        if self
            .selected
            .as_ref()
            .is_none_or(|object| self.document.is_connector_line(object))
            || self.tool != Tool::Select
            || self.gesture.is_some()
        {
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
                let Some((_, direction)) = NUDGE_DIRECTIONS.iter().find(|(arrow, _)| arrow == key)
                else {
                    return true;
                };
                if !repeat {
                    motion += *direction;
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
        if self.project_picker.is_some() || self.drawing_dialog.is_some() {
            return;
        }
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        match pick_project(ctx) {
            Ok(picker) => self.project_picker = Some(picker),
            Err(error) => self
                .present_drawing_dialog(DrawingDialog::OpenFailed(OpenFailure::read(error), None)),
        }
    }

    fn receive_open(&mut self) {
        let Some(result) = self.project_picker.as_ref().and_then(ProjectPicker::take) else {
            return;
        };
        self.project_picker = None;
        match result {
            Ok(Some(opened)) => self.open_project(&opened.bytes, opened.file),
            Ok(None) => {}
            Err(error) => self
                .present_drawing_dialog(DrawingDialog::OpenFailed(OpenFailure::read(error), None)),
        }
    }

    fn open_project(&mut self, bytes: &[u8], file: ProjectFile) {
        match prepare_project(bytes) {
            Ok(document) if self.document.is_dirty() => {
                self.present_drawing_dialog(DrawingDialog::Open(document, file));
            }
            Ok(document) => self.replace_document(document, file),
            Err(error) => {
                self.present_drawing_dialog(DrawingDialog::OpenFailed(error, Some(file.name)))
            }
        }
    }

    fn replace_document(&mut self, document: Document, file: ProjectFile) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        self.motion = Motion::default();
        self.scene_rows = SceneRows::default();
        self.label = None;
        self.select(None);
        self.python = None;
        self.canvas.reset_document();
        self.document = document;
        self.fit_requested = true;
        self.tool = Tool::Select;
        let name = &file.name;
        self.status = if self.document.is_dirty() {
            "Restored the recovery copy.".to_owned()
        } else {
            match self.recovery.clear() {
                Ok(()) => format!("Opened {name}."),
                Err(error) => format!("Opened {name}. Could not remove the recovery copy. {error}"),
            }
        };
        self.recovery.follow(&self.document);
        self.project_file = file;
    }

    fn save_drawing(&mut self, destination: SaveDestination) {
        self.cancel_gesture(NativePointerCancellation::Cancelled);
        if let Err(error) = self.try_save_drawing(destination) {
            self.status = format!("Could not save drawing. {error}");
        }
    }

    pub(crate) fn try_save_drawing(
        &mut self,
        destination: SaveDestination,
    ) -> Result<bool, String> {
        let bytes = self
            .document
            .project_bytes()
            .map_err(|error| error.to_string())?;
        #[cfg(target_arch = "wasm32")]
        let recovery = self.recovery.flush_with_bytes(&self.document, Some(&bytes));
        let Some(file) = save_project(&self.project_file, &bytes, destination)? else {
            return Ok(false);
        };
        let name = &file.name;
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
        self.project_file = file;
        Ok(true)
    }

    pub(crate) fn flush_recovery(&mut self) -> Result<(), String> {
        self.recovery.flush(&self.document)
    }

    pub(crate) fn suspend_graphics(&mut self) -> Result<(), String> {
        self.cancel_gesture(NativePointerCancellation::CaptureLost);
        self.project_picker = None;
        self.motion.timeline_rows.clear();
        self.scene_rows = SceneRows::default();
        if let Err(error) = self.document.execution.show_authoring_layout() {
            self.status = error.to_string();
        }
        let saved = if self.document.is_dirty() && self.recovery.preserved_reason().is_some() {
            Err("Sketch is still keeping an earlier recovery copy.".to_owned())
        } else {
            self.flush_recovery()
        };
        if let Err(error) = &saved {
            self.status = format!("Could not update the recovery copy. {error}");
        }
        saved
    }

    pub(crate) fn restore_graphics(
        &mut self,
        cc: &eframe::CreationContext<'_>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .ok_or("Noon Sketch requires a WGPU device")?;
        theme::configure(&cc.egui_ctx);
        self.canvas = Canvas::new(gpu);
        Ok(())
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let space_armed = std::mem::take(&mut self.motion.space_playback_armed);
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
        if self.drawing_dialog.is_none() && self.rename.is_some() && plain(Key::Escape) {
            self.rename = None;
            return;
        }
        if self.drawing_dialog.is_some() || self.label.is_some() || ctx.text_edit_focused() {
            return;
        }
        if let Some(command) = take_file_shortcut(ctx) {
            egui::Popup::close_all(ctx);
            match command {
                OPEN_DRAWING => self.begin_open(ctx),
                SAVE_DRAWING => self.save_drawing(SaveDestination::Current),
                #[cfg(not(target_arch = "wasm32"))]
                SAVE_DRAWING_AS => self.save_drawing(SaveDestination::Choose),
                _ => unreachable!(),
            }
            return;
        }
        if egui::Popup::is_any_open(ctx) {
            return;
        }
        if self.preview_open() {
            if plain(Key::Escape) {
                self.leave_preview(ctx);
            } else if plain(Key::H) {
                self.change_tool(Tool::Hand);
            } else {
                self.preview_space_shortcut(ctx, space_armed);
            }
            return;
        }
        if self.motion.endpoint.is_some() {
            if plain(Key::Escape) {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
            } else {
                self.endpoint_shortcuts(ctx);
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
        if let Some(edit) = &mut self.point_edit {
            if plain(Key::Escape) {
                if self.gesture.is_some() {
                    self.cancel_gesture(NativePointerCancellation::Cancelled);
                } else if !edit.discard_nudge() {
                    self.point_edit = None;
                }
            } else {
                self.point_shortcuts(ctx);
            }
            return;
        }
        if plain(Key::Escape) {
            if self.tool == Tool::Connect {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
                self.status = connector::HINT.into();
                return;
            }
            if self.gesture.is_some() {
                self.cancel_gesture(NativePointerCancellation::Cancelled);
            } else {
                self.select(None);
            }
        }
        if self.timeline_shortcuts(ctx) || self.scene_navigation(ctx) {
            return;
        }
        if plain(Key::Delete) || plain(Key::Backspace) {
            self.delete_selection();
        }
        for (tool, key) in Tool::BUTTONS
            .into_iter()
            .map(|(tool, _, key, _)| (tool, key))
            .chain([
                (Tool::Draw(Shape::Line), LINE_TOOL.logical_key),
                (Tool::Connect, CONNECTOR_TOOL.logical_key),
            ])
        {
            if plain(key) {
                self.change_tool(tool);
                if matches!(tool, Tool::Draw(_) | Tool::Connect | Tool::Text) {
                    ctx.memory_mut(|memory| memory.request_focus(Self::canvas_id()));
                }
            }
        }
        if matches!(self.tool, Tool::Draw(_) | Tool::Text)
            && self.gesture.is_none()
            && ctx.memory(|memory| memory.focused().is_none_or(|id| id == Self::canvas_id()))
            && plain(Key::Enter)
        {
            if let Some(center) = self.canvas.view_center() {
                match self.tool {
                    Tool::Draw(shape) => {
                        let half = match shape {
                            Shape::Circle => Vec2::new(0.7, 0.7),
                            Shape::Line => Vec2::new(1.0, 0.0),
                            _ => Vec2::new(1.0, 0.6),
                        };
                        self.place_shape(shape, center - half, center + half);
                    }
                    Tool::Text => self.start_label(center),
                    _ => {}
                }
            }
        }
        self.selected_shortcuts(ctx);
    }

    fn floating_controls(&mut self, ctx: &egui::Context) {
        let width = ctx.content_rect().width();
        let preview = self.preview_open();
        let separate_workspace = !preview && width < TWO_ROW_TOOLBAR_WIDTH;
        let narrow = !preview && width < 350.0;
        egui::Area::new(egui::Id::unique("tools"))
            .anchor(Align2::CENTER_TOP, egui::vec2(0.0, 14.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if narrow {
                                let spacing = ui.spacing_mut();
                                spacing.item_spacing.x = 1.0;
                                spacing.button_padding.x = 4.0;
                            } else if width < 450.0 {
                                ui.spacing_mut().item_spacing.x = 4.0;
                            }
                            for (tool, label, key, glyph) in Tool::BUTTONS {
                                if preview && tool != Tool::Hand {
                                    continue;
                                }
                                let selected = self.tool == tool;
                                let button = theme::icon(glyph)
                                    .selected(selected)
                                    .frame_when_inactive(selected);
                                let control = theme::describe_shortcut(
                                    ui.add(button),
                                    label,
                                    Some(selected),
                                    egui::KeyboardShortcut::new(egui::Modifiers::NONE, key),
                                );
                                ui.painter().text(
                                    control.rect.right_bottom() - egui::vec2(5.0, 3.0),
                                    Align2::RIGHT_BOTTOM,
                                    key.name(),
                                    egui::FontId::monospace(10.5),
                                    ui.visuals().weak_text_color(),
                                );
                                if control.clicked() {
                                    self.change_tool(tool);
                                }
                                if tool == Tool::Draw(Shape::Circle) {
                                    self.shape_menu(ui, narrow);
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
            egui::Area::new(egui::Id::unique("status"))
                .anchor(Align2::LEFT_BOTTOM, egui::vec2(14.0, -14.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width((width - 194.0).clamp(110.0, 420.0));
                        ui.label(&self.status);
                    });
                });
        }
    }

    fn shape_menu(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let selected = self.tool == Tool::Connect
            || Shape::MORE
                .iter()
                .any(|&(shape, _)| self.tool == Tool::Draw(shape));
        let button = theme::icon(theme::DOWN)
            .min_size(egui::vec2(if narrow { 34.0 } else { 44.0 }, 44.0))
            .selected(selected)
            .frame_when_inactive(selected);
        let (menu, _) = egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            for (shape, label) in Shape::MORE {
                let active = self.tool == Tool::Draw(shape);
                let button = Button::selectable(active, label).min_size(egui::vec2(112.0, 32.0));
                let response = if shape == Shape::Line {
                    theme::describe_shortcut(
                        ui.add(button.shortcut_text(LINE_TOOL.logical_key.name())),
                        label,
                        Some(active),
                        LINE_TOOL,
                    )
                } else {
                    theme::describe(ui.add(button), label, Some(active))
                };
                if response.clicked() {
                    self.change_tool(Tool::Draw(shape));
                    ui.close();
                    ui.memory_mut(|memory| memory.request_focus(Self::canvas_id()));
                }
            }
            let active = self.tool == Tool::Connect;
            let title = "Attached arrow";
            let button = Button::selectable(active, title)
                .min_size(egui::vec2(112.0, 32.0))
                .shortcut_text(CONNECTOR_TOOL.logical_key.name());
            if theme::describe_shortcut(ui.add(button), title, Some(active), CONNECTOR_TOOL)
                .clicked()
            {
                self.change_tool(Tool::Connect);
                ui.close();
                ui.memory_mut(|memory| memory.request_focus(Self::canvas_id()));
                #[cfg(target_arch = "wasm32")]
                crate::web_accessibility::request_focus(ui.ctx(), Self::canvas_id());
            }
        });
        theme::describe(menu, "More shapes", Some(selected));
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
                for panel in Panel::ALL {
                    let mut open = self.panel_open(panel, ui.ctx());
                    let check = egui::Checkbox::new(&mut open, panel.label());
                    if ui
                        .add_enabled(self.panel_available(panel, ui.ctx()), check)
                        .changed()
                    {
                        self.set_panel_open(panel, open, ui.ctx());
                        ui.close();
                    }
                }
            });
        theme::describe(view, "View", None);
        self.file_menu(ui);
        if self.preview_open() {
            return;
        }
        let can_preview = self.gesture.is_none()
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
            let open = "Open drawing…";
            let hint = ui.ctx().format_shortcut(&OPEN_DRAWING);
            let open_button = ui.add_enabled(
                self.project_picker.is_none(),
                Button::new(open).shortcut_text(hint),
            );
            if theme::describe_shortcut(open_button, open, None, OPEN_DRAWING).clicked() {
                ui.close();
                self.begin_open(ui.ctx());
            }
            #[cfg(target_arch = "wasm32")]
            let label = "Download drawing";
            #[cfg(not(target_arch = "wasm32"))]
            let label = if self.project_file.has_destination() {
                "Save drawing"
            } else {
                "Save drawing…"
            };
            let hint = ui.ctx().format_shortcut(&SAVE_DRAWING);
            let button = ui.add(Button::new(label).shortcut_text(hint));
            if theme::describe_shortcut(button, label, None, SAVE_DRAWING).clicked() {
                ui.close();
                self.save_drawing(SaveDestination::Current);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self.project_file.has_destination() {
                let label = "Save drawing as…";
                let hint = ui.ctx().format_shortcut(&SAVE_DRAWING_AS);
                let button = ui.add(Button::new(label).shortcut_text(hint));
                if theme::describe_shortcut(button, label, None, SAVE_DRAWING_AS).clicked() {
                    ui.close();
                    self.save_drawing(SaveDestination::Choose);
                }
            }
            if self.recovery.preserved_reason().is_some() && ui.button("Recovery copy…").clicked()
            {
                ui.close();
                self.present_drawing_dialog(DrawingDialog::PreservedRecovery);
            }
            let playing = self
                .document
                .execution
                .authoring_preview_status()
                .is_some_and(|preview| preview.playing);
            let title = if cfg!(target_arch = "wasm32") {
                "Download frame PNG"
            } else {
                "Export frame PNG…"
            };
            if ui
                .add_enabled(
                    !playing && self.gesture.is_none() && self.canvas.frame_export_available(),
                    Button::new(title),
                )
                .on_disabled_hover_text("Pause preview or finish the current gesture first.")
                .clicked()
            {
                ui.close();
                let name = std::path::Path::new(&self.project_file.name)
                    .with_extension("png")
                    .to_string_lossy()
                    .into_owned();
                self.canvas.request_frame_export(ui.ctx(), name);
                self.status = "Rendering frame…".to_owned();
            }
            ui.separator();
            for (title, name, bytes) in [
                (
                    "Signal handoff",
                    "signal-handoff.noon",
                    include_bytes!("../examples/signal-handoff.noon").as_slice(),
                ),
                #[cfg(feature = "equations")]
                (
                    "Rise over run",
                    "rise-over-run.noon",
                    include_bytes!("../examples/rise-over-run.noon").as_slice(),
                ),
            ] {
                if ui
                    .add_enabled(self.project_picker.is_none(), Button::new(title))
                    .on_hover_text("Open an editable example")
                    .clicked()
                {
                    ui.close();
                    self.open_project(bytes, ProjectFile::named(name));
                }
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
            let height = (ui.available_height() - 59.0).clamp(row_height, 260.0);
            let pending = self.scene_rows.jump.take().and_then(|(node, scroll)| {
                objects
                    .iter()
                    .position(|object| object.node_id() == node)
                    .map(|index| (index, scroll))
            });
            let mut list = egui::ScrollArea::vertical().max_height(height);
            if let Some((index, true)) = pending {
                let stride = row_height + ui.spacing().item_spacing.y;
                let content_height = stride * (objects.len() - 1) as f32 + row_height;
                let offset = (stride * index as f32).min((content_height - height).max(0.0));
                list = list.vertical_scroll_offset(offset);
            }
            let mut matched_focus = false;
            list.show_rows(ui, row_height, objects.len(), |ui, range| {
                for index in range {
                    let object = &objects[index];
                    let node = object.node_id();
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
                    let row = Button::new(label)
                        .selected(current)
                        .truncate()
                        .min_size(egui::vec2(ui.available_width(), row_height));
                    let scope = ui.make_persistent_id(("Scene object", node));
                    let row = ui
                        .scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| {
                            ui.add_enabled(available, row)
                        })
                        .inner;
                    if row.enabled() && self.group_draft.is_none() && ui.is_rect_visible(row.rect) {
                        self.scene_rows.record(ui, &row, index, node);
                        if pending.is_some_and(|(target, _)| index == target) {
                            matched_focus = true;
                            row.request_focus();
                            #[cfg(target_arch = "wasm32")]
                            crate::web_accessibility::request_focus(ui.ctx(), row.id);
                            ui.ctx().request_repaint();
                        }
                    }
                    if row.clicked() {
                        selected = Some(object.clone());
                    }
                }
            });
            if let Some((index, false)) = pending.filter(|_| !matched_focus) {
                self.scene_rows.jump = Some((objects[index].node_id(), true));
                ui.ctx().request_repaint();
            }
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
        let show_fill = self.selected.as_ref().map_or(
            !matches!(self.tool, Tool::Draw(Shape::Line) | Tool::Connect),
            |object| object_kind(object) != "Line",
        );
        let fill = self
            .selected
            .as_ref()
            .map_or(Some(PALETTE[self.fill].1), |object| {
                match object.state().ok()?.style.fill {
                    Some(SemanticPaint::Solid(fill)) => Some(fill),
                    _ => None,
                }
            });
        let current = fill.and_then(|fill| PALETTE.iter().position(|(_, color)| *color == fill));
        let mut chosen = None;
        let label = show_fill.then(|| {
            ui.label(self.selected.as_ref().map_or_else(
                || "New shape fill".to_owned(),
                |object| format!("{} fill", object_kind(object)),
            ))
        });
        ui.horizontal(|ui| {
            if let Some(label) = label {
                let name = current.map_or("Custom", |index| PALETTE[index].0);
                let combo = egui::ComboBox::from_id_salt("shape-fill").width(116.0);
                let combo = if let Some(fill) = fill {
                    combo.selected_text((fill_swatch(fill), name))
                } else {
                    combo.selected_text(name)
                };
                combo
                    .show_ui(ui, |ui| {
                        for (index, (name, color)) in PALETTE.iter().enumerate() {
                            if ui
                                .add(Button::selectable(
                                    current == Some(index),
                                    (fill_swatch(*color), *name),
                                ))
                                .clicked()
                            {
                                chosen = Some(index);
                                ui.close();
                            }
                        }
                    })
                    .response
                    .labelled_by(label.id);
            }
            let deletable = self
                .selected
                .as_ref()
                .is_some_and(|object| self.document.is_root_object(object));
            let delete = ui.add_enabled(deletable, theme::icon(theme::DELETE));
            if theme::describe(delete, "Delete object", None).clicked() {
                self.delete_selection();
            }
        });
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
        ui.separator();
        ui.checkbox(&mut self.sketch, "Hand-drawn outline for new shapes");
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
        let pan_mode = self.tool == Tool::Hand
            || space
                && response
                    .ctx
                    .memory(|memory| memory.focused().is_none_or(|id| id == Self::canvas_id()));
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
                Tool::Connect => {
                    self.keyboard_connector = None;
                    if let Some((start, end)) = self
                        .connector_anchor(origin)
                        .zip(self.canvas.point(pointer))
                    {
                        self.gesture = Some(Gesture::Connect { start, end });
                    } else {
                        self.status = "Start the arrow on a shape.".into();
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
                    self.place_shape(shape, start, end);
                } else {
                    self.gesture = Some(Gesture::Draw { shape, start, end });
                }
            }
            Gesture::Connect { start, end } => {
                if released {
                    if let Some(end) = self.connector_anchor(pointer) {
                        self.place_connector(&start, &end);
                    } else {
                        self.status = "End the arrow on another shape.".into();
                    }
                } else {
                    let end = self.canvas.point(pointer).unwrap_or(end);
                    self.gesture = Some(Gesture::Connect { start, end });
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

    fn place_shape(&mut self, shape: Shape, start: Vec2, end: Vec2) {
        match self
            .document
            .add_shape(shape, start, end, PALETTE[self.fill].1, self.sketch)
        {
            Ok(Some(object)) => {
                self.select(Some(object));
                self.tool = Tool::Select;
                self.python = None;
                self.refresh_drag_targets();
            }
            Ok(None) => {}
            Err(error) => self.status = error.to_string(),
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
        ui.advance_cursor_after_rect(rect);
        let response = ui
            .interact(
                rect.round_ui(),
                Self::canvas_id(),
                egui::Sense::click_and_drag(),
            )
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
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(egui::Role::Group);
            node.set_label("Drawing canvas");
            node.set_description(if self.preview_open() {
                "Tap Space to play or pause. Hold Space while dragging to pan."
            } else if self.tool == Tool::Connect {
                connector::HINT
            } else if self.point_edit.is_some() {
                "Use square brackets to select points, arrow keys to move, and Enter to apply."
            } else {
                "Press R, C, L, or T to choose a tool, then Enter to place it."
            });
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
        self.keyboard_connector_input(&response);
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
            let project = |point| self.canvas.project(rect, point);
            let stroke = ui.visuals().selection.stroke;
            match shape {
                Shape::Rectangle => self.outline(ui, rect, start, end),
                Shape::Line => {
                    if let (Some(start), Some(end)) = (project(start), project(end)) {
                        ui.painter().line_segment([start, end], stroke);
                    }
                }
                Shape::Circle | Shape::Ellipse => {
                    if let (Some(origin), Some(edge)) = (project(center), project(center + half)) {
                        let radius = edge - origin;
                        ui.painter().add(egui::Shape::ellipse_stroke(
                            origin,
                            egui::vec2(radius.x.abs(), radius.y.abs()),
                            stroke,
                        ));
                    }
                }
                Shape::Triangle | Shape::Diamond => {
                    let points: Option<Vec<_>> = shape
                        .polygon_vertices(half)
                        .map(|point| project(center + point))
                        .collect();
                    if let Some(points) = points {
                        ui.painter().add(egui::Shape::closed_line(points, stroke));
                    }
                }
            }
        } else if let Some(Gesture::Connect { start, end }) = &self.gesture {
            self.paint_connector(ui, rect, start, *end);
        } else if let Some(draft) = &self.keyboard_connector {
            self.paint_keyboard_connector(ui, rect, draft);
        } else if let Some(draft) = &self.group_draft {
            for object in draft {
                self.outline_object(ui, rect, object);
            }
        } else if let Some(object) = &self.selected {
            if let Some(layout) = self.outline_object(ui, rect, object) {
                self.endpoint_overlay(ui, rect, layout);
            }
        } else if let Some(hint) = match self.tool {
            Tool::Draw(Shape::Rectangle) => Some("Drag to draw a rectangle\nPress Enter to place"),
            Tool::Draw(Shape::Circle) => {
                Some("Drag diagonally to draw a circle\nPress Enter to place")
            }
            Tool::Draw(Shape::Line) => Some("Drag to draw a line\nPress Enter to place"),
            Tool::Draw(_) => Some("Drag to draw the shape\nPress Enter to place"),
            Tool::Freehand => Some("Drag to draw a stroke"),
            Tool::Text if self.label.is_none() => Some("Click or press Enter to place a label"),
            _ => None,
        }
        .filter(|_| self.document.is_empty())
        {
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 16.0),
                Align2::CENTER_TOP,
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
        if self.drawing_dialog.is_none() && self.project_picker.is_none() {
            if let Some((name, result)) = self.canvas.poll_frame_export(&ctx) {
                self.status = match result.and_then(|png| export_frame(&name, &png)) {
                    Ok(Some(name)) if cfg!(target_arch = "wasm32") => {
                        format!("Download requested for {name}.")
                    }
                    Ok(Some(name)) => format!("Saved {name}."),
                    Ok(None) => String::new(),
                    Err(error) => format!("Could not export frame. {error}"),
                };
            }
        }
        self.receive_open();
        self.shortcuts(&ctx);
        self.tick_preview(&ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.canvas_ui(ui));
        let publication = |editor: &Self| {
            let session = editor.document.execution.session();
            (session.runtime_identity(), session.publication_context())
        };
        let painted = publication(self);

        self.motion.timeline_rows.clear();
        self.scene_rows.clear_visible();
        self.panels(&ctx);
        self.floating_controls(&ctx);
        self.motion_controls(&ctx);
        self.label_editor(&ctx);
        self.show_drawing_dialog(&ctx);
        // Undo to the saved drawing still needs another frame after the panels.
        if publication(self) != painted {
            ctx.request_repaint();
        }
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

pub(crate) fn file_shortcut(
    key: Key,
    modifiers: egui::Modifiers,
) -> Option<egui::KeyboardShortcut> {
    [
        OPEN_DRAWING,
        SAVE_DRAWING,
        #[cfg(not(target_arch = "wasm32"))]
        SAVE_DRAWING_AS,
    ]
    .into_iter()
    .find(|shortcut| shortcut.logical_key == key && modifiers.matches_exact(shortcut.modifiers))
}

fn take_file_shortcut(ctx: &egui::Context) -> Option<egui::KeyboardShortcut> {
    ctx.input_mut(|input| {
        let mut command = None;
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
            let Some(shortcut) = file_shortcut(*key, *modifiers) else {
                return true;
            };
            if !repeat {
                command.get_or_insert(shortcut);
            }
            false
        });
        command
    })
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

fn fill_swatch(color: Color) -> egui::Atom<'static> {
    let [r, g, b] = [color.red, color.green, color.blue].map(|v| (255.0 * v).round() as u8);
    egui::Atom::paint(egui::vec2(16.0, 16.0), move |ui, args| {
        ui.painter().circle(
            args.rect.center(),
            7.0,
            Color32::from_rgb(r, g, b),
            ui.visuals().window_stroke,
        );
    })
}
