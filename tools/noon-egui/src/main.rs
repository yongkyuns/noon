mod canvas;
mod document;

use std::{fs::OpenOptions, io::Write as _};

use eframe::egui::{self, Color32, Key, PointerButton, Pos2, Rect, Stroke, StrokeKind};
use noon_core::{
    Color, SemanticPaint, StoredGeometry, Vec2, DEFAULT_FRAME_HEIGHT, DEFAULT_FRAME_WIDTH,
};

use canvas::Canvas;
use document::Document;

const PALETTE: [(&str, Color); 4] = [
    ("Blue", Color::from_hex(0x738DFF)),
    ("Teal", Color::from_hex(0x58CCB5)),
    ("Amber", Color::from_hex(0xF0B963)),
    ("Rose", Color::from_hex(0xEC82AB)),
];
const ACCENT: Color32 = Color32::from_rgb(160, 183, 255);

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Select,
    Rectangle,
}

enum Gesture {
    Draw { start: Vec2, end: Vec2 },
    Move { index: usize, offset: Vec2 },
}

struct Editor {
    document: Document,
    canvas: Canvas,
    tool: Tool,
    gesture: Option<Gesture>,
    selected: Option<usize>,
    size: egui::Vec2,
    fill: usize,
    sketch: bool,
    python: String,
    output: String,
    status: String,
}

