use eframe::egui::{Context, Event, PointerButton, RawInput, TouchPhase};

use crate::Editor;

#[derive(Default)]
pub(crate) struct CanvasPointer {
    pending: Vec<Event>,
}

impl CanvasPointer {
    pub(crate) fn receive(&mut self, ctx: &Context, input: &mut RawInput) {
        let replaying_release = matches!(
            self.pending.first(),
            Some(Event::PointerButton { pressed: false, .. })
        );
        if !self.pending.is_empty() {
            self.pending.append(&mut input.events);
            std::mem::swap(&mut self.pending, &mut input.events);
        }

        if !input.focused
            || input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::WindowFocused(false)
                        | Event::Touch {
                            phase: TouchPhase::Cancel,
                            ..
                        }
                )
            })
        {
            return;
        }

        let boundary = if replaying_release {
            // Keep the touch cleanup with its release. A following press,
            // move, or shortcut must not change an unfinished gesture.
            input
                .events
                .iter()
                .enumerate()
                .skip(1)
                .find_map(|(index, event)| {
                    (!matches!(
                        event,
                        Event::PointerGone
                            | Event::Touch {
                                phase: TouchPhase::End,
                                ..
                            }
                    ))
                    .then_some(index)
                })
        } else {
            split_quick_drag(ctx, &input.events)
        };
        if let Some(index) = boundary {
            self.pending = input.events.split_off(index);
            ctx.request_repaint();
        }
    }
}

fn pointer_boundary(events: &[Event]) -> Option<usize> {
    events
        .iter()
        .position(|event| matches!(event, Event::PointerButton { .. } | Event::PointerGone))
}

fn split_quick_drag(ctx: &Context, events: &[Event]) -> Option<usize> {
    let index = pointer_boundary(events)?;
    let Event::PointerButton {
        button: button @ (PointerButton::Primary | PointerButton::Middle),
        pos,
        pressed,
        ..
    } = events[index]
    else {
        return None;
    };
    if ctx.dragged_id().is_some() {
        return None;
    }
    let (origin, travel, boundary) = if pressed {
        if ctx.input(|input| input.pointer.any_down()) {
            return None;
        }
        let after_press = &events[index + 1..];
        let release = pointer_boundary(after_press)?;
        if !matches!(after_press[release], Event::PointerButton { button: released, pressed: false, .. } if released == button)
        {
            return None;
        }
        let travel = &after_press[..release];
        let movement = travel
            .iter()
            .position(|e| matches!(e, Event::PointerMoved(_)))?;
        // A complete touch gesture can arrive in one batch. Let egui hit-test
        // the press at its original position before processing motion.
        (pos, travel, index + 1 + movement)
    } else {
        if !Editor::canvas_has_pointer_capture(ctx) {
            return None;
        }
        let origin = ctx.input(|input| {
            input
                .pointer
                .press_origin()
                .filter(|_| input.pointer.button_down(button))
        })?;
        (origin, &events[..index], index)
    };
    let max_click_dist = ctx.options(|options| options.input_options.max_click_dist);
    // egui decides whether the press became a drag after processing the
    // whole batch. A release in that batch clears the pending drag first.
    travel
        .iter()
        .any(|event| matches!(event, Event::PointerMoved(pos) if origin.distance(*pos) > max_click_dist))
        .then_some(boundary)
}
