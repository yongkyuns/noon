mod highlight;

use std::ops::Range;

use eframe::egui::{self, FontId, Rect, TextStyle, UiBuilder};
use web_time::Duration;

use super::Editor;
use crate::{files::save_python, theme};
use highlight::Highlight;

const LINES_PER_BLOCK: usize = 64;
const HIGHLIGHT_BUDGET: Duration = Duration::from_millis(5);

pub(super) struct GeneratedPython {
    text: String,
    line_starts: Vec<usize>,
    extent: Option<(FontId, f32)>,
    highlight: Highlight,
}

impl GeneratedPython {
    fn new(text: String) -> Self {
        let line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        Self {
            text,
            line_starts,
            extent: None,
            highlight: Highlight::python(),
        }
    }

    fn line_range(&self, range: Range<usize>) -> Range<usize> {
        let start = self.line_starts[range.start];
        let end = self
            .line_starts
            .get(range.end)
            .map_or(self.text.len(), |&offset| offset - 1);
        start..end
    }

    fn width(&mut self, ui: &egui::Ui, font: &FontId) -> f32 {
        if let Some((_, width)) = self
            .extent
            .as_ref()
            .filter(|(previous, _)| previous == font)
        {
            return *width;
        }
        let width = ui.fonts_mut(|fonts| {
            let cell = fonts.glyph_width(font, '0');
            self.text
                .lines()
                .map(|line| {
                    if line.is_ascii() {
                        cell * line.len() as f32
                    } else {
                        line.chars()
                            .map(|glyph| fonts.glyph_width(font, glyph))
                            .sum()
                    }
                })
                .fold(0.0, f32::max)
        });
        self.extent = Some((font.clone(), width));
        width
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        let font = TextStyle::Monospace.resolve(ui.style());
        let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font));
        let width = self.width(ui, &font);
        let count = self.line_starts.len();
        egui::ScrollArea::both().show_viewport(ui, |ui, viewport| {
            ui.set_min_size(egui::vec2(width, row_height * count as f32));
            // Keep a block of adjacent rows in one selectable label. Small
            // scrolls can keep the same label and its selection on screen.
            let first = (viewport.top() / row_height).floor() as usize;
            let first = first.min(count - 1) / LINES_PER_BLOCK * LINES_PER_BLOCK;
            let end = (viewport.bottom() / row_height).ceil() as usize;
            let end = (end.max(first + 1).div_ceil(LINES_PER_BLOCK) * LINES_PER_BLOCK).min(count);
            let top = ui.max_rect().min + egui::vec2(0.0, first as f32 * row_height);
            let rect =
                Rect::from_min_size(top, egui::vec2(width, (end - first) as f32 * row_height));
            let range = self.line_range(first..end);
            if !self.highlight.advance(
                &self.text,
                range.end,
                ui.ctx().cumulative_frame_nr(),
                HIGHLIGHT_BUDGET,
            ) {
                ui.request_repaint();
            }
            let job = self
                .highlight
                .layout(&self.text, range, font, row_height, ui.visuals());
            ui.scope_builder(UiBuilder::new().id_salt(first).max_rect(rect), |ui| {
                ui.add(egui::Label::new(job).extend().selectable(true));
            });
        });
    }
}

impl Editor {
    pub(super) fn source(&mut self, ui: &mut egui::Ui) {
        let output = self.python.get_or_insert_with(|| {
            self.document
                .execution
                .scene()
                .to_authoring_python()
                .map(GeneratedPython::new)
                .map_err(|error| error.to_string())
        });
        let python = match output.as_mut() {
            Ok(python) => python,
            Err(error) => {
                ui.label(error.as_str());
                return;
            }
        };
        ui.horizontal_wrapped(|ui| {
            if theme::describe(ui.add(theme::icon(theme::COPY)), "Copy Python", None).clicked() {
                ui.ctx().copy_text(python.text.clone());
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
                self.status = match save_python(destination, &python.text) {
                    Ok(()) if is_web => "Download requested.".to_owned(),
                    Ok(()) => format!("Saved {destination}."),
                    Err(error) => error,
                };
            }
        });
        ui.separator();
        python.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::{egui, GeneratedPython, LINES_PER_BLOCK};

    #[test]
    fn source_accessibility_reports_only_nearby_lines() {
        let text = (0..512)
            .map(|index| format!("    # row {index}\n"))
            .collect();
        let mut source = GeneratedPython::new(text);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 200.0),
                )),
                ..Default::default()
            },
            |ui| source.show(ui),
        );
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        let rows: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::Role::TextRun)
            .collect();
        assert!(rows
            .iter()
            .any(|(_, node)| node.value() == Some("    # row 0\n")));
        assert!(rows.len() <= LINES_PER_BLOCK);
    }

    #[test]
    fn source_blocks_keep_indentation_blank_lines_and_unicode() {
        let source = GeneratedPython::new("class Drawing:\n    # θ\n\n    pass\n".into());
        let lines = |range| &source.text[source.line_range(range)];
        assert_eq!(lines(0..3), "class Drawing:\n    # θ\n");
        assert_eq!(lines(1..4), "    # θ\n\n    pass");
        assert_eq!(lines(3..5), "    pass\n");
        assert_eq!(lines(4..5), "");
    }
}