impl Editor {
    fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let document = Document::new()?;
        let python = document.python().map_err(|error| error.to_string())?;
        let gpu = cc
            .wgpu_render_state
            .clone()
            .ok_or("Noon Sketch requires the WGPU backend")?;
        cc.egui_ctx.set_visuals(egui::Visuals {
            panel_fill: Color32::from_rgb(22, 26, 36),
            ..egui::Visuals::dark()
        });
        cc.egui_ctx
            .global_style_mut(|style| style.spacing.button_padding = egui::vec2(10.0, 5.0));
        Ok(Self {
            document,
            canvas: Canvas::new(gpu),
            tool: Tool::Rectangle,
            gesture: None,
            selected: None,
            size: egui::Vec2::ZERO,
            fill: 0,
            sketch: true,
            python,
            output: "diagram.py".into(),
            status: String::new(),
        })
    }

    fn change_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.gesture = None;
    }

    fn select(&mut self, point: Vec2) {
        self.selected = self
            .canvas
            .pick(point)
            .and_then(|id| self.document.index_for_pick(id));
        if let Some(index) = self.selected {
            if let Ok(state) = self.document.state(index) {
                if let Some(SemanticPaint::Solid(color)) = state.style.fill {
                    if let Some(fill) = PALETTE.iter().position(|(_, entry)| *entry == color) {
                        self.fill = fill;
                    }
                }
            }
        }
    }

    fn document_changed(&mut self, result: Result<(), noon::AuthoringError>, ctx: &egui::Context) {
        match result.and_then(|()| self.document.python()) {
            Ok(python) => {
                self.python = python;
                self.status.clear();
                ctx.request_repaint();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn delete_selection(&mut self, ctx: &egui::Context) {
        if let Some(index) = self.selected {
            let result = self.document.remove(index);
            if result.is_ok() {
                self.selected = None;
                self.gesture = None;
            }
            self.document_changed(result, ctx);
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Noon Sketch").size(18.0).strong());
            ui.separator();
            if ui
                .selectable_label(self.tool == Tool::Select, "Select")
                .on_hover_text("V")
                .clicked()
            {
                self.change_tool(Tool::Select);
            }
            if ui
                .selectable_label(self.tool == Tool::Rectangle, "Rectangle")
                .on_hover_text("R")
                .clicked()
            {
                self.change_tool(Tool::Rectangle);
            }
            ui.separator();
            let previous = self.fill;
            egui::ComboBox::from_id_salt("rectangle-fill")
                .width(72.0)
                .selected_text(PALETTE[self.fill].0)
                .show_ui(ui, |ui| {
                    for (index, (name, _)) in PALETTE.iter().enumerate() {
                        ui.selectable_value(&mut self.fill, index, *name);
                    }
                });
            if self.fill != previous {
                if let Some(index) = self.selected.filter(|_| self.tool == Tool::Select) {
                    let result = self.document.set_fill(index, PALETTE[self.fill].1);
                    self.document_changed(result, ui.ctx());
                }
            }
            ui.checkbox(&mut self.sketch, "Sketch new shapes");
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Delete"))
                .clicked()
            {
                self.delete_selection(ui.ctx());
            }
        });
    }

    fn python_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Python");
        ui.horizontal(|ui| {
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(self.python.clone());
                self.status = "Copied Python.".into();
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.output)
                    .desired_width(144.0)
                    .hint_text("Output path"),
            );
            if ui.button("Save .py").clicked() {
                self.status = match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(self.output.trim())
                    .and_then(|mut file| file.write_all(self.python.as_bytes()))
                {
                    Ok(()) => format!("Saved {}.", self.output.trim()),
                    Err(error) => error.to_string(),
                };
            }
        });
        if !self.status.is_empty() {
            ui.label(&self.status);
        }
        ui.add_space(8.0);
        egui::ScrollArea::both()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(&self.python).monospace().size(12.0))
                        .extend()
                        .selectable(true),
                );
            });
    }

    fn canvas_input(&mut self, response: &egui::Response, ui: &mut egui::Ui) {
        let rect = response.rect;
        let pointer = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|input| input.pointer.latest_pos()));
        let Some(pointer) = pointer else { return };
        let Some(point) = self.canvas.point(rect, rect.clamp(pointer)) else {
            return;
        };
        if response.drag_started_by(PointerButton::Primary) {
            let press = ui
                .input(|input| input.pointer.press_origin())
                .unwrap_or(pointer);
            let Some(start) = self.canvas.point(rect, rect.clamp(press)) else {
                return;
            };
            self.gesture = match self.tool {
                Tool::Rectangle => Some(Gesture::Draw { start, end: point }),
                Tool::Select => {
                    self.select(start);
                    self.selected.and_then(|index| {
                        let position = self.document.state(index).ok()?.transform.translation;
                        Some(Gesture::Move {
                            index,
                            offset: Vec2::new(position.x as f32, position.y as f32) - start,
                        })
                    })
                }
            };
        }
        let released = response.drag_stopped_by(PointerButton::Primary);
        if response.dragged_by(PointerButton::Primary) || released {
            match self.gesture.as_mut() {
                Some(Gesture::Draw { end, .. }) => *end = point,
                Some(&mut Gesture::Move { index, offset }) => {
                    let result = self.document.move_rectangle(index, point + offset);
                    self.document_changed(result, ui.ctx());
                }
                None => {}
            }
        }
        if released {
            if let Some(Gesture::Draw { start, end }) = self.gesture.take() {
                match self
                    .document
                    .add_rectangle(start, end, PALETTE[self.fill].1, self.sketch)
                {
                    Ok(Some(index)) => {
                        self.selected = Some(index);
                        self.tool = Tool::Select;
                        self.document_changed(Ok(()), ui.ctx());
                    }
                    Ok(None) => {}
                    Err(error) => self.status = error.to_string(),
                }
            }
        } else if response.clicked_by(PointerButton::Primary) && self.tool == Tool::Select {
            self.select(point);
        }
    }

    fn outline(&self, ui: &egui::Ui, rect: Rect, start: Vec2, end: Vec2) {
        if let (Some(a), Some(b)) = (
            self.canvas.project(rect, start),
            self.canvas.project(rect, end),
        ) {
            ui.painter().with_clip_rect(rect).rect_stroke(
                Rect::from_two_pos(a, b).expand(2.0),
                0.0,
                Stroke::new(1.2, ACCENT),
                StrokeKind::Outside,
            );
        }
    }

    fn canvas_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(match self.tool {
            Tool::Rectangle => "Drag on the canvas to draw a rectangle.",
            Tool::Select => "Click to select a rectangle. Drag to move it.",
        });
        ui.add_space(8.0);
        let area = ui.available_rect_before_wrap();
        let aspect = DEFAULT_FRAME_WIDTH / DEFAULT_FRAME_HEIGHT;
        let height = area.height().min(area.width() / aspect);
        if height < 4.0 {
            return;
        }
        let size = egui::vec2(height * aspect, height);
        if self.size != size {
            self.size = size;
            self.gesture = None;
        }
        let rect = Rect::from_center_size(area.center(), size);
        let response = ui
            .allocate_rect(rect, egui::Sense::click_and_drag())
            .on_hover_cursor(if self.tool == Tool::Rectangle {
                egui::CursorIcon::Crosshair
            } else {
                egui::CursorIcon::Default
            });
        let scale = ui.ctx().pixels_per_point();
        if let Err(error) = self.canvas.render(&mut self.document, size, scale) {
            self.status = error.to_string();
            return;
        }
        self.canvas_input(&response, ui);
        match self.canvas.render(&mut self.document, size, scale) {
            Ok(texture) => {
                ui.painter().image(
                    texture,
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                ui.painter().rect_stroke(
                    rect,
                    0.0,
                    Stroke::new(1.0, Color32::from_gray(69)),
                    StrokeKind::Outside,
                );
            }
            Err(error) => self.status = error.to_string(),
        }
        if let Some(Gesture::Draw { start, end }) = self.gesture {
            self.outline(ui, rect, start, end);
        } else if let Some(index) = self.selected {
            if let Ok(state) = self.document.state(index) {
                if let Some(StoredGeometry::Rectangle { size }) = state.content.geometry() {
                    let position = state.transform.translation;
                    let center = Vec2::new(position.x as f32, position.y as f32);
                    self.outline(ui, rect, center - size * 0.5, center + size * 0.5);
                }
            }
        }
    }
}

impl eframe::App for Editor {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !ctx.egui_wants_keyboard_input() {
            if ctx.input(|input| input.key_pressed(Key::R)) {
                self.change_tool(Tool::Rectangle);
            }
            if ctx.input(|input| input.key_pressed(Key::V)) {
                self.change_tool(Tool::Select);
            }
            if ctx
                .input(|input| input.key_pressed(Key::Delete) || input.key_pressed(Key::Backspace))
            {
                self.delete_selection(&ctx);
            }
        }
        egui::Panel::top("tools")
            .resizable(false)
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::right("python")
            .exact_size(385.0)
            .resizable(false)
            .show(ui, |ui| self.python_panel(ui));
        egui::CentralPanel::default().show(ui, |ui| self.canvas_ui(ui));
    }
}

fn main() -> eframe::Result {
    eframe::run_native(
        "Noon Sketch",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1250.0, 745.0])
                .with_min_inner_size([790.0, 500.0]),
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(Editor::new(cc)?))),
    )
}
