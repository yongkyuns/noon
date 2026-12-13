use eframe::egui::{self, text::CCursorRange, TextBuffer};

pub(super) struct TextDraft {
    text: String,
    marked: Option<MarkedText>,
    pending: Vec<egui::Event>,
}

struct MarkedText {
    text: String,
    range: CCursorRange,
    replaced: String,
}

pub(super) struct EditFrame {
    id: egui::Id,
    marked: Option<String>,
    replaced: String,
    pub(super) composing: bool,
}

impl TextDraft {
    pub(super) fn new(text: String) -> Self {
        Self {
            text,
            marked: None,
            pending: Vec::new(),
        }
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    fn discard_marked(&mut self) {
        if let Some(marked) = self
            .marked
            .take()
            .filter(|marked| marked.range.slice_str(&self.text) == marked.text)
        {
            let start = self.text.delete_selected(&marked.range);
            self.text.insert_text(&marked.replaced, start.index);
        }
    }

    pub(super) fn begin_edit(&mut self, ctx: &egui::Context, id: egui::Id) -> EditFrame {
        let mut frame = EditFrame {
            id,
            marked: None,
            replaced: String::new(),
            composing: self.marked.is_some(),
        };
        if !ctx.memory(|memory| memory.owns_ime_events(id)) {
            // Some hosts discard candidates on blur without sending an IME event.
            self.discard_marked();
            self.pending.clear();
            return frame;
        }
        let selection =
            egui::TextEdit::load_state(ctx, id).and_then(|state| state.cursor.char_range());
        ctx.input_mut(|input| {
            if !self.pending.is_empty() {
                input.events.splice(..0, self.pending.drain(..));
            }
            if self.marked.is_none() && defer_composition(&mut input.events, &mut self.pending) {
                // The text widget has yet to apply the keys that determine the selection.
                frame.composing = true;
                return;
            }
            let mut replaced = self.marked.as_ref().map(|marked| marked.replaced.as_str());
            for event in &mut input.events {
                let egui::Event::Ime(event) = event else {
                    continue;
                };
                // A key that confirms a candidate must not apply the draft.
                frame.composing |= matches!(event, egui::ImeEvent::Commit(_));
                match event {
                    egui::ImeEvent::Preedit { text, .. } if !text.is_empty() => {
                        frame.composing = true;
                        frame.marked = Some(text.clone());
                        replaced.get_or_insert_with(|| {
                            selection.map_or("", |range| range.slice_str(&self.text))
                        });
                    }
                    egui::ImeEvent::Preedit { text, .. } | egui::ImeEvent::Commit(text)
                        if text.is_empty() =>
                    {
                        frame.marked = Some(String::new());
                        // Let the widget replace the cancelled candidate at its cursor.
                        if let Some(original) = replaced.take().filter(|value| !value.is_empty()) {
                            *event = egui::ImeEvent::Commit(original.to_owned());
                        }
                    }
                    egui::ImeEvent::Commit(_) => {
                        frame.marked = Some(String::new());
                        replaced = None;
                    }
                    _ => {}
                }
            }
            if let Some(replaced) = replaced.filter(|_| frame.marked.is_some()) {
                frame.replaced = replaced.to_owned();
            }
        });
        if !self.pending.is_empty() {
            ctx.request_repaint();
        }
        frame
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: EditFrame,
        edit: impl FnOnce(&mut String) -> egui::TextEdit<'_>,
    ) -> egui::Response {
        let edit = edit(&mut self.text).id(frame.id);
        let filter = egui::EventFilter {
            escape: true,
            ..edit.get_event_filter()
        };
        let field = edit.event_filter(filter).show(ui);
        let response = field.response.response;
        if let Some(text) = frame.marked {
            self.marked = field
                .cursor_range
                .filter(|range| !text.is_empty() && range.slice_str(&self.text) == text)
                .map(|range| MarkedText {
                    text,
                    range,
                    replaced: frame.replaced,
                });
        }
        if self.marked.is_some()
            && (response.lost_focus()
                || response.is_pointer_button_down_on()
                    && ui.input(|input| input.pointer.any_pressed()))
        {
            self.discard_marked();
        }
        if frame.composing && self.marked.is_none() {
            ui.ctx().request_repaint();
        }
        response
    }
}

fn defer_composition(events: &mut Vec<egui::Event>, pending: &mut Vec<egui::Event>) -> bool {
    use egui::{Event, ImeEvent};

    let Some(start) = events
        .iter()
        .position(|event| matches!(event, Event::Ime(_)))
    else {
        return false;
    };
    let is_text_input = |event: &Event| {
        matches!(
            event,
            Event::Key { .. }
                | Event::Text(_)
                | Event::Paste(_)
                | Event::Cut
                | Event::Copy
                | Event::Ime(_)
        )
    };
    if !events[..start].iter().any(is_text_input)
        || !events[start..].iter().any(
            |event| matches!(event, Event::Ime(ImeEvent::Preedit { text, .. }) if !text.is_empty()),
        )
    {
        return false;
    }
    pending.extend(events.extract_if(start.., |event| is_text_input(event)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{text::CCursor, Event, ImeEvent};

    #[test]
    fn cancelling_a_composition_restores_the_replaced_selection() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("label");
        let original = "left café right";
        let mut draft = TextDraft::new(original.into());
        let render = |draft: &mut TextDraft, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let edit = draft.begin_edit(ui.ctx(), id);
                    draft.show(ui, edit, |text| egui::TextEdit::singleline(text));
                },
            );
            output.textures_delta.clear();
        };
        for cancel in [
            Some(ImeEvent::Preedit {
                text: String::new(),
                active_range_chars: None,
            }),
            Some(ImeEvent::Commit(String::new())),
            None,
        ] {
            ctx.memory_mut(|memory| memory.request_focus(id));
            render(&mut draft, vec![]);
            let mut state = egui::TextEdit::load_state(&ctx, id).unwrap();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(5usize),
                CCursor::new(9usize),
            )));
            state.store(&ctx, id);
            let candidate = Event::Ime(ImeEvent::Preedit {
                text: "候補".into(),
                active_range_chars: None,
            });
            if cancel.is_none() {
                render(
                    &mut draft,
                    vec![
                        Event::Key {
                            key: egui::Key::A,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        },
                        candidate,
                    ],
                );
                assert_eq!(draft.text(), original);
                render(&mut draft, vec![]);
                assert_eq!(draft.text(), "候補");
                ctx.memory_mut(|memory| memory.surrender_focus(id));
            } else {
                render(&mut draft, vec![candidate]);
                assert_eq!(draft.text(), "left 候補 right");
            }
            render(&mut draft, cancel.map(Event::Ime).into_iter().collect());
            assert_eq!(draft.text(), original);
        }
    }
}
